//! An invocation from first attempt to its end: delivered; or retried under the target's `RetryPolicy` (`MaximumRetryAttempts`,
//! default 185; `MaximumEventAgeInSeconds`, default 86,400; both documented) and, when it gives up, sent to the target's
//! `DeadLetterConfig` queue with the attributes AWS documents (`ERROR_CODE`, `ERROR_MESSAGE`, `EXECUTION_ID`,
//! `EXHAUSTED_RETRY_CONDITION` for a retryable failure, `IS_PAYLOAD_TRUNCATED`, `RETRY_ATTEMPTS`, `SCHEDULED_TIME`, `SCHEDULE_ARN`,
//! `TARGET_ARN`). A failure the target refused as wrong is not retried.
//!
//! The wait between attempts doubles from one second to a minute (ours: AWS says only that it backs off). The waits run in a task off
//! the actor; what is waiting is a row (`owed`), so after a restart it is tried again at once, its attempts and its age counted on. At most [`MAX_RETRYING`] invocations wait for another try at once (a
//! frequent schedule whose target is broken would otherwise add a waiting task at every firing for a day); past that a failure is
//! dead-lettered at once, as EventBridge does when its retry room is full.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

use crate::Shared;
use crate::deliver::{Failure, Outcome, attempt, input, queue_url};
use crate::fire::Invocation;

const DEFAULT_ATTEMPTS: i64 = 185;
const DEFAULT_AGE_SECONDS: i64 = 86_400;
/// The most invocations waiting for another try, in the whole service.
pub(crate) const MAX_RETRYING: usize = 1_000;

/// One invocation's place among those waiting to be tried again; given back when it is dropped.
struct Waiting<'a>(&'a AtomicUsize);

impl<'a> Waiting<'a> {
    /// A place, if one is free.
    fn take(count: &'a AtomicUsize) -> Option<Self> {
        count
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_RETRYING).then_some(n + 1)
            })
            .ok()
            .map(|_| Self(count))
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Seconds to wait after the `tries`-th failure.
pub(crate) fn backoff_seconds(tries: u32) -> u64 {
    1_u64 << tries.saturating_sub(1).min(6)
}

/// Whether the invocation is older than the target takes. By the clock itself, not `aws_core::expiry`: this keeps an old invocation from
/// being made, and removes no data.
fn too_old(inv: &Invocation, now_ms: i64) -> bool {
    let most = inv
        .target
        .pointer("/RetryPolicy/MaximumEventAgeInSeconds")
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_AGE_SECONDS);
    now_ms - inv.scheduled_ms >= most * 1000
}

/// What an invocation came to that grew too old while it waited: a failure [`next`] gives up on for its age.
fn outlived() -> Outcome {
    Outcome::Failed(Failure {
        code: "EventTooOld".into(),
        message: "the invocation grew older than the target takes while it waited for another try"
            .into(),
        retryable: true,
    })
}

/// What to do after the `tries`-th failed attempt: wait and try again, or give up with an `EXHAUSTED_RETRY_CONDITION`.
pub(crate) fn next(
    inv: &Invocation,
    why: &Failure,
    tries: u32,
    now_ms: i64,
) -> Result<u64, Option<&'static str>> {
    let policy = |m: &str| {
        inv.target
            .pointer(&format!("/RetryPolicy/{m}"))
            .and_then(Value::as_i64)
    };
    let attempts = policy("MaximumRetryAttempts").unwrap_or(DEFAULT_ATTEMPTS);
    if !why.retryable {
        return Err(None);
    }
    if too_old(inv, now_ms) {
        return Err(Some("MaximumEventAgeInSeconds"));
    }
    if i64::from(tries.saturating_sub(1)) >= attempts {
        return Err(Some("MaximumRetryAttempts"));
    }
    Ok(backoff_seconds(tries))
}

/// Makes an invocation, from where an earlier run left it, and carries it on.
pub(crate) async fn make(sh: Arc<Shared>, inv: Invocation) {
    // One that was never tried is made however late, as a one-time schedule is that came due while doze-cloud was not running.
    let (tries, first) = if inv.tries > 0 && too_old(&inv, sh.clock.now_ms()) {
        (inv.tries, outlived())
    } else {
        let tries = inv.tries + 1;
        (tries, attempt(&sh, &inv, tries).await)
    };
    carry_on(sh, inv, tries, first).await;
}

/// Carries an invocation on after attempt `tries` came to `outcome`: waits and tries again, or dead-letters it. Once it is over its
/// row goes; when the process is stopping the row stays, and the next start takes it up.
pub(crate) async fn carry_on(sh: Arc<Shared>, inv: Invocation, tries: u32, outcome: Outcome) {
    if to_its_end(&sh, &inv, tries, outcome).await {
        crate::owed::note(&sh, &inv, None).await;
    }
}

/// Whether the invocation is over (and not only stopped with the process).
async fn to_its_end(
    sh: &Arc<Shared>,
    inv: &Invocation,
    mut tries: u32,
    mut outcome: Outcome,
) -> bool {
    let stopping = sh.tasks.stopping();
    let mut place = None;
    loop {
        let why = match outcome {
            Outcome::Sent => return true,
            Outcome::NotLocal(why) => {
                tracing::warn!(schedule = %inv.schedule_arn, "EventBridge Scheduler did not deliver: {why}");
                return true;
            }
            // A target that is being stopped too fails for that alone.
            Outcome::Failed(_) if stopping.is_cancelled() => return false,
            Outcome::Failed(why) => why,
        };
        let room = place.is_some() || {
            place = Waiting::take(&sh.retrying);
            place.is_some()
        };
        match next(inv, &why, tries, sh.clock.now_ms()) {
            Ok(_) if !room => {
                tracing::warn!(schedule = %inv.schedule_arn, "EventBridge Scheduler has {MAX_RETRYING} invocations waiting for another try; this one is not retried");
                dead_letter(sh, inv, &why, tries, Some("MaximumRetryAttempts")).await;
                return true;
            }
            Ok(wait) => {
                tracing::debug!(schedule = %inv.schedule_arn, "invocation failed, will retry: {}", why.message);
                crate::owed::note(sh, inv, Some(tries)).await;
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs(wait)) => {}
                    () = stopping.cancelled() => return false,
                }
            }
            Err(condition) => {
                dead_letter(sh, inv, &why, tries, condition).await;
                // The dead-letter queue may have been stopping too: the next start tries once more.
                return !stopping.is_cancelled();
            }
        }
        // The machine may have slept through the wait.
        if too_old(inv, sh.clock.now_ms()) {
            outcome = outlived();
            continue;
        }
        tries += 1;
        outcome = attempt(sh, inv, tries).await;
    }
}

/// Sends the invocation to the target's dead-letter queue as the execution role, if it has one; the log says so either way.
async fn dead_letter(
    sh: &Arc<Shared>,
    inv: &Invocation,
    why: &Failure,
    tries: u32,
    condition: Option<&str>,
) {
    let queue = inv
        .target
        .pointer("/DeadLetterConfig/Arn")
        .and_then(Value::as_str);
    let (Some(queue), Some(peers)) = (queue, sh.peers.clone()) else {
        tracing::warn!(schedule = %inv.schedule_arn, code = %why.code, "EventBridge Scheduler could not invoke the target, and it has no dead-letter queue: {}", why.message);
        return;
    };
    let base = crate::deliver::base_caller(inv);
    let role = inv
        .target
        .get("RoleArn")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let Ok(caller) = sh
        .sessions
        .caller(&peers, &base, role, sh.clock.now_ms())
        .await
    else {
        tracing::warn!(schedule = %inv.schedule_arn, "EventBridge Scheduler could not assume the role to dead-letter: {}", why.message);
        return;
    };
    let text = |v: &str| json!({"DataType": "String", "StringValue": v});
    let time = aws_core::time::format_iso8601_secs(inv.scheduled_ms.div_euclid(1000));
    let mut attrs = json!({
        "ERROR_CODE": text(&why.code),
        "ERROR_MESSAGE": text(&why.message),
        "EXECUTION_ID": text(&inv.execution_id),
        "IS_PAYLOAD_TRUNCATED": text("false"),
        "RETRY_ATTEMPTS": text(&tries.saturating_sub(1).to_string()),
        "SCHEDULED_TIME": text(&time),
        "SCHEDULE_ARN": text(&inv.schedule_arn),
        "TARGET_ARN": text(inv.target.get("Arn").and_then(Value::as_str).unwrap_or_default()),
    });
    if let Some(c) = condition {
        crate::page::put(&mut attrs, "EXHAUSTED_RETRY_CONDITION", text(c));
    }
    let sent = async {
        let url = queue_url(&peers, &caller, queue).await?;
        let body = json!({
            "QueueUrl": url,
            "MessageBody": input(inv, tries).unwrap_or_else(|| "{}".to_owned()),
            "MessageAttributes": attrs,
        });
        peers.call_as(&caller, "sqs", "SendMessage", &body).await
    };
    if let Err(e) = sent.await {
        tracing::warn!(schedule = %inv.schedule_arn, "EventBridge Scheduler could not reach the dead-letter queue {queue}: {}", e.message);
    }
}
