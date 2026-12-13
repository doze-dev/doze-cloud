//! Asynchronous invocation (`InvocationType: Event`): accepted at once, run in a tracked task, retried when it fails, and the result
//! sent to the destinations the function's invoke config names (SQS, SNS, another function, an event bus) or to its dead-letter
//! queue. The delay between retries is a second and two seconds (AWS waits a minute and two): a developer testing a failure path
//! does not wait minutes.
//!
//! **The queue.** As AWS's, an accepted event waits in a queue for its function: here one per function, in memory, run by at most
//! [`RUNNING_PER_FUNCTION`] tasks (as many as the function may have processes), each of which takes the next event when it is done; no
//! task waits for a process. At most [`QUEUED_EVENTS`] events and [`QUEUED_BYTES`] of payload wait in all. Past that, an event is
//! still accepted (`202`, as AWS accepts it) and is dropped, with a warning in doze-aws's log and a count in the function's
//! `AsyncEventsDropped` metric (`AWS/Lambda`, as AWS counts its own drops; the name is from AWS's documentation, see `metrics.rs`),
//! and the `Invoke` is marked dropped in the console's Live record (`answer::accepted`): AWS keeps a queue for six hours, a
//! local process keeps its memory bounded. A restart loses what waits, as it loses the retries.

use std::sync::Arc;
use std::time::Duration;

use aws_core::time::format_iso8601;
use aws_wire::service::Caller;
use bytes::Bytes;
use serde_json::{Value, json};

use crate::Inner;
use crate::invoke::{Input, RunOut};
use crate::resolve::Resolved;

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
    name: String,
    qualifier: Option<String>,
    region: String,
    caller: Caller,
    payload: Bytes,
    context: Option<String>,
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
    /// Queues the invocation for its function; it runs in the background. `false` when it was dropped, the queue being full.
    pub(crate) fn async_invocation(
        self: &Arc<Self>,
        rs: Box<Resolved>,
        caller: Caller,
        payload: Bytes,
        context: Option<String>,
    ) -> bool {
        let function = format!("{}/{}", rs.region, rs.name);
        let bytes = payload.len();
        let target = crate::metrics::Target::of(&rs, &caller);
        let event = Event {
            // `arn:aws:lambda:<region>:<account>:function:<name>[:<qualifier>]`
            qualifier: aws_core::arn::Arn::parse(&rs.invoked_arn)
                .and_then(|a| a.resource_part(2))
                .map(str::to_owned),
            name: rs.name,
            region: rs.region,
            caller,
            payload,
            context,
        };
        match self.queued.admit(&function, event, bytes) {
            Admit::Run(event) => {
                let me = Arc::clone(self);
                self.tasks
                    .spawn(async move { me.run_queue(function, event).await });
                true
            }
            Admit::Queued => true,
            Admit::Dropped(event) => {
                tracing::warn!(
                    function = %event.name,
                    "an asynchronous invocation was accepted and dropped: {QUEUED_EVENTS} events or {QUEUED_BYTES} bytes already wait"
                );
                // Seen where a person looks: the function's `AsyncEventsDropped` in CloudWatch, as AWS counts its own drops.
                self.count_answered(&target, &crate::metrics::Outcome::Dropped);
                false
            }
        }
    }

    /// Runs `event`, then the function's next waiting event, until none waits.
    async fn run_queue(self: Arc<Self>, function: String, mut event: Event) {
        let stop = self.tasks.stopping();
        loop {
            self.run_async(&event).await;
            if stop.is_cancelled() {
                return;
            }
            match self.queued.next(&function) {
                Some(next) => event = next,
                None => return,
            }
        }
    }

    /// The function as it is now; `None` when it (or the version or alias invoked) is gone.
    async fn resolve_event(&self, e: &Event) -> Option<Box<Resolved>> {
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
            .await
        {
            Ok(crate::core::Answer::Resolved(Ok(rs))) => Some(rs),
            Ok(crate::core::Answer::Resolved(Err(why))) => {
                tracing::info!(function = %e.name, "an asynchronous invocation is dropped: {}", why.message);
                None
            }
            Ok(_) | Err(_) => None,
        }
    }

    async fn run_async(self: &Arc<Self>, e: &Event) {
        let began = self.clock.now_ms();
        let stop = self.tasks.stopping();
        let mut attempts = 0_i64;
        loop {
            // Gone (deleted, or its version or alias deleted): its invoke configuration and dead-letter target went with it, so
            // there is nowhere to send a record and the event ends here.
            let Some(rs) = self.resolve_event(e).await else {
                return;
            };
            let (settings, retries, max_age) = limits(&rs);
            attempts += 1;
            let input = Input {
                payload: e.payload.clone(),
                client_context: e.context.clone(),
                trace_id: String::new(),
            };
            let (out, why) = match self.run_function(&rs, &e.caller, input).await {
                Ok(out) if !out.error => {
                    let done = Result {
                        rs: &rs,
                        out: Some(&out),
                        payload: &e.payload,
                        condition: "Success",
                        attempts,
                        why: None,
                    };
                    self.deliver(&settings, &e.caller, &done).await;
                    return;
                }
                Ok(out) => (Some(out), None),
                Err(err) => (None, Some(err.message)),
            };
            let aged = (self.clock.now_ms() - began) / 1000 >= max_age;
            if attempts > retries || aged {
                let res = Result {
                    rs: &rs,
                    out: out.as_ref(),
                    payload: &e.payload,
                    condition: if aged {
                        "EventAgeExceeded"
                    } else {
                        "RetriesExhausted"
                    },
                    attempts,
                    why,
                };
                self.deliver(&settings, &e.caller, &res).await;
                self.dead_letter(&e.caller, &res).await;
                return;
            }
            let wait = Duration::from_secs(u64::try_from(attempts).unwrap_or(1));
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = stop.cancelled() => return,
            }
        }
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
            "timestamp": format!("{}Z", format_iso8601(self.clock.now_ms() / 1000).trim_end_matches('Z')),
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

    async fn deliver(self: &Arc<Self>, settings: &Value, caller: &Caller, r: &Result<'_>) {
        let which = if r.condition == "Success" {
            "OnSuccess"
        } else {
            "OnFailure"
        };
        let Some(target) = settings
            .pointer(&format!("/DestinationConfig/{which}/Destination"))
            .and_then(Value::as_str)
        else {
            return;
        };
        let doc = self.destination_document(r).to_string();
        if let Err(why) = self.send_to(caller, target, &doc, r.rs).await {
            tracing::warn!(function = %r.rs.name, "could not deliver the result to {target}: {why}");
        }
    }

    /// The dead-letter queue or topic of a function whose asynchronous invocation failed for good.
    async fn dead_letter(self: &Arc<Self>, caller: &Caller, r: &Result<'_>) {
        let Some(target) =
            r.rs.config
                .get("DeadLetterConfig")
                .and_then(|d| d.get("TargetArn"))
                .and_then(Value::as_str)
        else {
            return;
        };
        let body = String::from_utf8_lossy(r.payload).into_owned();
        if let Err(why) = self.send_to(caller, target, &body, r.rs).await {
            tracing::warn!(function = %r.rs.name, "could not send the event to its dead-letter target {target}: {why}");
        }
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
                let _kept = self.async_invocation(
                    rs,
                    caller.clone(),
                    Bytes::from(message.to_owned()),
                    None,
                );
                Ok(())
            }
            crate::core::Answer::Resolved(Err(e)) => Err(e.message),
            _ => Err("unexpected answer".to_owned()),
        }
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
