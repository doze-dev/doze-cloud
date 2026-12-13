//! Tags on clusters, task definitions, tasks and services, named by ARN.

use aws_wire::ApiError;
use serde_json::{Value, json};

use crate::cluster_status::ClusterStatus;
use crate::core::Core;
use crate::model::{arn_parts, cluster_key, def_key};
use crate::req::{Req, invalid, merge_tags, tags_json, tags_of};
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
                .ok_or_else(crate::req::no_cluster),
            "task-definition" => {
                let (family, rev) = name.rsplit_once(':').ok_or_else(missing)?;
                let rev: u32 = rev.parse().map_err(|_| missing())?;
                self.defs
                    .get_mut(&def_key(&account, family, rev))
                    .map(|d| &mut d.tags)
                    .ok_or_else(missing)
            }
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

    pub(crate) fn tag_resource(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let given = tags_of(r.list("tags"));
        if given.iter().any(|(k, _)| k.starts_with("aws:")) {
            // (memory)
            return Err(invalid(
                "Tag keys cannot start with the reserved prefix 'aws:'.",
            ));
        }
        let tags = self.tags_mut(r.s("resourceArn"))?;
        let mut next = tags.clone();
        merge_tags(&mut next, given);
        if next.len() > MAX_TAGS {
            // (memory)
            return Err(invalid("The number of tags exceeds the limit of 50."));
        }
        *tags = next;
        Ok(json!({}))
    }

    pub(crate) fn untag_resource(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let keys = r.texts("tagKeys");
        let tags = self.tags_mut(r.s("resourceArn"))?;
        tags.retain(|(k, _)| !keys.contains(k));
        Ok(json!({}))
    }

    pub(crate) fn list_tags(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let tags = self.tags_mut(r.s("resourceArn"))?;
        Ok(json!({"tags": tags_json(tags)}))
    }
}
