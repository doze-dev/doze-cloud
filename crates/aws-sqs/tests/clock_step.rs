//! A clock set years ahead takes no message until it has held for an hour ([`aws_core::expiry`]). A file of its own: the watch is the
//! whole process's.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use aws_sqs::Sqs;
use aws_testkit::{Harness, TempDir};
use aws_wire::service::Service;
use doze_runtime::{Clock, Ctx, ManualClock, Tasks};
use serde_json::{Value, json};

const HOUR: i64 = 3_600_000;
const YEAR: i64 = 365 * 24 * HOUR;

static TICKS: AtomicI64 = AtomicI64::new(0);

#[tokio::test]
async fn a_clock_set_years_ahead_takes_no_message_until_it_has_held() {
    let dir = TempDir::new("sqs-clock-step");
    let clock = Arc::new(ManualClock::at(1_700_000_000_000));
    let go = |ms: i64| {
        clock.advance(ms);
        TICKS.fetch_add(ms, Ordering::SeqCst);
    };
    aws_core::expiry::watch(
        None,
        clock.now_ms(),
        || TICKS.load(Ordering::SeqCst),
        Arc::new(|_| {}),
    );
    let ctx = Arc::new(Ctx {
        dir: dir.path().to_path_buf(),
        idle: Duration::from_secs(300),
        tasks: Tasks::new(),
        clock: Arc::clone(&clock) as Arc<dyn Clock>,
        ext: None,
    });
    // The harness reads and writes the wire forms; the calls go to one server.
    let (h, sqs) = (Harness::new(Sqs::new(Arc::clone(&ctx))), Sqs::new(ctx));
    let ok = async |op: &str, request: Value| {
        let ix = h.op(op);
        let out = sqs.call(h.call(ix, &request).unwrap()).await.unwrap();
        h.json(ix, &out)
    };
    let url = ok("CreateQueue", json!({"QueueName": "q"})).await["QueueUrl"].clone();
    ok(
        "SendMessage",
        json!({"QueueUrl": url, "MessageBody": "kept"}),
    )
    .await;
    let seen = async || {
        let got = ok(
            "ReceiveMessage",
            json!({"QueueUrl": url, "VisibilityTimeout": 0}),
        )
        .await;
        got["Messages"].as_array().map_or(0, Vec::len)
    };

    clock.advance(YEAR);
    assert_eq!(seen().await, 1);
    let count: Value = ok(
        "GetQueueAttributes",
        json!({"QueueUrl": url, "AttributeNames": ["ApproximateNumberOfMessages"]}),
    )
    .await;
    assert_eq!(count["Attributes"]["ApproximateNumberOfMessages"], "1");
    // Set right again: nothing was lost.
    clock.advance(-YEAR);
    go(1000);
    assert_eq!(seen().await, 1);
    // Ahead once more, and it holds: it is the time.
    clock.advance(YEAR);
    assert_eq!(seen().await, 1);
    go(HOUR);
    assert_eq!(seen().await, 0);
}
