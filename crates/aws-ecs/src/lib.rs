//! ECS: clusters and task definitions as a state machine behind a lazy actor per region.
//!
//! Nothing runs, and no file is opened, until the first request. Operations not built are held (accepted and stored) or refused
//! by name by the gateway (`docs/aws/ecs.md`, `docs/aws/COMPATIBILITY.md`).

mod authz;
mod clusters;
mod core;
mod defcheck;
mod model;
mod req;
mod storage;
mod tags;
mod taskdefs;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use aws_model_ecs::Operation;
use aws_model_ecs::meta::META;
use aws_model_ecs::tables::TABLES;
use aws_schema::meta::ServiceMeta;
use aws_schema::patterns::Patterns;
use aws_schema::tables::Tables;
use aws_wire::ApiError;
use aws_wire::handler::reply_json;
use aws_wire::service::{BoxFuture, Call, Reply, Service};
use doze_runtime::{Ctx, Keyed, Lazy};
use serde_json::Value;

use crate::core::{Core, Request};

/// The region whose files are kept in the service's directory itself.
const HOME_REGION: &str = "us-east-1";

/// The ECS service.
#[derive(Debug)]
pub struct Ecs {
    actors: Keyed<Core>,
    patterns: Patterns,
}

impl Ecs {
    /// Registers ECS. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        Self {
            actors: Keyed::new("ecs", ctx, HOME_REGION),
            patterns: Patterns::new(&TABLES),
        }
    }

    pub(crate) fn regions(&self) -> Vec<String> {
        self.actors.keys_on_disk()
    }

    /// Asks the region's actor and waits until what it changed is on disk.
    pub(crate) async fn ask(&self, region: &str, req: Request) -> Result<Value, ApiError> {
        let actor: Arc<Lazy<Core>> = self
            .actors
            .actor(region)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let answer = actor
            .call(req)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        if let Some(saved) = answer.durable
            && let Err(e) = saved.await
        {
            return Err(ApiError::internal(format!("could not save: {e}")));
        }
        answer.reply
    }
}

impl Service for Ecs {
    fn storage(&self) -> Option<&dyn aws_wire::storage::Storage> {
        Some(self)
    }

    fn meta(&self) -> &'static ServiceMeta {
        &META
    }

    fn tables(&self) -> &'static Tables {
        &TABLES
    }

    fn serves(&self, op: u32) -> bool {
        Operation::from_index(op).is_some_and(core::built)
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async move {
            let (op, region) = (call.op, call.caller.region.clone());
            let value = self.ask(&region, Request::Call(Box::new(call))).await?;
            reply_json(&TABLES, &self.patterns, op, &value)
        })
    }
}
