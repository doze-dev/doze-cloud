//! An asynchronous invocation's retries run the function as it is at each attempt, not as it was when the event was accepted: new
//! code runs, and a function deleted meanwhile is not run again.

use aws_core::base64;
use serde_json::{Value, json};

use super::behaviour::function_with_role;
use super::sources::logged;
use super::{ACCOUNT, World, have};

const FAILS: &[u8] =
    b"def handler(event, context):\n    print('ATTEMPT')\n    raise RuntimeError('no')\n";
const WORKS: &[u8] =
    b"def handler(event, context):\n    print('ATTEMPT')\n    return {'ok': event}\n";

/// A queue `results` for the destinations; its URL.
async fn results(w: &World) -> String {
    w.peer("sqs", "CreateQueue", json!({"QueueName": "results"}))
        .await["QueueUrl"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The `condition` of each destination record waiting in the queue.
async fn conditions(w: &World, url: &str) -> Vec<String> {
    let got = w
        .peer(
            "sqs",
            "ReceiveMessage",
            json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
        )
        .await;
    got["Messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let doc: Value = serde_json::from_str(m["Body"].as_str().unwrap()).unwrap();
            doc["requestContext"]["condition"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// `f` fails, retried twice, its result sent to `results`; one event accepted, and its first attempt made.
async fn failing_event(w: &World) -> String {
    let role = format!("arn:aws:iam::{ACCOUNT}:role/r");
    function_with_role(w, "f", &role, FAILS).await.unwrap();
    let url = results(w).await;
    let queue = format!("arn:aws:sqs:us-east-1:{ACCOUNT}:results");
    w.ok(
        "PutFunctionEventInvokeConfig",
        json!({"FunctionName": "f", "MaximumRetryAttempts": 2,
            "DestinationConfig": {"OnFailure": {"Destination": queue}, "OnSuccess": {"Destination": queue}}}),
    )
    .await;
    let accepted = w
        .ok(
            "Invoke",
            json!({"FunctionName": "f", "InvocationType": "Event", "Payload": base64::encode(br#"{"n":1}"#)}),
        )
        .await;
    assert_eq!(accepted["StatusCode"], 202);
    w.eventually("the first attempt", || async {
        !logged(w, "f", "ATTEMPT").await.is_empty()
    })
    .await;
    url
}

#[tokio::test]
async fn a_retry_runs_the_code_the_function_has_now() {
    if !have("python3") {
        return;
    }
    let w = World::new();
    let url = failing_event(&w).await;
    // Fixed before the retry (a second away): the retry runs the fix and succeeds.
    let zip = crate::zipread::build(&[("index.py", WORKS, 0o644)]);
    w.ok(
        "UpdateFunctionCode",
        json!({"FunctionName": "f", "ZipFile": base64::encode(&zip)}),
    )
    .await;
    let seen = std::sync::Mutex::new(Vec::new());
    w.eventually("the event's result", || async {
        let got = conditions(&w, &url).await;
        seen.lock().unwrap().extend(got);
        !seen.lock().unwrap().is_empty()
    })
    .await;
    assert_eq!(*seen.lock().unwrap(), ["Success"]);
    w.stop().await;
}

#[tokio::test]
async fn a_function_deleted_before_its_retry_is_not_run_again() {
    if !have("python3") {
        return;
    }
    let w = World::new();
    let url = failing_event(&w).await;
    w.ok("DeleteFunction", json!({"FunctionName": "f"})).await;
    // Both retries would have come within three seconds.
    tokio::time::sleep(std::time::Duration::from_millis(4000)).await;
    assert_eq!(
        logged(&w, "f", "ATTEMPT").await.len(),
        1,
        "only the attempt before the deletion ran"
    );
    // Its invoke configuration went with it: there is nowhere to send a record.
    assert_eq!(conditions(&w, &url).await, Vec::<String>::new());
    w.stop().await;
}
