//! Container instances. Every task runs on the one local container engine and no machine registers with a cluster, so a cluster
//! has none: a list is empty, and one asked for by id is missing.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::core::Core;
use crate::errors::invalid;

/// Whether `text` (an id, or an ARN ending in one) has an id of a length ECS gives out.
pub(crate) fn id_length(text: &str) -> bool {
    matches!(text.rsplit('/').next().unwrap_or(text).len(), 32 | 36)
}

impl Core {
    pub(crate) fn list_container_instances(&self, r: &In<'_>) -> Result<Value, ApiError> {
        self.cluster(r)?;
        Ok(json!({"containerInstanceArns": []}))
    }

    pub(crate) fn describe_container_instances(&self, r: &In<'_>) -> Result<Value, ApiError> {
        self.cluster(r)?;
        let named = r.strings("containerInstances");
        if !named.iter().all(|n| id_length(n)) {
            return Err(invalid("instanceId length should be one of [32,36]"));
        }
        let failures: Vec<Value> = named
            .iter()
            .map(|n| {
                let id = n.rsplit('/').next().unwrap_or(n);
                json!({
                    "arn": format!("arn:aws:ecs:{}:{}:container-instance/{id}", r.region(), r.account()),
                    "reason": "MISSING",
                })
            })
            .collect();
        Ok(json!({"containerInstances": [], "failures": failures}))
    }
}
