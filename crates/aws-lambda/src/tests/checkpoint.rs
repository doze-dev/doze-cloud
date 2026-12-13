//! A stream mapping's position only moves forward: a poller stopped while its batch was in flight (its mapping was updated, and a
//! new poller took over) never saves the position it reached, which the new poller has passed by then.

use std::time::Duration;

use aws_core::base64;
use serde_json::{Value, json};

use super::{World, have};
use crate::core::{Answer, Ask};

/// Prints each record; the first `slow` it ever sees takes three seconds.
const HANDLER: &[u8] = b"import base64, os, time\ndef handler(e, c):\n    flag = os.environ['FLAG']\n    for r in e['Records']:\n        d = base64.b64decode(r['kinesis']['data']).decode()\n        print('GOT', d)\n        if d == 'slow' and not os.path.exists(flag):\n            open(flag, 'w').close()\n            time.sleep(3)\n    return {}\n";

async fn position(w: &World, key: &str) -> Option<String> {
    match w
        .lambda
        .inner
        .ask("us-east-1", Ask::Position(key.to_owned()))
        .await
    {
        Ok(Answer::Value(Some(Value::String(s)))) => Some(s),
        _ => None,
    }
}

async fn put(w: &World, data: &str) {
    w.peer(
        "kinesis",
        "PutRecord",
        json!({"StreamName": "s", "PartitionKey": "k", "Data": base64::encode(data.as_bytes())}),
    )
    .await;
}

#[tokio::test]
async fn a_poller_stopped_mid_batch_does_not_move_the_position_back() {
    if !have("python3") {
        return;
    }
    let w = World::new();
    let flag = w.dir().join("slow-seen");
    w.create(
        "p",
        "python3.12",
        "index.handler",
        &[("index.py", HANDLER, 0o644)],
    )
    .await;
    w.ok(
        "UpdateFunctionConfiguration",
        json!({"FunctionName": "p", "Environment": {"Variables": {"FLAG": flag.display().to_string()}}}),
    )
    .await;
    w.peer(
        "kinesis",
        "CreateStream",
        json!({"StreamName": "s", "ShardCount": 1}),
    )
    .await;
    let described = w
        .peer(
            "kinesis",
            "DescribeStreamSummary",
            json!({"StreamName": "s"}),
        )
        .await;
    let arn = described["StreamDescriptionSummary"]["StreamARN"]
        .as_str()
        .unwrap()
        .to_owned();
    put(&w, "slow").await;
    let made = w
        .ok(
            "CreateEventSourceMapping",
            json!({"FunctionName": "p", "EventSourceArn": arn, "StartingPosition": "TRIM_HORIZON", "BatchSize": 1}),
        )
        .await;
    let uuid = made["UUID"].as_str().unwrap().to_owned();
    // The first poller's batch is in flight: the function sleeps on `slow`.
    w.eventually("the slow batch started", || async { flag.exists() })
        .await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    // The mapping changes: its poller is replaced, and the new one reads `slow` again (quickly now) and `fast` after it.
    w.ok(
        "UpdateEventSourceMapping",
        json!({"UUID": uuid, "BatchSize": 2}),
    )
    .await;
    put(&w, "fast").await;
    let key = format!("{uuid}/shardId-000000000000");
    let mut reached = None;
    for _ in 0..200 {
        let seen = super::sources::logged(&w, "p", "GOT").await;
        if seen.iter().any(|l| l.ends_with("fast")) {
            reached = position(&w, &key).await;
            if reached.is_some() {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let reached = reached.expect("the new poller saved its position past `fast`");
    // The first poller's invocation ends now; it must not save the position of `slow`, behind where the new one is.
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert_eq!(position(&w, &key).await, Some(reached));
    w.stop().await;
}
