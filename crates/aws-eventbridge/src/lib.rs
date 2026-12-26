//! EventBridge: event buses, rules with event patterns or schedules, targets (with `Input`, `InputPath` and `InputTransformer`, a
//! retry policy and a dead-letter queue), archives and replay, connections and API destinations, tags and bus permissions, as a state
//! machine behind a lazy actor per region. State is on disk and survives an idle reap and a restart.
//!
//! **Events** are accepted by the call that puts them (written to disk first) and delivered after its answer, as on AWS, through the
//! peer bus, to SQS queues, SNS topics, Kinesis streams, CloudWatch Logs groups and event buses of the region; to Step Functions state
//! machines and Lambda functions. A target on any other service is
//! stored and returned as sent, and **not delivered**: the log says so. An API destination is called with one HTTP request when its
//! connection is Basic or API key (its endpoint `http://` or `https://`), from a task off the region's actor; OAuth connections
//! are stored and not called.
//! Other services put events on a bus through `aws_peers::event_bus`.
//!
//! **Schedules are deadline-driven, not ticked.** After every call the service works out the earliest time a scheduled rule or a retry is
//! due; one timer sleeps to it and ends when nothing is pending. A replay runs on the same timer, a batch per step, and can be cancelled.
//!
//! Not built, so kept and flagged by the gateway: partner event sources and global endpoints. EventBridge Scheduler is a different service (restJson) and is not in this crate.

mod archives;
mod authz;
mod buses;
mod connections;
mod core;
mod deliver;
mod deliver_http;
mod destinations;
mod errors;
mod event;
mod events;
mod input;
mod jsonpath;
mod model;
mod names;
mod page;
mod pattern;
mod perms;
mod policy;
mod replay_run;
mod replays;
mod retry;
mod route;
mod rules;
mod schedule;
mod storage;
mod tags;
mod targets;
mod timers;
mod util;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use aws_model_eventbridge::Operation;
use aws_model_eventbridge::meta::META;
use aws_model_eventbridge::tables::TABLES;
use aws_schema::meta::ServiceMeta;
use aws_schema::tables::Tables;
use aws_wire::input::In;
use aws_wire::service::{BoxFuture, Call, Caller, Reply, Service};
use doze_runtime::Ctx;

use crate::core::{Core, Request};
use crate::timers::Timers;

/// The EventBridge service. Nothing runs until the first request.
#[derive(Debug)]
pub struct Eventbridge {
    /// One actor per region (a bus belongs to the region that made it), and what follows their answers.
    driver: aws_actor::Driver<Core>,
    timers: Arc<Timers>,
    /// The service's directory, which `resume` looks through.
    dir: std::path::PathBuf,
}

impl Eventbridge {
    /// Registers EventBridge. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        let driver =
            aws_actor::Driver::keyed("eventbridge", Arc::clone(&ctx), aws_core::regions::HOME);
        Self {
            dir: ctx.dir.clone(),
            timers: Timers::new(Arc::clone(&ctx), driver.owner().clone()),
            driver,
        }
    }

    /// Starts the timers of the regions that have EventBridge state on disk. Run once when the process starts: nothing else would wake a
    /// region that nobody calls after a restart, and its schedules would wait for a request. A region with nothing scheduled is opened
    /// and left to be reaped when it has been quiet.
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
        for region in regions {
            let Ok(actor) = self.driver.actor(&region) else {
                continue;
            };
            let caller = Caller {
                access_key_id: "doze".to_owned(),
                account_id: String::new(),
                region: region.clone(),
                endpoint: String::new(),
                service: None,
                session_token: None,
            };
            // A tick with a deadline of "never" fires nothing and answers when the first thing is due.
            if let Ok(mut answer) = actor.call(Request::Tick(caller.clone(), i64::MAX)).await {
                // A save that failed reopens the actor from disk; the timer fires from what is there.
                drop(
                    self.driver
                        .owner()
                        .after(&region, answer.durable.take())
                        .await,
                );
                self.timers.arm(
                    &region,
                    &caller,
                    &actor,
                    (answer.next_due, answer.generation),
                );
            }
        }
    }

    /// Sends the call to the actor of the region it was signed for, holds the answer until what it changed is on disk, and tells the
    /// region's timer when something is next due.
    async fn ask(&self, call: Call) -> Reply {
        let region = call.caller.region.clone();
        let caller = call.caller.clone();
        let (actor, mut answer) = self.driver.ask(&region, Request::Call(call)).await?;
        let due = (answer.next_due, answer.generation);
        match answer.durable.take() {
            None => self.timers.arm(&region, &caller, &actor, due),
            // The timer is told once the change is on disk, whether or not the caller still waits; not if the save failed.
            saved => {
                let (timers, at) = (Arc::clone(&self.timers), region.clone());
                let then = async move { timers.arm(&at, &caller, &actor, due) };
                self.driver.settle(&region, saved, Some(then)).await?;
            }
        }
        answer.reply
    }

    /// Whether the region has a running timer (for tests).
    #[cfg(test)]
    pub(crate) fn timer_armed(&self, region: &str) -> bool {
        self.timers.armed(region)
    }
}

impl Service for Eventbridge {
    fn storage(&self) -> Option<&dyn aws_wire::storage::Storage> {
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

    fn only_kept(&self, call: &Call) -> Option<String> {
        if Operation::from_index(call.op) != Some(Operation::PutTargets) {
            return None;
        }
        let input = In::of(self.tables(), call);
        let targets = input.list("Targets");
        let none = deliver::not_delivered(targets.iter().map(|t| t.s("Arn")));
        (!none.is_empty())
            .then(|| format!("no event is delivered to a target on {}", none.join(", ")))
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(self.ask(call))
    }
}

/// Whether `text` is an event pattern this service accepts. Exists so the parser can be fuzzed.
#[doc(hidden)]
#[must_use]
pub fn check_event_pattern(text: &str) -> bool {
    pattern::check(text)
}
