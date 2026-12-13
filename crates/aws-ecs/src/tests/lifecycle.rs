//! A task's life against the server's: a reset takes every task with it (containers, records, the cluster's network), and the
//! resume after a start stops only what an earlier run left, never a task this run started. Each also twice.

use std::time::Duration;

use aws_containers::fake::FakeImage;
use aws_wire::storage::Storage;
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

/// Waits (up to 20 s) until the task's `lastStatus` on `ecs` is `want`; the task.
async fn until_on(w: &World, ecs: &crate::Ecs, task: &str, want: &str) -> Value {
    for _ in 0..200 {
        let got = w
            .run_on(
                ecs,
                "DescribeTasks",
                &json!({"cluster": "shop", "tasks": [task]}),
            )
            .await
            .unwrap();
        let t = got["tasks"][0].clone();
        if t["lastStatus"] == want {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{task} never reached {want}");
}

async fn run_on(w: &World, ecs: &crate::Ecs, def: &str) -> String {
    let out = w
        .run_on(
            ecs,
            "RunTask",
            &json!({"cluster": "shop", "taskDefinition": def}),
        )
        .await
        .unwrap();
    assert_eq!(out["failures"], json!([]), "{out}");
    out["tasks"][0]["taskArn"].as_str().unwrap().to_owned()
}

/// A cluster `shop`, a long-running definition `web`, a task of it and a service of one task, all running.
async fn running(w: &World) -> String {
    w.fake().add_image("web:1", sh("sleep 30"));
    w.ok("CreateCluster", json!({"clusterName": "shop"})).await;
    w.register("web", "web:1").await;
    let arn = run_on(w, &w.ecs, "web").await;
    until_on(w, &w.ecs, &arn, "RUNNING").await;
    w.ok(
        "CreateService",
        json!({"cluster": "shop", "serviceName": "api", "taskDefinition": "web", "desiredCount": 1}),
    )
    .await;
    for _ in 0..200 {
        if w.fake().running().len() == 2 {
            return arn;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the service's task never ran");
}

#[tokio::test]
async fn a_reset_stops_every_task_and_leaves_nothing_behind() {
    let w = World::with_engine().await;
    let arn = running(&w).await;
    let net = w.fake().containers().into_values().next().unwrap()["HostConfig"]["NetworkMode"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(w.fake().network_named(&net).is_some());
    let counted = w.ecs.reset(true).await.unwrap();
    // A family and a cluster, two tasks and a service.
    assert_eq!(counted.items, 5, "{counted:?}");
    assert_eq!(w.fake().running().len(), 2, "a dry run stops nothing");
    let done = w.ecs.reset(false).await.unwrap();
    assert_eq!(done.items, 5);
    assert!(
        w.fake().running().is_empty(),
        "every task's containers stopped"
    );
    assert!(w.fake().containers().is_empty(), "and removed");
    assert!(
        w.fake().network_named(&net).is_none(),
        "the cluster's network goes"
    );
    // The cluster went with the rest; made again, it has no tasks and no services of before.
    w.ok("CreateCluster", json!({"clusterName": "shop"})).await;
    let gone = w
        .ok("DescribeTasks", json!({"cluster": "shop", "tasks": [arn]}))
        .await;
    assert_eq!(gone["tasks"], json!([]), "{gone}");
    assert_eq!(
        w.ok("ListTasks", json!({"cluster": "shop"})).await["taskArns"],
        json!([])
    );
    assert_eq!(
        w.ok("ListServices", json!({"cluster": "shop"})).await["serviceArns"],
        json!([])
    );
    // Nothing comes back: no service is left to start a task again.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(w.fake().running().is_empty());
    let again = w.ecs.reset(false).await.unwrap();
    assert_eq!(
        again.items, 1,
        "a second reset finds only the cluster made again"
    );
    assert_eq!(
        w.ecs.reset(false).await.unwrap().items,
        0,
        "and a third nothing"
    );
}

#[tokio::test]
async fn a_task_started_before_the_resume_ran_is_left_running() {
    let w = World::with_engine().await;
    let earlier = running(&w).await;
    // A restart: the same directory, a new server. A client's RunTask reaches it before its resume does.
    let again = w.reopen();
    w.fake().add_image("job:1", sh("sleep 30"));
    w.run_on(
        &again,
        "RegisterTaskDefinition",
        &json!({"family": "job", "containerDefinitions": [{"name": "job", "image": "job:1", "memory": 64}]}),
    )
    .await
    .unwrap();
    let mine = run_on(&w, &again, "job").await;
    until_on(&w, &again, &mine, "RUNNING").await;
    again.resume().await;
    again.resume().await;
    let t = until_on(&w, &again, &earlier, "STOPPED").await;
    assert_eq!(t["stopCode"], "TerminationNotice");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let got = w
        .run_on(
            &again,
            "DescribeTasks",
            &json!({"cluster": "shop", "tasks": [mine]}),
        )
        .await
        .unwrap();
    assert_eq!(got["tasks"][0]["lastStatus"], "RUNNING", "{got}");
    let jobs = w
        .fake()
        .containers()
        .into_values()
        .filter(|c| c["Image"] == "job:1")
        .count();
    assert_eq!(jobs, 1, "no second copy of the task was started");
    w.run_on(
        &again,
        "StopTask",
        &json!({"cluster": "shop", "task": mine}),
    )
    .await
    .unwrap();
    until_on(&w, &again, &mine, "STOPPED").await;
}
