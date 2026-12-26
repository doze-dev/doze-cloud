//! KMS's data for a person to see and remove (`doze-cloud aws data`). KMS keeps definitions only: keys (with their material, sealed),
//! aliases and grants, a few KB, nothing that grows; usage reports its files, emptying is refused with a sentence, and a reset
//! removes every key and alias, the AWS-managed `alias/aws/*` keys too (they are made again when their service first asks, as in a
//! fresh account), and makes the file's sealing key afresh. A reset of KMS alone leaves what other services sealed with its keys
//! (SSM `SecureString`s, secrets) unreadable: `doze-cloud aws data reset` of everything is the way to start again.

use aws_actor::{DataAsk, DataReply};
use aws_wire::service::BoxFuture;
use aws_wire::storage::{Emptied, Names, Prune, Storage, StorageError, Usage};

use crate::Kms;
use crate::core::Core;

impl Core {
    /// Answers a data question. Deletes are written and on disk before the file is compacted.
    pub(crate) async fn data(&mut self, region: &str, ask: DataAsk) -> DataReply {
        match ask {
            DataAsk::Usage => DataReply::Usage(Ok((
                Vec::new(),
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
const KEEPS_NO_DATA: &str = "KMS keeps keys and aliases only, nothing that grows: schedule a key's deletion through KMS, or reset KMS";

impl Storage for Kms {
    fn names(&self) -> Names {
        Names {
            one: "key",
            many: "keys",
            units: "keys",
            prunes: &[],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(self.driver.usage("KMS", crate::core::Ask::Data))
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
        Box::pin(self.driver.reset("KMS", crate::core::Ask::Data, dry_run))
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(self.driver.compact("KMS", crate::core::Ask::Data))
    }
}
