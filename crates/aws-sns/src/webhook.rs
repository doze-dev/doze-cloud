//! `http` and `https` subscriptions: the endpoint is sent a `SubscriptionConfirmation` when it subscribes, and once it has confirmed (by fetching
//! the `SubscribeURL`, or calling `ConfirmSubscription` with the token) every notification is POSTed to it, as AWS sends them: the
//! headers `x-amz-sns-message-type`, `x-amz-sns-message-id`, `x-amz-sns-topic-arn` and (for a notification)
//! `x-amz-sns-subscription-arn`, `Content-Type: text/plain; charset=UTF-8`, and the JSON document of the SNS Developer Guide's "HTTP/HTTPS
//! … JSON format" pages as the body (the raw message, with `x-amz-sns-rawdelivery: true`, for a raw subscription). The confirmation's
//! `Message` sentence is the documented one; the `User-Agent` is (memory).
//!
//! **Off the actor.** Each POST is a task: the publish answers without waiting for the endpoint. A delivery that fails (no answer, a
//! 429 or a 5xx; AWS does not retry other client errors (memory)) is tried again under the delivery policy (the subscription's
//! `DeliveryPolicy`, else the topic's effective one: three retries 20 s apart by default), and then dropped with a log line.
//!
//! **`https` endpoints** are called over TLS (`aws-webhook`): the certificate must be one the machine trusts, as AWS requires a
//! certificate from a trusted authority (memory). A local server with a self-signed certificate is refused, and the log names the
//! flag that fixes it (`--ca-file` or `--insecure-outbound-tls`). An attempt waits at most 15 seconds for the endpoint (memory: the
//! SNS guides do not give the figure).
//!
//! The `SubscribeURL` is `<endpoint>/_aws/sns/confirm?Action=ConfirmSubscription&TopicArn=…&Token=…`: AWS's query on a doze path (an
//! unsigned request to `/` is S3's), answered by [`crate::Sns`] as a web address.

use std::sync::Arc;
use std::time::Duration;

use aws_webhook::{Failure as Refused, Request};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::core::Core;
use crate::dead_letter::{DeadLetter, Failure};
use crate::deliver::Published;
use crate::envelope::{self, Context};
use crate::model::Subscription;

/// The path the `SubscribeURL` names.
pub(crate) const CONFIRM_PATH: &str = "/_aws/sns/confirm";
/// How long one attempt waits for the endpoint (memory).
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(15);
/// The most POSTs waiting or under way, and the most bytes of their bodies (in the whole process); past either a notification is
/// dropped with a log line. At most `aws_webhook::MAX_UNDER_WAY` of them are being sent at once.
const MAX_UNDER_WAY: usize = 10_000;
const MAX_BYTES: usize = 64 * 1024 * 1024;
/// The bytes of the bodies of the POSTs waiting or under way.
static BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One POST to make, and again under a delivery policy.
struct Post {
    url: String,
    headers: Vec<(String, String)>,
    body: String,
    /// The waits between attempts: one per retry.
    retries: Vec<u64>,
    what: String,
    stop: CancellationToken,
    under_way: Arc<std::sync::atomic::AtomicUsize>,
    /// Where the message goes when delivery finally fails (the subscription's `RedrivePolicy`).
    dead: Option<DeadLetter>,
}

/// The waits, in seconds, between the attempts the delivery policy allows (`healthyRetryPolicy` or the topic's
/// `http.defaultHealthyRetryPolicy`): the no-delay retries, the retries at the minimum, the backoff phase (linear from the minimum to
/// the maximum; AWS's other backoff functions are approximated by it (memory)), and the retries at the maximum.
pub(crate) fn retry_waits(policy: &Value) -> Vec<u64> {
    let p = policy
        .get("healthyRetryPolicy")
        .or_else(|| policy.pointer("/http/defaultHealthyRetryPolicy"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let n = |k: &str, d: u64| p.get(k).and_then(Value::as_u64).unwrap_or(d);
    let (min, max) = (n("minDelayTarget", 20), n("maxDelayTarget", 20).max(1));
    let total = n("numRetries", 3).min(100);
    let (none, at_min, at_max) = (
        n("numNoDelayRetries", 0),
        n("numMinDelayRetries", 0),
        n("numMaxDelayRetries", 0),
    );
    let backoff = total.saturating_sub(none + at_min + at_max);
    let mut out = Vec::new();
    for i in 0..total {
        let wait = if i < none {
            0
        } else if i < none + at_min {
            min
        } else if i < none + at_min + backoff {
            let step = i - none - at_min + 1;
            min + (max.saturating_sub(min)) * step / backoff.max(1)
        } else {
            max
        };
        out.push(wait.min(max.max(min)));
    }
    out
}

impl Core {
    /// Sends a new `http` or `https` subscription its `SubscriptionConfirmation`.
    pub(crate) fn ask_to_confirm(&self, sub: &Subscription, endpoint: &str) {
        let Some(token) = sub.token.as_deref() else {
            return;
        };
        let message_id = match aws_seal::random::uuid_v4() {
            Ok(id) => id,
            Err(e) => {
                // The subscription waits, as for a lost confirmation: the owner can ask for it again.
                tracing::warn!(subscription = %sub.arn, "SNS did not send the confirmation: {e}");
                return;
            }
        };
        let mut doc = serde_json::Map::new();
        doc.insert("Type".into(), json!("SubscriptionConfirmation"));
        doc.insert("MessageId".into(), json!(message_id));
        doc.insert("Token".into(), json!(token));
        doc.insert("TopicArn".into(), json!(sub.topic_arn));
        let message = format!(
            "You have chosen to subscribe to the topic {}.\nTo confirm the subscription, visit the SubscribeURL included in this message.",
            sub.topic_arn
        );
        doc.insert("Message".into(), json!(message));
        // A peer call has no address worth naming; the token alone still confirms through ConfirmSubscription.
        let subscribe_url = endpoint.starts_with("http").then(|| {
            let enc = |s: &str| aws_core::uri::encode(s.as_bytes(), false);
            format!(
                "{endpoint}{CONFIRM_PATH}?Action=ConfirmSubscription&TopicArn={}&Token={}",
                enc(&sub.topic_arn),
                enc(token)
            )
        });
        if let Some(url) = &subscribe_url {
            doc.insert("SubscribeURL".into(), json!(url));
        }
        let timestamp = aws_core::time::format_iso8601_ms(self.now_ms());
        doc.insert("Timestamp".into(), json!(timestamp));
        doc.insert("SignatureVersion".into(), json!("1"));
        // Signed as a notification is: a digest of the text AWS signs, so a message's `Signature` is never empty.
        doc.insert(
            "Signature".into(),
            json!(envelope::confirmation_signature(&envelope::Confirmation {
                message: &message,
                message_id: &message_id,
                subscribe_url: subscribe_url.as_deref(),
                timestamp: &timestamp,
                token,
                topic_arn: &sub.topic_arn,
            })),
        );
        doc.insert(
            "SigningCertURL".into(),
            json!(format!("{endpoint}/SimpleNotificationService-doze.pem")),
        );
        let headers = vec![
            (
                "x-amz-sns-message-type".to_owned(),
                "SubscriptionConfirmation".to_owned(),
            ),
            ("x-amz-sns-message-id".to_owned(), message_id),
            ("x-amz-sns-topic-arn".to_owned(), sub.topic_arn.clone()),
        ];
        self.post(
            sub,
            headers,
            Value::Object(doc).to_string(),
            (Vec::new(), None),
            "confirmation",
        );
    }

    /// POSTs one notification to a confirmed `http` or `https` subscription.
    pub(crate) fn to_endpoint(&self, p: &Published<'_>, sub: &Subscription) -> Result<(), Failure> {
        let text = p.message.text_for("http");
        let mut headers = vec![
            (
                "x-amz-sns-message-type".to_owned(),
                "Notification".to_owned(),
            ),
            ("x-amz-sns-message-id".to_owned(), p.message_id.to_owned()),
            ("x-amz-sns-topic-arn".to_owned(), p.topic.arn.clone()),
            ("x-amz-sns-subscription-arn".to_owned(), sub.arn.clone()),
        ];
        let body = if sub.raw() {
            headers.push(("x-amz-sns-rawdelivery".to_owned(), "true".to_owned()));
            text
        } else {
            let ctx = Context {
                message_id: p.message_id,
                topic_arn: &p.topic.arn,
                subscription_arn: &sub.arn,
                timestamp: p.timestamp,
                endpoint: &p.caller.endpoint,
            };
            envelope::notification(&ctx, p.message, &text)
        };
        let policy = sub
            .attrs
            .get("DeliveryPolicy")
            .cloned()
            .or_else(|| {
                self.topics
                    .get(&p.topic.name)
                    .map(crate::model::Topic::effective_delivery)
            })
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .unwrap_or(Value::Null);
        let (dead_body, attrs) = self.delivered_body(p, sub);
        let dead = self.dead_letter_of(p, sub, dead_body, attrs);
        self.post(
            sub,
            headers,
            body,
            (retry_waits(&policy), dead),
            "notification",
        );
        Ok(())
    }

    fn post(
        &self,
        sub: &Subscription,
        mut headers: Vec<(String, String)>,
        body: String,
        (retries, dead): (Vec<u64>, Option<DeadLetter>),
        what: &str,
    ) {
        use std::sync::atomic::Ordering;
        if self.webhooks.load(Ordering::Acquire) >= MAX_UNDER_WAY
            || BYTES.load(Ordering::Acquire) + body.len() > MAX_BYTES
        {
            tracing::warn!(subscription = %sub.arn, "SNS has too many http deliveries under way; this {what} was dropped");
            return;
        }
        headers.push((
            "Content-Type".to_owned(),
            "text/plain; charset=UTF-8".to_owned(),
        ));
        // (memory)
        headers.push((
            "User-Agent".to_owned(),
            "Amazon Simple Notification Service Agent".to_owned(),
        ));
        self.webhooks.fetch_add(1, Ordering::AcqRel);
        BYTES.fetch_add(body.len(), Ordering::AcqRel);
        self.tasks.spawn(send(Post {
            url: sub.endpoint.clone(),
            headers,
            body,
            retries,
            what: format!("{what} for {}", sub.arn),
            stop: self.tasks.stopping(),
            under_way: Arc::clone(&self.webhooks),
            dead,
        }));
    }
}

async fn send(mut post: Post) {
    let failed = attempt(&post).await;
    if let (Some(why), Some(dead)) = (failed, post.dead.take()) {
        dead.send(&why).await;
    }
    post.under_way
        .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    BYTES.fetch_sub(post.body.len(), std::sync::atomic::Ordering::AcqRel);
}

/// Makes the POST and its retries; the failure that ended them, when delivery finally failed. The codes are (memory).
async fn attempt(post: &Post) -> Option<Failure> {
    let mut waits = post.retries.iter();
    loop {
        let sent = aws_webhook::fetch(&Request {
            headers: &post.headers,
            body: post.body.as_bytes(),
            timeout: ATTEMPT_TIMEOUT,
            status_only: true,
            ..Request::new("POST", &post.url)
        })
        .await;
        let why = match sent {
            Ok(a) if (200..300).contains(&a.status) => return None,
            Ok(a) if a.status == 429 || a.status >= 500 => Failure::new(
                "EndpointError",
                format!("{} answered {}", post.url, a.status),
            ),
            Ok(a) => {
                tracing::warn!(
                    "SNS {}: {} answered {}; not retried",
                    post.what,
                    post.url,
                    a.status
                );
                return Some(Failure::new(
                    "EndpointError",
                    format!("{} answered {}", post.url, a.status),
                ));
            }
            Err(Refused::Unsupported(why)) => {
                tracing::warn!("SNS {}: {why}", post.what);
                return None;
            }
            // A refused certificate is said with its fix (it names the flag); it is retried like an endpoint that does not answer.
            Err(Refused::Tls(why)) => {
                tracing::warn!("SNS {}: {why}", post.what);
                Failure::new("EndpointUnavailable", why)
            }
            Err(other) => Failure::new("EndpointUnavailable", other.to_string()),
        };
        let Some(wait) = waits.next() else {
            tracing::warn!(
                "SNS {}: {}; the delivery policy's retries are spent",
                post.what,
                why.message
            );
            return Some(why);
        };
        tracing::debug!("SNS {}: {}; retrying in {wait} s", post.what, why.message);
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(*wait)) => {}
            () = post.stop.cancelled() => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_policy_is_three_retries_twenty_seconds_apart() {
        let default = json!({"http": {"defaultHealthyRetryPolicy": {"minDelayTarget": 20, "maxDelayTarget": 20, "numRetries": 3}}});
        assert_eq!(retry_waits(&default), [20, 20, 20]);
        assert_eq!(retry_waits(&Value::Null), [20, 20, 20]);
        let phased = json!({"healthyRetryPolicy": {"minDelayTarget": 1, "maxDelayTarget": 9, "numRetries": 6,
            "numNoDelayRetries": 1, "numMinDelayRetries": 1, "numMaxDelayRetries": 1}});
        assert_eq!(retry_waits(&phased), [0, 1, 3, 6, 9, 9]);
        let none = json!({"healthyRetryPolicy": {"numRetries": 0}});
        assert!(retry_waits(&none).is_empty());
    }
}
