//! IAM's data for a person to see and remove (`doze-cloud aws data`). IAM keeps definitions only (users, groups, roles, policies, access
//! keys, instance profiles, identity providers), a few KB, and no resource holds data that grows: usage lists them, emptying is
//! refused with a sentence, and a reset removes everything and makes the account afresh (a new session-signing key, so a session
//! token issued before the reset no longer opens anything), as on a fresh data directory. STS keeps nothing of its own.

use aws_actor::store::listed;
use aws_actor::{DataAsk, DataReply};
use aws_wire::service::BoxFuture;
use aws_wire::storage::{Emptied, Kind, Names, Prune, Resource, Storage, StorageError, Usage};

use crate::Iam;
use crate::core::{Ask, Core};

/// The region IAM's one file is reported in: IAM is global.
const GLOBAL: &str = "global";

impl Core {
    /// Answers a data question. Deletes are written and on disk before the file is compacted.
    pub(crate) async fn data(&mut self, ask: DataAsk) -> DataReply {
        match ask {
            DataAsk::Usage => DataReply::Usage(Ok((
                self.usage(),
                aws_actor::store::file_of(self.db.as_ref(), GLOBAL),
            ))),
            DataAsk::Empty { .. } => {
                DataReply::Emptied(Err(StorageError::Unsupported(KEEPS_NO_DATA.to_owned())))
            }
            DataAsk::Reset { dry_run } => {
                DataReply::Emptied(self.reset(dry_run).await.map_err(StorageError::Failed))
            }
            DataAsk::Compact => {
                DataReply::Compacted(aws_actor::store::compact(self.db.as_mut()).await)
            }
        }
    }

    /// The users, groups, roles, policies, instance profiles and identity providers, each by its own word.
    fn usage(&self) -> Vec<Resource> {
        use crate::model::Kind as Entity;
        let region = GLOBAL;
        let mut all = Vec::new();
        for (entity, one, many) in [
            (Entity::User, "user", "users"),
            (Entity::Group, "group", "groups"),
            (Entity::Role, "role", "roles"),
        ] {
            all.extend(listed(
                &self.entities,
                region,
                Kind::Also { one, many },
                |_, e| (e.kind == entity).then(|| e.name.clone()),
            ));
        }
        let policy = Kind::Also {
            one: "policy",
            many: "policies",
        };
        all.extend(listed(&self.policies, region, policy, |_, p| {
            (!p.aws_managed).then(|| p.name.clone())
        }));
        let profile = Kind::Also {
            one: "instance profile",
            many: "instance profiles",
        };
        all.extend(listed(&self.profiles, region, profile, |_, p| {
            Some(p.name.clone())
        }));
        let provider = Kind::Also {
            one: "identity provider",
            many: "identity providers",
        };
        all.extend(listed(&self.providers, region, provider, |_, p| {
            Some(p.arn.clone())
        }));
        all
    }

    async fn reset(&mut self, dry_run: bool) -> Result<Emptied, String> {
        let (items, bytes) = self.count();
        let mut done = Emptied {
            items,
            bytes,
            freed: 0,
        };
        if dry_run {
            return Ok(done);
        }
        self.clear_all();
        aws_actor::Reopen::saved(None, self.flush()).await?;
        let db = self.db.take();
        let mode = self.mode;
        *self = Self::fresh(std::sync::Arc::clone(&self.clock), db);
        self.mode = mode;
        done.freed = aws_actor::store::settle(
            None,
            self.flush(),
            aws_actor::store::compact(self.db.as_mut()),
        )
        .await?;
        Ok(done)
    }
}

/// Why nothing is emptied.
const KEEPS_NO_DATA: &str = "IAM keeps definitions only (users, roles, policies, keys), nothing that grows: delete one through IAM, or reset IAM";

impl Storage for Iam {
    fn names(&self) -> Names {
        Names {
            one: "definition",
            many: "definitions",
            units: "definitions",
            empties: false,
            prunes: &[],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(self.0.driver.usage("IAM", Ask::Data))
    }

    fn empty<'a>(
        &'a self,
        _region: &'a str,
        _name: &'a str,
        _prune: &'a Prune,
    ) -> BoxFuture<'a, Result<Emptied, StorageError>> {
        Box::pin(async { Err(StorageError::Unsupported(KEEPS_NO_DATA.to_owned())) })
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(async move {
            let done = self.0.driver.reset("IAM", Ask::Data, dry_run).await?;
            if !dry_run && self.0.driver.holds("") {
                self.0.forget_log();
            }
            Ok(done)
        })
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(self.0.driver.compact("IAM", Ask::Data))
    }
}
