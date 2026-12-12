//! Tasks, as the actor keeps them: `RunTask` and `StartTask` make their records and hand each to the runner (`run/`), which
//! tells the actor how it goes (`Change`); `StopTask` asks the runner to stop one; `DescribeTasks` and `ListTasks` read them.

use aws_wire::ApiError;
use serde_json::{Map, Value, json};

use crate::core::{Core, Effect, Launch};
use crate::model::{cluster_arn, def_arn};
use crate::req::{Req, client, invalid, page, secs, tags_json, with_token};
use crate::taskmodel::{Ctr, KEEP_STOPPED_MS, Task, task_arn, task_key};

/// The most tasks one `RunTask` starts.
const MAX_COUNT: i64 = 10;

impl Core {
    /// The task a request names (an id or an ARN) in its cluster.
    fn task_of(&self, r: &Req<'_>, text: &str) -> Option<(String, &Task)> {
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
            ("lastStatus", &t.last_status),
            ("desiredStatus", &t.desired_status),
            ("group", &t.group),
            ("launchType", &t.launch_type),
            ("healthStatus", &t.health),
        ] {
            out.insert(k.into(), json!(v));
        }
        for (k, v) in [
            ("startedBy", &t.started_by),
            ("stopCode", &t.stop_code),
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
            .map(|c| ctr_view(region, t, &arn, c))
            .collect();
        out.insert("containers".into(), Value::Array(ctrs));
        out.insert("attachments".into(), json!([]));
        if tags {
            out.insert("tags".into(), tags_json(&t.tags));
        }
        Value::Object(out)
    }

    pub(crate) fn run_task(&mut self, r: &Req<'_>, per: usize) -> Result<Value, ApiError> {
        let cluster = self.cluster(r)?.name.clone();
        let d = self
            .find_def(r.account(), r.s("taskDefinition"))
            .filter(|d| d.status != "DELETE_IN_PROGRESS")
            // (memory)
            .ok_or_else(|| client("Unable to find task definition."))?
            .clone();
        if d.status != "ACTIVE" {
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
            let t = self.new_task(r, &cluster, &d, &body, &launch_type);
            out.push(Self::task_view(r.region(), &t, true));
            self.launch(r, t, &body);
        }
        Ok(json!({"tasks": out, "failures": []}))
    }

    /// A new task's record.
    fn new_task(
        &self,
        r: &Req<'_>,
        cluster: &str,
        d: &crate::model::TaskDef,
        body: &Map<String, Value>,
        launch_type: &str,
    ) -> Task {
        let text = |k: &str| body.get(k).and_then(Value::as_str).map(str::to_owned);
        let containers = body
            .get("containerDefinitions")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(new_ctr).collect())
            .unwrap_or_default();
        let overrides = r.v.get("overrides").cloned().unwrap_or_else(|| json!({}));
        let pick = |k: &str| {
            overrides
                .get(k)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| text(k))
        };
        Task {
            account: r.account().to_owned(),
            cluster: cluster.to_owned(),
            id: new_id(),
            family: d.family.clone(),
            revision: d.revision,
            group: r
                .opt("group")
                .map_or_else(|| format!("family:{}", d.family), str::to_owned),
            started_by: r.opt("startedBy").map(str::to_owned),
            launch_type: launch_type.to_owned(),
            last_status: "PROVISIONING".into(),
            desired_status: "RUNNING".into(),
            health: "UNKNOWN".into(),
            created_ms: self.now_ms(),
            containers,
            overrides: overrides.to_string(),
            tags: r.tags(),
            cpu: pick("cpu"),
            memory: pick("memory"),
            exec: r
                .v
                .get("enableExecuteCommand")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            access_key: r.call.caller.access_key_id.clone(),
            ..Task::default()
        }
    }

    /// Keeps a new task and hands it to the runner.
    pub(crate) fn launch(&mut self, r: &Req<'_>, t: Task, body: &Map<String, Value>) {
        let key = task_key(&t.account, &t.cluster, &t.id);
        self.effects.push(Effect::Launch(Box::new(Launch {
            region: r.region().to_owned(),
            key: key.clone(),
            task: t.clone(),
            def: body.clone(),
            caller: r.call.caller.clone(),
        })));
        self.tasks.insert(key, t);
    }

    pub(crate) fn stop_task(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        self.cluster(r)?;
        let reason = r.opt("reason").unwrap_or("Task stopped by user").to_owned();
        let (key, _) = self
            .task_of(r, r.s("task"))
            // (memory)
            .ok_or_else(|| invalid("The referenced task was not found."))?;
        self.stop(r.region(), &key, "UserInitiated", &reason);
        let t = self
            .tasks
            .get(&key)
            .ok_or_else(|| invalid("The referenced task was not found."))?;
        Ok(json!({"task": Self::task_view(r.region(), t, false)}))
    }

    /// Marks a task to stop and asks the runner to stop it (a task already stopped is left as it is).
    pub(crate) fn stop(&mut self, region: &str, key: &str, code: &str, reason: &str) {
        let now = self.now_ms();
        let Some(t) = self
            .tasks
            .get_mut(key)
            .filter(|t| !t.is_stopped() && t.desired_status != "STOPPED")
        else {
            return;
        };
        t.desired_status = "STOPPED".into();
        t.stopping_ms = Some(now);
        t.stop_code = Some(code.to_owned());
        t.stopped_reason = Some(reason.to_owned());
        t.version += 1;
        self.effects.push(Effect::Stop {
            region: region.to_owned(),
            key: key.to_owned(),
        });
    }

    pub(crate) fn describe_tasks(&self, r: &Req<'_>) -> Result<Value, ApiError> {
        let cluster = self.cluster(r)?.name.clone();
        let (mut found, mut failures) = (Vec::new(), Vec::new());
        for asked in r.texts("tasks") {
            match self.task_of(r, &asked) {
                Some((_, t)) => found.push(Self::task_view(r.region(), t, r.includes("TAGS"))),
                None => {
                    let id = asked.rsplit('/').next().unwrap_or(&asked);
                    failures.push(json!({"arn": task_arn(r.region(), r.account(), &cluster, id), "reason": "MISSING"}));
                }
            }
        }
        Ok(json!({"tasks": found, "failures": failures}))
    }

    pub(crate) fn list_tasks(&self, r: &Req<'_>) -> Result<Value, ApiError> {
        let cluster = self.cluster(r)?.name.clone();
        if r.opt("containerInstance").is_some() {
            return Ok(json!({"taskArns": []}));
        }
        let want = r.opt("desiredStatus").unwrap_or("RUNNING");
        let family = r.opt("family");
        let started_by = r.opt("startedBy");
        let service = r.opt("serviceName").map(crate::clusters::name_of_service);
        let launch = r.opt("launchType");
        let prefix = format!("{}/{cluster}/", r.account());
        let items = self
            .tasks
            .with_prefix(&prefix)
            .filter(|(_, t)| match want {
                "STOPPED" => t.desired_status == "STOPPED",
                "PENDING" => t.desired_status == "RUNNING" && t.last_status != "RUNNING",
                _ => t.desired_status == "RUNNING",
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

fn ctr_view(region: &str, t: &Task, task_arn: &str, c: &Ctr) -> Value {
    let mut out = Map::new();
    out.insert(
        "containerArn".into(),
        json!(format!(
            "arn:aws:ecs:{region}:{}:container/{}/{}/{}",
            t.account, t.cluster, t.id, c.uid
        )),
    );
    out.insert("taskArn".into(), json!(task_arn));
    out.insert("name".into(), json!(c.name));
    out.insert("image".into(), json!(c.image));
    out.insert("lastStatus".into(), json!(c.last_status));
    out.insert("healthStatus".into(), json!(c.health));
    if let Some(id) = &c.runtime_id {
        out.insert("runtimeId".into(), json!(id));
    }
    if let Some(code) = c.exit_code {
        out.insert("exitCode".into(), json!(code));
    }
    if let Some(reason) = &c.reason {
        out.insert("reason".into(), json!(reason));
    }
    let bindings: Vec<Value> = c
        .bindings
        .iter()
        .map(|(cp, hp, proto)| json!({"bindIP": "127.0.0.1", "containerPort": cp, "hostPort": hp, "protocol": proto}))
        .collect();
    out.insert("networkBindings".into(), Value::Array(bindings));
    // A running container with no address of its own shares another's namespace (`awsvpc`): ECS gives each container of
    // the task the task's address. Under `bridge` every running container has its own.
    let shared = t.containers.iter().find_map(|o| o.address.as_ref());
    let address = c
        .address
        .as_ref()
        .or_else(|| (c.last_status == "RUNNING").then_some(shared).flatten());
    let nics: Vec<Value> = address
        .iter()
        .map(|a| json!({"privateIpv4Address": a}))
        .collect();
    out.insert("networkInterfaces".into(), Value::Array(nics));
    Value::Object(out)
}

fn new_ctr(c: &Value) -> Ctr {
    let text = |k: &str| {
        c.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    Ctr {
        name: text("name"),
        image: text("image"),
        uid: aws_seal::uuid_v4().unwrap_or_default(),
        last_status: "PENDING".into(),
        health: "UNKNOWN".into(),
        essential: crate::defcheck::essential(c),
        ..Ctr::default()
    }
}

/// A task id: 32 hex digits.
pub(crate) fn new_id() -> String {
    aws_seal::random_bytes::<16>()
        .map(|b| b.iter().map(|x| format!("{x:02x}")).collect())
        .unwrap_or_default()
}

/// The launch type a task runs as: the one asked for, which the definition must allow; else `FARGATE` when the definition requires
/// it, else `EC2`.
fn launch_type(r: &Req<'_>, body: &Map<String, Value>) -> Result<String, ApiError> {
    let requires = |what: &str| {
        body.get("requiresCompatibilities")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|c| c.as_str() == Some(what)))
    };
    let awsvpc = body.get("networkMode").and_then(Value::as_str) == Some("awsvpc");
    let asked = r.opt("launchType").map(str::to_owned).or_else(|| {
        r.list("capacityProviderStrategy")
            .first()
            .and_then(|s| s.get("capacityProvider"))
            .and_then(Value::as_str)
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
    if awsvpc && r.v.get("networkConfiguration").is_none() {
        // (memory)
        return Err(invalid(
            "Network Configuration must be provided when networkMode 'awsvpc' is specified.",
        ));
    }
    Ok(chosen)
}

/// Each container override names a container of the definition.
fn check_overrides(r: &Req<'_>, body: &Map<String, Value>) -> Result<(), ApiError> {
    let names: Vec<&str> = body
        .get("containerDefinitions")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|c| c.get("name").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    let overrides =
        r.v.pointer("/overrides/containerOverrides")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
    for o in overrides {
        let name = o.get("name").and_then(Value::as_str).unwrap_or_default();
        if !names.contains(&name) {
            // (memory)
            return Err(invalid(format!(
                "Override for container named {name} is not a container in the TaskDefinition."
            )));
        }
    }
    Ok(())
}
