//! An S3 notification whose queue or function does not take it is named in the log: S3 does not fail the request that caused it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod start_support;

use std::time::Duration;

use start_support::start;

/// An `index.py`, zipped. It is never run.
const ZIP: &str = "UEsDBAoAAAAAAGkcnF1fWGrtTwAAAE8AAAAIAAAAaW5kZXgucHlkZWYgaGFuZGxlcihldmVudCwgY29udGV4dCk6CiAgICByZXR1cm4geyJTdGF0dXMiOiAiU1VDQ0VFREVEIiwgIlJlc3VsdCI6ICIxIn0KUEsBAh4DCgAAAAAAaRycXV9Yau1PAAAATwAAAAgAAAAAAAAAAAAAAKSBAAAAAGluZGV4LnB5UEsFBgAAAAABAAEANgAAAHUAAAAAAA==";
const ARN: &str = "us-east-1:000000000000";

#[track_caller]
fn ok(reply: &str) {
    assert!(reply.starts_with("HTTP/1.1 20"), "{reply}");
}

#[test]
fn a_notification_nobody_takes_is_named_in_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let server = start(dir.path(), &[]);
    let (s3, sqs, lambda) = (
        ("s3", "us-east-1"),
        ("sqs", "us-east-1"),
        ("lambda", "us-east-1"),
    );
    let plain = "x-amz-content-sha256: UNSIGNED-PAYLOAD";
    let json = "Content-Type: application/json";
    ok(&server.call(sqs, "AmazonSQS.CreateQueue", r#"{"QueueName":"q"}"#));
    let function = format!(
        r#"{{"FunctionName":"f","Runtime":"python3.12","Handler":"index.handler","Role":"arn:aws:iam::000000000000:role/r","Code":{{"ZipFile":"{ZIP}"}}}}"#
    );
    ok(&server.exchange(lambda, ("POST /2015-03-31/functions", json), &function));
    ok(&server.exchange(s3, ("PUT /uploads", plain), ""));
    let told = format!(
        "<NotificationConfiguration><QueueConfiguration><Queue>arn:aws:sqs:{ARN}:q</Queue><Event>s3:ObjectCreated:*</Event></QueueConfiguration><CloudFunctionConfiguration><CloudFunction>arn:aws:lambda:{ARN}:function:f</CloudFunction><Event>s3:ObjectCreated:*</Event></CloudFunctionConfiguration></NotificationConfiguration>"
    );
    ok(&server.exchange(s3, ("PUT /uploads?notification", plain), &told));
    let url = "http://sqs.us-east-1.localhost/000000000000/q";
    ok(&server.call(
        sqs,
        "AmazonSQS.DeleteQueue",
        &format!(r#"{{"QueueUrl":"{url}"}}"#),
    ));
    ok(&server.exchange(lambda, ("DELETE /2015-03-31/functions/f", json), ""));
    ok(&server.exchange(s3, ("PUT /uploads/basket.json", plain), "{}"));

    let mut said = String::new();
    for _ in 0..50 {
        said = std::fs::read_to_string(dir.path().join("stderr")).unwrap();
        if said.contains("function:f") && said.contains(":q of an event") {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("{said}");
}
