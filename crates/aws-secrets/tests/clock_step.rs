//! A secret that was full on Friday takes a value on Monday, with the clock watched as the program has it: a weekend looks like a clock
//! set ahead, so nothing is removed yet, but there is room. Alone in its process: the watch is the whole process's.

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
async fn a_secret_full_on_friday_takes_a_value_on_monday() {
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
    run("CreateSecret", json!({"Name": "s", "SecretString": "0"}))
        .await
        .unwrap();
    let mut taken = 1;
    while run(
        "PutSecretValue",
        json!({"SecretId": "s", "SecretString": "next"}),
    )
    .await
    .is_ok()
    {
        taken += 1;
        assert!(taken <= 100, "no limit");
    }
    assert_eq!(taken, 100);

    clock.advance(3 * 86_400_000);
    let monday = json!({"SecretId": "s", "SecretString": "monday"});
    run("PutSecretValue", monday).await.unwrap();
}
