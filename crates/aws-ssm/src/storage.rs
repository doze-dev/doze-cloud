//! Parameter Store's data for a person to see and remove (`doze-cloud aws data`). A parameter is a definition, not a container of data;
//! what grows is its history: every `PutParameter --overwrite` keeps the version before (AWS keeps 100). Every parameter is
//! listed, one with old versions with a note, and emptying it with `--old-versions` removes the old versions no label points at
//! (a labelled version is a name someone resolves, so it stays). Its value, its newest version and its tags always stay. A reset
//! removes every parameter, document and changed service setting (`doc_storage.rs` holds the documents' part).

use aws_actor::{DataAsk, DataReply};
use aws_wire::service::BoxFuture;
use aws_wire::storage::{
    Emptied, File, Kind, Names, Note, Prune, Resource, Storage, StorageError, Usage,
};
use doze_store::record;

use crate::Ssm;
use crate::core::{Core, VERSION};
use crate::model::{Parameter, Version};

fn row_bytes(name: &str, p: &Parameter) -> u64 {
    (name.len() + record::encode("parameter", VERSION, p).map_or(0, |b| b.len())) as u64
}

fn version_bytes(v: &Version) -> u64 {
    record::encode("parameter", VERSION, v).map_or(0, |b| b.len() as u64)
}

/// The old versions an `--old-versions` prune removes: those no label points at.
fn removable(p: &Parameter) -> impl Iterator<Item = &Version> {
    p.older.iter().filter(|v| v.labels.is_empty())
}

impl Core {
    /// Answers a data question. Deletes are written and on disk before the file is compacted.
    pub(crate) async fn data(&mut self, region: &str, ask: DataAsk) -> DataReply {
        match ask {
            DataAsk::Usage => {
                let mut all = self.usage(region);
                all.extend(self.document_usage(region));
                DataReply::Usage(Ok((all, self.file(region))))
            }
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
        self.params
            .iter()
            .map(|(name, p)| {
                let old: Vec<&Version> = removable(p).collect();
                let mut notes = Vec::new();
                if !old.is_empty() {
                    notes.push(Note {
                        bytes: old.iter().map(|v| version_bytes(v)).sum(),
                        text: format!(
                            "in {} no label points at",
                            crate::storage::plural(old.len(), "old version")
                        ),
                        prune: Some(Prune {
                            old_versions: true,
                            ..Prune::default()
                        }),
                    });
                }
                Resource {
                    region: region.to_owned(),
                    kind: Kind::Own,
                    name: name.to_owned(),
                    bytes: row_bytes(name, p),
                    items: p.older.len() as u64 + 1,
                    notes,
                }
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
                "a parameter's value is not data to empty: remove its old versions (--old-versions), or delete the parameter"
                    .to_owned(),
            ));
        }
        if let Some(doc) = name.strip_prefix(crate::doc_storage::PREFIX)
            && self.params.get(name).is_none()
        {
            let mut done = self.empty_document(doc, prune)?;
            if !prune.dry_run && done.items > 0 {
                done.freed = aws_actor::store::settle(
                    None,
                    self.flush(),
                    aws_actor::store::compact(self.db.as_mut()),
                )
                .await
                .map_err(StorageError::Failed)?;
            }
            return Ok(done);
        }
        let p = self.params.get(name).ok_or(StorageError::NotFound)?;
        let mut done = Emptied::default();
        for v in removable(p) {
            done.items += 1;
            done.bytes += version_bytes(v);
        }
        if prune.dry_run || done.items == 0 {
            return Ok(done);
        }
        if let Some(p) = self.params.get_mut(name) {
            p.older.retain(|v| !v.labels.is_empty());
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
        for (name, p) in self.params.iter() {
            done.items += p.older.len() as u64 + 1;
            done.bytes += row_bytes(name, p);
        }
        self.reset_documents(dry_run, &mut done);
        if dry_run {
            return Ok(done);
        }
        let names: Vec<String> = self.params.iter().map(|(k, _)| k.to_owned()).collect();
        for name in names {
            self.params.remove(&name);
        }
        self.forget_expiry();
        done.freed = aws_actor::store::settle(
            None,
            self.flush(),
            aws_actor::store::compact(self.db.as_mut()),
        )
        .await?;
        Ok(done)
    }
}

impl Storage for Ssm {
    fn names(&self) -> Names {
        Names {
            one: "parameter",
            many: "parameters",
            units: "versions",
            empties: false,
            prunes: &["old-versions"],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(self.driver.usage("Parameter Store", crate::core::Ask::Data))
    }

    fn empty<'a>(
        &'a self,
        region: &'a str,
        name: &'a str,
        prune: &'a Prune,
    ) -> BoxFuture<'a, Result<Emptied, StorageError>> {
        Box::pin(self.driver.empty(
            "Parameter Store",
            crate::core::Ask::Data,
            (region, name, prune),
        ))
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(
            self.driver
                .reset("Parameter Store", crate::core::Ask::Data, dry_run),
        )
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(
            self.driver
                .compact("Parameter Store", crate::core::Ask::Data),
        )
    }
}

/// `1 old version`, `3 old versions`.
pub(crate) fn plural(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}
