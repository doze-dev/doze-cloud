//! CloudFormation's data for a person to see and remove (`doze-cloud aws data`). A resource is a stack name; its bytes are the rows of
//! its stacks (template as given and as processed, parameters, resources), their events and change sets. What grows unnoticed is
//! deleted stacks: AWS lists a `DELETE_COMPLETE` stack for 90 days; here nothing ages one out, so each create-and-delete leaves a
//! stack with its templates and events behind. They are noted, and emptying a name removes its deleted stacks (all, or those
//! deleted before a time) with their events and change sets. A live stack, its events and what it provisioned are never touched by
//! emptying. A reset removes every stack record; it does not delete what the stacks provisioned in other services (reset those, or
//! everything, to start again).

use aws_actor::store::clear;
use aws_actor::{DataAsk, DataReply};
use std::collections::BTreeMap;

use aws_wire::service::BoxFuture;
use aws_wire::storage::{
    Emptied, File, Kind, Names, Note, Prune, Resource, Storage, StorageError, Usage,
};
use doze_store::record;

use crate::Cloudformation;
use crate::core::{Core, VERSION};
use crate::model::Stack;
use crate::status::Status;

fn encoded<T: serde::Serialize>(key: &str, value: &T) -> u64 {
    (key.len() + record::encode("record", VERSION, value).map_or(0, |b| b.len())) as u64
}

/// One stack's rows: its events and the bytes of everything it owns.
#[derive(Default, Clone, Copy)]
struct Size {
    events: u64,
    bytes: u64,
}

/// What a stack name holds: live and deleted.
#[derive(Default)]
struct Tally {
    live: Size,
    deleted: Size,
    live_count: u64,
    deleted_count: u64,
}

/// `1 deleted stack`, `3 deleted stacks`.
fn deleted(n: u64) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} deleted stack{s}")
}

fn is_deleted(s: &Stack) -> bool {
    s.status == Status::DeleteComplete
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

    /// The size of each stack, by stack id.
    fn sizes(&self) -> BTreeMap<String, Size> {
        let mut by: BTreeMap<String, Size> = self
            .stacks
            .iter()
            .map(|(k, s)| {
                (
                    s.id.clone(),
                    Size {
                        events: 0,
                        bytes: encoded(k, s),
                    },
                )
            })
            .collect();
        for (k, e) in self.events.iter() {
            let size = by.entry(e.stack_id.clone()).or_default();
            size.events += 1;
            size.bytes += encoded(k, e);
        }
        for (k, c) in self.change_sets.iter() {
            by.entry(c.stack_id.clone()).or_default().bytes += encoded(k, c);
        }
        for (k, d) in self.detections.iter() {
            by.entry(d.stack_id.clone()).or_default().bytes += encoded(k, d);
        }
        for (k, d) in self.drifts.iter() {
            by.entry(d.stack_id.clone()).or_default().bytes += encoded(k, d);
        }
        for (k, o) in self.operations.iter() {
            by.entry(o.stack_id.clone()).or_default().bytes += encoded(k, o);
        }
        by
    }

    fn usage(&self, region: &str) -> Vec<Resource> {
        let sizes = self.sizes();
        let mut by: BTreeMap<String, Tally> = BTreeMap::new();
        for (_, s) in self.stacks.iter() {
            let size = sizes.get(&s.id).copied().unwrap_or_default();
            let t = by.entry(s.name.clone()).or_default();
            let slot = if is_deleted(s) {
                t.deleted_count += 1;
                &mut t.deleted
            } else {
                t.live_count += 1;
                &mut t.live
            };
            slot.events += size.events;
            slot.bytes += size.bytes;
        }
        by.into_iter()
            .map(|(name, t)| {
                let mut notes = Vec::new();
                if t.deleted_count > 0 {
                    notes.push(Note {
                        bytes: t.deleted.bytes,
                        text: format!(
                            "in {}, kept with templates and events",
                            deleted(t.deleted_count)
                        ),
                        prune: Some(Prune::default()),
                    });
                }
                Resource {
                    region: region.to_owned(),
                    kind: if t.live_count == 0 {
                        Kind::Also {
                            one: "deleted stack",
                            many: "deleted stacks",
                        }
                    } else {
                        Kind::Own
                    },
                    name,
                    bytes: t.live.bytes + t.deleted.bytes,
                    items: t.live.events + t.deleted.events,
                    notes,
                }
            })
            .collect()
    }

    fn file(&self, region: &str) -> File {
        aws_actor::store::file_of(self.db.as_ref(), region)
    }

    async fn empty(&mut self, name: &str, prune: &Prune) -> Result<Emptied, StorageError> {
        if prune.prefix.is_some() || prune.old_versions || prune.unused {
            return Err(StorageError::Unsupported(
                "a stack name can be emptied of its deleted stacks, all or those deleted before a time (--older-than); a live stack is changed through CloudFormation"
                    .to_owned(),
            ));
        }
        if !self.stacks.iter().any(|(_, s)| s.name == name) {
            return Err(StorageError::NotFound);
        }
        let doomed: Vec<(String, String)> = self
            .stacks
            .iter()
            .filter(|(_, s)| {
                s.name == name
                    && is_deleted(s)
                    && prune
                        .before_ms
                        .is_none_or(|b| s.deleted_ms.unwrap_or(s.created_ms) < b)
            })
            .map(|(k, s)| (k.to_owned(), s.id.clone()))
            .collect();
        let sizes = self.sizes();
        let mut done = Emptied::default();
        for (_, id) in &doomed {
            let size = sizes.get(id).copied().unwrap_or_default();
            done.items += size.events;
            done.bytes += size.bytes;
        }
        if prune.dry_run || doomed.is_empty() {
            return Ok(done);
        }
        for (key, id) in &doomed {
            self.forget_stack(key, id);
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

    /// Removes a stack's record, events and change sets.
    fn forget_stack(&mut self, key: &str, id: &str) {
        self.stacks.remove(key);
        let events: Vec<String> = self
            .events
            .iter()
            .filter(|(_, e)| e.stack_id == id)
            .map(|(k, _)| k.to_owned())
            .collect();
        for k in events {
            self.events.remove(&k);
        }
        let sets: Vec<String> = self
            .change_sets
            .iter()
            .filter(|(_, c)| c.stack_id == id)
            .map(|(k, _)| k.to_owned())
            .collect();
        for k in sets {
            self.change_sets.remove(&k);
        }
        self.forget_drift(id);
        let ops: Vec<String> = self
            .operations
            .iter()
            .filter(|(_, o)| o.stack_id == id)
            .map(|(k, _)| k.to_owned())
            .collect();
        for k in ops {
            self.operations.remove(&k);
        }
    }

    async fn reset(&mut self, dry_run: bool) -> Result<Emptied, String> {
        let mut done = Emptied::default();
        for size in self.sizes().values() {
            done.items += size.events;
            done.bytes += size.bytes;
        }
        if dry_run {
            return Ok(done);
        }
        clear(&mut self.stacks);
        clear(&mut self.events);
        clear(&mut self.change_sets);
        clear(&mut self.detections);
        clear(&mut self.drifts);
        clear(&mut self.operations);
        self.outbox.clear();
        self.started.clear();
        self.checks.clear();
        done.freed = aws_actor::store::settle(
            None,
            self.flush(),
            aws_actor::store::compact(self.db.as_mut()),
        )
        .await?;
        Ok(done)
    }
}

impl Storage for Cloudformation {
    fn names(&self) -> Names {
        Names {
            one: "stack",
            many: "stacks",
            units: "events",
            empties: true,
            prunes: &["before"],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(
            self.driver
                .usage("CloudFormation", crate::core::Request::Data),
        )
    }

    fn empty<'a>(
        &'a self,
        region: &'a str,
        name: &'a str,
        prune: &'a Prune,
    ) -> BoxFuture<'a, Result<Emptied, StorageError>> {
        Box::pin(self.driver.empty(
            "CloudFormation",
            crate::core::Request::Data,
            (region, name, prune),
        ))
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(
            self.driver
                .reset("CloudFormation", crate::core::Request::Data, dry_run),
        )
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(
            self.driver
                .compact("CloudFormation", crate::core::Request::Data),
        )
    }
}
