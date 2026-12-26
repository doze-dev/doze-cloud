//! Secrets Manager's data for a person to see and remove (`doze-cloud aws data`). A secret is a definition; what grows is its versions:
//! every `PutSecretValue` and rotation keeps the version before, and one that loses its last staging label is kept as AWS keeps a
//! deprecated version (up to 100 versions a secret). A secret with more than one version is listed with its bytes; its versions
//! with no staging label are noted, and emptying it with `--old-versions` removes them. The versions that carry a label
//! (`AWSCURRENT`, `AWSPREVIOUS`, `AWSPENDING` or one of the person's) always stay. A secret scheduled for deletion is noted: it is
//! kept until its recovery window ends. A reset removes every secret and its rotation settings and replication (a replica is a secret of its own region: it is listed and emptied as one).

use aws_actor::{DataAsk, DataReply};
use aws_wire::service::BoxFuture;
use aws_wire::storage::{
    Emptied, File, Names, Note, Prune, Resource, Storage, StorageError, Usage,
};
use doze_store::record;

use crate::Secrets;
use crate::core::{Core, VERSION};
use crate::model::{Secret, Version};

fn row_bytes(key: &str, s: &Secret) -> u64 {
    (key.len() + record::encode("secret", VERSION, s).map_or(0, |b| b.len())) as u64
}

fn version_bytes(id: &str, v: &Version) -> u64 {
    (id.len() + record::encode("secret", VERSION, v).map_or(0, |b| b.len())) as u64
}

/// The versions an `--old-versions` prune removes: those with no staging label.
fn unlabelled(s: &Secret) -> impl Iterator<Item = (&String, &Version)> {
    s.versions.iter().filter(|(_, v)| v.stages.is_empty())
}

fn notes(s: &Secret) -> Vec<Note> {
    let mut notes = Vec::new();
    let old: Vec<u64> = unlabelled(s).map(|(id, v)| version_bytes(id, v)).collect();
    if !old.is_empty() {
        notes.push(Note {
            bytes: old.iter().sum(),
            text: format!("in {} versions with no staging label", old.len()),
            prune: Some(Prune {
                old_versions: true,
                ..Prune::default()
            }),
        });
    }
    if s.deleted_ms.is_some() {
        notes.push(Note {
            bytes: 0,
            text: "scheduled for deletion: kept until its recovery window ends".to_owned(),
            prune: None,
        });
    }
    notes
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

    fn usage(&self, region: &str) -> Vec<Resource> {
        self.secrets
            .iter()
            .filter(|(_, s)| s.versions.len() > 1 || s.deleted_ms.is_some())
            .map(|(key, s)| Resource {
                region: region.to_owned(),
                name: s.name.clone(),
                bytes: row_bytes(key, s),
                items: s.versions.len() as u64,
                notes: notes(s),
            })
            .collect()
    }

    fn file(&self, region: &str) -> File {
        aws_actor::store::file_of(self.db.as_ref(), region)
    }

    async fn empty(&mut self, name: &str, prune: &Prune) -> Result<Emptied, StorageError> {
        if !prune.old_versions
            || prune.prefix.is_some()
            || prune.unused
            || prune.before_ms.is_some()
        {
            return Err(StorageError::Unsupported(
                "a secret's value is not data to empty: remove its versions with no staging label (--old-versions), or delete the secret"
                    .to_owned(),
            ));
        }
        let key = self
            .secrets
            .iter()
            .find(|(_, s)| s.name == name)
            .map(|(k, _)| k.to_owned())
            .ok_or(StorageError::NotFound)?;
        let mut done = Emptied::default();
        if let Some(s) = self.secrets.get(&key) {
            for (id, v) in unlabelled(s) {
                done.items += 1;
                done.bytes += version_bytes(id, v);
            }
        }
        if prune.dry_run || done.items == 0 {
            return Ok(done);
        }
        if let Some(s) = self.secrets.get_mut(&key) {
            s.versions.retain(|_, v| !v.stages.is_empty());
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
        for (key, s) in self.secrets.iter() {
            done.items += s.versions.len() as u64;
            done.bytes += row_bytes(key, s);
        }
        if dry_run {
            return Ok(done);
        }
        let secrets: Vec<String> = self.secrets.iter().map(|(k, _)| k.to_owned()).collect();
        for key in secrets {
            self.secrets.remove(&key);
        }
        let rotations: Vec<String> = self.rotations.iter().map(|(k, _)| k.to_owned()).collect();
        for key in rotations {
            self.rotations.remove(&key);
        }
        let replicated: Vec<String> = self.replication.iter().map(|(k, _)| k.to_owned()).collect();
        for key in replicated {
            self.replication.remove(&key);
        }
        let failed: Vec<String> = self.failed.iter().map(|(k, _)| k.to_owned()).collect();
        for key in failed {
            self.failed.remove(&key);
        }
        self.begun.clear();
        self.forget_due();
        done.freed = aws_actor::store::settle(
            None,
            self.flush(),
            aws_actor::store::compact(self.db.as_mut()),
        )
        .await?;
        Ok(done)
    }
}

impl Storage for Secrets {
    fn names(&self) -> Names {
        Names {
            one: "secret",
            many: "secrets",
            units: "versions",
            prunes: &["old-versions"],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(
            self.hands
                .driver
                .usage("Secrets Manager", crate::core::Request::Data),
        )
    }

    fn empty<'a>(
        &'a self,
        region: &'a str,
        name: &'a str,
        prune: &'a Prune,
    ) -> BoxFuture<'a, Result<Emptied, StorageError>> {
        Box::pin(self.hands.driver.empty(
            "Secrets Manager",
            crate::core::Request::Data,
            (region, name, prune),
        ))
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(
            self.hands
                .driver
                .reset("Secrets Manager", crate::core::Request::Data, dry_run),
        )
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(
            self.hands
                .driver
                .compact("Secrets Manager", crate::core::Request::Data),
        )
    }
}
