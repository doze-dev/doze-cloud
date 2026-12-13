//! DynamoDB: tables, items, global and local secondary indexes, queries and scans with pagination, batches, transactions, PartiQL
//! (single statements, batches and transactions, translated onto the classic operations), time to live (deleted when due, by a
//! timer that runs only while an item has one), streams (read by the `aws-dynamodb-streams` service and by Lambda), point-in-time
//! recovery settings, Contributor Insights settings (stored, nothing computed) and tags, as a state machine behind a lazy actor, one
//! per region. Items live in a redb file and are read when a request needs them; nothing is kept in memory but the table records. The
//! expression languages are in `aws-expr`.
//!
//! On-demand backups and restores (copies in the file), point-in-time recovery over a bounded change log (`pitr.rs`), exports to and
//! imports from S3 (`export.rs`, `import.rs`), resource policies (stored, and handed to IAM with each request), Kinesis streaming
//! destinations, and the legacy request parameters (`Expected`, `AttributeUpdates`, `AttributesToGet`, `KeyConditions`,
//! `QueryFilter`, `ScanFilter`, `ConditionalOperator`, translated into the expressions they stand for). Vector indexes are searched
//! exactly: `SearchVectors` reads the table's items and keeps the nearest (`vector.rs`, `vector_search.rs`).

mod answer;
mod authz;
mod backup;
mod batch;
mod condition;
mod core;
mod describe;
mod disk;
mod export;
mod forced;
mod global;
mod import;
mod insights;
mod invalid;
mod ion;
mod items;
mod keys;
mod kinesis;
mod legacy;
mod lifecycle;
mod meta;
mod migrate;
mod page;
mod partiql;
mod pitr;
mod policy;
mod query;
mod req;
mod restore;
mod route;
mod schema;
mod settings;
mod side_records;
mod sizes;
mod stage;
mod storage;
mod stream;
mod tables;
mod tables_update;
mod txn;
mod vector;
mod vector_search;
mod windows;
mod work;

use std::sync::Arc;

use aws_model_dynamodb::Operation;
use aws_model_dynamodb::meta::META;
use aws_model_dynamodb::tables::TABLES;
use aws_schema::json::Violation;
use aws_wire::ApiError;
use aws_wire::service::{BoxFuture, Call, Reply, Service};
use doze_runtime::{Ctx, Deadlines};

use crate::core::{Answer, Core, Request};

pub use crate::core::Windows;
pub use crate::import::check as check_import;
pub use crate::partiql::check as check_partiql;
pub use crate::stream::{Batch, Event, Record, StreamInfo};
pub use doze_runtime::Signal;

/// The region whose files are kept in the service's directory itself.
const HOME_REGION: &str = "us-east-1";

/// The DynamoDB service. Nothing runs until the first request.
#[derive(Debug)]
pub struct Dynamodb {
    /// One actor per region (a table belongs to the region that made it), and what follows their answers.
    driver: Arc<aws_actor::Driver<Core>>,
    /// The streams consumers wait on, each woken when a call appended to it.
    signals: Arc<doze_runtime::Signals>,
    /// One timer per region, asleep until the first item with a time to live expires, and none while no such item exists.
    expiry: Arc<Deadlines<Core>>,
    /// The service's directory, which `resume` looks through.
    dir: std::path::PathBuf,
    clock: Arc<dyn doze_runtime::Clock>,
    /// The bus the work outside the actor goes over (S3 for exports and imports, Kinesis for streaming destinations).
    peers: Option<Arc<aws_peers::Peers>>,
}

impl Dynamodb {
    /// Registers DynamoDB. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        let signals: Arc<doze_runtime::Signals> = Arc::default();
        let wake = Arc::clone(&signals);
        let peers = core::peers_of(&ctx);
        let sender = peers.clone();
        let ticked = aws_actor::Owner::new(ctx.tasks.clone(), "dynamodb");
        let expiry = Deadlines::new(
            Arc::clone(&ctx),
            || Request::Tick,
            Box::new(move |answer: Answer| {
                let sender = sender.clone();
                let wake = Arc::clone(&wake);
                let owner = ticked.clone();
                Box::pin(async move {
                    // A tick whose save failed has no effect: the actor reopens from disk and the next tick deletes again.
                    if !owner.after_tick(answer.durable).await {
                        return answer.next_due;
                    }
                    // A deletion by time to live is a REMOVE record: a consumer waiting on the stream looks again.
                    for stream in &answer.grown {
                        wake.tell(stream);
                    }
                    // ...and a record for a Kinesis streaming destination, which needs nothing back.
                    drop(work::run(sender.as_ref(), answer.work).await);
                    answer.next_due
                })
            }),
        );
        let driver = Arc::new_cyclic(|me: &std::sync::Weak<aws_actor::Driver<Core>>| {
            let (me, rearm) = (me.clone(), Arc::clone(&expiry));
            let driver = aws_actor::Driver::keyed("dynamodb", Arc::clone(&ctx), HOME_REGION);
            driver.send_data(Box::new(move |region, req| {
                let (me, rearm) = (me.clone(), Arc::clone(&rearm));
                Box::pin(async move {
                    let Some(driver) = me.upgrade() else {
                        return false;
                    };
                    let Ok((actor, done, number)) = driver.ask_numbered(&region, req).await else {
                        return false;
                    };
                    // An emptied table may have held the item the time-to-live timer was sleeping to.
                    rearm.arm_ordered(&region, &actor, done.next_due, number);
                    true
                })
            }))
        });
        Self {
            dir: ctx.dir.clone(),
            clock: Arc::clone(&ctx.clock),
            driver,
            signals,
            expiry,
            peers,
        }
    }

    /// Registers DynamoDB with the transitional windows a host chose (the `doze-aws` flags), rather than the environment's.
    #[must_use]
    pub fn with_windows(ctx: Arc<Ctx>, windows: Windows) -> Self {
        let ext = core::Ext {
            peers: core::peers_of(&ctx),
            windows,
        };
        Self::new(Arc::new(Ctx {
            dir: ctx.dir.clone(),
            idle: ctx.idle,
            tasks: ctx.tasks.clone(),
            clock: Arc::clone(&ctx.clock),
            ext: Some(Arc::new(ext)),
        }))
    }

    /// Starts the time-to-live timers of the regions that have DynamoDB state on disk. Run once when the process starts: nothing else
    /// would wake a region nobody calls after a restart, and its expired items would wait for a request. A region with nothing due is
    /// opened and left to be reaped when it has been quiet.
    pub async fn resume(&self) {
        let mut regions = Vec::new();
        if self.dir.join(disk::FILE).exists() {
            regions.push(HOME_REGION.to_owned());
        }
        if let Ok(entries) = std::fs::read_dir(self.dir.join("regions")) {
            for e in entries.flatten() {
                if e.path().join(disk::FILE).exists()
                    && let Some(name) = e.file_name().to_str()
                {
                    regions.push(name.to_owned());
                }
            }
        }
        for region in regions {
            let Ok(actor) = self.driver.actor(&region) else {
                continue;
            };
            if let Ok(mut answer) = actor.call(Request::Tick).await {
                let durable = std::mem::take(&mut answer.durable);
                if self.driver.owner().after(&region, durable).await.is_ok() {
                    self.tell_grown(&answer.grown);
                }
                self.expiry.arm(&region, &actor, answer.next_due);
            }
        }
    }

    /// The time by the service's clock, in milliseconds since the epoch (a stream's shard iterators expire by it).
    #[must_use]
    pub fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    /// Whether the region's time-to-live timer is running (for tests).
    #[cfg(test)]
    pub(crate) fn expiry_armed(&self, region: &str) -> bool {
        self.expiry.armed(region)
    }

    /// The streams of the region's tables (or of `table` alone), as the Streams API lists and describes them. A table's stream is
    /// listed while it is enabled.
    ///
    /// # Errors
    /// Why they cannot be read: the service could not open, or the disk failed.
    pub async fn streams(
        &self,
        region: &str,
        account: &str,
        table: Option<&str>,
    ) -> Result<Vec<StreamInfo>, String> {
        let ask = Request::Streams {
            account: account.to_owned(),
            region: region.to_owned(),
            table: table.map(str::to_owned),
        };
        let (_, answer) = self.driver.ask(region, ask).await.map_err(|e| e.message)?;
        answer
            .streams
            .unwrap_or_else(|| Err("no answer".to_owned()))
    }

    /// The resource policy that governs `arn` (a table's stream: its own policy), for IAM to weigh with a Streams API request.
    pub async fn policy_of(&self, region: &str, arn: &str) -> Option<String> {
        let (_, answer) = self
            .driver
            .ask(region, Request::Policy(arn.to_owned()))
            .await
            .ok()?;
        answer.policy
    }

    /// Watches the stream `stream_arn` names: a consumer reads its records and, when there are none, waits for
    /// [`Signal::notified`] (enabled before the read). Woken only by an append to that stream. Streams are told apart by the
    /// part of the ARN after the account (`table/<name>/stream/<label>`): two regions with a table of the same name whose streams
    /// were made in the same millisecond share a wake-up, which costs a read that finds nothing.
    #[must_use]
    pub fn watch_stream(&self, stream_arn: &str) -> Signal {
        let resource = aws_core::arn::Arn::parse(stream_arn).map_or(stream_arn, |a| a.resource);
        self.signals.watch(resource.to_owned())
    }

    /// Wakes the consumers of the streams an answer appended to.
    pub(crate) fn tell_grown(&self, grown: &[String]) {
        for stream in grown {
            self.signals.tell(stream);
        }
    }

    /// The records of the stream `stream_arn` after the sequence number `after` (0 for from the start), at most `limit`.
    ///
    /// # Errors
    /// Why the stream cannot be read: it is not the current stream of a table, or the service could not open.
    pub async fn stream_records(
        &self,
        region: &str,
        stream_arn: &str,
        after: u64,
        limit: usize,
    ) -> Result<Batch, String> {
        let ask = Request::Stream {
            stream_arn: stream_arn.to_owned(),
            after,
            limit,
        };
        let (_, answer) = self.driver.ask(region, ask).await.map_err(|e| e.message)?;
        answer.stream.unwrap_or_else(|| Err("no answer".to_owned()))
    }

    async fn ask(&self, call: Call) -> Reply {
        let region = call.caller.region.clone();
        let (actor, answer, number) = self
            .driver
            .ask_numbered(&region, Request::Call(Box::new(call)))
            .await?;
        let Answer {
            reply,
            next_due,
            work,
            durable,
            grown,
            ..
        } = answer;
        self.expiry.arm_ordered(&region, &actor, next_due, number);
        // The caller hears once the call's writes are on disk. Consumers of a stream it appended to are woken then, and the work it
        // left is done, on a task of the service's (a caller that goes away does not stop them); neither after a save that failed.
        let effects = !(grown.is_empty() && work.is_empty());
        let (signals, peers, owner) = (
            Arc::clone(&self.signals),
            self.peers.clone(),
            self.driver.owner().clone(),
        );
        let at = region.clone();
        let then = effects.then_some(async move {
            for stream in &grown {
                signals.tell(stream);
            }
            carry_out(&signals, peers.as_ref(), &owner, &at, &actor, work).await;
        });
        self.driver.settle(&region, durable, then).await?;
        reply
    }

    /// Does what a call left to be done outside the actor (`carry_out`).
    pub(crate) async fn after(
        &self,
        region: &str,
        actor: &doze_runtime::Lazy<Core>,
        work: Vec<work::Work>,
    ) {
        carry_out(
            &self.signals,
            self.peers.as_ref(),
            self.driver.owner(),
            region,
            actor,
            work,
        )
        .await;
    }
}

/// Does what a call left to be done outside the actor, and hands the actor what it found, until nothing is left (an import's items,
/// once written, may have records for a Kinesis stream). What follows an answer whose save failed is dropped with it.
async fn carry_out(
    signals: &doze_runtime::Signals,
    peers: Option<&Arc<aws_peers::Peers>>,
    owner: &aws_actor::Owner,
    region: &str,
    actor: &doze_runtime::Lazy<Core>,
    mut work: Vec<work::Work>,
) {
    while !work.is_empty() {
        let done = work::run(peers, std::mem::take(&mut work)).await;
        for d in done {
            if let Ok(mut answer) = actor.call(Request::Done(Box::new(d))).await
                && owner
                    .after(region, std::mem::take(&mut answer.durable))
                    .await
                    .is_ok()
            {
                for stream in &answer.grown {
                    signals.tell(stream);
                }
                work.extend(answer.work);
            }
        }
    }
}

impl Service for Dynamodb {
    fn meta(&self) -> &'static aws_schema::meta::ServiceMeta {
        &META
    }

    fn tables(&self) -> &'static aws_schema::tables::Tables {
        &TABLES
    }

    fn serves(&self, op: u32) -> bool {
        Operation::from_index(op).is_some_and(core::built)
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(self.ask(call))
    }

    fn invalid_in(&self, violation: &Violation, body: &str) -> ApiError {
        if matches!(violation, Violation::Length { .. })
            && let Some(e) = invalid::batch_write(body)
        {
            return e;
        }
        self.invalid(violation)
    }

    /// A union with other than one member set is DynamoDB's own refusal; the rest is the front end's.
    fn invalid(&self, violation: &Violation) -> ApiError {
        match violation {
            Violation::Union { .. } => req::validation(
                "Supplied AttributeValue has more than one datatypes set, must contain exactly one of the supported datatypes",
            ),
            other => aws_wire::service::default_invalid(&TABLES, other),
        }
    }

    fn storage(&self) -> Option<&dyn aws_wire::storage::Storage> {
        Some(self)
    }

    /// The console's Lab runs a table's time-to-live sweep now (`forced`).
    fn forced(&self) -> Option<&dyn aws_wire::forced::Forced> {
        Some(self)
    }
}

#[cfg(test)]
mod tests;
