//! Where held resources are kept: one record per resource in `held.redb` under the data directory, keyed by account, region, API,
//! family and the resource's own key, so a family's resources are one range of keys. A change is committed before its call is
//! answered (`docs/port/aws/durability.md`). Without a directory (tests, `doze-cloud aws compat`) the records live in memory only.

use std::path::Path;

use doze_store::records::Records;
use doze_store::{Ack, Db, StoreError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const FILE: &str = "held.redb";
const TABLE: &str = "held";
/// The version of every record here. A change of a record's shape is a new version with a branch that reads the old one.
const VERSION: u8 = 1;
/// Between the parts of a key: a character no name holds.
pub(super) const SEP: char = '\u{1f}';

/// Whether `dir` holds a book: something was held there once.
pub(super) fn exists(dir: &Path) -> bool {
    dir.join(FILE).exists()
}

/// One held resource.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Held {
    /// What it was given, by member name, and the ids made for it: a JSON object (postcard cannot carry a `serde_json::Value`).
    pub(super) fields: String,
    pub(super) created_ms: i64,
    pub(super) updated_ms: i64,
}

impl Held {
    pub(super) fn fields(&self) -> Map<String, Value> {
        match serde_json::from_str(&self.fields) {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        }
    }
}

/// Every held resource.
#[derive(Debug)]
pub struct Book {
    records: Records<Held>,
    db: Option<Db>,
}

impl Book {
    /// A book kept in memory only.
    #[must_use]
    pub fn memory() -> Self {
        Self {
            records: Records::new(TABLE, "held", VERSION),
            db: None,
        }
    }

    /// The book in `dir`, opened (or made) and read.
    pub(crate) fn open(dir: &Path) -> Result<Self, StoreError> {
        let db = Db::open(dir, FILE, &[TABLE])?;
        let read = db.read()?;
        let records = Records::load(TABLE, "held", VERSION, &read)?;
        drop(read);
        Ok(Self {
            records,
            db: Some(db),
        })
    }

    /// The resources whose key starts with `prefix`.
    pub(super) fn scan<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = (&'a str, &'a Held)> {
        self.records.with_prefix(prefix)
    }

    pub(super) fn get(&self, key: &str) -> Option<&Held> {
        self.records.get(key)
    }

    pub(super) fn put(&mut self, key: String, held: Held) {
        self.records.insert(key, held);
    }

    pub(super) fn remove(&mut self, key: &str) -> Option<Held> {
        self.records.remove(key)
    }

    /// Sends what the call changed to the writer; the [`Ack`] resolves when it is on disk. `None` in memory.
    pub(crate) fn commit(&mut self) -> Result<Option<Ack>, StoreError> {
        let changes = vec![self.records.stage()?];
        Ok(self.db.as_ref().and_then(|db| db.submit(changes)))
    }

    /// Makes the next write fail, as a full disk would.
    #[cfg(test)]
    pub(crate) fn fail_next_write(&self) {
        if let Some(db) = &self.db {
            db.fail_next_write();
        }
    }

    /// How many resources are held, and the bytes of what they were given.
    pub(crate) fn tally(&self) -> (u64, u64) {
        self.records.iter().fold((0, 0), |(n, bytes), (k, h)| {
            (n + 1, bytes + (k.len() + h.fields.len()) as u64)
        })
    }

    /// Forgets every held resource; [`Book::commit`] writes it.
    pub(crate) fn clear(&mut self) {
        let keys: Vec<String> = self.records.iter().map(|(k, _)| k.to_owned()).collect();
        for k in keys {
            self.records.remove(&k);
        }
    }

    /// How many resources are held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether none is.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
}
