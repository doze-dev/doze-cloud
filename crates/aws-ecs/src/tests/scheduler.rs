//! Services with nothing to run: what their answers show, how long a deployment and a deletion take, and what is refused.

use serde_json::{Value, json};

use super::World;

async fn world() -> World {
    let w = World::new();
    w.ok("CreateCluster", json!({})).await;
    w.register("web", "web:1").await;
    w.register("web", "web:2").await;
    w.ok(
        "CreateService",
        json!({"serviceName": "web", "taskDefinition": "web:1", "desiredCount": 0}),
    )
    .await;
    w
}

async fn service(w: &World) -> Value {
    w.ok("DescribeServices", json!({"services": ["web"]})).await["services"][0].clone()
}

#[tokio::test]
async fn a_new_service_shows_ecss_defaults_and_its_revision() {
    let w = world().await;
    let s = service(&w).await;
    assert_eq!(s["availabilityZoneRebalancing"], "ENABLED");
    assert_eq!(s["propagateTags"], "NONE");
    assert_eq!(s["createdBy"], "arn:aws:iam::000000000000:root");
    assert_eq!(s["deploymentConfiguration"]["strategy"], "ROLLING");
    let id = s["deployments"][0]["id"].as_str().unwrap();
    let number = id.strip_prefix("ecs-svc/").unwrap();
    assert_eq!(
        s["currentServiceRevisions"][0]["arn"],
        format!("arn:aws:ecs:us-east-1:000000000000:service-revision/default/web/{number}")
    );
    assert_eq!(
        s["deployments"][0]["rolloutStateReason"],
        format!("ECS deployment {id} in progress.")
    );
}

#[tokio::test]
async fn a_deployment_with_nothing_to_run_completes_a_moment_later() {
    let w = world().await;
    let updated = w
        .ok(
            "UpdateService",
            json!({"service": "web", "taskDefinition": "web:2"}),
        )
        .await;
    let both = updated["service"]["deployments"].as_array().unwrap();
    assert_eq!(both.len(), 2);
    assert_eq!(both[0]["rolloutState"], "IN_PROGRESS");
    assert_eq!(both[1]["status"], "ACTIVE");
    w.clock.advance(6_000);
    let settled = w.ok("UpdateService", json!({"service": "web"})).await;
    let one = settled["service"]["deployments"].as_array().unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0]["rolloutState"], "COMPLETED");
}

#[tokio::test]
async fn a_deleted_service_is_draining_for_a_moment_and_deleting_it_again_says_so() {
    let w = world().await;
    let gone = w.ok("DeleteService", json!({"service": "web"})).await;
    assert_eq!(gone["service"]["status"], "DRAINING");
    assert!(gone["service"].get("currentServiceRevisions").is_none());
    assert!(
        gone["service"]["deploymentConfiguration"]
            .get("bakeTimeInMinutes")
            .is_none()
    );
    let again = w.ok("DeleteService", json!({"service": "web"})).await;
    assert_eq!(again["service"]["status"], "DRAINING");
    let (code, message) = w
        .err(
            "UpdateService",
            json!({"service": "web", "desiredCount": 0}),
        )
        .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        ("ServiceNotActiveException", "Service was not ACTIVE.")
    );
    // With no task left to stop, its name is free at once.
    let back = w
        .ok(
            "CreateService",
            json!({"serviceName": "web", "taskDefinition": "web:1", "desiredCount": 0}),
        )
        .await;
    assert_eq!(back["service"]["status"], "ACTIVE");
}

#[tokio::test]
async fn service_requests_are_refused_in_awss_words() {
    let w = world().await;
    let cases = [
        (
            "CreateService",
            json!({"serviceName": "a b", "taskDefinition": "web"}),
            "InvalidParameterException",
            "ServiceName must match ^[a-zA-Z0-9\\-_]{1,255}$, but was a b",
        ),
        (
            "CreateService",
            json!({"serviceName": "api", "taskDefinition": "web", "desiredCount": -1}),
            "InvalidParameterException",
            "DesiredCount can not be lesser than 0",
        ),
        (
            "DeleteService",
            json!({"service": "nope"}),
            "ServiceNotFoundException",
            "",
        ),
        (
            "DescribeServices",
            json!({"services": []}),
            "InvalidParameterException",
            "Services cannot be empty",
        ),
        (
            "DescribeServices",
            json!({"services": ["a","b","c","d","e","f","g","h","i","j","k"]}),
            "InvalidParameterException",
            "service names can have at most 10 items.",
        ),
        (
            "ListServices",
            json!({"nextToken": "not-a-token"}),
            "InvalidParameterException",
            "token shorter than 48.",
        ),
        (
            "ListTasks",
            json!({"serviceName": "nope"}),
            "ServiceNotFoundException",
            "Service not found.",
        ),
    ];
    for (op, request, code, message) in cases {
        let got = w.err(op, request).await;
        assert_eq!(got, (code.to_owned(), message.to_owned()), "{op}");
    }
}

#[tokio::test]
async fn services_are_listed_in_pages_by_name() {
    let w = world().await;
    for name in ["api", "worker"] {
        w.ok(
            "CreateService",
            json!({"serviceName": name, "taskDefinition": "web", "desiredCount": 0}),
        )
        .await;
    }
    let first = w.ok("ListServices", json!({"maxResults": 2})).await;
    assert_eq!(first["serviceArns"].as_array().unwrap().len(), 2);
    assert!(first["nextToken"].as_str().unwrap().len() >= 48);
    let second = w
        .ok("ListServices", json!({"nextToken": first["nextToken"]}))
        .await;
    assert_eq!(
        second["serviceArns"],
        json!(["arn:aws:ecs:us-east-1:000000000000:service/default/worker"])
    );
}

#[tokio::test]
async fn a_services_deployments_are_read_as_resources() {
    let w = world().await;
    let listed = w
        .ok("ListServiceDeployments", json!({"service": "web"}))
        .await;
    let one = &listed["serviceDeployments"][0];
    assert_eq!(one["status"], "IN_PROGRESS");
    let arn = one["serviceDeploymentArn"].as_str().unwrap();
    let got = w
        .ok(
            "DescribeServiceDeployments",
            json!({"serviceDeploymentArns": [arn]}),
        )
        .await;
    assert_eq!(got["serviceDeployments"][0]["serviceDeploymentArn"], arn);
    let other =
        "arn:aws:ecs:us-east-1:000000000000:service-deployment/default/web/0000000000000000000";
    let missing = w
        .ok(
            "DescribeServiceDeployments",
            json!({"serviceDeploymentArns": [other]}),
        )
        .await;
    assert_eq!(
        missing["failures"],
        json!([{"arn": other, "reason": "MISSING"}])
    );
    let (code, message) = w
        .err(
            "DescribeServiceDeployments",
            json!({"serviceDeploymentArns": ["arn:aws:ecs:us-east-1:000000000000:service-deployment/a/x/y"]}),
        )
        .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (
            "InvalidParameterException",
            "The ServiceDeployment ARN is invalid."
        )
    );
}
