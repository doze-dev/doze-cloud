//! What an actor does with its file for a data question: report its size, compact it, count and clear its tables. Every
//! service's actor keeps its records in one `doze-store` database (none before its first write), so these are written once.

use aws_wire::storage::File;
use doze_store::Db;
use doze_store::records::Records;

/// The file of `db` in `region`, as `doze-aws data` lists it; nothing for an actor that has written nothing yet.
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
