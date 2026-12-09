//! SES's data for a person to see and remove (`doze-aws data`): the sent mail of each region (its messages and their bytes),
//! which can be emptied (all of it, or what was sent before a time); identities, templates and the rest are a few KB of
//! definitions that a reset removes with the rest.

use aws_wire::service::BoxFuture;
use aws_wire::storage::{Emptied, File, Names, Prune, Resource, Storage, StorageError, Usage};
use tokio::sync::oneshot;

use crate::core::{Ask, Core, FILE};
use crate::mail::Filter;

/// What the actor is asked about its data.
#[derive(Debug)]
pub(crate) enum DataAsk {
    Usage,
    Empty {
        region: String,
        before_ms: Option<i64>,
        dry_run: bool,
    },
    Reset {
        dry_run: bool,
    },
    Compact,
}

/// Its answer.
#[derive(Debug)]
pub(crate) enum DataReply {
    Usage(Vec<Resource>, File),
    Emptied(Result<Emptied, String>),
    Compacted(Result<u64, String>),
}

/// A data question and where its answer goes.
#[derive(Debug)]
pub(crate) struct DataCall {
    pub(crate) ask: DataAsk,
    pub(crate) reply: oneshot::Sender<DataReply>,
}

/// The name each region's sent mail goes by.
const SENT: &str = "sent mail";

impl Core {
    pub(crate) async fn data(&mut self, ask: DataAsk) -> DataReply {
        match ask {
            DataAsk::Usage => DataReply::Usage(self.resources(), self.file()),
            DataAsk::Empty {
                region,
                before_ms,
                dry_run,
            } => DataReply::Emptied(Ok(self.empty_sent(&region, before_ms, dry_run))),
            DataAsk::Reset { dry_run } => DataReply::Emptied(self.reset(dry_run).await),
            DataAsk::Compact => DataReply::Compacted(self.compact().await),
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
        if let Ok(Some(saved)) = self.flush() {
            saved.await.map_err(|e| e.to_string())?;
        }
        done.freed = self.compact().await?;
        Ok(done)
    }

    /// Removes everything: SES as a fresh data directory has it.
    fn wipe(&mut self) {
        clear(&mut self.identities);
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

    async fn compact(&mut self) -> Result<u64, String> {
        match self.db.as_mut() {
            Some(db) => db
                .compact_off_loop()
                .await
                .map(|c| c.freed())
                .map_err(|e| e.to_string()),
            None => Ok(0),
        }
    }
}

fn clear<T: serde::Serialize + serde::de::DeserializeOwned>(
    records: &mut doze_store::records::Records<T>,
) {
    let keys: Vec<String> = records.iter().map(|(k, _)| k.to_owned()).collect();
    for key in keys {
        records.remove(&key);
    }
}

impl crate::Shared {
    async fn ask_data(&self, ask: DataAsk) -> Option<DataReply> {
        let (reply, answer) = oneshot::channel();
        let answered = self.ask(Ask::Data(Box::new(DataCall { ask, reply }))).await;
        answered.reply.ok()?;
        answer.await.ok()
    }

    /// Whether SES has a file: a question about its data never makes one.
    fn on_disk(&self) -> bool {
        self.dir.join(FILE).exists()
    }
}

impl Storage for crate::SesV1 {
    fn names(&self) -> Names {
        Names {
            one: "region's sent mail",
            many: "regions' sent mail",
            units: "messages",
            prunes: &["before"],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(async move {
            if !self.shared.on_disk() {
                return Ok(Usage::default());
            }
            match self.shared.ask_data(DataAsk::Usage).await {
                Some(DataReply::Usage(resources, file)) => Ok(Usage {
                    resources,
                    files: vec![file],
                }),
                _ => Err("SES did not answer".to_owned()),
            }
        })
    }

    fn empty<'a>(
        &'a self,
        region: &'a str,
        name: &'a str,
        prune: &'a Prune,
    ) -> BoxFuture<'a, Result<Emptied, StorageError>> {
        Box::pin(async move {
            if name != SENT || !self.shared.on_disk() {
                return Err(StorageError::NotFound);
            }
            let ask = DataAsk::Empty {
                region: region.to_owned(),
                before_ms: prune.before_ms,
                dry_run: prune.dry_run,
            };
            match self.shared.ask_data(ask).await {
                Some(DataReply::Emptied(Ok(done))) => Ok(done),
                Some(DataReply::Emptied(Err(e))) => Err(StorageError::Failed(e)),
                _ => Err(StorageError::Failed("SES did not answer".to_owned())),
            }
        })
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(async move {
            if !self.shared.on_disk() {
                return Ok(Emptied::default());
            }
            match self.shared.ask_data(DataAsk::Reset { dry_run }).await {
                Some(DataReply::Emptied(r)) => r,
                _ => Err("SES did not answer".to_owned()),
            }
        })
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(async move {
            if !self.shared.on_disk() {
                return Ok(0);
            }
            match self.shared.ask_data(DataAsk::Compact).await {
                Some(DataReply::Compacted(r)) => r,
                _ => Err("SES did not answer".to_owned()),
            }
        })
    }
}
