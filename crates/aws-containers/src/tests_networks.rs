//! The networks a server makes (`networks.rs`, `sweep.rs`): the last user takes one with it, a start takes what an earlier run
//! left, and nobody else's, nor one with a container on it, is ever removed.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::Path;

use crate::fake::{FakeEngine, FakeImage};
use crate::{Containers, Create, Engine, OWNER_LABEL, RUN_LABEL, SCOPE_LABEL, Settings};

fn server(data: &Path, fake: &FakeEngine) -> Containers {
    Containers::new(Settings {
        socket: fake.socket().display().to_string(),
        instance: "local".into(),
        scope: "abc123".into(),
        marker: Some(data.join("containers-used")),
        ..Settings::default()
    })
}

fn labels(owner: &str, scope: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        (OWNER_LABEL.to_owned(), owner.to_owned()),
        (SCOPE_LABEL.to_owned(), scope.to_owned()),
    ])
}

/// A container on `network` with `labels`, made and not started.
async fn on(
    e: &dyn Engine,
    fake: &FakeEngine,
    network: &str,
    labels: &BTreeMap<String, String>,
) -> String {
    fake.add_image(
        "app:1",
        FakeImage {
            arch: "arm64".into(),
            entrypoint: vec!["/bin/sh".into(), "-c".into(), "sleep 30".into()],
        },
    );
    e.create(&Create {
        image: "app:1".into(),
        network: Some(network.into()),
        labels: labels.clone(),
        ..Create::default()
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_start_takes_an_earlier_runs_networks_with_its_containers_and_no_one_elses() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    // An earlier run, killed with a task running.
    let before = server(dir.path(), &fake);
    let e = before.engine().await.unwrap();
    before.starting(e.about());
    e.network_create("killed", &before.owner_labels())
        .await
        .unwrap();
    e.network_create("older", &labels("aws/local", "abc123-ecs"))
        .await
        .unwrap();
    let mut earlier = before.owner_labels();
    earlier.insert(RUN_LABEL.to_owned(), "1-1".to_owned());
    let left = on(e.as_ref(), &fake, "killed", &earlier).await;
    e.start(&left).await.unwrap();
    // Not this server's: another data directory's, another instance's, one with half our labels, a person's own.
    e.network_create("another-dir", &labels("aws/local", "elsewhere"))
        .await
        .unwrap();
    e.network_create("another-instance", &labels("aws/shop", "abc123"))
        .await
        .unwrap();
    let half = BTreeMap::from([(OWNER_LABEL.to_owned(), "aws/local".to_owned())]);
    e.network_create("no-scope", &half).await.unwrap();
    e.network_create("mine", &BTreeMap::new()).await.unwrap();

    let now = server(dir.path(), &fake);
    assert_eq!(now.sweep_leftovers().await, 3);
    assert!(fake.containers().is_empty());
    assert_eq!(
        fake.networks(),
        ["another-dir", "another-instance", "mine", "no-scope"]
    );
    assert!(
        !now.ever_started(),
        "nothing is left: the engine is not looked at again"
    );
    assert_eq!(now.sweep_leftovers().await, 0, "twice: the same");
}

#[tokio::test]
async fn a_network_with_someones_container_on_it_stays_until_a_start_finds_it_empty() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    let before = server(dir.path(), &fake);
    let e = before.engine().await.unwrap();
    before.starting(e.about());
    e.network_create("cluster", &before.owner_labels())
        .await
        .unwrap();
    // Stopped, so the engine itself would let the network go.
    let theirs = on(e.as_ref(), &fake, "cluster", &BTreeMap::new()).await;
    let now = server(dir.path(), &fake);
    assert_eq!(now.sweep_leftovers().await, 0);
    assert_eq!(fake.networks(), ["cluster"]);
    assert!(now.ever_started(), "the next start looks again");
    e.remove(&theirs).await.unwrap();
    assert_eq!(server(dir.path(), &fake).sweep_leftovers().await, 1);
    assert!(fake.networks().is_empty());
}

#[tokio::test]
async fn a_sweep_leaves_a_network_this_run_has_joined_already() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    let c = server(dir.path(), &fake);
    let e = c.engine().await.unwrap();
    c.starting(e.about());
    // Left by an earlier run and taken over by a task of this one that has no container yet.
    e.network_create("cluster", &c.owner_labels())
        .await
        .unwrap();
    let used = c.network_use(e.about(), "cluster").await;
    c.network_ready(e.as_ref(), &used, &[]).await.unwrap();
    assert_eq!(c.sweep_leftovers().await, 0);
    assert_eq!(fake.networks(), ["cluster"]);
    c.network_done(e.as_ref(), used).await;
    assert!(fake.networks().is_empty());
}

#[tokio::test]
async fn the_last_user_takes_the_network_and_only_when_nothing_is_on_it() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    let c = server(dir.path(), &fake);
    let e = c.engine().await.unwrap();
    let first = c.network_use(e.about(), "cluster").await;
    c.network_ready(e.as_ref(), &first, &[("kind", "test")])
        .await
        .unwrap();
    let second = c.network_use(e.about(), "cluster").await;
    c.network_ready(e.as_ref(), &second, &[]).await.unwrap();
    c.network_done(e.as_ref(), first).await;
    assert_eq!(fake.networks(), ["cluster"], "one user is left");
    let theirs = on(e.as_ref(), &fake, "cluster", &BTreeMap::new()).await;
    c.network_done(e.as_ref(), second).await;
    assert_eq!(
        fake.networks(),
        ["cluster"],
        "a person's container is on it"
    );
    e.remove(&theirs).await.unwrap();
    let third = c.network_use(e.about(), "cluster").await;
    c.network_done(e.as_ref(), third).await;
    assert!(fake.networks().is_empty());
}
