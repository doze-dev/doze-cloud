//! Clusters: create (again is the same cluster), describe, list, update, settings, capacity providers, delete (refused while
//! services or tasks are active; the cluster is then `INACTIVE` and still described).

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Map, Value, json};

use crate::answer::{page, with_token};
use crate::cluster_status::ClusterStatus;
use crate::core::Core;
use crate::errors::{client, invalid, no_cluster};
use crate::model::{Cluster, arn_parts, cluster_arn, cluster_key, is_name};
use crate::service_status::ServiceStatus;
use crate::tags::tags_json;
use crate::task_status::TaskStatus;

impl Core {
    /// The active cluster a request changes: one that was deleted is told apart from one that was never made.
    fn cluster_mut(&mut self, r: &In<'_>, member: &str) -> Result<&mut Cluster, ApiError> {
        let name = name_of(r.s(member));
        let c = self
            .clusters
            .get_mut(&cluster_key(r.account(), &name))
            .ok_or_else(no_cluster)?;
        if c.status != ClusterStatus::Active {
            return Err(client(format!("Cluster {name} is not in ACTIVE state")));
        }
        Ok(c)
    }

    /// A cluster as `DescribeClusters` and the calls that answer one show it, with the parts `shown` names.
    pub(crate) fn cluster_view(&self, region: &str, c: &Cluster, shown: Shown) -> Value {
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
        let statistics = if shown.statistics {
            self.statistics(c)
        } else {
            json!([])
        };
        out.insert("statistics".into(), statistics);
        let tags = if shown.tags {
            tags_json(&c.tags)
        } else {
            json!([])
        };
        out.insert("tags".into(), tags);
        let settings: Vec<Value> = c
            .settings
            .iter()
            .filter(|_| shown.settings)
            .map(|(n, v)| json!({"name": n, "value": v}))
            .collect();
        out.insert("settings".into(), Value::Array(settings));
        out.insert("capacityProviders".into(), json!(c.capacity_providers));
        let parse = |t: &Option<String>| t.as_deref().and_then(|t| serde_json::from_str(t).ok());
        out.insert(
            "defaultCapacityProviderStrategy".into(),
            parse(&c.strategy).unwrap_or_else(|| json!([])),
        );
        match shown.attachments {
            Attachments::Left => {}
            Attachments::Read => {
                out.insert("attachments".into(), json!([]));
                if !c.capacity_providers.is_empty() {
                    out.insert("attachmentsStatus".into(), json!("UPDATE_COMPLETE"));
                }
            }
            Attachments::Bare => {
                out.insert("attachments".into(), json!([]));
            }
            Attachments::Changing => {
                out.insert("attachments".into(), json!([]));
                out.insert("attachmentsStatus".into(), json!("UPDATE_IN_PROGRESS"));
            }
        }
        if let Some(conf) = parse(&c.configuration).filter(|_| shown.configuration) {
            out.insert("configuration".into(), conf);
        }
        if let Some(ns) = &c.namespace {
            out.insert("serviceConnectDefaults".into(), json!({"namespace": ns}));
        }
        Value::Object(out)
    }

    pub(crate) fn create_cluster(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.nonempty("clusterName").unwrap_or("default").to_owned();
        if !is_name(&name) {
            return Err(invalid(format!(
                "Cluster name must match ^[a-zA-Z0-9\\-_]{{1,255}}$, but was {name}"
            )));
        }
        let providers = providers_of(r)?;
        let tags = crate::tags::given(r)?;
        let settings = settings_of(r)?;
        self.check_providers(r, &providers)?;
        let key = cluster_key(r.account(), &name);
        if let Some(c) = self
            .clusters
            .get(&key)
            .filter(|c| c.status == ClusterStatus::Active)
        {
            return Ok(json!({"cluster": self.cluster_view(r.region(), c, Shown::made())}));
        }
        let c = Cluster {
            account: r.account().to_owned(),
            name,
            status: ClusterStatus::Active,
            created_ms: self.now_ms(),
            tags,
            settings: settings
                .unwrap_or_else(|| vec![("containerInsights".into(), "disabled".into())]),
            configuration: r.json("configuration").map(|v| v.to_string()),
            capacity_providers: providers,
            strategy: r
                .json("defaultCapacityProviderStrategy")
                .map(|v| v.to_string()),
            namespace: namespace_of(r),
        };
        let view = self.cluster_view(r.region(), &c, Shown::made());
        self.clusters.insert(key, c);
        Ok(json!({"cluster": view}))
    }

    pub(crate) fn describe_clusters(&self, r: &In<'_>) -> Value {
        let mut names = r.strings("clusters");
        if names.is_empty() {
            names.push("default".into());
        }
        let (mut found, mut failures) = (Vec::new(), Vec::new());
        for asked in names {
            let name = name_of(&asked);
            match self.clusters.get(&cluster_key(r.account(), &name)) {
                Some(c) => found.push(self.cluster_view(r.region(), c, Shown::asked(r))),
                None => failures.push(json!({
                    "arn": cluster_arn(r.region(), r.account(), &name),
                    "reason": "MISSING",
                })),
            }
        }
        json!({"clusters": found, "failures": failures})
    }

    pub(crate) fn list_clusters(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let prefix = format!("{}/", r.account());
        let items = self
            .clusters
            .with_prefix(&prefix)
            .filter(|(_, c)| c.status == ClusterStatus::Active)
            .map(|(k, c)| (k.to_owned(), cluster_arn(r.region(), &c.account, &c.name)));
        let (arns, token) = page(items, r, (100, 100))?;
        Ok(with_token(json!({"clusterArns": arns}), token))
    }

    pub(crate) fn delete_cluster(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let found = self
            .clusters
            .get(&cluster_key(r.account(), &name_of(r.s("cluster"))))
            .ok_or_else(no_cluster)?;
        // Deleting what is already deleted answers it as it is.
        if found.status == ClusterStatus::Inactive {
            let shown = Shown::with(Attachments::Bare);
            return Ok(json!({"cluster": self.cluster_view(r.region(), found, shown)}));
        }
        let (running, pending, services) = self.counts(found);
        if services > 0 {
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
        Ok(json!({"cluster": self.cluster_view(r.region(), &c, Shown::made())}))
    }

    pub(crate) fn update_cluster(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let settings = settings_of(r)?;
        let (conf, ns) = (
            r.json("configuration").map(|v| v.to_string()),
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
        let shown = Shown {
            configuration: true,
            ..Shown::with(Attachments::Bare)
        };
        Ok(json!({"cluster": self.cluster_view(r.region(), &c, shown)}))
    }

    pub(crate) fn update_cluster_settings(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let settings = settings_of(r)?.unwrap_or_default();
        let c = self.cluster_mut(r, "cluster")?;
        merge_settings(&mut c.settings, settings);
        let c = c.clone();
        let shown = Shown::with(Attachments::Bare);
        Ok(json!({"cluster": self.cluster_view(r.region(), &c, shown)}))
    }

    pub(crate) fn put_capacity_providers(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let providers = providers_of(r)?;
        let strategy = r
            .json("defaultCapacityProviderStrategy")
            .map(|v| v.to_string());
        self.cluster_mut(r, "cluster")?;
        self.check_providers(r, &providers)?;
        let c = self.cluster_mut(r, "cluster")?;
        c.capacity_providers = providers;
        c.strategy = strategy;
        let c = c.clone();
        let shown = Shown::with(Attachments::Changing);
        Ok(json!({"cluster": self.cluster_view(r.region(), &c, shown)}))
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
    pub(crate) fn cluster_name(r: &In<'_>) -> String {
        r.nonempty("cluster")
            .map_or_else(|| "default".to_owned(), name_of)
    }

    /// The active cluster a request names.
    pub(crate) fn cluster(&self, r: &In<'_>) -> Result<&Cluster, ApiError> {
        self.clusters
            .get(&cluster_key(r.account(), &Self::cluster_name(r)))
            .filter(|c| c.status == ClusterStatus::Active)
            .ok_or_else(no_cluster)
    }
}

/// Which parts of a cluster an answer fills in: `DescribeClusters` shows the ones its `include` names.
#[derive(Clone, Copy)]
pub(crate) struct Shown {
    tags: bool,
    settings: bool,
    statistics: bool,
    configuration: bool,
    attachments: Attachments,
}

/// What an answer says of a cluster's attachments.
#[derive(Clone, Copy)]
enum Attachments {
    /// Nothing.
    Left,
    /// An empty list, and that no change to them is under way when the cluster has capacity providers.
    Read,
    /// An empty list.
    Bare,
    /// An empty list, and that a change to them was begun.
    Changing,
}

impl Shown {
    fn with(attachments: Attachments) -> Self {
        Self {
            tags: true,
            settings: true,
            statistics: false,
            configuration: false,
            attachments,
        }
    }

    /// The answer of the call that made or deleted the cluster.
    fn made() -> Self {
        Self {
            configuration: true,
            ..Self::with(Attachments::Left)
        }
    }

    fn asked(r: &In<'_>) -> Self {
        let has = |what| crate::answer::includes(r, what);
        Self {
            tags: has("TAGS"),
            settings: has("SETTINGS"),
            statistics: has("STATISTICS"),
            configuration: has("CONFIGURATIONS"),
            attachments: if has("ATTACHMENTS") {
                Attachments::Read
            } else {
                Attachments::Left
            },
        }
    }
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

/// The settings a request gives, when it gives any, with values ECS knows.
fn settings_of(r: &In<'_>) -> Result<Option<Vec<(String, String)>>, ApiError> {
    if r.get("settings").and_then(|s| s.as_array()).is_none() {
        return Ok(None);
    }
    let settings = r.key_values("settings", "name", "value");
    let insights = ["enabled", "disabled", "enhanced"];
    if settings
        .iter()
        .any(|(n, v)| n == "containerInsights" && !insights.contains(&v.as_str()))
    {
        return Err(invalid("Invalid setting 'value'"));
    }
    Ok(Some(settings))
}

fn merge_settings(into: &mut Vec<(String, String)>, settings: Vec<(String, String)>) {
    for (n, v) in settings {
        match into.iter_mut().find(|(have, _)| *have == n) {
            Some(slot) => slot.1 = v,
            None => into.push((n, v)),
        }
    }
}

fn namespace_of(r: &In<'_>) -> Option<String> {
    r.get("serviceConnectDefaults")
        .and_then(|d| d.opt("namespace"))
        .map(str::to_owned)
}

/// The capacity providers named, kept as given (`FARGATE`, `FARGATE_SPOT` and any other: every task runs on the engine).
fn providers_of(r: &In<'_>) -> Result<Vec<String>, ApiError> {
    let list = r.strings("capacityProviders");
    if list.iter().any(String::is_empty) {
        // (memory)
        return Err(client("The specified capacity provider is not valid."));
    }
    Ok(list)
}
