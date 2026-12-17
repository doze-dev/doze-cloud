//! Tags on clusters, task definitions, tasks, services, task sets and capacity providers, named by ARN.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::cluster_status::ClusterStatus;
use crate::core::Core;
use crate::errors::invalid;
use crate::model::{arn_parts, cluster_key, def_key};
use crate::service_status::ServiceStatus;

/// The most tags a resource holds.
const MAX_TAGS: usize = 50;

impl Core {
    /// The tags of the resource `arn` names.
    fn tags_mut(&mut self, arn: &str) -> Result<&mut Vec<(String, String)>, ApiError> {
        // (memory)
        let missing = || invalid("The specified resource is not valid.");
        let (_, account, kind, name) = arn_parts(arn).ok_or_else(missing)?;
        match kind.as_str() {
            "cluster" => self
                .clusters
                .get_mut(&cluster_key(&account, &name))
                .filter(|c| c.status == ClusterStatus::Active)
                .map(|c| &mut c.tags)
                .ok_or_else(crate::errors::no_cluster),
            "task-definition" => {
                let (family, rev) = name.rsplit_once(':').ok_or_else(missing)?;
                let rev: u32 = rev.parse().map_err(|_| missing())?;
                self.defs
                    .get_mut(&def_key(&account, family, rev))
                    .map(|d| &mut d.tags)
                    .ok_or_else(missing)
            }
            "capacity-provider" => self
                .providers
                .get_mut(&crate::capacity::key(&account, &name))
                .map(|p| &mut p.tags)
                .ok_or_else(missing),
            "task-set" => self
                .task_set_tags_mut(&account, arn, &name)
                .ok_or_else(missing),
            _ => self
                .more_tags_mut(&account, &kind, &name)
                .ok_or_else(missing),
        }
    }

    /// Tags of tasks and services (`task/<cluster>/<id>`, `service/<cluster>/<name>`).
    fn more_tags_mut(
        &mut self,
        account: &str,
        kind: &str,
        name: &str,
    ) -> Option<&mut Vec<(String, String)>> {
        let (cluster, last) = name.split_once('/')?;
        match kind {
            "task" => self
                .tasks
                .get_mut(&crate::taskmodel::task_key(account, cluster, last))
                .map(|t| &mut t.tags),
            "service" => self
                .services
                .get_mut(&crate::svcmodel::service_key(account, cluster, last))
                .filter(|s| s.status != ServiceStatus::Inactive)
                .map(|s| &mut s.tags),
            _ => None,
        }
    }

    pub(crate) fn tag_resource(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let given = given(r)?;
        let tags = self.tags_mut(r.s("resourceArn"))?;
        let mut next = tags.clone();
        merge_tags(&mut next, given);
        if next.len() > MAX_TAGS {
            return Err(too_many());
        }
        *tags = next;
        Ok(json!({}))
    }

    pub(crate) fn untag_resource(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let keys = r.strings("tagKeys");
        let tags = self.tags_mut(r.s("resourceArn"))?;
        tags.retain(|(k, _)| !keys.contains(k));
        Ok(json!({}))
    }

    pub(crate) fn list_tags(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let tags = self.tags_mut(r.s("resourceArn"))?;
        Ok(json!({"tags": tags_json(tags)}))
    }
}

/// The tags a request gives a resource, checked: no key of AWS's own, no key twice, no more than a resource holds.
///
/// # Errors
/// `InvalidParameterException` naming the rule that is broken.
pub(crate) fn given(r: &In<'_>) -> Result<Vec<(String, String)>, ApiError> {
    let tags = r.key_values("tags", "key", "value");
    if tags.iter().any(|(k, _)| k.starts_with("aws:")) {
        return Err(invalid("Tag key must not start with aws:"));
    }
    let listed = r.list("tags");
    let mut keys = std::collections::HashSet::new();
    if !listed
        .iter()
        .filter_map(|t| t.opt("key"))
        .all(|k| keys.insert(k))
    {
        return Err(invalid("Multiple tags contain the same key."));
    }
    if tags.len() > MAX_TAGS {
        return Err(too_many());
    }
    Ok(tags)
}

fn too_many() -> ApiError {
    // (unrecorded)
    invalid("The number of tags exceeds the limit of 50.")
}

/// Pairs as `[{"key":..,"value":..}]`.
pub(crate) fn tags_json(tags: &[(String, String)]) -> Value {
    aws_wire::tags::list_lower_case(tags)
}

/// Adds `tags` to `into`, replacing a key already there.
pub(crate) fn merge_tags(into: &mut Vec<(String, String)>, tags: Vec<(String, String)>) {
    for (k, v) in tags {
        match into.iter_mut().find(|(have, _)| *have == k) {
            Some(slot) => slot.1 = v,
            None => into.push((k, v)),
        }
    }
}
