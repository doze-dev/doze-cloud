//! Task sets: only a service controlled from outside has them; they are kept, moved and described.

use serde_json::json;

use super::World;

#[tokio::test]
async fn an_external_services_task_sets_are_made_promoted_and_deleted() {
    let w = World::new();
    w.ok("CreateCluster", json!({})).await;
    w.register("web", "web:1").await;
    let made = w
        .ok(
            "CreateService",
            json!({"serviceName": "web", "deploymentController": {"type": "EXTERNAL"}}),
        )
        .await;
    assert_eq!(made["service"]["taskSets"], json!([]));
    assert!(made["service"].get("taskDefinition").is_none());
    let set = w
        .ok(
            "CreateTaskSet",
            json!({"cluster": "default", "service": "web", "taskDefinition": "web", "externalId": "blue"}),
        )
        .await;
    assert_eq!(set["taskSet"]["status"], "ACTIVE");
    let id = set["taskSet"]["id"].as_str().unwrap().to_owned();
    let (code, _) = w
        .err(
            "CreateTaskSet",
            json!({"cluster": "default", "service": "web", "taskDefinition": "web", "externalId": "blue"}),
        )
        .await;
    assert_eq!(code, "InvalidParameterException");
    let primary = w
        .ok(
            "UpdateServicePrimaryTaskSet",
            json!({"cluster": "default", "service": "web", "primaryTaskSet": id}),
        )
        .await;
    assert_eq!(primary["taskSet"]["status"], "PRIMARY");
    let scaled = w
        .ok(
            "UpdateTaskSet",
            json!({"cluster": "default", "service": "web", "taskSet": id, "scale": {"value": 25.0, "unit": "PERCENT"}}),
        )
        .await;
    assert_eq!(scaled["taskSet"]["scale"]["value"], 25.0);
    // They are on disk, and the service shows them.
    let again = w.reopen();
    let read = w
        .run_on(&again, "DescribeServices", &json!({"services": ["web"]}))
        .await
        .unwrap();
    assert_eq!(read["services"][0]["taskSets"][0]["id"], id);
    let (code, _) = w
        .err(
            "DeleteTaskSet",
            json!({"cluster": "default", "service": "web", "taskSet": id}),
        )
        .await;
    assert_eq!(code, "InvalidParameterException");
    w.ok(
        "DeleteTaskSet",
        json!({"cluster": "default", "service": "web", "taskSet": id, "force": true}),
    )
    .await;
    let (code, _) = w
        .err(
            "DescribeTaskSets",
            json!({"cluster": "default", "service": "web", "taskSets": [id]}),
        )
        .await;
    assert_eq!(code, "TaskSetNotFoundException");
}

#[tokio::test]
async fn task_sets_are_refused_where_ecs_refuses_them() {
    let w = World::new();
    w.ok("CreateCluster", json!({})).await;
    w.register("web", "web:1").await;
    w.ok(
        "CreateService",
        json!({"serviceName": "web", "taskDefinition": "web", "desiredCount": 0}),
    )
    .await;
    let cases = [
        (
            "CreateTaskSet",
            json!({"cluster": "default", "service": "web", "taskDefinition": "web"}),
            "InvalidParameterException",
            "Amazon ECS only supports task set management on services configured to use external deployment controllers.",
        ),
        (
            "CreateTaskSet",
            json!({"cluster": "default", "service": "nope", "taskDefinition": "web"}),
            "ServiceNotFoundException",
            "Service not found.",
        ),
        (
            "CreateTaskSet",
            json!({"cluster": "nope", "service": "web", "taskDefinition": "web"}),
            "ClusterNotFoundException",
            "Cluster not found.",
        ),
        (
            "DescribeTaskSets",
            json!({"cluster": "default", "service": "nope"}),
            "InvalidParameterException",
            "TaskSets cannot be empty.",
        ),
    ];
    for (op, request, code, message) in cases {
        let got = w.err(op, request).await;
        assert_eq!(got, (code.to_owned(), message.to_owned()), "{op}");
    }
}
