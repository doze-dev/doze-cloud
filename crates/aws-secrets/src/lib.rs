//! Secrets Manager: secrets with versions and staging labels, tags, deletion with a recovery window, resource policies and random
//! passwords, as a state machine behind a lazy actor. State is on disk, values are sealed, and it survives an idle reap and a
//! restart. Rotation drives the secret's Lambda function through its four steps after `RotateSecret` answers (`rotate.rs`); a
//! secret replicated to other regions has a read-only replica in each, kept by that region's actor (`replication.rs`).

mod authz;
mod core;
mod create;
mod delete;
mod describe;
mod find;
mod kms;
mod model;
mod password;
mod policy;
mod read;
mod replication;
mod rotate;
mod schedule;
mod stage;
mod storage;
mod tags;
mod token;

use std::sync::Arc;

use aws_actor::Driver;
use aws_model_secrets_manager::Operation;
use aws_model_secrets_manager::meta::META;
use aws_model_secrets_manager::tables::TABLES;
use aws_schema::json::Violation;
use aws_wire::ApiError;
use aws_wire::service::{BoxFuture, Call, Reply, Service};
use doze_runtime::{Ctx, Deadlines};

use crate::core::{Answer, Core, Request};

/// The Secrets Manager service. Nothing runs until the first request.
#[derive(Debug)]
pub struct Secrets {
    /// The actors, their timers, and what follows their answers.
    hands: Regions,
    /// Where rotations are run (the task set) and what they call (the peer bus).
    ctx: Arc<Ctx>,
}

/// What the timers' closure is given once both exist: the driver, and the timers themselves (weakly: they own the closure).
type Later = (Arc<Driver<Core>>, std::sync::Weak<Deadlines<Core>>);

impl Secrets {
    /// Registers Secrets Manager. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        let started = Arc::clone(&ctx);
        let driver = Arc::new(Driver::keyed(
            "secretsmanager",
            Arc::clone(&ctx),
            aws_core::regions::HOME,
        ));
        let ticked = driver.owner().clone();
        // The timer starts rotations, and a rotation's run asks its region's actor (and arms the timer): the timer's own
        // closure is given the way to them once both are made.
        let later: Arc<std::sync::OnceLock<Later>> = Arc::default();
        let made = Arc::clone(&later);
        let due = Deadlines::new(
            Arc::clone(&ctx),
            || Request::Tick,
            Box::new(move |mut answer: Answer| {
                let (ctx, owner) = (Arc::clone(&started), ticked.clone());
                let regions = made.get().and_then(|(driver, due)| {
                    Some(Regions {
                        driver: Arc::clone(driver),
                        due: due.upgrade()?,
                    })
                });
                Box::pin(async move {
                    // A save that failed starts no rotation; the actor reopens from disk and the next tick judges again.
                    if !owner.after_tick(answer.durable.take()).await {
                        return answer.next_due;
                    }
                    if let Some(regions) = regions {
                        start(&ctx, &regions, std::mem::take(&mut answer.runs));
                    }
                    answer.next_due
                })
            }),
        );
        // WHY: set once, here; it cannot have been set before.
        drop(later.set((Arc::clone(&driver), Arc::downgrade(&due))));
        Self {
            hands: Regions { driver, due },
            ctx,
        }
    }

    /// Starts the rotation timers of the regions that have Secrets Manager state on disk. Run once when the process starts: nothing
    /// else would wake a region nobody calls after a restart, and its scheduled rotations would wait for a request. A region with
    /// nothing scheduled is opened and left to be reaped when it has been quiet.
    pub async fn resume(&self) {
        let mut regions = Vec::new();
        if self.ctx.dir.join(core::FILE).exists() {
            regions.push(aws_core::regions::HOME.to_owned());
        }
        if let Ok(entries) = std::fs::read_dir(self.ctx.dir.join("regions")) {
            for e in entries.flatten() {
                if e.path().join(core::FILE).exists()
                    && let Some(name) = e.file_name().to_str()
                {
                    regions.push(name.to_owned());
                }
            }
        }
        for region in regions {
            let Ok(actor) = self.hands.driver.actor(&region) else {
                continue;
            };
            // A rotation stored as in progress is closed (its run went with the last process); then a tick starts what came due
            // while the process was stopped, and answers when the next window opens.
            if let Ok(mut answer) = actor.call(Request::Resume).await {
                if self
                    .hands
                    .driver
                    .owner()
                    .after(&region, answer.durable.take())
                    .await
                    .is_ok()
                {
                    start(&self.ctx, &self.hands, std::mem::take(&mut answer.runs));
                }
                self.hands.due.arm(&region, &actor, answer.next_due);
            }
        }
    }

    /// Whether the region's rotation timer is running (for tests).
    #[cfg(test)]
    pub(crate) fn timer_armed(&self, region: &str) -> bool {
        self.hands.due.armed(region)
    }

    /// Asks the actor, and holds the answer until what it changed is on disk. Then, on a task of the service's (a caller that
    /// goes away does not stop it) and never after a save that failed: the rotations it starts, and what it leaves for other
    /// regions, before the call is answered.
    async fn ask(&self, call: Call) -> Reply {
        let region = call.caller.region.clone();
        let (actor, mut answer) = self
            .hands
            .driver
            .ask(&region, Request::Call(Box::new(call)))
            .await?;
        self.hands.due.arm(&region, &actor, answer.next_due);
        let saved = answer.durable.take();
        let (runs, pushes) = (
            std::mem::take(&mut answer.runs),
            std::mem::take(&mut answer.pushes),
        );
        let effects = !(runs.is_empty() && pushes.is_empty());
        let (ctx, hands) = (Arc::clone(&self.ctx), self.hands.clone());
        let then = effects.then_some(async move {
            start(&ctx, &hands, runs);
            for push in pushes {
                hands.push(push).await;
            }
        });
        self.hands.driver.settle(&region, saved, then).await?;
        answer.reply
    }
}

/// The way to each region's actor and its rotation timer, as a task of the service's holds it: what carries a change over to
/// other regions, and what a rotation's run asks its own region through.
#[derive(Clone, Debug)]
pub(crate) struct Regions {
    /// One actor per region (a secret belongs to the region that made it), and what follows their answers.
    driver: Arc<Driver<Core>>,
    /// One timer per region, asleep until the soonest scheduled rotation window opens, and none while no rotation is scheduled.
    due: Arc<Deadlines<Core>>,
}

impl Regions {
    /// Sends a region's actor work from outside it, and waits for it to be on disk.
    pub(crate) async fn send(&self, region: &str, request: Request) -> Reply {
        let (actor, mut answer) = self.driver.ask(region, request).await?;
        self.driver
            .owner()
            .after(region, answer.durable.take())
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        self.due.arm(region, &actor, answer.next_due);
        answer.reply
    }

    /// Does what a change leaves for another region, outside every actor (no actor waits on another), before the call is
    /// answered: a replica takes the secret and its primary hears how that went; a replica is removed; a primary forgets a
    /// replica that left.
    async fn push(&self, push: replication::Push) {
        use replication::Push;
        let status = |name: String, region: String, outcome, detached| Request::Status {
            name,
            region,
            outcome,
            detached,
        };
        let back = match push {
            Push::Mirror(region, mirror) => {
                let (name, primary) = (mirror.secret.name.clone(), mirror.primary.clone());
                let outcome = self
                    .send(&region, Request::Mirror(mirror))
                    .await
                    .map(drop)
                    .map_err(|e| e.message);
                Some((primary, status(name, region, outcome, false)))
            }
            Push::RemoveReplica(region, name, primary) => {
                // WHY: a replica that cannot be removed is left; its primary no longer lists it, as asked.
                drop(
                    self.send(&region, Request::RemoveReplica(name, primary))
                        .await,
                );
                None
            }
            Push::Detach(primary, name, from) => Some((primary, status(name, from, Ok(()), true))),
        };
        if let Some((region, request)) = back {
            // WHY: the status is the primary's own note; a failure to write it shows as InProgress, which is the truth.
            drop(self.send(&region, request).await);
        }
    }
}

impl Service for Secrets {
    fn storage(&self) -> Option<&dyn aws_wire::storage::Storage> {
        Some(self)
    }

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

    /// Secrets Manager words a name that breaks the rule as AWS did when the scenario was recorded; the rest are the Coral
    /// front end's.
    fn invalid(&self, violation: &Violation) -> ApiError {
        let member = |ix: u32| TABLES.member(ix).map_or("", |m| m.name);
        match violation {
            Violation::Pattern { member: m, .. } | Violation::Length { member: m, .. }
                if member(*m) == "Name" =>
            {
                ApiError::modeled(
                    "ValidationException",
                    "Invalid name. Must be a valid name containing alphanumeric characters, or any of the following: -/_+=.@!",
                )
            }
            // The order AWS listed the filter keys in (`test_listing_filters_sorting_and_paging`, 2026-11-15).
            Violation::Enum { member: m, .. } if member(*m) == "Key" => {
                aws_wire::located::enum_order(
                    aws_wire::service::default_invalid(&TABLES, violation),
                    &[
                        "all",
                        "owning-service",
                        "name",
                        "tag-key",
                        "description",
                        "tag-value",
                        "primary-region",
                    ],
                )
            }
            other => aws_wire::service::default_invalid(&TABLES, other),
        }
    }
}

/// Starts rotations once their answer is saved, outside the actor: the function calls this service back.
fn start(ctx: &Ctx, regions: &Regions, runs: Vec<rotate::Run>) {
    let Some(peers) = ctx
        .ext
        .as_ref()
        .and_then(|e| Arc::clone(e).downcast::<aws_peers::Peers>().ok())
    else {
        return;
    };
    for run in runs {
        ctx.tasks
            .spawn(rotate::run(Arc::clone(&peers), regions.clone(), run));
    }
}

/// Whether `text` is a resource policy this service accepts. Exists so the check can be fuzzed.
#[doc(hidden)]
#[must_use]
pub fn check_resource_policy(text: &str) -> bool {
    policy::is_policy(text)
}

#[cfg(test)]
mod tests;
