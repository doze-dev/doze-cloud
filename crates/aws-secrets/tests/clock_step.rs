//! A clock set ahead makes no version of a secret old, with the clock watched as the program has it: after a jump of three days
//! nothing is removed yet. Alone in its process: the watch is the whole process's.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::sync::Arc;
use std::time::Duration;

use aws_secrets::Secrets;
use aws_testkit::{Harness, TempDir};
use aws_wire::service::Service;
use doze_runtime::{Clock, Ctx, ManualClock, Tasks};
use serde_json::json;

const FRIDAY: i64 = 1_800_000_000_000;

#[tokio::test]
async fn a_clock_set_ahead_takes_no_version_of_a_secret() {
    let dir = TempDir::new("secrets-clock-step");
    let clock = Arc::new(ManualClock::at(FRIDAY));
    aws_core::expiry::watch(None, FRIDAY, || 0, Arc::new(|_| {}));
    let peers = aws_peers::Peers::new();
    let ctx = |name: &str| {
        Arc::new(Ctx {
            dir: dir.path().join(name),
            idle: Duration::from_secs(300),
            tasks: Tasks::new(),
            clock: Arc::clone(&clock) as Arc<dyn Clock>,
            ext: Some(peers.clone()),
        })
    };
    peers.register(Arc::new(aws_kms::Kms::new(ctx("kms"))));
    // The harness writes the wire forms; the calls go to one server.
    let (h, secrets) = (
        Harness::new(Secrets::new(ctx("harness"))),
        Secrets::new(ctx("secrets")),
    );
    let run = async |op: &str, request| secrets.call(h.call(h.op(op), &request).unwrap()).await;
    let put = json!({"SecretId": "s", "SecretString": "next"});
    let made = json!({"Name": "s", "SecretString": "first"});
    let out = run("CreateSecret", made).await.unwrap();
    let first = h.json(h.op("CreateSecret"), &out)["VersionId"].clone();
    for _ in 0..120 {
        run("PutSecretValue", put.clone()).await.unwrap();
    }
    clock.advance(3 * 86_400_000);
    run("PutSecretValue", put).await.unwrap();
    // Past a hundred, the oldest would go first.
    let op = h.op("GetSecretValue");
    let first = json!({"SecretId": "s", "VersionId": first});
    let out = secrets.call(h.call(op, &first).unwrap()).await.unwrap();
    assert_eq!(h.json(op, &out)["SecretString"], "first");
}
