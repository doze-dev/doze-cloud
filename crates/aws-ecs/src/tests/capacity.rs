//! Capacity providers, a cluster's use of them, and the container instances a cluster does not have.

use serde_json::json;

use super::World;

#[tokio::test]
async fn the_built_in_providers_are_there_and_one_made_is_kept() {
    let w = World::new();
    let built_in = w
        .ok(
            "DescribeCapacityProviders",
            json!({"capacityProviders": ["FARGATE", "mine"]}),
        )
        .await;
    assert_eq!(built_in["capacityProviders"][0]["type"], "FARGATE");
    assert_eq!(
        built_in["failures"],
        json!([{"arn": "mine", "reason": "The specified capacity provider does not exist. Specify a valid name or ARN and try again."}])
    );
    let made = w
        .ok(
            "CreateCapacityProvider",
            json!({"name": "mine", "autoScalingGroupProvider": {"autoScalingGroupArn": "arn:aws:autoscaling:us-east-1:000000000000:autoScalingGroup:x:autoScalingGroupName/g"},
                "tags": [{"key": "team", "value": "a"}]}),
        )
        .await;
    let arn = "arn:aws:ecs:us-east-1:000000000000:capacity-provider/mine";
    assert_eq!(made["capacityProvider"]["capacityProviderArn"], arn);
    let tags = w
        .ok("ListTagsForResource", json!({"resourceArn": arn}))
        .await;
    assert_eq!(tags["tags"], json!([{"key": "team", "value": "a"}]));
    let changed = w
        .ok(
            "UpdateCapacityProvider",
            json!({"name": "mine", "autoScalingGroupProvider": {"managedScaling": {"status": "DISABLED"}}}),
        )
        .await;
    let asg = &changed["capacityProvider"]["autoScalingGroupProvider"];
    assert_eq!(asg["managedScaling"]["status"], "DISABLED");
    assert!(
        asg["autoScalingGroupArn"].is_string(),
        "what was not named stays"
    );
    let again = w.reopen();
    let read = w
        .run_on(&again, "DescribeCapacityProviders", &json!({}))
        .await
        .unwrap();
    assert_eq!(read["capacityProviders"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn a_cluster_names_only_providers_that_are_there() {
    let w = World::new();
    w.ok("CreateCluster", json!({})).await;
    let put = w
        .ok(
            "PutClusterCapacityProviders",
            json!({"cluster": "default", "capacityProviders": ["FARGATE"],
                "defaultCapacityProviderStrategy": [{"capacityProvider": "FARGATE", "weight": 1}]}),
        )
        .await;
    assert_eq!(put["cluster"]["attachmentsStatus"], "UPDATE_IN_PROGRESS");
    let read = w
        .ok("DescribeClusters", json!({"include": ["ATTACHMENTS"]}))
        .await;
    assert_eq!(read["clusters"][0]["attachmentsStatus"], "UPDATE_COMPLETE");
    let (_, message) = w
        .err(
            "PutClusterCapacityProviders",
            json!({"cluster": "default", "capacityProviders": ["FARGATE"],
                "defaultCapacityProviderStrategy": [{"capacityProvider": "FARGATE_SPOT", "weight": 1}]}),
        )
        .await;
    assert!(
        message.contains("not associated with the cluster"),
        "{message}"
    );
    let (_, message) = w
        .err(
            "PutClusterCapacityProviders",
            json!({"cluster": "default", "capacityProviders": ["nope"], "defaultCapacityProviderStrategy": []}),
        )
        .await;
    assert!(message.contains("was not found"), "{message}");
}

#[tokio::test]
async fn a_provider_a_cluster_uses_is_not_deleted() {
    let w = World::new();
    w.ok(
        "CreateCapacityProvider",
        json!({"name": "mine", "autoScalingGroupProvider": {"autoScalingGroupArn": "g"}}),
    )
    .await;
    w.ok(
        "CreateCluster",
        json!({"clusterName": "c", "capacityProviders": ["mine"]}),
    )
    .await;
    let named = json!({"capacityProvider": "mine"});
    let (code, _) = w.err("DeleteCapacityProvider", named.clone()).await;
    assert_eq!(code, "ClientException");
    w.ok("DeleteCluster", json!({"cluster": "c"})).await;
    w.ok("DeleteCapacityProvider", named.clone()).await;
    let (_, message) = w.err("DeleteCapacityProvider", named).await;
    assert_eq!(message, "Failed to get info for provided CapacityProvider");
}

#[tokio::test]
async fn a_cluster_has_no_container_instances() {
    let w = World::new();
    w.ok("CreateCluster", json!({})).await;
    let listed = w.ok("ListContainerInstances", json!({})).await;
    assert_eq!(listed["containerInstanceArns"], json!([]));
    let id = "0".repeat(32);
    let got = w
        .ok(
            "DescribeContainerInstances",
            json!({"containerInstances": [id]}),
        )
        .await;
    assert_eq!(
        got["failures"],
        json!([{"arn": format!("arn:aws:ecs:us-east-1:000000000000:container-instance/{id}"), "reason": "MISSING"}])
    );
    let (_, message) = w
        .err(
            "DescribeContainerInstances",
            json!({"containerInstances": ["short"]}),
        )
        .await;
    assert_eq!(message, "instanceId length should be one of [32,36]");
    let (code, _) = w
        .err("ListContainerInstances", json!({"cluster": "nope"}))
        .await;
    assert_eq!(code, "ClusterNotFoundException");
}

#[tokio::test]
async fn a_task_id_has_a_length() {
    let w = World::new();
    w.ok("CreateCluster", json!({})).await;
    let (_, message) = w.err("DescribeTasks", json!({"tasks": ["short"]})).await;
    assert_eq!(message, "taskId length should be one of [32,36]");
    let id = "0".repeat(32);
    let got = w.ok("DescribeTasks", json!({"tasks": [id]})).await;
    assert_eq!(
        got["failures"][0]["arn"],
        format!("arn:aws:ecs:us-east-1:000000000000:task/{id}")
    );
    let (_, message) = w.err("StopTask", json!({"task": id})).await;
    assert_eq!(message, "The referenced task was not found");
}
