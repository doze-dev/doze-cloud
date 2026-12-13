//! Clusters: create (again is the same cluster), describe, list, update, settings, capacity providers, delete (refused while
//! services or tasks are active; the cluster is then `INACTIVE` and still described).

use aws_wire::ApiError;
use serde_json::{Map, Value, json};

use crate::cluster_status::ClusterStatus;
use crate::core::Core;
use crate::model::{Cluster, arn_parts, cluster_arn, cluster_key, is_name};
use crate::req::{Req, client, invalid, no_cluster, page, tags_json, with_token};
use crate::service_status::ServiceStatus;
use crate::task_status::TaskStatus;

impl Core {
    fn cluster_mut(&mut self, r: &Req<'_>, member: &str) -> Result<&mut Cluster, ApiError> {
        let name = name_of(r.s(member));
        self.clusters
            .get_mut(&cluster_key(r.account(), &name))
            .filter(|c| c.status == ClusterStatus::Active)
            .ok_or_else(no_cluster)
    }

    /// A cluster as `DescribeClusters` and the calls that answer one show it.
    pub(crate) fn cluster_view(&self, region: &str, c: &Cluster, r: &Req<'_>) -> Value {
        let (running, pending, services) = self.counts(c);
        let mut out = Map::new();
        out.insert(
            "clusterArn".into(),
            json!(cluster_arn(region, &c.account, &c.name)),
        );
        out.insert("clusterName".into(), json!(c.name));
        out.insert("status".into(), json!(c.status));
        out.insert("registeredContainerInstancesCount".into(), json!(0));
        out.insert("runningTasksCount".into(), json!(running));
        out.insert("pendingTasksCount".into(), json!(pending));
        out.insert("activeServicesCount".into(), json!(services));
        out.insert("statistics".into(), json!([]));
        out.insert("tags".into(), tags_json(&c.tags));
        let settings: Vec<Value> = c
            .settings
            .iter()
            .map(|(n, v)| json!({"name": n, "value": v}))
            .collect();
        out.insert("settings".into(), Value::Array(settings));
        out.insert("capacityProviders".into(), json!(c.capacity_providers));
        let parse = |t: &Option<String>| t.as_deref().and_then(|t| serde_json::from_str(t).ok());
        out.insert(
            "defaultCapacityProviderStrategy".into(),
            parse(&c.strategy).unwrap_or_else(|| json!([])),
        );
        if let Some(conf) = parse(&c.configuration) {
            out.insert("configuration".into(), conf);
        }
        if let Some(ns) = &c.namespace {
            out.insert("serviceConnectDefaults".into(), json!({"namespace": ns}));
        }
        // Tags only when asked for, as AWS answers.
        if !r.includes("TAGS") && r.call.op != create_op() {
            out.remove("tags");
        }
        Value::Object(out)
    }

    pub(crate) fn create_cluster(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let name = r.opt("clusterName").unwrap_or("default").to_owned();
        if !is_name(&name) {
            // (memory)
            return Err(invalid(
                "Cluster name can only contain letters, numbers, hyphens and underscores, and be up to 255 characters long.",
            ));
        }
        let providers = providers_of(r)?;
        let key = cluster_key(r.account(), &name);
        if let Some(c) = self
            .clusters
            .get(&key)
            .filter(|c| c.status == ClusterStatus::Active)
        {
            return Ok(json!({"cluster": self.cluster_view(r.region(), c, r)}));
        }
        let c = Cluster {
            account: r.account().to_owned(),
            name,
            status: ClusterStatus::Active,
            created_ms: self.now_ms(),
            tags: r.tags(),
            settings: settings_of(r)
                .unwrap_or_else(|| vec![("containerInsights".into(), "disabled".into())]),
            configuration: r.v.get("configuration").map(Value::to_string),
            capacity_providers: providers,
            strategy: r
                .v
                .get("defaultCapacityProviderStrategy")
                .map(Value::to_string),
            namespace: namespace_of(r),
        };
        let view = self.cluster_view(r.region(), &c, r);
        self.clusters.insert(key, c);
        Ok(json!({"cluster": view}))
    }

    pub(crate) fn describe_clusters(&self, r: &Req<'_>) -> Value {
        let mut names = r.texts("clusters");
        if names.is_empty() {
            names.push("default".into());
        }
        let (mut found, mut failures) = (Vec::new(), Vec::new());
        for asked in names {
            let name = name_of(&asked);
            match self.clusters.get(&cluster_key(r.account(), &name)) {
                Some(c) => found.push(self.cluster_view(r.region(), c, r)),
                None => failures.push(json!({
                    "arn": cluster_arn(r.region(), r.account(), &name),
                    "reason": "MISSING",
                })),
            }
        }
        json!({"clusters": found, "failures": failures})
    }

    pub(crate) fn list_clusters(&self, r: &Req<'_>) -> Result<Value, ApiError> {
        let prefix = format!("{}/", r.account());
        let items = self
            .clusters
            .with_prefix(&prefix)
            .filter(|(_, c)| c.status == ClusterStatus::Active)
            .map(|(k, c)| (k.to_owned(), cluster_arn(r.region(), &c.account, &c.name)));
        let (arns, token) = page(items, r, (100, 100))?;
        Ok(with_token(json!({"clusterArns": arns}), token))
    }

    pub(crate) fn delete_cluster(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let (running, pending, services) = {
            let c = self.cluster_mut(r, "cluster")?.clone();
            self.counts(&c)
        };
        if services > 0 {
            // (memory)
            return Err(ApiError::modeled(
                "ClusterContainsServicesException",
                "The Cluster cannot be deleted while Services are active.",
            ));
        }
        if running + pending > 0 {
            // (memory)
            return Err(ApiError::modeled(
                "ClusterContainsTasksException",
                "The Cluster cannot be deleted while Tasks are active.",
            ));
        }
        let c = self.cluster_mut(r, "cluster")?;
        c.status = ClusterStatus::Inactive;
        let c = c.clone();
        self.effects
            .push(crate::core::Effect::ClusterGone(c.name.clone()));
        Ok(json!({"cluster": self.cluster_view(r.region(), &c, r)}))
    }

    pub(crate) fn update_cluster(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let settings = settings_of(r);
        let (conf, ns) = (
            r.v.get("configuration").map(Value::to_string),
            namespace_of(r),
        );
        let c = self.cluster_mut(r, "cluster")?;
        if let Some(s) = settings {
            merge_settings(&mut c.settings, s);
        }
        if conf.is_some() {
            c.configuration = conf;
        }
        if ns.is_some() {
            c.namespace = ns;
        }
        let c = c.clone();
        Ok(json!({"cluster": self.cluster_view(r.region(), &c, r)}))
    }

    pub(crate) fn update_cluster_settings(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let settings = settings_of(r).unwrap_or_default();
        let c = self.cluster_mut(r, "cluster")?;
        merge_settings(&mut c.settings, settings);
        let c = c.clone();
        Ok(json!({"cluster": self.cluster_view(r.region(), &c, r)}))
    }

    pub(crate) fn put_capacity_providers(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let providers = providers_of(r)?;
        let strategy =
            r.v.get("defaultCapacityProviderStrategy")
                .map(Value::to_string);
        let c = self.cluster_mut(r, "cluster")?;
        c.capacity_providers = providers;
        c.strategy = strategy;
        let c = c.clone();
        Ok(json!({"cluster": self.cluster_view(r.region(), &c, r)}))
    }

    /// Running tasks, pending tasks and active services of a cluster.
    pub(crate) fn counts(&self, c: &Cluster) -> (usize, usize, usize) {
        let prefix = format!("{}/{}/", c.account, c.name);
        let (mut running, mut pending) = (0, 0);
        for (_, t) in self.tasks.with_prefix(&prefix) {
            match t.last_status {
                TaskStatus::Running => running += 1,
                TaskStatus::Stopped => {}
                TaskStatus::Provisioning | TaskStatus::Pending | TaskStatus::Deprovisioning => {
                    pending += 1;
                }
            }
        }
        let services = self
            .services
            .with_prefix(&prefix)
            .filter(|(_, s)| s.status == ServiceStatus::Active)
            .count();
        (running, pending, services)
    }

    /// The cluster a request names in `cluster` (`default` when it names none).
    pub(crate) fn cluster_name(r: &Req<'_>) -> String {
        r.opt("cluster")
            .map_or_else(|| "default".to_owned(), name_of)
    }

    /// The active cluster a request names.
    pub(crate) fn cluster(&self, r: &Req<'_>) -> Result<&Cluster, ApiError> {
        self.clusters
            .get(&cluster_key(r.account(), &Self::cluster_name(r)))
            .filter(|c| c.status == ClusterStatus::Active)
            .ok_or_else(no_cluster)
    }
}

/// `CreateCluster`'s operation index, whose answer carries the tags it was given.
fn create_op() -> u32 {
    aws_model_ecs::Operation::CreateCluster as u32
}

/// A service's name from a name or its ARN (`.../service/<cluster>/<name>`).
pub(crate) fn name_of_service(text: &str) -> String {
    text.rsplit('/').next().unwrap_or(text).to_owned()
}

/// A cluster's name from a name or its ARN.
pub(crate) fn name_of(text: &str) -> String {
    match arn_parts(text) {
        Some((_, _, kind, name)) if kind == "cluster" => name,
        _ => text.to_owned(),
    }
}

fn settings_of(r: &Req<'_>) -> Option<Vec<(String, String)>> {
    r.v.get("settings").and_then(Value::as_array).map(|a| {
        a.iter()
            .map(|s| {
                let get = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or_default();
                (get("name").to_owned(), get("value").to_owned())
            })
            .collect()
    })
}

fn merge_settings(into: &mut Vec<(String, String)>, settings: Vec<(String, String)>) {
    for (n, v) in settings {
        match into.iter_mut().find(|(have, _)| *have == n) {
            Some(slot) => slot.1 = v,
            None => into.push((n, v)),
        }
    }
}

fn namespace_of(r: &Req<'_>) -> Option<String> {
    r.v.get("serviceConnectDefaults")
        .and_then(|d| d.get("namespace"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// The capacity providers named, kept as given (`FARGATE`, `FARGATE_SPOT` and any other: every task runs on the engine).
fn providers_of(r: &Req<'_>) -> Result<Vec<String>, ApiError> {
    let list = r.texts("capacityProviders");
    if list.iter().any(String::is_empty) {
        // (memory)
        return Err(client("The specified capacity provider is not valid."));
    }
    Ok(list)
}
