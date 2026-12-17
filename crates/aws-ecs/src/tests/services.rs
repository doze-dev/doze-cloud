//! Services on the fake engine: the desired count kept, a rolling replace onto a new revision, a deletion that drains.

use std::time::Duration;

use aws_containers::fake::FakeImage;
use serde_json::{Value, json};

use super::World;

fn sh(script: &str) -> FakeImage {
    FakeImage {
        arch: if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "amd64"
        }
        .into(),
        entrypoint: vec!["/bin/sh".into(), "-c".into(), script.into()],
    }
}

async fn service(w: &World) -> Value {
    w.ok("DescribeServices", json!({"services": ["web"]})).await["services"][0].clone()
}

/// Waits (up to 20 s) until `check` holds for the service.
async fn until(w: &World, what: &str, check: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..200 {
        let s = service(w).await;
        if check(&s) {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the service never {what}: {}", service(w).await);
}

async fn running_defs(w: &World) -> Vec<String> {
    let arns = w.ok("ListTasks", json!({"serviceName": "web"})).await["taskArns"].clone();
    if arns.as_array().is_none_or(Vec::is_empty) {
        return Vec::new();
    }
    let got = w.ok("DescribeTasks", json!({"tasks": arns})).await;
    let mut defs: Vec<String> = got["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["lastStatus"] == "RUNNING")
        .map(|t| {
            t["taskDefinitionArn"]
                .as_str()
                .unwrap()
                .rsplit(':')
                .next()
                .unwrap()
                .to_owned()
        })
        .collect();
    defs.sort();
    defs
}

async fn setup(w: &World) {
    w.fake().add_image("web:1", sh("sleep 60"));
    w.fake().add_image("web:2", sh("sleep 60"));
    w.ok("CreateCluster", json!({})).await;
    for image in ["web:1", "web:2"] {
        w.ok(
            "RegisterTaskDefinition",
            json!({"family": "web", "containerDefinitions": [{"name": "web", "image": image, "memory": 64}]}),
        )
        .await;
    }
}

#[tokio::test]
async fn a_service_keeps_its_desired_count_and_replaces_a_task_that_stops() {
    let w = World::with_engine().await;
    setup(&w).await;
    let made = w
        .ok(
            "CreateService",
            json!({"serviceName": "web", "taskDefinition": "web:1", "desiredCount": 2}),
        )
        .await;
    assert_eq!(made["service"]["status"], "ACTIVE");
    let s = until(&w, "ran two tasks", |s| s["runningCount"] == 2).await;
    assert_eq!(s["deployments"][0]["rolloutState"], "COMPLETED", "{s}");
    assert!(
        s["events"][0]["message"]
            .as_str()
            .unwrap()
            .contains("has reached a steady state"),
        "{s}"
    );
    let cluster = w
        .ok("DescribeClusters", json!({"clusters": ["default"]}))
        .await;
    assert_eq!(cluster["clusters"][0]["activeServicesCount"], 1);
    // A task stopped from outside is replaced.
    let arns = w.ok("ListTasks", json!({"serviceName": "web"})).await["taskArns"].clone();
    w.ok("StopTask", json!({"task": arns[0]})).await;
    until(&w, "replaced the stopped task", |s| {
        s["runningCount"] == 2 && s["pendingCount"] == 0
    })
    .await;
    let after = w.ok("ListTasks", json!({"serviceName": "web"})).await["taskArns"].clone();
    assert!(!after.as_array().unwrap().contains(&arns[0]));
    // Scaled in.
    w.ok(
        "UpdateService",
        json!({"service": "web", "desiredCount": 1}),
    )
    .await;
    until(&w, "scaled in", |s| {
        s["runningCount"] == 1 && s["pendingCount"] == 0
    })
    .await;
}

#[tokio::test]
async fn a_new_revision_rolls_out_and_the_old_tasks_go() {
    let w = World::with_engine().await;
    setup(&w).await;
    w.ok(
        "CreateService",
        json!({"serviceName": "web", "taskDefinition": "web:1", "desiredCount": 2}),
    )
    .await;
    until(&w, "ran two tasks", |s| s["runningCount"] == 2).await;
    let updated = w
        .ok(
            "UpdateService",
            json!({"service": "web", "taskDefinition": "web:2"}),
        )
        .await;
    let deployments = updated["service"]["deployments"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(deployments.len(), 2, "{updated}");
    assert_eq!(deployments[0]["status"], "PRIMARY");
    let s = until(&w, "finished the deployment", |s| {
        s["deployments"].as_array().is_some_and(|d| d.len() == 1) && s["runningCount"] == 2
    })
    .await;
    assert!(s["taskDefinition"].as_str().unwrap().ends_with("web:2"));
    assert_eq!(running_defs(&w).await, ["2", "2"]);
}

#[tokio::test]
async fn deleting_a_service_drains_it_and_a_scaled_one_needs_force() {
    let w = World::with_engine().await;
    setup(&w).await;
    w.ok(
        "CreateService",
        json!({"serviceName": "web", "taskDefinition": "web:1", "desiredCount": 1}),
    )
    .await;
    until(&w, "ran a task", |s| s["runningCount"] == 1).await;
    let (code, _) = w.err("DeleteService", json!({"service": "web"})).await;
    assert_eq!(code, "InvalidParameterException");
    let (code, _) = w.err("DeleteCluster", json!({"cluster": "default"})).await;
    assert_eq!(code, "ClusterContainsServicesException");
    let gone = w
        .ok("DeleteService", json!({"service": "web", "force": true}))
        .await;
    assert_eq!(gone["service"]["status"], "DRAINING");
    // It is DRAINING until its tasks have stopped, and no shorter than the moment ECS takes.
    w.clock.advance(6_000);
    for _ in 0..200 {
        if w.fake().running().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    until(&w, "drained", |s| s["status"] == "INACTIVE").await;
    assert!(w.fake().running().is_empty());
    let listed = w.ok("ListServices", json!({})).await;
    assert_eq!(listed["serviceArns"], json!([]));
}

#[tokio::test]
async fn tasks_of_a_service_answer_by_its_name_on_the_cluster_network() {
    let w = World::with_engine().await;
    setup(&w).await;
    w.ok(
        "CreateService",
        json!({"serviceName": "web", "taskDefinition": "web:1", "desiredCount": 1}),
    )
    .await;
    until(&w, "ran a task", |s| s["runningCount"] == 1).await;
    let create = w.fake().containers().into_values().next().unwrap();
    let net = create["HostConfig"]["NetworkMode"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        create["NetworkingConfig"]["EndpointsConfig"][&net]["Aliases"],
        json!(["web", "web"])
    );
}

#[tokio::test]
async fn a_restart_starts_the_services_tasks_again() {
    let w = World::with_engine().await;
    setup(&w).await;
    w.ok(
        "CreateService",
        json!({"serviceName": "web", "taskDefinition": "web:1", "desiredCount": 1}),
    )
    .await;
    until(&w, "ran a task", |s| s["runningCount"] == 1).await;
    let again = w.reopen();
    again.resume().await;
    for _ in 0..200 {
        let s = w
            .run_on(&again, "DescribeServices", &json!({"services": ["web"]}))
            .await
            .unwrap();
        if s["services"][0]["runningCount"] == 1 {
            let stopped = w
                .run_on(&again, "ListTasks", &json!({"desiredStatus": "STOPPED"}))
                .await
                .unwrap();
            assert_eq!(
                stopped["taskArns"].as_array().unwrap().len(),
                1,
                "the earlier run's task is stopped"
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the service's task was not started again");
}
