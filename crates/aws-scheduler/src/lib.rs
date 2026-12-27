//! EventBridge Scheduler: schedules and schedule groups as a state machine behind a lazy actor per region, with `rate()`, `cron()`
//! and `at()` read in any IANA time zone (`aws-cron`), and invocations of templated and universal targets made over the peer bus as
//! the schedule's execution role, with the target's retry policy and dead-letter queue. State is on disk and survives an idle reap
//! and a restart.
//!
//! **Deadline-driven, not ticked.** Every schedule's next fire is on its record; after every call the region's earliest is handed to
//! one timer, which sleeps to it, asks the actor to fire what is due, and is handed the next. With nothing scheduled there is no
//! timer and no task. [`Scheduler::resume`] arms the regions that have schedules when the process starts.
//!
//! **Local hook:** `POST /_doze/scheduler/<region>/<group>/<name>/fire` (optionally `?account=<id>`) invokes a schedule now and
//! answers what the first attempt came to; see `hook`.

mod authz;
mod check;
mod core;
mod deliver;
mod errors;
mod fire;
mod forced;
mod groups;
mod hook;
mod model;
mod owed;
mod page;
mod plan;
mod retry;
mod role;
mod schedules;
mod storage;
mod tags;
mod targets;
mod universal;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use aws_model_scheduler::Operation;
use aws_model_scheduler::meta::META;
use aws_model_scheduler::tables::TABLES;
use aws_peers::Peers;
use aws_schema::meta::ServiceMeta;
use aws_schema::patterns::Patterns;
use aws_schema::tables::Tables;
use aws_wire::ApiError;
use aws_wire::handler::reply_json;
use aws_wire::input::In;
use aws_wire::rest::{RestReply, RestService, Upload};
use aws_wire::service::{BoxFuture, Call, Reply, Service, Web, WebReply, WebRequest};
use doze_runtime::{Clock, Ctx, Deadlines, Tasks};
use serde_json::Value;

use crate::core::{Answer, Core, Request};
use crate::fire::Invocation;

/// What the invocations made off the actor share.
#[derive(Debug)]
pub(crate) struct Shared {
    pub(crate) peers: Option<Arc<Peers>>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) tasks: Tasks,
    pub(crate) sessions: role::Sessions,
    /// How many invocations are waiting for another try (`retry.rs` caps it).
    pub(crate) retrying: std::sync::atomic::AtomicUsize,
    /// What follows the actors' answers (`aws-actor`).
    pub(crate) owner: aws_actor::Owner,
    /// The actors, told how each invocation went (`owed`); none where a test makes invocations without them.
    pub(crate) driver: Option<Arc<aws_actor::Driver<Core>>>,
    /// The invocations this process makes, by execution id.
    pub(crate) in_hand: aws_actor::InHand,
}

/// The EventBridge Scheduler service. Nothing runs until the first request, or [`Scheduler::resume`].
#[derive(Debug)]
pub struct Scheduler {
    /// One actor per region, and what follows their answers.
    driver: Arc<aws_actor::Driver<Core>>,
    timers: Arc<Deadlines<Core>>,
    shared: Arc<Shared>,
    dir: PathBuf,
    patterns: Patterns,
}

impl Scheduler {
    /// Registers Scheduler. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        let peers = ctx
            .ext
            .as_ref()
            .and_then(|e| Arc::clone(e).downcast::<Peers>().ok());
        let driver = Arc::new(aws_actor::Driver::keyed(
            "scheduler",
            Arc::clone(&ctx),
            aws_core::regions::HOME,
        ));
        let shared = Arc::new(Shared {
            peers,
            clock: Arc::clone(&ctx.clock),
            tasks: ctx.tasks.clone(),
            sessions: role::Sessions::default(),
            retrying: std::sync::atomic::AtomicUsize::new(0),
            owner: driver.owner().clone(),
            driver: Some(Arc::clone(&driver)),
            in_hand: aws_actor::InHand::default(),
        });
        let on_tick = Arc::clone(&shared);
        let timers = Deadlines::new(
            Arc::clone(&ctx),
            || Request::Tick,
            Box::new(move |answer: Answer| {
                let sh = Arc::clone(&on_tick);
                Box::pin(async move { settle(&sh, answer).await })
            }),
        );
        Self {
            dir: ctx.dir.clone(),
            driver,
            timers,
            shared,
            patterns: Patterns::new(&TABLES),
        }
    }

    /// Arms the regions that have Scheduler state on disk, fires the one-time schedules that came due while the process was down, and makes
    /// the invocations an earlier run did not finish.
    /// Run once when the process starts.
    pub async fn resume(&self) {
        let mut regions = Vec::new();
        if self.dir.join(core::FILE).exists() {
            regions.push(aws_core::regions::HOME.to_owned());
        }
        if let Ok(entries) = std::fs::read_dir(self.dir.join("regions")) {
            for e in entries.flatten() {
                if e.path().join(core::FILE).exists()
                    && let Some(name) = e.file_name().to_str()
                {
                    regions.push(name.to_owned());
                }
            }
        }
        let start = self.shared.in_hand.resuming();
        for region in regions {
            // WHY: a region that cannot be opened says so to its first caller.
            if let Ok((_, mut fired)) = self.ask(&region, Request::Resume).await {
                // Not what a call to this process fired meanwhile.
                fired.retain(|i| start.take(&i.execution_id));
                spawn_all(&self.shared, fired);
            }
        }
    }

    /// Asks the region's actor and re-arms its timer, not yet waiting for what it changed to be on disk.
    async fn answer(&self, region: &str, req: Request) -> Result<Answer, ApiError> {
        let (actor, answer) = self.driver.ask(region, req).await?;
        self.timers.arm(region, &actor, answer.next_due);
        Ok(answer)
    }

    /// Asks the region's actor and waits until what it changed is on disk; the invocations it fired are the caller's to start,
    /// and there are none if the save failed.
    async fn ask(
        &self,
        region: &str,
        req: Request,
    ) -> Result<(Result<Value, ApiError>, Vec<Invocation>), ApiError> {
        let mut answer = self.answer(region, req).await?;
        if let Err(e) = self.driver.saved(region, answer.durable.take()).await {
            return Ok((Err(e), Vec::new()));
        }
        Ok((answer.reply, std::mem::take(&mut answer.fired)))
    }

    /// [`Self::ask`], and takes the invocations it fired in hand: the caller makes them.
    async fn ask_to_make(
        &self,
        region: &str,
        req: Request,
    ) -> Result<(Result<Value, ApiError>, Vec<Invocation>), ApiError> {
        let (reply, fired) = self.ask(region, req).await?;
        Ok((reply, taken(&self.shared, fired)))
    }

    /// A call: its invocations start once it is on disk, on a task of the service's (a caller that goes away does not stop them).
    async fn call_inner(&self, call: Call) -> Result<Value, ApiError> {
        let region = call.caller.region.clone();
        let mut answer = self.answer(&region, Request::Call(Box::new(call))).await?;
        let (saved, fired) = (answer.durable.take(), std::mem::take(&mut answer.fired));
        let sh = Arc::clone(&self.shared);
        let then = (!fired.is_empty()).then_some(async move { spawn_all(&sh, taken(&sh, fired)) });
        self.driver.settle(&region, saved, then).await?;
        answer.reply
    }

    /// Whether the region's timer is running (for tests).
    #[cfg(test)]
    pub(crate) fn timer_armed(&self, region: &str) -> bool {
        self.timers.armed(region)
    }
}

/// Takes in hand what this process fired; what the start handed out first is left to it.
fn taken(sh: &Arc<Shared>, mut fired: Vec<Invocation>) -> Vec<Invocation> {
    fired.retain(|i| sh.in_hand.take(&i.execution_id));
    fired
}

/// Starts each invocation in a task of its own.
fn spawn_all(sh: &Arc<Shared>, fired: Vec<Invocation>) {
    for inv in fired {
        let sh2 = Arc::clone(sh);
        sh.tasks.spawn(async move {
            let tries = inv.tries + 1;
            let first = deliver::attempt(&sh2, &inv, tries).await;
            retry::carry_on(sh2, inv, tries, first).await;
        });
    }
}

/// The timer's answer: waits for the save, starts the invocations, and says when it is next due. A save that failed starts none:
/// the actor reopens from disk (every region's, as the timer is not told which), and the next tick fires what is due there.
async fn settle(sh: &Arc<Shared>, mut answer: Answer) -> Option<i64> {
    if !sh.owner.after_tick(answer.durable.take()).await {
        return answer.next_due;
    }
    let fired = taken(sh, std::mem::take(&mut answer.fired));
    spawn_all(sh, fired);
    answer.next_due
}

/// The region a service directory is for: `regions/<region>` below the service's own, or the home region.
pub(crate) fn region_of(dir: &Path) -> String {
    let in_regions = dir
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|p| p == "regions");
    match dir.file_name().and_then(|n| n.to_str()) {
        Some(name) if in_regions => name.to_owned(),
        _ => aws_core::regions::HOME.to_owned(),
    }
}

impl Service for Scheduler {
    fn storage(&self) -> Option<&dyn aws_wire::storage::Storage> {
        Some(self)
    }

    /// The console's Lab fires a schedule now (`forced`).
    fn forced(&self) -> Option<&dyn aws_wire::forced::Forced> {
        Some(self)
    }

    fn meta(&self) -> &'static ServiceMeta {
        &META
    }

    fn tables(&self) -> &'static Tables {
        &TABLES
    }

    fn serves(&self, op: u32) -> bool {
        Operation::from_index(op).is_some_and(core::built)
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async move {
            let op = call.op;
            let value = self.call_inner(call).await?;
            reply_json(&TABLES, &self.patterns, op, &value)
        })
    }

    fn only_kept(&self, call: &Call) -> Option<String> {
        if !matches!(
            Operation::from_index(call.op),
            Some(Operation::CreateSchedule | Operation::UpdateSchedule)
        ) {
            return None;
        }
        let arn = In::of(self.tables(), call).pointer("/Target/Arn")?;
        targets::not_invoked(arn.as_str()?)
    }

    fn rest(&self) -> Option<&dyn RestService> {
        Some(self)
    }

    fn web(&self) -> Option<&dyn Web> {
        Some(self)
    }
}

impl RestService for Scheduler {
    fn call_rest(
        &self,
        call: Call,
        _upload: Option<Box<dyn Upload>>,
    ) -> BoxFuture<'_, Result<RestReply, ApiError>> {
        Box::pin(async move {
            let json = self.call_inner(call).await?;
            Ok(RestReply {
                json,
                status: None,
                body: None,
            })
        })
    }
}

impl Web for Scheduler {
    fn owns(&self, _host: &str, path: &str) -> bool {
        path.starts_with(hook::PATH)
    }

    fn serve(&self, request: WebRequest) -> BoxFuture<'_, WebReply> {
        Box::pin(hook::serve(self, request))
    }
}
