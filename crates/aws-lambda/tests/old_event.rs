//! An event left on Friday is not run on Monday, with the clock watched as the program has it: a weekend looks like a clock set ahead, and
//! for removing data that one is not believed at first, while an event's age is the plain clock's. Alone in its process: the watch is
//! the whole process's.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use aws_core::base64;
use aws_lambda::{Config, Lambda};
use aws_peers::Peers;
use aws_testkit::{Harness, TempDir, have};
use aws_wire::service::{Caller, Service};
use doze_runtime::{Clock, Ctx, ManualClock, Tasks};
use serde_json::{Value, json};

const ACCOUNT: &str = "111122223333";
const FRIDAY: i64 = 1_800_000_000_000;

/// `index.py` whose handler sleeps 30 seconds, zipped.
const SLOW: &str = "UEsDBAoAAAAAABQcnF1oT9nIPAAAADwAAAAIAAAAaW5kZXgucHlpbXBvcnQgdGltZQpkZWYgaGFuZGxlcihldmVudCwgY29udGV4dCk6CiAgICB0aW1lLnNsZWVwKDMwKQpQSwECHgMKAAAAAAAUHJxdaE/ZyDwAAAA8AAAACAAAAAAAAAAAAAAApIEAAAAAaW5kZXgucHlQSwUGAAAAAAEAAQA2AAAAYgAAAAAA";

struct Run {
    lambda: Lambda,
    h: Harness<Lambda>,
    peers: Arc<Peers>,
    tasks: Tasks,
}

impl Run {
    fn start(dir: &Path, clock: &Arc<ManualClock>) -> Self {
        let (tasks, peers) = (Tasks::new(), Peers::new());
        peers.set_mode(aws_peers::Mode::Off);
        let ctx = |name: &str| {
            Arc::new(Ctx {
                dir: dir.join(name),
                idle: Duration::from_secs(300),
                tasks: tasks.clone(),
                clock: Arc::clone(clock) as Arc<dyn Clock>,
                ext: Some(peers.clone()),
            })
        };
        peers.register(Arc::new(aws_sqs::Sqs::new(ctx("sqs"))));
        let config = Config {
            quiet: true,
            account: ACCOUNT.to_owned(),
            ..Config::default()
        };
        let lambda = Lambda::with_config(ctx("lambda"), config);
        let h = Harness::new(lambda.clone());
        Self {
            lambda,
            h,
            peers,
            tasks,
        }
    }

    async fn ok(&self, op: &str, request: Value) -> Value {
        let mut call = self.h.call(self.h.op(op), &request).unwrap();
        call.caller = caller();
        let rest = self.lambda.rest().unwrap();
        rest.call_rest(call, None).await.unwrap().json
    }

    async fn sqs(&self, op: &str, body: Value) -> Value {
        self.peers
            .call("test", &caller(), "sqs", op, &body)
            .await
            .unwrap()
    }
}

fn caller() -> Caller {
    Caller {
        access_key_id: "test".into(),
        account_id: ACCOUNT.into(),
        region: "us-east-1".into(),
        endpoint: "http://127.0.0.1:4566".into(),
        service: None,
        session_token: None,
    }
}

#[tokio::test]
async fn an_event_left_on_friday_goes_to_the_dead_letter_queue_on_monday() {
    if !have("python3") {
        return;
    }
    let dir = TempDir::new("lambda-old-event");
    let clock = Arc::new(ManualClock::at(FRIDAY));
    aws_core::expiry::watch(None, FRIDAY, || 0, Arc::new(|_| {}));
    let run = Run::start(dir.path(), &clock);
    let queue = run.sqs("CreateQueue", json!({"QueueName": "dead"})).await;
    run.ok(
        "CreateFunction",
        json!({"FunctionName": "f", "Runtime": "python3.12", "Handler": "index.handler", "Timeout": 60,
            "Role": format!("arn:aws:iam::{ACCOUNT}:role/r"), "Code": {"ZipFile": SLOW},
            "DeadLetterConfig": {"TargetArn": format!("arn:aws:sqs:us-east-1:{ACCOUNT}:dead")}}),
    )
    .await;
    let payload = base64::encode(br#"{"n":3}"#);
    run.ok(
        "Invoke",
        json!({"FunctionName": "f", "InvocationType": "Event", "Payload": payload}),
    )
    .await;
    // The function was not done when doze-cloud stopped.
    run.tasks.shutdown().await;

    clock.advance(3 * 86_400_000);
    assert_eq!(
        aws_core::expiry::by(clock.now_ms()),
        FRIDAY,
        "nothing is removed by this clock yet"
    );
    let run = Run::start(dir.path(), &clock);
    run.lambda.resume().await;
    let read = json!({"QueueUrl": queue["QueueUrl"], "WaitTimeSeconds": 10});
    let got = run.sqs("ReceiveMessage", read).await;
    assert_eq!(got["Messages"][0]["Body"], r#"{"n":3}"#, "{got}");
    run.tasks.shutdown().await;
}
