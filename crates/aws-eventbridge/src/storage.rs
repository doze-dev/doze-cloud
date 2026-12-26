//! EventBridge's data for a person to see and remove (`doze-cloud aws data`). A resource is an archive; its bytes are its archived
//! events' rows. Emptying removes the events, whole or those before a time, and keeps the archive with its pattern and retention
//! (its `EventCount` and `SizeBytes` drop to match). Buses, rules, targets, connections, API destinations and replays are
//! definitions: emptying never touches them; a reset removes them, and the default bus comes back on the next call, as on a fresh
//! data directory.

use aws_actor::store::{clear, listed};
use aws_actor::{DataAsk, DataReply};
use aws_wire::service::BoxFuture;
use aws_wire::storage::{
    Emptied, File, Kind, Names, Note, Prune, Resource, Storage, StorageError, Usage,
};

use crate::Eventbridge;
use crate::archives::event_key;
use crate::core::{Core, EVENTS};
use crate::model::Archive;

/// The rows of an archive from its start up to `before` (all of them when `None`).
fn range(a: &Archive, before: Option<i64>) -> (String, String) {
    let from = event_key(&a.account, &a.name, 0, "");
    let to = before.map_or_else(
        || format!("{}/{}0", a.account, a.name),
        |b| event_key(&a.account, &a.name, b.max(0), ""),
    );
    (from, to)
}

/// A rule or a bus holds no events: its units are none.
fn definition(r: Resource) -> Resource {
    Resource { items: 0, ..r }
}

impl Core {
    /// Answers a data question. Deletes are written and on disk before the file is compacted.
    pub(crate) async fn data(&mut self, region: &str, ask: DataAsk) -> DataReply {
        match ask {
            DataAsk::Usage => DataReply::Usage(Ok((self.usage(region), self.file(region)))),
            DataAsk::Empty { name, prune } => DataReply::Emptied(self.empty(&name, &prune).await),
            DataAsk::Reset { dry_run } => {
                DataReply::Emptied(self.reset(dry_run).await.map_err(StorageError::Failed))
            }
            DataAsk::Compact => {
                DataReply::Compacted(aws_actor::store::compact(self.db.as_mut()).await)
            }
        }
    }

    /// The rows in `from..to`, the bytes of their keys and values, and of the values alone (what `SizeBytes` counts).
    fn rows_in(&self, from: &str, to: &str) -> (u64, u64, u64) {
        let mut done = (0, 0, 0);
        match &self.db {
            Some(db) => {
                // WHY: a failed read reports what was counted; the next usage reads again.
                drop(db.scan(EVENTS, from, |k, v| {
                    if k >= to {
                        return false;
                    }
                    done.0 += 1;
                    done.1 += (k.len() + v.len()) as u64;
                    done.2 += v.len() as u64;
                    true
                }));
            }
            None => {
                for (k, v) in self
                    .archived
                    .scan(None, from, to, usize::MAX, false)
                    .unwrap_or_default()
                {
                    done.0 += 1;
                    done.1 += (k.len() + v.len()) as u64;
                    done.2 += v.len() as u64;
                }
            }
        }
        done
    }

    /// The archives with their events, and the rules and buses (not the `default` bus every account has).
    fn usage(&self, region: &str) -> Vec<Resource> {
        let mut all: Vec<Resource> = self
            .archives
            .iter()
            .map(|(_, a)| {
                let (from, to) = range(a, None);
                let (items, bytes, _) = self.rows_in(&from, &to);
                let mut notes = Vec::new();
                if items > 0 && a.retention_days <= 0 {
                    notes.push(Note {
                        bytes,
                        text: "no retention set: its events are kept forever".to_owned(),
                        prune: Some(Prune::default()),
                    });
                }
                Resource {
                    region: region.to_owned(),
                    kind: Kind::Own,
                    name: a.name.clone(),
                    bytes,
                    items,
                    notes,
                }
            })
            .collect();
        let rule = Kind::Also {
            one: "rule",
            many: "rules",
        };
        all.extend(
            listed(&self.rules, region, rule, |_, r| Some(r.name.clone()))
                .into_iter()
                .map(definition),
        );
        let bus = Kind::Also {
            one: "event bus",
            many: "event buses",
        };
        all.extend(
            listed(&self.buses, region, bus, |_, b| {
                (b.name != "default").then(|| b.name.clone())
            })
            .into_iter()
            .map(definition),
        );
        all
    }

    fn file(&self, region: &str) -> File {
        aws_actor::store::file_of(self.db.as_ref(), region)
    }

    async fn empty(&mut self, name: &str, prune: &Prune) -> Result<Emptied, StorageError> {
        if prune.prefix.is_some() || prune.old_versions || prune.unused {
            return Err(StorageError::Unsupported(
                "an archive can be emptied whole, or of the events before a time (--older-than)"
                    .to_owned(),
            ));
        }
        let keys: Vec<String> = self
            .archives
            .iter()
            .filter(|(_, a)| a.name == name)
            .map(|(k, _)| k.to_owned())
            .collect();
        if keys.is_empty() {
            return Err(StorageError::NotFound);
        }
        let mut done = Emptied::default();
        let mut ranges = Vec::new();
        for k in &keys {
            let Some(a) = self.archives.get(k) else {
                continue;
            };
            let (from, to) = range(a, prune.before_ms);
            let (items, bytes, text) = self.rows_in(&from, &to);
            done.items += items;
            done.bytes += bytes;
            ranges.push((k.clone(), from, to, items, text));
        }
        if prune.dry_run || done.items == 0 {
            return Ok(done);
        }
        for (k, from, to, items, text) in ranges {
            self.archived.delete_range(&from, &to);
            if let Some(a) = self.archives.get_mut(&k) {
                a.events = a.events.saturating_sub(items);
                a.bytes = a.bytes.saturating_sub(text);
            }
        }
        done.freed = aws_actor::store::settle(
            None,
            self.flush(),
            aws_actor::store::compact(self.db.as_mut()),
        )
        .await
        .map_err(StorageError::Failed)?;
        Ok(done)
    }

    async fn reset(&mut self, dry_run: bool) -> Result<Emptied, String> {
        let mut done = Emptied::default();
        for (_, a) in self.archives.iter() {
            let (from, to) = range(a, None);
            let (items, bytes, _) = self.rows_in(&from, &to);
            done.items += items;
            done.bytes += bytes;
        }
        if dry_run {
            return Ok(done);
        }
        clear(&mut self.buses);
        clear(&mut self.rules);
        clear(&mut self.archives);
        clear(&mut self.replays);
        clear(&mut self.runs);
        clear(&mut self.connections);
        clear(&mut self.destinations);
        self.archived.delete_range("", "\u{10ffff}");
        self.compiled.clear();
        self.due.clear();
        clear(&mut self.pending);
        clear(&mut self.retries);
        self.purged.clear();
        self.last_caller = None;
        done.freed = aws_actor::store::settle(
            None,
            self.flush(),
            aws_actor::store::compact(self.db.as_mut()),
        )
        .await?;
        Ok(done)
    }
}

impl Storage for Eventbridge {
    fn names(&self) -> Names {
        Names {
            one: "archive",
            many: "archives",
            units: "events",
            empties: true,
            prunes: &["before"],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(self.driver.usage("EventBridge", crate::core::Request::Data))
    }

    fn empty<'a>(
        &'a self,
        region: &'a str,
        name: &'a str,
        prune: &'a Prune,
    ) -> BoxFuture<'a, Result<Emptied, StorageError>> {
        Box::pin(self.driver.empty(
            "EventBridge",
            crate::core::Request::Data,
            (region, name, prune),
        ))
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(
            self.driver
                .reset("EventBridge", crate::core::Request::Data, dry_run),
        )
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(
            self.driver
                .compact("EventBridge", crate::core::Request::Data),
        )
    }
}
