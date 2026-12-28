//! SNS: topics (standard and FIFO), subscriptions with their confirmation rules, Publish and PublishBatch, filter policies on message
//! attributes or the message body, and fan-out to SQS and Lambda through the peer bus and to `http` and `https` endpoints, as a state machine
//! behind a lazy actor per region. State is on disk, and survives an idle reap and a restart.
//!
//! **What is stored and not delivered:** SQS, Lambda, `http` and `https` endpoints are delivered to (an endpoint is sent its
//! `SubscriptionConfirmation` and confirms through the `SubscribeURL`, `webhook.rs`). Subscriptions for
//! `email`, `email-json` and `firehose` are kept (the first two wait for a confirmation no one is sent), and SMS and mobile-push
//! messages are accepted and sent nowhere; the log says so for each. The SMS sandbox keeps its numbers and verifies
//! them with a one-time password written to the log and served at `/_doze/sns/DozeSmsSandbox` (`sandbox`); there are no
//! origination numbers.

mod arn;
mod authz;
mod confirm;
mod core;
mod dead_letter;
mod deliver;
mod envelope;
mod errors;
mod filter;
mod filter_at;
mod filter_match;
mod message;
mod model;
mod perms;
mod platform;
mod posts;
mod publish;
mod sandbox;
mod sms;
mod storage;
mod sub_attrs;
mod subs;
mod tags;
mod together;
mod topic_attrs;
mod topics;
mod webhook;
mod wildcard;

use std::sync::Arc;

use aws_model_sns::Operation;
use aws_model_sns::meta::META;
use aws_model_sns::tables::TABLES;
use aws_wire::service::{BoxFuture, Call, Reply, Service, Web, WebReply, WebRequest};
use doze_runtime::Ctx;

use crate::core::Core;

/// The SNS service. Nothing runs until the first request.
#[derive(Debug)]
pub struct Sns {
    /// One actor per region (a topic belongs to the region that made it), and what follows their answers.
    driver: Arc<aws_actor::Driver<Core>>,
    ctx: Arc<Ctx>,
    /// The POSTs this process makes, by their rows' keys.
    in_hand: Arc<aws_actor::InHand>,
}

impl Sns {
    /// Registers SNS. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        Self {
            driver: Arc::new(aws_actor::Driver::keyed(
                "sns",
                Arc::clone(&ctx),
                aws_core::regions::HOME,
            )),
            ctx,
            in_hand: Arc::default(),
        }
    }

    /// Makes the POSTs to `http` endpoints an earlier run accepted and did not finish.
    pub async fn resume(&self) {
        let start = self.in_hand.resuming();
        for region in self.driver.regions() {
            match self.driver.ask(&region, crate::core::Ask::Left).await {
                Ok((_, mut answer)) => {
                    // Not what a call to this process made meanwhile.
                    answer.due.retain(|d| start.take(&d.key));
                    self.way(&region).send(&self.ctx.tasks, answer.due);
                }
                Err(e) => tracing::warn!(
                    region,
                    "http deliveries left by an earlier run could not be read: {}",
                    e.message
                ),
            }
        }
    }

    fn way(&self, region: &str) -> posts::Way {
        posts::Way {
            driver: Arc::clone(&self.driver),
            region: region.to_owned(),
            peers: self
                .ctx
                .ext
                .as_ref()
                .and_then(|e| Arc::clone(e).downcast().ok()),
            clock: Arc::clone(&self.ctx.clock),
            stop: self.ctx.tasks.stopping(),
            in_hand: Arc::clone(&self.in_hand),
        }
    }

    /// Asks the actor of the region the call was signed for, and holds the answer until what it changed is on disk; then the POSTs
    /// it made are sent. A call that may make one goes on when its caller hangs up: its POSTs would wait for the next start.
    async fn ask(&self, call: Call) -> Reply {
        let region = call.caller.region.clone();
        let posts = matches!(
            Operation::from_index(call.op),
            Some(Operation::Publish | Operation::PublishBatch | Operation::Subscribe)
        );
        let ask = crate::core::Ask::Call(Box::new(call));
        if !posts {
            return self.driver.reply(&region, ask).await;
        }
        let (way, tasks) = (self.way(&region), self.ctx.tasks.clone());
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.ctx.tasks.spawn(async move {
            // WHY: the caller may have hung up; the call was made all the same.
            drop(tx.send(way.call(&tasks, ask).await));
        });
        rx.await
            .unwrap_or_else(|_| Err(aws_wire::ApiError::internal("SNS is stopping")))
    }
}

impl Service for Sns {
    fn storage(&self) -> Option<&dyn aws_wire::storage::Storage> {
        Some(self)
    }

    fn meta(&self) -> &'static aws_schema::meta::ServiceMeta {
        &META
    }

    fn tables(&self) -> &'static aws_schema::tables::Tables {
        &TABLES
    }

    fn serves(&self, op: u32) -> bool {
        Operation::from_index(op).is_some_and(core::built)
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(self.ask(call))
    }

    fn web(&self) -> Option<&dyn Web> {
        Some(self)
    }
}

/// The `SubscribeURL` an `http` endpoint is sent: an unsigned `ConfirmSubscription`, as AWS's is. And doze's own
/// `GET /_doze/sns/DozeSmsSandbox?Region=<region>`: the SMS sandbox's numbers with their one-time passwords (`sandbox`), guarded by the
/// gateway as every `/_doze/` address is.
impl Web for Sns {
    fn owns(&self, _host: &str, path: &str) -> bool {
        path == webhook::CONFIRM_PATH || path == SANDBOX_PATH
    }

    fn serve(&self, request: WebRequest) -> BoxFuture<'_, WebReply> {
        if request.path == SANDBOX_PATH {
            return Box::pin(self.sandbox_numbers(request));
        }
        Box::pin(self.confirm_by_url(request))
    }
}

/// Where the sandbox's passwords are read.
const SANDBOX_PATH: &str = "/_doze/sns/DozeSmsSandbox";

impl Sns {
    async fn sandbox_numbers(&self, request: WebRequest) -> WebReply {
        let reply = |status: u16, body: serde_json::Value| WebReply {
            status,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: body.to_string().into(),
        };
        let form = aws_wire::query::parse_form(&request.query);
        let region = form
            .get("Region")
            .map_or(aws_core::regions::HOME, String::as_str);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let asked = match self.driver.actor(region) {
            Ok(actor) => actor.call(crate::core::Ask::Sandbox(tx)).await.is_ok(),
            Err(_) => false,
        };
        match rx.await {
            Ok(view) if asked => reply(200, view),
            _ => reply(
                500,
                serde_json::json!({"Code": "InternalFailure", "Message": "SNS could not be asked."}),
            ),
        }
    }
}

/// Whether `text` is a filter policy this service accepts, for the scope of message attributes (`body` false) or of the message body.
/// Exists so the parser can be fuzzed.
#[doc(hidden)]
#[must_use]
pub fn check_filter_policy(text: &str, body: bool) -> bool {
    filter::parse(text, body).is_ok()
}

#[cfg(test)]
mod tests;
