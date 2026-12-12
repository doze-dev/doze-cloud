//! A task as ECS keeps it: which definition it runs, where it is in its life, and each of its containers. Keyed
//! `<account>/<cluster>/<id>`. A stopped task is kept for an hour (as AWS shows stopped tasks for about that long), then forgotten.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// How long a stopped task stays described.
pub(crate) const KEEP_STOPPED_MS: i64 = 60 * 60 * 1000;

/// A task.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Task {
    pub(crate) account: String,
    pub(crate) cluster: String,
    /// 32 hex digits, as AWS's.
    pub(crate) id: String,
    pub(crate) family: String,
    pub(crate) revision: u32,
    /// `family:<family>`, `service:<name>` or what `group` said.
    pub(crate) group: String,
    pub(crate) started_by: Option<String>,
    /// `FARGATE` or `EC2` (both run on the engine).
    pub(crate) launch_type: String,
    /// `PROVISIONING`, `PENDING`, `RUNNING`, `DEPROVISIONING`, `STOPPED`.
    pub(crate) last_status: String,
    /// `RUNNING` or `STOPPED`.
    pub(crate) desired_status: String,
    /// `UNKNOWN`, `HEALTHY` or `UNHEALTHY`.
    pub(crate) health: String,
    pub(crate) created_ms: i64,
    pub(crate) pull_started_ms: Option<i64>,
    pub(crate) pull_stopped_ms: Option<i64>,
    pub(crate) started_ms: Option<i64>,
    pub(crate) stopping_ms: Option<i64>,
    pub(crate) stopped_ms: Option<i64>,
    /// `TaskFailedToStart`, `EssentialContainerExited`, `UserInitiated`, `ServiceSchedulerInitiated`.
    pub(crate) stop_code: Option<String>,
    pub(crate) stopped_reason: Option<String>,
    pub(crate) containers: Vec<Ctr>,
    /// `overrides` as given, JSON text.
    pub(crate) overrides: String,
    pub(crate) tags: Vec<(String, String)>,
    pub(crate) cpu: Option<String>,
    pub(crate) memory: Option<String>,
    /// The service that started it.
    pub(crate) service: Option<String>,
    /// Counts each change, as AWS's `version` does.
    pub(crate) version: u64,
    pub(crate) exec: bool,
    /// The access key of the caller that ran it (its state-change events are put as that caller).
    pub(crate) access_key: String,
}

/// One container of a task.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Ctr {
    pub(crate) name: String,
    pub(crate) image: String,
    /// The id in the container's ARN.
    pub(crate) uid: String,
    /// The engine's id for it, once created.
    pub(crate) runtime_id: Option<String>,
    /// `PENDING`, `RUNNING`, `STOPPED`.
    pub(crate) last_status: String,
    pub(crate) exit_code: Option<i64>,
    pub(crate) reason: Option<String>,
    /// `UNKNOWN`, `HEALTHY`, `UNHEALTHY`.
    pub(crate) health: String,
    pub(crate) essential: bool,
    /// Published ports: container port, port on this machine, protocol.
    pub(crate) bindings: Vec<(u16, u16, String)>,
    /// Its address on the cluster's network.
    pub(crate) address: Option<String>,
}

/// What the runner tells the actor about a task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    /// Its images are being made ready.
    Pulling,
    /// Its images are ready.
    Pulled,
    /// Every container that is to run has started.
    Running,
    /// It is being stopped.
    Stopping { code: String, reason: String },
    /// It has stopped (its containers are removed).
    Stopped { code: String, reason: String },
    /// A container changed.
    Container(Box<CtrChange>),
    /// The task's health, from its essential containers'.
    Health(String),
}

/// What changed of a container.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CtrChange {
    pub(crate) name: String,
    pub(crate) runtime_id: Option<String>,
    pub(crate) last_status: Option<String>,
    pub(crate) exit_code: Option<i64>,
    pub(crate) reason: Option<String>,
    pub(crate) health: Option<String>,
    pub(crate) bindings: Option<Vec<(u16, u16, String)>>,
    pub(crate) address: Option<String>,
}

pub(crate) fn task_key(account: &str, cluster: &str, id: &str) -> String {
    format!("{account}/{cluster}/{id}")
}

pub(crate) fn task_arn(region: &str, account: &str, cluster: &str, id: &str) -> String {
    format!("arn:aws:ecs:{region}:{account}:task/{cluster}/{id}")
}

impl Task {
    pub(crate) fn is_stopped(&self) -> bool {
        self.last_status == "STOPPED"
    }

    /// Applies what the runner said at `now`; whether `lastStatus` moved.
    pub(crate) fn apply(&mut self, change: Change, now: i64) -> bool {
        let before = self.last_status.clone();
        match change {
            Change::Pulling => {
                self.last_status = "PENDING".into();
                self.pull_started_ms = Some(now);
            }
            Change::Pulled => self.pull_stopped_ms = Some(now),
            Change::Running => {
                self.last_status = "RUNNING".into();
                self.started_ms = Some(now);
            }
            Change::Stopping { code, reason } => {
                self.desired_status = "STOPPED".into();
                self.last_status = "DEPROVISIONING".into();
                self.stopping_ms.get_or_insert(now);
                self.stop_code.get_or_insert(code);
                self.stopped_reason.get_or_insert(reason);
            }
            Change::Stopped { code, reason } => {
                self.desired_status = "STOPPED".into();
                self.last_status = "STOPPED".into();
                self.stopping_ms.get_or_insert(now);
                self.stopped_ms = Some(now);
                self.stop_code.get_or_insert(code);
                self.stopped_reason.get_or_insert(reason);
                for c in &mut self.containers {
                    if c.last_status != "STOPPED" {
                        c.last_status = "STOPPED".into();
                    }
                }
            }
            Change::Container(c) => self.container(*c),
            Change::Health(h) => self.health = h,
        }
        self.version += 1;
        before != self.last_status
    }

    fn container(&mut self, c: CtrChange) {
        let Some(have) = self.containers.iter_mut().find(|x| x.name == c.name) else {
            return;
        };
        if let Some(v) = c.runtime_id {
            have.runtime_id = Some(v);
        }
        if let Some(v) = c.last_status {
            have.last_status = v;
        }
        if c.exit_code.is_some() {
            have.exit_code = c.exit_code;
        }
        if c.reason.is_some() {
            have.reason = c.reason;
        }
        if let Some(v) = c.health {
            have.health = v;
        }
        if let Some(v) = c.bindings {
            have.bindings = v;
        }
        if c.address.is_some() {
            have.address = c.address;
        }
    }
}

/// A container as `DescribeTasks` shows it.
pub(crate) fn ctr_view(region: &str, t: &Task, task_arn: &str, c: &Ctr) -> Value {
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
