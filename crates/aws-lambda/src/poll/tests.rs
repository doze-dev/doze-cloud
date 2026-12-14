//! What an idle mapping costs: the calls its poller makes while there is nothing to read.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use aws_schema::meta::ServiceMeta;
use aws_schema::tables::Tables;
use aws_wire::service::{BoxFuture, Call, Reply, Service};
use serde_json::json;

use crate::tests::{ACCOUNT, World};

/// SQS on the bus, counting the calls made to it.
struct Counting {
    sqs: Arc<aws_sqs::Sqs>,
    calls: AtomicUsize,
}

impl Service for Counting {
    fn meta(&self) -> &'static ServiceMeta {
        self.sqs.meta()
    }

    fn tables(&self) -> &'static Tables {
        self.sqs.tables()
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.sqs.call(call)
    }
}

/// An enabled mapping on an empty queue makes its first read and then waits: another queue's traffic, and reads of its own queue,
/// do not wake it (once each did, and the poller's own `GetQueueAttributes` woke it again: a core at 73% forever).
#[tokio::test]
async fn an_idle_mapping_on_an_empty_queue_makes_no_calls() {
    let w = World::new();
    let sqs = Arc::clone(&w.lambda.inner.sources.get().expect("connected").sqs);
    let counting = Arc::new(Counting {
        sqs,
        calls: AtomicUsize::new(0),
    });
    w.peers.register(counting.clone());
    w.create(
        "p",
        "python3.12",
        "index.handler",
        &[("index.py", b"", 0o644)],
    )
    .await;
    let made = |name: &'static str| w.peer("sqs", "CreateQueue", json!({"QueueName": name}));
    made("q").await;
    let other = made("other").await["QueueUrl"].as_str().unwrap().to_owned();
    let arn = format!("arn:aws:sqs:us-east-1:{ACCOUNT}:q");
    w.ok(
        "CreateEventSourceMapping",
        json!({"FunctionName": "p", "EventSourceArn": arn, "BatchSize": 10}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let settled = counting.calls.load(Ordering::Relaxed);
    // Traffic on another queue: sends, and reads of what it holds.
    for _ in 0..20 {
        w.peer(
            "sqs",
            "SendMessage",
            json!({"QueueUrl": other, "MessageBody": "x"}),
        )
        .await;
        w.peer(
            "sqs",
            "GetQueueAttributes",
            json!({"QueueUrl": other, "AttributeNames": ["All"]}),
        )
        .await;
    }
    let ours = 40;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let made = counting.calls.load(Ordering::Relaxed) - settled - ours;
    assert_eq!(
        made, 0,
        "the poller made {made} calls while its queue was empty"
    );
    assert!(settled < 20, "starting took {settled} calls");
    w.stop().await;
}

/// Whether a poller runs for mapping `uuid` of us-east-1.
fn polling(w: &World, uuid: &str) -> bool {
    w.lambda
        .inner
        .pollers
        .running
        .lock()
        .unwrap()
        .contains_key(&format!("us-east-1/{uuid}"))
}

/// A sync that read the mappings before one was deleted, and applies them after a sync that read them since, changes nothing:
/// it neither starts the deleted mapping's poller again nor marks the region as having mappings (a restart would resume them).
#[tokio::test]
async fn an_older_reading_of_the_mappings_never_undoes_a_newer_one() {
    let w = World::new();
    w.create(
        "p",
        "python3.12",
        "index.handler",
        &[("index.py", b"", 0o644)],
    )
    .await;
    w.peer("sqs", "CreateQueue", json!({"QueueName": "q"}))
        .await;
    let arn = format!("arn:aws:sqs:us-east-1:{ACCOUNT}:q");
    let made = w
        .ok(
            "CreateEventSourceMapping",
            json!({"FunctionName": "p", "EventSourceArn": arn}),
        )
        .await;
    let uuid = made["UUID"].as_str().unwrap().to_owned();
    let inner = &w.lambda.inner;
    super::sync(inner, "us-east-1").await;
    assert!(polling(&w, &uuid));
    let older = super::snapshot(inner, "us-east-1").await.unwrap();
    w.ok("DeleteEventSourceMapping", json!({"UUID": uuid}))
        .await;
    let newer = super::snapshot(inner, "us-east-1").await.unwrap();
    assert!(super::apply(inner, "us-east-1", newer).is_empty());
    assert!(!polling(&w, &uuid));
    let started = super::apply(inner, "us-east-1", older);
    assert!(
        started.is_empty(),
        "the deleted mapping's poller started again"
    );
    assert!(!polling(&w, &uuid));
    let marker = inner.region_dir("us-east-1").join(super::ARMED);
    assert!(!marker.exists(), "the region is marked as having mappings");
    w.stop().await;
}

/// A mapping's generation changes with any change of its settings, also two in one millisecond (`LastModified` is the same), and
/// not with what its last invocation did.
#[test]
fn a_change_in_the_same_millisecond_is_a_new_generation() {
    let at = |batch: u64, result: &str| json!({"UUID": "u", "LastModified": 1_797_000_000.123, "BatchSize": batch, "LastProcessingResult": result});
    assert_ne!(
        super::generation_of(&at(10, "OK")),
        super::generation_of(&at(5, "OK"))
    );
    assert_eq!(
        super::generation_of(&at(10, "OK")),
        super::generation_of(&at(10, "PROBLEM: the function failed"))
    );
}

/// A mapping kept without the account it was made for (one written before mappings kept it) is polled for the account the
/// server serves, never for a default account the person did not choose.
#[tokio::test]
async fn a_mapping_without_its_account_is_polled_for_the_configured_one() {
    let w = World::with_config(crate::Config {
        quiet: true,
        account: "111122223333".into(),
        ..crate::Config::default()
    });
    let reading = super::Snapshot {
        number: super::reading(),
        list: vec![
            json!({"UUID": "old", "EventSourceArn": "arn:aws:sqs:us-east-1:111122223333:q", "LastModified": 1.0}),
        ],
    };
    let runs = super::apply(&w.lambda.inner, "us-east-1", reading);
    let accounts: Vec<&str> = runs.iter().map(|r| r.caller.account_id.as_str()).collect();
    assert_eq!(accounts, ["111122223333"]);
    for r in &runs {
        r.stop.cancel();
    }
    w.stop().await;
}

/// SQS on the bus refusing every call with an error whose words, not its code, say something "does not exist".
struct Refusing(Arc<aws_sqs::Sqs>);

impl Service for Refusing {
    fn meta(&self) -> &'static ServiceMeta {
        self.0.meta()
    }

    fn tables(&self) -> &'static Tables {
        self.0.tables()
    }

    fn call(&self, _call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async {
            Err(aws_wire::ApiError::modeled(
                "AccessDenied",
                "The role arn:aws:iam::000000000000:role/gone does not exist.",
            ))
        })
    }
}

/// A queue is reported missing by SQS's code alone: a refusal that names a missing role is reported as itself.
#[tokio::test]
async fn a_refusal_that_mentions_something_missing_is_not_a_missing_queue() {
    let w = World::new();
    let sqs = Arc::clone(&w.lambda.inner.sources.get().expect("connected").sqs);
    w.create(
        "p",
        "python3.12",
        "index.handler",
        &[("index.py", b"", 0o644)],
    )
    .await;
    w.peers.register(Arc::new(Refusing(sqs)));
    let arn = format!("arn:aws:sqs:us-east-1:{ACCOUNT}:q");
    let refused = w
        .err(
            "CreateEventSourceMapping",
            json!({"FunctionName": "p", "EventSourceArn": arn}),
        )
        .await;
    assert!(
        !refused
            .message
            .contains("The specified queue does not exist"),
        "{}",
        refused.message
    );
    assert!(refused.message.contains("role/gone"), "{}", refused.message);
    w.stop().await;
}
