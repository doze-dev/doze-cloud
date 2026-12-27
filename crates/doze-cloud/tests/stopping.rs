//! A server asked to stop while a function runs ends by itself, well within the minute its plan asks the core for
//! (`stop_grace_ms`): past that it would be killed.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod start_support;

use std::time::{Duration, Instant};

use start_support::start;

/// `index.py` whose handler sleeps 30 seconds, zipped.
const SLOW: &str = "UEsDBAoAAAAAABQcnF1oT9nIPAAAADwAAAAIAAAAaW5kZXgucHlpbXBvcnQgdGltZQpkZWYgaGFuZGxlcihldmVudCwgY29udGV4dCk6CiAgICB0aW1lLnNsZWVwKDMwKQpQSwECHgMKAAAAAAAUHJxdaE/ZyDwAAAA8AAAACAAAAAAAAAAAAAAApIEAAAAAaW5kZXgucHlQSwUGAAAAAAEAAQA2AAAAYgAAAAAA";

#[test]
fn a_stop_under_work_ends_within_the_grace() {
    if !aws_testkit::have("python3") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let server = start(dir.path(), &[]);
    let (lambda, json) = (("lambda", "us-east-1"), "Content-Type: application/json");
    let function = format!(
        r#"{{"FunctionName":"f","Runtime":"python3.12","Handler":"index.handler","Timeout":60,"Role":"arn:aws:iam::000000000000:role/r","Code":{{"ZipFile":"{SLOW}"}}}}"#
    );
    let made = server.exchange(lambda, ("POST /2015-03-31/functions", json), &function);
    assert!(made.starts_with("HTTP/1.1 201"), "{made}");
    let event = "X-Amz-Invocation-Type: Event";
    let invoke = "POST /2015-03-31/functions/f/invocations";
    let taken = server.exchange(lambda, (invoke, event), "{}");
    assert!(taken.starts_with("HTTP/1.1 202"), "{taken}");
    let queue = r#"{"QueueName":"orders"}"#;
    server.call(("sqs", "us-east-1"), "AmazonSQS.CreateQueue", queue);
    std::thread::sleep(Duration::from_secs(1));

    let asked = Instant::now();
    server.stop();
    assert!(
        asked.elapsed() < Duration::from_secs(20),
        "{:?}",
        asked.elapsed()
    );

    let server = start(dir.path(), &[]);
    let listed = server.call(("sqs", "us-east-1"), "AmazonSQS.ListQueues", "{}");
    assert!(listed.contains("orders"), "{listed}");
}
