//! A store an earlier doze-cloud made opens on this one.

use doze_store::Db;
use serde_json::json;

use super::World;
use super::held_settings::restart;

/// From 0.3.11 to 0.3.13 ECR's file held repositories and images only. The store makes its tables when it makes the file, so
/// a table added since is not there.
#[tokio::test]
async fn a_store_from_before_registry_settings_opens() {
    let mut w = World::new();
    let tables = ["repositories", "images"];
    Db::open(&w.dir.path().join("ecr"), crate::core::FILE, &tables)
        .unwrap()
        .close();

    w.ok("CreateRepository", json!({"repositoryName": "app"}))
        .await;
    let policy = json!({"Version": "2012-10-17", "Statement": [{"Sid": "keep", "Effect": "Allow",
        "Principal": {"AWS": "arn:aws:iam::111111111111:root"}, "Action": ["ecr:ReplicateImage"],
        "Resource": "arn:aws:ecr:us-east-1:000000000000:repository/*"}]});
    w.ok(
        "PutRegistryPolicy",
        json!({"policyText": policy.to_string()}),
    )
    .await;

    restart(&mut w).await;
    let kept = w.ok("GetRegistryPolicy", json!({})).await["policyText"].clone();
    assert!(kept.as_str().unwrap().contains("ecr:ReplicateImage"));
    let repos = w.ok("DescribeRepositories", json!({})).await;
    assert_eq!(repos["repositories"][0]["repositoryName"], "app");
}
