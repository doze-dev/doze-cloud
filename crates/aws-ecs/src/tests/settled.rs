//! What follows an answer of the actor (`aws-actor`): its save is waited for and its effects carried out on a task ECS owns, so a
//! caller that goes away loses only its reply; a save that failed is acted on by nobody and the region's actor is opened again
//! from what is on disk.

use serde_json::{Value, json};

use super::World;
use crate::core::{Core, Request, TestHook};

async fn on_actor(w: &World, hook: impl FnOnce(&Core) + Send + 'static) {
    w.ecs
        .ask("us-east-1", Request::Test(TestHook(Box::new(hook))))
        .await
        .unwrap();
}

/// Holds ECS's writer: every save after this waits until the sender is dropped.
#[cfg(unix)]
async fn hold(w: &World) -> std::sync::mpsc::Sender<()> {
    let (release, wait) = std::sync::mpsc::channel::<()>();
    on_actor(w, move |core| {
        let (started, running) = std::sync::mpsc::channel::<()>();
        drop(core.db.as_ref().unwrap().submit_op(Box::new(move |_| {
            started.send(()).ok();
            wait.recv().ok();
            Ok(())
        })));
        running.recv().unwrap();
    })
    .await;
    release
}

fn names(listed: &Value) -> Vec<String> {
    listed["clusterArns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().rsplit('/').next().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_change_that_could_not_be_saved_is_forgotten_and_the_next_one_is_saved() {
    let w = World::new();
    w.ok("CreateCluster", json!({"clusterName": "kept"})).await;
    on_actor(&w, |core| core.db.as_ref().unwrap().fail_next_write()).await;
    let (_, message) = w.err("CreateCluster", json!({"clusterName": "lost"})).await;
    assert!(message.contains("could not save"), "{message}");
    assert_eq!(
        names(&w.ok("ListClusters", json!({})).await),
        ["kept"],
        "what was not saved is not shown"
    );
    w.ok("CreateCluster", json!({"clusterName": "after"})).await;
    let mut listed = names(&w.ok("ListClusters", json!({})).await);
    listed.sort();
    assert_eq!(listed, ["after", "kept"], "the next change is saved");
    // And it is on disk: a restart shows the same.
    let again = w.reopen();
    let mut reread = names(&w.run_on(&again, "ListClusters", &json!({})).await.unwrap());
    reread.sort();
    assert_eq!(reread, ["after", "kept"]);
}

#[cfg(unix)]
#[tokio::test]
async fn a_task_runs_though_its_caller_went_away_while_it_was_being_saved() {
    let w = World::with_engine().await;
    w.fake().add_image(
        "job:1",
        aws_containers::fake::FakeImage {
            arch: if cfg!(target_arch = "aarch64") {
                "arm64"
            } else {
                "amd64"
            }
            .into(),
            entrypoint: vec!["/bin/sh".into(), "-c".into(), "sleep 30".into()],
        },
    );
    w.ok("CreateCluster", json!({})).await;
    w.register("job", "job:1").await;
    let release = hold(&w).await;
    // The actor answers at once; the save waits behind the held writer, and the caller gives up meanwhile.
    let request = json!({"taskDefinition": "job"});
    let call = w.run_on(&w.ecs, "RunTask", &request);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(300), call)
            .await
            .is_err()
    );
    drop(release);
    for _ in 0..200 {
        let listed = w.ok("ListTasks", json!({})).await;
        if let Some(arn) = listed["taskArns"][0].as_str() {
            let t = w.ok("DescribeTasks", json!({"tasks": [arn]})).await;
            if t["tasks"][0]["lastStatus"] == "RUNNING" {
                assert_eq!(w.fake().running().len(), 1);
                return;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!(
        "the task never ran: {}",
        w.ok(
            "DescribeTasks",
            json!({"tasks": w.ok("ListTasks", json!({})).await["taskArns"]})
        )
        .await
    );
}
