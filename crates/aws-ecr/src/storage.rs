//! ECR's data for a person to see and remove (`doze-cloud aws data`). A repository's bytes are its images' sizes (the layers they
//! name, counted once per image, so layers two images share are counted twice). Emptying a repository removes its images and
//! keeps it; a reset removes every repository and the region's content store. The content store gives the bytes back once
//! nothing refers to them (`store.rs`).

use aws_actor::{DataAsk, DataReply};
use aws_wire::service::BoxFuture;
use aws_wire::storage::{
    Emptied, File, Kind, Names, Prune, Resource, Storage, StorageError, Usage,
};

use crate::Ecr;
use crate::core::{Core, Effect, Request};
use crate::images::Wanted;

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
                DataReply::Emptied(self.empty_repo(&name, prune.dry_run))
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
        self.repos
            .iter()
            .map(|(_, repo)| {
                let images = self.images_in(&repo.account, &repo.name);
                Resource {
                    region: region.to_owned(),
                    kind: Kind::Own,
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

    /// Removes everything and answers once it is on disk (the actor's own flush comes after the answer).
    async fn reset(&mut self, dry_run: bool) -> Result<Emptied, String> {
        let mut done = Emptied {
            items: self.images.len() as u64,
            bytes: self.images.iter().map(|(_, i)| i.size).sum(),
            freed: 0,
        };
        if dry_run {
            return Ok(done);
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
        let keys: Vec<String> = self.settings.iter().map(|(k, _)| k.to_owned()).collect();
        for key in keys.iter().filter(|k| *k != crate::held_settings::TAKEN) {
            self.settings.remove(key);
        }
        // What was reset stays reset: the settings an older doze-cloud held are not taken over after it.
        self.set(crate::held_settings::TAKEN.to_owned(), &true.into());
        self.effects.push(Effect::Wipe);
        done.freed = aws_actor::store::settle(
            None,
            self.flush(),
            aws_actor::store::compact(self.db.as_mut()),
        )
        .await?;
        Ok(done)
    }
}

impl Storage for Ecr {
    fn names(&self) -> Names {
        Names {
            one: "repository",
            many: "repositories",
            units: "images",
            empties: true,
            prunes: &[],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(self.work.driver.usage("ECR", Request::Data))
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
            self.work
                .driver
                .empty("ECR", Request::Data, (region, name, prune))
                .await
        })
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(self.work.driver.reset("ECR", Request::Data, dry_run))
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(async move {
            let mut freed = self.work.driver.compact("ECR", Request::Data).await?;
            for region in self.regions() {
                freed += self.collect(&region).await;
            }
            Ok(freed)
        })
    }
}
