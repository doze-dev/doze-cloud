//! The registry's settings before and after they are set, and what is answered for an image's scan and replication.

use serde_json::json;

use super::{ACCOUNT, World};

#[tokio::test]
async fn a_registry_nobody_has_set_up_answers_ecrs_defaults() {
    let w = World::new();
    assert_eq!(
        w.ok("DescribeRegistry", json!({})).await,
        json!({"registryId": ACCOUNT, "replicationConfiguration": {"rules": []}})
    );
    assert_eq!(
        w.ok("GetRegistryScanningConfiguration", json!({})).await,
        json!({"registryId": ACCOUNT, "scanningConfiguration": {"scanType": "BASIC", "rules": []}})
    );
    assert_eq!(
        w.ok(
            "GetAccountSetting",
            json!({"name": "BASIC_SCAN_TYPE_VERSION"})
        )
        .await,
        json!({"name": "BASIC_SCAN_TYPE_VERSION", "value": "AWS_NATIVE"})
    );
    assert_eq!(
        w.err("GetAccountSetting", json!({"name": "NOT_A_SETTING"}))
            .await,
        "InvalidParameterException"
    );
    assert_eq!(
        w.err("GetRegistryPolicy", json!({})).await,
        "RegistryPolicyNotFoundException"
    );
    assert_eq!(
        w.err("GetSigningConfiguration", json!({})).await,
        "SigningConfigurationNotFoundException"
    );
}

#[tokio::test]
async fn what_is_set_is_answered_and_what_is_deleted_is_gone() {
    let w = World::new();
    let policy = json!({"Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Principal": "*", "Action": "ecr:ReplicateImage",
                        "Resource": "*"}]})
    .to_string();
    let put = w
        .ok("PutRegistryPolicy", json!({"policyText": policy}))
        .await;
    assert_eq!(w.ok("GetRegistryPolicy", json!({})).await, put);
    assert_eq!(w.ok("DeleteRegistryPolicy", json!({})).await, put);
    assert_eq!(
        w.err("DeleteRegistryPolicy", json!({})).await,
        "RegistryPolicyNotFoundException"
    );

    let signing = json!({"rules": [{"signingProfileArn": "arn:aws:signer:us-east-1:000000000000:/signing-profiles/app"}]});
    w.ok(
        "PutSigningConfiguration",
        json!({ "signingConfiguration": signing }),
    )
    .await;
    assert_eq!(
        w.ok("GetSigningConfiguration", json!({})).await["signingConfiguration"],
        signing
    );
    w.ok("DeleteSigningConfiguration", json!({})).await;
    assert_eq!(
        w.err("GetSigningConfiguration", json!({})).await,
        "SigningConfigurationNotFoundException"
    );

    w.ok(
        "PutAccountSetting",
        json!({"name": "BASIC_SCAN_TYPE_VERSION", "value": "CLAIR"}),
    )
    .await;
    assert_eq!(
        w.ok(
            "GetAccountSetting",
            json!({"name": "BASIC_SCAN_TYPE_VERSION"})
        )
        .await["value"],
        "CLAIR"
    );
    w.ok(
        "PutRegistryScanningConfiguration",
        json!({"scanType": "ENHANCED"}),
    )
    .await;
    assert_eq!(
        w.ok("GetRegistryScanningConfiguration", json!({})).await["scanningConfiguration"]["scanType"],
        "ENHANCED"
    );
    let replication =
        json!({"rules": [{"destinations": [{"region": "eu-west-1", "registryId": ACCOUNT}]}]});
    w.ok(
        "PutReplicationConfiguration",
        json!({ "replicationConfiguration": replication }),
    )
    .await;
    assert_eq!(
        w.ok("DescribeRegistry", json!({})).await["replicationConfiguration"],
        replication
    );
}

#[tokio::test]
async fn a_creation_template_is_made_changed_listed_and_deleted() {
    let w = World::new();
    let made = w
        .ok(
            "CreateRepositoryCreationTemplate",
            json!({"prefix": "team", "appliedFor": ["PULL_THROUGH_CACHE"], "description": "one"}),
        )
        .await;
    assert_eq!(
        made["repositoryCreationTemplate"]["imageTagMutability"],
        "MUTABLE"
    );
    assert_eq!(
        w.err(
            "CreateRepositoryCreationTemplate",
            json!({"prefix": "team", "appliedFor": ["REPLICATION"]})
        )
        .await,
        "TemplateAlreadyExistsException"
    );
    w.ok(
        "UpdateRepositoryCreationTemplate",
        json!({"prefix": "team", "description": "two"}),
    )
    .await;
    let listed = w.ok("DescribeRepositoryCreationTemplates", json!({})).await;
    assert_eq!(listed["registryId"], ACCOUNT);
    assert_eq!(
        listed["repositoryCreationTemplates"][0]["description"],
        "two"
    );
    assert_eq!(
        listed["repositoryCreationTemplates"][0]["appliedFor"],
        json!(["PULL_THROUGH_CACHE"])
    );
    w.ok(
        "DeleteRepositoryCreationTemplate",
        json!({"prefix": "team"}),
    )
    .await;
    assert_eq!(
        w.err(
            "DeleteRepositoryCreationTemplate",
            json!({"prefix": "team"})
        )
        .await,
        "TemplateNotFoundException"
    );
    assert_eq!(
        w.ok("DescribeRepositoryCreationTemplates", json!({})).await["repositoryCreationTemplates"],
        json!([])
    );
}

#[tokio::test]
async fn an_image_has_no_scan_and_is_replicated_nowhere() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    let (_, digest) = w.push(&auth, "app", "v1", "one").await;
    let asked = |tag: &str| json!({"repositoryName": "app", "imageId": {"imageTag": tag}});
    let e = w
        .run("DescribeImageScanFindings", &asked("v1"))
        .await
        .err()
        .unwrap();
    assert_eq!(&*e.code, "ScanNotFoundException");
    assert_eq!(
        e.message,
        format!(
            "Image scan does not exist for the image with '{{imageDigest:'null', imageTag:'v1'}}' in the repository with name 'app' in the registry with id '{ACCOUNT}'"
        )
    );
    assert_eq!(
        w.err("DescribeImageScanFindings", asked("nope")).await,
        "ImageNotFoundException"
    );
    assert_eq!(
        w.ok("DescribeImageReplicationStatus", asked("v1")).await,
        json!({"repositoryName": "app", "imageId": {"imageDigest": digest, "imageTag": "v1"}, "replicationStatuses": []})
    );
    assert_eq!(
        w.err(
            "DescribeImageReplicationStatus",
            json!({"repositoryName": "gone", "imageId": {"imageTag": "v1"}})
        )
        .await,
        "RepositoryNotFoundException"
    );
}
