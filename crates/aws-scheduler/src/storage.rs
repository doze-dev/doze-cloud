//! EventBridge Scheduler's data for a person to see and remove (`doze-cloud aws data`). Scheduler keeps definitions only (schedule groups
//! and schedules, a few KB); what a schedule fires goes to its target and is not kept. Usage lists them, emptying is refused
//! with a sentence, and a reset removes every group and schedule; the `default` group comes back on the next call, as on a fresh
//! data directory.

use aws_actor::store::listed;
use aws_actor::{DataAsk, DataReply};
use aws_wire::service::BoxFuture;
use aws_wire::storage::{Emptied, Kind, Names, Prune, Resource, Storage, StorageError, Usage};

use crate::Scheduler;
use crate::core::Core;

impl Core {
    /// Answers a data question. Deletes are written and on disk before the file is compacted.
    pub(crate) async fn data(&mut self, region: &str, ask: DataAsk) -> DataReply {
        match ask {
            DataAsk::Usage => DataReply::Usage(Ok((
                self.usage(region),
                aws_actor::store::file_of(self.db.as_ref(), region),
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

    /// The schedules, and the groups a caller made (not the `default` group every account has).
    fn usage(&self, region: &str) -> Vec<Resource> {
        let group = Kind::Also {
            one: "schedule group",
            many: "schedule groups",
        };
        let mut all = listed(&self.schedules, region, Kind::Own, |_, s| {
            Some(s.name.clone())
        });
        all.extend(listed(&self.groups, region, group, |_, g| {
            (g.name != "default").then(|| g.name.clone())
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
        done.freed = aws_actor::store::settle(
            None,
            self.wipe(),
            aws_actor::store::compact(self.db.as_mut()),
        )
        .await?;
        Ok(done)
    }
}

/// Why nothing is emptied.
const KEEPS_NO_DATA: &str = "Scheduler keeps schedules only, nothing that grows (what a schedule fires is not kept): delete one through Scheduler, or reset it";

impl Storage for Scheduler {
    fn names(&self) -> Names {
        Names {
            one: "schedule",
            many: "schedules",
            units: "schedules",
            empties: false,
            prunes: &[],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(self.driver.usage("Scheduler", crate::core::Request::Data))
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
        Box::pin(
            self.driver
                .reset("Scheduler", crate::core::Request::Data, dry_run),
        )
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(self.driver.compact("Scheduler", crate::core::Request::Data))
    }
}
