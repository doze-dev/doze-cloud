//! SSM: Parameter Store (parameters with versions, labels, tags and paths, and AWS's read-only public parameters under
//! `/aws/service/`), documents (kept, versioned and shared, never run) and the service settings, as a state machine behind a lazy
//! actor. State is on disk, and survives an idle reap and a restart. The other half of SSM (Run Command, Automation executions,
//! Session Manager, associations, inventory, patching, maintenance windows) is refused by name before its request is read.

mod authz;
mod core;
mod doc_review;
mod doc_share;
mod doc_shown;
mod doc_storage;
mod document;
mod documents;
mod kms;
mod label;
mod list;
mod model;
mod name;
mod namespace;
mod page;
mod policy;
mod public;
mod read;
mod reference;
mod resource_policy;
mod settings;
mod storage;
mod tags;
mod write;

use std::sync::Arc;

use aws_model_ssm::Operation;
use aws_model_ssm::meta::META;
use aws_model_ssm::tables::TABLES;
use aws_schema::json::Violation;
use aws_wire::ApiError;
use aws_wire::service::{BoxFuture, Call, Reply, Service};
use doze_runtime::{Ctx, Keyed};

use crate::core::{Answer, Core};

/// The region whose files are kept in the service's directory itself (state written before regions were kept apart is its).
const HOME_REGION: &str = "us-east-1";

/// The Parameter Store service. Nothing runs until the first request.
#[derive(Debug)]
pub struct Ssm {
    /// One actor per region: a queue, parameter, secret or key belongs to the region that made it.
    actors: Keyed<Core>,
    /// What follows the actors' answers (`aws-actor`).
    owner: aws_actor::Owner,
}

impl Ssm {
    /// Registers Parameter Store. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        Self {
            owner: aws_actor::Owner::new(ctx.tasks.clone(), "ssm"),
            actors: Keyed::new("ssm", ctx, HOME_REGION),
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

    /// Asks the actor, and holds the answer until what it changed is on disk (a failed save reopens the actor from disk).
    async fn ask(&self, call: Call) -> Reply {
        let region = call.caller.region.clone();
        let mut answer = match self.call_actor(call).await {
            Ok(answer) => answer,
            Err(e) => Answer {
                reply: Err(ApiError::internal(e.to_string())),
                durable: None,
            },
        };
        if let Err(e) = self.owner.saved(&region, answer.durable.take()).await {
            answer.reply = Err(ApiError::internal(e.to_string()));
        }
        answer.reply
    }
}

impl Service for Ssm {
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

    /// The Coral front end's wording, with SSM's two departures (recorded 2026-11-15): a resource type that is not one is named
    /// without its value, and a pattern of the form `^(...)$` is printed without its anchors and its group.
    fn invalid(&self, violation: &Violation) -> ApiError {
        let mut error = aws_wire::service::default_invalid(&TABLES, violation);
        match violation {
            Violation::Enum { member, .. }
                if TABLES
                    .member(*member)
                    .is_some_and(|m| m.name == "ResourceType") =>
            {
                error.message = "1 validation error detected: Value at 'resourceType' failed to satisfy constraint: Member is not a valid resourceType".to_owned();
            }
            Violation::Pattern { .. } => {
                if let Some((head, tail)) = error.message.split_once("pattern: (")
                    && let Some(inner) = tail.strip_suffix(')')
                {
                    error.message = format!("{head}pattern: {inner}");
                }
            }
            _ => {}
        }
        error
    }
}

#[cfg(test)]
mod tests;

/// Whether `text` is a policies document this service accepts. Exists so the parser can be fuzzed.
#[doc(hidden)]
#[must_use]
pub fn check_policies(text: &str) -> bool {
    policy::parse(text).is_ok()
}
