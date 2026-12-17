//! Services: `CreateService`, `UpdateService`, `DescribeServices`, `ListServices`, `DeleteService`. What a service keeps running
//! is decided in `reconcile.rs`.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Map, Value, json};

use crate::answer::{limit_of, with_token};
use crate::core::Core;
use crate::deployment_status::DeploymentStatus;
use crate::errors::{client, invalid};
use crate::rollout_state::RolloutState;
use crate::service_status::ServiceStatus;
use crate::svcmodel::{Deployment, Service, service_arn, service_key};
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

/// The most services one `DescribeServices` names.
const MAX_DESCRIBED: usize = 10;

pub(crate) fn not_found() -> ApiError {
    ApiError::modeled("ServiceNotFoundException", "Service not found.")
}

fn not_active() -> ApiError {
    ApiError::modeled("ServiceNotActiveException", "Service was not ACTIVE.")
}

/// A deployment id: `ecs-svc/` and 19 digits.
pub(crate) fn deployment_id() -> Result<String, aws_seal::random::NoRandomness> {
    let n = u64::from_be_bytes(aws_seal::random::bytes::<8>()?) % 10_000_000_000_000_000_000;
    Ok(format!("ecs-svc/{n:019}"))
}

impl Core {
    pub(crate) fn service_of(&self, r: &In<'_>, text: &str) -> Option<(String, &Service)> {
        let cluster = Self::cluster_name(r);
        let name = crate::clusters::name_of_service(text);
        let key = service_key(r.account(), &cluster, &name);
        self.services.get(&key).map(|s| (key, s))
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
            return Err(invalid(format!(
                "ServiceName must match ^[a-zA-Z0-9\\-_]{{1,255}}$, but was {name}"
            )));
        }
        let key = service_key(r.account(), &cluster, &name);
        if self
            .services
            .get(&key)
            .is_some_and(|s| self.blocks_its_name(s))
        {
            return Err(invalid("Creation of service was not idempotent."));
        }
        let desired = desired_of(r)?.unwrap_or(0);
        let external = r
            .get("deploymentController")
            .is_some_and(|c| c.opt("type") == Some("EXTERNAL"));
        let (first, launch_type) = self.first_deployment(r, external, desired)?;
        let strategy = r.nonempty("schedulingStrategy");
        if strategy.is_some_and(|s| !["REPLICA", "DAEMON"].contains(&s)) {
            // (unrecorded)
            return Err(invalid(
                "scheduling strategy should be one of [REPLICA,DAEMON]",
            ));
        }
        let s = Service {
            account: r.account().to_owned(),
            cluster,
            name,
            status: ServiceStatus::Active,
            desired,
            launch_type,
            created_ms: self.now_ms(),
            created_by: r.caller().access_key_id.clone(),
            body: kept(r, &Map::new()),
            tags: crate::tags::given(r)?,
            deployments: first.into_iter().collect(),
            ..Service::default()
        };
        self.services.insert(key.clone(), s);
        self.reconcile(r.region(), &key);
        let s = self.services.get(&key).ok_or_else(not_found)?;
        Ok(json!({"service": self.service_view(r.region(), s, true)}))
    }

    /// Whether a service of this name is in the way of a new one: an active one, and a deleted one whose tasks have not stopped.
    fn blocks_its_name(&self, s: &Service) -> bool {
        match s.status {
            ServiceStatus::Active => true,
            ServiceStatus::Inactive => false,
            ServiceStatus::Draining => self.has_live_tasks(s),
        }
    }

    pub(crate) fn has_live_tasks(&self, s: &Service) -> bool {
        let prefix = format!("{}/{}/", s.account, s.cluster);
        self.tasks
            .with_prefix(&prefix)
            .any(|(_, t)| t.service.as_deref() == Some(s.name.as_str()) && !t.is_stopped())
    }

    /// A new service's first deployment and its launch type. A service whose deployments something else controls has none: its
    /// task definitions come with its task sets.
    fn first_deployment(
        &self,
        r: &In<'_>,
        external: bool,
        desired: u32,
    ) -> Result<(Option<Deployment>, String), ApiError> {
        if external && r.nonempty("taskDefinition").is_none() {
            let launch = r.nonempty("launchType").unwrap_or("EC2").to_owned();
            return Ok((None, launch));
        }
        let d = self
            .find_def(r.account(), r.s("taskDefinition"))
            .filter(|d| d.status == TaskDefStatus::Active)
            .ok_or_else(|| client("TaskDefinition not found."))?;
        let def: Map<String, Value> = serde_json::from_str(&d.body).unwrap_or_default();
        let launch = crate::tasks::launch_type(r, &def)?;
        let d = (d.family.clone(), d.revision);
        Ok((Some(deployment(d, desired, self.now_ms())?), launch))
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
        let desired = desired_of(r)?;
        let now = self.now_ms();
        let region = r.region().to_owned();
        let Some(s) = self.services.get_mut(&key) else {
            return Err(not_found());
        };
        let old: Map<String, Value> = serde_json::from_str(&s.body).unwrap_or_default();
        s.body = kept(r, &old);
        if let Some(n) = desired {
            s.desired = n;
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
            s.deployments
                .insert(0, deployment((family, revision), s.desired, now)?);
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
        let named = r.strings("services");
        if named.is_empty() {
            return Err(invalid("Services cannot be empty"));
        }
        if named.len() > MAX_DESCRIBED {
            return Err(invalid("service names can have at most 10 items."));
        }
        let tags = crate::answer::includes(r, "TAGS");
        let (mut found, mut failures) = (Vec::new(), Vec::new());
        for asked in named {
            match self.service_of(r, &asked) {
                Some((_, s)) => found.push(self.service_view(r.region(), s, tags)),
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
        let after = r.nonempty("nextToken").map(ended_on).transpose()?;
        let limit = limit_of(r, (10, 100))?;
        let launch = r.nonempty("launchType");
        let prefix = format!("{}/{cluster}/", r.account());
        let mut found: Vec<&Service> = self
            .services
            .with_prefix(&prefix)
            .map(|(_, s)| s)
            .filter(|s| s.status != ServiceStatus::Inactive)
            .filter(|s| launch.is_none_or(|l| s.launch_type == l))
            .filter(|s| after.as_ref().is_none_or(|a| s.name > *a))
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        let token = found
            .get(limit.saturating_sub(1))
            .filter(|_| found.len() > limit)
            .map(|s| aws_core::base64::encode(format!("{TOKEN}{}", s.name).as_bytes()));
        found.truncate(limit);
        let arns: Vec<String> = found
            .into_iter()
            .map(|s| service_arn(r.region(), &s.account, &s.cluster, &s.name))
            .collect();
        Ok(with_token(json!({"serviceArns": arns}), token))
    }

    pub(crate) fn delete_service(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        self.cluster(r)?;
        // ECS names the error and says nothing more.
        let missing = || ApiError::modeled("ServiceNotFoundException", "");
        let (key, s) = self.service_of(r, r.s("service")).ok_or_else(missing)?;
        match s.status {
            ServiceStatus::Inactive => return Err(not_active()),
            // Deleting what is already being deleted answers it as it is.
            ServiceStatus::Draining => {
                return Ok(json!({"service": self.service_view(r.region(), s, false)}));
            }
            ServiceStatus::Active => {}
        }
        let force = r.flag("force").unwrap_or(false);
        if s.desired > 0 && !force {
            // (unrecorded)
            return Err(invalid(
                "The service cannot be stopped while it is scaled above 0.",
            ));
        }
        let region = r.region().to_owned();
        let drained_at = self.now_ms() + crate::reconcile::SETTLE_MS;
        if let Some(s) = self.services.get_mut(&key) {
            s.status = ServiceStatus::Draining;
            s.desired = 0;
            s.hold_until = drained_at;
        }
        self.reconcile(&region, &key);
        let s = self.services.get(&key).ok_or_else(not_found)?;
        Ok(json!({"service": self.service_view(&region, s, false)}))
    }
}

/// What a `nextToken` of `ListServices` holds before the name the last page ended on. ECS's tokens are never shorter than 48
/// characters, and with this in front neither are these.
const TOKEN: &str = "doze-cloud:ecs:ListServices:after:v1:";

fn ended_on(token: &str) -> Result<String, ApiError> {
    if token.len() < 48 {
        return Err(invalid("token shorter than 48."));
    }
    aws_core::base64::decode(token)
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|t| Some(t.strip_prefix(TOKEN)?.to_owned()))
        // (unrecorded)
        .ok_or_else(|| invalid("Invalid token"))
}

/// The `desiredCount` a request gives, if it gives one.
fn desired_of(r: &In<'_>) -> Result<Option<u32>, ApiError> {
    r.int("desiredCount")
        .map(|n| u32::try_from(n).map_err(|_| invalid("DesiredCount can not be lesser than 0")))
        .transpose()
}

/// A new primary deployment of a task definition.
fn deployment(
    (family, revision): (String, u32),
    desired: u32,
    now: i64,
) -> Result<Deployment, aws_seal::random::NoRandomness> {
    let id = deployment_id()?;
    Ok(Deployment {
        rollout_reason: format!("ECS deployment {id} in progress."),
        id,
        status: DeploymentStatus::Primary,
        family,
        revision,
        desired,
        created_ms: now,
        updated_ms: now,
        rollout: RolloutState::InProgress,
    })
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
