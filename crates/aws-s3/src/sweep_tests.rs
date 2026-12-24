//! What a start after an unclean stop removes, and what it must leave alone.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use doze_runtime::SystemClock;
use doze_store::records::Changes;

use crate::core::{Core, ROW_VERSION, VERSIONS};

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aws-s3-sweep-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn open(dir: &Path) -> Core {
    Core::open_in(dir, Arc::new(SystemClock), None).unwrap()
}

/// Writes a blob file as a finished upload leaves it.
fn blob(dir: &Path, id: &str) -> PathBuf {
    std::fs::create_dir_all(dir.join("blobs")).unwrap();
    let path = dir.join("blobs").join(id);
    std::fs::write(&path, b"somebody's bytes").unwrap();
    path
}

/// Stores one row of the versions table and stops without closing, as a killed process does.
async fn store_row_then_die(core: Core, row: Vec<u8>) {
    let ack = core.db.submit(vec![Changes::of_rows(
        VERSIONS,
        vec![("bucket\0key\0row".to_owned(), row)],
        Vec::new(),
    )]);
    aws_actor::Reopen::saved::<doze_store::StoreError>(None, Ok(ack))
        .await
        .unwrap();
    die(core);
}

/// Stops without closing, as a killed process does: the running marker stays behind, and names another process. Only the
/// database is let go, so that it can be opened again.
fn die(core: Core) {
    core.db.close();
    std::fs::write(core.dir.join("running"), "another-process").unwrap();
}

#[tokio::test]
async fn a_version_a_newer_build_wrote_keeps_every_blob_after_an_unclean_stop() {
    let dir = dir("newer");
    let core = open(&dir);
    let (named, other) = (blob(&dir, "named-by-the-row"), blob(&dir, "another"));
    // A row of the next record version: what a build one release ahead writes, and this one cannot decode.
    store_row_then_die(core, vec![ROW_VERSION + 1, 1, 2, 3]).await;
    assert!(dir.join("running").exists(), "the stop was unclean");

    let again = open(&dir);
    assert!(named.exists(), "a blob of a version this build cannot read");
    assert!(
        other.exists(),
        "no blob is swept when the live set is not known"
    );
    again.db.close();
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn an_unreferenced_blob_is_swept_after_an_unclean_stop_when_every_version_reads() {
    let dir = dir("readable");
    let core = open(&dir);
    let orphan = blob(&dir, "nothing-names-this");
    let stale = blob(&dir, "another-run.part");
    die(core);
    assert!(dir.join("running").exists(), "the stop was unclean");

    let again = open(&dir);
    assert!(
        !orphan.exists(),
        "an orphan goes when the live set is known"
    );
    assert!(!stale.exists(), "a staging file of another run always goes");
    again.db.close();
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn a_clean_stop_sweeps_no_blob() {
    let dir = dir("clean");
    let core = open(&dir);
    let kept = blob(&dir, "left-by-a-clean-stop");
    doze_runtime::Service::close(core).await;
    assert!(!dir.join("running").exists(), "the stop was clean");

    let again = open(&dir);
    assert!(kept.exists());
    again.db.close();
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn an_actor_that_ended_without_closing_in_this_process_sweeps_no_blob_when_it_opens_again() {
    let dir = dir("same-process");
    let core = open(&dir);
    // An upload in flight: its blob is named, and the row that will refer to it is not stored yet.
    let in_flight = blob(&dir, "named-and-not-yet-referred-to");
    // The actor ends without closing (its handler panicked) and the process goes on.
    core.db.close();
    assert!(dir.join("running").exists(), "the stop was unclean");

    let again = open(&dir);
    assert!(in_flight.exists(), "an upload in flight keeps its blob");
    again.db.close();
    std::fs::remove_dir_all(&dir).ok();
}
