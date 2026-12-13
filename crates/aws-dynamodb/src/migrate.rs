//! Records written by an older build, read and rewritten when the file opens.
//!
//! Version 1 of a table record kept one partition and at most one sort attribute an index, and no vector indexes. Version 2
//! keeps a list of each (a global index may have up to four of each, a multi-attribute key) and the table's vector indexes. A
//! table record is embedded whole in an on-demand backup's record, so the `extras` records moved to version 2 with it. postcard
//! writes no field names, so an older row cannot be padded: it is decoded as the shapes below, which are version 1 frozen, and
//! written again as version 2 before the records are loaded. A file is upgraded once; its rows are then all of the current version.

use std::collections::BTreeMap;

use doze_store::{Store, StoreError, record};
use redb::{ReadableDatabase, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};

use crate::meta::{Billing, Index, Key, Pitr, Projection, Status, Stream, Table, Ttl};
use crate::side_records::{Backup, Destination, Policy, Restored, SideRecord, Task};

/// The version of a table record before multi-attribute keys and vector indexes.
const V1: u8 = 1;

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct IndexV1 {
    id: u32,
    name: String,
    hash: Key,
    range: Option<Key>,
    projection: Projection,
    provisioned: Option<(i64, i64)>,
    status: Status,
    status_until_ms: i64,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct TableV1 {
    id: [u8; 16],
    name: String,
    created_ms: i64,
    status: Status,
    status_until_ms: i64,
    hash: Key,
    range: Option<Key>,
    billing: Billing,
    gsis: Vec<IndexV1>,
    lsis: Vec<IndexV1>,
    next_index: u32,
    stream: Option<Stream>,
    ttl: Ttl,
    protect: bool,
    infrequent: bool,
    sse: Option<(String, Option<String>)>,
    tags: BTreeMap<String, String>,
    pitr: Pitr,
    on_demand: Option<(i64, i64)>,
    warm: Option<(i64, i64)>,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct BackupV1 {
    id: [u8; 16],
    arn: String,
    name: String,
    created_ms: i64,
    system: bool,
    table: TableV1,
    table_arn: String,
    items: u64,
    bytes: u64,
}

/// [`SideRecord`] as version 1 wrote it: the same variants in the same order, the backup's table in the older shape.
#[derive(Debug, Deserialize, Serialize)]
pub(crate) enum ExtraV1 {
    Backup(Box<BackupV1>),
    Task(Task),
    Policy(Policy),
    Kinesis(Vec<Destination>),
    Restored(Restored),
    Global(crate::global::Global),
}

impl From<IndexV1> for Index {
    fn from(i: IndexV1) -> Self {
        Self {
            id: i.id,
            name: i.name,
            hash: vec![i.hash],
            range: i.range.into_iter().collect(),
            projection: i.projection,
            provisioned: i.provisioned,
            status: i.status,
            status_until_ms: i.status_until_ms,
        }
    }
}

impl From<TableV1> for Table {
    fn from(t: TableV1) -> Self {
        Self {
            id: t.id,
            name: t.name,
            created_ms: t.created_ms,
            status: t.status,
            status_until_ms: t.status_until_ms,
            hash: t.hash,
            range: t.range,
            billing: t.billing,
            gsis: t.gsis.into_iter().map(Index::from).collect(),
            lsis: t.lsis.into_iter().map(Index::from).collect(),
            next_index: t.next_index,
            stream: t.stream,
            ttl: t.ttl,
            protect: t.protect,
            infrequent: t.infrequent,
            sse: t.sse,
            tags: t.tags,
            pitr: t.pitr,
            on_demand: t.on_demand,
            warm: t.warm,
            vectors: Vec::new(),
        }
    }
}

impl From<ExtraV1> for SideRecord {
    fn from(e: ExtraV1) -> Self {
        match e {
            ExtraV1::Backup(b) => {
                let b = *b;
                Self::Backup(Box::new(Backup {
                    id: b.id,
                    arn: b.arn,
                    name: b.name,
                    created_ms: b.created_ms,
                    system: b.system,
                    table: b.table.into(),
                    table_arn: b.table_arn,
                    items: b.items,
                    bytes: b.bytes,
                }))
            }
            ExtraV1::Task(t) => Self::Task(t),
            ExtraV1::Policy(p) => Self::Policy(p),
            ExtraV1::Kinesis(k) => Self::Kinesis(k),
            ExtraV1::Restored(r) => Self::Restored(r),
            ExtraV1::Global(g) => Self::Global(g),
        }
    }
}

/// A table record of either version, in the current shape.
pub(crate) fn table(bytes: &[u8]) -> Result<Table, StoreError> {
    match record::split("table", bytes)? {
        (V1, body) => Ok(record::body::<TableV1>("table", body)?.into()),
        _ => record::decode("table", crate::core::VERSION, bytes),
    }
}

/// An `extras` record of either version, in the current shape.
pub(crate) fn extra(bytes: &[u8]) -> Result<SideRecord, StoreError> {
    match record::split("dynamodb record", bytes)? {
        (V1, body) => Ok(record::body::<ExtraV1>("dynamodb record", body)?.into()),
        _ => record::decode("dynamodb record", crate::side_records::VERSION, bytes),
    }
}

/// Rewrites every version-1 row of the `tables` and `extras` tables as the current version, in one transaction. Nothing is
/// written when there is none.
pub(crate) fn upgrade(store: &Store) -> Result<(), StoreError> {
    let read = store.begin_read()?;
    let tables = old_rows(&read, crate::disk::TABLES)?;
    let extras = old_rows(&read, crate::disk::EXTRAS)?;
    drop(read);
    if tables.is_empty() && extras.is_empty() {
        return Ok(());
    }
    let mut out = Vec::new();
    for (key, bytes) in tables {
        let t = table(&bytes)?;
        out.push((
            crate::disk::TABLES,
            key,
            record::encode("table", crate::core::VERSION, &t)?,
        ));
    }
    for (key, bytes) in extras {
        let e = extra(&bytes)?;
        let fresh = record::encode("dynamodb record", crate::side_records::VERSION, &e)?;
        out.push((crate::disk::EXTRAS, key, fresh));
    }
    let txn = store.begin()?;
    for (name, key, bytes) in &out {
        let mut t = txn.open_table(TableDefinition::<&str, &[u8]>::new(name))?;
        t.insert(key.as_str(), bytes.as_slice())?;
    }
    txn.commit()?;
    tracing::info!(rows = out.len(), "dynamodb: upgraded records to version 2");
    Ok(())
}

/// The rows of `name` written as version 1.
fn old_rows(
    read: &redb::ReadTransaction,
    name: &str,
) -> Result<Vec<(String, Vec<u8>)>, StoreError> {
    let rows = match read.open_table(TableDefinition::<&str, &[u8]>::new(name)) {
        Ok(rows) => rows,
        Err(redb::TableError::TableDoesNotExist(_)) => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut out = Vec::new();
    for row in rows.iter()? {
        let (k, v) = row?;
        if v.value().first() == Some(&V1) {
            out.push((k.value().to_owned(), v.value().to_vec()));
        }
    }
    Ok(out)
}
