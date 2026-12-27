//! A clock set a year ahead for a moment takes nothing out of a table's recovery log. Alone in its process: the watch is the whole
//! process's.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::Arc;
use std::time::Duration;

use aws_dynamodb::Dynamodb;
use aws_testkit::{Harness, TempDir};
use aws_wire::service::Service;
use doze_runtime::{Clock, Ctx, ManualClock, Tasks};
use serde_json::{Value, json};

const NOW: i64 = 1_800_000_000_000;
const HOUR: i64 = 3_600_000;

#[tokio::test]
async fn a_clock_set_ahead_leaves_the_recovery_log() {
    let dir = TempDir::new("dynamodb-clock-step");
    let clock = Arc::new(ManualClock::at(NOW));
    aws_core::expiry::watch(None, NOW, || 0, Arc::new(|_| {}));
    let ctx = Arc::new(Ctx {
        dir: dir.path().to_path_buf(),
        idle: Duration::from_secs(300),
        tasks: Tasks::new(),
        clock: Arc::clone(&clock) as Arc<dyn Clock>,
        ext: None,
    });
    // The harness reads and writes the wire forms; the calls go to one server.
    let (h, db) = (
        Harness::new(Dynamodb::new(Arc::clone(&ctx))),
        Dynamodb::new(ctx),
    );
    let ok = async |op: &str, request: Value| {
        let ix = h.op(op);
        let out = db.call(h.call(ix, &request).unwrap()).await;
        h.json(ix, &out.unwrap())
    };
    let put = async |v: &str| {
        let item = json!({"id": {"S": "a"}, "v": {"S": v}});
        ok("PutItem", json!({"TableName": "tab", "Item": item})).await;
    };
    ok(
        "CreateTable",
        json!({"TableName": "tab", "BillingMode": "PAY_PER_REQUEST",
            "AttributeDefinitions": [{"AttributeName": "id", "AttributeType": "S"}],
            "KeySchema": [{"AttributeName": "id", "KeyType": "HASH"}]}),
    )
    .await;
    ok(
        "UpdateContinuousBackups",
        json!({"TableName": "tab", "PointInTimeRecoverySpecification": {"PointInTimeRecoveryEnabled": true}}),
    )
    .await;
    clock.advance(HOUR);
    put("first").await;
    clock.advance(HOUR);
    put("second").await;

    clock.set(NOW + 400 * 24 * HOUR);
    put("under the wrong clock").await;
    clock.set(NOW + 3 * HOUR);

    let then = (NOW + HOUR + HOUR / 2) / 1000;
    ok(
        "RestoreTableToPointInTime",
        json!({"SourceTableName": "tab", "TargetTableName": "then", "RestoreDateTime": then}),
    )
    .await;
    let read = json!({"TableName": "then", "Key": {"id": {"S": "a"}}});
    let got = ok("GetItem", read).await;
    assert_eq!(got["Item"]["v"]["S"], "first", "{got}");
}
