//! The control plane: repositories, their settings, tags and policies, login tokens, and what is not served.

use serde_json::json;

use super::{ACCOUNT, World};

#[tokio::test]
async fn a_repository_is_made_described_and_deleted() {
    let w = World::new();
    let made = w.create("team/app").await;
    let repo = &made["repository"];
    assert_eq!(repo["repositoryName"], "team/app");
    assert_eq!(repo["registryId"], ACCOUNT);
    assert_eq!(
        repo["repositoryArn"],
        "arn:aws:ecr:us-east-1:000000000000:repository/team/app"
    );
    assert_eq!(
        repo["repositoryUri"],
        "localhost:4566/000000000000/us-east-1/team/app"
    );
    assert_eq!(repo["imageTagMutability"], "MUTABLE");
    assert_eq!(
        w.err("CreateRepository", json!({"repositoryName": "team/app"}))
            .await,
        "RepositoryAlreadyExistsException"
    );
    assert_eq!(
        w.err("CreateRepository", json!({"repositoryName": "Team"}))
            .await,
        "InvalidParameterException"
    );

    w.create("other").await;
    let all = w.ok("DescribeRepositories", json!({})).await;
    assert_eq!(all["repositories"].as_array().unwrap().len(), 2);
    let one = w
        .ok(
            "DescribeRepositories",
            json!({"repositoryNames": ["other"]}),
        )
        .await;
    assert_eq!(one["repositories"][0]["repositoryName"], "other");
    let missing = w
        .err("DescribeRepositories", json!({"repositoryNames": ["nope"]}))
        .await;
    assert_eq!(missing, "RepositoryNotFoundException");

    w.ok("DeleteRepository", json!({"repositoryName": "other"}))
        .await;
    assert_eq!(
        w.err("DeleteRepository", json!({"repositoryName": "other"}))
            .await,
        "RepositoryNotFoundException"
    );
}

#[tokio::test]
async fn settings_tags_and_policies_are_kept() {
    let w = World::new();
    w.ok(
        "CreateRepository",
        json!({"repositoryName": "app", "imageTagMutability": "IMMUTABLE", "imageScanningConfiguration": {"scanOnPush": true},
               "tags": [{"Key": "team", "Value": "web"}]}),
    )
    .await;
    let arn = "arn:aws:ecr:us-east-1:000000000000:repository/app";
    let tags = w
        .ok("ListTagsForResource", json!({"resourceArn": arn}))
        .await;
    assert_eq!(tags["tags"], json!([{"Key": "team", "Value": "web"}]));
    w.ok(
        "TagResource",
        json!({"resourceArn": arn, "tags": [{"Key": "env", "Value": "dev"}]}),
    )
    .await;
    w.ok(
        "UntagResource",
        json!({"resourceArn": arn, "tagKeys": ["team"]}),
    )
    .await;
    let tags = w
        .ok("ListTagsForResource", json!({"resourceArn": arn}))
        .await;
    assert_eq!(tags["tags"], json!([{"Key": "env", "Value": "dev"}]));

    w.ok(
        "PutImageTagMutability",
        json!({"repositoryName": "app", "imageTagMutability": "MUTABLE"}),
    )
    .await;
    w.ok(
        "PutImageScanningConfiguration",
        json!({"repositoryName": "app", "imageScanningConfiguration": {"scanOnPush": false}}),
    )
    .await;
    let repo = &w
        .ok("DescribeRepositories", json!({"repositoryNames": ["app"]}))
        .await["repositories"][0];
    assert_eq!(repo["imageTagMutability"], "MUTABLE");
    assert_eq!(repo["imageScanningConfiguration"]["scanOnPush"], false);

    assert_eq!(
        w.err("GetRepositoryPolicy", json!({"repositoryName": "app"}))
            .await,
        "RepositoryPolicyNotFoundException"
    );
    let policy = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":"*","Action":["ecr:BatchGetImage"]}]}"#;
    w.ok(
        "SetRepositoryPolicy",
        json!({"repositoryName": "app", "policyText": policy}),
    )
    .await;
    let got = w
        .ok("GetRepositoryPolicy", json!({"repositoryName": "app"}))
        .await;
    assert_eq!(
        got["policyText"],
        "{\n  \"Version\" : \"2012-10-17\",\n  \"Statement\" : [ {\n    \"Effect\" : \"Allow\",\n    \"Principal\" : \"*\",\n    \"Action\" : \"ecr:BatchGetImage\"\n  } ]\n}"
    );
    w.ok("DeleteRepositoryPolicy", json!({"repositoryName": "app"}))
        .await;
    assert_eq!(
        w.err("GetRepositoryPolicy", json!({"repositoryName": "app"}))
            .await,
        "RepositoryPolicyNotFoundException"
    );
}

#[tokio::test]
async fn a_login_token_is_aws_and_a_password_that_lasts_twelve_hours() {
    let w = World::new();
    let got = w.ok("GetAuthorizationToken", json!({})).await;
    let data = &got["authorizationData"][0];
    let token = aws_core::base64::decode(data["authorizationToken"].as_str().unwrap()).unwrap();
    let token = String::from_utf8(token).unwrap();
    assert!(token.starts_with("AWS:"), "{token}");
    assert_eq!(data["proxyEndpoint"], "http://localhost:4566");
    let expires = data["expiresAt"].as_f64().unwrap();
    assert!(
        (expires - (super::START as f64 / 1000.0 + 12.0 * 3600.0)).abs() < 1.0,
        "{expires}"
    );
}

#[tokio::test]
async fn a_repository_with_images_is_deleted_only_when_forced() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    let (got, _) = w.push(&auth, "app", "v1", "one").await;
    assert_eq!(got.status, 201);
    assert_eq!(
        w.err("DeleteRepository", json!({"repositoryName": "app"}))
            .await,
        "RepositoryNotEmptyException"
    );
    w.ok(
        "DeleteRepository",
        json!({"repositoryName": "app", "force": true}),
    )
    .await;
    assert_eq!(
        w.v2("GET", "app/manifests/v1", Some(&auth), &[], b"")
            .await
            .status,
        404
    );
}

#[tokio::test]
async fn what_is_not_built_is_not_served() {
    let w = World::new();
    for op in [
        "StartImageScan",
        "StartReplicationBackfill",
        "CreatePullThroughCacheRule",
        "InitiateLayerUpload",
    ] {
        assert!(!w.serves(op), "{op}");
    }
    for op in [
        "CreateRepository",
        "PutImage",
        "GetAuthorizationToken",
        "GetLifecyclePolicyPreview",
    ] {
        assert!(w.serves(op), "{op}");
    }
}

#[tokio::test]
async fn data_usage_counts_repositories_and_a_reset_removes_them() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    w.push(&auth, "app", "v1", "one").await;
    let usage = aws_wire::storage::Storage::usage(&w.ecr).await.unwrap();
    assert_eq!(usage.resources.len(), 1);
    assert_eq!(usage.resources[0].items, 1);
    assert!(usage.resources[0].bytes > 0);
    let done = aws_wire::storage::Storage::reset(&w.ecr, false)
        .await
        .unwrap();
    assert_eq!(done.items, 1);
    assert_eq!(
        w.err("DescribeRepositories", json!({"repositoryNames": ["app"]}))
            .await,
        "RepositoryNotFoundException"
    );
    assert!(!w.dir.path().join("ecr/registry/us-east-1").exists());
}
