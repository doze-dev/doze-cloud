//! CloudWatch's data for a person to see and remove (`doze-cloud aws data`). A resource is a metric namespace; its bytes are its metrics'
//! stored data points (one row per metric, minute or second, and unit) and the metrics' own rows. Emptying removes the data points,
//! whole or those before a time; a metric left with no data is removed with them, as on AWS a metric with no data stops being
//! listed. Alarms and dashboards are definitions: they stay.
//!
//! Alarm history is a resource of its own, named `(alarm history)` (no namespace can hold a parenthesis): it belongs to alarms,
//! not to a namespace (a composite alarm has none), and emptying it, whole or before a time, keeps the alarms.

use aws_actor::store::clear;
use aws_actor::{DataAsk, DataReply};
use std::collections::BTreeMap;

use aws_wire::service::BoxFuture;
use aws_wire::storage::{
    Emptied, File, Kind, Names, Prune, Resource, Storage, StorageError, Usage,
};
use doze_store::record;

use crate::Cloudwatch;
use crate::core::{Core, SAMPLES, VERSION};
use crate::model::{History, sample_key};

/// The resource alarm history is reported as.
pub(crate) const ALARM_HISTORY: &str = "(alarm history)";

/// A sample row's series number and bucket start, read from its key.
fn key_parts(key: &str) -> Option<(u32, i64)> {
    let no = u32::from_str_radix(key.get(..8)?, 16).ok()?;
    let at = i64::from_str_radix(key.get(9..25)?, 16).ok()?;
    Some((no, at))
}

fn encoded<T: serde::Serialize>(what: &str, value: &T) -> u64 {
    record::encode(what, VERSION, value).map_or(0, |b| b.len() as u64)
}

/// What a namespace holds: rows and bytes of data points, by series number.
#[derive(Default)]
struct Points {
    by_series: BTreeMap<u32, (u64, u64)>,
}

impl Core {
    /// Answers a data question. Deletes are written and on disk before the file is compacted.
    pub(crate) async fn data(&mut self, region: &str, ask: DataAsk) -> DataReply {
        match ask {
            DataAsk::Usage => DataReply::Usage(Ok((self.usage(region), self.file(region)))),
            DataAsk::Empty { name, prune } => DataReply::Emptied(self.empty(&name, &prune).await),
            DataAsk::Reset { dry_run } => {
                let done = self.reset(dry_run).await;
                if !dry_run {
                    self.forget_watched(region);
                }
                DataReply::Emptied(done.map_err(StorageError::Failed))
            }
            DataAsk::Compact => {
                DataReply::Compacted(aws_actor::store::compact(self.db.as_mut()).await)
            }
        }
    }

    /// The data points before `before` (all of them when `None`), by series.
    fn points(&self, before: Option<i64>) -> Points {
        let mut points = Points::default();
        let mut each = |key: &str, len: usize| {
            if let Some((no, at)) = key_parts(key)
                && before.is_none_or(|b| at < b)
            {
                let slot = points.by_series.entry(no).or_default();
                slot.0 += 1;
                slot.1 += (key.len() + len) as u64;
            }
        };
        match &self.db {
            Some(db) => {
                // WHY: a failed read reports what was counted; the next usage reads again.
                drop(db.scan(SAMPLES, "", |k, v| {
                    each(k, v.len());
                    true
                }));
            }
            None => {
                for (k, v) in self
                    .samples
                    .scan(None, "", "\u{10ffff}", usize::MAX, false)
                    .unwrap_or_default()
                {
                    each(&k, v.len());
                }
            }
        }
        points
    }

    fn usage(&self, region: &str) -> Vec<Resource> {
        let points = self.points(None);
        let mut by: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for (key, s) in self.series.iter() {
            let slot = by.entry(s.namespace.clone()).or_default();
            let (rows, bytes) = points.by_series.get(&s.no).copied().unwrap_or_default();
            slot.0 += rows;
            slot.1 += bytes + (key.len() as u64) + encoded("metric", s);
        }
        let mut resources: Vec<Resource> = by
            .into_iter()
            .map(|(name, (items, bytes))| Resource {
                region: region.to_owned(),
                kind: Kind::Own,
                name,
                bytes,
                items,
                notes: Vec::new(),
            })
            .collect();
        let (items, bytes) = self.history_size(None);
        if items > 0 {
            resources.push(Resource {
                region: region.to_owned(),
                kind: Kind::Leftover,
                name: ALARM_HISTORY.to_owned(),
                bytes,
                items,
                notes: Vec::new(),
            });
        }
        resources
    }

    /// The alarm history entries before `before` (all when `None`), and the bytes of the rows that hold them.
    fn history_size(&self, before: Option<i64>) -> (u64, u64) {
        let mut done = (0, 0);
        for (key, h) in self.history.iter() {
            let gone = h
                .items
                .iter()
                .filter(|i| before.is_none_or(|b| i.at_ms < b))
                .count() as u64;
            if gone == 0 {
                continue;
            }
            let whole = (key.len() as u64) + encoded("alarm history", h);
            done.0 += gone;
            done.1 += whole * gone / (h.items.len() as u64).max(1);
        }
        done
    }

    fn file(&self, region: &str) -> File {
        aws_actor::store::file_of(self.db.as_ref(), region)
    }

    async fn empty(&mut self, name: &str, prune: &Prune) -> Result<Emptied, StorageError> {
        if prune.prefix.is_some() || prune.old_versions || prune.unused {
            return Err(StorageError::Unsupported(
                "a namespace (or the alarm history) can be emptied whole, or of the data before a time (--older-than)"
                    .to_owned(),
            ));
        }
        if name == ALARM_HISTORY {
            return self.empty_history(prune).await;
        }
        let series: Vec<(String, u32, i64)> = self
            .series
            .iter()
            .filter(|(_, s)| s.namespace == name)
            .map(|(k, s)| (k.to_owned(), s.no, s.last_ms))
            .collect();
        if series.is_empty() {
            return Err(StorageError::NotFound);
        }
        let points = self.points(prune.before_ms);
        let mut done = Emptied::default();
        for (key, no, last_ms) in &series {
            let (rows, bytes) = points.by_series.get(no).copied().unwrap_or_default();
            done.items += rows;
            done.bytes += bytes;
            if prune.before_ms.is_none_or(|b| *last_ms < b)
                && let Some(s) = self.series.get(key)
            {
                done.bytes += (key.len() as u64) + encoded("metric", s);
            }
        }
        if prune.dry_run || done.bytes == 0 {
            return Ok(done);
        }
        for (key, no, last_ms) in series {
            match prune.before_ms {
                Some(before) if last_ms >= before => {
                    for high in [false, true] {
                        self.samples.delete_range(
                            &sample_key(no, high, 0, 0),
                            &sample_key(no, high, before, 0),
                        );
                    }
                }
                _ => {
                    self.series.remove(&key);
                    self.samples
                        .delete_range(&format!("{no:08x}"), &format!("{:08x}", no + 1));
                }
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

    async fn empty_history(&mut self, prune: &Prune) -> Result<Emptied, StorageError> {
        let (items, bytes) = self.history_size(prune.before_ms);
        let mut done = Emptied {
            items,
            bytes,
            freed: 0,
        };
        if prune.dry_run || items == 0 {
            return Ok(done);
        }
        let keys: Vec<String> = self.history.iter().map(|(k, _)| k.to_owned()).collect();
        for key in keys {
            let Some(h) = self.history.get(&key) else {
                continue;
            };
            let kept: Vec<_> = h
                .items
                .iter()
                .filter(|i| prune.before_ms.is_some_and(|b| i.at_ms >= b))
                .cloned()
                .collect();
            if kept.len() == h.items.len() {
                continue;
            }
            if kept.is_empty() {
                self.history.remove(&key);
            } else {
                self.history.insert(key, History { items: kept });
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
        let points = self.points(None);
        let (h_items, h_bytes) = self.history_size(None);
        let mut done = Emptied {
            items: h_items,
            bytes: h_bytes,
            freed: 0,
        };
        for (rows, bytes) in points.by_series.values() {
            done.items += rows;
            done.bytes += bytes;
        }
        if dry_run {
            return Ok(done);
        }
        clear(&mut self.series);
        clear(&mut self.alarms);
        clear(&mut self.history);
        clear(&mut self.docs);
        self.samples.delete_range("", "\u{10ffff}");
        self.due.clear();
        self.outbox.clear();
        self.to_evaluate.clear();
        self.trimmed_ms = 0;
        done.freed = aws_actor::store::settle(
            None,
            self.flush(),
            aws_actor::store::compact(self.db.as_mut()),
        )
        .await?;
        Ok(done)
    }
}

impl Storage for Cloudwatch {
    fn names(&self) -> Names {
        Names {
            one: "namespace",
            many: "namespaces",
            units: "data points",
            empties: true,
            prunes: &["before"],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(self.driver.usage("CloudWatch", crate::core::Request::Data))
    }

    fn empty<'a>(
        &'a self,
        region: &'a str,
        name: &'a str,
        prune: &'a Prune,
    ) -> BoxFuture<'a, Result<Emptied, StorageError>> {
        Box::pin(self.driver.empty(
            "CloudWatch",
            crate::core::Request::Data,
            (region, name, prune),
        ))
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(
            self.driver
                .reset("CloudWatch", crate::core::Request::Data, dry_run),
        )
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(
            self.driver
                .compact("CloudWatch", crate::core::Request::Data),
        )
    }
}
