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
    assert!(one["taskDefinition"].get("networkMode").is_none());
    assert!(one["taskDefinition"].get("requiresAttributes").is_none());
    assert!(one.get("tags").is_none(), "no tags given, none answered");
    assert_eq!(
        one["taskDefinition"]["compatibilities"],
        json!(["EXTERNAL", "EC2"])
    );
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
        json!(["EC2", "MANAGED_INSTANCES", "FARGATE"])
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

#[tokio::test]
async fn deregistering_says_when_from_the_next_answer_on() {
    let w = World::new();
    w.register("web", "x").await;
    let named = json!({"taskDefinition": "web:1"});
    let first = w.ok("DeregisterTaskDefinition", named.clone()).await;
    assert_eq!(first["taskDefinition"]["status"], "INACTIVE");
    assert!(first["taskDefinition"].get("deregisteredAt").is_none());
    let again = w.ok("DeregisterTaskDefinition", named.clone()).await;
    assert!(again["taskDefinition"]["deregisteredAt"].is_number());
    let read = w.ok("DescribeTaskDefinition", named).await;
    assert!(read["taskDefinition"]["deregisteredAt"].is_number());
    assert_eq!(read["tags"], json!([]));
}

#[tokio::test]
async fn revisions_are_paged_by_the_one_the_last_page_ended_on() {
    let w = World::new();
    for _ in 0..3 {
        w.register("web", "x").await;
    }
    let first = w.ok("ListTaskDefinitions", json!({"maxResults": 2})).await;
    assert_eq!(first["nextToken"], "web::0000000002");
    let second = w
        .ok(
            "ListTaskDefinitions",
            json!({"maxResults": 2, "nextToken": first["nextToken"]}),
        )
        .await;
    assert_eq!(
        second["taskDefinitionArns"],
        json!([format!("{ARN}/web:3")])
    );
    assert!(second.get("nextToken").is_none());
    let down = w
        .ok(
            "ListTaskDefinitions",
            json!({"maxResults": 2, "sort": "DESC"}),
        )
        .await;
    assert_eq!(down["nextToken"], "web::0000000002");
    let rest = w
        .ok(
            "ListTaskDefinitions",
            json!({"sort": "DESC", "nextToken": down["nextToken"]}),
        )
        .await;
    assert_eq!(rest["taskDefinitionArns"], json!([format!("{ARN}/web:1")]));
    let (code, message) = w
        .err("ListTaskDefinitions", json!({"nextToken": "not-a-token"}))
        .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        ("ClientException", "Invalid nextToken.")
    );
    let (_, message) = w
        .err("ListTaskDefinitions", json!({"maxResults": 101}))
        .await;
    assert_eq!(message, "Max results can not be greater than 100");
}

#[tokio::test]
async fn a_role_given_by_name_is_kept_as_its_arn() {
    let w = World::new();
    let made = w
        .ok(
            "RegisterTaskDefinition",
            json!({"family": "r", "taskRoleArn": "app-role", "executionRoleArn": "arn:aws:iam::123456789012:role/exec",
                "containerDefinitions": [{"name": "a", "image": "x", "memory": 16}]}),
        )
        .await;
    let d = &made["taskDefinition"];
    assert_eq!(d["taskRoleArn"], "arn:aws:iam::000000000000:role/app-role");
    assert_eq!(d["executionRoleArn"], "arn:aws:iam::123456789012:role/exec");
    assert_eq!(
        d["requiresAttributes"],
        json!([{"name": "com.amazonaws.ecs.capability.task-iam-role"}])
    );
}
