//! A notification to an `http` endpoint is on disk before `Publish` answers, and a server that stopped before it was delivered delivers
//! it when it starts again, the attempts it made counted.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aws_sns::Sns;
use aws_testkit::{Harness, TempDir};
use aws_wire::service::Service;
use doze_runtime::{Ctx, SystemClock, Tasks};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// An endpoint that keeps every request and answers 503 while it is `down`.
struct Endpoint {
    url: String,
    seen: Arc<Mutex<Vec<String>>>,
    down: Arc<AtomicBool>,
    /// Takes requests and does not answer.
    hangs: Arc<AtomicBool>,
}

impl Endpoint {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/hook", listener.local_addr().unwrap());
        let (seen, down) = (Arc::new(Mutex::new(Vec::new())), Arc::default());
        let (log, is_down): (_, Arc<AtomicBool>) = (Arc::clone(&seen), Arc::clone(&down));
        let hangs: Arc<AtomicBool> = Arc::default();
        let is_hanging = Arc::clone(&hangs);
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((mut s, _)) = listener.accept().await {
                let mut text = String::new();
                let mut buf = [0u8; 4096];
                // The bodies here are JSON objects: the last byte is the brace.
                while !text.ends_with('}') {
                    let n = s.read(&mut buf).await.unwrap();
                    text.push_str(std::str::from_utf8(buf.get(..n).unwrap()).unwrap());
                }
                log.lock().unwrap().push(text);
                if is_hanging.load(Ordering::SeqCst) {
                    held.push(s);
                    continue;
                }
                let status = if is_down.load(Ordering::SeqCst) {
                    "503 Service Unavailable"
                } else {
                    "200 OK"
                };
                s.write_all(
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                )
                .await
                .unwrap();
            }
        });
        Self {
            url,
            seen,
            down,
            hangs,
        }
    }

    /// The documents of `kind` it was sent so far.
    fn got(&self, kind: &str) -> Vec<Value> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|r| serde_json::from_str(r.split_once("\r\n\r\n").unwrap().1).unwrap())
            .filter(|d: &Value| d["Type"] == kind)
            .collect()
    }

    async fn wait_for(&self, kind: &str, n: usize) -> Vec<Value> {
        for _ in 0..500 {
            if self.got(kind).len() >= n {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.got(kind)
    }
}

/// SNS on `dir`, as one process has it.
struct Run {
    sns: Sns,
    h: Harness<Sns>,
    tasks: Tasks,
}

impl Run {
    async fn start(dir: &Path) -> Self {
        Self::start_at(dir, Arc::new(SystemClock)).await
    }

    async fn start_at(dir: &Path, clock: Arc<dyn doze_runtime::Clock>) -> Self {
        Self::start_beside(dir, clock, None).await
    }

    async fn start_beside(
        dir: &Path,
        clock: Arc<dyn doze_runtime::Clock>,
        peers: Option<Arc<aws_peers::Peers>>,
    ) -> Self {
        let tasks = Tasks::new();
        let ctx = |tasks: &Tasks| {
            Arc::new(Ctx {
                dir: dir.to_path_buf(),
                idle: Duration::from_secs(300),
                tasks: tasks.clone(),
                clock: Arc::clone(&clock),
                ext: peers.clone().map(|p| p as _),
            })
        };
        let sns = Sns::new(ctx(&tasks));
        sns.resume().await;
        let h = Harness::new(Sns::new(ctx(&Tasks::new())));
        Self { sns, h, tasks }
    }

    async fn ok(&self, op: &str, request: Value) -> Value {
        let ix = self.h.op(op);
        let out = self.sns.call(self.h.call(ix, &request).unwrap()).await;
        self.h.json(ix, &out.unwrap())
    }

    /// A confirmed subscription of `endpoint`; its topic.
    async fn subscribed(&self, endpoint: &Endpoint, policy: &Value) -> String {
        let topic = self.ok("CreateTopic", json!({"Name": "t"})).await["TopicArn"].clone();
        let policy = policy.to_string();
        self.ok(
            "Subscribe",
            json!({"TopicArn": topic, "Protocol": "http", "Endpoint": endpoint.url, "Attributes": {"DeliveryPolicy": policy}}),
        )
        .await;
        let asked = endpoint.wait_for("SubscriptionConfirmation", 1).await;
        self.ok(
            "ConfirmSubscription",
            json!({"TopicArn": topic, "Token": asked.first().unwrap()["Token"]}),
        )
        .await;
        topic.as_str().unwrap().to_owned()
    }

    async fn stop(self) {
        self.tasks.shutdown().await;
    }
}

fn policy(retries: u32, wait: u32) -> Value {
    json!({"healthyRetryPolicy": {"minDelayTarget": wait, "maxDelayTarget": wait, "numRetries": retries}})
}

#[tokio::test]
async fn a_notification_waiting_for_its_retry_is_sent_after_a_restart() {
    let dir = TempDir::new("sns-kept");
    let endpoint = Endpoint::new().await;
    let sns = Run::start(dir.path()).await;
    let topic = sns.subscribed(&endpoint, &policy(3, 20)).await;
    endpoint.down.store(true, Ordering::SeqCst);
    sns.ok(
        "Publish",
        json!({"TopicArn": topic, "Message": "kept over the restart"}),
    )
    .await;
    endpoint.wait_for("Notification", 1).await;
    sns.stop().await;
    endpoint.down.store(false, Ordering::SeqCst);

    let sns = Run::start(dir.path()).await;
    let got = endpoint.wait_for("Notification", 2).await;
    assert_eq!(got.len(), 2, "sent again");
    assert_eq!(got.first(), got.last(), "the same message");
    tokio::time::sleep(Duration::from_millis(300)).await;
    sns.stop().await;

    // Delivered: the next start sends nothing.
    let sns = Run::start(dir.path()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(endpoint.got("Notification").len(), 2);
    sns.stop().await;
}

#[tokio::test]
async fn the_attempts_before_a_restart_count_after_it() {
    let dir = TempDir::new("sns-counted");
    let endpoint = Endpoint::new().await;
    let sns = Run::start(dir.path()).await;
    let topic = sns.subscribed(&endpoint, &policy(1, 1)).await;
    endpoint.down.store(true, Ordering::SeqCst);
    sns.ok("Publish", json!({"TopicArn": topic, "Message": "m"}))
        .await;
    endpoint.wait_for("Notification", 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    sns.stop().await;

    // One retry was left, and it is the last.
    let sns = Run::start(dir.path()).await;
    endpoint.wait_for("Notification", 2).await;
    tokio::time::sleep(Duration::from_millis(1800)).await;
    assert_eq!(endpoint.got("Notification").len(), 2);
    sns.stop().await;
}

/// Before: `resume` sent every POST there was a row of, the one this process had under way too.
#[tokio::test]
async fn a_post_made_before_the_start_has_resumed_is_sent_once() {
    let dir = TempDir::new("sns-once");
    let endpoint = Endpoint::new().await;
    let sns = Run::start(dir.path()).await;
    let topic = sns.subscribed(&endpoint, &policy(3, 1)).await;
    endpoint.down.store(true, Ordering::SeqCst);
    sns.ok("Publish", json!({"TopicArn": topic, "Message": "m"}))
        .await;
    endpoint.wait_for("Notification", 1).await;
    endpoint.down.store(false, Ordering::SeqCst);
    sns.sns.resume().await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(
        endpoint.got("Notification").len(),
        2,
        "one failure, one delivery"
    );
    sns.stop().await;
}

/// SNS tries for an hour from the publish. Before: what was left on Friday was sent once more on Monday.
#[tokio::test]
async fn a_post_left_for_longer_than_it_is_retried_is_not_sent() {
    let dir = TempDir::new("sns-old");
    let endpoint = Endpoint::new().await;
    let sns = Run::start(dir.path()).await;
    let topic = sns.subscribed(&endpoint, &policy(3, 20)).await;
    endpoint.down.store(true, Ordering::SeqCst);
    sns.ok("Publish", json!({"TopicArn": topic, "Message": "m"}))
        .await;
    endpoint.wait_for("Notification", 1).await;
    sns.stop().await;
    endpoint.down.store(false, Ordering::SeqCst);

    let now = doze_runtime::Clock::now_ms(&SystemClock);
    let monday = Arc::new(doze_runtime::ManualClock::at(now + 3 * 86_400_000));
    let sns = Run::start_at(dir.path(), monday).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(endpoint.got("Notification").len(), 1);
    sns.stop().await;
}

/// A POST that waits is kept with its dead letter. Before: the dead letter held the publisher's session token in plain.
#[tokio::test]
async fn a_waiting_post_is_kept_without_the_publishers_credentials() {
    let dir = TempDir::new("sns-token");
    let endpoint = Endpoint::new().await;
    let peers = aws_peers::Peers::new();
    let mut sns = Run::start_beside(dir.path(), Arc::new(SystemClock), Some(peers)).await;
    let topic = sns.subscribed(&endpoint, &policy(3, 20)).await;
    let subs = sns
        .ok("ListSubscriptionsByTopic", json!({"TopicArn": topic}))
        .await;
    let dead = json!({"deadLetterTargetArn": "arn:aws:sqs:us-east-1:000000000000:dead"});
    sns.ok(
        "SetSubscriptionAttributes",
        json!({"SubscriptionArn": subs["Subscriptions"][0]["SubscriptionArn"], "AttributeName": "RedrivePolicy", "AttributeValue": dead.to_string()}),
    )
    .await;
    endpoint.down.store(true, Ordering::SeqCst);
    sns.h.session_token = Some("token-of-the-test".into());
    sns.h.access_key_id = "ASIAKEYOFTHETEST".into();
    sns.ok("Publish", json!({"TopicArn": topic, "Message": "waits"}))
        .await;
    endpoint.wait_for("Notification", 1).await;
    sns.stop().await;
    let file = std::fs::read(dir.path().join("sns").join("sns.redb"))
        .or_else(|_| std::fs::read(dir.path().join("sns.redb")))
        .unwrap();
    let holds = |text: &str| file.windows(text.len()).any(|b| b == text.as_bytes());
    assert!(holds(":dead"), "the dead letter is there");
    assert!(!holds("token-of-the-test"));
    assert!(!holds("ASIAKEYOFTHETEST"));
}

/// Before: a notification no attempt of which had ended was dropped when doze-cloud was off for more than an hour.
#[tokio::test]
async fn a_post_never_answered_is_made_however_late() {
    let dir = TempDir::new("sns-late");
    let endpoint = Endpoint::new().await;
    let sns = Run::start(dir.path()).await;
    let topic = sns.subscribed(&endpoint, &policy(3, 20)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    endpoint.hangs.store(true, Ordering::SeqCst);
    sns.ok("Publish", json!({"TopicArn": topic, "Message": "m"}))
        .await;
    endpoint.wait_for("Notification", 1).await;
    sns.stop().await;
    endpoint.hangs.store(false, Ordering::SeqCst);

    let now = doze_runtime::Clock::now_ms(&SystemClock);
    let monday = Arc::new(doze_runtime::ManualClock::at(now + 3 * 86_400_000));
    let sns = Run::start_at(dir.path(), monday).await;
    assert_eq!(endpoint.wait_for("Notification", 2).await.len(), 2);
    tokio::time::sleep(Duration::from_millis(300)).await;
    sns.stop().await;
    let sns = Run::start(dir.path()).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(endpoint.got("Notification").len(), 2, "delivered");
    sns.stop().await;
}

/// Before: its hour had been over since the publish, so one failure on Monday, when the endpoint was still starting, was the end of it.
#[tokio::test]
async fn a_post_never_tried_before_has_its_retries_when_it_is() {
    let dir = TempDir::new("sns-late-retries");
    let endpoint = Endpoint::new().await;
    let sns = Run::start(dir.path()).await;
    let topic = sns.subscribed(&endpoint, &policy(3, 1)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    endpoint.hangs.store(true, Ordering::SeqCst);
    sns.ok("Publish", json!({"TopicArn": topic, "Message": "m"}))
        .await;
    endpoint.wait_for("Notification", 1).await;
    sns.stop().await;
    endpoint.hangs.store(false, Ordering::SeqCst);

    let now = doze_runtime::Clock::now_ms(&SystemClock);
    let monday = Arc::new(doze_runtime::ManualClock::at(now + 3 * 86_400_000));
    endpoint.down.store(true, Ordering::SeqCst);
    let sns = Run::start_at(dir.path(), monday.clone()).await;
    assert_eq!(endpoint.wait_for("Notification", 2).await.len(), 2);
    tokio::time::sleep(Duration::from_millis(300)).await;
    sns.stop().await;
    // The hour is from Monday's first try for the next start too.
    endpoint.down.store(false, Ordering::SeqCst);
    monday.advance(60_000);
    let sns = Run::start_at(dir.path(), monday).await;
    assert_eq!(endpoint.wait_for("Notification", 3).await.len(), 3);
    sns.stop().await;
}
