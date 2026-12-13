//! ECS's data for a person to see and remove (`doze-aws data`): one resource per task definition family (its revisions are
//! its items) and per cluster. Emptying a family removes its revisions and keeps its number, so a revision is never given
//! twice; a reset removes everything.

use aws_wire::service::BoxFuture;
use aws_wire::storage::{Emptied, File, Names, Prune, Resource, Storage, StorageError, Usage};
use tokio::sync::oneshot;

use crate::Ecs;
use crate::cluster_status::ClusterStatus;
use crate::core::{Core, Effect, Request};

/// What the actor is asked about its data.
#[derive(Debug)]
pub(crate) enum DataAsk {
    Usage,
    Empty { name: String, dry_run: bool },
    Reset { dry_run: bool },
    Compact,
}

/// Its answer.
#[derive(Debug)]
pub(crate) enum DataReply {
    Usage(Vec<Resource>, File),
    Emptied(Result<Emptied, StorageError>),
    Compacted(Result<u64, String>),
}

/// A data question and where its answer goes.
#[derive(Debug)]
pub(crate) struct DataCall {
    pub(crate) region: String,
    pub(crate) ask: DataAsk,
    pub(crate) reply: oneshot::Sender<DataReply>,
}

impl Core {
    /// Answers a data question.
    pub(crate) async fn data(&mut self, region: &str, ask: DataAsk) -> DataReply {
        match ask {
            DataAsk::Usage => {
                let space = self
                    .db
                    .as_ref()
                    .and_then(|db| db.space().ok())
                    .unwrap_or_default();
                let file = File {
                    region: region.to_owned(),
                    bytes: space.file,
                    reclaimable: space.reclaimable(),
                };
                DataReply::Usage(self.resources(region), file)
            }
            DataAsk::Empty { name, dry_run } => {
                DataReply::Emptied(self.empty_family(&name, dry_run))
            }
            DataAsk::Reset { dry_run } => DataReply::Emptied(Ok(self.reset(dry_run))),
            DataAsk::Compact => DataReply::Compacted(match self.db.as_mut() {
                Some(db) => db
                    .compact_off_loop()
                    .await
                    .map(|c| c.freed())
                    .map_err(|e| e.to_string()),
                None => Ok(0),
            }),
        }
    }

    fn resources(&self, region: &str) -> Vec<Resource> {
        let mut out: Vec<Resource> = Vec::new();
        for (_, d) in self.defs.iter() {
            match out.last_mut() {
                Some(r) if r.name == d.family => {
                    r.items += 1;
                    r.bytes += d.body.len() as u64;
                }
                _ => out.push(Resource {
                    region: region.to_owned(),
                    name: d.family.clone(),
                    bytes: d.body.len() as u64,
                    items: 1,
                    notes: Vec::new(),
                }),
            }
        }
        out.extend(
            self.clusters
                .iter()
                .filter(|(_, c)| c.status == ClusterStatus::Active)
                .map(|(_, c)| Resource {
                    region: region.to_owned(),
                    name: c.name.clone(),
                    bytes: 0,
                    items: 0,
                    notes: Vec::new(),
                }),
        );
        out
    }

    fn empty_family(&mut self, name: &str, dry_run: bool) -> Result<Emptied, StorageError> {
        let keys: Vec<(String, u64)> = self
            .defs
            .iter()
            .filter(|(_, d)| d.family == name)
            .map(|(k, d)| (k.to_owned(), d.body.len() as u64))
            .collect();
        if keys.is_empty() {
            return Err(StorageError::NotFound);
        }
        let done = Emptied {
            items: keys.len() as u64,
            bytes: keys.iter().map(|(_, b)| b).sum(),
            freed: 0,
        };
        if !dry_run {
            for (k, _) in keys {
                self.defs.remove(&k);
            }
        }
        Ok(done)
    }

    /// Everything goes: definitions, families, clusters, tasks and services. The running tasks' supervisors are stopped and the
    /// clusters' networks removed once that is on disk ([`Effect::Forget`]), so nothing of ECS is left running.
    fn reset(&mut self, dry_run: bool) -> Emptied {
        let done = Emptied {
            items: (self.defs.len() + self.clusters.len() + self.tasks.len() + self.services.len())
                as u64,
            bytes: self.defs.iter().map(|(_, d)| d.body.len() as u64).sum(),
            freed: 0,
        };
        if dry_run {
            return done;
        }
        let tasks: Vec<String> = self.tasks.iter().map(|(k, _)| k.to_owned()).collect();
        let clusters: Vec<String> = self.clusters.iter().map(|(_, c)| c.name.clone()).collect();
        clear(&mut self.defs);
        clear(&mut self.clusters);
        clear(&mut self.families);
        clear(&mut self.tasks);
        clear(&mut self.services);
        self.effects.push(Effect::Forget { tasks, clusters });
        done
    }
}

/// Removes every record of `r`.
fn clear<T: serde::Serialize + serde::de::DeserializeOwned>(
    r: &mut doze_store::records::Records<T>,
) {
    let keys: Vec<String> = r.iter().map(|(k, _)| k.to_owned()).collect();
    for k in keys {
        r.remove(&k);
    }
}

impl Ecs {
    async fn ask_data(&self, region: &str, ask: DataAsk) -> Option<DataReply> {
        let (reply, answer) = oneshot::channel();
        let call = DataCall {
            region: region.to_owned(),
            ask,
            reply,
        };
        self.ask(region, Request::Data(Box::new(call))).await.ok()?;
        answer.await.ok()
    }
}

impl Storage for Ecs {
    fn names(&self) -> Names {
        Names {
            one: "task definition family",
            many: "task definition families and clusters",
            units: "revisions",
            prunes: &[],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(async move {
            let mut usage = Usage::default();
            for region in self.regions() {
                match self.ask_data(&region, DataAsk::Usage).await {
                    Some(DataReply::Usage(resources, file)) => {
                        usage.resources.extend(resources);
                        usage.files.push(file);
                    }
                    _ => return Err(format!("ECS in {region} did not answer")),
                }
            }
            Ok(usage)
        })
    }

    fn empty<'a>(
        &'a self,
        region: &'a str,
        name: &'a str,
        prune: &'a Prune,
    ) -> BoxFuture<'a, Result<Emptied, StorageError>> {
        Box::pin(async move {
            if prune.before_ms.is_some()
                || prune.prefix.is_some()
                || prune.old_versions
                || prune.unused
            {
                return Err(StorageError::Unsupported(
                    "a task definition family is emptied whole: its revisions are removed"
                        .to_owned(),
                ));
            }
            let ask = DataAsk::Empty {
                name: name.to_owned(),
                dry_run: prune.dry_run,
            };
            match self.ask_data(region, ask).await {
                Some(DataReply::Emptied(done)) => done,
                _ => Err(StorageError::Failed(format!(
                    "ECS in {region} did not answer"
                ))),
            }
        })
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(async move {
            let mut total = Emptied::default();
            for region in self.regions() {
                match self.ask_data(&region, DataAsk::Reset { dry_run }).await {
                    Some(DataReply::Emptied(Ok(done))) => total.add(done),
                    Some(DataReply::Emptied(Err(e))) => return Err(e.to_string()),
                    _ => return Err(format!("ECS in {region} did not answer")),
                }
            }
            Ok(total)
        })
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(async move {
            let mut freed = 0;
            for region in self.regions() {
                match self.ask_data(&region, DataAsk::Compact).await {
                    Some(DataReply::Compacted(Ok(n))) => freed += n,
                    Some(DataReply::Compacted(Err(e))) => return Err(e),
                    _ => return Err(format!("ECS in {region} did not answer")),
                }
            }
            Ok(freed)
        })
    }
}
