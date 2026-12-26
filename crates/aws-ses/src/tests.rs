//! SES without a socket: requests are decoded against each API's model and dispatched on a core with a manual clock; SNS and SQS
//! run for real beside it on the peer bus, so a published event is read back from a queue.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::sync::Arc;

use aws_peers::Peers;
use aws_testkit::{Harness, TempDir};
use aws_wire::service::Caller;
use doze_runtime::{Ctx, ManualClock, SystemClock, Tasks};
use serde_json::{Value, json};

use crate::api::Api;
use crate::core::Core;
use crate::deliver::Outbound;
use crate::settings::Settings;
use crate::{SesV1, SesV2};

mod events;
mod local;
mod reader;
mod recorded;
mod reopen;
mod sending;
mod setup;
mod templates;

pub(crate) const START: i64 = 1_700_000_000_000;
pub(crate) const ACCOUNT: &str = "000000000000";

fn ctx(dir: &std::path::Path, ext: Option<Arc<dyn std::any::Any + Send + Sync>>) -> Arc<Ctx> {
    Arc::new(Ctx {
        dir: dir.to_path_buf(),
        idle: std::time::Duration::from_secs(300),
        tasks: Tasks::new(),
        clock: Arc::new(SystemClock),
        ext,
    })
}

/// SES, with SNS and SQS beside it on the bus, on a runtime the test drives.
pub(crate) struct World {
    pub(crate) core: Core,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) peers: Arc<Peers>,
    pub(crate) rt: tokio::runtime::Runtime,
    v1: Harness<SesV1>,
    v2: Harness<SesV2>,
    _dir: TempDir,
}

impl World {
    pub(crate) fn new() -> Self {
        Self::with(Settings::default())
    }

    pub(crate) fn with(settings: Settings) -> Self {
        let dir = TempDir::new("ses");
        let peers = Peers::new();
        peers.set_mode(aws_peers::Mode::Soft);
        let ext: Arc<dyn std::any::Any + Send + Sync> = peers.clone();
        peers.register(Arc::new(aws_sqs::Sqs::new(ctx(
            &dir.path().join("sqs"),
            Some(ext.clone()),
        ))));
        peers.register(Arc::new(aws_sns::Sns::new(ctx(
            &dir.path().join("sns"),
            Some(ext),
        ))));
        let clock = Arc::new(ManualClock::at(START));
        let core = Core::open_in(
            &dir.path().join("ses"),
            clock.clone(),
            Some(peers.clone()),
            Arc::new(settings),
        )
        .unwrap();
        let unused = ctx(&std::env::temp_dir().join("doze-cloud-ses-unused"), None);
        let (v1, v2) = crate::services(&unused, None, Settings::default());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        Self {
            core,
            clock,
            peers,
            rt,
            v1: Harness::new(v1),
            v2: Harness::new(v2),
            _dir: dir,
        }
    }

    pub(crate) fn run(
        &mut self,
        api: Api,
        op: &str,
        request: &Value,
    ) -> Result<Value, aws_wire::ApiError> {
        let (ix, call) = match api {
            Api::V1 => (self.v1.op(op), self.v1.call(self.v1.op(op), request)?),
            Api::V2 => (self.v2.op(op), self.v2.call(self.v2.op(op), request)?),
        };
        let out = self.core.dispatch(&call, api);
        if let Some(saved) = self.core.flush().unwrap() {
            saved.wait().unwrap();
        }
        let value = out?;
        // The answer as the wire writes it and a client reads it back.
        let reply = match api {
            Api::V1 => aws_wire::handler::reply_json(
                &aws_model_ses::tables::TABLES,
                &self.v1_patterns(),
                ix,
                &value,
            ),
            Api::V2 => aws_wire::handler::reply_json(
                &aws_model_sesv2::tables::TABLES,
                &self.v2_patterns(),
                ix,
                &value,
            ),
        }?;
        Ok(match api {
            Api::V1 => self.v1.json(ix, &reply),
            Api::V2 => self.v2.json(ix, &reply),
        })
    }

    fn v1_patterns(&self) -> aws_schema::patterns::Patterns {
        aws_schema::patterns::Patterns::new(&aws_model_ses::tables::TABLES)
    }

    fn v2_patterns(&self) -> aws_schema::patterns::Patterns {
        aws_schema::patterns::Patterns::new(&aws_model_sesv2::tables::TABLES)
    }

    pub(crate) fn ok(&mut self, api: Api, op: &str, request: &Value) -> Value {
        self.run(api, op, request)
            .unwrap_or_else(|e| panic!("{op}: {} {}", e.code, e.message))
    }

    pub(crate) fn v1(&mut self, op: &str, request: &Value) -> Value {
        self.ok(Api::V1, op, request)
    }

    pub(crate) fn v2(&mut self, op: &str, request: &Value) -> Value {
        self.ok(Api::V2, op, request)
    }

    /// The error's code (its shape's name when it has one), and its message.
    pub(crate) fn err(&mut self, api: Api, op: &str, request: &Value) -> (String, String) {
        let e = self.run(api, op, request).unwrap_err();
        (
            e.shape
                .map_or_else(|| e.code.to_string(), |s| s.to_string()),
            e.message,
        )
    }

    pub(crate) fn served(&self, api: Api, op: &str) -> bool {
        match api {
            Api::V1 => self.v1.serves(op),
            Api::V2 => self.v2.serves(op),
        }
    }

    /// Publishes what the calls so far asked to be published, and waits for SNS to deliver it.
    pub(crate) fn deliver(&mut self) {
        let work = std::mem::take(&mut self.core.outbound);
        let peers = self.peers.clone();
        self.rt.block_on(async move {
            for item in work {
                if let Outbound::Publish { caller, target } = item {
                    crate::deliver::publish(&peers, &caller, target).await;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        });
    }

    fn caller() -> Caller {
        Caller {
            access_key_id: "test".into(),
            account_id: ACCOUNT.into(),
            region: "us-east-1".into(),
            endpoint: "http://localhost:4566".into(),
            service: None,
            session_token: None,
        }
    }

    pub(crate) fn peer(&self, service: &str, op: &str, body: &Value) -> Value {
        self.rt
            .block_on(self.peers.call("test", &Self::caller(), service, op, body))
            .unwrap_or_else(|e| panic!("{service} {op}: {}", e.message))
    }

    /// A topic with a queue subscribed to it (raw delivery); returns the topic's ARN.
    pub(crate) fn topic_to_queue(&self, name: &str) -> String {
        let topic = self.peer("sns", "CreateTopic", &json!({"Name": name}))["TopicArn"]
            .as_str()
            .unwrap()
            .to_owned();
        let policy = json!({"Version": "2012-10-17", "Statement": [{"Effect": "Allow", "Principal": {"Service": "sns.amazonaws.com"},
            "Action": "sqs:SendMessage", "Resource": format!("arn:aws:sqs:us-east-1:{ACCOUNT}:{name}")}]});
        self.peer(
            "sqs",
            "CreateQueue",
            &json!({"QueueName": name, "Attributes": {"Policy": policy.to_string()}}),
        );
        let queue = format!("arn:aws:sqs:us-east-1:{ACCOUNT}:{name}");
        self.peer(
            "sns",
            "Subscribe",
            &json!({"TopicArn": topic, "Protocol": "sqs", "Endpoint": queue,
            "Attributes": {"RawMessageDelivery": "true"}}),
        );
        topic
    }

    /// The bodies waiting in a queue, read as JSON.
    pub(crate) fn drain(&self, name: &str) -> Vec<Value> {
        let mut all = Vec::new();
        for _ in 0..5 {
            let got = self.peer(
                "sqs",
                "ReceiveMessage",
                &json!({"QueueUrl": format!("http://localhost:4566/{ACCOUNT}/{name}"),
                "MaxNumberOfMessages": 10}),
            );
            let batch = got["Messages"].as_array().cloned().unwrap_or_default();
            if batch.is_empty() {
                break;
            }
            all.extend(
                batch
                    .iter()
                    .map(|m| serde_json::from_str(m["Body"].as_str().unwrap()).unwrap()),
            );
        }
        all
    }

    /// Verifies an address or domain through v2.
    pub(crate) fn verify(&mut self, identity: &str) {
        self.v2("CreateEmailIdentity", &json!({"EmailIdentity": identity}));
    }

    /// A simple v2 send; returns the message id.
    pub(crate) fn send(&mut self, from: &str, to: &[&str], subject: &str) -> String {
        let out = self.v2("SendEmail", &json!({"FromEmailAddress": from, "Destination": {"ToAddresses": to},
            "Content": {"Simple": {"Subject": {"Data": subject}, "Body": {"Text": {"Data": "Hello"}}}}}));
        out["MessageId"].as_str().unwrap().to_owned()
    }

    /// Closes the store and opens it again from its file, as a service that went to sleep and woke does.
    pub(crate) fn reopen(&mut self) {
        if let Some(db) = self.core.db.take() {
            db.close();
        }
        self.core = Core::open_in(
            &self._dir.path().join("ses"),
            self.clock.clone(),
            Some(self.peers.clone()),
            Arc::new(Settings::default()),
        )
        .unwrap();
    }

    /// The bytes kept for a message.
    pub(crate) fn raw(&self, id: &str) -> String {
        String::from_utf8(self.core.sent_raw(id).unwrap()).unwrap()
    }
}

#[test]
fn receiving_and_the_heavy_extras_are_not_built() {
    let w = World::new();
    for op in [
        "SendEmail",
        "SendRawEmail",
        "SendTemplatedEmail",
        "SendBulkTemplatedEmail",
        "VerifyEmailIdentity",
        "GetSendQuota",
    ] {
        assert!(w.served(Api::V1, op), "v1 {op} is built");
    }
    for op in [
        "CreateReceiptRuleSet",
        "SendBounce",
        "SendCustomVerificationEmail",
    ] {
        assert!(!w.served(Api::V1, op), "v1 {op} is not built");
    }
    for op in [
        "SendEmail",
        "SendBulkEmail",
        "CreateContactList",
        "PutSuppressedDestination",
        "TestRenderEmailTemplate",
    ] {
        assert!(w.served(Api::V2, op), "v2 {op} is built");
    }
    for op in [
        "CreateDedicatedIpPool",
        "CreateExportJob",
        "PutAccountVdmAttributes",
        "CreateTenant",
    ] {
        assert!(!w.served(Api::V2, op), "v2 {op} is not built");
    }
}
