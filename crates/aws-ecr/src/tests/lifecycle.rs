//! Lifecycle policies kept, previewed and applied: what they expire leaves the records and the registry.

use serde_json::json;

use super::World;

const KEEP_ONE_V: &str = r#"{"rules":[{"rulePriority":1,"description":"keep one v","selection":{"tagStatus":"tagged","tagPrefixList":["v"],"countType":"imageCountMoreThan","countNumber":1},"action":{"type":"expire"}}]}"#;
const UNTAGGED_AFTER_A_DAY: &str = r#"{"rules":[{"rulePriority":1,"selection":{"tagStatus":"untagged","countType":"sinceImagePushed","countUnit":"days","countNumber":1},"action":{"type":"expire"}}]}"#;

#[tokio::test]
async fn a_policy_is_kept_and_refused_when_wrong() {
    let w = World::new();
    w.create("app").await;
    assert_eq!(
        w.err("GetLifecyclePolicy", json!({"repositoryName": "app"}))
            .await,
        "LifecyclePolicyNotFoundException"
    );
    let bad = r#"{"rules":[{"rulePriority":1,"selection":{"tagStatus":"tagged","countType":"imageCountMoreThan","countNumber":1},"action":{"type":"expire"}}]}"#;
    let code = w
        .err(
            "PutLifecyclePolicy",
            json!({"repositoryName": "app", "lifecyclePolicyText": bad}),
        )
        .await;
    assert_eq!(code, "InvalidParameterException");
    w.ok(
        "PutLifecyclePolicy",
        json!({"repositoryName": "app", "lifecyclePolicyText": KEEP_ONE_V}),
    )
    .await;
    let got = w
        .ok("GetLifecyclePolicy", json!({"repositoryName": "app"}))
        .await;
    assert_eq!(got["lifecyclePolicyText"], KEEP_ONE_V);
    assert!(got["lastEvaluatedAt"].is_number());
    w.ok("DeleteLifecyclePolicy", json!({"repositoryName": "app"}))
        .await;
    assert_eq!(
        w.err("GetLifecyclePolicy", json!({"repositoryName": "app"}))
            .await,
        "LifecyclePolicyNotFoundException"
    );
}

#[tokio::test]
async fn a_push_past_the_count_expires_the_oldest() {
    let w = World::new();
    w.create("app").await;
    w.ok(
        "PutLifecyclePolicy",
        json!({"repositoryName": "app", "lifecyclePolicyText": KEEP_ONE_V}),
    )
    .await;
    let auth = w.login().await;
    w.push(&auth, "app", "v1", "one").await;
    w.clock.advance(1000);
    w.push(&auth, "app", "v2", "two").await;
    w.clock.advance(1000);
    w.push(&auth, "app", "dev", "three").await;
    let tags: Vec<String> = w
        .ok(
            "ListImages",
            json!({"repositoryName": "app", "filter": {"tagStatus": "TAGGED"}}),
        )
        .await["imageIds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["imageTag"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(tags.len(), 2, "{tags:?}");
    assert!(
        tags.contains(&"v2".to_owned()) && tags.contains(&"dev".to_owned()),
        "{tags:?}"
    );
    assert_eq!(
        w.v2("GET", "app/manifests/v1", Some(&auth), &[], b"")
            .await
            .status,
        404
    );
}

#[tokio::test]
async fn a_preview_shows_what_a_policy_would_expire_before_it_is_put() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    let (_, old) = w.push(&auth, "app", "latest", "one").await;
    w.push(&auth, "app", "latest", "two").await;
    w.days(2);
    let started = w
        .ok(
            "StartLifecyclePolicyPreview",
            json!({"repositoryName": "app", "lifecyclePolicyText": UNTAGGED_AFTER_A_DAY}),
        )
        .await;
    assert_eq!(started["status"], "IN_PROGRESS");
    let preview = w
        .ok(
            "GetLifecyclePolicyPreview",
            json!({"repositoryName": "app"}),
        )
        .await;
    assert_eq!(preview["status"], "COMPLETE");
    assert_eq!(preview["previewResults"][0]["imageDigest"], old);
    assert_eq!(preview["summary"]["expiringImageTotalCount"], 1);
    assert_eq!(
        w.ok("ListImages", json!({"repositoryName": "app"})).await["imageIds"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    w.ok(
        "PutLifecyclePolicy",
        json!({"repositoryName": "app", "lifecyclePolicyText": UNTAGGED_AFTER_A_DAY}),
    )
    .await;
    assert_eq!(
        w.ok("ListImages", json!({"repositoryName": "app"})).await["imageIds"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let auth = w.login().await; // the first token is two days old
    assert_eq!(
        w.v2(
            "GET",
            &format!("app/manifests/{old}"),
            Some(&auth),
            &[],
            b""
        )
        .await
        .status,
        404
    );
}

#[tokio::test]
async fn an_age_rule_expires_on_the_sweep_without_a_push() {
    let w = World::new();
    w.create("app").await;
    let auth = w.login().await;
    let (_, old) = w.push(&auth, "app", "latest", "one").await;
    w.push(&auth, "app", "latest", "two").await;
    w.ok(
        "PutLifecyclePolicy",
        json!({"repositoryName": "app", "lifecyclePolicyText": UNTAGGED_AFTER_A_DAY}),
    )
    .await;
    assert_eq!(
        w.ok("ListImages", json!({"repositoryName": "app"})).await["imageIds"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    w.days(2);
    // The first call after ten minutes sweeps before it is answered.
    let ids = w.ok("ListImages", json!({"repositoryName": "app"})).await;
    assert_eq!(ids["imageIds"].as_array().unwrap().len(), 1, "{ids}");
    let auth = w.login().await; // the first token is two days old
    assert_eq!(
        w.v2(
            "GET",
            &format!("app/manifests/{old}"),
            Some(&auth),
            &[],
            b""
        )
        .await
        .status,
        404
    );
}
