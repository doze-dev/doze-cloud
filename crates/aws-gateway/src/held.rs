//! Operations a service does not build, accepted and kept instead of refused, so that a template that sets one up does not fail.
//!
//! An operation in AWS's model that its service does not serve is decoded and checked against the model like any other (a
//! malformed request gets AWS's validation error), then answered here: 200 with an answer valid against the model, what it was
//! given kept so a later Get, Describe or List finds it and a Delete removes it, a warning logged once per operation and run, and
//! the header `X-Doze-Held: stored, not active` on the answer. Nothing acts on what is kept: a held maintenance window never runs.
//!
//! Some operations stay refused by name (501 `NotImplemented`, `X-Doze-Not-Built`): those whose answer is data an app acts on, where
//! an empty 200 would mislead (`refuse` in `docs/aws/compatibility-notes.toml`), and those whose input or output is a stream.
//!
//! The book is opened on the first held call, so a server that never gets one holds nothing for it.

use std::path::PathBuf;

use aws_schema::tables::{K_EVENT, K_STREAM, Tables};
use aws_wire::ApiError;
use aws_wire::service::{Call, Output, Service};
use serde_json::Value;

mod book;
mod engine;
mod fill;
mod handover;
mod kept;
mod notes;
mod regex;
mod synth;
mod tags;
mod verb;

pub use book::Book;
pub use engine::{Ask, answer, sample};
pub use handover::Older;
pub use kept::Kept;
pub use verb::{Kind, family, kind};

use crate::pipeline::Entry;

/// The header a held answer carries, and its value.
pub(crate) const HEADER: &str = "x-doze-held";
pub(crate) const VALUE: &str = "stored, not active";

/// What the gateway does with an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The service runs it.
    Built,
    /// Accepted and kept, not acted on.
    Held,
    /// Refused by name (501).
    Refused,
}

/// What the gateway does with operation `op` of `service`.
#[must_use]
pub fn verdict(service: &dyn Service, op: u32) -> Verdict {
    if service.serves(op) {
        return Verdict::Built;
    }
    let tables = service.tables();
    let name = tables.op(op).map_or("", |o| o.name);
    if notes::refused(service.meta().sdk_id, name) || service.streams(op) || streams(tables, op) {
        return Verdict::Refused;
    }
    Verdict::Held
}

/// Whether the operation's input or output carries a stream, which nothing can keep or make up.
fn streams(t: &Tables, op: u32) -> bool {
    let Some(o) = t.op(op) else { return false };
    [o.input, o.output]
        .into_iter()
        .flatten()
        .filter_map(|s| t.shape(s))
        .any(|sh| {
            (sh.first..sh.first + sh.count)
                .filter_map(|i| t.member(i))
                .any(|m| m.kind == K_STREAM || m.kind == K_EVENT)
        })
}

/// Whether the call to `op` is held (`Ok(true)`), built (`Ok(false)`), or refused by name (the 501, before its body is read).
pub(crate) fn gate(entry: &Entry, op: u32) -> Result<bool, ApiError> {
    match verdict(&*entry.service, op) {
        Verdict::Built => Ok(false),
        Verdict::Held => Ok(true),
        Verdict::Refused => {
            let name = entry.service.tables().op(op).map_or("", |o| o.name);
            Err(ApiError::new(
                501,
                "NotImplemented",
                format!("{name} is not built in doze-cloud."),
            ))
        }
    }
}

/// The held book of a gateway, opened when first needed.
#[derive(Debug)]
pub struct Held {
    dir: Option<PathBuf>,
    book: tokio::sync::Mutex<Option<Book>>,
    /// The operations already warned about this run.
    warned: std::sync::Mutex<Vec<(&'static str, &'static str)>>,
}

impl Held {
    /// The held book in `dir` (`<data-dir>/held`), opened when first needed; in memory only without one.
    #[must_use]
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            book: tokio::sync::Mutex::new(None),
            warned: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn warn_once(&self, api: &'static str, op: &'static str, why: &str) {
        let mut warned = self
            .warned
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if warned.contains(&(api, op)) {
            return;
        }
        warned.push((api, op));
        tracing::warn!(api, op, "{api} {op} {why}");
    }

    /// What a service only keeps of a call it answers itself (`Service::only_kept`): logged once, and the answer is to be marked.
    pub(crate) fn only_kept(&self, entry: &Entry, call: &Call) -> bool {
        let Some(what) = entry.service.only_kept(call) else {
            return false;
        };
        let name = entry.service.tables().op(call.op).map_or("", |o| o.name);
        let why = format!("is accepted and stored, not active: {what}");
        self.warn_once(entry.service.meta().sdk_id, name, &why);
        true
    }

    /// The answer to a held call, as JSON with the wire's keys (`Value::Null` when the operation has no output).
    pub(crate) async fn answer(&self, entry: &Entry, call: &Call) -> Result<Value, ApiError> {
        let name = entry.service.tables().op(call.op).map_or("", |o| o.name);
        self.warn_once(
            entry.service.meta().sdk_id,
            name,
            "is not built in doze-cloud: accepted and stored, not active (nothing acts on it)",
        );
        let input = input_of(call)?;
        let ask = ask(entry, call, &input);
        let mut guard = self.book.lock().await;
        if guard.is_none() {
            *guard = Some(self.open()?);
        }
        let book = guard
            .as_mut()
            .ok_or_else(|| ApiError::internal("no held store"))?;
        let (out, changed) = answer(book, &ask)?;
        settle(&mut guard, changed).await?;
        Ok(out)
    }

    /// The answer to a built tag call that names a held resource ([`tags`]); `None` when it names none, or nothing is held.
    pub(crate) async fn tags(&self, entry: &Entry, call: &Call) -> Option<Result<Value, ApiError>> {
        let name = entry.service.tables().op(call.op)?.name;
        tags::Verb::of(name)?;
        let mut guard = self.book.lock().await;
        if guard.is_none() {
            // Nothing is held until the book is on disk: a tag call alone does not open it.
            let dir = self.dir.as_ref()?;
            if !book::exists(dir) {
                return None;
            }
            match self.open() {
                Ok(book) => *guard = Some(book),
                Err(e) => return Some(Err(e)),
            }
        }
        let book = guard.as_mut()?;
        let input = input_of(call).ok()?;
        let ask = ask(entry, call, &input);
        Some(match tags::answer(book, &ask)? {
            Ok((out, changed)) => settle(&mut guard, changed).await.map(|()| out),
            Err(e) => Err(e),
        })
    }

    /// The output of a call the gateway decoded: held, a tag call on a held resource, or the service's; and whether it came
    /// from here (the answer is marked).
    pub(crate) async fn serve(
        &self,
        entry: &Entry,
        call: Call,
        held: bool,
    ) -> (Result<Output, ApiError>, bool) {
        match self.ours(entry, &call, held).await {
            Some(output) => (output, true),
            None => (entry.service.call(call).await, false),
        }
    }

    /// The output of a held call, or of a tag call on a held resource; `None` when the service answers.
    pub(crate) async fn ours(
        &self,
        entry: &Entry,
        call: &Call,
        held: bool,
    ) -> Option<Result<Output, ApiError>> {
        if held {
            return Some(self.reply(entry, call).await);
        }
        let v = self.tags(entry, call).await?;
        Some(v.and_then(|v| tree(entry, call.op, &v)))
    }

    /// Every held resource, for a reader outside the gateway (the console). Opens the book only when it is on disk: reading it
    /// makes nothing.
    ///
    /// # Errors
    /// The book is on disk and could not be read.
    pub async fn kept(&self) -> Result<Vec<Kept>, String> {
        let mut guard = self.book.lock().await;
        if guard.is_none() {
            let Some(dir) = self.dir.as_ref().filter(|d| book::exists(d)) else {
                return Ok(Vec::new());
            };
            *guard = Some(Book::open(dir).map_err(|e| e.to_string())?);
        }
        Ok(guard.as_ref().map(kept::all).unwrap_or_default())
    }

    /// Removes every held resource (`doze-cloud aws data reset`, the console's Reset), or on a dry run only counts them. Opens the
    /// book only when it is on disk: a reset of nothing makes nothing.
    ///
    /// # Errors
    /// The book is on disk and could not be read, or the removal could not be written.
    pub async fn reset(&self, dry_run: bool) -> Result<aws_wire::storage::Emptied, String> {
        let mut guard = self.book.lock().await;
        if guard.is_none() {
            let Some(dir) = self.dir.as_ref().filter(|d| book::exists(d)) else {
                return Ok(aws_wire::storage::Emptied::default());
            };
            *guard = Some(Book::open(dir).map_err(|e| e.to_string())?);
        }
        let Some(book) = guard.as_mut() else {
            return Ok(aws_wire::storage::Emptied::default());
        };
        let (items, bytes) = book.tally();
        if !dry_run && items > 0 {
            book.clear();
            settle(&mut guard, true).await.map_err(|e| e.message)?;
        }
        Ok(aws_wire::storage::Emptied {
            items,
            bytes,
            freed: 0,
        })
    }

    fn open(&self) -> Result<Book, ApiError> {
        match &self.dir {
            Some(dir) => Book::open(dir).map_err(|e| {
                ApiError::internal(format!("the held store could not be opened: {e}"))
            }),
            None => Ok(Book::memory()),
        }
    }

    /// The answer to a held call as an output tree.
    pub(crate) async fn reply(&self, entry: &Entry, call: &Call) -> Result<Output, ApiError> {
        let value = self.answer(entry, call).await?;
        tree(entry, call.op, &value)
    }
}

fn tree(entry: &Entry, op: u32, value: &Value) -> Result<Output, ApiError> {
    aws_wire::handler::reply_json(entry.service.tables(), &entry.patterns, op, value)
}

/// The call's input, as JSON with the wire's keys.
fn input_of(call: &Call) -> Result<Value, ApiError> {
    if call.body.trim().is_empty() {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    serde_json::from_str(&call.body)
        .map_err(|_| ApiError::internal("the input could not be read back"))
}

fn ask<'a>(entry: &'a Entry, call: &'a Call, input: &'a Value) -> Ask<'a> {
    let meta = entry.service.meta();
    Ask {
        tables: entry.service.tables(),
        patterns: entry.patterns,
        api: meta.sdk_id,
        service: meta.signing_name,
        op: call.op,
        account: &call.caller.account_id,
        region: &call.caller.region,
        input,
        now_ms: aws_core::time::now_ms(),
    }
}

/// Writes what a call changed, and waits until it is on disk: nothing is answered before it is kept. A failed write closes the
/// book, as a failed save rests an actor (`aws-actor`): what it holds in memory is no longer what is on disk, so the next call
/// opens it again from disk, without the change that failed.
async fn settle(slot: &mut Option<Book>, changed: bool) -> Result<(), ApiError> {
    if !changed {
        return Ok(());
    }
    let Some(book) = slot.as_mut() else {
        return Err(ApiError::internal("no held store"));
    };
    let written = match book.commit() {
        Ok(Some(ack)) => ack.await.map_err(|e| e.to_string()),
        Ok(None) => Ok(()),
        Err(e) => Err(e.to_string()),
    };
    written.map_err(|e| {
        *slot = None;
        ApiError::internal(format!("the held store could not be written: {e}"))
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn held(n: i64) -> book::Held {
        book::Held {
            fields: "{}".to_owned(),
            created_ms: n,
            updated_ms: n,
        }
    }

    #[tokio::test]
    async fn a_failed_write_closes_the_book_and_the_next_call_reads_it_from_disk() {
        let dir = std::env::temp_dir().join(format!("doze-held-{}", std::process::id()));
        drop(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).unwrap();
        let mut slot = Some(Book::open(&dir).unwrap());
        slot.as_mut().unwrap().put("kept".to_owned(), held(1));
        settle(&mut slot, true).await.unwrap();
        let book = slot.as_mut().unwrap();
        book.fail_next_write();
        book.put("lost".to_owned(), held(2));
        assert!(settle(&mut slot, true).await.is_err());
        assert!(slot.is_none(), "the book that failed to write is closed");
        // Opened again, it holds what is on disk: the change that failed is not there, and it takes writes again.
        let mut book = Book::open(&dir).unwrap();
        assert!(book.get("kept").is_some() && book.get("lost").is_none());
        book.put("again".to_owned(), held(3));
        let mut slot = Some(book);
        settle(&mut slot, true).await.unwrap();
        drop(slot);
        assert!(Book::open(&dir).unwrap().get("again").is_some());
        drop(std::fs::remove_dir_all(&dir));
    }
}
