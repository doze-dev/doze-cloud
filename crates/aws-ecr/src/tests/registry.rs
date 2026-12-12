//! The registry as a client drives it: login, push, pull, tags, immutable tags, refusals, and the records ECR keeps of each.

use serde_json::{Value, json};

use super::{ACCOUNT, HOST, World};

#[tokio::test]
async fn no_login_is_challenged_and_a_bad_or_old_token_refused() {
    let w = World::new();
    let got = w.v2("GET", "", None, &[], b"").await;
    assert_eq!(
        w.at(super::HOST, "GET", "/v2/", None, &[], b"")
            .await
            .status,
        401
    );
    assert_eq!(got.status, 401);
    let challenge = got.header("www-authenticate").unwrap();
    assert!(
        challenge.starts_with("Basic realm=\"http://localhost:4566/\""),
        "{challenge}"
    );

    let bad = format!(
        "Basic {}",
        aws_core::base64::encode(b"AWS:dz1.000000000000.1.00")
    );
    let got = w.at(super::HOST, "GET", "/v2/", Some(&bad), &[], b"").await;
    assert_eq!((got.status, got.code()), (403, "DENIED".to_owned()));

    let auth = w.login().await;
    assert_eq!(
        w.at(super::HOST, "GET", "/v2/", Some(&auth), &[], b"")
            .await
            .status,
        200
    );
    w.clock.advance(13 * 60 * 60 * 1000);
    let got = w
        .at(super::HOST, "GET", "/v2/", Some(&auth), &[], b"")
        .await;
    assert_eq!((got.status, got.code()), (403, "DENIED".to_owned()));
    assert!(String::from_utf8_lossy(&got.body).contains("expired"));
}

#[tokio::test]
async fn a_token_opens_its_own_account_only() {
    let w = World::new();
    let auth = w.login().await;
    let got = w
        .at(
            super::HOST,
            "GET",
            "/v2/111111111111/us-east-1/app/tags/list",
            Some(&auth),
            &[],
            b"",
        )
        .await;
    assert_eq!((got.status, got.code()), (403, "DENIED".to_owned()));
}

#[tokio::test]
async fn a_push_to_a_repository_ecr_does_not_hold_is_refused() {
    let w = World::new();
    let auth = w.login().await;
    let got = w
        .v2("POST", "ghost/blobs/uploads/", Some(&auth), &[], b"")
        .await;
    assert_eq!((got.status, got.code()), (404, "NAME_UNKNOWN".to_owned()));
    let got = w
        .v2(
            "PUT",
            "ghost/manifests/v1",
            Some(&auth),
            &[("Content-Type", doze_oci::OCI_MANIFEST)],
            b"{}",
        )
        .await;
    assert_eq!((got.status, got.code()), (404, "NAME_UNKNOWN".to_owned()));
}

#[tokio::test]
async fn a_pushed_image_is_pulled_listed_and_described() {
    let w = World::new();
    w.create("team/app").await;
    let auth = w.login().await;
    let (got, digest) = w.push(&auth, "team/app", "v1", "one").await;
    assert_eq!(got.status, 201, "{}", String::from_utf8_lossy(&got.body));
    let location = got.header("location").unwrap();
    assert!(
        location.starts_with(&format!("/v2/{ACCOUNT}/us-east-1/team/app/manifests/")),
        "{location}"
    );

    let pulled = w
        .v2(
            "GET",
            "team/app/manifests/v1",
            Some(&auth),
            &[("Accept", doze_oci::OCI_MANIFEST)],
            b"",
        )
        .await;
    assert_eq!(pulled.status, 200);
    assert_eq!(doze_oci::Digest::of(&pulled.body).to_string(), digest);
    let layer = pulled.json()["layers"][0]["digest"]
        .as_str()
        .unwrap()
        .to_owned();
    let blob = w
        .v2(
            "GET",
            &format!("team/app/blobs/{layer}"),
            Some(&auth),
            &[],
            b"",
        )
        .await;
    assert_eq!(
        (blob.status, blob.body.as_slice()),
        (200, b"layer of one".as_slice())
    );
    let head = w
        .v2(
            "HEAD",
            &format!("team/app/blobs/{layer}"),
            Some(&auth),
            &[],
            b"",
        )
        .await;
    assert_eq!((head.status, head.body.len()), (200, 0));

    let tags = w
        .v2("GET", "team/app/tags/list", Some(&auth), &[], b"")
        .await
        .json();
    assert_eq!(
        tags,
        json!({"name": format!("{ACCOUNT}/us-east-1/team/app"), "tags": ["v1"]})
    );

    let described = w
        .ok("DescribeImages", json!({"repositoryName": "team/app"}))
        .await;
    let image = &described["imageDetails"][0];
    assert_eq!(image["imageDigest"], digest);
    assert_eq!(image["imageTags"], json!(["v1"]));
    assert_eq!(image["imageManifestMediaType"], doze_oci::OCI_MANIFEST);
    assert!(image["imageSizeInBytes"].as_i64().unwrap() > 0);
    assert!(image["lastRecordedPullTime"].is_number(), "{image}");
    let listed = w
        .ok("ListImages", json!({"repositoryName": "team/app"}))
        .await;
    assert_eq!(
        listed["imageIds"],
        json!([{"imageDigest": digest, "imageTag": "v1"}])
    );
    let got = w
        .ok(
            "BatchGetImage",
            json!({"repositoryName": "team/app", "imageIds": [{"imageTag": "v1"}]}),
        )
        .await;
    assert_eq!(
        doze_oci::Digest::of(
            got["images"][0]["imageManifest"]
                .as_str()
                .unwrap()
                .as_bytes()
        )
        .to_string(),
        digest
    );

    let catalog = w
        .at(super::HOST, "GET", "/v2/_catalog", Some(&auth), &[], b"")
        .await
        .json();
    assert_eq!(
        catalog,
        json!({"repositories": [format!("{ACCOUNT}/us-east-1/team/app")]})
    );
}

#[tokio::test]
async fn the_host_form_reaches_the_same_repository() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    let (got, digest) = w.push(&auth, "app", "v1", "one").await;
    assert_eq!(got.status, 201);
    let host = "000000000000.dkr.ecr.us-east-1.aws.shop.doze";
    let pulled = w
        .at(host, "GET", "/v2/app/manifests/v1", Some(&auth), &[], b"")
        .await;
    assert_eq!(doze_oci::Digest::of(&pulled.body).to_string(), digest);
    let tags = w
        .at(host, "GET", "/v2/app/tags/list", Some(&auth), &[], b"")
        .await
        .json();
    assert_eq!(tags, json!({"name": "app", "tags": ["v1"]}));
    let challenge = w.at(host, "GET", "/v2/", None, &[], b"").await;
    assert!(
        challenge
            .header("www-authenticate")
            .unwrap()
            .contains("https://000000000000.dkr.ecr.")
    );
}

#[tokio::test]
async fn an_immutable_tag_is_not_moved() {
    let w = World::new();
    w.ok(
        "CreateRepository",
        json!({"repositoryName": "app", "imageTagMutability": "IMMUTABLE"}),
    )
    .await;
    let auth = w.login().await;
    let (first, _) = w.push(&auth, "app", "v1", "one").await;
    assert_eq!(first.status, 201);
    let (again, _) = w.push(&auth, "app", "v1", "one").await;
    assert_eq!(again.status, 201, "the same image again is not a move");
    let (moved, _) = w.push(&auth, "app", "v1", "two").await;
    assert_eq!(
        (moved.status, moved.code()),
        (400, "TAG_INVALID".to_owned())
    );
    let (other, _) = w.push(&auth, "app", "v2", "two").await;
    assert_eq!(other.status, 201);

    // The same rule through the API.
    let manifest = w
        .ok(
            "BatchGetImage",
            json!({"repositoryName": "app", "imageIds": [{"imageTag": "v2"}]}),
        )
        .await;
    let text = manifest["images"][0]["imageManifest"].as_str().unwrap();
    let code = w
        .err(
            "PutImage",
            json!({"repositoryName": "app", "imageManifest": text, "imageTag": "v1"}),
        )
        .await;
    assert_eq!(code, "ImageTagAlreadyExistsException");
}

#[tokio::test]
async fn a_mutable_tag_moves_and_the_old_image_stays_untagged() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    let (_, one) = w.push(&auth, "app", "latest", "one").await;
    let (_, two) = w.push(&auth, "app", "latest", "two").await;
    let ids = w.ok("ListImages", json!({"repositoryName": "app"})).await["imageIds"].clone();
    let ids = ids.as_array().unwrap();
    assert!(ids.contains(&json!({"imageDigest": one})), "{ids:?}");
    assert!(
        ids.contains(&json!({"imageDigest": two, "imageTag": "latest"})),
        "{ids:?}"
    );
    let untagged = w
        .ok(
            "DescribeImages",
            json!({"repositoryName": "app", "filter": {"tagStatus": "UNTAGGED"}}),
        )
        .await;
    assert_eq!(untagged["imageDetails"][0]["imageDigest"], one);
    // Still pullable by digest, as on ECR.
    assert_eq!(
        w.v2(
            "GET",
            &format!("app/manifests/{one}"),
            Some(&auth),
            &[],
            b""
        )
        .await
        .status,
        200
    );
}

#[tokio::test]
async fn put_image_tags_an_image_and_the_registry_serves_the_tag() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    let (_, digest) = w.push(&auth, "app", "v1", "one").await;
    let manifest = w
        .ok(
            "BatchGetImage",
            json!({"repositoryName": "app", "imageIds": [{"imageDigest": digest}]}),
        )
        .await;
    let text = manifest["images"][0]["imageManifest"]
        .as_str()
        .unwrap()
        .to_owned();
    let put = w
        .ok(
            "PutImage",
            json!({"repositoryName": "app", "imageManifest": text, "imageTag": "stable"}),
        )
        .await;
    assert_eq!(
        put["image"]["imageId"],
        json!({"imageDigest": digest, "imageTag": "stable"})
    );
    let pulled = w
        .v2("GET", "app/manifests/stable", Some(&auth), &[], b"")
        .await;
    assert_eq!(doze_oci::Digest::of(&pulled.body).to_string(), digest);
    let code = w
        .err(
            "PutImage",
            json!({"repositoryName": "app", "imageManifest": text, "imageTag": "stable"}),
        )
        .await;
    assert_eq!(code, "ImageAlreadyExistsException");
    let missing = r#"{"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json","config":{"mediaType":"application/vnd.oci.image.config.v1+json","digest":"sha256:0000000000000000000000000000000000000000000000000000000000000000","size":2},"layers":[]}"#;
    assert_eq!(
        w.err(
            "PutImage",
            json!({"repositoryName": "app", "imageManifest": missing, "imageTag": "x"})
        )
        .await,
        "LayersNotFoundException"
    );
}

#[tokio::test]
async fn a_deleted_image_is_gone_from_the_registry() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    w.push(&auth, "app", "v1", "one").await;
    w.push(&auth, "app", "v2", "two").await;
    let done = w.ok("BatchDeleteImage", json!({"repositoryName": "app", "imageIds": [{"imageTag": "v1"}, {"imageTag": "nope"}]})).await;
    assert_eq!(done["imageIds"].as_array().unwrap().len(), 1);
    assert_eq!(done["failures"][0]["failureCode"], "ImageNotFound");
    assert_eq!(
        w.v2("GET", "app/manifests/v1", Some(&auth), &[], b"")
            .await
            .status,
        404
    );
    assert_eq!(
        w.v2("GET", "app/manifests/v2", Some(&auth), &[], b"")
            .await
            .status,
        200
    );

    // A delete through the registry API is recorded too.
    let got = w
        .ok("DescribeImages", json!({"repositoryName": "app"}))
        .await;
    let digest = got["imageDetails"][0]["imageDigest"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        w.v2(
            "DELETE",
            &format!("app/manifests/{digest}"),
            Some(&auth),
            &[],
            b""
        )
        .await
        .status,
        202
    );
    let got = w
        .ok("DescribeImages", json!({"repositoryName": "app"}))
        .await;
    assert_eq!(got["imageDetails"], json!([]));
    let blob = w
        .v2(
            "DELETE",
            &format!("app/blobs/{digest}"),
            Some(&auth),
            &[],
            b"",
        )
        .await;
    assert_eq!(blob.status, 405);
}

#[tokio::test]
async fn an_image_is_written_as_an_archive_an_engine_loads() {
    use aws_containers::Images;
    let w = World::new();
    w.create("team/app").await;
    let auth = w.login().await;
    let (got, digest) = w.push(&auth, "team/app", "v1", "one").await;
    assert_eq!(got.status, 201);
    let out = w.dir.path().join("app.tar");
    let name = format!("{HOST}/{ACCOUNT}/us-east-1/team/app:v1");
    assert!(w.ecr.owns(&name));
    assert!(!w.ecr.owns("alpine:3"));
    let loaded = w.ecr.archive(&name, "linux/arm64", &out).await.unwrap();
    assert_eq!(loaded.as_deref(), Some(name.as_str()));
    let files = crate::export::untar(&std::fs::read(&out).unwrap());
    let get = |n: &str| {
        files
            .iter()
            .find(|(f, _)| f == n)
            .map(|(_, b)| b.clone())
            .unwrap_or_else(|| panic!("{n}"))
    };
    let docker: Value = serde_json::from_slice(&get("manifest.json")).unwrap();
    assert_eq!(docker[0]["RepoTags"], json!([name]));
    let index: Value = serde_json::from_slice(&get("index.json")).unwrap();
    assert_eq!(index["manifests"][0]["digest"], digest.as_str());
    assert_eq!(
        index["manifests"][0]["annotations"]["io.containerd.image.name"],
        name.as_str()
    );
    let config_path = docker[0]["Config"].as_str().unwrap();
    let config: Value = serde_json::from_slice(&get(config_path)).unwrap();
    assert_eq!(config["seed"], "one");
    assert_eq!(
        get(docker[0]["Layers"][0].as_str().unwrap()),
        b"layer of one"
    );
    get("oci-layout");
    get(&format!(
        "blobs/sha256/{}",
        digest.trim_start_matches("sha256:")
    ));
    let missing = w
        .ecr
        .archive(
            &format!("{HOST}/{ACCOUNT}/us-east-1/team/app:v9"),
            "linux/arm64",
            &out,
        )
        .await
        .unwrap();
    assert_eq!(missing, None);
}
