//! ECR's data for a person to see and remove (`doze-aws data`). A repository's bytes are its images' sizes (the layers they
//! name, counted once per image, so layers two images share are counted twice). Emptying a repository removes its images and
//! keeps it; a reset removes every repository and the region's content store. The content store gives the bytes back once
//! nothing refers to them (`store.rs`).

use aws_wire::service::BoxFuture;
use aws_wire::storage::{Emptied, File, Names, Prune, Resource, Storage, StorageError, Usage};
use tokio::sync::oneshot;

use crate::Ecr;
use crate::core::{Core, Effect, Request};
use crate::images::Wanted;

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
            DataAsk::Empty { name, dry_run } => DataReply::Emptied(self.empty_repo(&name, dry_run)),
            DataAsk::Reset { dry_run } => DataReply::Emptied(Ok(self.reset(dry_run))),
            DataAsk::Compact => DataReply::Compacted(self.compact().await),
        }
    }

    fn resources(&self, region: &str) -> Vec<Resource> {
        self.repos
            .iter()
            .map(|(_, repo)| {
                let images = self.images_in(&repo.account, &repo.name);
                Resource {
                    region: region.to_owned(),
                    name: repo.name.clone(),
                    bytes: images.iter().map(|(_, i)| i.size).sum(),
                    items: images.len() as u64,
                    notes: Vec::new(),
                }
            })
            .collect()
    }

    fn empty_repo(&mut self, name: &str, dry_run: bool) -> Result<Emptied, StorageError> {
        let repo = self
            .repos
            .iter()
            .find(|(_, r)| r.name == name)
            .map(|(_, r)| r.clone())
            .ok_or(StorageError::NotFound)?;
        let images = self.images_in(&repo.account, &repo.name);
        let done = Emptied {
            items: images.len() as u64,
            bytes: images.iter().map(|(_, i)| i.size).sum(),
            freed: 0,
        };
        if dry_run {
            return Ok(done);
        }
        // Indexes first, so no manifest is kept for being named by one.
        let mut order: Vec<_> = images.into_iter().map(|(_, i)| i).collect();
        order.sort_by_key(|i| i.children.is_empty());
        for image in order {
            let wanted = Wanted {
                digest: Some(image.digest),
                tag: None,
            };
            drop(self.delete_one(&repo.account, &repo.name, &wanted));
        }
        Ok(done)
    }

    fn reset(&mut self, dry_run: bool) -> Emptied {
        let done = Emptied {
            items: self.images.len() as u64,
            bytes: self.images.iter().map(|(_, i)| i.size).sum(),
            freed: 0,
        };
        if dry_run {
            return done;
        }
        for records in [self
            .repos
            .iter()
            .map(|(k, _)| k.to_owned())
            .collect::<Vec<_>>()]
        {
            for key in records {
                self.repos.remove(&key);
            }
        }
        let keys: Vec<String> = self.images.iter().map(|(k, _)| k.to_owned()).collect();
        for key in keys {
            self.images.remove(&key);
        }
        self.previews.clear();
        self.effects.push(Effect::Wipe);
        done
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

impl Ecr {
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

impl Storage for Ecr {
    fn names(&self) -> Names {
        Names {
            one: "repository",
            many: "repositories",
            units: "images",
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
                    _ => return Err(format!("ECR in {region} did not answer")),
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
                    "a repository is emptied whole: its images are removed and it is kept"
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
                    "ECR in {region} did not answer"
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
                    _ => return Err(format!("ECR in {region} did not answer")),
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
                    _ => return Err(format!("ECR in {region} did not answer")),
                }
                freed += self.collect(&region).await;
            }
            Ok(freed)
        })
    }
}
