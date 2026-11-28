//! A body that names `QueueUrl` twice, over a real socket with IAM enforcing: the authorizer must never judge one queue while the
//! handler sends to the other. The gateway refuses the body before either reads it, so nothing reaches the second queue.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use aws_gateway::{Config, Gateway, Running};
use aws_peers::{Mode, Peers};
use doze_runtime::{Ctx, SystemClock, Tasks};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// One request, as `key` (trusted, not checked: the gateway runs in trust mode), and the status and body of the answer.
async fn send(addr: SocketAddr, key: &str, service: &str, head: &str, body: &str) -> (u16, String) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "POST / HTTP/1.1\r\nHost: {addr}\r\nAuthorization: AWS4-HMAC-SHA256 Credential={key}/20260101/us-east-1/{service}/aws4_request, SignedHeaders=host, Signature=00\r\nx-amz-date: 20260101T000000Z\r\nConnection: close\r\n{head}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text.split(' ').nth(1).unwrap().parse().unwrap();
    let body = text.split_once("\r\n\r\n").unwrap().1.to_owned();
    (status, body)
}

async fn sqs(addr: SocketAddr, key: &str, op: &str, body: &str) -> (u16, String) {
    let head =
        format!("X-Amz-Target: AmazonSQS.{op}\r\nContent-Type: application/x-amz-json-1.0\r\n");
    send(addr, key, "sqs", &head, body).await
}

async fn iam(addr: SocketAddr, form: &str) -> String {
    let head = "Content-Type: application/x-www-form-urlencoded\r\n";
    let (status, body) = send(
        addr,
        "test",
        "iam",
        head,
        &format!("{form}&Version=2010-05-08"),
    )
    .await;
    assert_eq!(status, 200, "{form}: {body}");
    body
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> &'a str {
    text.split_once(open)
        .unwrap()
        .1
        .split_once(close)
        .unwrap()
        .0
}

/// SQS and IAM behind one gateway, IAM enforcing every call.
async fn start(dir: &std::path::Path) -> (Running, Tasks, SocketAddr) {
    std::fs::remove_dir_all(dir).ok();
    let tasks = Tasks::new();
    let peers = Peers::new();
    peers.set_mode(Mode::Enforce);
    let ctx = |sub: &str| {
        Arc::new(Ctx {
            dir: dir.join(sub),
            idle: Duration::from_secs(300),
            tasks: tasks.clone(),
            clock: Arc::new(SystemClock),
            ext: Some(peers.clone()),
        })
    };
    let (iam_service, _) = aws_iam::services(ctx("iam"));
    let iam_service = Arc::new(iam_service);
    peers.set_authorizer(iam_service.clone());
    let running = Gateway::new(Config::new("127.0.0.1:0".parse().unwrap()))
        .with(iam_service)
        .with(Arc::new(aws_sqs::Sqs::new(ctx("sqs"))))
        .bind()
        .await
        .unwrap();
    let addr = running.local_addr();
    (running, tasks, addr)
}

#[tokio::test(flavor = "current_thread")]
async fn a_queue_url_sent_twice_is_refused_and_nothing_reaches_either_queue() {
    let dir = std::env::temp_dir().join(format!("aws-sqs-repeated-{}", std::process::id()));
    let (running, tasks, addr) = start(&dir).await;
    let mut urls = Vec::new();
    for name in ["allowed", "secret"] {
        let (status, body) = sqs(
            addr,
            "test",
            "CreateQueue",
            &format!(r#"{{"QueueName":"{name}"}}"#),
        )
        .await;
        assert_eq!(status, 200, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        urls.push(v["QueueUrl"].as_str().unwrap().to_owned());
    }
    let (allowed, secret) = (&urls[0], &urls[1]);
    // Alice may send to `allowed` and nowhere else.
    iam(addr, "Action=CreateUser&UserName=alice").await;
    let key = iam(addr, "Action=CreateAccessKey&UserName=alice").await;
    let key = between(&key, "<AccessKeyId>", "</AccessKeyId>").to_owned();
    let policy = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"sqs:SendMessage","Resource":"arn:aws:sqs:us-east-1:000000000000:allowed"}]}"#;
    let form = format!(
        "Action=PutUserPolicy&UserName=alice&PolicyName=send&PolicyDocument={}",
        aws_core::uri::encode(policy.as_bytes(), false)
    );
    iam(addr, &form).await;

    // The policy holds: one URL each way.
    let one = |url: &str| format!(r#"{{"QueueUrl":"{url}","MessageBody":"x"}}"#);
    let (status, body) = sqs(addr, &key, "SendMessage", &one(allowed)).await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = sqs(addr, &key, "SendMessage", &one(secret)).await;
    assert!(status == 403 || status == 400, "{status} {body}");
    assert!(body.contains("AccessDenied"), "{body}");

    // Both orders of the two URLs are refused as a body that cannot be read, before IAM or the queue sees either.
    for (first, second) in [(allowed, secret), (secret, allowed)] {
        let twice = format!(r#"{{"QueueUrl":"{first}","QueueUrl":"{second}","MessageBody":"x"}}"#);
        let (status, body) = sqs(addr, &key, "SendMessage", &twice).await;
        assert_eq!(status, 400, "{body}");
        assert!(body.contains("SerializationException"), "{body}");
    }

    // Only the one allowed send landed.
    for (url, want) in [(allowed, "1"), (secret, "0")] {
        let ask =
            format!(r#"{{"QueueUrl":"{url}","AttributeNames":["ApproximateNumberOfMessages"]}}"#);
        let (status, body) = sqs(addr, "test", "GetQueueAttributes", &ask).await;
        assert_eq!(status, 200, "{body}");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            v["Attributes"]["ApproximateNumberOfMessages"], want,
            "{url}"
        );
    }

    running.shutdown().await;
    tasks.shutdown().await;
    std::fs::remove_dir_all(&dir).ok();
}
