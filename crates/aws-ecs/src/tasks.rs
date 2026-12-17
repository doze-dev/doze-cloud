//! Tasks, as the actor keeps them: `RunTask` and `StartTask` make their records and hand each to the runner (`run/`), which
//! tells the actor how it goes (`Change`); `StopTask` asks the runner to stop one; `DescribeTasks` and `ListTasks` read them.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Map, Value, json};

use crate::answer::{page, secs, with_token};
use crate::core::{Core, Effect, Launch};
use crate::errors::{client, invalid};
use crate::health_status::HealthStatus;
use crate::model::{cluster_arn, def_arn};
use crate::stop_code::StopCode;
use crate::tags::tags_json;
use crate::task_def_status::TaskDefStatus;
use crate::task_status::TaskStatus;
use crate::taskmodel::{Ctr, KEEP_STOPPED_MS, Task, task_arn, task_key};

/// The most tasks one `RunTask` starts.
const MAX_COUNT: i64 = 10;

impl Core {
    /// The task a request names (an id or an ARN) in its cluster.
    fn task_of(&self, r: &In<'_>, text: &str) -> Option<(String, &Task)> {
        let cluster = Self::cluster_name(r);
        let id = text.rsplit('/').next().unwrap_or(text);
        let key = task_key(r.account(), &cluster, id);
        self.tasks.get(&key).map(|t| (key, t))
    }

    /// A task as `DescribeTasks` shows it.
    pub(crate) fn task_view(region: &str, t: &Task, tags: bool) -> Value {
        let arn = task_arn(region, &t.account, &t.cluster, &t.id);
        let mut out = Map::new();
        out.insert("taskArn".into(), json!(arn));
        out.insert(
            "clusterArn".into(),
            json!(cluster_arn(region, &t.account, &t.cluster)),
        );
        out.insert(
            "taskDefinitionArn".into(),
            json!(def_arn(region, &t.account, &t.family, t.revision)),
        );
        let overrides: Value = serde_json::from_str(&t.overrides).unwrap_or_else(|_| json!({}));
        out.insert("overrides".into(), overrides);
        for (k, v) in [
            ("lastStatus", t.last_status.as_str()),
            ("desiredStatus", t.desired_status.as_str()),
            ("group", t.group.as_str()),
            ("launchType", t.launch_type.as_str()),
            ("healthStatus", t.health.as_str()),
        ] {
            out.insert(k.into(), json!(v));
        }
        if let Some(code) = t.stop_code {
            out.insert("stopCode".into(), json!(code.as_str()));
        }
        for (k, v) in [
            ("startedBy", &t.started_by),
            ("stoppedReason", &t.stopped_reason),
            ("cpu", &t.cpu),
            ("memory", &t.memory),
        ] {
            if let Some(v) = v {
                out.insert(k.into(), json!(v));
            }
        }
        out.insert("createdAt".into(), secs(t.created_ms));
        for (k, v) in [
            ("pullStartedAt", t.pull_started_ms),
            ("pullStoppedAt", t.pull_stopped_ms),
            ("startedAt", t.started_ms),
            ("connectivityAt", t.started_ms),
            ("stoppingAt", t.stopping_ms),
            ("executionStoppedAt", t.stopped_ms),
            ("stoppedAt", t.stopped_ms),
        ] {
            if let Some(ms) = v {
                out.insert(k.into(), secs(ms));
            }
        }
        if t.started_ms.is_some() {
            out.insert("connectivity".into(), json!("CONNECTED"));
        }
        out.insert("version".into(), json!(t.version));
        out.insert("enableExecuteCommand".into(), json!(t.exec));
        out.insert("availabilityZone".into(), json!(format!("{region}a")));
        if t.launch_type == "FARGATE" {
            out.insert("platformVersion".into(), json!("1.4.0"));
            out.insert("platformFamily".into(), json!("Linux"));
        }
        let ctrs: Vec<Value> = t
            .containers
            .iter()
            .map(|c| crate::taskmodel::ctr_view(region, t, &arn, c))
            .collect();
        out.insert("containers".into(), Value::Array(ctrs));
        out.insert("attachments".into(), json!([]));
        if tags {
            out.insert("tags".into(), tags_json(&t.tags));
        }
        Value::Object(out)
    }

    pub(crate) fn run_task(&mut self, r: &In<'_>, per: usize) -> Result<Value, ApiError> {
        let cluster = self.cluster(r)?.name.clone();
        let d = self
            .find_def(r.account(), r.s("taskDefinition"))
            .filter(|d| d.status != TaskDefStatus::DeleteInProgress)
            // (memory)
            .ok_or_else(|| client("Unable to find task definition."))?
            .clone();
        if d.status != TaskDefStatus::Active {
            // (memory)
            return Err(client(format!(
                "TaskDefinition is inactive: {}:{}",
                d.family, d.revision
            )));
        }
        let body: Map<String, Value> = serde_json::from_str(&d.body).unwrap_or_default();
        let launch_type = launch_type(r, &body)?;
        check_overrides(r, &body)?;
        let count = r.int("count").unwrap_or(1);
        if !(1..=MAX_COUNT).contains(&count) {
            // (memory)
            return Err(invalid("count must be between 1 and 10."));
        }
        let count = usize::try_from(count)
            .unwrap_or(1)
            .saturating_mul(per.max(1));
        let mut out = Vec::new();
        for _ in 0..count {
            let t = self.new_task(r, &cluster, &d, &body, &launch_type)?;
            out.push(Self::task_view(r.region(), &t, true));
            self.launch(r, t, &body);
        }
        Ok(json!({"tasks": out, "failures": []}))
    }

    /// A new task's record.
    fn new_task(
        &self,
        r: &In<'_>,
        cluster: &str,
        d: &crate::model::TaskDef,
        body: &Map<String, Value>,
        launch_type: &str,
    ) -> Result<Task, aws_seal::random::NoRandomness> {
        let overrides = r.json("overrides").unwrap_or_else(|| json!({}));
        let mut t = self.task_from(r.account(), cluster, d, body, launch_type)?;
        for k in ["cpu", "memory"] {
            if let Some(v) = overrides.get(k).and_then(Value::as_str) {
                let slot = if k == "cpu" {
                    &mut t.cpu
                } else {
                    &mut t.memory
                };
                *slot = Some(v.to_owned());
            }
        }
        if let Some(g) = r.nonempty("group") {
            g.clone_into(&mut t.group);
        }
        t.started_by = r.nonempty("startedBy").map(str::to_owned);
        t.overrides = overrides.to_string();
        t.tags = r.key_values("tags", "key", "value");
        t.exec = r.flag("enableExecuteCommand").unwrap_or(false);
        t.access_key.clone_from(&r.caller().access_key_id);
        Ok(t)
    }

    /// A new task of definition `d`, as it is before anything a request adds.
    pub(crate) fn task_from(
        &self,
        account: &str,
        cluster: &str,
        d: &crate::model::TaskDef,
        body: &Map<String, Value>,
        launch_type: &str,
    ) -> Result<Task, aws_seal::random::NoRandomness> {
        let text = |k: &str| body.get(k).and_then(Value::as_str).map(str::to_owned);
        let containers = body
            .get("containerDefinitions")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(new_ctr).collect::<Result<Vec<_>, _>>())
            .transpose()?
            .unwrap_or_default();
        Ok(Task {
            account: account.to_owned(),
            cluster: cluster.to_owned(),
            id: new_id()?,
            family: d.family.clone(),
            revision: d.revision,
            group: format!("family:{}", d.family),
            launch_type: launch_type.to_owned(),
            last_status: TaskStatus::Provisioning,
            desired_status: TaskStatus::Running,
            health: HealthStatus::Unknown,
            created_ms: self.now_ms(),
            containers,
            overrides: "{}".into(),
            cpu: text("cpu"),
            memory: text("memory"),
            ..Task::default()
        })
    }

    /// Keeps a new task and hands it to the runner.
    pub(crate) fn launch(&mut self, r: &In<'_>, t: Task, body: &Map<String, Value>) {
        self.launch_with(r.region(), r.caller().clone(), t, body);
    }

    /// Keeps a new task and hands it to the runner, run for `caller`.
    pub(crate) fn launch_with(
        &mut self,
        region: &str,
        caller: aws_wire::service::Caller,
        t: Task,
        body: &Map<String, Value>,
    ) {
        let key = task_key(&t.account, &t.cluster, &t.id);
        self.effects.push(Effect::Launch(Box::new(Launch {
            region: region.to_owned(),
            key: key.clone(),
            task: t.clone(),
            def: body.clone(),
            caller,
        })));
        self.tasks.insert(key, t);
    }

    pub(crate) fn stop_task(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        self.cluster(r)?;
        task_id(r.s("task"))?;
        let reason = r
            .nonempty("reason")
            .unwrap_or("Task stopped by user")
            .to_owned();
        let (key, _) = self
            .task_of(r, r.s("task"))
            .ok_or_else(|| invalid("The referenced task was not found"))?;
        self.stop(r.region(), &key, StopCode::UserInitiated, &reason);
        let t = self
            .tasks
            .get(&key)
            .ok_or_else(|| invalid("The referenced task was not found"))?;
        Ok(json!({"task": Self::task_view(r.region(), t, false)}))
    }

    /// Marks a task to stop and asks the runner to stop it (a task already stopped is left as it is).
    pub(crate) fn stop(&mut self, region: &str, key: &str, code: StopCode, reason: &str) {
        let now = self.now_ms();
        let Some(t) = self
            .tasks
            .get_mut(key)
            .filter(|t| !t.is_stopped() && t.desired_status != TaskStatus::Stopped)
        else {
            return;
        };
        t.desired_status = TaskStatus::Stopped;
        t.stopping_ms = Some(now);
        t.stop_code = Some(code);
        t.stopped_reason = Some(reason.to_owned());
        t.version += 1;
        self.effects.push(Effect::Stop {
            region: region.to_owned(),
            key: key.to_owned(),
        });
    }

    pub(crate) fn describe_tasks(&self, r: &In<'_>) -> Result<Value, ApiError> {
        self.cluster(r)?;
        let (mut found, mut failures) = (Vec::new(), Vec::new());
        for asked in r.strings("tasks") {
            task_id(&asked)?;
            match self.task_of(r, &asked) {
                Some((_, t)) => found.push(Self::task_view(
                    r.region(),
                    t,
                    crate::answer::includes(r, "TAGS"),
                )),
                None => {
                    let id = asked.rsplit('/').next().unwrap_or(&asked);
                    // ECS names a task it does not have without a cluster.
                    let arn = format!("arn:aws:ecs:{}:{}:task/{id}", r.region(), r.account());
                    failures.push(json!({"arn": arn, "reason": "MISSING"}));
                }
            }
        }
        Ok(json!({"tasks": found, "failures": failures}))
    }

    pub(crate) fn list_tasks(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let cluster = self.cluster(r)?.name.clone();
        if r.nonempty("containerInstance").is_some() {
            return Ok(json!({"taskArns": []}));
        }
        if let Some(named) = r.nonempty("serviceName") {
            self.service_of(r, named)
                .ok_or_else(crate::services::not_found)?;
        }
        let want = r.nonempty("desiredStatus").and_then(TaskStatus::parse);
        let family = r.nonempty("family");
        let started_by = r.nonempty("startedBy");
        let service = r
            .nonempty("serviceName")
            .map(crate::clusters::name_of_service);
        let launch = r.nonempty("launchType");
        let prefix = format!("{}/{cluster}/", r.account());
        let items = self
            .tasks
            .with_prefix(&prefix)
            .filter(|(_, t)| match want {
                Some(TaskStatus::Stopped) => t.desired_status == TaskStatus::Stopped,
                Some(TaskStatus::Pending) => {
                    t.desired_status == TaskStatus::Running && t.last_status != TaskStatus::Running
                }
                _ => t.desired_status == TaskStatus::Running,
            })
            .filter(|(_, t)| family.is_none_or(|f| t.family == f))
            .filter(|(_, t)| started_by.is_none_or(|s| t.started_by.as_deref() == Some(s)))
            .filter(|(_, t)| {
                service
                    .as_ref()
                    .is_none_or(|s| t.service.as_deref() == Some(s.as_str()))
            })
            .filter(|(_, t)| launch.is_none_or(|l| t.launch_type == l))
            .map(|(k, t)| {
                (
                    k.to_owned(),
                    task_arn(r.region(), &t.account, &t.cluster, &t.id),
                )
            });
        let (arns, token) = page(items, r, (100, 100))?;
        Ok(with_token(json!({"taskArns": arns}), token))
    }

    /// Forgets tasks stopped more than [`KEEP_STOPPED_MS`] ago.
    pub(crate) fn forget_stopped(&mut self) {
        let now = self.now_ms();
        let old: Vec<String> = self
            .tasks
            .iter()
            .filter(|(_, t)| {
                t.stopped_ms
                    .is_some_and(|s| now.saturating_sub(s) > KEEP_STOPPED_MS)
            })
            .map(|(k, _)| k.to_owned())
            .collect();
        for k in old {
            self.tasks.remove(&k);
        }
    }
}

fn new_ctr(c: &Value) -> Result<Ctr, aws_seal::random::NoRandomness> {
    let text = |k: &str| {
        c.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    Ok(Ctr {
        name: text("name"),
        image: text("image"),
        uid: aws_seal::random::uuid_v4()?,
        last_status: TaskStatus::Pending,
        health: HealthStatus::Unknown,
        essential: crate::defcheck::essential(c),
        ..Ctr::default()
    })
}

/// A task id: 32 hex digits.
pub(crate) fn new_id() -> Result<String, aws_seal::random::NoRandomness> {
    aws_seal::random::hex(16)
}

/// The launch type a task runs as: the one asked for, which the definition must allow; else `FARGATE` when the definition requires
/// it, else `EC2`.
pub(crate) fn launch_type(r: &In<'_>, body: &Map<String, Value>) -> Result<String, ApiError> {
    let requires = |what: &str| {
        body.get("requiresCompatibilities")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|c| c.as_str() == Some(what)))
    };
    let awsvpc = body.get("networkMode").and_then(Value::as_str) == Some("awsvpc");
    let asked = r.nonempty("launchType").map(str::to_owned).or_else(|| {
        r.list("capacityProviderStrategy")
            .first()
            .and_then(|s| s.opt("capacityProvider"))
            .filter(|p| p.starts_with("FARGATE"))
            .map(|_| "FARGATE".to_owned())
    });
    let chosen = asked.unwrap_or_else(|| {
        if requires("FARGATE") {
            "FARGATE".into()
        } else {
            "EC2".into()
        }
    });
    if chosen == "FARGATE" && !awsvpc {
        // (memory)
        return Err(invalid(
            "Task definition does not support launch_type FARGATE.",
        ));
    }
    if awsvpc && r.get("networkConfiguration").is_none() {
        // (memory)
        return Err(invalid(
            "Network Configuration must be provided when networkMode 'awsvpc' is specified.",
        ));
    }
    Ok(chosen)
}

/// A task named by an id, or an ARN ending in one, of a length ECS gives out.
fn task_id(text: &str) -> Result<(), ApiError> {
    if crate::instances::id_length(text) {
        Ok(())
    } else {
        Err(invalid("taskId length should be one of [32,36]"))
    }
}

/// Each container override names a container of the definition.
fn check_overrides(r: &In<'_>, body: &Map<String, Value>) -> Result<(), ApiError> {
    let names: Vec<&str> = body
        .get("containerDefinitions")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|c| c.get("name").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    let overrides = r
        .pointer("/overrides/containerOverrides")
        .map(|o| o.items())
        .unwrap_or_default();
    for o in &overrides {
        let name = o.s("name");
        if !names.contains(&name) {
            // (memory)
            return Err(invalid(format!(
                "Override for container named {name} is not a container in the TaskDefinition."
            )));
        }
    }
    Ok(())
}
