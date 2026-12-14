//! `X-Doze-Source-Arn` is doze's own header for Lambda's `Invoke`: the services put the ARN they invoke for in it when they call
//! over the bus, and a function policy's `AWS:SourceArn` condition is checked against it. A request from outside never sets it: the
//! gateway drops the header before it decodes, so a plain HTTP caller cannot claim to come from a topic or a bucket.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use aws_gateway::{Config, Gateway};
use aws_schema::meta::ServiceMeta;
use aws_schema::tables::Tables;
use aws_wire::ApiError;
use aws_wire::input::In;
use aws_wire::rest::{RestReply, RestService, Upload};
use aws_wire::service::{BoxFuture, Call, Reply, Service};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// A Lambda that keeps the `SourceArn` each `Invoke` it is handed carries.
#[derive(Default)]
struct Lambda {
    seen: Mutex<Vec<Option<String>>>,
}

impl Service for Lambda {
    fn meta(&self) -> &'static ServiceMeta {
        &aws_model_lambda::meta::META
    }
    fn tables(&self) -> &'static Tables {
        &aws_model_lambda::tables::TABLES
    }
    fn call(&self, _call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async { Err(ApiError::internal("not over JSON")) })
    }
    fn rest(&self) -> Option<&dyn RestService> {
        Some(self)
    }
}

impl RestService for Lambda {
    fn call_rest(
        &self,
        call: Call,
        _upload: Option<Box<dyn Upload>>,
    ) -> BoxFuture<'_, Result<RestReply, ApiError>> {
        Box::pin(async move {
            let arn = In::of(self.tables(), &call)
                .opt("SourceArn")
                .map(str::to_owned);
            self.seen.lock().unwrap().push(arn);
            Ok(RestReply {
                json: serde_json::json!({}),
                status: None,
                body: None,
            })
        })
    }
}

async fn invoke(addr: SocketAddr, head: &str) -> String {
    let body = "{}";
    let req = format!(
        "POST /2015-03-31/functions/f/invocations HTTP/1.1\r\nHost: {addr}\r\nAuthorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/lambda/aws4_request, SignedHeaders=host, Signature=00\r\nx-amz-date: 20260101T000000Z\r\nConnection: close\r\nContent-Type: application/json\r\n{head}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    String::from_utf8_lossy(&raw).into_owned()
}

#[tokio::test]
async fn an_outside_request_cannot_name_the_arn_a_service_invokes_for() {
    let lambda = Arc::new(Lambda::default());
    let gw = Gateway::new(Config::new("127.0.0.1:0".parse().unwrap()))
        .with(Arc::clone(&lambda) as Arc<dyn Service>);
    let running = gw.bind().await.unwrap();
    let addr = running.local_addr();
    let topic = "arn:aws:sns:us-east-1:000000000000:t";
    let answer = invoke(addr, &format!("X-Doze-Source-Arn: {topic}\r\n")).await;
    let answer_lower = invoke(addr, &format!("x-doze-source-arn: {topic}\r\n")).await;
    running.shutdown().await;
    assert_eq!(
        *lambda.seen.lock().unwrap(),
        vec![None, None],
        "{answer}\n{answer_lower}"
    );
}
