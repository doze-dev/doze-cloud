//! Tasks on the fake engine: a container is a host process, so a task's life (start, exit, stop, health) is real.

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

/// Waits (up to 20 s) until the task's `lastStatus` is `want`; the task.
async fn until(w: &World, task: &str, want: &str) -> Value {
    for _ in 0..200 {
        let cluster = task.rsplit('/').nth(1).unwrap();
        let got = w
            .ok(
                "DescribeTasks",
                json!({"cluster": cluster, "tasks": [task]}),
            )
            .await;
        let t = got["tasks"][0].clone();
        if t["lastStatus"] == want {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{task} never reached {want}");
}

async fn run(w: &World, def: &str) -> String {
    let out = w.ok("RunTask", json!({"taskDefinition": def})).await;
    assert_eq!(out["failures"], json!([]), "{out}");
    out["tasks"][0]["taskArn"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_task_runs_its_containers_and_stops_when_the_essential_one_exits() {
    let w = World::with_engine().await;
    w.fake()
        .add_image("job:1", sh("echo working; sleep 0.3; exit 3"));
    w.ok("CreateCluster", json!({})).await;
    w.ok(
        "RegisterTaskDefinition",
        json!({"family": "job", "containerDefinitions": [{"name": "main", "image": "job:1", "memory": 64}]}),
    )
    .await;
    let arn = run(&w, "job").await;
    let t = until(&w, &arn, "STOPPED").await;
    assert_eq!(t["stopCode"], "EssentialContainerExited");
    assert_eq!(t["stoppedReason"], "Essential container in task exited");
    assert_eq!(t["containers"][0]["exitCode"], 3);
    assert!(
        t["containers"][0]["runtimeId"]
            .as_str()
            .is_some_and(|r| !r.is_empty())
    );
    assert!(
        t["startedAt"].is_number() && t["stoppedAt"].is_number(),
        "{t}"
    );
    assert!(
        w.fake().containers().is_empty(),
        "a stopped task's containers are removed"
    );
    let listed = w.ok("ListTasks", json!({"desiredStatus": "STOPPED"})).await;
    assert_eq!(listed["taskArns"], json!([arn]));
}

#[tokio::test]
async fn a_stop_ends_a_long_running_task_and_says_who_stopped_it() {
    let w = World::with_engine().await;
    w.fake().add_image("web:1", sh("sleep 30"));
    w.ok("CreateCluster", json!({})).await;
    w.ok(
        "RegisterTaskDefinition",
        json!({"family": "web", "containerDefinitions": [{"name": "web", "image": "web:1", "memory": 64}]}),
    )
    .await;
    let arn = run(&w, "web").await;
    until(&w, &arn, "RUNNING").await;
    assert_eq!(w.fake().running().len(), 1);
    let stopped = w
        .ok("StopTask", json!({"task": arn, "reason": "deploying"}))
        .await;
    assert_eq!(stopped["task"]["desiredStatus"], "STOPPED");
    let t = until(&w, &arn, "STOPPED").await;
    assert_eq!(
        (t["stopCode"].as_str(), t["stoppedReason"].as_str()),
        (Some("UserInitiated"), Some("deploying"))
    );
    assert!(w.fake().running().is_empty());
}

#[tokio::test]
async fn an_image_no_one_has_fails_the_task_to_start_with_the_pull_error() {
    let w = World::with_engine().await;
    w.ok("CreateCluster", json!({})).await;
    w.ok(
        "RegisterTaskDefinition",
        json!({"family": "gone", "containerDefinitions": [{"name": "x", "image": "nowhere/none:1", "memory": 64}]}),
    )
    .await;
    let arn = run(&w, "gone").await;
    let t = until(&w, &arn, "STOPPED").await;
    assert_eq!(t["stopCode"], "TaskFailedToStart");
    assert!(
        t["stoppedReason"]
            .as_str()
            .unwrap()
            .starts_with("CannotPullContainerError"),
        "{t}"
    );
}

#[tokio::test]
async fn containers_start_after_what_they_depend_on_and_get_the_environment() {
    let w = World::with_engine().await;
    let out = w.dir.path().join("order.txt");
    let o = out.display();
    w.fake()
        .add_image("init:1", sh(&format!("echo init >> {o}")));
    w.fake().add_image(
        "app:1",
        sh(&format!(
            "echo \"app $GREETING $AWS_REGION\" >> {o}; sleep 30"
        )),
    );
    w.ok("CreateCluster", json!({})).await;
    w.ok(
        "RegisterTaskDefinition",
        json!({"family": "two", "containerDefinitions": [
            {"name": "app", "image": "app:1", "memory": 64, "environment": [{"name": "GREETING", "value": "hello"}],
             "dependsOn": [{"containerName": "init", "condition": "SUCCESS"}]},
            {"name": "init", "image": "init:1", "memory": 64, "essential": false}
        ]}),
    )
    .await;
    let arn = run(&w, "two").await;
    let t = until(&w, &arn, "RUNNING").await;
    // RUNNING says the app's process started, not that its first line is written: under load the file is read too soon.
    let mut written = String::new();
    for _ in 0..100 {
        written = std::fs::read_to_string(&out).unwrap_or_default();
        if written.contains("app ") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(written, "init\napp hello us-east-1\n");
    let init_of = |t: &Value| {
        t["containers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "init")
            .unwrap()
            .clone()
    };
    // The app starts once the runner sees init succeed; the task's record of init's exit comes from the engine's watch, which
    // under load lands after the task is RUNNING.
    let mut t = t;
    for _ in 0..100 {
        if !init_of(&t)["exitCode"].is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        t = until(&w, &arn, "RUNNING").await;
    }
    assert_eq!(init_of(&t)["exitCode"], 0, "{t}");
    w.ok("StopTask", json!({"task": arn})).await;
    until(&w, &arn, "STOPPED").await;
}

#[tokio::test]
async fn bridge_tasks_join_the_clusters_network_under_their_container_names() {
    let w = World::with_engine().await;
    w.fake().add_image("svc:1", sh("sleep 30"));
    w.ok("CreateCluster", json!({"clusterName": "shop"})).await;
    w.ok(
        "RegisterTaskDefinition",
        json!({"family": "svc", "networkMode": "bridge", "containerDefinitions": [
            {"name": "api", "image": "svc:1", "memory": 64, "portMappings": [{"containerPort": 8080}]}]}),
    )
    .await;
    let out = w
        .ok(
            "RunTask",
            json!({"cluster": "shop", "taskDefinition": "svc"}),
        )
        .await;
    let arn = out["tasks"][0]["taskArn"].as_str().unwrap().to_owned();
    let t = until(&w, &arn, "RUNNING").await;
    let bound = &t["containers"][0]["networkBindings"][0];
    assert_eq!(
        (bound["containerPort"].as_i64(), bound["hostPort"].as_i64()),
        (Some(8080), Some(8080)),
        "{t}"
    );
    let made = w.fake().containers();
    let create = made.values().next().unwrap();
    let net = create["HostConfig"]["NetworkMode"].as_str().unwrap();
    assert!(
        net.starts_with("doze-ecs-") && net.ends_with("-shop"),
        "{net}"
    );
    assert_eq!(
        create["NetworkingConfig"]["EndpointsConfig"][net]["Aliases"],
        json!(["api"])
    );
    w.ok("StopTask", json!({"cluster": "shop", "task": arn}))
        .await;
    until(&w, &arn, "STOPPED").await;
}

#[tokio::test]
async fn a_restart_stops_the_tasks_an_earlier_run_left_running() {
    let w = World::with_engine().await;
    w.fake().add_image("web:1", sh("sleep 30"));
    w.ok("CreateCluster", json!({})).await;
    w.ok(
        "RegisterTaskDefinition",
        json!({"family": "web", "containerDefinitions": [{"name": "web", "image": "web:1", "memory": 64}]}),
    )
    .await;
    let arn = run(&w, "web").await;
    until(&w, &arn, "RUNNING").await;
    let again = w.reopen();
    again.resume().await;
    let got = w
        .run_on(&again, "DescribeTasks", &json!({"tasks": [arn]}))
        .await
        .unwrap();
    assert_eq!(got["tasks"][0]["lastStatus"], "STOPPED");
    assert_eq!(got["tasks"][0]["stopCode"], "TerminationNotice");
}

#[tokio::test]
async fn run_task_says_what_aws_says_of_a_bad_request() {
    let w = World::with_engine().await;
    w.ok("CreateCluster", json!({})).await;
    w.ok(
        "RegisterTaskDefinition",
        json!({"family": "vpc", "networkMode": "awsvpc", "requiresCompatibilities": ["FARGATE"], "cpu": "256", "memory": "512",
            "containerDefinitions": [{"name": "a", "image": "a:1"}]}),
    )
    .await;
    let (code, message) = w
        .err(
            "RunTask",
            json!({"taskDefinition": "vpc", "launchType": "FARGATE"}),
        )
        .await;
    assert_eq!(code, "InvalidParameterException");
    assert!(
        message.contains("Network Configuration must be provided"),
        "{message}"
    );
    let (code, _) = w.err("RunTask", json!({"taskDefinition": "nothing"})).await;
    assert_eq!(code, "ClientException");
    let (code, message) = w
        .err(
            "ExecuteCommand",
            json!({"task": "abc", "command": "sh", "interactive": true}),
        )
        .await;
    assert_eq!(code, "InvalidParameterException");
    assert!(message.contains("docker exec"), "{message}");
}

/// The `AWS_ENDPOINT_URL` a running task's container was created with.
async fn endpoint_given(w: &World) -> String {
    w.fake().add_image("svc:1", sh("sleep 5"));
    w.ok("CreateCluster", json!({})).await;
    w.register("svc", "svc:1").await;
    let arn = run(w, "svc").await;
    until(w, &arn, "RUNNING").await;
    let env = w.fake().containers().into_values().next().unwrap()["Env"].clone();
    let url = env
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .find_map(|e| e.strip_prefix("AWS_ENDPOINT_URL="))
        .unwrap()
        .to_owned();
    w.ok("StopTask", json!({"task": arn})).await;
    until(w, &arn, "STOPPED").await;
    url
}

#[tokio::test]
async fn a_task_reaches_an_advertised_loopback_address_at_its_port_not_the_private_one() {
    // Names off: doze's front at the advertised port, not the port the gateway listens on, which changes at every start. The
    // fake engine shares the host's network (as Docker Engine on Linux), and a task is on its cluster's bridge, where 127.0.0.1
    // would be the task: it is reached by the engine's gateway, named in the container's hosts.
    let w = World::advertising("http://127.0.0.1:4599").await;
    assert_eq!(endpoint_given(&w).await, "http://host.docker.internal:4599");
    // Nothing advertised (standalone): the port the gateway listens on.
    let w = World::with_engine().await;
    assert_eq!(endpoint_given(&w).await, "http://host.docker.internal:4566");
}

#[tokio::test]
async fn a_tasks_volumes_are_mounted_and_go_with_it_and_a_shared_one_stays() {
    let w = World::with_engine().await;
    w.fake().add_image("job:1", sh("sleep 30"));
    w.ok("CreateCluster", json!({})).await;
    w.ok(
        "RegisterTaskDefinition",
        json!({"family": "job", "volumes": [
            {"name": "site", "host": {"sourcePath": "/work/site"}},
            {"name": "scratch"},
            {"name": "cache", "dockerVolumeConfiguration": {"scope": "shared", "autoprovision": true}},
        ], "containerDefinitions": [{"name": "main", "image": "job:1", "memory": 64, "mountPoints": [
            {"sourceVolume": "site", "containerPath": "/app", "readOnly": true},
            {"sourceVolume": "scratch", "containerPath": "/tmp/work"},
            {"sourceVolume": "cache", "containerPath": "/cache"},
        ]}]}),
    )
    .await;
    let arn = run(&w, "job").await;
    until(&w, &arn, "RUNNING").await;
    let volumes = w.fake().volumes();
    let named = |end: &str| volumes.iter().find(|v| v.ends_with(end)).unwrap().clone();
    let (scratch, cache) = (named("-scratch"), named("-default-cache"));
    assert_eq!(volumes.len(), 2, "{volumes:?}");
    let made = w.fake().containers().into_values().next().unwrap();
    assert_eq!(
        made["HostConfig"]["Binds"],
        json!([
            "/work/site:/app:ro",
            format!("{cache}:/cache"),
            format!("{scratch}:/tmp/work")
        ])
    );
    w.ok("StopTask", json!({"task": arn})).await;
    until(&w, &arn, "STOPPED").await;
    assert_eq!(w.fake().volumes(), [cache]);
}
