//! A delivery that failed: tried again with a backoff, and when it is out of tries or too old, sent to the target's dead-letter queue
//! or dropped.
//!
//! The retry policy is the target's `RetryPolicy`: `MaximumRetryAttempts` (default 185) and `MaximumEventAgeInSeconds` (default
//! 86,400), both documented. A failure that cannot pass (the target refused it as wrong: a queue that is not there, a policy that does
//! not allow it) is not retried. The backoff, doubling from one second to a minute, is ours; AWS says only "exponential backoff with
//! jitter" (memory). A delivery waiting for its next try is on disk, so a stop or a restart does not lose it; one whose time passed
//! while the service was stopped is tried when it starts. The same rule runs in the actor (`Core::failed`) and in the task an API
//! destination is called from (`deliver_http.rs`).
//!
//! The dead-letter message is the original event with the attributes AWS documents: `RULE_ARN`, `TARGET_ARN`, `ERROR_CODE`,
//! `ERROR_MESSAGE`, `EXHAUSTED_RETRY_CONDITION` and `RETRY_ATTEMPTS`.

use aws_peers::Peers;
use aws_wire::service::Caller;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::core::Core;
use crate::deliver::{Delivery, Failure};
use crate::model::Who;
use crate::names::region_and_account;

const DEFAULT_ATTEMPTS: i64 = 185;
const DEFAULT_AGE_SECONDS: i64 = 86_400;
/// The most deliveries waiting for another try; past it a failure goes straight to the dead-letter queue.
pub(crate) const MAX_WAITING: usize = 10_000;

/// A failed delivery waiting for its next try. Keyed by the order it failed in (`sequence_key`).
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Retry {
    pub(crate) delivery: Delivery,
    /// How many times it has been tried.
    pub(crate) tries: u32,
    pub(crate) due_ms: i64,
    pub(crate) caller: Who,
}

/// Seconds to wait after the `tries`-th failure.
pub(crate) fn backoff_seconds(tries: u32) -> i64 {
    1_i64 << tries.saturating_sub(1).min(6)
}

/// What to do after the `tries`-th failure of a delivery.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Next {
    /// Try again this many milliseconds from now.
    Retry(i64),
    /// Give up, for this `EXHAUSTED_RETRY_CONDITION`.
    GiveUp(&'static str),
}

/// Whether the event is older than the target takes. By the clock itself, not `aws_core::expiry`: this keeps an old event from being
/// delivered, and removes no data.
fn too_old(d: &Delivery, now_ms: i64) -> bool {
    let most = d
        .spec
        .pointer("/RetryPolicy/MaximumEventAgeInSeconds")
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_AGE_SECONDS);
    now_ms - d.event.time_ms >= most * 1000
}

/// The target's retry policy applied to a failure. `room` says whether another retry may wait.
pub(crate) fn next(d: &Delivery, why: &Failure, tries: u32, now_ms: i64, room: bool) -> Next {
    let policy = |m: &str| {
        d.spec
            .pointer(&format!("/RetryPolicy/{m}"))
            .and_then(Value::as_i64)
    };
    let attempts = policy("MaximumRetryAttempts").unwrap_or(DEFAULT_ATTEMPTS);
    let spent = i64::from(tries.saturating_sub(1)) >= attempts;
    let too_old = too_old(d, now_ms);
    if why.retryable && !spent && !too_old && room {
        return Next::Retry(backoff_seconds(tries) * 1000);
    }
    Next::GiveUp(if why.retryable && too_old {
        "MaximumEventAge"
    } else {
        "MaximumRetryAttempts"
    })
}

impl Core {
    /// Gives up a delivery that grew too old while it waited (doze-cloud was not running, or the machine slept): `true` when it did.
    pub(crate) async fn outlived(&self, d: &Delivery, tries: u32, caller: &Caller) -> bool {
        if !too_old(d, self.now_ms()) {
            return false;
        }
        let why = Failure {
            code: "EventTooOld".into(),
            message: "the event grew older than the target takes while it waited for another try"
                .into(),
            retryable: true,
        };
        dead_letter(
            self.peers.as_deref(),
            d,
            &why,
            tries,
            "MaximumEventAge",
            caller,
        )
        .await;
        true
    }

    /// A delivery has just failed for the `tries`-th time: wait for another try, or give up.
    pub(crate) async fn failed(&mut self, d: Delivery, why: Failure, tries: u32, caller: &Caller) {
        let now = self.now_ms();
        match next(&d, &why, tries, now, self.retries.len() < MAX_WAITING) {
            Next::Retry(wait_ms) => {
                tracing::debug!(rule = %d.rule_arn, target = %d.target.id, "delivery failed, will retry: {}", why.message);
                let key = self.next_key();
                self.retries.insert(
                    key,
                    Retry {
                        due_ms: now + wait_ms,
                        delivery: d,
                        tries,
                        caller: Who::from(caller),
                    },
                );
            }
            Next::GiveUp(condition) => {
                dead_letter(self.peers.as_deref(), &d, &why, tries, condition, caller).await;
            }
        }
    }

    /// The earliest time a waiting retry is due.
    pub(crate) fn next_retry(&self) -> Option<i64> {
        self.retries.iter().map(|(_, r)| r.due_ms).min()
    }
}

/// Sends the event to the target's dead-letter queue, if it has one; says so in the log either way.
pub(crate) async fn dead_letter(
    peers: Option<&Peers>,
    d: &Delivery,
    why: &Failure,
    tries: u32,
    condition: &str,
    caller: &Caller,
) {
    let queue = d
        .spec
        .pointer("/DeadLetterConfig/Arn")
        .and_then(Value::as_str)
        .filter(|a| a.contains(":sqs:"));
    let Some(queue) = queue else {
        tracing::warn!(rule = %d.rule_arn, target = %d.target.id, code = %why.code, "EventBridge could not deliver, and the target has no dead-letter queue: {}", why.message);
        return;
    };
    let Some(peers) = peers else {
        return;
    };
    let (region, account) = region_and_account(queue);
    let mut as_queue = caller.clone();
    as_queue.region = region.to_owned();
    as_queue.account_id = account.to_owned();
    let name = queue.rsplit(':').next().unwrap_or_default();
    let text = |v: &str| json!({"DataType": "String", "StringValue": v});
    let sent = async {
        let url = peers
            .call(
                "events",
                &as_queue,
                "sqs",
                "GetQueueUrl",
                &json!({"QueueName": name, "QueueOwnerAWSAccountId": account}),
            )
            .await?;
        let body = json!({
            "QueueUrl": url.get("QueueUrl"),
            "MessageBody": d.event.text(),
            "MessageAttributes": {
                "RULE_ARN": text(&d.rule_arn),
                "TARGET_ARN": text(&d.target.arn),
                "ERROR_CODE": text(&why.code),
                "ERROR_MESSAGE": text(&why.message),
                "EXHAUSTED_RETRY_CONDITION": text(condition),
                "RETRY_ATTEMPTS": json!({"DataType": "Number", "StringValue": tries.saturating_sub(1).to_string()}),
            },
        });
        peers
            .call("events", &as_queue, "sqs", "SendMessage", &body)
            .await
    };
    if let Err(e) = sent.await {
        tracing::warn!(rule = %d.rule_arn, "EventBridge could not reach the dead-letter queue {queue}: {}", e.message);
    }
}
