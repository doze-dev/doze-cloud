//! What the runner reports, applied to the task's record; the events a change makes; the stop of every task at a restart; and
//! `ExecuteCommand`, which is refused with what to do instead.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::Value;

use crate::cluster_status::ClusterStatus;
use crate::core::{Core, Effect};
use crate::errors::invalid;
use crate::stop_code::StopCode;
use crate::taskmodel::{Change, task_arn};

impl Core {
    /// Applies a change the runner reported (a task forgotten already is left alone).
    pub(crate) fn update(&mut self, region: &str, key: &str, change: Change) {
        let now = self.now_ms();
        let Some(t) = self.tasks.get_mut(key) else {
            return;
        };
        if t.is_stopped() {
            return;
        }
        let health_before = t.health;
        let moved = t.apply(change, now);
        let health_moved = t.health != health_before;
        let stopped = t.is_stopped().then(|| t.clone());
        if moved {
            let detail = Self::task_view(region, t, false);
            let resource = task_arn(region, &t.account, &t.cluster, &t.id);
            self.effects.push(Effect::Event {
                region: region.to_owned(),
                account: t.account.clone(),
                key_id: t.access_key.clone(),
                resource,
                detail,
            });
        }
        if let Some(t) = stopped
            && let Some((service, at_ms)) = self.task_stopped(&t)
        {
            self.effects
                .push(crate::reconcile::later(region, service, at_ms));
        }
        if (moved || health_moved)
            && let Some(service) = self.service_of_task(key)
        {
            self.reconcile(region, &service);
        }
        self.forget_stopped();
    }

    /// At a start of doze-cloud: every task that was not stopped is, as its containers went with the server that ran them.
    pub(crate) fn stop_all_at_start(&mut self) -> usize {
        let now = self.now_ms();
        let keys: Vec<String> = self
            .tasks
            .iter()
            .filter(|(_, t)| !t.is_stopped())
            .map(|(k, _)| k.to_owned())
            .collect();
        for k in &keys {
            if let Some(t) = self.tasks.get_mut(k) {
                t.apply(
                    Change::Stopped {
                        code: StopCode::TerminationNotice,
                        reason: "doze-cloud stopped, and its task containers with it".into(),
                    },
                    now,
                );
            }
        }
        self.forget_stopped();
        keys.len()
    }

    /// At a start, after [`Self::stop_all_at_start`] and the services' reconcile: the networks of active clusters with no task
    /// left to run go ([`Effect::Forget`]). An earlier run made them; the next task of the cluster makes its network again. So
    /// nothing of ECS outlives the server's sweep of the engines it noted (`aws_containers::Containers::sweep_leftovers`).
    pub(crate) fn forget_idle_networks(&mut self) {
        let busy: std::collections::BTreeSet<&str> = self
            .tasks
            .iter()
            .filter(|(_, t)| !t.is_stopped())
            .map(|(_, t)| t.cluster.as_str())
            .collect();
        let idle: std::collections::BTreeSet<String> = self
            .clusters
            .iter()
            .filter(|(_, c)| c.status == ClusterStatus::Active && !busy.contains(c.name.as_str()))
            .map(|(_, c)| c.name.clone())
            .collect();
        if !idle.is_empty() {
            self.effects.push(Effect::Forget {
                tasks: Vec::new(),
                clusters: idle.into_iter().collect(),
            });
        }
    }

    /// `ExecuteCommand`: there is no Session Manager agent in a task here, so it is refused, saying how to get a shell instead.
    pub(crate) fn execute_command(&self, r: &In<'_>) -> Result<Value, ApiError> {
        self.cluster(r)?;
        let task = r.s("task");
        let id = task.rsplit('/').next().unwrap_or(task);
        let cluster = Self::cluster_name(r);
        let runtime = self
            .tasks
            .get(&crate::taskmodel::task_key(r.account(), &cluster, id))
            .and_then(|t| {
                let want = r.nonempty("container");
                t.containers
                    .iter()
                    .find(|c| want.is_none_or(|w| c.name == w))
                    .and_then(|c| c.runtime_id.clone())
            });
        let how = runtime.map_or_else(
            || "docker exec -it <the container's runtimeId, from DescribeTasks> sh".to_owned(),
            |id| format!("docker exec -it {id} sh"),
        );
        Err(invalid(format!(
            "ExecuteCommand needs the Session Manager agent, which doze-cloud's tasks do not run. The task's containers are on your container engine: {how}"
        )))
    }
}
