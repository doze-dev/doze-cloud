//! An archived object (`GLACIER`, `DEEP_ARCHIVE`) is read only once restored: `RestoreObject` answers 202, then 200 for a renewal,
//! and the `x-amz-restore` header of a read says until when the copy lasts.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod support;
use support::{call, start, temp};

const RESTORE: &[u8] = b"<RestoreRequest xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Days>2</Days><GlacierJobParameters><Tier>Standard</Tier></GlacierJobParameters></RestoreRequest>";

#[tokio::test]
async fn an_archived_object_is_read_once_restored() {
    let dir = temp("restore");
    let srv = start(&dir).await;
    assert_eq!(call(&srv, "PUT", "/bkt", &[], b"").await.status, 200);
    let put = call(
        &srv,
        "PUT",
        "/bkt/cold",
        &[("x-amz-storage-class", "GLACIER")],
        b"frozen",
    )
    .await;
    assert_eq!(put.status, 200);
    let refused = call(&srv, "GET", "/bkt/cold", &[], b"").await;
    assert_eq!(refused.status, 403);
    assert!(
        refused.text().contains("<Code>InvalidObjectState</Code>"),
        "{}",
        refused.text()
    );
    assert_eq!(
        call(&srv, "HEAD", "/bkt/cold", &[], b"")
            .await
            .header("x-amz-restore"),
        None
    );

    let first = call(&srv, "POST", "/bkt/cold?restore", &[], RESTORE).await;
    assert_eq!(first.status, 202, "{}", first.text());
    let head = call(&srv, "HEAD", "/bkt/cold", &[], b"").await;
    let restore = head.header("x-amz-restore").unwrap().to_owned();
    assert!(
        restore.starts_with("ongoing-request=\"false\", expiry-date=\""),
        "{restore}"
    );
    assert!(
        restore.ends_with(" 00:00:00 GMT\""),
        "the copy lasts to a midnight: {restore}"
    );
    assert_eq!(head.header("x-amz-storage-class"), Some("GLACIER"));
    let got = call(&srv, "GET", "/bkt/cold", &[], b"").await;
    assert_eq!((got.status, got.text().as_str()), (200, "frozen"));
    assert_eq!(got.header("x-amz-restore"), Some(restore.as_str()));
    let again = call(&srv, "POST", "/bkt/cold?restore", &[], RESTORE).await;
    assert_eq!(again.status, 200, "a renewal of a restored copy");

    let warm = call(&srv, "PUT", "/bkt/warm", &[], b"w").await;
    assert_eq!(warm.status, 200);
    let not_archived = call(&srv, "POST", "/bkt/warm?restore", &[], RESTORE).await;
    assert_eq!(not_archived.status, 403);
    srv.stop().await;
}

#[tokio::test]
async fn a_restore_survives_a_restart() {
    let dir = temp("restore-restart");
    let srv = start(&dir).await;
    call(&srv, "PUT", "/bkt", &[], b"").await;
    call(
        &srv,
        "PUT",
        "/bkt/deep",
        &[("x-amz-storage-class", "DEEP_ARCHIVE")],
        b"d",
    )
    .await;
    assert_eq!(
        call(&srv, "POST", "/bkt/deep?restore", &[], RESTORE)
            .await
            .status,
        202
    );
    srv.stop().await;
    let srv = start(&dir).await;
    let got = call(&srv, "GET", "/bkt/deep", &[], b"").await;
    assert_eq!((got.status, got.text().as_str()), (200, "d"));
    srv.stop().await;
}
