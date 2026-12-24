//! ListObjects folding: a prefix under a delimiter is read as one row, not all its keys.

#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Instant;

use crate::core::Core;
use crate::list::{Entry, Page, Query};
use crate::model::Version;
use crate::model::{Bucket, Lock, Meta};

fn row(key: &str, seq: u64) -> (String, Vec<u8>) {
    let v = Version {
        key: key.into(),
        version_id: "null".into(),
        seq,
        delete_marker: false,
        modified_ms: 1,
        size: 1,
        etag: "e".into(),
        meta: Meta::default(),
        checksum: None,
        segs: Vec::new(),
        parts: Vec::new(),
        tags: Vec::new(),
        lock: Lock::default(),
        acl: None,
        restore: None,
    };
    (
        crate::store::row_key("bkt", key, seq),
        doze_store::record::encode("version", crate::core::ROW_VERSION, &v).unwrap(),
    )
}

fn names(page: &Page) -> Vec<String> {
    page.entries
        .iter()
        .map(|e| match e {
            Entry::Object(v) => v.key.clone(),
            Entry::Prefix(p) => p.clone(),
        })
        .collect()
}

/// Before: every key under a folded prefix was read (100,000 rows for `deep/`). After: a few, then the walk starts past it.
#[tokio::test]
async fn a_folded_prefix_is_read_as_one_row_not_all_its_keys() {
    let dir = std::env::temp_dir().join(format!("aws-s3-list-fold-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&dir));
    let clock = Arc::new(doze_runtime::SystemClock);
    let mut core = Core::open_in(&dir, clock, None).unwrap();
    core.buckets.insert("bkt".into(), Bucket::default());
    let mut seq = 0;
    let mut put = |core: &mut Core, key: &str| {
        seq += 1;
        core.batch.puts.push(row(key, seq));
    };
    put(&mut core, "a.txt");
    for n in 0..100_000 {
        put(&mut core, &format!("deep/{n:06}"));
    }
    // A key right after the fold point, and a short fold.
    put(&mut core, "deep/\u{10FFFF}odd");
    put(&mut core, "deep0");
    put(&mut core, "x/1");
    put(&mut core, "x/2");
    if let Some(ack) = core.flush().unwrap() {
        ack.await.unwrap();
    }
    let q = |after: &str, max: usize| -> Page {
        let q = Query {
            bucket: "bkt",
            prefix: "",
            delimiter: Some("/"),
            after,
            max,
        };
        core.page(&q).unwrap()
    };
    let took = Instant::now();
    let page = q("", 1000);
    let took = took.elapsed();
    assert_eq!(names(&page), ["a.txt", "deep/", "deep0", "x/"]);
    assert_eq!(page.next, None);
    assert!(page.scanned < 100, "{} rows read in {took:?}", page.scanned);
    // Paged one entry at a time, a fold is not returned twice.
    let mut after = String::new();
    let mut seen = Vec::new();
    loop {
        let page = q(&after, 1);
        seen.extend(names(&page));
        assert!(
            page.scanned < 100,
            "{} rows read after {after:?}",
            page.scanned
        );
        match page.next {
            Some(n) => after = n,
            None => break,
        }
    }
    assert_eq!(seen, ["a.txt", "deep/", "deep0", "x/"]);
    core.db.close();
    drop(std::fs::remove_dir_all(&dir));
}

/// ListObjectVersions under a delimiter: before, every version under a folded prefix was read (100,005 rows for `deep/`); after, a
/// few, then the walk starts past the fold. Paged one entry at a time, a fold is not returned twice.
#[tokio::test]
async fn a_folded_prefix_of_versions_is_read_as_one_row_not_all_its_keys() {
    let dir = std::env::temp_dir().join(format!("aws-s3-listv-fold-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&dir));
    let clock = Arc::new(doze_runtime::SystemClock);
    let mut core = Core::open_in(&dir, clock, None).unwrap();
    core.buckets.insert("bkt".into(), Bucket::default());
    let mut seq = 0;
    let mut put = |core: &mut Core, key: &str| {
        seq += 1;
        core.batch.puts.push(row(key, seq));
    };
    put(&mut core, "a.txt");
    for n in 0..100_000 {
        put(&mut core, &format!("deep/{n:06}"));
    }
    put(&mut core, "deep/\u{10FFFF}odd");
    put(&mut core, "deep0");
    put(&mut core, "x/1");
    put(&mut core, "x/2");
    if let Some(ack) = core.flush().unwrap() {
        ack.await.unwrap();
    }
    let list = |after: &str, max: usize| {
        let q = Query {
            bucket: "bkt",
            prefix: "",
            delimiter: Some("/"),
            after,
            max,
        };
        core.collect(&q, None, crate::list::Enc(false), "000000000000")
            .unwrap()
    };
    let took = Instant::now();
    let found = list("", 1000);
    let took = took.elapsed();
    let keys: Vec<&str> = found
        .versions
        .iter()
        .filter_map(|v| v["Key"].as_str())
        .collect();
    assert_eq!(keys, ["a.txt", "deep0"]);
    assert_eq!(found.prefixes, ["deep/", "x/"]);
    assert!(
        found.scanned < 100,
        "{} rows read in {took:?}",
        found.scanned
    );
    core.db.close();
    drop(std::fs::remove_dir_all(&dir));
}

fn version_row(key: &str, seq: u64) -> (String, Vec<u8>) {
    let (row_key, _) = row(key, seq);
    let mut v: Version = crate::store::decode_version(&row(key, seq).1).unwrap();
    v.version_id = format!("v{seq}");
    (
        row_key,
        doze_store::record::encode("version", crate::core::ROW_VERSION, &v).unwrap(),
    )
}

/// A caller that empties a versioned bucket lists a page, deletes it, and asks for the next page with markers that name a
/// version it has just deleted.
#[tokio::test]
async fn a_versions_page_after_a_deleted_marker_goes_on_from_its_place() {
    let dir = std::env::temp_dir().join(format!("aws-s3-listv-marker-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&dir));
    let clock = Arc::new(doze_runtime::SystemClock);
    let mut core = Core::open_in(&dir, clock, None).unwrap();
    core.buckets.insert("bkt".into(), Bucket::default());
    // `a` has versions 3, 2, 1 (newest first); `b` has 4.
    for (key, seq) in [("a", 1), ("a", 2), ("a", 3), ("b", 4)] {
        core.batch.puts.push(version_row(key, seq));
    }
    if let Some(ack) = core.flush().unwrap() {
        ack.await.unwrap();
    }
    let list = |core: &Core, after: &str, marker: Option<&str>| {
        let q = Query {
            bucket: "bkt",
            prefix: "",
            delimiter: None,
            after,
            max: 2,
        };
        let found = core
            .collect(&q, marker, crate::list::Enc(false), "000000000000")
            .unwrap();
        let rows: Vec<(String, String, bool)> = found
            .versions
            .iter()
            .map(|v| {
                (
                    v["Key"].as_str().unwrap().to_owned(),
                    v["VersionId"].as_str().unwrap().to_owned(),
                    v["IsLatest"].as_bool().unwrap(),
                )
            })
            .collect();
        (rows, found.next)
    };
    let row_of = |k: &str, id: &str, latest: bool| (k.to_owned(), id.to_owned(), latest);
    let (first, next) = list(&core, "", None);
    assert_eq!(first, [row_of("a", "v3", true), row_of("a", "v2", false)]);
    assert_eq!(next, Some(("a".to_owned(), "v2".to_owned())));
    // The marker still there: the page goes on within the key, and what follows is not the key's latest.
    let (second, _) = list(&core, "a", Some("v2"));
    assert_eq!(second, [row_of("a", "v1", false), row_of("b", "v4", true)]);
    // The first page deleted, the same markers: the rest is listed, none passed over.
    for seq in [2, 3] {
        core.batch
            .deletes
            .push(crate::store::row_key("bkt", "a", seq));
    }
    if let Some(ack) = core.flush().unwrap() {
        ack.await.unwrap();
    }
    let (second, _) = list(&core, "a", Some("v2"));
    assert_eq!(second, [row_of("a", "v1", true), row_of("b", "v4", true)]);
    // Every version of the marker's key deleted.
    core.batch
        .deletes
        .push(crate::store::row_key("bkt", "a", 1));
    if let Some(ack) = core.flush().unwrap() {
        ack.await.unwrap();
    }
    let (second, _) = list(&core, "a", Some("v2"));
    assert_eq!(second, [row_of("b", "v4", true)]);
    core.db.close();
    drop(std::fs::remove_dir_all(&dir));
}
