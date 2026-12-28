//! The runner's side: `Invoke` of a durable function (qualified only; synchronous waits for the execution to end, asynchronous
//! answers at once), each invocation of an execution, the chained invokes, and what an answer of the actor set in motion.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use aws_wire::ApiError;
use aws_wire::input::In;
use aws_wire::rest::RestReply;
use aws_wire::service::{Call, Caller};
use bytes::Bytes;
use doze_runtime::{Deadlines, Settle};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::answer::{error_object, lambda_caller, outcome_of, sync_limit, sync_reply};
use super::life::{Answered, Begun, DurableAsk, DurableReply, Finish, Start};
use super::{Chained, Execution, Wake, closed, error_text};
use crate::Inner;
use crate::core::{Answer, Ask, Core};
use crate::errors::invalid;
use crate::invoke::Input;
use crate::resolve::{Resolved, Resolving};

/// How often a chained invoke's result is handed to its execution's actor, and the wait after the first try (doubled each time:
/// about six seconds in all).
const HAND_OVER_TRIES: u32 = 6;
const HAND_OVER_FIRST: std::time::Duration = std::time::Duration::from_millis(200);

/// Who is waiting for an execution to end (synchronous invokes, chained invokes of a durable function).
pub(crate) type Waiters = Mutex<HashMap<String, Vec<oneshot::Sender<()>>>>;

/// The region timers: a tick of the actor, then what it set in motion.
pub(crate) fn timers(ctx: Arc<doze_runtime::Ctx>, inner: Weak<Inner>) -> Arc<Deadlines<Core>> {
    let ticked = aws_actor::Owner::new(ctx.tasks.clone(), "lambda");
    let settle: Settle<Core> = Box::new(move |answer: Answer| {
        let inner = inner.upgrade();
        let owner = ticked.clone();
        Box::pin(async move {
            let Answer::Durable(done) = answer else {
                return None;
            };
            let Answered {
                wake,
                durable,
                region,
                ..
            } = *done;
            let next = wake.due.flatten();
            // A tick whose save failed wakes nothing: the actor reopens from disk, and the next tick judges what is there.
            if owner.after(&region, durable).await.is_err() {
                return next;
            }
            if let Some(inner) = inner {
                inner.after(&region, Wake { due: None, ..wake });
            }
            next
        })
    });
    Deadlines::new(ctx, || Ask::Durable(Box::new(DurableAsk::Tick)), settle)
}

impl Inner {
    pub(crate) async fn durable(
        &self,
        region: &str,
        ask: DurableAsk,
    ) -> Result<Answered, ApiError> {
        match self.ask(region, Ask::Durable(Box::new(ask))).await? {
            Answer::Durable(done) => {
                let mut done = *done;
                self.driver.saved(region, done.durable.take()).await?;
                Ok(done)
            }
            _ => Err(ApiError::internal(
                "Lambda answered a durable execution question with something else",
            )),
        }
    }

    /// Starts what the durable executions on disk were doing when the process stopped, and their timers. Run once at start: nothing
    /// else would wake a region nobody calls after a restart.
    pub(crate) async fn resume_durable(self: &Arc<Self>) {
        let start = self.in_hand.resuming();
        for region in self.driver.regions() {
            if let Ok(mut done) = self.durable(&region, DurableAsk::Resume).await {
                // Not the invokes a call to this process made meanwhile.
                done.wake.chained.retain(|c| start.take(&c.hand_key()));
                self.set_going(&region, done.wake);
            }
        }
    }

    /// Arms the region's timer, tells the waiters of what ended, and starts the invocations and chained invokes asked for.
    pub(crate) fn after(self: &Arc<Self>, region: &str, mut wake: Wake) {
        wake.chained.retain(|c| self.in_hand.take(&c.hand_key()));
        self.set_going(region, wake);
    }

    /// [`Self::after`], the chained invokes in hand already.
    fn set_going(self: &Arc<Self>, region: &str, wake: Wake) {
        if let Some(due) = wake.due
            && let Ok(actor) = self.driver.actor(region)
        {
            self.timers.arm(region, &actor, due);
        }
        for arn in &wake.closed {
            let waiting = self
                .waiters
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(arn);
            for tx in waiting.into_iter().flatten() {
                if tx.send(()).is_err() {
                    // WHY: the caller stopped waiting (its invoke timed out); the execution ended all the same.
                }
            }
        }
        for arn in wake.runs {
            let (me, region) = (Arc::clone(self), region.to_owned());
            self.tasks
                .spawn(async move { me.invocation(&region, &arn).await });
        }
        for c in wake.chained {
            let (me, region) = (Arc::clone(self), region.to_owned());
            self.tasks
                .spawn(async move { me.chained(&region, c).await });
        }
    }

    fn invoking_set(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, bool>> {
        self.invoking.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the one invocation of an execution there may be at a time. When one is going, it is marked to be followed by
    /// another, and the asker goes away.
    fn takes_invocation(&self, key: &str) -> bool {
        let mut going = self.invoking_set();
        match going.get_mut(key) {
            Some(again) => {
                *again = true;
                false
            }
            None => {
                going.insert(key.to_owned(), false);
                true
            }
        }
    }

    /// Gives the invocation of an execution back, then starts what its end set in motion (`wake`), and the invocation that
    /// was asked for while it ran unless `wake` asks for one already.
    fn gives_invocation(self: &Arc<Self>, region: &str, arn: &str, key: &str, wake: Option<Wake>) {
        let again = self.invoking_set().remove(key).unwrap_or(false);
        let mut wake = wake.unwrap_or_default();
        if again && !wake.runs.iter().any(|a| a == arn) {
            wake.runs.push(arn.to_owned());
        }
        self.after(region, wake);
    }

    fn waiter(&self, arn: &str) -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        self.waiters
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(arn.to_owned())
            .or_default()
            .push(tx);
        rx
    }

    async fn peek(&self, region: &str, arn: &str) -> Option<Execution> {
        match self
            .durable(region, DurableAsk::Peek(arn.to_owned()))
            .await
            .ok()?
            .reply
        {
            DurableReply::Execution(e) => e.map(|e| *e),
            _ => None,
        }
    }

    /// Starts an execution; `sync` registers a waiter before the first invocation can begin.
    async fn start_execution(
        self: &Arc<Self>,
        region: &str,
        start: Start,
    ) -> Result<(String, bool, Option<oneshot::Receiver<()>>), ApiError> {
        let sync = start.sync;
        let done = self
            .durable(region, DurableAsk::Start(Box::new(start)))
            .await?;
        let DurableReply::Started(started) = done.reply else {
            return Err(ApiError::internal(
                "Lambda answered a start with something else",
            ));
        };
        let rx = match (&started, sync) {
            (Ok((arn, _)), true) => Some(self.waiter(arn)),
            _ => None,
        };
        self.after(region, done.wake);
        let (arn, fresh) = started?;
        Ok((arn, fresh, rx))
    }

    /// `Invoke` of a function with a `DurableConfig`.
    pub(crate) async fn durable_invoke(
        self: &Arc<Self>,
        call: &Call,
        r: &In<'_>,
        rs: Box<Resolved>,
        payload: Bytes,
    ) -> Result<RestReply, ApiError> {
        if crate::arn::named(r)?.qualifier.is_none() {
            // Recorded 2026-11-19.
            return Err(invalid(
                "You cannot invoke a durable function using an unqualified ARN.",
            ));
        }
        let kind = r.opt("InvocationType").unwrap_or("RequestResponse");
        if kind == "DryRun" {
            return Ok(RestReply {
                json: json!({"StatusCode": 204}),
                ..RestReply::default()
            });
        }
        let config = rs
            .config
            .get("DurableConfig")
            .cloned()
            .unwrap_or(Value::Null);
        let region = call.caller.region.clone();
        let start = Start {
            function: rs.name.clone(),
            version: rs.version.clone(),
            name: r.opt("DurableExecutionName").map(str::to_owned),
            input: String::from_utf8_lossy(&payload).into_owned(),
            sync: kind != "Event",
            account: call.caller.account_id.clone(),
            scale: self.config.durable_wait_scale.unwrap_or(1.0),
            config: config.clone(),
        };
        let (arn, fresh, rx) = self.start_execution(&region, start).await?;
        if kind == "Event" {
            return Ok(RestReply {
                json: json!({"StatusCode": 202, "DurableExecutionArn": arn}),
                ..RestReply::default()
            });
        }
        let limit = sync_limit(&config, &rs);
        let ended = self.wait_sync(&region, &arn, fresh, rx, limit).await;
        Ok(RestReply {
            json: sync_reply(&arn, &rs.version, ended.as_ref(), limit),
            ..RestReply::default()
        })
    }

    /// Waits for a synchronous invoke's execution to end, up to `limit` seconds: `None` when it has not.
    async fn wait_sync(
        &self,
        region: &str,
        arn: &str,
        fresh: bool,
        rx: Option<oneshot::Receiver<()>>,
        limit: i64,
    ) -> Option<Execution> {
        if !fresh && let Some(e) = self.peek(region, arn).await.filter(|e| closed(&e.status)) {
            return Some(e);
        }
        let wait = Duration::from_secs(u64::try_from(limit).unwrap_or(1));
        tokio::time::timeout(wait, rx?).await.ok()?.ok()?;
        self.peek(region, arn).await
    }

    /// One invocation of an execution: its payload from the actor, the function run, and what it answered back to the actor.
    async fn invocation(self: &Arc<Self>, region: &str, arn: &str) {
        // One invocation of an execution at a time. The region's actor knows that only for as long as it is open, and it is
        // closed and opened again while a long invocation runs; the service knows it for the life of the process. The
        // execution stays marked to be woken, so the invocation that is running is followed by another.
        let key = format!("{region}/{arn}");
        if !self.takes_invocation(&key) {
            return;
        }
        let begun = match self
            .durable(region, DurableAsk::Begin(arn.to_owned()))
            .await
        {
            Ok(done) => {
                self.after(region, done.wake);
                match done.reply {
                    DurableReply::Begun(Some(begun)) => Some(begun),
                    _ => None,
                }
            }
            Err(_) => None,
        };
        let Some(begun) = begun else {
            self.gives_invocation(region, arn, &key, None);
            return;
        };
        let Begun {
            began_ms,
            payload,
            trace,
            function,
            version,
            account,
        } = *begun;
        let caller = lambda_caller(region, &account, &self.endpoint());
        let ran = match self
            .resolve_internal(region, &caller, &function, Some(version))
            .await
        {
            Ok(rs) => {
                let input = Input {
                    payload: Bytes::from(payload),
                    client_context: None,
                    trace_id: trace,
                };
                self.run_function(&rs, &caller, input).await
            }
            Err(e) => Err(e),
        };
        let (request_id, outcome) = outcome_of(ran);
        let finish = Finish {
            execution: arn.to_owned(),
            began_ms,
            request_id,
            outcome,
        };
        let done = self
            .durable(region, DurableAsk::Finish(Box::new(finish)))
            .await;
        // Only once the actor has taken the end (or could not): until then no other invocation of the execution begins,
        // whatever an actor opened again in the meantime remembers. Then what the end set in motion, which may be the next.
        self.gives_invocation(region, arn, &key, done.ok().map(|d| d.wake));
    }

    async fn resolve_internal(
        &self,
        region: &str,
        caller: &Caller,
        function: &str,
        qualifier: Option<String>,
    ) -> Result<Box<Resolved>, ApiError> {
        let ask = Resolving {
            caller: caller.clone(),
            function: function.to_owned(),
            qualifier,
            source_arn: None,
            draw: 0.0,
            url: false,
            internal: true,
        };
        match self.ask(region, Ask::Resolve(Box::new(ask))).await? {
            Answer::Resolved(done) => done,
            _ => Err(ApiError::internal(
                "Lambda answered a resolution with something else",
            )),
        }
    }

    /// A chained invoke: the function run (a durable one as an execution of its own, waited for), its result handed back.
    async fn chained(self: &Arc<Self>, region: &str, c: Chained) {
        let caller = lambda_caller(region, &c.account, &self.endpoint());
        let outcome = match self
            .resolve_internal(region, &caller, &c.function, None)
            .await
        {
            Err(e) => Err(error_text(&e.code, &e.message)),
            Ok(rs) if rs.config.contains_key("DurableConfig") => self.child(region, &rs, &c).await,
            Ok(rs) => {
                let input = Input {
                    payload: Bytes::from(c.payload.clone()),
                    client_context: None,
                    trace_id: String::new(),
                };
                match self.run_function(&rs, &caller, input).await {
                    Ok(out) if !out.error => {
                        Ok(Some(String::from_utf8_lossy(&out.payload).into_owned()))
                    }
                    Ok(out) => Err(error_object(&out.payload)),
                    Err(e) => Err(error_text(&e.code, &e.message)),
                }
            }
        };
        // The result is handed over until the actor has it: a hand-over that failed (its save did, and the actor opens again
        // from disk) left the operation started, and only a restart of the process would make the call again.
        let mut wait = HAND_OVER_FIRST;
        for _ in 0..HAND_OVER_TRIES {
            let ask = DurableAsk::Chained {
                execution: c.execution.clone(),
                op: c.op.clone(),
                outcome: outcome.clone(),
            };
            if let Ok(done) = self.durable(region, ask).await {
                self.in_hand.over(&c.hand_key());
                self.after(region, done.wake);
                return;
            }
            tokio::time::sleep(wait).await;
            wait = wait.saturating_mul(2);
        }
        tracing::warn!(
            execution = %c.execution,
            operation = %c.op,
            "a chained invoke ended and its result could not be stored: it is made again when doze-cloud next starts"
        );
    }

    /// A chained invoke of a durable function: an execution of its own, waited for to its end.
    async fn child(
        self: &Arc<Self>,
        region: &str,
        rs: &Resolved,
        c: &Chained,
    ) -> Result<Option<String>, String> {
        let start = Start {
            function: rs.name.clone(),
            version: rs.version.clone(),
            name: None,
            input: c.payload.clone(),
            sync: true,
            account: c.account.clone(),
            scale: self.config.durable_wait_scale.unwrap_or(1.0),
            config: rs
                .config
                .get("DurableConfig")
                .cloned()
                .unwrap_or(Value::Null),
        };
        let (arn, _, rx) = self
            .start_execution(region, start)
            .await
            .map_err(|e| error_text(&e.code, &e.message))?;
        if let Some(rx) = rx {
            drop(rx.await);
        }
        match self.peek(region, &arn).await {
            Some(e) if e.status == "SUCCEEDED" => Ok(e.result),
            Some(e) => Err(e.error.unwrap_or_else(|| {
                error_text(&e.status, "The chained durable execution did not succeed.")
            })),
            None => Err(error_text(
                "ResourceNotFoundException",
                "The chained durable execution is gone.",
            )),
        }
    }
}
