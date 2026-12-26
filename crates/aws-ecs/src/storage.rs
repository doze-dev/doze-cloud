//! ECS's data for a person to see and remove (`doze-cloud aws data`): one resource per task definition family (its revisions are
//! its items) and per cluster. Emptying a family removes its revisions and keeps its number, so a revision is never given
//! twice; a reset removes everything.

use aws_actor::store::clear;
use aws_actor::{DataAsk, DataReply};
use aws_wire::service::BoxFuture;
use aws_wire::storage::{
    Emptied, File, Kind, Names, Prune, Resource, Storage, StorageError, Usage,
};

use crate::Ecs;
use crate::cluster_status::ClusterStatus;
use crate::core::{Core, Effect, Request};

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
                DataReply::Usage(Ok((self.resources(region), file)))
            }
            DataAsk::Empty { name, prune } => {
                DataReply::Emptied(self.empty_family(&name, prune.dry_run))
            }
            DataAsk::Reset { dry_run } => {
                DataReply::Emptied(self.reset(dry_run).await.map_err(StorageError::Failed))
            }
            DataAsk::Compact => {
                DataReply::Compacted(aws_actor::store::compact(self.db.as_mut()).await)
            }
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
                    kind: Kind::Own,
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
                    kind: Kind::Also {
                        one: "cluster",
                        many: "clusters",
                    },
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

    /// Everything goes: definitions, families, clusters, tasks and services. The running tasks' supervisors are stopped, and
    /// the clusters' networks go with them, once that is on disk ([`Effect::Forget`]), so nothing of ECS is left running.
    /// Removes everything and answers once it is on disk (the actor's own flush comes after the answer).
    async fn reset(&mut self, dry_run: bool) -> Result<Emptied, String> {
        let mut done = Emptied {
            items: (self.defs.len()
                + self.clusters.len()
                + self.tasks.len()
                + self.services.len()
                + self.providers.len()
                + self.task_sets.len()) as u64,
            bytes: self.defs.iter().map(|(_, d)| d.body.len() as u64).sum(),
            freed: 0,
        };
        if dry_run {
            return Ok(done);
        }
        let tasks: Vec<String> = self.tasks.iter().map(|(k, _)| k.to_owned()).collect();
        clear(&mut self.defs);
        clear(&mut self.clusters);
        clear(&mut self.families);
        clear(&mut self.tasks);
        clear(&mut self.services);
        clear(&mut self.providers);
        clear(&mut self.task_sets);
        self.effects.push(Effect::Forget { tasks });
        done.freed = aws_actor::store::settle(
            None,
            self.flush(),
            aws_actor::store::compact(self.db.as_mut()),
        )
        .await?;
        Ok(done)
    }
}

impl Storage for Ecs {
    fn names(&self) -> Names {
        Names {
            one: "task definition family",
            many: "task definition families",
            units: "revisions",
            empties: true,
            prunes: &[],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(self.inner.driver.usage("ECS", Request::Data))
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
            self.inner
                .driver
                .empty("ECS", Request::Data, (region, name, prune))
                .await
        })
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(self.inner.driver.reset("ECS", Request::Data, dry_run))
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(self.inner.driver.compact("ECS", Request::Data))
    }
}
