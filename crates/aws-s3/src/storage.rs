//! S3's data for a person to see and remove (`doze-cloud aws data`): each bucket's objects, old versions, delete markers and unfinished
//! uploads, emptied whole or by prefix, by time, of old versions only or of unfinished uploads only; the bucket and its settings
//! stay. The removal itself is in `data.rs`, inside the region's actor.

use aws_actor::{DataAsk, DataCall, DataReply};
use aws_wire::service::BoxFuture;
use aws_wire::storage::{Emptied, Names, Prune, Storage, StorageError, Usage};

use crate::S3;
use crate::answer::{Answer, Out};
use crate::ask::Ask;
use crate::core::Core;

impl Core {
    /// Answers a data question.
    pub(crate) async fn data(&mut self, region: &str, ask: DataAsk) -> DataReply {
        match ask {
            DataAsk::Usage => DataReply::Usage(self.usage(region).map(|r| (r, self.file(region)))),
            DataAsk::Empty { name, prune } => {
                DataReply::Emptied(self.empty_bucket(&name, &prune).await)
            }
            DataAsk::Reset { dry_run } => {
                DataReply::Emptied(self.reset(dry_run).await.map_err(StorageError::Failed))
            }
            DataAsk::Compact => DataReply::Compacted(self.compact().await),
        }
    }

    /// Answers a data question asked of the actor; the answer travels on the question's own channel.
    pub(crate) async fn data_asked(&mut self, asked: DataCall) -> Answer {
        let DataCall { region, ask, reply } = asked;
        if reply.send(self.data(&region, ask).await).is_err() {
            // WHY: the person stopped waiting; what was asked was done all the same.
        }
        Out::empty()
    }
}

impl Storage for S3 {
    fn names(&self) -> Names {
        Names {
            one: "bucket",
            many: "buckets",
            units: "objects",
            empties: true,
            prunes: &["before", "prefix", "old-versions", "unused"],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(self.inner.driver.usage("S3", Ask::Data))
    }

    fn empty<'a>(
        &'a self,
        region: &'a str,
        name: &'a str,
        prune: &'a Prune,
    ) -> BoxFuture<'a, Result<Emptied, StorageError>> {
        Box::pin(
            self.inner
                .driver
                .empty("S3", Ask::Data, (region, name, prune)),
        )
    }

    fn reset(&self, dry_run: bool) -> BoxFuture<'_, Result<Emptied, String>> {
        Box::pin(self.inner.driver.reset("S3", Ask::Data, dry_run))
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(self.inner.driver.compact("S3", Ask::Data))
    }
}
