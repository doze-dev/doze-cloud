//! Settings saved on 0.3.13, when ECR did not answer for them and the gateway held them, are ECR's after the upgrade. The old
//! state is made by the gateway's held path itself (unchanged since 0.3.13), in front of ECR's model with these calls unbuilt.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use aws_model_ecr::{meta::META, tables::TABLES};
use aws_schema::meta::ServiceMeta;
use aws_schema::tables::Tables;
use aws_wire::ApiError;
use aws_wire::service::{BoxFuture, Call, Reply, Service};
use doze_store::Db;
use doze_store::records::Changes;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::{ACCOUNT, World, ctx};
use crate::Ecr;

/// ECR as 0.3.13 had it for these operations: not built.
#[derive(Debug)]
struct Unbuilt;

impl Service for Unbuilt {
    fn meta(&self) -> &'static ServiceMeta {
        &META
    }

    fn tables(&self) -> &'static Tables {
        &TABLES
    }

    fn serves(&self, _op: u32) -> bool {
        false
    }

    fn call(&self, _call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async { Err(ApiError::internal("nothing is built here")) })
    }
}

/// One call the gateway holds, in `region`.
async fn hold(addr: SocketAddr, region: &str, op: &str, body: Value) {
    let body = body.to_string();
    let request = format!(
        "POST / HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nX-Amz-Target: AmazonEC2ContainerRegistry_V20150921.{op}\r\n\
         X-Amz-Date: 20261212T000000Z\r\nAuthorization: AWS4-HMAC-SHA256 Credential=test/20261212/{region}/ecr/aws4_request,\
         SignedHeaders=host;x-amz-date,Signature=00\r\nContent-Type: application/x-amz-json-1.1\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    assert!(text.starts_with("HTTP/1.1 200"), "{op}: {text}");
    assert!(
        text.to_ascii_lowercase()
            .contains("x-doze-held: stored, not active"),
        "{op}: {text}"
    );
}

fn policy(action: &str) -> String {
    json!({"Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Principal": "*", "Action": action, "Resource": "*"}]})
        .to_string()
}

/// What a user of 0.3.13 saved.
async fn saved_on_0_3_13(data: &Path) {
    let mut config = aws_gateway::Config::new("127.0.0.1:0".parse().unwrap());
    config.held = Arc::new(aws_gateway::held::Held::new(Some(data.join("held"))));
    let running = aws_gateway::Gateway::new(config)
        .with(Arc::new(Unbuilt))
        .bind()
        .await
        .unwrap();
    let at = running.local_addr();
    let (home, far) = ("us-east-1", "eu-west-1");
    let calls = [
        (
            home,
            "PutRegistryPolicy",
            json!({"policyText": policy("ecr:ReplicateImage")}),
        ),
        (
            far,
            "PutRegistryPolicy",
            json!({"policyText": policy("ecr:CreateRepository")}),
        ),
        (
            home,
            "PutReplicationConfiguration",
            json!({"replicationConfiguration": {"rules": [{"destinations": [{"region": far, "registryId": ACCOUNT}]}]}}),
        ),
        (
            home,
            "PutRegistryScanningConfiguration",
            json!({"scanType": "ENHANCED", "rules": [{"scanFrequency": "SCAN_ON_PUSH",
                   "repositoryFilters": [{"filter": "prod", "filterType": "WILDCARD"}]}]}),
        ),
        (
            home,
            "PutAccountSetting",
            json!({"name": "BASIC_SCAN_TYPE_VERSION", "value": "CLAIR"}),
        ),
        (
            home,
            "PutSigningConfiguration",
            json!({"signingConfiguration": {"rules": [{"signingProfileArn": "arn:aws:signer:us-east-1:000000000000:/signing-profiles/app"}]}}),
        ),
        (
            home,
            "CreateRepositoryCreationTemplate",
            json!({"prefix": "team", "appliedFor": ["PULL_THROUGH_CACHE"], "description": "first"}),
        ),
        (
            home,
            "UpdateRepositoryCreationTemplate",
            json!({"prefix": "team", "description": "the team's repositories"}),
        ),
    ];
    for (region, op, body) in calls {
        hold(at, region, op, body).await;
    }
    running.shutdown().await;
}

/// A row no version of doze-cloud wrote, beside the real ones.
async fn spoil_one_record(data: &Path) {
    let db = Db::open(&data.join("held"), "held.redb", &["held"]).unwrap();
    let key = [ACCOUNT, "us-east-1", "ECR", "RegistryPolicy", "spoilt"].join("\u{1f}");
    let row = Changes::of_rows("held", vec![(key, vec![200, 1, 2])], Vec::new());
    db.submit(vec![row]).unwrap().await.unwrap();
    db.close();
}

pub(super) async fn restart(w: &mut World) {
    let next = Ecr::new(ctx(&w.dir.path().join("ecr"), w.clock.clone()));
    let before = std::mem::replace(&mut w.ecr, next);
    before.work.ctx.tasks.shutdown().await;
}

async fn in_region(w: &World, region: &str, op: &str) -> Value {
    let ix = w.h.op(op);
    let mut call = w.h.call(ix, &json!({})).unwrap();
    region.clone_into(&mut call.caller.region);
    w.h.json(ix, &w.ecr.call(call).await.unwrap())
}

#[tokio::test]
async fn settings_the_gateway_held_are_taken_over_once() {
    let mut w = World::new();
    saved_on_0_3_13(w.dir.path()).await;
    spoil_one_record(w.dir.path()).await;

    let text = w.ok("GetRegistryPolicy", json!({})).await["policyText"].clone();
    assert!(text.as_str().unwrap().contains("ecr:ReplicateImage"));
    let far = in_region(&w, "eu-west-1", "GetRegistryPolicy").await;
    assert!(
        far["policyText"]
            .as_str()
            .unwrap()
            .contains("ecr:CreateRepository")
    );
    assert_eq!(
        w.ok("DescribeRegistry", json!({})).await["replicationConfiguration"]["rules"][0]["destinations"]
            [0]["region"],
        "eu-west-1"
    );
    let scanning = w.ok("GetRegistryScanningConfiguration", json!({})).await;
    assert_eq!(scanning["scanningConfiguration"]["scanType"], "ENHANCED");
    assert_eq!(
        scanning["scanningConfiguration"]["rules"][0]["scanFrequency"],
        "SCAN_ON_PUSH"
    );
    let setting = json!({"name": "BASIC_SCAN_TYPE_VERSION"});
    assert_eq!(
        w.ok("GetAccountSetting", setting.clone()).await["value"],
        "CLAIR"
    );
    assert_eq!(
        w.ok("GetSigningConfiguration", json!({})).await["signingConfiguration"]["rules"][0]["signingProfileArn"],
        "arn:aws:signer:us-east-1:000000000000:/signing-profiles/app"
    );
    let templates = w.ok("DescribeRepositoryCreationTemplates", json!({})).await;
    let templates = templates["repositoryCreationTemplates"].as_array().unwrap();
    assert_eq!(templates.len(), 1);
    assert_eq!(templates[0]["prefix"], "team");
    assert_eq!(templates[0]["description"], "the team's repositories");
    assert_eq!(templates[0]["appliedFor"], json!(["PULL_THROUGH_CACHE"]));

    // Deleted or changed after the upgrade: the book still holds the old values, and they stay old.
    w.ok("DeleteRegistryPolicy", json!({})).await;
    w.ok("DeleteSigningConfiguration", json!({})).await;
    w.ok(
        "DeleteRepositoryCreationTemplate",
        json!({"prefix": "team"}),
    )
    .await;
    w.ok(
        "PutAccountSetting",
        json!({"name": "BASIC_SCAN_TYPE_VERSION", "value": "AWS_NATIVE"}),
    )
    .await;
    restart(&mut w).await;
    assert_eq!(
        w.err("GetRegistryPolicy", json!({})).await,
        "RegistryPolicyNotFoundException"
    );
    assert_eq!(
        w.err("GetSigningConfiguration", json!({})).await,
        "SigningConfigurationNotFoundException"
    );
    let templates = w.ok("DescribeRepositoryCreationTemplates", json!({})).await;
    assert_eq!(templates["repositoryCreationTemplates"], json!([]));
    assert_eq!(
        w.ok("GetAccountSetting", setting).await["value"],
        "AWS_NATIVE"
    );

    // And a reset is not undone by them.
    aws_wire::storage::Storage::reset(&w.ecr, false)
        .await
        .unwrap();
    restart(&mut w).await;
    let scanning = w.ok("GetRegistryScanningConfiguration", json!({})).await;
    assert_eq!(scanning["scanningConfiguration"]["scanType"], "BASIC");
}

#[tokio::test]
async fn a_held_book_that_is_not_a_database_does_not_stop_ecr() {
    let w = World::new();
    let held = w.dir.path().join("held");
    std::fs::create_dir_all(&held).unwrap();
    std::fs::write(held.join("held.redb"), vec![7u8; 8192]).unwrap();
    w.create("app").await;
    assert_eq!(
        w.err("GetRegistryPolicy", json!({})).await,
        "RegistryPolicyNotFoundException"
    );
}
