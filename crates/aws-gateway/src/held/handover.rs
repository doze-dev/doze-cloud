//! Handing held resources over to the service that has since built their operations: an older doze-cloud kept them here, and once
//! the service keeps them itself it takes them from here, so each has one owner. They are read first, and removed only after the
//! service has them on disk.

use serde_json::{Map, Value};

use super::book::{Book, SEP};
use super::fill::field;
use super::tags;
use super::{Held, settle};

/// One held resource, for its service to take over.
#[derive(Clone, Debug)]
pub struct Older {
    pub account: String,
    pub region: String,
    pub family: String,
    /// What it was given, by member name, and the ids made for it.
    pub fields: Map<String, Value>,
    /// Its tags: the ones it was made with, changed by the tag calls since.
    pub tags: Vec<(String, String)>,
    pub created_ms: i64,
    pub updated_ms: i64,
    key: String,
}

impl Held {
    /// The resources held for `api` in `families`. A record that cannot be read is left where it is and said in the log. Opens the
    /// book only when it is on disk, and leaves it closed when it holds none of them.
    ///
    /// # Errors
    /// The book is on disk and could not be read.
    pub async fn older(&self, api: &str, families: &[&str]) -> Result<Vec<Older>, String> {
        let mut guard = self.book.lock().await;
        if let Some(book) = guard.as_ref() {
            return Ok(of(book, api, families));
        }
        let Some(dir) = self.dir.as_ref().filter(|d| super::book::exists(d)) else {
            return Ok(Vec::new());
        };
        let book = Book::open(dir).map_err(|e| e.to_string())?;
        let found = of(&book, api, families);
        if !found.is_empty() {
            *guard = Some(book);
        }
        Ok(found)
    }

    /// Removes what [`Held::older`] found and its service has taken, with its tags; answers once that is on disk.
    ///
    /// # Errors
    /// The removal could not be written.
    pub async fn handed_over(&self, api: &str, taken: &[Older]) -> Result<(), String> {
        let mut guard = self.book.lock().await;
        let Some(book) = guard.as_mut() else {
            return Ok(());
        };
        for r in taken {
            book.remove(&r.key);
            for value in r.fields.values().filter_map(Value::as_str) {
                book.remove(&tags::key(&r.account, &r.region, api, value));
            }
        }
        settle(&mut guard, !taken.is_empty())
            .await
            .map_err(|e| e.message)
    }
}

fn of(book: &Book, api: &str, families: &[&str]) -> Vec<Older> {
    let mut out = Vec::new();
    for (key, held) in book.scan("") {
        let mut parts = key.split(SEP);
        let (Some(account), Some(region), Some(of), Some(family)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if of != api || !families.contains(&family) {
            continue;
        }
        let Ok(Value::Object(fields)) = serde_json::from_str(&held.fields) else {
            tracing::warn!(
                api,
                family,
                account,
                region,
                "a resource an earlier doze-cloud stored cannot be read, and is left where it is"
            );
            continue;
        };
        out.push(Older {
            account: account.to_owned(),
            region: region.to_owned(),
            family: family.to_owned(),
            tags: tags_of(book, (account, region, api), &fields),
            fields,
            created_ms: held.created_ms,
            updated_ms: held.updated_ms,
            key: key.to_owned(),
        });
    }
    out
}

fn tags_of(
    book: &Book,
    (account, region, api): (&str, &str, &str),
    fields: &Map<String, Value>,
) -> Vec<(String, String)> {
    let changed = fields
        .values()
        .filter_map(Value::as_str)
        .find_map(|v| book.get(&tags::key(account, region, api, v)));
    let tags = match changed {
        Some(h) => tags::pairs(h.fields().get("Tags")),
        None => tags::pairs(field(fields, "Tags").or_else(|| field(fields, "TagList"))),
    };
    tags.into_iter()
        .filter_map(|(k, v)| Some((k, v.as_str()?.to_owned())))
        .collect()
}
