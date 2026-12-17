//! Task sets: the deployments of a service whose deployment controller is `EXTERNAL`, made and moved by whatever controls it. They
//! are kept and described as given; no task is started for them.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::answer::secs;
use crate::core::Core;
use crate::errors::{client, invalid};
use crate::model::{cluster_arn, def_arn};
use crate::service_status::ServiceStatus;
use crate::services::not_found;
use crate::svcmodel::{Service, service_arn};
use crate::tags::tags_json;
use crate::task_def_status::TaskDefStatus;

/// One task set. Keyed `<service key>/<id>`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct TaskSet {
    /// `ecs-svc/<19 digits>`.
    pub(crate) id: String,
    /// The ARN it was made with, when that is not the one its id gives: a task set an older build made. Empty otherwise.
    pub(crate) arn: String,
    pub(crate) family: String,
    pub(crate) revision: u32,
    pub(crate) primary: bool,
    pub(crate) created_ms: i64,
    pub(crate) updated_ms: i64,
    /// What the request gave that is answered as given (`scale`, `externalId`, `loadBalancers`, ...), JSON text.
    pub(crate) body: String,
    pub(crate) tags: Vec<(String, String)>,
}

pub(crate) const KEPT: &[&str] = &[
    "externalId",
    "networkConfiguration",
    "loadBalancers",
    "serviceRegistries",
    "launchType",
    "capacityProviderStrategy",
    "platformVersion",
    "scale",
];

/// Whether a service described as `service` has its deployments controlled from outside.
pub(crate) fn external(service: &Map<String, Value>) -> bool {
    service
        .get("deploymentController")
        .and_then(|c| c.get("type"))
        .and_then(Value::as_str)
        == Some("EXTERNAL")
}

fn prefix(s: &Service) -> String {
    format!("{}/{}/{}/", s.account, s.cluster, s.name)
}

fn missing() -> ApiError {
    // (unrecorded)
    ApiError::modeled(
        "TaskSetNotFoundException",
        "The specified task set was not found.",
    )
}

/// A task set's id from an id or its ARN (`.../task-set/<cluster>/<service>/ecs-svc/<digits>`).
fn id_of(text: &str) -> &str {
    text.find("ecs-svc/")
        .and_then(|at| text.get(at..))
        .unwrap_or(text)
}

fn view(region: &str, s: &Service, t: &TaskSet, tags: bool) -> Value {
    let mut out: Map<String, Value> = serde_json::from_str(&t.body).unwrap_or_default();
    out.entry("scale")
        .or_insert_with(|| json!({"value": 100.0, "unit": "PERCENT"}));
    out.entry("launchType")
        .or_insert_with(|| json!(s.launch_type));
    for member in ["loadBalancers", "serviceRegistries"] {
        out.entry(member).or_insert_with(|| json!([]));
    }
    out.insert("id".into(), json!(t.id));
    let arn = if t.arn.is_empty() {
        format!(
            "arn:aws:ecs:{region}:{}:task-set/{}/{}/{}",
            s.account, s.cluster, s.name, t.id
        )
    } else {
        t.arn.clone()
    };
    out.insert("taskSetArn".into(), json!(arn));
    out.insert(
        "serviceArn".into(),
        json!(service_arn(region, &s.account, &s.cluster, &s.name)),
    );
    out.insert(
        "clusterArn".into(),
        json!(cluster_arn(region, &s.account, &s.cluster)),
    );
    out.insert(
        "taskDefinition".into(),
        json!(def_arn(region, &s.account, &t.family, t.revision)),
    );
    out.insert(
        "status".into(),
        json!(if t.primary { "PRIMARY" } else { "ACTIVE" }),
    );
    for count in ["computedDesiredCount", "pendingCount", "runningCount"] {
        out.insert(count.into(), json!(0));
    }
    out.insert("createdAt".into(), secs(t.created_ms));
    out.insert("updatedAt".into(), secs(t.updated_ms));
    out.insert("stabilityStatus".into(), json!("STEADY_STATE"));
    out.insert("stabilityStatusAt".into(), secs(t.updated_ms));
    if tags {
        out.insert("tags".into(), tags_json(&t.tags));
    }
    Value::Object(out)
}

impl Core {
    /// The service a task set call names, which must be active and controlled from outside.
    fn external_service(&self, r: &In<'_>) -> Result<Service, ApiError> {
        self.cluster(r)?;
        let (_, s) = self
            .service_of(r, r.s("service"))
            .filter(|(_, s)| s.status == ServiceStatus::Active)
            .ok_or_else(not_found)?;
        let body: Map<String, Value> = serde_json::from_str(&s.body).unwrap_or_default();
        if !external(&body) {
            return Err(invalid(
                "Amazon ECS only supports task set management on services configured to use external deployment controllers.",
            ));
        }
        Ok(s.clone())
    }

    /// A service's task sets, as `DescribeServices` shows them.
    pub(crate) fn task_sets_of(&self, region: &str, s: &Service) -> Value {
        let all = self
            .task_sets
            .with_prefix(&prefix(s))
            .map(|(_, t)| view(region, s, t, false))
            .collect();
        Value::Array(all)
    }

    fn task_set(&self, s: &Service, named: &str) -> Result<(String, TaskSet), ApiError> {
        let key = format!("{}{}", prefix(s), id_of(named));
        if let Some(t) = self.task_sets.get(&key) {
            return Ok((key, t.clone()));
        }
        let of_service = prefix(s);
        let (key, t) = self
            .task_sets
            .with_prefix(&of_service)
            .find(|(_, t)| !t.arn.is_empty() && t.arn == named)
            .ok_or_else(missing)?;
        Ok((key.to_owned(), t.clone()))
    }

    /// The tags of the task set `arn` names (`name` is what follows `task-set/` in it).
    pub(crate) fn task_set_tags_mut(
        &mut self,
        account: &str,
        arn: &str,
        name: &str,
    ) -> Option<&mut Vec<(String, String)>> {
        let own = format!("{account}/{name}");
        let key = if self.task_sets.get(&own).is_some() {
            own
        } else {
            let (key, _) = self.task_sets.iter().find(|(_, t)| t.arn == arn)?;
            key.to_owned()
        };
        self.task_sets.get_mut(&key).map(|t| &mut t.tags)
    }

    pub(crate) fn create_task_set(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let s = self.external_service(r)?;
        let d = self
            .find_def(r.account(), r.s("taskDefinition"))
            .filter(|d| d.status == TaskDefStatus::Active)
            .ok_or_else(|| client("TaskDefinition not found."))?;
        let (family, revision) = (d.family.clone(), d.revision);
        if let Some(external_id) = r.nonempty("externalId") {
            let taken = self.task_sets.with_prefix(&prefix(&s)).any(|(_, t)| {
                serde_json::from_str::<Value>(&t.body)
                    .is_ok_and(|b| b.get("externalId").and_then(Value::as_str) == Some(external_id))
            });
            if taken {
                // (unrecorded)
                return Err(invalid(format!(
                    "A task set with the external id '{external_id}' already exists on this service."
                )));
            }
        }
        let body: Map<String, Value> = KEPT
            .iter()
            .filter_map(|k| Some(((*k).to_owned(), r.json(k)?)))
            .collect();
        let now = self.now_ms();
        let t = TaskSet {
            id: crate::services::deployment_id()?,
            arn: String::new(),
            family,
            revision,
            primary: false,
            created_ms: now,
            updated_ms: now,
            body: Value::Object(body).to_string(),
            tags: crate::tags::given(r)?,
        };
        let out = view(r.region(), &s, &t, true);
        self.task_sets.insert(format!("{}{}", prefix(&s), t.id), t);
        Ok(json!({"taskSet": out}))
    }

    pub(crate) fn describe_task_sets(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let named = r.strings("taskSets");
        if named.is_empty() {
            return Err(invalid("TaskSets cannot be empty."));
        }
        let s = self.external_service(r)?;
        let tags = crate::answer::includes(r, "TAGS");
        let found = named
            .iter()
            .map(|id| Ok(view(r.region(), &s, &self.task_set(&s, id)?.1, tags)))
            .collect::<Result<Vec<Value>, ApiError>>()?;
        Ok(json!({"taskSets": found, "failures": []}))
    }

    pub(crate) fn update_task_set(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let s = self.external_service(r)?;
        let (key, mut t) = self.task_set(&s, r.s("taskSet"))?;
        let mut body: Map<String, Value> = serde_json::from_str(&t.body).unwrap_or_default();
        if let Some(scale) = r.json("scale") {
            body.insert("scale".into(), scale);
        }
        t.body = Value::Object(body).to_string();
        t.updated_ms = self.now_ms();
        let out = view(r.region(), &s, &t, false);
        self.task_sets.insert(key, t);
        Ok(json!({"taskSet": out}))
    }

    pub(crate) fn update_primary_task_set(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let s = self.external_service(r)?;
        let (chosen, _) = self.task_set(&s, r.s("primaryTaskSet"))?;
        let now = self.now_ms();
        let keys: Vec<String> = self
            .task_sets
            .with_prefix(&prefix(&s))
            .map(|(k, _)| k.to_owned())
            .collect();
        for key in keys {
            if let Some(t) = self.task_sets.get_mut(&key) {
                t.primary = key == chosen;
                t.updated_ms = now;
            }
        }
        let (_, t) = self.task_set(&s, r.s("primaryTaskSet"))?;
        Ok(json!({"taskSet": view(r.region(), &s, &t, false)}))
    }

    pub(crate) fn delete_task_set(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let s = self.external_service(r)?;
        let (key, t) = self.task_set(&s, r.s("taskSet"))?;
        if t.primary && !r.flag("force").unwrap_or(false) {
            // (unrecorded)
            return Err(invalid(
                "The primary task set cannot be deleted without force.",
            ));
        }
        self.task_sets.remove(&key);
        let mut out = view(r.region(), &s, &t, false);
        if let Some(o) = out.as_object_mut() {
            o.insert("status".into(), json!("DRAINING"));
        }
        Ok(json!({"taskSet": out}))
    }
}
