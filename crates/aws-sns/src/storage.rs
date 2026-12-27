//! SNS's data for a person to see and remove (`doze-cloud aws data`). SNS keeps no messages: a publish is delivered as it is made, and a
//! FIFO topic remembers deduplication ids for five minutes (one to an `http` endpoint is kept until it arrives or is given up,
//! `posts`). What it keeps are definitions (topics, subscriptions, platform
//! applications and endpoints, SMS settings), a few KB; usage lists them, emptying is refused with a sentence, and a reset
//! removes them all, as on a fresh data directory.

use aws_actor::store::listed;
use aws_actor::{DataAsk, DataReply};
use aws_wire::service::BoxFuture;
use aws_wire::storage::{Emptied, Kind, Names, Prune, Resource, Storage, StorageError, Usage};

use crate::Sns;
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
                DataReply::Emptied(Err(StorageError::Unsupported(KEEPS_NO_MESSAGES.to_owned())))
            }
            DataAsk::Reset { dry_run } => {
                DataReply::Emptied(self.reset(dry_run).await.map_err(StorageError::Failed))
            }
            DataAsk::Compact => {
                DataReply::Compacted(aws_actor::store::compact(self.db.as_mut()).await)
            }
        }
    }

    /// The topics, each with its subscriptions, and the platform applications.
    fn usage(&self, region: &str) -> Vec<Resource> {
        let mut all = listed(&self.topics, region, Kind::Own, |_, t| Some(t.name.clone()));
        for (_, s) in self.subs.iter() {
            if let Some(t) = all.iter_mut().find(|t| t.name == s.topic) {
                t.items += 1;
            }
        }
        let apps = Kind::Also {
            one: "platform application",
            many: "platform applications",
        };
        all.extend(listed(&self.apps, region, apps, |_, a| {
            Some(a.name.clone())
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

/// Why SNS empties nothing.
const KEEPS_NO_MESSAGES: &str = "SNS keeps no messages (a publish is delivered as it is made), only topics and subscriptions: delete one through SNS, or reset SNS";

impl Storage for Sns {
    fn names(&self) -> Names {
        Names {
            one: "topic",
            many: "topics",
            units: "definitions",
            empties: false,
            prunes: &[],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(self.driver.usage("SNS", crate::core::Ask::Data))
    }

    fn empty<'a>(
        &'a self,
        _region: &'a str,
        _name: &'a str,
        _prune: &'a Prune,
    ) -> BoxFuture<'a, Result<Emptied, StorageError>> {
        Box::pin(async { Err(StorageError::Unsupported(KEEPS_NO_MESSAGES.to_owned())) })
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(self.driver.reset("SNS", crate::core::Ask::Data, dry_run))
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(self.driver.compact("SNS", crate::core::Ask::Data))
    }
}
