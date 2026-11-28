//! A request body that names one member twice, per protocol family, over a real socket. A service's authorization (`In`) and its
//! handler (`View`) must never read different values of one member, so:
//! - awsJson (DynamoDB `TableName`, KMS `KeyId`, Secrets Manager `SecretId`): the gateway refuses the body, 400
//!   `SerializationException`, and the service is never called;
//! - restJson (Lambda): the body is malformed, answered as the service answers any body it cannot read, and never called;
//! - Query (SNS `TopicArn`): a form parameter given twice keeps its last value only, so the call holds one value that every reader
//!   reads alike.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use aws_gateway::{Config, Gateway, Running};
use aws_model_sns::keys::PublishInput as Pub;
use aws_peers::input::In;
use aws_schema::arena::{Arena, NIL};
use aws_schema::meta::ServiceMeta;
use aws_schema::tables::Tables;
use aws_schema::view::View;
use aws_wire::ApiError;
use aws_wire::rest::{RestReply, RestService, Upload};
use aws_wire::service::{BoxFuture, Call, Output, Reply, Service};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// A service of a real model that counts its calls and keeps what `In` and `View` read of SNS's `TopicArn`.
struct Fake {
    meta: &'static ServiceMeta,
    tables: &'static Tables,
    calls: AtomicUsize,
    read: Mutex<Option<(Option<String>, Option<String>)>>,
}

impl Fake {
    fn new(meta: &'static ServiceMeta, tables: &'static Tables) -> Arc<Self> {
        Arc::new(Self {
            meta,
            tables,
            calls: AtomicUsize::new(0),
            read: Mutex::new(None),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn answer(&self, call: &Call) -> Reply {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.meta.signing_name == "sns" {
            let by_in = In::of(self.tables, call)
                .text("TopicArn")
                .map(str::to_owned);
            let by_view = View::<Pub>::root(&call.arena, &call.body, call.root)
                .and_then(|v| v.get(Pub::TOPIC_ARN))
                .map(str::to_owned);
            *self.read.lock().unwrap() = Some((by_in, by_view));
        }
        Ok(Output {
            arena: Arena::new(),
            root: NIL,
        })
    }
}

impl Service for Fake {
    fn meta(&self) -> &'static ServiceMeta {
        self.meta
    }
    fn tables(&self) -> &'static Tables {
        self.tables
    }
    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async move { self.answer(&call) })
    }
    fn rest(&self) -> Option<&dyn RestService> {
        Some(self)
    }
}

impl RestService for Fake {
    fn call_rest(
        &self,
        call: Call,
        _upload: Option<Box<dyn Upload>>,
    ) -> BoxFuture<'_, Result<RestReply, ApiError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(ApiError::internal(format!("called: {}", call.body)))
        })
    }
}

async fn send(
    addr: SocketAddr,
    path: &str,
    service: &str,
    head: &str,
    body: &str,
) -> (u16, String) {
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/{service}/aws4_request, SignedHeaders=host, Signature=00\r\nx-amz-date: 20260101T000000Z\r\nConnection: close\r\n{head}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text.split(' ').nth(1).unwrap().parse().unwrap();
    (status, text.split_once("\r\n\r\n").unwrap().1.to_owned())
}

async fn serve(fakes: &[&Arc<Fake>]) -> (Running, SocketAddr) {
    let mut gw = Gateway::new(Config::new("127.0.0.1:0".parse().unwrap()));
    for fake in fakes {
        gw = gw.with(Arc::clone(fake) as Arc<dyn Service>);
    }
    let running = gw.bind().await.unwrap();
    let addr = running.local_addr();
    (running, addr)
}

/// awsJson: refused at the decoder, whichever service, and never called; once each, the same member is served.
#[tokio::test]
async fn an_aws_json_member_named_twice_is_refused_before_the_service() {
    let ddb = Fake::new(
        &aws_model_dynamodb::meta::META,
        &aws_model_dynamodb::tables::TABLES,
    );
    let kms = Fake::new(&aws_model_kms::meta::META, &aws_model_kms::tables::TABLES);
    let secrets = Fake::new(
        &aws_model_secrets_manager::meta::META,
        &aws_model_secrets_manager::tables::TABLES,
    );
    let (running, addr) = serve(&[&ddb, &kms, &secrets]).await;
    let json = |target: &str, version: &str| {
        format!("X-Amz-Target: {target}\r\nContent-Type: application/x-amz-json-{version}\r\n")
    };
    let cases: [(&Fake, &str, &str, &str, &str, &str); 3] = [
        (
            &ddb,
            "dynamodb",
            "DynamoDB_20120810.GetItem",
            "1.0",
            r#"{"TableName":"allowed","TableName":"secret","Key":{"pk":{"S":"a"}}}"#,
            r#"{"TableName":"allowed","Key":{"pk":{"S":"a"}}}"#,
        ),
        (
            &kms,
            "kms",
            "TrentService.Encrypt",
            "1.1",
            r#"{"KeyId":"alias/allowed","Plaintext":"eA==","KeyId":"alias/secret"}"#,
            r#"{"KeyId":"alias/allowed","Plaintext":"eA=="}"#,
        ),
        (
            &secrets,
            "secretsmanager",
            "secretsmanager.GetSecretValue",
            "1.1",
            r#"{"SecretId":"allowed","SecretId":"secret"}"#,
            r#"{"SecretId":"allowed"}"#,
        ),
    ];
    for (fake, service, target, version, twice, once) in cases {
        let head = json(target, version);
        let (status, body) = send(addr, "/", service, &head, twice).await;
        assert_eq!(status, 400, "{target}: {body}");
        assert!(body.contains("SerializationException"), "{target}: {body}");
        assert_eq!(fake.calls(), 0, "{target} was called");
        let (status, body) = send(addr, "/", service, &head, once).await;
        assert_eq!(status, 200, "{target}: {body}");
        assert_eq!(fake.calls(), 1, "{target}");
    }
    running.shutdown().await;
}

/// restJson: a body member named twice is a body that cannot be read, and the service is never called.
#[tokio::test]
async fn a_rest_json_member_named_twice_is_a_body_that_cannot_be_read() {
    let lambda = Fake::new(
        &aws_model_lambda::meta::META,
        &aws_model_lambda::tables::TABLES,
    );
    let (running, addr) = serve(&[&lambda]).await;
    let rest = "Content-Type: application/json\r\n";
    let path = "/2015-03-31/functions/f/aliases";
    let (status, body) = send(
        addr,
        path,
        "lambda",
        rest,
        r#"{"Name":"live","FunctionVersion":"1","Name":"other"}"#,
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(lambda.calls(), 0, "{body}");
    let (_, body) = send(
        addr,
        path,
        "lambda",
        rest,
        r#"{"Name":"live","FunctionVersion":"1"}"#,
    )
    .await;
    assert_eq!(lambda.calls(), 1, "{body}");
    running.shutdown().await;
}

/// Query: the form keeps the last value of a parameter given twice, so the call holds one value and both readers read it.
#[tokio::test]
async fn a_query_parameter_given_twice_is_one_value_to_every_reader() {
    let sns = Fake::new(&aws_model_sns::meta::META, &aws_model_sns::tables::TABLES);
    let (running, addr) = serve(&[&sns]).await;
    let form = "Content-Type: application/x-www-form-urlencoded\r\n";
    let (status, body) = send(
        addr,
        "/",
        "sns",
        form,
        "Action=Publish&Version=2010-03-31&TopicArn=arn%3Aaws%3Asns%3Aus-east-1%3A000000000000%3Aallowed&Message=x&TopicArn=arn%3Aaws%3Asns%3Aus-east-1%3A000000000000%3Asecret",
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let secret = "arn:aws:sns:us-east-1:000000000000:secret".to_owned();
    assert_eq!(
        sns.read.lock().unwrap().clone(),
        Some((Some(secret.clone()), Some(secret)))
    );

    running.shutdown().await;
}
