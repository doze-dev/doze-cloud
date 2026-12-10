//! Held operations over a real socket: an operation the service does not build is accepted, kept, found again, changed and
//! answered from what was kept, across a restart; one the notes keep refused is still refused by name before its body is read.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use aws_gateway::{Config, Gateway};
use aws_model_dynamodb::{meta::META, tables::TABLES};
use aws_schema::meta::ServiceMeta;
use aws_schema::tables::Tables;
use aws_wire::ApiError;
use aws_wire::service::{BoxFuture, Call, Reply, Service};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// DynamoDB's model with only its tag operations built, and those knowing no resource: every other call is held or refused.
#[derive(Debug)]
struct TagsBuilt;

const TAG_OPS: [&str; 3] = ["TagResource", "UntagResource", "ListTagsOfResource"];

impl Service for TagsBuilt {
    fn meta(&self) -> &'static ServiceMeta {
        &META
    }

    fn tables(&self) -> &'static Tables {
        &TABLES
    }

    fn serves(&self, op: u32) -> bool {
        TABLES.op(op).is_some_and(|o| TAG_OPS.contains(&o.name))
    }

    fn call(&self, _call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async {
            Err(ApiError::modeled(
                "ResourceNotFoundException",
                "the service knows no such resource",
            ))
        })
    }
}

async fn start(dir: &std::path::Path) -> (aws_gateway::Running, SocketAddr) {
    let mut config = Config::new("127.0.0.1:0".parse().unwrap());
    config.held = Arc::new(aws_gateway::held::Held::new(Some(dir.to_path_buf())));
    let running = Gateway::new(config)
        .with(Arc::new(TagsBuilt))
        .bind()
        .await
        .unwrap();
    let addr = running.local_addr();
    (running, addr)
}

/// One DynamoDB call: the status, the head (lower-cased) and the body as JSON (`Null` when it is not JSON).
async fn call(addr: SocketAddr, op: &str, body: &str) -> (u16, String, Value) {
    let auth = "AWS4-HMAC-SHA256 Credential=test/20130524/eu-west-1/dynamodb/aws4_request,SignedHeaders=host;x-amz-date,Signature=00";
    let request = format!(
        "POST / HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nX-Amz-Target: DynamoDB_20120810.{op}\r\nX-Amz-Date: 20130524T000000Z\r\nAuthorization: {auth}\r\nContent-Type: application/x-amz-json-1.0\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (
        status,
        head.to_ascii_lowercase(),
        serde_json::from_str(body).unwrap_or(Value::Null),
    )
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("aws-gateway-held-{name}-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&dir));
    dir
}

#[tokio::test]
async fn a_held_resource_is_kept_found_changed_and_survives_a_restart() {
    let dir = scratch("round");
    let (running, addr) = start(&dir).await;
    let made =
        json!({"GlobalTableName": "orders", "ReplicationGroup": [{"RegionName": "eu-west-1"}]});
    let (status, head, created) = call(addr, "CreateGlobalTable", &made.to_string()).await;
    assert_eq!(status, 200, "{created}");
    assert!(head.contains("x-doze-held: stored, not active"), "{head}");
    let desc = &created["GlobalTableDescription"];
    assert_eq!(desc["GlobalTableName"], "orders");
    assert_eq!(desc["ReplicationGroup"][0]["RegionName"], "eu-west-1");
    let arn = desc["GlobalTableArn"].as_str().unwrap().to_owned();
    assert!(
        arn.starts_with("arn:aws:dynamodb:eu-west-1:000000000000:"),
        "{arn}"
    );
    // A second create of the same name is the model's own conflict.
    let (status, _, again) = call(addr, "CreateGlobalTable", &made.to_string()).await;
    assert_eq!(status, 400);
    assert!(
        again["__type"]
            .as_str()
            .unwrap()
            .ends_with("GlobalTableAlreadyExistsException"),
        "{again}"
    );
    running.shutdown().await;

    // What was kept is read back after a restart, with the same ARN.
    let (running, addr) = start(&dir).await;
    let (status, _, read) = call(
        addr,
        "DescribeGlobalTable",
        r#"{"GlobalTableName":"orders"}"#,
    )
    .await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(
        read["GlobalTableDescription"]["GlobalTableArn"],
        arn.as_str()
    );
    let (_, _, listed) = call(addr, "ListGlobalTables", "{}").await;
    assert_eq!(
        listed["GlobalTables"][0]["GlobalTableName"], "orders",
        "{listed}"
    );
    let update = json!({"GlobalTableName": "orders", "ReplicaUpdates": [{"Create": {"RegionName": "us-east-1"}}]});
    let (status, _, updated) = call(addr, "UpdateGlobalTable", &update.to_string()).await;
    assert_eq!(status, 200, "{updated}");
    let (status, _, missing) = call(
        addr,
        "DescribeGlobalTable",
        r#"{"GlobalTableName":"other"}"#,
    )
    .await;
    assert_eq!(status, 400);
    assert!(
        missing["__type"]
            .as_str()
            .unwrap()
            .ends_with("GlobalTableNotFoundException"),
        "{missing}"
    );
    running.shutdown().await;
    drop(std::fs::remove_dir_all(&dir));
}

#[tokio::test]
async fn a_held_call_is_checked_against_the_model_and_a_refused_one_is_not_read() {
    let dir = scratch("checks");
    let (running, addr) = start(&dir).await;
    // A held operation's input is held to the model: the required name is missing.
    let (status, _, bad) = call(addr, "CreateGlobalTable", r#"{"ReplicationGroup":[]}"#).await;
    assert_eq!(status, 400, "{bad}");
    assert!(
        bad["__type"]
            .as_str()
            .unwrap()
            .contains("ValidationException"),
        "{bad}"
    );
    // SearchVectors is refused by name in the notes: the body is nonsense and never looked at.
    let (status, head, refused) = call(addr, "SearchVectors", "this is not json").await;
    assert_eq!(status, 501, "{refused}");
    assert!(head.contains("x-doze-not-built: 1"), "{head}");
    // Nothing was opened for a refusal or a refused body.
    running.shutdown().await;
    drop(std::fs::remove_dir_all(&dir));
}

#[tokio::test]
async fn the_tags_of_a_held_resource_are_kept_by_the_held_book_not_the_service() {
    let dir = scratch("tags");
    let (running, addr) = start(&dir).await;
    // A built tag call before anything is held is the service's: it opens no book.
    let (status, _, unknown) = call(
        addr,
        "ListTagsOfResource",
        r#"{"ResourceArn":"arn:aws:dynamodb:eu-west-1:000000000000:table/x"}"#,
    )
    .await;
    assert_eq!(status, 400, "{unknown}");
    assert!(!dir.join("held.redb").exists());
    let made =
        json!({"GlobalTableName": "orders", "ReplicationGroup": [{"RegionName": "eu-west-1"}]});
    let (_, _, created) = call(addr, "CreateGlobalTable", &made.to_string()).await;
    let arn = created["GlobalTableDescription"]["GlobalTableArn"]
        .as_str()
        .unwrap()
        .to_owned();
    let tag = json!({"ResourceArn": arn, "Tags": [{"Key": "team", "Value": "a"}, {"Key": "env", "Value": "dev"}]});
    let (status, head, _) = call(addr, "TagResource", &tag.to_string()).await;
    assert_eq!(status, 200);
    assert!(head.contains("x-doze-held: stored, not active"), "{head}");
    let untag = json!({"ResourceArn": arn, "TagKeys": ["env"]});
    assert_eq!(call(addr, "UntagResource", &untag.to_string()).await.0, 200);
    running.shutdown().await;

    let (running, addr) = start(&dir).await;
    let list = json!({"ResourceArn": arn});
    let (status, _, listed) = call(addr, "ListTagsOfResource", &list.to_string()).await;
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["Tags"], json!([{"Key": "team", "Value": "a"}]));
    // Another ARN is still the service's.
    let (status, _, _) = call(
        addr,
        "ListTagsOfResource",
        r#"{"ResourceArn":"arn:aws:dynamodb:eu-west-1:000000000000:table/x"}"#,
    )
    .await;
    assert_eq!(status, 400);
    running.shutdown().await;
    drop(std::fs::remove_dir_all(&dir));
}
