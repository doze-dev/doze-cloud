//! A caller that hangs up mid-invocation does not end it: as in AWS, the function runs to its end, and only then are its place in
//! the count of reserved concurrency and its process given back, the process warm for the next invocation.

use std::time::Duration;

use aws_core::base64;
use serde_json::json;

use super::{World, have};

const SLOW: &[u8] =
    b"import time\ndef handler(e, c):\n    time.sleep(e.get('s', 0))\n    return e\n";

#[tokio::test]
async fn an_invocation_whose_caller_hangs_up_runs_to_its_end() {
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
    // The caller gives up while the function sleeps: its future is dropped.
    let body = json!({"FunctionName": "f", "Payload": base64::encode(br#"{"s": 3}"#)});
    let gave_up = tokio::time::timeout(Duration::from_millis(1500), w.call("Invoke", body)).await;
    assert!(gave_up.is_err(), "the call was still running when dropped");
    // The function goes on: its place in the count is still taken, and its process still runs.
    assert_eq!(rt.concurrency("us-east-1/f").0, 1, "still running");
    assert_eq!(rt.alive("us-east-1/f"), 1);
    // When it ends, the count is given back and the process is kept warm, not ended.
    w.eventually("the invocation ended", || async {
        rt.concurrency("us-east-1/f").0 == 0
    })
    .await;
    assert_eq!(
        rt.alive("us-east-1/f"),
        1,
        "the process is kept for the next invocation"
    );
    let again = w.invoke("f", &json!({"n": 2})).await;
    assert_eq!(again["Payload"]["n"], 2, "{again}");
    assert_eq!(rt.alive("us-east-1/f"), 1, "the same process answered");
    w.stop().await;
}
