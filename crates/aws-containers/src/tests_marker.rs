//! The server's one handle and its one marker (`marker.rs`): each row of the marker's state table, and a lost engine forgotten
//! once whichever service lost it.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::fake::FakeEngine;
use crate::{About, Containers, RUN_LABEL, Settings};

fn engine_in(dir: &Path) -> FakeEngine {
    std::fs::create_dir_all(dir).unwrap();
    FakeEngine::start(dir).unwrap()
}

/// A server on `data` whose engine is at `socket`: a new run each time (its own run label).
fn server(data: &Path, socket: &Path) -> Containers {
    Containers::new(Settings {
        socket: socket.display().to_string(),
        instance: "local".into(),
        scope: "abc123".into(),
        marker: Some(data.join("containers-used")),
        ..Settings::default()
    })
}

fn listed(data: &Path) -> Vec<PathBuf> {
    crate::marker::read(&data.join("containers-used"))
        .into_iter()
        .collect()
}

/// A container an earlier run of `c`'s server left on `fake`.
fn left_by_earlier(c: &Containers, fake: &FakeEngine) -> String {
    let mut labels = c.owner_labels();
    labels.insert(RUN_LABEL.to_owned(), "1-1".to_owned());
    fake.add_stopped(&labels)
}

async fn started(c: &Containers) -> About {
    let about = c.engine().await.unwrap().about().clone();
    c.starting(&about);
    about
}

#[tokio::test]
async fn a_server_that_never_started_a_container_contacts_no_engine() {
    let dir = tempfile::tempdir().unwrap();
    let fake = engine_in(&dir.path().join("a"));
    let c = server(dir.path(), fake.socket());
    assert!(!c.ever_started());
    assert_eq!(c.sweep_leftovers().await, 0);
    assert_eq!(c.sweep_leftovers().await, 0, "twice: the same");
    assert!(fake.requests().is_empty(), "{:?}", fake.requests());
}

#[tokio::test]
async fn each_engine_started_on_is_listed_and_an_engine_switch_adds_the_second() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (
        engine_in(&dir.path().join("a")),
        engine_in(&dir.path().join("b")),
    );
    started(&server(dir.path(), a.socket())).await;
    let on_b = server(dir.path(), b.socket());
    started(&on_b).await;
    started(&on_b).await;
    assert_eq!(listed(dir.path()), [a.socket(), b.socket()]);
    assert!(on_b.ever_started());
}

#[tokio::test]
async fn a_sweep_empties_each_engine_and_drops_it_unless_this_run_started_on_it() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (
        engine_in(&dir.path().join("a")),
        engine_in(&dir.path().join("b")),
    );
    started(&server(dir.path(), a.socket())).await;
    started(&server(dir.path(), b.socket())).await;
    // A new run on B: it starts a container before its sweep runs (a client was quicker than the start).
    let now = server(dir.path(), b.socket());
    let (on_a, on_b) = (left_by_earlier(&now, &a), left_by_earlier(&now, &b));
    started(&now).await;
    let mine = b.add_stopped(&now.labels());
    assert_eq!(now.sweep_leftovers().await, 2);
    assert!(!a.containers().contains_key(&on_a));
    assert!(!b.containers().contains_key(&on_b));
    assert!(b.containers().contains_key(&mine), "this run's is kept");
    assert_eq!(
        listed(dir.path()),
        [b.socket()],
        "A is done with; B has this run's"
    );
    assert_eq!(
        now.sweep_leftovers().await,
        0,
        "a second sweep removes nothing"
    );
    assert_eq!(listed(dir.path()), [b.socket()], "and B stays");
}

#[tokio::test]
async fn an_engine_that_does_not_answer_stays_listed_for_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let a = engine_in(&dir.path().join("a"));
    started(&server(dir.path(), a.socket())).await;
    let gone = dir.path().join("gone.sock");
    std::fs::write(
        dir.path().join("containers-used"),
        format!("{}\n{}\n", a.socket().display(), gone.display()),
    )
    .unwrap();
    let now = server(dir.path(), a.socket());
    now.sweep_leftovers().await;
    assert_eq!(
        listed(dir.path()),
        [gone],
        "only the one not reached is left"
    );
    now.sweep_leftovers().await;
    assert!(now.ever_started());
}

#[tokio::test]
async fn the_last_engine_swept_removes_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let a = engine_in(&dir.path().join("a"));
    started(&server(dir.path(), a.socket())).await;
    let now = server(dir.path(), a.socket());
    let left = left_by_earlier(&now, &a);
    assert_eq!(now.sweep_leftovers().await, 1);
    assert!(!a.containers().contains_key(&left));
    assert!(!dir.path().join("containers-used").exists());
    assert!(!now.ever_started());
}

#[tokio::test]
async fn the_markers_lambda_and_ecs_kept_apart_are_taken_in() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (
        engine_in(&dir.path().join("a")),
        engine_in(&dir.path().join("b")),
    );
    let (lambda, ecs) = (dir.path().join("lambda"), dir.path().join("ecs"));
    for (d, s) in [(&lambda, a.socket()), (&ecs, b.socket())] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("containers-used"), s.display().to_string()).unwrap();
    }
    let now = server(dir.path(), a.socket());
    now.adopt_marker(&lambda.join("containers-used"));
    now.adopt_marker(&ecs.join("containers-used"));
    now.adopt_marker(&ecs.join("containers-used"));
    assert_eq!(listed(dir.path()), [a.socket(), b.socket()]);
    assert!(!lambda.join("containers-used").exists());
    assert!(!ecs.join("containers-used").exists());
    // An earlier version's ECS containers carried the scope `<scope>-ecs`: the one sweep takes them too.
    let mut older = now.owner_labels();
    older.insert(crate::SCOPE_LABEL.to_owned(), "abc123-ecs".to_owned());
    older.insert(RUN_LABEL.to_owned(), "1-1".to_owned());
    let ecs_task = b.add_stopped(&older);
    let elsewhere = b.add_stopped(&BTreeMap::from([
        (crate::OWNER_LABEL.to_owned(), now.owner()),
        (crate::SCOPE_LABEL.to_owned(), "another-ecs".to_owned()),
    ]));
    assert_eq!(now.sweep_leftovers().await, 1);
    assert!(!b.containers().contains_key(&ecs_task));
    assert!(b.containers().contains_key(&elsewhere));
}

#[tokio::test]
async fn an_engine_lost_twice_is_forgotten_once() {
    let dir = tempfile::tempdir().unwrap();
    let a = engine_in(&dir.path().join("a"));
    let c = server(dir.path(), a.socket());
    let first = c.engine().await.unwrap();
    c.lost(&first).await;
    assert!(c.known().is_none(), "lost: looked for again");
    let second = c.engine().await.unwrap();
    // Another service lost the first one too, late: the one found since is kept.
    c.lost(&first).await;
    assert!(
        c.known()
            .is_some_and(|k| std::sync::Arc::ptr_eq(&k, &second))
    );
}
