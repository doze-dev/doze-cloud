use serde_json::json;

use super::World;

#[tokio::test]
async fn a_cluster_is_made_described_listed_and_deleted() {
    let w = World::new();
    let made = w
        .ok(
            "CreateCluster",
            json!({"clusterName": "orders", "tags": [{"key": "team", "value": "a"}]}),
        )
        .await;
    let arn = "arn:aws:ecs:us-east-1:000000000000:cluster/orders";
    assert_eq!(made["cluster"]["clusterArn"], arn);
    assert_eq!(made["cluster"]["status"], "ACTIVE");
    assert_eq!(made["cluster"]["tags"][0]["key"], "team");
    assert_eq!(
        made["cluster"]["settings"][0],
        json!({"name": "containerInsights", "value": "disabled"})
    );
    // Again is the same cluster.
    let again = w
        .ok("CreateCluster", json!({"clusterName": "orders"}))
        .await;
    assert_eq!(again["cluster"]["clusterArn"], arn);

    let listed = w.ok("ListClusters", json!({})).await;
    assert_eq!(listed["clusterArns"], json!([arn]));
    let got = w
        .ok("DescribeClusters", json!({"clusters": ["orders", "nope"]}))
        .await;
    assert_eq!(got["clusters"][0]["clusterName"], "orders");
    assert_eq!(
        got["clusters"][0]["tags"],
        json!([]),
        "tags only when asked"
    );
    assert_eq!(
        got["clusters"][0]["settings"],
        json!([]),
        "settings only when asked"
    );
    assert!(got["clusters"][0].get("attachments").is_none());
    assert_eq!(got["failures"][0]["reason"], "MISSING");
    let tagged = w
        .ok(
            "DescribeClusters",
            json!({"clusters": [arn], "include": ["TAGS"]}),
        )
        .await;
    assert_eq!(tagged["clusters"][0]["tags"][0]["value"], "a");

    let updated = w
        .ok(
            "UpdateClusterSettings",
            json!({"cluster": "orders", "settings": [{"name": "containerInsights", "value": "enabled"}]}),
        )
        .await;
    assert_eq!(updated["cluster"]["settings"][0]["value"], "enabled");

    let gone = w.ok("DeleteCluster", json!({"cluster": "orders"})).await;
    assert_eq!(gone["cluster"]["status"], "INACTIVE");
    assert_eq!(
        w.ok("ListClusters", json!({})).await["clusterArns"],
        json!([])
    );
    // Deleted again: answered as it is. One that was never made is not found, and a deleted one is not changed.
    let again = w.ok("DeleteCluster", json!({"cluster": "orders"})).await;
    assert_eq!(again["cluster"]["status"], "INACTIVE");
    assert_eq!(again["cluster"]["attachments"], json!([]));
    let (code, _) = w.err("DeleteCluster", json!({"cluster": "never"})).await;
    assert_eq!(code, "ClusterNotFoundException");
    let (code, message) = w
        .err(
            "UpdateClusterSettings",
            json!({"cluster": "orders", "settings": []}),
        )
        .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        ("ClientException", "Cluster orders is not in ACTIVE state")
    );
    // Described still, as INACTIVE.
    let got = w
        .ok("DescribeClusters", json!({"clusters": ["orders"]}))
        .await;
    assert_eq!(got["clusters"][0]["status"], "INACTIVE");
    // Made again: ACTIVE.
    let back = w
        .ok("CreateCluster", json!({"clusterName": "orders"}))
        .await;
    assert_eq!(back["cluster"]["status"], "ACTIVE");
}

#[tokio::test]
async fn names_are_checked_lists_are_paged_and_records_survive_a_restart() {
    let w = World::new();
    let (code, _) = w.err("CreateCluster", json!({"clusterName": "a.b"})).await;
    assert_eq!(code, "InvalidParameterException");
    let def = w.ok("CreateCluster", json!({})).await;
    assert_eq!(def["cluster"]["clusterName"], "default");
    for n in ["b", "c"] {
        w.ok("CreateCluster", json!({"clusterName": n})).await;
    }
    let first = w.ok("ListClusters", json!({"maxResults": 2})).await;
    assert_eq!(first["clusterArns"].as_array().unwrap().len(), 2);
    let token = first["nextToken"].as_str().unwrap();
    let second = w
        .ok("ListClusters", json!({"maxResults": 2, "nextToken": token}))
        .await;
    assert_eq!(second["clusterArns"].as_array().unwrap().len(), 1);
    assert!(second.get("nextToken").is_none());

    w.ok(
        "TagResource",
        json!({"resourceArn": "arn:aws:ecs:us-east-1:000000000000:cluster/b", "tags": [{"key": "k", "value": "v"}]}),
    )
    .await;
    let again = w.reopen();
    let listed = w
        .run_on(
            &again,
            "ListTagsForResource",
            &json!({"resourceArn": "arn:aws:ecs:us-east-1:000000000000:cluster/b"}),
        )
        .await
        .unwrap();
    assert_eq!(listed["tags"], json!([{"key": "k", "value": "v"}]));
}

#[tokio::test]
async fn what_is_built_and_what_is_not() {
    let w = World::new();
    for op in [
        "CreateCluster",
        "RegisterTaskDefinition",
        "DeleteTaskDefinitions",
        "TagResource",
    ] {
        assert!(w.serves(op), "{op}");
    }
    for op in ["PutAccountSetting", "PutAttributes"] {
        assert!(!w.serves(op), "{op}");
    }
}

#[tokio::test]
async fn what_a_cluster_is_given_is_checked() {
    let w = World::new();
    let cases = [
        (
            json!({"clusterName": "a b"}),
            "Cluster name must match ^[a-zA-Z0-9\\-_]{1,255}$, but was a b",
        ),
        (
            json!({"settings": [{"name": "containerInsights", "value": "sometimes"}]}),
            "Invalid setting 'value'",
        ),
        (
            json!({"tags": [{"key": "a", "value": "1"}, {"key": "a", "value": "2"}]}),
            "Multiple tags contain the same key.",
        ),
        (
            json!({"tags": [{"key": "aws:mine", "value": "1"}]}),
            "Tag key must not start with aws:",
        ),
    ];
    for (request, said) in cases {
        let (code, message) = w.err("CreateCluster", request).await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            ("InvalidParameterException", said)
        );
    }
    assert_eq!(
        w.ok("ListClusters", json!({})).await["clusterArns"],
        json!([])
    );
}

#[tokio::test]
async fn statistics_count_by_launch_type_when_asked_for() {
    let w = World::new();
    w.ok("CreateCluster", json!({})).await;
    w.register("web", "x").await;
    w.ok(
        "CreateService",
        json!({"serviceName": "web", "taskDefinition": "web", "desiredCount": 0}),
    )
    .await;
    let plain = w.ok("DescribeClusters", json!({})).await;
    assert_eq!(plain["clusters"][0]["statistics"], json!([]));
    let got = w
        .ok("DescribeClusters", json!({"include": ["STATISTICS"]}))
        .await;
    let listed = got["clusters"][0]["statistics"].as_array().unwrap();
    assert_eq!(listed.len(), 16);
    assert_eq!(
        listed[0],
        json!({"name": "runningEC2TasksCount", "value": "0"})
    );
    assert_eq!(
        listed[8],
        json!({"name": "activeEC2ServiceCount", "value": "1"})
    );
    assert_eq!(
        listed[15],
        json!({"name": "drainingManagedInstancesServiceCount", "value": "0"})
    );
}
