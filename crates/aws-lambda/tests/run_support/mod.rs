//! Lambda on a data folder as one process has it, with SQS beside it, both reading a clock the test sets.

#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use aws_lambda::{Config, Lambda};
use aws_peers::Peers;
use aws_testkit::Harness;
use aws_wire::service::{Caller, Service};
use doze_runtime::{Clock, Ctx, ManualClock, Tasks};
use serde_json::Value;

pub(crate) const ACCOUNT: &str = "111122223333";

pub(crate) struct Run {
    pub(crate) lambda: Lambda,
    h: Harness<Lambda>,
    peers: Arc<Peers>,
    pub(crate) tasks: Tasks,
}

impl Run {
    pub(crate) fn start(dir: &Path, clock: &Arc<ManualClock>) -> Self {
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

    pub(crate) async fn ok(&self, op: &str, request: Value) -> Value {
        let mut call = self.h.call(self.h.op(op), &request).unwrap();
        call.caller = caller();
        let rest = self.lambda.rest().unwrap();
        rest.call_rest(call, None).await.unwrap().json
    }

    pub(crate) async fn sqs(&self, op: &str, body: Value) -> Value {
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
