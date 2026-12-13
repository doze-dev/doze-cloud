//! On-demand backups: `CreateBackup`, `DescribeBackup`, `ListBackups`, `DeleteBackup`. A backup is a copy of the table's items in the
//! file (the backup space, under the backup's id) and of its table record, so a restore makes the table as it was, indexes and all,
//! and deleting the table leaves the backup. Deleting a table with point-in-time recovery on makes a `SYSTEM` backup of it, kept 35
//! days, as the model says.
//!
//! AWS makes a backup in the background (`CREATING`, then `AVAILABLE` within minutes); here it is whole when the call answers, so
//! only that answer says `CREATING` (with `BackupSizeBytes` 0: the items are copied by the writer, in the call's own transaction, and
//! counted the first time the backup is described or listed). The messages are `(memory)` until a recording reaches them.

use aws_wire::ApiError;
use serde_json::{Value as Json, json};

use crate::core::{Core, Cx};
use crate::describe::{key_schema, projection, seconds};
use crate::disk::{Flow, TxnOp};
use crate::keys::{self, Space};
use crate::meta::Table;
use crate::req::{bad_param, int_of, str_of, table_arn, time_ms_of};
use crate::side_records::{Backup, SideRecord, backup_key, task_id};

/// How long a `SYSTEM` backup is kept (the model).
const SYSTEM_DAYS_MS: i64 = 35 * 24 * 60 * 60 * 1000;
const LIST_MAX: usize = 100;

fn not_found(arn: &str) -> ApiError {
    // Recorded 2026-11-19.
    ApiError::modeled(
        "BackupNotFoundException",
        format!("Backup not found: {arn}"),
    )
}

pub(crate) fn table_missing(name: &str) -> ApiError {
    // (memory), the form `DescribeContinuousBackups` answers.
    ApiError::modeled("TableNotFoundException", format!("Table not found: {name}"))
}

/// The backup's key in the backup space: its id, then the item's primary key. The id alone keys the backup's counts.
fn item_prefix(id: &[u8; 16]) -> Vec<u8> {
    id.to_vec()
}

/// Copies a table's items (`from..to` of the items space) into the backup `id`, inside the write transaction.
fn copy_items(
    txn: &redb::WriteTransaction,
    from: &[u8],
    to: &[u8],
    id: &[u8; 16],
) -> Result<(), doze_store::StoreError> {
    use redb::ReadableTable as _;
    let items = txn.open_table(crate::disk::def(Space::Items))?;
    let mut backup = txn.open_table(crate::disk::def(Space::Backup))?;
    let mut key = item_prefix(id);
    for row in items.range::<&[u8]>(from..to)? {
        let (k, v) = row?;
        key.truncate(id.len());
        key.extend_from_slice(k.value().get(16..).unwrap_or_default());
        backup.insert(key.as_slice(), v.value())?;
    }
    Ok(())
}

impl Core {
    pub(crate) fn create_backup(&mut self, cx: &Cx<'_>) -> Result<Json, ApiError> {
        let name = cx.table_name("TableName")?;
        let t = self
            .tables
            .get(&name)
            .cloned()
            .ok_or_else(|| table_missing(&name))?;
        if t.status != crate::meta::Status::Active {
            // (memory)
            return Err(ApiError::modeled(
                "TableInUseException",
                format!("Table is not in a valid state to take a backup: {name}"),
            ));
        }
        let backup_name = str_of(&cx.body, "BackupName").unwrap_or_default();
        let b = self.backup_of(
            &t,
            (cx.region(), cx.account()),
            backup_name,
            false,
            cx.now_ms,
        )?;
        let mut details = details(&b);
        // The answer is made as the backup starts; the backup is whole before the next call.
        crate::req::set(&mut details, "BackupStatus", json!("CREATING"));
        Ok(json!({ "BackupDetails": details }))
    }

    /// Copies the table's items and record into a new backup.
    pub(crate) fn backup_of(
        &mut self,
        t: &Table,
        (region, account): (&str, &str),
        name: &str,
        system: bool,
        now_ms: i64,
    ) -> Result<Backup, ApiError> {
        let id =
            aws_seal::random_bytes::<16>().ok_or_else(|| ApiError::internal("no random bytes"))?;
        let tail = task_id(now_ms).ok_or_else(|| ApiError::internal("no random bytes"))?;
        let table_arn = table_arn(region, account, &t.name);
        // The copy is made by the writer, in the call's own transaction (it sees the table as the call does), not read and staged
        // here on the event loop: 100,000 items held the loop for 85 to 150 ms.
        let (from, to) = (t.id.to_vec(), keys::prefix_end(&t.id));
        self.pending
            .ops
            .push(TxnOp(Box::new(move |txn| copy_items(txn, &from, &to, &id))));
        let (items, bytes) = (0, 0);
        let b = Backup {
            id,
            arn: format!("{table_arn}/backup/{tail}"),
            name: name.to_owned(),
            created_ms: now_ms,
            system,
            table: t.clone(),
            table_arn,
            items,
            bytes,
        };
        self.side_records
            .insert(backup_key(&b.arn), SideRecord::Backup(Box::new(b.clone())));
        Ok(b)
    }

    fn backup(&mut self, arn: &str) -> Result<Backup, ApiError> {
        match self.side_records.get(&backup_key(arn)) {
            Some(SideRecord::Backup(b)) => {
                let b = (**b).clone();
                self.counted(&b)
            }
            _ => Err(not_found(arn)),
        }
    }

    /// The backup with its item count and bytes, counted the first time they are asked for and kept in its record: the writer
    /// makes the copy, so the call that made the backup did not count it. (A backup of an empty table is counted, cheaply, each time.)
    fn counted(&mut self, b: &Backup) -> Result<Backup, ApiError> {
        let mut b = b.clone();
        if b.items > 0 {
            return Ok(b);
        }
        let prefix = item_prefix(&b.id);
        let (mut items, mut bytes) = (0_u64, 0_u64);
        self.disk
            .scan(
                Space::Backup,
                &prefix,
                &keys::prefix_end(&prefix),
                false,
                |_, v| {
                    items += 1;
                    bytes += v.len() as u64;
                    Flow::Continue
                },
            )
            .map_err(|e| ApiError::internal(e.to_string()))?;
        if items > 0 {
            (b.items, b.bytes) = (items, bytes);
            self.side_records
                .insert(backup_key(&b.arn), SideRecord::Backup(Box::new(b.clone())));
        }
        Ok(b)
    }

    pub(crate) fn describe_backup(&mut self, cx: &Cx<'_>) -> Result<Json, ApiError> {
        let arn = str_of(&cx.body, "BackupArn").unwrap_or_default();
        let b = self.backup(arn)?;
        Ok(json!({ "BackupDescription": description(&b, cx.now_ms) }))
    }

    pub(crate) fn delete_backup(&mut self, cx: &Cx<'_>) -> Result<Json, ApiError> {
        let arn = str_of(&cx.body, "BackupArn").unwrap_or_default();
        let b = self.backup(arn)?;
        self.side_records.remove(&backup_key(arn));
        let prefix = item_prefix(&b.id);
        self.pending
            .ranges
            .push((Space::Backup, prefix.clone(), keys::prefix_end(&prefix)));
        let mut shown = description(&b, cx.now_ms);
        if let Some(d) = shown.get_mut("BackupDetails") {
            crate::req::set(d, "BackupStatus", json!("DELETED"));
        }
        Ok(json!({ "BackupDescription": shown }))
    }

    pub(crate) fn list_backups(&mut self, cx: &Cx<'_>) -> Result<Json, ApiError> {
        let body = &cx.body;
        let table = match str_of(body, "TableName") {
            Some(_) => Some(cx.table_name("TableName")?),
            None => None,
        };
        let kind = str_of(body, "BackupType").unwrap_or("USER");
        let (lo, hi) = (
            time_ms_of(body, "TimeRangeLowerBound"),
            time_ms_of(body, "TimeRangeUpperBound"),
        );
        let limit = int_of(body, "Limit")
            .and_then(|l| usize::try_from(l).ok())
            .unwrap_or(LIST_MAX);
        let mut all: Vec<Backup> = self
            .side_records
            .with_prefix("backup/")
            .filter_map(|(_, e)| match e {
                SideRecord::Backup(b) => Some((**b).clone()),
                _ => None,
            })
            .filter(|b| table.as_deref().is_none_or(|t| b.table.name == t))
            .filter(|b| match kind {
                "ALL" => true,
                "SYSTEM" => b.system,
                "USER" => !b.system,
                // AWS Backup's backups are not made here.
                _ => false,
            })
            .filter(|b| lo.is_none_or(|l| b.created_ms >= l) && hi.is_none_or(|h| b.created_ms < h))
            .collect();
        all.sort_by(|a, b| (a.created_ms, &a.arn).cmp(&(b.created_ms, &b.arn)));
        if let Some(start) = str_of(body, "ExclusiveStartBackupArn") {
            let Some(at) = all.iter().position(|b| b.arn == start) else {
                return Err(bad_param("Invalid ExclusiveStartBackupArn"));
            };
            all.drain(..=at);
        }
        let more = all.len() > limit;
        all.truncate(limit);
        let mut summaries = Vec::with_capacity(all.len());
        for b in &all {
            summaries.push(summary(&self.counted(b)?, cx.now_ms));
        }
        let mut out = json!({ "BackupSummaries": summaries });
        if more && let Some(last) = all.last() {
            crate::req::set(&mut out, "LastEvaluatedBackupArn", json!(last.arn));
        }
        Ok(out)
    }

    /// The `SYSTEM` backup AWS keeps of a table with point-in-time recovery on when it is deleted.
    pub(crate) fn system_backup(&mut self, t: &Table, cx: &Cx<'_>) -> Result<(), ApiError> {
        if !t.pitr.enabled {
            return Ok(());
        }
        // (memory) for the name AWS gives it.
        let name = format!("{}$DeletedTableBackup", t.name);
        self.backup_of(t, (cx.region(), cx.account()), &name, true, cx.now_ms)
            .map(drop)
    }

    /// Removes the `SYSTEM` backups past their 35 days.
    pub(crate) fn expire_backups(&mut self, now_ms: i64) {
        let gone: Vec<(String, [u8; 16])> = self
            .side_records
            .with_prefix("backup/")
            .filter_map(|(k, e)| match e {
                SideRecord::Backup(b) if b.system && b.created_ms + SYSTEM_DAYS_MS <= now_ms => {
                    Some((k.to_owned(), b.id))
                }
                _ => None,
            })
            .collect();
        for (key, id) in gone {
            self.side_records.remove(&key);
            let prefix = item_prefix(&id);
            self.pending
                .ranges
                .push((Space::Backup, prefix.clone(), keys::prefix_end(&prefix)));
        }
    }
}

fn kind(b: &Backup) -> &'static str {
    if b.system { "SYSTEM" } else { "USER" }
}

fn details(b: &Backup) -> Json {
    let mut out = json!({
        "BackupArn": b.arn,
        "BackupName": b.name,
        "BackupSizeBytes": b.bytes,
        "BackupStatus": "AVAILABLE",
        "BackupType": kind(b),
        "BackupCreationDateTime": seconds(b.created_ms),
    });
    if b.system {
        crate::req::set(
            &mut out,
            "BackupExpiryDateTime",
            json!(seconds(b.created_ms + SYSTEM_DAYS_MS)),
        );
    }
    out
}

fn summary(b: &Backup, _now_ms: i64) -> Json {
    let mut out = details(b);
    for (k, v) in [
        ("TableName", json!(b.table.name)),
        ("TableId", json!(b.table.id_text())),
        ("TableArn", json!(b.table_arn)),
    ] {
        crate::req::set(&mut out, k, v);
    }
    out
}

fn throughput(t: &Table) -> Json {
    let (r, w) = if t.billing.pay_per_request {
        (0, 0)
    } else {
        (t.billing.read_units, t.billing.write_units)
    };
    json!({"ReadCapacityUnits": r, "WriteCapacityUnits": w})
}

/// `BackupDescription`: the backup, the table it was made of, and the table's features then.
fn description(b: &Backup, _now_ms: i64) -> Json {
    let t = &b.table;
    let mut source = json!({
        "TableName": t.name,
        "TableId": t.id_text(),
        "TableArn": b.table_arn,
        "TableSizeBytes": b.bytes,
        "KeySchema": key_schema(&t.hash, t.range.as_ref()),
        "TableCreationDateTime": seconds(t.created_ms),
        "ProvisionedThroughput": throughput(t),
        "ItemCount": b.items,
        "BillingMode": if t.billing.pay_per_request { "PAY_PER_REQUEST" } else { "PROVISIONED" },
    });
    if let Some((r, w)) = t.on_demand {
        crate::req::set(
            &mut source,
            "OnDemandThroughput",
            json!({"MaxReadRequestUnits": r, "MaxWriteRequestUnits": w}),
        );
    }
    json!({
        "BackupDetails": details(b),
        "SourceTableDetails": source,
        "SourceTableFeatureDetails": features(t),
    })
}

fn features(t: &Table) -> Json {
    let mut out = json!({});
    if !t.lsis.is_empty() {
        let lsis: Vec<Json> = t
            .lsis
            .iter()
            .map(|i| json!({"IndexName": i.name, "KeySchema": crate::describe::index_key_schema(i), "Projection": projection(&i.projection)}))
            .collect();
        crate::req::set(&mut out, "LocalSecondaryIndexes", json!(lsis));
    }
    if !t.gsis.is_empty() {
        let gsis: Vec<Json> = t
            .gsis
            .iter()
            .map(|i| {
                let (r, w) = i.provisioned.unwrap_or((0, 0));
                json!({
                    "IndexName": i.name,
                    "KeySchema": crate::describe::index_key_schema(i),
                    "Projection": projection(&i.projection),
                    "ProvisionedThroughput": {"ReadCapacityUnits": r, "WriteCapacityUnits": w},
                })
            })
            .collect();
        crate::req::set(&mut out, "GlobalSecondaryIndexes", json!(gsis));
    }
    if !t.vectors.is_empty() {
        let vectors: Vec<Json> = t.vectors.iter().map(crate::vector::info).collect();
        crate::req::set(&mut out, "VectorIndexes", json!(vectors));
    }
    if let Some(s) = t.stream.as_ref().filter(|s| s.enabled) {
        crate::req::set(
            &mut out,
            "StreamDescription",
            json!({"StreamEnabled": true, "StreamViewType": s.view}),
        );
    }
    // Recorded 2026-11-19: a table without time to live shows no `TimeToLiveDescription` here at all.
    if t.ttl.enabled {
        let ttl = json!({"TimeToLiveStatus": "ENABLED", "AttributeName": t.ttl.attribute});
        crate::req::set(&mut out, "TimeToLiveDescription", ttl);
    }
    if let Some((kind, key)) = &t.sse {
        let mut sse = json!({"Status": "ENABLED", "SSEType": kind});
        if let Some(k) = key {
            crate::req::set(&mut sse, "KMSMasterKeyArn", json!(k));
        }
        crate::req::set(&mut out, "SSEDescription", sse);
    }
    out
}
