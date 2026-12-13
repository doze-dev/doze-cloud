//! What lives beside the actors and outlives an idle reap: the actors themselves, the regions' timers, the `StartSyncExecution`
//! callers waiting for an execution to end, the `GetActivityTask` pollers, and the role sessions tasks run as. Every answer of an
//! actor comes through [`Shared::ask`], which waits for it to be on disk and then does what it asks: task calls in tasks of their
//! own, wake-ups for pollers and waiters, log records and status events.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use aws_peers::Peers;
use aws_wire::ApiError;
use aws_wire::service::Caller;
use doze_runtime::{Ctx, Keyed};
use serde_json::Value;
use tokio::sync::{Notify, oneshot};

use crate::core::{Answer, Asked, Core, Request};
use crate::effects::Effects;
use crate::timers::Timers;
use aws_peers::role_sessions::RoleSessions;

/// The region whose files are kept in the service's directory itself.
pub(crate) const HOME_REGION: &str = "us-east-1";
/// How many ended Express executions nobody waited for are remembered for a `StartSyncExecution` that is about to.
const MOST_UNCLAIMED: usize = 256;

/// A `StartSyncExecution` waiting for its execution, or the answer that came before it waited.
#[derive(Debug)]
enum Slot {
    Waiting(oneshot::Sender<Value>),
    Done(Value),
}

/// Everything the regions share.
#[derive(Debug)]
pub(crate) struct Shared {
    pub(crate) ctx: Arc<Ctx>,
    pub(crate) actors: Keyed<Core>,
    pub(crate) timers: Arc<Timers>,
    pub(crate) peers: Option<Arc<Peers>>,
    pub(crate) sessions: RoleSessions,
    pub(crate) config: Arc<crate::Config>,
    sync: Mutex<HashMap<String, Slot>>,
    polls: Mutex<HashMap<String, Arc<Notify>>>,
    /// What follows the actors' answers (`aws-actor`).
    owner: aws_actor::Owner,
}

impl Shared {
    pub(crate) fn new(ctx: Arc<Ctx>, config: crate::Config) -> Arc<Self> {
        let peers = ctx
            .ext
            .as_ref()
            .and_then(|e| Arc::clone(e).downcast::<Peers>().ok());
        Arc::new(Self {
            timers: Timers::new(Arc::clone(&ctx)),
            owner: aws_actor::Owner::new(ctx.tasks.clone(), "states"),
            actors: Keyed::new("states", Arc::clone(&ctx), HOME_REGION),
            ctx,
            peers,
            sessions: RoleSessions::default(),
            config: Arc::new(config),
            sync: Mutex::new(HashMap::new()),
            polls: Mutex::new(HashMap::new()),
        })
    }

    /// Asks the actor of `region`, waits until what it changed is on disk, does what the answer asks, and re-arms the timer.
    pub(crate) async fn ask(
        self: &Arc<Self>,
        region: &str,
        caller: &Caller,
        req: Request,
    ) -> Result<Answer, ApiError> {
        let actor = self
            .actors
            .actor(region)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let (mut answer, number) = actor
            .call_numbered(Asked {
                config: Arc::clone(&self.config),
                req,
            })
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let saved = answer.durable.take();
        let effects = std::mem::take(&mut answer.effects);
        answer.effects.sync = effects.sync.clone();
        answer.effects.taken = effects.taken;
        let due = (answer.next_due, number);
        let Some(saved) = saved else {
            // Nothing to wait for: what it asks is done now, with no wait the caller could drop.
            self.carry_out(caller, effects);
            self.timers.arm(self, region, caller, due);
            return Ok(answer);
        };
        // Done once it is on disk, on a task of the service: a caller that goes away does not stop it, a failed save drops it.
        let (me, caller, at) = (Arc::clone(self), caller.clone(), region.to_owned());
        self.owner
            .settle(region, Some(saved), async move {
                me.carry_out(&caller, effects);
                me.timers.arm(&me, &at, &caller, due);
            })
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(answer)
    }

    fn carry_out(self: &Arc<Self>, caller: &Caller, effects: Effects) {
        for ended in effects.ended {
            self.ended(ended.arn, ended.answer);
        }
        for activity in effects.activities {
            self.poll_slot(&activity).notify_waiters();
        }
        for job in effects.jobs {
            let (shared, caller) = (Arc::clone(self), caller.clone());
            self.ctx
                .tasks
                .spawn(async move { crate::integ::run(shared, caller, job).await });
        }
        if let Some(peers) = self.peers.clone() {
            let (logs, notices, caller) = (effects.logs, effects.notices, caller.clone());
            if !logs.is_empty() || !notices.is_empty() {
                self.ctx
                    .tasks
                    .spawn(async move { crate::deliver::send(peers, caller, logs, notices).await });
            }
        }
    }

    fn ended(&self, arn: String, answer: Value) {
        let mut sync = self.sync.lock().unwrap_or_else(PoisonError::into_inner);
        match sync.remove(&arn) {
            Some(Slot::Waiting(tx)) => {
                // WHY: a caller that went away no longer needs the answer.
                drop(tx.send(answer));
            }
            _ if arn.contains(":express:") => {
                if sync.len() >= MOST_UNCLAIMED {
                    sync.retain(|_, s| matches!(s, Slot::Waiting(_)));
                }
                sync.insert(arn, Slot::Done(answer));
            }
            _ => {}
        }
    }

    /// After a reset: the Express answers nobody claimed belong to executions that are gone.
    pub(crate) fn forget_waiters(&self) {
        let mut sync = self.sync.lock().unwrap_or_else(PoisonError::into_inner);
        sync.retain(|_, s| matches!(s, Slot::Waiting(_)));
    }

    /// Waits for an Express execution to end (or takes the answer that already came).
    pub(crate) fn wait_for(&self, arn: &str) -> oneshot::Receiver<Value> {
        let (tx, rx) = oneshot::channel();
        let mut sync = self.sync.lock().unwrap_or_else(PoisonError::into_inner);
        match sync.remove(arn) {
            Some(Slot::Done(answer)) => {
                drop(tx.send(answer));
            }
            _ => {
                sync.insert(arn.to_owned(), Slot::Waiting(tx));
            }
        }
        rx
    }

    /// The wake-up of an activity's pollers.
    pub(crate) fn poll_slot(&self, activity: &str) -> Arc<Notify> {
        let mut polls = self.polls.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(polls.entry(activity.to_owned()).or_default())
    }
}
