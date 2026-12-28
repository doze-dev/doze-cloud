//! The code a saved record names is there: a sweep never takes it before the change that drops it is on disk, and a start brings back
//! what was in the trash.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use aws_core::base64;
use doze_runtime::{Ctx, Service as _, SystemClock, Tasks};
use serde_json::json;

use super::World;
use crate::core::{Answer, Ask, Core, Staged};

fn trees(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir.join("code"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect()
}

fn ctx(dir: &Path) -> Ctx {
    Ctx {
        dir: dir.to_path_buf(),
        idle: Duration::from_secs(300),
        tasks: Tasks::new(),
        clock: Arc::new(SystemClock),
        ext: None,
    }
}

/// A World whose function `app` was created an hour ago, stopped; its directory lives as long as the World.
async fn with_an_old_function() -> (World, PathBuf) {
    let w = World::new();
    w.create(
        "app",
        "python3.12",
        "app.handler",
        &[("app.py", b"one", 0o644)],
    )
    .await;
    let dir = w.dir().join("lambda");
    w.tasks.shutdown().await;
    let old = SystemTime::now() - Duration::from_secs(3600);
    for tree in trees(&dir) {
        // Only its age makes a sweep take it (Windows cannot set a directory's times this way, and leaves it).
        if let Ok(f) = std::fs::File::open(tree) {
            drop(f.set_modified(old));
        }
    }
    (w, dir)
}

#[tokio::test]
async fn code_is_kept_when_the_change_that_drops_it_is_not_saved() {
    let (w, dir) = with_an_old_function().await;
    let two = crate::zipread::build(&[("app.py", b"two", 0o644)]);
    let call =
        w.h.call(
            w.lambda_op("UpdateFunctionCode"),
            &json!({"FunctionName": "app", "ZipFile": base64::encode(&two)}),
        )
        .unwrap();
    let call = aws_wire::service::Call {
        caller: World::caller(),
        ..call
    };
    let mut core = Core::open_in(&dir, Arc::new(SystemClock), None).unwrap();
    let r = aws_wire::input::In::of(&aws_model_lambda::tables::TABLES, &call);
    let code = crate::code::stage(&dir, None, r.caller(), r).await.unwrap();
    let staged = Staged {
        code: Some(code),
        role: None,
    };
    core.db.as_ref().unwrap().fail_next_write();
    let ask = Ask::Call {
        call: Box::new(call),
        staged,
    };
    let Answer::Reply { durable, .. } = core.handle(ask).await else {
        panic!()
    };
    assert!(durable.unwrap().await.is_err());
    // Another call's sweep, before the actor has gone to rest over the failed save.
    core.sweep_code();
    core.close().await;
    let core = Core::open_in(&dir, Arc::new(SystemClock), None).unwrap();
    let id = core.functions.get("app").unwrap().latest.code.id.clone();
    let file = dir.join("code").join(id).join("root/app.py");
    assert_eq!(std::fs::read(file).unwrap(), b"one");
}

/// The other side: once the change is saved, the code it dropped goes.
#[tokio::test]
async fn code_goes_once_the_change_that_drops_it_is_saved() {
    let (first, dir) = with_an_old_function().await;
    let w = World::new();
    let theirs = w.dir().join("lambda");
    std::fs::create_dir_all(&theirs).unwrap();
    std::fs::rename(dir.join("lambda.redb"), theirs.join("lambda.redb")).unwrap();
    std::fs::rename(dir.join("code"), theirs.join("code")).unwrap();
    drop(first);
    let old = trees(&theirs).pop().unwrap();
    w.ok("DeleteFunction", json!({"FunctionName": "app"})).await;
    if cfg!(unix) {
        w.eventually("the old code is gone", || async { !old.exists() })
            .await;
    }
    w.stop().await;
}

#[tokio::test]
async fn code_in_the_trash_that_a_record_names_is_brought_back_at_start() {
    let (_w, dir) = with_an_old_function().await;
    let tree = trees(&dir).pop().unwrap();
    let trash = dir.join("code-trash");
    std::fs::create_dir_all(&trash).unwrap();
    std::fs::rename(&tree, trash.join(tree.file_name().unwrap())).unwrap();
    let core = Core::open(&ctx(&dir), "us-east-1").await.unwrap();
    assert_eq!(std::fs::read(tree.join("root/app.py")).unwrap(), b"one");
    core.close().await;
}

/// A power cut soon after a deploy: the record and the archive are on disk, the unpacked files are there by name and empty (their
/// bytes never left the cache), and the tree still says that it was not flushed.
#[tokio::test]
async fn code_a_power_cut_left_unflushed_is_unpacked_again_at_start() {
    let (_w, dir) = with_an_old_function().await;
    let tree = trees(&dir).pop().unwrap();
    std::fs::write(tree.join("root/app.py"), b"").unwrap();
    std::fs::write(tree.join("unflushed"), b"").unwrap();
    let core = Core::open(&ctx(&dir), "us-east-1").await.unwrap();
    assert_eq!(std::fs::read(tree.join("root/app.py")).unwrap(), b"one");
    core.close().await;
    for _ in 0..500 {
        if !tree.join("unflushed").exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the tree was never flushed");
}
