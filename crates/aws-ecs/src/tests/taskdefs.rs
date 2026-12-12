use serde_json::json;

use super::World;

const ARN: &str = "arn:aws:ecs:us-east-1:000000000000:task-definition";

#[tokio::test]
async fn revisions_count_up_and_a_family_names_its_latest_active_one() {
    let w = World::new();
    let one = w.register("web", "nginx:1").await;
    assert_eq!(one["taskDefinition"]["revision"], 1);
    assert_eq!(
        one["taskDefinition"]["taskDefinitionArn"],
        format!("{ARN}/web:1")
    );
    assert_eq!(one["taskDefinition"]["status"], "ACTIVE");
    assert_eq!(one["taskDefinition"]["networkMode"], "bridge");
    assert_eq!(one["taskDefinition"]["compatibilities"], json!(["EC2"]));
    assert_eq!(
        one["taskDefinition"]["containerDefinitions"][0]["essential"],
        true
    );
    w.register("web", "nginx:2").await;
    let got = w
        .ok("DescribeTaskDefinition", json!({"taskDefinition": "web"}))
        .await;
    assert_eq!(got["taskDefinition"]["revision"], 2);
    let first = w
        .ok(
            "DescribeTaskDefinition",
            json!({"taskDefinition": format!("{ARN}/web:1")}),
        )
        .await;
    assert_eq!(
        first["taskDefinition"]["containerDefinitions"][0]["image"],
        "nginx:1"
    );

    w.ok(
        "DeregisterTaskDefinition",
        json!({"taskDefinition": "web:2"}),
    )
    .await;
    let got = w
        .ok("DescribeTaskDefinition", json!({"taskDefinition": "web"}))
        .await;
    assert_eq!(got["taskDefinition"]["revision"], 1, "the latest ACTIVE");
    let inactive = w
        .ok("ListTaskDefinitions", json!({"status": "INACTIVE"}))
        .await;
    assert_eq!(
        inactive["taskDefinitionArns"],
        json!([format!("{ARN}/web:2")])
    );

    // Delete only once inactive; the number is not given again.
    let del = w
        .ok(
            "DeleteTaskDefinitions",
            json!({"taskDefinitions": ["web:1", "web:2"]}),
        )
        .await;
    assert_eq!(del["taskDefinitions"][0]["status"], "DELETE_IN_PROGRESS");
    assert_eq!(del["failures"][0]["arn"], "web:1");
    let three = w.register("web", "nginx:3").await;
    assert_eq!(three["taskDefinition"]["revision"], 3);
    let (code, _) = w
        .err("DescribeTaskDefinition", json!({"taskDefinition": "nope"}))
        .await;
    assert_eq!(code, "ClientException");
}

#[tokio::test]
async fn fargate_definitions_and_lists() {
    let w = World::new();
    let f = w
        .ok(
            "RegisterTaskDefinition",
            json!({
                "family": "api", "requiresCompatibilities": ["FARGATE"], "networkMode": "awsvpc", "cpu": "256", "memory": "512",
                "containerDefinitions": [{"name": "app", "image": "x", "portMappings": [{"containerPort": 8080}]}],
                "tags": [{"key": "t", "value": "1"}],
            }),
        )
        .await;
    assert_eq!(
        f["taskDefinition"]["compatibilities"],
        json!(["EC2", "FARGATE"])
    );
    assert_eq!(
        f["taskDefinition"]["containerDefinitions"][0]["portMappings"][0]["hostPort"],
        8080
    );
    assert_eq!(f["tags"][0]["key"], "t");
    let (code, msg) = w
        .err(
            "RegisterTaskDefinition",
            json!({"family": "bad", "requiresCompatibilities": ["FARGATE"], "cpu": "256", "memory": "512", "containerDefinitions": [{"name": "a", "image": "x"}]}),
        )
        .await;
    assert_eq!(code, "ClientException");
    assert!(msg.contains("awsvpc"), "{msg}");
    w.register("web", "x").await;
    w.register("web", "y").await;
    let fams = w.ok("ListTaskDefinitionFamilies", json!({})).await;
    assert_eq!(fams["families"], json!(["api", "web"]));
    let desc = w
        .ok(
            "ListTaskDefinitions",
            json!({"familyPrefix": "web", "sort": "DESC"}),
        )
        .await;
    assert_eq!(
        desc["taskDefinitionArns"],
        json!([format!("{ARN}/web:2"), format!("{ARN}/web:1")])
    );
    let tagged = w
        .ok(
            "DescribeTaskDefinition",
            json!({"taskDefinition": "api:1", "include": ["TAGS"]}),
        )
        .await;
    assert_eq!(tagged["tags"][0]["value"], "1");
    w.ok(
        "UntagResource",
        json!({"resourceArn": format!("{ARN}/api:1"), "tagKeys": ["t"]}),
    )
    .await;
    let none = w
        .ok(
            "ListTagsForResource",
            json!({"resourceArn": format!("{ARN}/api:1")}),
        )
        .await;
    assert_eq!(none["tags"], json!([]));
}
