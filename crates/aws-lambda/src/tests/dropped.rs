//! What an invocation holds is given back however it ends: a caller that goes away mid-invocation (its future dropped) leaves no
//! count of reserved concurrency taken and no process claimed.

use std::time::Duration;

use aws_core::base64;
use serde_json::json;

use super::{World, have};

const SLOW: &[u8] =
    b"import time\ndef handler(e, c):\n    time.sleep(e.get('s', 0))\n    return e\n";

#[tokio::test]
async fn a_dropped_invocation_gives_back_its_concurrency_and_its_process() {
    if !have("python3") {
        return;
    }
    let w = World::new();
    w.create(
        "f",
        "python3.12",
        "index.handler",
        &[("index.py", SLOW, 0o644)],
    )
    .await;
    w.ok(
        "PutFunctionConcurrency",
        json!({"FunctionName": "f", "ReservedConcurrentExecutions": 1}),
    )
    .await;
    let rt = &w.lambda.inner.rt;
    // The caller gives up while the function sleeps: the invocation's future is dropped.
    let body = json!({"FunctionName": "f", "Payload": base64::encode(br#"{"s": 5}"#)});
    let gave_up = tokio::time::timeout(Duration::from_millis(1500), w.call("Invoke", body)).await;
    assert!(gave_up.is_err(), "the call was still running when dropped");
    assert_eq!(
        rt.concurrency("us-east-1/f").0,
        0,
        "the count is given back"
    );
    // The one reserved place is free: the next invocation runs, and is not throttled.
    let again = w.invoke("f", &json!({"n": 2})).await;
    assert_eq!(again["Payload"]["n"], 2, "{again}");
    assert_eq!(rt.concurrency("us-east-1/f").0, 0);
    // No process is left claimed by the dropped invocation: one runs at most, and it is not the abandoned one.
    w.eventually("the abandoned process ended", || async {
        rt.alive("us-east-1/f") <= 1
    })
    .await;
    w.stop().await;
}
