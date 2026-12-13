//! SNS: topics (standard and FIFO), subscriptions with their confirmation rules, Publish and PublishBatch, filter policies on message
//! attributes or the message body, and fan-out to SQS and Lambda through the peer bus and to `http` and `https` endpoints, as a state machine
//! behind a lazy actor per region. State is on disk, and survives an idle reap and a restart.
//!
//! **What is stored and not delivered:** SQS, Lambda, `http` and `https` endpoints are delivered to (an endpoint is sent its
//! `SubscriptionConfirmation` and confirms through the `SubscribeURL`, `webhook.rs`). Subscriptions for
//! `email`, `email-json` and `firehose` are kept (the first two wait for a confirmation no one is sent), and SMS and mobile-push
//! messages are accepted (decision D1) and sent nowhere; the log says so for each. The SMS sandbox keeps its numbers and verifies
//! them with a one-time password written to the log and served at `/_doze/sns/DozeSmsSandbox` (`sandbox`); there are no
//! origination numbers.

mod arn;
mod authz;
mod confirm;
mod core;
mod dead_letter;
mod deliver;
mod envelope;
mod filter;
mod filter_at;
mod filter_match;
mod message;
mod model;
mod perms;
mod platform;
mod publish;
mod req;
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
use aws_wire::ApiError;
use aws_wire::service::{BoxFuture, Call, Reply, Service, Web, WebReply, WebRequest};
use doze_runtime::{Ctx, Keyed};

use crate::core::{Answer, Core};

/// The region whose files are kept in the service's directory itself.
const HOME_REGION: &str = "us-east-1";

/// The SNS service. Nothing runs until the first request.
#[derive(Debug)]
pub struct Sns {
    /// One actor per region: a topic belongs to the region that made it.
    actors: Keyed<Core>,
    /// What follows the actors' answers (`aws-actor`).
    owner: aws_actor::Owner,
}

impl Sns {
    /// Registers SNS. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        Self {
            owner: aws_actor::Owner::new(ctx.tasks.clone(), "sns"),
            actors: Keyed::new("sns", ctx, HOME_REGION),
        }
    }

    /// Sends the call to the actor of the region it was signed for.
    async fn call_actor(&self, call: Call) -> Result<Answer, String> {
        let actor = self
            .actors
            .actor(&call.caller.region)
            .map_err(|e| e.to_string())?;
        actor
            .call(crate::core::Ask::Call(Box::new(call)))
            .await
            .map_err(|e| e.to_string())
    }

    /// Asks the actor, and holds the answer until what it changed is on disk.
    async fn ask(&self, call: Call) -> Reply {
        let region = call.caller.region.clone();
        let mut answer = match self.call_actor(call).await {
            Ok(answer) => answer,
            Err(e) => Answer {
                reply: Err(ApiError::internal(e)),
                durable: None,
            },
        };
        if let Err(e) = self.owner.saved(&region, answer.durable.take()).await {
            answer.reply = Err(ApiError::internal(e.to_string()));
        }
        answer.reply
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
/// `GET /_doze/sns/DozeSmsSandbox?Region=<region>`: the SMS sandbox's numbers with their one-time passwords (`sandbox`), refused to a
/// page from another origin as the gateway refuses one at every `/_doze/` address.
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
        if let Some(refused) = aws_wire::local::guard(&request, None) {
            return refused;
        }
        let form = aws_wire::query::parse_form(&request.query);
        let region = form.get("Region").map_or(HOME_REGION, String::as_str);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let asked = match self.actors.actor(region) {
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
