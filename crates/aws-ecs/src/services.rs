//! Services: `CreateService`, `UpdateService`, `DescribeServices`, `ListServices`, `DeleteService`. What a service keeps running
//! is decided in `reconcile.rs`.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Map, Value, json};

use crate::answer::{page, secs, with_token};
use crate::core::Core;
use crate::deployment_status::DeploymentStatus;
use crate::errors::{client, invalid};
use crate::model::{cluster_arn, def_arn};
use crate::rollout_state::RolloutState;
use crate::service_status::ServiceStatus;
use crate::svcmodel::{Deployment, Service, service_arn, service_key};
use crate::tags::tags_json;
use crate::task_def_status::TaskDefStatus;
use crate::task_status::TaskStatus;

/// What a service's request gives that is answered back as it was given.
const KEPT: &[&str] = &[
    "networkConfiguration",
    "deploymentConfiguration",
    "loadBalancers",
    "serviceRegistries",
    "placementConstraints",
    "placementStrategy",
    "capacityProviderStrategy",
    "healthCheckGracePeriodSeconds",
    "schedulingStrategy",
    "deploymentController",
    "platformVersion",
    "propagateTags",
    "enableECSManagedTags",
    "enableExecuteCommand",
    "serviceConnectConfiguration",
    "availabilityZoneRebalancing",
];

fn not_found() -> ApiError {
    // (memory)
    ApiError::modeled("ServiceNotFoundException", "Service not found.")
}

fn not_active() -> ApiError {
    // (memory)
    ApiError::modeled("ServiceNotActiveException", "Service was not ACTIVE.")
}

/// A deployment id: `ecs-svc/` and 19 digits.
pub(crate) fn deployment_id() -> Result<String, aws_seal::random::NoRandomness> {
    let n = u64::from_be_bytes(aws_seal::random::bytes::<8>()?) % 10_000_000_000_000_000_000;
    Ok(format!("ecs-svc/{n:019}"))
}

impl Core {
    fn service_of(&self, r: &In<'_>, text: &str) -> Option<(String, &Service)> {
        let cluster = Self::cluster_name(r);
        let name = crate::clusters::name_of_service(text);
        let key = service_key(r.account(), &cluster, &name);
        self.services.get(&key).map(|s| (key, s))
    }

    /// A service as `DescribeServices` shows it.
    pub(crate) fn service_view(&self, region: &str, s: &Service, tags: bool) -> Value {
        let mut out: Map<String, Value> = serde_json::from_str(&s.body).unwrap_or_default();
        out.insert(
            "serviceArn".into(),
            json!(service_arn(region, &s.account, &s.cluster, &s.name)),
        );
        out.insert("serviceName".into(), json!(s.name));
        out.insert(
            "clusterArn".into(),
            json!(cluster_arn(region, &s.account, &s.cluster)),
        );
        out.insert("status".into(), json!(s.status));
        out.insert("desiredCount".into(), json!(s.desired));
        let (running, pending) = self.service_counts(s, None);
        out.insert("runningCount".into(), json!(running));
        out.insert("pendingCount".into(), json!(pending));
        out.insert("launchType".into(), json!(s.launch_type));
        out.insert("createdAt".into(), secs(s.created_ms));
        out.insert("createdBy".into(), json!(s.created_by));
        if let Some(p) = s.primary() {
            out.insert(
                "taskDefinition".into(),
                json!(def_arn(region, &s.account, &p.family, p.revision)),
            );
        }
        let deployments: Vec<Value> = s
            .deployments
            .iter()
            .filter(|d| d.status != DeploymentStatus::Inactive)
            .map(|d| self.deployment_view(region, s, d))
            .collect();
        out.insert("deployments".into(), Value::Array(deployments));
        let events: Vec<Value> = s
            .events
            .iter()
            .map(|(id, at, message)| json!({"id": id, "createdAt": secs(*at), "message": message}))
            .collect();
        out.insert("events".into(), Value::Array(events));
        out.entry("schedulingStrategy")
            .or_insert_with(|| json!("REPLICA"));
        out.entry("deploymentController")
            .or_insert_with(|| json!({"type": "ECS"}));
        out.entry("deploymentConfiguration").or_insert_with(|| {
            json!({"maximumPercent": 200, "minimumHealthyPercent": 100,
                "deploymentCircuitBreaker": {"enable": false, "rollback": false}})
        });
        out.entry("enableExecuteCommand").or_insert(json!(false));
        if tags {
            out.insert("tags".into(), tags_json(&s.tags));
        }
        Value::Object(out)
    }

    fn deployment_view(&self, region: &str, s: &Service, d: &Deployment) -> Value {
        let (running, pending) = self.service_counts(s, Some(&d.id));
        json!({
            "id": d.id, "status": d.status,
            "taskDefinition": def_arn(region, &s.account, &d.family, d.revision),
            "desiredCount": d.desired, "runningCount": running, "pendingCount": pending, "failedTasks": 0,
            "createdAt": secs(d.created_ms), "updatedAt": secs(d.updated_ms), "launchType": s.launch_type,
            "rolloutState": d.rollout, "rolloutStateReason": d.rollout_reason,
        })
    }

    /// Running and pending tasks of a service (of one deployment when given).
    pub(crate) fn service_counts(&self, s: &Service, deployment: Option<&str>) -> (usize, usize) {
        let prefix = format!("{}/{}/", s.account, s.cluster);
        let (mut running, mut pending) = (0, 0);
        for (_, t) in self.tasks.with_prefix(&prefix) {
            if t.service.as_deref() != Some(s.name.as_str())
                || t.desired_status != TaskStatus::Running
                || deployment.is_some_and(|d| t.started_by.as_deref() != Some(d))
            {
                continue;
            }
            if t.last_status == TaskStatus::Running {
                running += 1;
            } else {
                pending += 1;
            }
        }
        (running, pending)
    }

    pub(crate) fn create_service(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let cluster = self.cluster(r)?.name.clone();
        let name = r.s("serviceName").to_owned();
        if !crate::model::is_name(&name) {
            // (memory)
            return Err(invalid(
                "Service name is invalid: up to 255 letters (uppercase and lowercase), numbers, underscores, and hyphens are allowed.",
            ));
        }
        let key = service_key(r.account(), &cluster, &name);
        if self
            .services
            .get(&key)
            .is_some_and(|s| s.status != ServiceStatus::Inactive)
        {
            // (memory)
            return Err(invalid("Creation of service was not idempotent."));
        }
        let d = self
            .find_def(r.account(), r.s("taskDefinition"))
            .filter(|d| d.status == TaskDefStatus::Active)
            .ok_or_else(|| client("TaskDefinition not found."))?
            .clone();
        let def: Map<String, Value> = serde_json::from_str(&d.body).unwrap_or_default();
        let launch_type = crate::tasks::launch_type(r, &def)?;
        let desired = u32::try_from(r.int("desiredCount").unwrap_or(0).max(0)).unwrap_or(0);
        let now = self.now_ms();
        let mut s = Service {
            account: r.account().to_owned(),
            cluster,
            name,
            status: ServiceStatus::Active,
            desired,
            launch_type,
            created_ms: now,
            created_by: r.caller().access_key_id.clone(),
            body: kept(r, &Map::new()),
            tags: r.key_values("tags", "key", "value"),
            ..Service::default()
        };
        s.deployments.push(Deployment {
            id: deployment_id()?,
            status: DeploymentStatus::Primary,
            family: d.family.clone(),
            revision: d.revision,
            desired,
            created_ms: now,
            updated_ms: now,
            rollout: RolloutState::InProgress,
            rollout_reason: "ECS deployment ecs-svc in progress.".into(),
        });
        self.services.insert(key.clone(), s);
        self.reconcile(r.region(), &key);
        let s = self.services.get(&key).ok_or_else(not_found)?;
        Ok(json!({"service": self.service_view(r.region(), s, true)}))
    }

    pub(crate) fn update_service(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        self.cluster(r)?;
        let (key, s) = self.service_of(r, r.s("service")).ok_or_else(not_found)?;
        if s.status != ServiceStatus::Active {
            return Err(not_active());
        }
        let next = match r.nonempty("taskDefinition") {
            Some(text) => Some(
                self.find_def(r.account(), text)
                    .filter(|d| d.status == TaskDefStatus::Active)
                    .ok_or_else(|| client("TaskDefinition not found."))?
                    .clone(),
            ),
            None => None,
        };
        let force = r.flag("forceNewDeployment").unwrap_or(false);
        let now = self.now_ms();
        let region = r.region().to_owned();
        let Some(s) = self.services.get_mut(&key) else {
            return Err(not_found());
        };
        let old: Map<String, Value> = serde_json::from_str(&s.body).unwrap_or_default();
        s.body = kept(r, &old);
        if let Some(n) = r.int("desiredCount") {
            s.desired = u32::try_from(n.max(0)).unwrap_or(0);
        }
        let primary = s.primary().cloned().unwrap_or_default();
        let changed = next.as_ref().is_some_and(|d| {
            (d.family.as_str(), d.revision) != (primary.family.as_str(), primary.revision)
        });
        if changed || force {
            for d in &mut s.deployments {
                if d.status == DeploymentStatus::Primary {
                    d.status = DeploymentStatus::Active;
                    d.updated_ms = now;
                }
            }
            let (family, revision) = next.map_or((primary.family, primary.revision), |d| {
                (d.family, d.revision)
            });
            s.deployments.insert(
                0,
                Deployment {
                    id: deployment_id()?,
                    status: DeploymentStatus::Primary,
                    family,
                    revision,
                    desired: s.desired,
                    created_ms: now,
                    updated_ms: now,
                    rollout: RolloutState::InProgress,
                    rollout_reason: "ECS deployment ecs-svc in progress.".into(),
                },
            );
            s.failures = 0;
            s.hold_until = 0;
        } else if let Some(p) = s
            .deployments
            .iter_mut()
            .find(|d| d.status == DeploymentStatus::Primary)
        {
            p.desired = s.desired;
            p.updated_ms = now;
        }
        self.reconcile(&region, &key);
        let s = self.services.get(&key).ok_or_else(not_found)?;
        Ok(json!({"service": self.service_view(&region, s, false)}))
    }

    pub(crate) fn describe_services(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let cluster = self.cluster(r)?.name.clone();
        let (mut found, mut failures) = (Vec::new(), Vec::new());
        for asked in r.strings("services") {
            match self.service_of(r, &asked) {
                Some((_, s)) => {
                    found.push(self.service_view(r.region(), s, crate::answer::includes(r, "TAGS")))
                }
                None => {
                    let name = crate::clusters::name_of_service(&asked);
                    failures.push(json!({"arn": service_arn(r.region(), r.account(), &cluster, &name), "reason": "MISSING"}));
                }
            }
        }
        Ok(json!({"services": found, "failures": failures}))
    }

    pub(crate) fn list_services(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let cluster = self.cluster(r)?.name.clone();
        let launch = r.nonempty("launchType");
        let prefix = format!("{}/{cluster}/", r.account());
        let items = self
            .services
            .with_prefix(&prefix)
            .filter(|(_, s)| s.status != ServiceStatus::Inactive)
            .filter(|(_, s)| launch.is_none_or(|l| s.launch_type == l))
            .map(|(k, s)| {
                (
                    k.to_owned(),
                    service_arn(r.region(), &s.account, &s.cluster, &s.name),
                )
            });
        let (arns, token) = page(items, r, (10, 100))?;
        Ok(with_token(json!({"serviceArns": arns}), token))
    }

    pub(crate) fn delete_service(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        self.cluster(r)?;
        let (key, s) = self.service_of(r, r.s("service")).ok_or_else(not_found)?;
        if s.status == ServiceStatus::Inactive {
            return Err(not_active());
        }
        let force = r.flag("force").unwrap_or(false);
        if s.desired > 0 && !force {
            // (memory)
            return Err(invalid(
                "The service cannot be stopped while it is scaled above 0.",
            ));
        }
        let region = r.region().to_owned();
        if let Some(s) = self.services.get_mut(&key) {
            s.status = ServiceStatus::Draining;
            s.desired = 0;
        }
        self.reconcile(&region, &key);
        let s = self.services.get(&key).ok_or_else(not_found)?;
        Ok(json!({"service": self.service_view(&region, s, false)}))
    }
}

/// The members a request gives that are answered as given, over what was kept before.
fn kept(r: &In<'_>, old: &Map<String, Value>) -> String {
    let mut out = old.clone();
    for k in KEPT {
        if let Some(v) = r.json(k) {
            out.insert((*k).to_owned(), v);
        }
    }
    Value::Object(out).to_string()
}
