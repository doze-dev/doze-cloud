//! Asynchronous invocation (`InvocationType: Event`): accepted at once, run in a tracked task, retried when it fails, and the result
//! sent to the destinations the function's invoke config names (SQS, SNS, another function, an event bus) or to its dead-letter
//! queue. The delay between retries is a second and two seconds (AWS waits a minute and two): a developer testing a failure path
//! does not wait minutes.
//!
//! **Kept.** An event is on disk before it is accepted and until it is over (`kept`): what a stop or a kill leaves is run after the next
//! start, its attempts and its age counted on. An event older than the function's `MaximumEventAgeInSeconds` is not run; it goes to
//! the destinations with `EventAgeExceeded`. An attempt refused for want of concurrency (`429`), or because
//! Lambda could not run the function (`5xx`: no container engine, an image not built yet), is no retry: AWS "returns the event to the
//! queue and attempts to run the function again", a second later and then less and less often, up to five minutes apart (AWS Lambda
//! Developer Guide, "How Lambda handles errors and retries with asynchronous invocation").
//!
//! **The queue.** As AWS's, an accepted event waits in a queue for its function: here one per function, in memory (`queue`), run by at
//! most [`queue::RUNNING_PER_FUNCTION`] tasks, and no more than its reserved concurrency; no task waits for a process. Each qualifier has
//! a line of its own in it, and they take turns. While the function has no place for an event the whole queue waits, until a place comes
//! free; while a version cannot be run its line waits, and the others go on. One event is tried when the wait is over: a thousand events do
//! not ask for a missing image a thousand times. A change of the function that may be the repair ends its waits ([`changed`]). An event that failed waits for its retry apart, and joins the queue again. At most [`QUEUED_EVENTS`] events and
//! [`QUEUED_BYTES`] of payload wait for a function. Past that, an event is still accepted (`202`, as AWS accepts it) and is dropped, with a
//! warning in doze-cloud's log and a count in the function's `AsyncEventsDropped` metric (`AWS/Lambda`, as AWS counts its own drops; the
//! name is from AWS's documentation, see `metrics.rs`), and the `Invoke` is marked dropped in the console's Live record
//! (`answer::accepted`): AWS keeps a queue for six hours, a local process keeps its memory bounded. What was accepted before is queued
//! past the bounds: it was within them then.

use std::sync::Arc;
use std::time::Duration;

use aws_core::time::format_iso8601;
use aws_model_lambda::Operation;
use aws_wire::ApiError;
use aws_wire::input::In;
use aws_wire::service::Caller;
use bytes::Bytes;
use serde_json::{Value, json};

use crate::Inner;
use crate::invoke::{Input, RunOut};
use crate::resolve::Resolved;

pub(crate) mod kept;
mod queue;

pub(crate) use queue::{Admit, QUEUED_BYTES, QUEUED_EVENTS, Queue};

/// AWS's defaults: two retries, six hours.
const DEFAULT_RETRIES: i64 = 2;
const DEFAULT_AGE_SECS: i64 = 21_600;
/// An accepted asynchronous invocation: the function by its name and the qualifier it was invoked with, resolved again at each
/// attempt, so a retry runs the function as it is then (its code, its configuration, where an alias points) and a function deleted
/// meanwhile is not run.
#[derive(Debug)]
pub(crate) struct Event {
    /// Its row's key (`kept`).
    key: String,
    name: String,
    qualifier: Option<String>,
    region: String,
    caller: Caller,
    payload: Bytes,
    context: Option<String>,
    accepted_ms: i64,
    /// The attempts that failed in an earlier run.
    attempts: i64,
}

/// What a destination is told: the invocation, its input, and how it ended.
struct Result<'a> {
    rs: &'a Resolved,
    out: Option<&'a RunOut>,
    payload: &'a Bytes,
    condition: &'static str,
    attempts: i64,
    why: Option<String>,
}

impl Inner {
    /// Puts the invocation on disk and queues it for its function; it runs in the background. `false` when it was dropped, the queue
    /// being full. On a task of the service: a caller that hangs up leaves no event that is kept and not queued.
    ///
    /// # Errors
    /// It could not be saved.
    pub(crate) async fn async_invocation(
        self: &Arc<Self>,
        rs: Box<Resolved>,
        caller: Caller,
        payload: Bytes,
        context: Option<String>,
    ) -> std::result::Result<bool, ApiError> {
        let target = crate::metrics::Target::of(&rs, &caller);
        let accepted_ms = self.clock.now_ms();
        let event = Event {
            key: format!("{accepted_ms:016x}-{}", aws_seal::random::uuid_v4()?),
            // `arn:aws:lambda:<region>:<account>:function:<name>[:<qualifier>]`
            qualifier: aws_core::arn::Arn::parse(&rs.invoked_arn)
                .and_then(|a| a.resource_part(2))
                .map(str::to_owned),
            name: rs.name,
            region: rs.region,
            caller,
            payload,
            context,
            accepted_ms,
            attempts: 0,
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let me = Arc::clone(self);
        self.tasks
            .spawn(async move { drop(tx.send(me.accept(event, &target).await)) });
        rx.await
            .map_err(|_| ApiError::internal("Lambda is stopping"))?
    }

    async fn accept(
        self: &Arc<Self>,
        event: Event,
        target: &crate::metrics::Target,
    ) -> std::result::Result<bool, ApiError> {
        let (function, bytes) = (event.function(), event.payload.len());
        let line = event.line();
        let line = (function.as_str(), line.as_str());
        // Asked before the event is written: a burst past the bounds is not a burst of writes.
        if self.queued.full(line, bytes) {
            self.dropped(&event, target);
            return Ok(false);
        }
        self.keep(&event).await?;
        match self.queued.admit(line, event, bytes) {
            Admit::Run(event) => self.run_from(function, event),
            Admit::Queued => {}
            Admit::Dropped(event) => {
                self.dropped(&event, target);
                self.note_over(&event).await;
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Queues an event an earlier run accepted, whatever the bounds.
    fn enqueue_kept(self: &Arc<Self>, event: Event) {
        let (function, bytes) = (event.function(), event.payload.len());
        let line = event.line();
        self.queued.admit_kept((&function, &line), event, bytes);
        self.run_more(&function);
    }

    fn run_from(self: &Arc<Self>, function: String, event: Event) {
        let me = Arc::clone(self);
        self.tasks
            .spawn(async move { me.run_queue(function, event).await });
    }

    fn dropped(&self, event: &Event, target: &crate::metrics::Target) {
        tracing::warn!(
            function = %event.name,
            "an asynchronous invocation was accepted and dropped: {QUEUED_EVENTS} events or {QUEUED_BYTES} bytes already wait for it"
        );
        // Seen where a person looks: the function's `AsyncEventsDropped` in CloudWatch, as AWS counts its own drops.
        self.count_answered(target, &crate::metrics::Outcome::Dropped);
    }

    /// Runs `event`, then the function's next waiting event, until none waits or the function has to wait.
    async fn run_queue(self: Arc<Self>, function: String, mut event: Event) {
        let stop = self.tasks.stopping();
        loop {
            let line = event.line();
            match self.run_async(&event).await {
                Ended::Over => self.note_over(&event).await,
                // Its row stays, for the next start.
                Ended::Stopped => return,
                Ended::PutBack(broken) => return self.put_back(&function, event, broken),
                Ended::Again(attempts, secs) => {
                    event.attempts = attempts;
                    self.again(event, secs);
                }
            }
            if stop.is_cancelled() {
                return;
            }
            match self.queued.next((&function, &line)) {
                Some(next) => event = next,
                None => return,
            }
        }
    }

    /// The event goes back in its line, which waits (or the whole function does, see `queue`); what need not wait goes on.
    fn put_back(self: &Arc<Self>, function: &str, event: Event, broken: Option<String>) {
        let (line, bytes) = (event.line(), event.payload.len());
        let wait = self
            .queued
            .put_back((function, &line), (event, bytes), broken);
        self.run_more(function);
        let Some(wait) = wait else {
            return;
        };
        let (me, function) = (Arc::clone(self), function.to_owned());
        self.tasks.spawn(async move {
            if waited(wait.secs, &me.tasks.stopping()).await {
                me.queued.wake(&function, wait.id);
                me.run_more(&function);
            }
        });
    }

    /// Offers the event again after `secs`, in which it holds none of the function's places.
    fn again(self: &Arc<Self>, event: Event, secs: u64) {
        let me = Arc::clone(self);
        self.tasks.spawn(async move {
            if waited(secs, &me.tasks.stopping()).await {
                me.enqueue_kept(event);
            }
        });
    }

    /// Runs as many more of the function's waiting events as it may.
    fn run_more(self: &Arc<Self>, function: &str) {
        while let Some(event) = self.queued.more(function) {
            self.run_from(function.to_owned(), event);
        }
    }

    /// `version` of the function runs, for whomever: its events wait no longer if that is what they wait for.
    pub(crate) fn function_runs(self: &Arc<Self>, function: &str, version: &str) {
        self.queued.runs(function, version);
        self.run_more(function);
    }

    /// An invocation of the function, whosever, gave its place back: an event that found none may have it.
    pub(crate) fn place_freed(self: &Arc<Self>, function: &str) {
        self.queued.freed(function);
        self.run_more(function);
    }

    /// The function was changed (see [`changed`]): what its events wait for may be there now.
    pub(crate) fn function_changed(self: &Arc<Self>, function: &str) {
        self.queued.changed(function);
        self.run_more(function);
    }

    /// The function as it is now; `Ok(None)` when it (or the version or alias invoked) is gone, an error when that could not be told.
    async fn resolve_event(
        &self,
        e: &Event,
    ) -> std::result::Result<Option<Box<Resolved>>, ApiError> {
        let ask = crate::resolve::Resolving {
            caller: e.caller.clone(),
            function: e.name.clone(),
            qualifier: e.qualifier.clone(),
            source_arn: None,
            // WHY: the draw only picks between an alias's two versions; with no randomness an event runs the first.
            draw: aws_seal::random::below(1_000_000).map_or(0.0, |n| n as f64 / 1_000_000.0),
            url: false,
            // Its permission was asked when the event was accepted.
            internal: true,
        };
        match self
            .ask(&e.region, crate::core::Ask::Resolve(Box::new(ask)))
            .await?
        {
            crate::core::Answer::Resolved(Ok(rs)) => Ok(Some(rs)),
            crate::core::Answer::Resolved(Err(why)) => {
                tracing::info!(function = %e.name, "an asynchronous invocation is dropped: {}", why.message);
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    /// Runs the event once, and says what is next for it.
    async fn run_async(self: &Arc<Self>, e: &Event) -> Ended {
        // Gone (deleted, or its version or alias deleted): its invoke configuration and dead-letter target went with it, so there is
        // nowhere to send a record and the event ends here.
        let rs = match self.resolve_event(e).await {
            Ok(Some(rs)) => rs,
            Ok(None) => return Ended::Over,
            Err(why) => {
                tracing::warn!(function = %e.name, "an asynchronous invocation waits, as Lambda could not be asked for its function: {}", why.message);
                return Ended::Again(e.attempts, 1);
            }
        };
        let function = e.function();
        self.queued.reserve(&function, rs.reserved);
        let (settings, retries, max_age) = limits(&rs);
        // By the clock itself, not `aws_core::expiry`: this keeps an old event from running, and removes no data.
        let aged = || (self.clock.now_ms() - e.accepted_ms) / 1000 >= max_age;
        let ended = |condition, out, attempts, why| Result {
            rs: &rs,
            out,
            payload: &e.payload,
            condition,
            attempts,
            why,
        };
        if aged() {
            let why = Some("The event is older than the function takes.".to_owned());
            let res = ended("EventAgeExceeded", None, e.attempts, why);
            return Ended::over(self.given_up(e, &settings, &res).await);
        }
        let tried = self.attempt(e, &rs, (&settings, e.attempts)).await;
        if !matches!(tried, Tried::PutBack(_) | Tried::Stopped) {
            self.queued.placed((&function, &e.line()));
            self.run_more(&function);
        }
        let (out, why) = match tried {
            Tried::Over => return Ended::Over,
            Tried::Stopped => return Ended::Stopped,
            Tried::PutBack(broken) => return Ended::PutBack(broken),
            Tried::Failed(out, why) => (out, why),
        };
        let attempts = e.attempts + 1;
        let aged = aged();
        if attempts > retries || aged {
            let condition = if aged {
                "EventAgeExceeded"
            } else {
                "RetriesExhausted"
            };
            let res = ended(condition, out.as_ref(), attempts, why);
            return Ended::over(self.given_up(e, &settings, &res).await);
        }
        self.note_failed(e, attempts).await;
        Ended::Again(attempts, u64::try_from(attempts).unwrap_or(1))
    }

    /// Runs the function once with the event, and tells the destination of a success.
    async fn attempt(
        self: &Arc<Self>,
        e: &Event,
        rs: &Resolved,
        (settings, before): (&Value, i64),
    ) -> Tried {
        let stop = self.tasks.stopping();
        let input = Input {
            payload: e.payload.clone(),
            client_context: e.context.clone(),
            trace_id: String::new(),
        };
        match self.run_function(rs, &e.caller, input).await {
            Ok(out) if !out.error => {
                let done = Result {
                    rs,
                    out: Some(&out),
                    payload: &e.payload,
                    condition: "Success",
                    attempts: before + 1,
                    why: None,
                };
                if self.deliver(settings, &e.caller, &done).await || !stop.is_cancelled() {
                    Tried::Over
                } else {
                    Tried::Stopped
                }
            }
            // Cut short by the stop, not by the function: no attempt.
            _ if stop.is_cancelled() => Tried::Stopped,
            Err(err) if err.status == 429 && rs.reserved != Some(0) => Tried::PutBack(None),
            Err(err) if err.status >= 500 => {
                tracing::warn!(function = %e.name, "the function's asynchronous invocations wait, as it cannot be run now: {}", err.message);
                Tried::PutBack(Some(rs.version.clone()))
            }
            Ok(out) => Tried::Failed(Some(out), None),
            Err(err) => Tried::Failed(None, Some(err.message)),
        }
    }

    /// Sends a failed event to its failure destination and its dead-letter target. `false` when the server was stopping and one of
    /// them could not be reached: the next start tries once more.
    async fn given_up(self: &Arc<Self>, e: &Event, settings: &Value, r: &Result<'_>) -> bool {
        let named = |v: Option<&Value>| v.and_then(Value::as_str).is_some_and(|t| !t.is_empty());
        if !named(settings.pointer("/DestinationConfig/OnFailure/Destination"))
            && !named(
                r.rs.config
                    .get("DeadLetterConfig")
                    .and_then(|d| d.get("TargetArn")),
            )
        {
            tracing::warn!(
                function = %e.name,
                "an event accepted at {} is given up ({}), and the function has no failure destination and no dead-letter target",
                format_iso8601(e.accepted_ms / 1000),
                r.condition
            );
        }
        let told = self.deliver(settings, &e.caller, r).await;
        let dead = self.dead_letter(&e.caller, r).await;
        (told && dead) || !self.tasks.stopping().is_cancelled()
    }

    /// The document a destination receives.
    fn destination_document(&self, r: &Result<'_>) -> Value {
        let parse = |b: &[u8]| {
            serde_json::from_slice::<Value>(b)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(b).into_owned()))
        };
        let mut response = json!({"statusCode": 200, "executedVersion": r.rs.version});
        let body = match r.out {
            Some(out) => {
                if out.error {
                    crate::set(&mut response, "functionError", json!("Unhandled"));
                }
                parse(&out.payload)
            }
            None => json!({"errorMessage": r.why}),
        };
        json!({
            "version": "1.0",
            "timestamp": format_iso8601(self.clock.now_ms() / 1000),
            "requestContext": {
                "requestId": r.out.map(|o| o.request_id.clone()),
                "functionArn": r.rs.invoked_arn,
                "condition": r.condition,
                "approximateInvokeCount": r.attempts,
            },
            "requestPayload": parse(r.payload),
            "responseContext": response,
            "responsePayload": body,
        })
    }

    /// Sends the result to the destination for it, if one is set; `false` when it could not be sent.
    async fn deliver(self: &Arc<Self>, settings: &Value, caller: &Caller, r: &Result<'_>) -> bool {
        let which = if r.condition == "Success" {
            "OnSuccess"
        } else {
            "OnFailure"
        };
        let Some(target) = settings
            .pointer(&format!("/DestinationConfig/{which}/Destination"))
            .and_then(Value::as_str)
        else {
            return true;
        };
        let doc = self.destination_document(r).to_string();
        if let Err(why) = self.send_to(caller, target, &doc, r.rs).await {
            tracing::warn!(function = %r.rs.name, "could not deliver the result to {target}: {why}");
            return false;
        }
        true
    }

    /// The dead-letter queue or topic of a function whose asynchronous invocation failed for good; `false` when it could not be sent.
    async fn dead_letter(self: &Arc<Self>, caller: &Caller, r: &Result<'_>) -> bool {
        let Some(target) =
            r.rs.config
                .get("DeadLetterConfig")
                .and_then(|d| d.get("TargetArn"))
                .and_then(Value::as_str)
        else {
            return true;
        };
        let body = String::from_utf8_lossy(r.payload).into_owned();
        if let Err(why) = self.send_to(caller, target, &body, r.rs).await {
            tracing::warn!(function = %r.rs.name, "could not send the event to its dead-letter target {target}: {why}");
            return false;
        }
        true
    }

    /// Sends `message` to an SQS queue, an SNS topic, another function or an event bus, as Lambda.
    pub(crate) async fn send_to(
        self: &Arc<Self>,
        caller: &Caller,
        target: &str,
        message: &str,
        rs: &Resolved,
    ) -> std::result::Result<(), String> {
        let peers = self.peers.as_deref().ok_or("no other service is running")?;
        let arn = aws_core::arn::Arn::parse(target).ok_or("the destination is not an ARN")?;
        let account = arn.account;
        let acting = Caller {
            region: arn.region.to_owned(),
            account_id: account.to_owned(),
            service: Some("lambda".to_owned()),
            ..caller.clone()
        };
        let call = |svc: &'static str, op: &'static str, body: Value| {
            let acting = acting.clone();
            async move {
                peers
                    .call("lambda", &acting, svc, op, &body)
                    .await
                    .map_err(|e| e.message)
            }
        };
        match arn.service {
            "sqs" => {
                let name = target.rsplit(':').next().unwrap_or_default();
                let url = call(
                    "sqs",
                    "GetQueueUrl",
                    json!({"QueueName": name, "QueueOwnerAWSAccountId": account}),
                )
                .await?;
                let url = url
                    .get("QueueUrl")
                    .and_then(Value::as_str)
                    .ok_or("no queue url")?
                    .to_owned();
                let mut body = json!({"QueueUrl": url, "MessageBody": message});
                if name.ends_with(".fifo") {
                    crate::set(&mut body, "MessageGroupId", json!(rs.name));
                    crate::set(
                        &mut body,
                        "MessageDeduplicationId",
                        json!(aws_seal::random::uuid_v4().map_err(|e| e.to_string())?),
                    );
                }
                call("sqs", "SendMessage", body).await.map(|_| ())
            }
            "sns" => call(
                "sns",
                "Publish",
                json!({"TopicArn": target, "Message": message}),
            )
            .await
            .map(|_| ()),
            "events" => {
                let event = aws_peers::event_bus::Event {
                    bus: Some(target),
                    source: "lambda",
                    detail_type: "Lambda Function Invocation Result",
                    detail: message,
                    resources: &[],
                    time_ms: None,
                };
                aws_peers::event_bus::put(peers, Some("lambda"), &acting, &event)
                    .await
                    .map_err(|e| e.message)
            }
            "lambda" => self.invoke_internal(caller, target, message).await,
            other => Err(format!("a {other} destination is not delivered locally")),
        }
    }

    /// Invokes the function `target` names with `message`, in the background, as the service does for a destination.
    async fn invoke_internal(
        self: &Arc<Self>,
        caller: &Caller,
        target: &str,
        message: &str,
    ) -> std::result::Result<(), String> {
        let ask = crate::resolve::Resolving {
            caller: Caller {
                service: Some("lambda".to_owned()),
                ..caller.clone()
            },
            function: target.to_owned(),
            qualifier: None,
            source_arn: None,
            draw: 0.0,
            url: false,
            internal: true,
        };
        let region = aws_core::arn::Arn::parse(target)
            .map_or(caller.region.as_str(), |a| a.region)
            .to_owned();
        match self
            .ask(&region, crate::core::Ask::Resolve(Box::new(ask)))
            .await
            .map_err(|e| e.message)?
        {
            crate::core::Answer::Resolved(Ok(rs)) => {
                // A drop is counted and logged where it is made; the caller here (a destination) has no one to tell.
                let message = Bytes::from(message.to_owned());
                self.async_invocation(rs, caller.clone(), message, None)
                    .await
                    .map(|_kept| ())
                    .map_err(|e| e.message)
            }
            crate::core::Answer::Resolved(Err(e)) => Err(e.message),
            _ => Err("unexpected answer".to_owned()),
        }
    }
}

/// How an event's turn ended.
enum Ended {
    Over,
    /// The server is stopping, and the event is not over.
    Stopped,
    /// The function could not take it (or, a version, not be run): it goes back in the line.
    PutBack(Option<String>),
    /// It is to be offered again, with so many attempts failed, in so many seconds.
    Again(i64, u64),
}

impl Ended {
    const fn over(is: bool) -> Self {
        if is { Self::Over } else { Self::Stopped }
    }
}

/// How one run of an event went.
enum Tried {
    /// It succeeded, and its destination was told.
    Over,
    /// The server is stopping, and the event is not over.
    Stopped,
    /// The function had no room for it, or (its version) Lambda could not run it now: no attempt of the function's.
    PutBack(Option<String>),
    /// What it answered, or why it could not be run.
    Failed(Option<RunOut>, Option<String>),
}

impl Event {
    /// The function whose queue it waits in.
    fn function(&self) -> String {
        format!("{}/{}", self.region, self.name)
    }

    /// Its line there: the qualifier it was sent to.
    fn line(&self) -> String {
        self.qualifier.as_deref().unwrap_or("$LATEST").to_owned()
    }
}

/// The function (`region/name`) whose events are to be tried again at once when this call has succeeded: it changes what they run, or
/// how many of them may.
pub(crate) fn changed(op: Operation, r: &In<'_>) -> Option<String> {
    if !matches!(
        op,
        Operation::UpdateFunctionCode
            | Operation::UpdateFunctionConfiguration
            | Operation::UpdateAlias
            | Operation::PutFunctionConcurrency
            | Operation::DeleteFunctionConcurrency
    ) {
        return None;
    }
    let function = crate::arn::named(r).ok()?;
    Some(format!("{}/{}", r.region(), function.name))
}

/// Waits `secs`; `false` when the server is stopping.
async fn waited(secs: u64, stop: &tokio_util::sync::CancellationToken) -> bool {
    tokio::select! {
        () = tokio::time::sleep(Duration::from_secs(secs)) => true,
        () = stop.cancelled() => false,
    }
}

/// The function's asynchronous invocation settings as they are now: the settings, the retries, the oldest an event may be (s).
fn limits(rs: &Resolved) -> (Value, i64, i64) {
    let settings = rs.event_invoke.clone().unwrap_or(Value::Null);
    let retries = settings
        .get("MaximumRetryAttempts")
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_RETRIES);
    let max_age = settings
        .get("MaximumEventAgeInSeconds")
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_AGE_SECS);
    (settings, retries, max_age)
}
