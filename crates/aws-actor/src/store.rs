//! What an actor does with its file for a data question: report its size, compact it, count and clear its tables. Every
//! service's actor keeps its records in one `doze-store` database (none before its first write), so these are written once.

use aws_wire::storage::{File, Kind, Resource};
use doze_store::Db;
use doze_store::records::Records;

/// The file of `db` in `region`, as `doze-cloud aws data` lists it; nothing for an actor that has written nothing yet.
#[must_use]
pub fn file_of(db: Option<&Db>, region: &str) -> File {
    let space = db.and_then(|db| db.space().ok()).unwrap_or_default();
    File {
        region: region.to_owned(),
        bytes: space.file,
        reclaimable: space.reclaimable(),
    }
}

/// Gives the space deletes left in `db` back to the disk, off the actor's thread; the bytes freed.
///
/// # Errors
/// The store's reason.
pub async fn compact(db: Option<&mut Db>) -> Result<u64, String> {
    match db {
        Some(db) => db
            .compact_off_loop()
            .await
            .map(|c| c.freed())
            .map_err(|e| e.to_string()),
        None => Ok(0),
    }
}

/// Removes every record of a table.
pub fn clear<T: serde::Serialize + serde::de::DeserializeOwned>(records: &mut Records<T>) {
    let keys: Vec<String> = records.iter().map(|(k, _)| k.to_owned()).collect();
    for key in keys {
        records.remove(&key);
    }
}

/// How many records a table holds, and the bytes of their rows (key and encoded value).
#[must_use]
pub fn tally<T: serde::Serialize + serde::de::DeserializeOwned>(
    records: &Records<T>,
) -> (u64, u64) {
    records.iter().fold((0, 0), |(n, bytes), (k, v)| {
        let row = doze_store::record::encode("record", 1, v).map_or(0, |b| b.len());
        (n + 1, bytes + (k.len() + row) as u64)
    })
}

/// Every record of a table as a resource `doze-cloud aws data` lists: named by `name` (left out when that is `None`), with the
/// bytes of its row, and one unit.
pub fn listed<T: serde::Serialize + serde::de::DeserializeOwned>(
    records: &Records<T>,
    region: &str,
    kind: Kind,
    name: impl Fn(&str, &T) -> Option<String>,
) -> Vec<Resource> {
    records
        .iter()
        .filter_map(|(k, v)| {
            let row = doze_store::record::encode("record", 1, v).map_or(0, |b| b.len());
            Some(Resource {
                region: region.to_owned(),
                name: name(k, v)?,
                bytes: (k.len() + row) as u64,
                kind,
                items: 1,
                notes: Vec::new(),
            })
        })
        .collect()
}

/// Finishes a data question that removed something (a reset, an emptying): waits until what the actor flushed (`flushed`) is on
/// disk, then gives the space the deletes left back to the disk (`compacting`, the actor's compaction); the bytes freed. A removal
/// is answered only once it is kept: a write that failed is the answer, never the counts of what was asked, and the actor reopens
/// from disk when it has a `reopen` (otherwise its next write fails behind this one and rests it).
///
/// # Errors
/// The flush, the write or the compaction failed.
pub async fn settle<E: std::fmt::Display>(
    reopen: Option<&crate::Reopen>,
    flushed: Result<Option<doze_store::Ack>, E>,
    compacting: impl std::future::Future<Output = Result<u64, String>>,
) -> Result<u64, String> {
    crate::Reopen::saved(reopen, flushed).await?;
    compacting.await
}
