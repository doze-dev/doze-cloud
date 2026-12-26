//! SES's data for a person to see and remove (`doze-cloud aws data`): the sent mail of each region (its messages and their bytes),
//! which can be emptied (all of it, or what was sent before a time); identities, templates and the rest are a few KB of
//! definitions that a reset removes with the rest.

use aws_actor::store::clear;
use aws_actor::{DataAsk, DataReply};
use aws_wire::service::BoxFuture;
use aws_wire::storage::{
    Emptied, File, Kind, Names, Prune, Resource, Storage, StorageError, Usage,
};

use crate::core::{Ask, Core};
use crate::mail::Filter;

/// The name each region's sent mail goes by.
const SENT: &str = "sent mail";

impl Core {
    /// Answers a data question about `region`'s sent mail (usage, a reset and compaction are of the one file).
    pub(crate) async fn data(&mut self, region: &str, ask: DataAsk) -> DataReply {
        match ask {
            DataAsk::Usage => DataReply::Usage(Ok((self.resources(), self.file()))),
            DataAsk::Empty { prune, .. } => {
                DataReply::Emptied(Ok(self.empty_sent(region, prune.before_ms, prune.dry_run)))
            }
            DataAsk::Reset { dry_run } => {
                DataReply::Emptied(self.reset(dry_run).await.map_err(StorageError::Failed))
            }
            DataAsk::Compact => {
                DataReply::Compacted(aws_actor::store::compact(self.db.as_mut()).await)
            }
        }
    }

    fn resources(&self) -> Vec<Resource> {
        let mut by_region: std::collections::BTreeMap<&str, (u64, u64)> =
            std::collections::BTreeMap::new();
        for (_, m) in self.mail.iter() {
            let e = by_region.entry(m.region.as_str()).or_default();
            e.0 += 1;
            e.1 += m.size;
        }
        by_region
            .into_iter()
            .map(|(region, (items, bytes))| Resource {
                region: region.to_owned(),
                kind: Kind::Own,
                name: SENT.to_owned(),
                bytes,
                items,
                notes: Vec::new(),
            })
            .collect()
    }

    fn file(&self) -> File {
        let space = self
            .db
            .as_ref()
            .and_then(|db| db.space().ok())
            .unwrap_or_default();
        File {
            region: String::new(),
            bytes: space.file,
            reclaimable: space.reclaimable(),
        }
    }

    fn empty_sent(&mut self, region: &str, before_ms: Option<i64>, dry_run: bool) -> Emptied {
        let filter = Filter {
            region: Some(region.to_owned()),
            ..Filter::default()
        };
        let gone: Vec<(String, u64)> = self
            .sent(&filter)
            .into_iter()
            .filter(|m| before_ms.is_none_or(|t| m.at_ms < t))
            .map(|m| (m.id.clone(), m.size))
            .collect();
        let done = Emptied {
            items: gone.len() as u64,
            bytes: gone.iter().map(|g| g.1).sum(),
            freed: 0,
        };
        if !dry_run {
            for (id, _) in &gone {
                self.forget_one(id);
            }
        }
        done
    }

    async fn reset(&mut self, dry_run: bool) -> Result<Emptied, String> {
        let items = (self.identities.len()
            + self.templates.len()
            + self.sets.len()
            + self.suppressed.len())
            + (self.lists.len() + self.contacts.len() + self.accounts.len() + self.mail.len());
        let mut done = Emptied {
            items: items as u64,
            bytes: self.mail_bytes,
            freed: 0,
        };
        if dry_run {
            return Ok(done);
        }
        self.wipe();
        let flushed = self.flush();
        aws_actor::Reopen::saved(self.reopen.as_ref(), flushed).await?;
        done.freed = aws_actor::store::compact(self.db.as_mut()).await?;
        Ok(done)
    }

    /// Removes everything: SES as a fresh data directory has it.
    fn wipe(&mut self) {
        clear(&mut self.identities);
        clear(&mut self.dkim_keys);
        clear(&mut self.templates);
        clear(&mut self.sets);
        clear(&mut self.suppressed);
        clear(&mut self.lists);
        clear(&mut self.contacts);
        clear(&mut self.accounts);
        let ids: Vec<String> = self.mail.iter().map(|(k, _)| k.to_owned()).collect();
        for id in ids {
            self.forget_one(&id);
        }
    }
}
impl Storage for crate::SesV1 {
    fn names(&self) -> Names {
        Names {
            one: "region's sent mail",
            many: "regions' sent mail",
            units: "messages",
            empties: true,
            prunes: &["before"],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(self.shared.driver.usage("SES", Ask::Data))
    }

    fn empty<'a>(
        &'a self,
        region: &'a str,
        name: &'a str,
        prune: &'a Prune,
    ) -> BoxFuture<'a, Result<Emptied, StorageError>> {
        Box::pin(async move {
            if name != SENT {
                return Err(StorageError::NotFound);
            }
            self.shared
                .driver
                .empty("SES", Ask::Data, (region, name, prune))
                .await
        })
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(self.shared.driver.reset("SES", Ask::Data, dry_run))
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(self.shared.driver.compact("SES", Ask::Data))
    }
}
