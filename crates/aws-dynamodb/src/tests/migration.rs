//! A file written by an older build opens: its version-1 table and backup records (bytes committed in `fixtures/`, written by
//! the build before multi-attribute keys) are read, rewritten as version 2, and served.

use redb::{ReadableTable, TableDefinition};
use serde_json::json;

use super::World;

/// The rows of a fixture: each a 4-byte length and the key, a 4-byte length and the value.
fn rows(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut at = 0;
    let take = |at: &mut usize| {
        let n = u32::from_be_bytes(bytes[*at..*at + 4].try_into().unwrap()) as usize;
        let v = bytes[*at + 4..*at + 4 + n].to_vec();
        *at += 4 + n;
        v
    };
    while at < bytes.len() {
        let k = String::from_utf8(take(&mut at)).unwrap();
        out.push((k, take(&mut at)));
    }
    out
}

const TABLES: &[u8] = include_bytes!("fixtures/v1-tables.bin");
const EXTRAS: &[u8] = include_bytes!("fixtures/v1-extras.bin");

#[test]
fn the_fixture_rows_are_version_one() {
    let t = rows(TABLES);
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].1[0], 1);
    let e = rows(EXTRAS);
    assert!(e.iter().all(|(_, v)| v[0] == 1));
    let table = crate::migrate::table(&t[0].1).unwrap();
    assert_eq!(table.gsis[0].hash.len(), 1);
    assert_eq!(table.gsis[0].range[0].name, "at");
    assert!(table.vectors.is_empty());
}

#[test]
fn an_older_file_is_upgraded_on_open_and_served() {
    let mut w = World::new();
    // Write the old rows into the file, as the older build left them, and open it again.
    let core = w.core.take().unwrap();
    let txn = core.disk.store().unwrap().begin().unwrap();
    for (name, fixture) in [("tables", TABLES), ("extras", EXTRAS)] {
        let mut t = txn
            .open_table(TableDefinition::<&str, &[u8]>::new(name))
            .unwrap();
        for (k, v) in rows(fixture) {
            t.insert(k.as_str(), v.as_slice()).unwrap();
        }
    }
    txn.commit().unwrap();
    w.core = Some(core);
    w.restart();
    let d = w.ok("DescribeTable", json!({"TableName": "docs"}));
    let t = &d["Table"];
    assert_eq!(
        t["GlobalSecondaryIndexes"][0]["KeySchema"],
        json!([{"AttributeName": "owner", "KeyType": "HASH"}, {"AttributeName": "at", "KeyType": "RANGE"}])
    );
    assert_eq!(
        t["GlobalSecondaryIndexes"][0]["ProvisionedThroughput"]["WriteCapacityUnits"],
        3
    );
    assert_eq!(t["LocalSecondaryIndexes"][0]["IndexName"], "by-at");
    let backups = w.ok("ListBackups", json!({"TableName": "docs"}));
    let arn = backups["BackupSummaries"][0]["BackupArn"].clone();
    let b = w.ok("DescribeBackup", json!({"BackupArn": arn}));
    assert_eq!(
        b["BackupDescription"]["SourceTableFeatureDetails"]["GlobalSecondaryIndexes"][0]["IndexName"],
        "by-owner"
    );
    // Every row is now version 2.
    let read = w.core.as_ref().unwrap().disk.read().unwrap();
    for name in ["tables", "extras"] {
        let t = read
            .open_table(TableDefinition::<&str, &[u8]>::new(name))
            .unwrap();
        for row in t.iter().unwrap() {
            assert_eq!(row.unwrap().1.value()[0], 2, "{name}");
        }
    }
    drop(read);
    // A restore of the old backup keeps its indexes.
    w.ok(
        "RestoreTableFromBackup",
        json!({"TargetTableName": "back", "BackupArn": arn}),
    );
    let r = w.ok("DescribeTable", json!({"TableName": "back"}));
    assert_eq!(
        r["Table"]["GlobalSecondaryIndexes"][0]["IndexName"],
        "by-owner"
    );
}

/// The upgrade is one way. A build opening a record newer than it knows refuses to open the file, naming the record and its
/// version, and changes nothing in it; this is how a version-1 build answers a file this build has upgraded ("table: version
/// 2 is not known"), shown here one version ahead.
#[test]
fn a_newer_record_is_refused_by_name_and_left_as_it_was() {
    let mut w = World::new();
    w.table("tab", false);
    let core = w.core.take().unwrap();
    let txn = core.disk.store().unwrap().begin().unwrap();
    let newer: &[u8] = &[3, 0xde, 0xad];
    txn.open_table(TableDefinition::<&str, &[u8]>::new("tables"))
        .unwrap()
        .insert("future", newer)
        .unwrap();
    txn.commit().unwrap();
    w.rt.block_on(doze_runtime::Service::close(core));
    let refused = crate::core::Core::open_in(w.dir.path(), w.clock.clone(), None)
        .err()
        .unwrap();
    assert!(
        refused
            .to_string()
            .contains("table: version 3 is not known"),
        "{refused}"
    );
    // Nothing was rewritten: the newer row and the current one are as they were.
    let db = redb::Database::open(w.dir.path().join("dynamodb.redb")).unwrap();
    let read = redb::ReadableDatabase::begin_read(&db).unwrap();
    let t = read
        .open_table(TableDefinition::<&str, &[u8]>::new("tables"))
        .unwrap();
    assert_eq!(t.get("future").unwrap().unwrap().value(), newer);
    assert_eq!(t.get("tab").unwrap().unwrap().value()[0], 2);
}
