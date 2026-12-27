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

/// A mapping that starts at `LATEST` saves where that was as soon as it is made, and reads on after a quiet spell longer than an
/// iterator lives: the record that ends the quiet is delivered by itself, without waiting for a second one.
#[tokio::test]
async fn a_latest_mapping_saves_its_start_and_delivers_the_first_record_after_a_quiet_spell() {
    if !have("python3") {
        return;
    }
    let now_ms = i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let clock = std::sync::Arc::new(doze_runtime::ManualClock::at(now_ms));
    let w = World::with_sources_clock(clock.clone());
    w.create(
        "p",
        "python3.12",
        "index.handler",
        &[("index.py", super::sources::PRINTER, 0o644)],
    )
    .await;
    w.peer(
        "kinesis",
        "CreateStream",
        json!({"StreamName": "s", "ShardCount": 1}),
    )
    .await;
    put(&w, "before the mapping").await;
    let arn = w
        .peer(
            "kinesis",
            "DescribeStreamSummary",
            json!({"StreamName": "s"}),
        )
        .await["StreamDescriptionSummary"]["StreamARN"]
        .as_str()
        .unwrap()
        .to_owned();
    let made = w
        .ok("CreateEventSourceMapping", json!({"FunctionName": "p", "EventSourceArn": arn, "StartingPosition": "LATEST", "BatchSize": 10}))
        .await;
    let key = format!("{}/shardId-000000000000", made["UUID"].as_str().unwrap());
    assert!(
        position(&w, &key).await.is_some(),
        "where LATEST was is saved when the mapping is made, before any batch"
    );
    // Longer than an iterator is good for, with nothing put.
    tokio::time::sleep(Duration::from_millis(500)).await;
    clock.advance(6 * 60 * 1000);
    put(&w, "after the quiet").await;
    w.eventually("the record that ended the quiet", || async {
        !super::sources::logged(&w, "p", "aws:kinesis")
            .await
            .is_empty()
    })
    .await;
    assert_eq!(
        super::sources::logged(&w, "p", "aws:kinesis").await,
        ["GOT aws:kinesis after the quiet"]
    );
    w.stop().await;
}

/// While Lambda's file cannot be opened a poller does not know where it was: it waits, and does not take that for "no position", which
/// for a `LATEST` mapping would skip every record since.
#[tokio::test]
async fn a_position_that_cannot_be_read_is_waited_for() {
    let w = World::new();
    let dir = w.dir().join("lambda").join("regions").join("eu-west-1");
    std::fs::create_dir_all(&dir).unwrap();
    let mut core =
        crate::core::Core::open_in(&dir, std::sync::Arc::new(doze_runtime::SystemClock), None)
            .unwrap();
    core.checkpoints
        .insert("m/shard".to_owned(), "42".to_owned());
    core.flush().unwrap().unwrap().await.unwrap();
    core.db.take().unwrap().close();
    let (file, aside) = (dir.join("lambda.redb"), dir.join("aside"));
    std::fs::rename(&file, &aside).unwrap();
    std::fs::write(&file, b"not a database").unwrap();
    let run = crate::poll::Run {
        inner: std::sync::Arc::clone(&w.lambda.inner),
        region: "eu-west-1".to_owned(),
        uuid: "m".to_owned(),
        cfg: json!({}),
        caller: World::caller(),
        stop: w.tasks.stopping(),
        seed: std::collections::HashMap::new(),
        filters: std::sync::Arc::from([]),
    };
    let asked = tokio::spawn(async move { run.position("shard").await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!asked.is_finished(), "it answered without having read it");
    std::fs::remove_file(&file).unwrap();
    std::fs::rename(&aside, &file).unwrap();
    let got = tokio::time::timeout(Duration::from_secs(20), asked)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.flatten().as_deref(), Some("42"));
    w.stop().await;
}
