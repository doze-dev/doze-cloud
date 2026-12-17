//! SES, both APIs over one store: v1 (`email`, awsQuery) and v2 (`sesv2`, REST JSON), which sign alike (`ses`) and share every
//! identity, template, configuration set and sent message. One lazy actor serves every region, so the bound on sent mail is one
//! bound; nothing runs until the first request.
//!
//! **Sending** builds the message (or reads a raw one), keeps it under the data directory with its events, and publishes those
//! events (SNS, EventBridge, CloudWatch) through the peer bus. Nothing leaves the machine: the mailbox simulator's addresses
//! behave as AWS documents, every other address is delivered (there is no receiving server), and a bounce or complaint for a real
//! address is made to happen through the doze address `/_doze/ses/` (`web.rs`), which also lists and reads sent mail. When the
//! person names an SMTP server, a copy goes to the recipients its allowlist names (`relay.rs`).
//!
//! **Not built:** receiving (receipt rules and filters, `SendBounce`), custom verification emails, dedicated IPs, the
//! deliverability dashboard, Virtual Deliverability Manager, export and import jobs, tenants, multi-region endpoints.

mod account;
mod address;
mod answer;
mod api;
mod authz;
mod config_sets;
mod contacts;
mod core;
mod deliver;
mod errors;
mod events;
mod identities;
mod ids;
mod local;
mod mail;
mod mime;
mod model;
mod page;
mod parse;
mod publish;
mod references;
mod relay;
mod render;
mod send;
mod settings;
mod smtp;
mod storage;
mod suppression;
mod tags;
mod templates;
mod v1;
mod v1_identities;
mod v1_send;
mod v1_sets;
mod v2;
mod v2_identities;
mod v2_send;
mod validation;
mod web;

use std::sync::Arc;

use aws_peers::Peers;
use aws_schema::json::Violation;
use aws_schema::meta::ServiceMeta;
use aws_schema::patterns::Patterns;
use aws_schema::tables::Tables;
use aws_wire::ApiError;
use aws_wire::handler::reply_json;
use aws_wire::rest::{RestReply, RestService, Upload};
use aws_wire::service::{BoxFuture, Call, Reply, Service, Web, WebReply, WebRequest};
use doze_runtime::{Ctx, Tasks};
use serde_json::Value;

use crate::api::Api;
use crate::core::{Answer, Ask, Core, Ext};
pub use crate::settings::{Pools, Relay, Security, Settings};

/// What both APIs share: the actor, and where outbound work runs.
#[derive(Debug)]
struct Shared {
    /// The one actor, and what follows its answers.
    driver: aws_actor::Driver<Core>,
    tasks: Tasks,
    peers: Option<Arc<Peers>>,
}

impl Shared {
    /// Asks the actor; waits until what it changed is on disk, then starts what it asked to be done.
    async fn ask(&self, ask: Ask) -> Answer {
        let mut answer = match self.driver.ask("", ask).await {
            Ok((_, answer)) => answer,
            Err(e) => Answer {
                reply: Err(e),
                durable: None,
                outbound: Vec::new(),
                file: None,
            },
        };
        // The mail it took is sent once it is on disk, whether or not the caller still waits; none of it if the save failed.
        let (saved, outbound) = (answer.durable.take(), std::mem::take(&mut answer.outbound));
        let then = (!outbound.is_empty()).then(|| {
            let (peers, tasks) = (self.peers.clone(), self.tasks.clone());
            let done = relay::Done(self.driver.actor("").ok());
            async move {
                deliver::spawn_all(peers.as_ref(), &tasks, &done, outbound);
            }
        });
        if let Err(e) = self.driver.settle("", saved, then).await {
            answer.reply = Err(e);
        }
        answer
    }

    async fn call(&self, call: Call, api: Api) -> Result<Value, ApiError> {
        self.ask(Ask::Call(Box::new(call), api)).await.reply
    }
}

/// SES v1 (`email`, 2010-12-01). Owns the doze address `/_doze/ses/`.
#[derive(Debug)]
pub struct SesV1 {
    shared: Arc<Shared>,
    patterns: Patterns,
}

/// SES v2 (`sesv2`, 2019-09-27).
#[derive(Debug)]
pub struct SesV2 {
    shared: Arc<Shared>,
    patterns: Patterns,
}

/// Registers SES: both APIs over one actor. `ctx` says where its files live; `peers` is the bus events go out on.
#[must_use]
pub fn services(ctx: &Arc<Ctx>, peers: Option<Arc<Peers>>, settings: Settings) -> (SesV1, SesV2) {
    let ext = Ext {
        peers: peers.clone(),
        settings: Arc::new(settings),
    };
    let own = Arc::new(Ctx {
        dir: ctx.dir.clone(),
        idle: ctx.idle,
        tasks: ctx.tasks.clone(),
        clock: Arc::clone(&ctx.clock),
        ext: Some(Arc::new(ext)),
    });
    let shared = Arc::new_cyclic(|me: &std::sync::Weak<Shared>| {
        let me = me.clone();
        // A data question goes as a call goes: what it changed is on disk before it is answered.
        let driver = aws_actor::Driver::one("ses", own, crate::core::FILE).send_data(Box::new(
            move |_, req| {
                let me = me.upgrade();
                Box::pin(async move {
                    match me {
                        Some(me) => me.ask(req).await.reply.is_ok(),
                        None => false,
                    }
                })
            },
        ));
        Shared {
            driver,
            tasks: ctx.tasks.clone(),
            peers,
        }
    });
    (
        SesV1 {
            shared: Arc::clone(&shared),
            patterns: Patterns::new(&aws_model_ses::tables::TABLES),
        },
        SesV2 {
            shared,
            patterns: Patterns::new(&aws_model_sesv2::tables::TABLES),
        },
    )
}

impl Service for SesV1 {
    fn storage(&self) -> Option<&dyn aws_wire::storage::Storage> {
        Some(self)
    }

    fn meta(&self) -> &'static ServiceMeta {
        &aws_model_ses::meta::META
    }

    fn tables(&self) -> &'static Tables {
        &aws_model_ses::tables::TABLES
    }

    fn serves(&self, op: u32) -> bool {
        aws_model_ses::Operation::from_index(op).is_some_and(v1::built)
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async move {
            let op = call.op;
            let value = self.shared.call(call, Api::V1).await?;
            reply_json(&aws_model_ses::tables::TABLES, &self.patterns, op, &value)
        })
    }

    fn web(&self) -> Option<&dyn Web> {
        Some(self)
    }

    fn invalid(&self, violation: &Violation) -> ApiError {
        validation::v1(violation)
    }
}

impl Web for SesV1 {
    fn owns(&self, _host: &str, path: &str) -> bool {
        path.starts_with(web::PATH)
    }

    /// Sent mail is read here: guarded as every `/_doze/` address is.
    fn local(&self) -> bool {
        true
    }

    fn serve(&self, request: WebRequest) -> BoxFuture<'_, WebReply> {
        Box::pin(async move { web::serve(&self.shared, &request).await })
    }
}

impl Service for SesV2 {
    fn meta(&self) -> &'static ServiceMeta {
        &aws_model_sesv2::meta::META
    }

    fn tables(&self) -> &'static Tables {
        &aws_model_sesv2::tables::TABLES
    }

    fn serves(&self, op: u32) -> bool {
        aws_model_sesv2::Operation::from_index(op).is_some_and(v2::built)
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async move {
            let op = call.op;
            let value = self.shared.call(call, Api::V2).await?;
            reply_json(&aws_model_sesv2::tables::TABLES, &self.patterns, op, &value)
        })
    }

    fn rest(&self) -> Option<&dyn RestService> {
        Some(self)
    }

    fn unrouted_query(&self) -> &'static [&'static str] {
        // An SDK writes an empty `TagKeys` as no parameter at all; the call is still `UntagResource`, refused for it.
        &["TagKeys"]
    }

    fn invalid(&self, violation: &Violation) -> ApiError {
        validation::v2(&self.patterns, violation, None)
    }

    fn invalid_in(&self, violation: &Violation, body: &str) -> ApiError {
        validation::v2(&self.patterns, violation, Some(body))
    }
}

impl RestService for SesV2 {
    fn call_rest(
        &self,
        call: Call,
        _upload: Option<Box<dyn Upload>>,
    ) -> BoxFuture<'_, Result<RestReply, ApiError>> {
        Box::pin(async move {
            let json = self.shared.call(call, Api::V2).await?;
            Ok(RestReply {
                json,
                status: None,
                body: None,
            })
        })
    }
}

/// Whether `template` renders with the JSON `data` (SES's Handlebars). Exists so the renderer can be fuzzed.
#[doc(hidden)]
#[must_use]
pub fn render_template(template: &str, data: &str) -> bool {
    let data = serde_json::from_str(data).unwrap_or(Value::Null);
    render::render(template, &data).is_ok()
}

#[cfg(test)]
mod tests;
