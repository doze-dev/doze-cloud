//! `PutImage`'s refusals and their order, against a content store that holds real blobs.

use serde_json::{Value, json};

use super::{ACCOUNT, World};

async fn refused(w: &World, request: Value) -> (String, String) {
    let e = w.run("PutImage", &request).await.err().unwrap();
    (e.code.to_string(), e.message)
}

fn put(manifest: &[u8], tag: &str) -> Value {
    json!({"repositoryName": "app", "imageTag": tag, "imageManifest": String::from_utf8_lossy(manifest),
           "imageManifestMediaType": doze_oci::OCI_MANIFEST})
}

#[tokio::test]
async fn a_tag_outside_ecrs_characters_is_refused_before_the_manifest_is_read() {
    let w = World::new();
    w.create("app").await;
    assert_eq!(
        refused(&w, put(b"not json", "a tag")).await,
        (
            "InvalidParameterException".to_owned(),
            "Invalid parameter at 'imageTag' failed to satisfy constraint: 'must satisfy regular expression '^[a-zA-Z0-9-_.]{1,300}$''"
                .to_owned()
        )
    );
}

#[tokio::test]
async fn a_manifest_that_cannot_be_read_is_invalid_json_syntax() {
    let w = World::new();
    w.create("app").await;
    for manifest in [&b"not json"[..], br#"{"schemaVersion":7}"#] {
        assert_eq!(
            refused(
                &w,
                json!({"repositoryName": "app", "imageTag": "v1", "imageManifest": String::from_utf8_lossy(manifest)})
            )
            .await,
            (
                "InvalidParameterException".to_owned(),
                "Invalid parameter at 'ImageManifest' failed to satisfy constraint: 'Invalid JSON syntax'".to_owned()
            )
        );
    }
}

#[tokio::test]
async fn missing_layers_are_named_and_said_before_an_immutable_tag() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    let one = w.manifest(&auth, "app", "one").await;
    w.ok("PutImage", put(&one, "v1")).await;
    w.ok(
        "PutImageTagMutability",
        json!({"repositoryName": "app", "imageTagMutability": "IMMUTABLE"}),
    )
    .await;

    let absent = "sha256:".to_owned() + &"d".repeat(64);
    let mut other: Value = serde_json::from_slice(&one).unwrap();
    other["config"]["digest"] = json!(absent);
    let other = other.to_string().into_bytes();
    let missing = (
        "LayersNotFoundException".to_owned(),
        format!(
            "Layers with digests '[{absent}]' required for pushing image into repository with name 'app' in the registry with id '{ACCOUNT}' do not exist"
        ),
    );
    assert_eq!(refused(&w, put(&other, "v2")).await, missing);
    assert_eq!(refused(&w, put(&other, "v1")).await, missing);

    let whole = w.manifest(&auth, "app", "whole").await;
    assert_eq!(
        refused(&w, put(&whole, "v1")).await.0,
        "ImageTagAlreadyExistsException"
    );
}

#[tokio::test]
async fn an_images_size_is_its_config_and_its_layers() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    let manifest = w.manifest(&auth, "app", "one").await;
    w.ok("PutImage", put(&manifest, "v1")).await;
    let read: Value = serde_json::from_slice(&manifest).unwrap();
    let size =
        read["config"]["size"].as_u64().unwrap() + read["layers"][0]["size"].as_u64().unwrap();
    let images = w
        .ok("DescribeImages", json!({"repositoryName": "app"}))
        .await;
    assert_eq!(images["imageDetails"][0]["imageSizeInBytes"], size);
}
