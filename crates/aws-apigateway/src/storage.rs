//! API Gateway's data for a person to see and remove (`doze-cloud aws data`). The REST (v1) and HTTP/WebSocket (v2) APIs share one
//! directory, so one [`Storage`] answers for both, through the v1 service. API Gateway keeps definitions only (APIs with their
//! resources, routes, stages and deployments, API keys, usage plans, domain names), nothing that grows: usage lists them,
//! emptying is refused with a sentence, and a reset removes them all (and the authorizers' cached answers), as on a fresh data
//! directory.

use aws_actor::store::listed;
use aws_actor::{DataAsk, DataReply};
use aws_wire::service::BoxFuture;
use aws_wire::storage::{Emptied, Kind, Names, Prune, Resource, Storage, StorageError, Usage};

use crate::ApiGateway;
use crate::core::Core;
use crate::doc::Doc;

/// What a record is called: an API's name is in its `api` part, a key's or a plan's at the top; one with no name goes by its id.
fn name_of(key: &str, d: &Doc) -> String {
    ["/api/name", "/name"]
        .iter()
        .find_map(|at| d.0.pointer(at)?.as_str())
        .unwrap_or(key)
        .to_owned()
}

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

    /// The APIs of both versions, and the API keys, usage plans, domain names and VPC links beside them.
    fn usage(&self, region: &str) -> Vec<Resource> {
        let mut all = Vec::new();
        for (records, kind) in [
            (&self.rest, Kind::Own),
            (&self.http, Kind::Own),
            (
                &self.keys,
                Kind::Also {
                    one: "API key",
                    many: "API keys",
                },
            ),
            (
                &self.plans,
                Kind::Also {
                    one: "usage plan",
                    many: "usage plans",
                },
            ),
            (
                &self.domains,
                Kind::Also {
                    one: "domain name",
                    many: "domain names",
                },
            ),
            (
                &self.links,
                Kind::Also {
                    one: "VPC link",
                    many: "VPC links",
                },
            ),
        ] {
            all.extend(listed(records, region, kind, |key, d| {
                Some(name_of(key, d))
            }));
        }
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
const KEEPS_NO_DATA: &str = "API Gateway keeps API definitions only, nothing that grows: delete an API through API Gateway, or reset it";

impl Storage for ApiGateway {
    fn names(&self) -> Names {
        Names {
            one: "API",
            many: "APIs",
            units: "definitions",
            empties: false,
            prunes: &[],
        }
    }

    fn usage(&self) -> BoxFuture<'_, Result<Usage, String>> {
        Box::pin(
            self.inner
                .driver
                .usage("API Gateway", crate::core::Ask::Data),
        )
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
            let total = self
                .inner
                .driver
                .reset("API Gateway", crate::core::Ask::Data, dry_run)
                .await?;
            if !dry_run {
                self.inner.plane.cache.clear();
            }
            Ok(total)
        })
    }

    fn compact(&self) -> BoxFuture<'_, Result<u64, String>> {
        Box::pin(
            self.inner
                .driver
                .compact("API Gateway", crate::core::Ask::Data),
        )
    }
}
