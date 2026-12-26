//! The volumes a server makes (`volumes.rs`): a start takes those of an earlier run's tasks, and never one that is kept, this
//! run's, or anybody else's.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use crate::fake::FakeEngine;
use crate::{Containers, Engine, Settings};

#[tokio::test]
async fn a_start_takes_the_volumes_of_an_earlier_runs_tasks_only() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    let server = |scope: &str| {
        Containers::new(Settings {
            socket: fake.socket().display().to_string(),
            instance: "local".into(),
            scope: scope.into(),
            marker: Some(dir.path().join("containers-used")),
            ..Settings::default()
        })
    };
    let (before, other) = (server("abc123"), server("elsewhere"));
    let e = before.engine().await.unwrap();
    let e: &dyn Engine = e.as_ref();
    before.starting(e.about());
    before.volume_ready(e, "task", false, &[]).await.unwrap();
    before.volume_ready(e, "shared", true, &[]).await.unwrap();
    other.volume_ready(e, "theirs", false, &[]).await.unwrap();
    e.volume_create("mine", &BTreeMap::new()).await.unwrap();

    let now = server("abc123");
    now.volume_ready(e, "running", false, &[]).await.unwrap();
    assert_eq!(now.sweep_leftovers().await, 1);
    assert_eq!(fake.volumes(), ["mine", "running", "shared", "theirs"]);
}
