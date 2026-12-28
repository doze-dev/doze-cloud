//! An asynchronous invocation answered `202` is on disk, and a server that was killed before it ran, or between two attempts, runs it
//! when it starts again, its attempts and its age counted on.

use std::path::Path;
use std::sync::Arc;

use aws_core::base64;
use doze_runtime::{ManualClock, SystemClock};
use serde_json::json;

use super::sources::logged;
use super::{World, have};
use crate::core::Core;

const FAILS: &[u8] =
    b"def handler(event, context):\n    print('ATTEMPT')\n    raise RuntimeError('no')\n";
const WORKS: &[u8] = b"def handler(event, context):\n    print('RAN', event['n'])\n    return 1\n";

/// What the disk holds now, in the directory of a World made after a kill of `w`.
fn after_a_kill(w: &World, clock: Arc<dyn doze_runtime::Clock>) -> World {
    let config = crate::Config {
        quiet: true,
        ..crate::Config::default()
    };
    let next = World::with_clock(config, clock);
    copy(&w.dir().join("lambda"), &next.dir().join("lambda"));
    next
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let into = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &into);
        } else {
            std::fs::copy(entry.path(), &into).unwrap();
        }
    }
}

async fn invoke(w: &World, n: u32) {
    let payload = base64::encode(json!({ "n": n }).to_string().as_bytes());
    let accepted = w
        .ok(
            "Invoke",
            json!({"FunctionName": "f", "InvocationType": "Event", "Payload": payload}),
        )
        .await;
    assert_eq!(accepted["StatusCode"], 202);
}

/// How many events the file in `dir` still holds (copied while it may be written: a torn copy says nothing yet).
fn waiting(dir: &Path) -> usize {
    let copied = aws_testkit::TempDir::new("lambda-peek");
    std::fs::copy(dir.join("lambda.redb"), copied.path().join("lambda.redb")).unwrap();
    let Ok(mut core) = Core::open_in(copied.path(), Arc::new(SystemClock), None) else {
        return usize::MAX;
    };
    let n = core.events.len();
    core.db.take().unwrap().close();
    n
}

#[tokio::test]
async fn an_accepted_event_runs_after_a_kill() {
    if !have("python3") {
        return;
    }
    let w = World::new();
    w.create(
        "f",
        "python3.12",
        "index.handler",
        &[("index.py", WORKS, 0o644)],
    )
    .await;
    // The disk as it is when the 202 has been answered (its process, launched meanwhile, is this World's and not the next one's).
    invoke(&w, 7).await;
    let next = after_a_kill(&w, Arc::new(SystemClock));
    w.stop().await;
    next.lambda.resume().await;
    next.eventually("the event ran after the start", || async {
        logged(&next, "f", "RAN 7").await.len() == 1
    })
    .await;
    let dir = next.dir().join("lambda");
    next.eventually("the event is over", || async { waiting(&dir) == 0 })
        .await;
    next.stop().await;
}

#[tokio::test]
async fn the_attempts_made_before_a_kill_count_after_it() {
    if !have("python3") {
        return;
    }
    let w = World::new();
    w.create(
        "f",
        "python3.12",
        "index.handler",
        &[("index.py", FAILS, 0o644)],
    )
    .await;
    invoke(&w, 1).await;
    w.eventually("the second attempt", || async {
        logged(&w, "f", "ATTEMPT").await.len() == 2
    })
    .await;
    // The wait after it is two seconds: the attempt is noted, the third is not made.
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    let next = after_a_kill(&w, Arc::new(SystemClock));
    w.stop().await;
    next.lambda.resume().await;
    let dir = next.dir().join("lambda");
    next.eventually("the event is over", || async { waiting(&dir) == 0 })
        .await;
    assert_eq!(logged(&next, "f", "ATTEMPT").await.len(), 1, "the third");
    next.stop().await;
}

#[tokio::test]
async fn an_event_older_than_six_hours_is_not_run_and_goes_to_the_dead_letter_queue() {
    let now = doze_runtime::Clock::now_ms(&SystemClock);
    let w = World::new();
    w.create(
        "f",
        "python3.12",
        "index.handler",
        &[("index.py", WORKS, 0o644)],
    )
    .await;
    let queue = format!("arn:aws:sqs:us-east-1:{}:dead", super::ACCOUNT);
    w.ok(
        "UpdateFunctionConfiguration",
        json!({"FunctionName": "f", "DeadLetterConfig": {"TargetArn": queue}}),
    )
    .await;
    invoke(&w, 3).await;
    let next = after_a_kill(&w, Arc::new(ManualClock::at(now + 7 * 3_600_000)));
    w.stop().await;
    let made = next
        .peer("sqs", "CreateQueue", json!({"QueueName": "dead"}))
        .await;
    next.lambda.resume().await;
    next.eventually("the dead letter", || async {
        let got = next
            .peer(
                "sqs",
                "ReceiveMessage",
                json!({"QueueUrl": made["QueueUrl"], "MaxNumberOfMessages": 1}),
            )
            .await;
        got["Messages"][0]["Body"] == r#"{"n":3}"#
    })
    .await;
    assert_eq!(logged(&next, "f", "RAN").await.len(), 0);
    next.stop().await;
}

/// The server takes calls before `resume` has read what an earlier run left. Before: `resume` queued every row there was, the ones this
/// process had just accepted too, and those ran twice.
#[tokio::test]
async fn an_event_accepted_before_the_start_has_resumed_runs_once() {
    if !have("python3") {
        return;
    }
    const SLOW: &[u8] = b"import time\ndef handler(event, context):\n    print('RAN', event['n'])\n    time.sleep(1)\n    return 1\n";
    let w = World::new();
    w.create(
        "f",
        "python3.12",
        "index.handler",
        &[("index.py", SLOW, 0o644)],
    )
    .await;
    invoke(&w, 9).await;
    w.lambda.resume().await;
    let dir = w.dir().join("lambda");
    w.eventually("the event is over", || async { waiting(&dir) == 0 })
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    assert_eq!(logged(&w, "f", "RAN 9").await.len(), 1);
    w.stop().await;
}

/// What was signed with a session is not kept with it. Before: the event's row held the session token in plain.
#[tokio::test]
async fn an_event_is_kept_without_the_credentials_it_was_invoked_with() {
    if !have("python3") {
        return;
    }
    let w = World::new();
    let handler = [("index.py", FAILS, 0o644)];
    w.create("f", "python3.12", "index.handler", &handler).await;
    let ask =
        json!({"FunctionName": "f", "InvocationType": "Event", "Payload": base64::encode(b"{}")});
    let call = w.h.call(w.h.op("Invoke"), &ask).unwrap();
    let call = aws_wire::service::Call {
        caller: aws_wire::service::Caller {
            access_key_id: "ASIAKEYOFTHETEST".into(),
            session_token: Some("token-of-the-test".into()),
            ..World::caller()
        },
        ..call
    };
    let rest = aws_wire::service::Service::rest(&w.lambda).unwrap();
    rest.call_rest(call, None).await.unwrap();
    assert_eq!(waiting(&w.dir().join("lambda")), 1);
    let file = std::fs::read(w.dir().join("lambda").join("lambda.redb")).unwrap();
    for secret in ["token-of-the-test", "ASIAKEYOFTHETEST"] {
        let kept = file.windows(secret.len()).any(|b| b == secret.as_bytes());
        assert!(!kept, "{secret} is on disk");
    }
    w.stop().await;
}

/// A burst for a function that may run one at a time. Before: each event refused for want of the one place slept by itself, for longer
/// each time, while the place was free: 8 of 40 had run after 75 seconds.
#[tokio::test]
async fn a_burst_for_a_reserve_of_one_runs_one_after_the_other() {
    const SHORT: &[u8] = b"import time\ndef handler(event, context):\n    print('RAN', event['n'])\n    time.sleep(0.2)\n    return 1\n";
    if !have("python3") {
        return;
    }
    let w = World::new();
    let handler = [("index.py", SHORT, 0o644)];
    w.create("f", "python3.12", "index.handler", &handler).await;
    w.ok(
        "PutFunctionConcurrency",
        json!({"FunctionName": "f", "ReservedConcurrentExecutions": 1}),
    )
    .await;
    let begin = std::time::Instant::now();
    for n in 0..40 {
        invoke(&w, n).await;
    }
    w.eventually("every event ran", || async {
        logged(&w, "f", "RAN").await.len() == 40
    })
    .await;
    // Eight seconds of work; the rest is for a busy machine.
    let took = begin.elapsed();
    assert!(took < std::time::Duration::from_secs(16), "{took:?}");
    w.stop().await;
}

/// The reserve is the function's, whichever version its events are for, and they take turns.
#[tokio::test]
async fn a_reserve_of_one_is_shared_by_the_events_of_two_versions() {
    const SHORT: &[u8] = b"import time\ndef handler(event, context):\n    print('RAN', event['n'], context.function_version)\n    time.sleep(0.2)\n    return 1\n";
    if !have("python3") {
        return;
    }
    let w = World::new();
    let handler = [("index.py", SHORT, 0o644)];
    w.create("f", "python3.12", "index.handler", &handler).await;
    w.ok("PublishVersion", json!({"FunctionName": "f"})).await;
    w.ok(
        "PutFunctionConcurrency",
        json!({"FunctionName": "f", "ReservedConcurrentExecutions": 1}),
    )
    .await;
    let begin = std::time::Instant::now();
    for n in 0..40 {
        let payload = base64::encode(json!({ "n": n }).to_string().as_bytes());
        // Version 1's all come after the other's.
        let qualifier = if n < 20 { "$LATEST" } else { "1" };
        w.ok("Invoke", json!({"FunctionName": "f", "Qualifier": qualifier, "InvocationType": "Event", "Payload": payload})).await;
    }
    w.eventually("every event ran", || async {
        logged(&w, "f", "RAN").await.len() == 40
    })
    .await;
    // Eight seconds of work; the rest is for a busy machine.
    let took = begin.elapsed();
    assert!(took < std::time::Duration::from_secs(16), "{took:?}");
    let ran = logged(&w, "f", "RAN").await;
    let half = ran.iter().take(20).filter(|l| l.contains("$LATEST"));
    let half = half.count();
    assert!((7..=15).contains(&half), "they take turns: {ran:?}");
    w.stop().await;
}

/// A call that waits for its answer has the only place: the event that found none runs when the call ends, and does not sit its wait out.
#[tokio::test]
async fn an_event_runs_when_a_call_gives_its_place_back() {
    const SLOW: &[u8] = b"import time\ndef handler(event, context):\n    print('RAN', event['n'])\n    time.sleep(8 if event['n'] == 0 else 0)\n    return 1\n";
    if !have("python3") {
        return;
    }
    let w = World::new();
    let handler = [("index.py", SLOW, 0o644)];
    w.create("f", "python3.12", "index.handler", &handler).await;
    w.ok(
        "UpdateFunctionConfiguration",
        json!({"FunctionName": "f", "Timeout": 20}),
    )
    .await;
    w.ok(
        "PutFunctionConcurrency",
        json!({"FunctionName": "f", "ReservedConcurrentExecutions": 1}),
    )
    .await;
    let n = json!({"n": 0});
    let call = w.invoke("f", &n);
    let event = async {
        // Tried at 0.5, 1.5, 3.5 and 7.5 seconds: by its wait alone it would be tried next at 15.5.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        invoke(&w, 1).await;
    };
    tokio::join!(call, event);
    let begin = std::time::Instant::now();
    w.eventually("the event ran", || async {
        logged(&w, "f", "RAN 1").await.len() == 1
    })
    .await;
    let took = begin.elapsed();
    assert!(took < std::time::Duration::from_secs(3), "{took:?}");
    w.stop().await;
}
