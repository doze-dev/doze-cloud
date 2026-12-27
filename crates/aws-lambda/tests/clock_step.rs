//! A clock set a year ahead removes no durable execution that has ended until it has held. Alone in its process: the watch is the whole
//! process's.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod run_support;

use std::sync::Arc;
use std::time::Duration;

use aws_testkit::{TempDir, have};
use doze_runtime::ManualClock;
use run_support::{ACCOUNT, Run};
use serde_json::json;

const NOW: i64 = 1_800_000_000_000;

/// `index.py` whose handler ends a durable execution at once, zipped.
const ENDS: &str = "UEsDBAoAAAAAAGkcnF1fWGrtTwAAAE8AAAAIAAAAaW5kZXgucHlkZWYgaGFuZGxlcihldmVudCwgY29udGV4dCk6CiAgICByZXR1cm4geyJTdGF0dXMiOiAiU1VDQ0VFREVEIiwgIlJlc3VsdCI6ICIxIn0KUEsBAh4DCgAAAAAAaRycXV9Yau1PAAAATwAAAAgAAAAAAAAAAAAAAKSBAAAAAGluZGV4LnB5UEsFBgAAAAABAAEANgAAAHUAAAAAAA==";

#[tokio::test]
async fn a_clock_set_ahead_removes_no_ended_execution() {
    if !have("python3") {
        return;
    }
    let dir = TempDir::new("lambda-clock-step");
    let clock = Arc::new(ManualClock::at(NOW));
    aws_core::expiry::watch(None, NOW, || 0, Arc::new(|_| {}));
    let run = Run::start(dir.path(), &clock);
    run.ok(
        "CreateFunction",
        json!({"FunctionName": "d", "Runtime": "python3.12", "Handler": "index.handler", "Timeout": 10,
            "Role": format!("arn:aws:iam::{ACCOUNT}:role/r"), "Code": {"ZipFile": ENDS},
            "DurableConfig": {"ExecutionTimeout": 60, "RetentionPeriodInDays": 1}}),
    )
    .await;
    let started = run
        .ok(
            "Invoke",
            json!({"FunctionName": "d:$LATEST", "InvocationType": "Event"}),
        )
        .await;
    let which = json!({"DurableExecutionArn": started["DurableExecutionArn"]});
    let mut status = json!(null);
    for _ in 0..100 {
        status = run.ok("GetDurableExecution", which.clone()).await["Status"].clone();
        if status == "SUCCEEDED" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(status, "SUCCEEDED");
    run.tasks.shutdown().await;

    clock.advance(400 * 86_400_000);
    let run = Run::start(dir.path(), &clock);
    run.lambda.resume().await;
    clock.set(NOW);
    let kept = run.ok("GetDurableExecution", which).await;
    assert_eq!(kept["Status"], "SUCCEEDED");
    run.tasks.shutdown().await;
}
