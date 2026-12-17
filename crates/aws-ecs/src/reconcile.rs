//! What keeps a service's tasks at its desired count, and moves them to a new task definition: after each change to the service
//! or to one of its tasks, the tasks it is short of are started and the ones it no longer wants are stopped.
//!
//! **A rolling deployment**, as ECS's: new tasks are started while the running count stays at most `maximumPercent` of the
//! desired count (200 by default), and old ones are stopped while at least `minimumHealthyPercent` (100) stay running (a task
//! counts once it runs and its health is not `UNHEALTHY`). When the old deployment has no task left and the new one runs its
//! desired count, the deployment is `COMPLETED` and the service has reached a steady state.
//!
//! **With nothing to run or stop** there is nothing to wait for, and ECS still takes a moment: a deployment at a desired count of 0
//! is `IN_PROGRESS`, and a deleted service is `DRAINING`, for [`SETTLE_MS`].
//!
//! **A task that stops soon after it started** (under 30 seconds) makes the next start wait: 10 seconds, doubling up to five
//! minutes, so a crashing image does not loop hot (ECS throttles the same way).

use aws_wire::service::Caller;
use serde_json::{Map, Value};

use crate::core::{Core, Effect};
use crate::deployment_status::DeploymentStatus;
use crate::health_status::HealthStatus;
use crate::rollout_state::RolloutState;
use crate::service_status::ServiceStatus;
use crate::stop_code::StopCode;
use crate::svcmodel::{Service, service_key};
use crate::task_status::TaskStatus;
use crate::taskmodel::Task;

/// How long a change that has no task to wait for takes to be done with.
pub(crate) const SETTLE_MS: i64 = 5_000;
/// A task that ran less than this counts as a failure for the wait before the next start.
const QUICK_MS: i64 = 30_000;
const FIRST_WAIT_MS: i64 = 10_000;
const LONGEST_WAIT_MS: i64 = 300_000;

/// One of a service's tasks, as reconciling sees it.
struct Seen {
    key: String,
    deployment: String,
    running: bool,
    healthy: bool,
    created_ms: i64,
}

impl Core {
    /// Every service of every account, reconciled (after a start).
    pub(crate) fn reconcile_all(&mut self, region: &str) {
        let keys: Vec<String> = self.services.iter().map(|(k, _)| k.to_owned()).collect();
        for k in keys {
            self.reconcile(region, &k);
        }
    }

    /// Brings service `key`'s tasks to what it wants.
    pub(crate) fn reconcile(&mut self, region: &str, key: &str) {
        let Some(s) = self
            .services
            .get(key)
            .filter(|s| s.status != ServiceStatus::Inactive)
            .cloned()
        else {
            return;
        };
        let seen = self.seen(&s);
        let Some(primary) = s.primary().cloned() else {
            self.settle(region, key);
            return;
        };
        let (new, old): (Vec<&Seen>, Vec<&Seen>) =
            seen.iter().partition(|t| t.deployment == primary.id);
        let (max, min) = percents(&s);
        let desired = i64::from(s.desired);
        let ceiling = (desired * max / 100).max(desired);
        let floor = (desired * min + 99) / 100;
        let live = i64::try_from(seen.len()).unwrap_or(0);
        let mut stops: Vec<String> = Vec::new();
        // Scale in: the primary's newest tasks over the desired count.
        let mut fresh: Vec<&&Seen> = new.iter().collect();
        fresh.sort_by_key(|t| std::cmp::Reverse(t.created_ms));
        let over =
            usize::try_from((i64::try_from(new.len()).unwrap_or(0) - desired).max(0)).unwrap_or(0);
        stops.extend(fresh.iter().take(over).map(|t| t.key.clone()));
        // Old tasks go while enough healthy ones stay: those not running first.
        let healthy =
            i64::try_from(seen.iter().filter(|t| t.running && t.healthy).count()).unwrap_or(0);
        let mut spare = (healthy - floor).max(0);
        let mut leaving: Vec<&&Seen> = old.iter().collect();
        leaving.sort_by_key(|t| (t.running, t.created_ms));
        for t in leaving {
            if !t.running || spare > 0 {
                if t.running {
                    spare -= 1;
                }
                stops.push(t.key.clone());
            }
        }
        let short = desired - i64::try_from(new.len()).unwrap_or(0);
        let room = ceiling - live + i64::try_from(stops.len()).unwrap_or(0).min(live);
        let starts = if self.now_ms() < s.hold_until {
            0
        } else {
            short.min(room).max(0)
        };
        self.apply_plan(region, key, &stops, usize::try_from(starts).unwrap_or(0));
        self.settle(region, key);
    }

    /// The service's tasks that are to run (desired `RUNNING`).
    fn seen(&self, s: &Service) -> Vec<Seen> {
        let prefix = format!("{}/{}/", s.account, s.cluster);
        self.tasks
            .with_prefix(&prefix)
            .filter(|(_, t)| {
                t.service.as_deref() == Some(s.name.as_str())
                    && t.desired_status == TaskStatus::Running
            })
            .map(|(k, t)| Seen {
                key: k.to_owned(),
                deployment: t.started_by.clone().unwrap_or_default(),
                running: t.last_status == TaskStatus::Running,
                healthy: t.health != HealthStatus::Unhealthy,
                created_ms: t.created_ms,
            })
            .collect()
    }

    fn apply_plan(&mut self, region: &str, key: &str, stops: &[String], starts: usize) {
        let now = self.now_ms();
        let mut stopped = Vec::new();
        for k in stops {
            self.stop(
                region,
                k,
                StopCode::ServiceSchedulerInitiated,
                "Scaling activity initiated by (deployment)",
            );
            stopped.push(k.rsplit('/').next().unwrap_or(k).to_owned());
        }
        let mut started = Vec::new();
        for _ in 0..starts {
            match self.start_for(region, key) {
                Some(id) => started.push(id),
                None => break,
            }
        }
        let Some(s) = self.services.get_mut(key) else {
            return;
        };
        if !started.is_empty() {
            let ids: Vec<String> = started.iter().map(|i| format!("(task {i})")).collect();
            s.event(
                now,
                format!(
                    "(service {}) has started {} tasks: {}.",
                    s.name,
                    started.len(),
                    ids.join(" ")
                ),
            );
        }
        if !stopped.is_empty() {
            let ids: Vec<String> = stopped.iter().map(|i| format!("(task {i})")).collect();
            s.event(
                now,
                format!(
                    "(service {}) has stopped {} running tasks: {}.",
                    s.name,
                    stopped.len(),
                    ids.join(" ")
                ),
            );
        }
    }

    /// Starts one task of the service's primary deployment; its id.
    fn start_for(&mut self, region: &str, key: &str) -> Option<String> {
        let s = self.services.get(key)?.clone();
        let p = s.primary()?.clone();
        let d = self
            .defs
            .get(&crate::model::def_key(&s.account, &p.family, p.revision))?
            .clone();
        let def: Map<String, Value> = serde_json::from_str(&d.body).unwrap_or_default();
        let mut t: Task = match self.task_from(&s.account, &s.cluster, &d, &def, &s.launch_type) {
            Ok(t) => t,
            Err(e) => {
                // The service stays short a task: the next pass starts it.
                tracing::warn!("ecs: a task of {key} did not start: {e}");
                return None;
            }
        };
        t.group = format!("service:{}", s.name);
        t.started_by = Some(p.id.clone());
        t.service = Some(s.name.clone());
        t.access_key.clone_from(&s.created_by);
        let caller = Caller {
            access_key_id: s.created_by.clone(),
            account_id: s.account.clone(),
            region: region.to_owned(),
            endpoint: String::new(),
            service: None,
            session_token: None,
        };
        let id = t.id.clone();
        self.launch_with(region, caller, t, &def);
        Some(id)
    }

    /// Marks finished deployments and a service that has drained.
    fn settle(&mut self, region: &str, key: &str) {
        let now = self.now_ms();
        let Some(s) = self.services.get(key).cloned() else {
            return;
        };
        let seen = self.seen(&s);
        if s.status == ServiceStatus::Draining {
            self.drained(region, key, &s);
            return;
        }
        let Some(primary) = s.primary().cloned() else {
            return;
        };
        let done_at = primary.created_ms + SETTLE_MS;
        if s.desired == 0 && seen.is_empty() && now < done_at {
            if primary.rollout == RolloutState::InProgress {
                self.effects.push(later(region, key.to_owned(), done_at));
            }
            return;
        }
        let running_new = seen
            .iter()
            .filter(|t| t.deployment == primary.id && t.running)
            .count();
        let old_left = seen.iter().any(|t| t.deployment != primary.id);
        let Some(m) = self.services.get_mut(key) else {
            return;
        };
        if !old_left {
            for d in &mut m.deployments {
                if d.status == DeploymentStatus::Active {
                    d.status = DeploymentStatus::Inactive;
                    d.updated_ms = now;
                }
            }
            m.deployments
                .retain(|d| d.status != DeploymentStatus::Inactive);
        }
        let steady = !old_left
            && running_new == usize::try_from(m.desired).unwrap_or(0)
            && seen.len() == running_new;
        let name = m.name.clone();
        if let Some(p) = m
            .deployments
            .iter_mut()
            .find(|d| d.status == DeploymentStatus::Primary)
            && steady
            && p.rollout == RolloutState::InProgress
        {
            p.rollout = RolloutState::Completed;
            p.rollout_reason = format!("ECS deployment {} completed.", p.id);
            p.updated_ms = now;
            let id = p.id.clone();
            m.event(
                now,
                format!("(service {name}) deployment {id} deployment completed."),
            );
            m.event(now, format!("(service {name}) has reached a steady state."));
        }
    }

    /// A deleted service is `INACTIVE` once every task of it has stopped, and no sooner than its `hold_until`.
    fn drained(&mut self, region: &str, key: &str, s: &Service) {
        if self.has_live_tasks(s) {
            return;
        }
        if self.now_ms() < s.hold_until {
            self.effects
                .push(later(region, key.to_owned(), s.hold_until));
            return;
        }
        if let Some(m) = self.services.get_mut(key) {
            m.status = ServiceStatus::Inactive;
        }
    }

    /// After a task of a service stopped: a quick stop makes the next start wait. Answers when to reconcile again, if later.
    pub(crate) fn task_stopped(&mut self, t: &Task) -> Option<(String, i64)> {
        let name = t.service.clone()?;
        let key = service_key(&t.account, &t.cluster, &name);
        let now = self.now_ms();
        let s = self.services.get_mut(&key)?;
        let ran = t
            .started_ms
            .map_or(0, |at| t.stopped_ms.unwrap_or(now) - at);
        if t.stop_code == Some(StopCode::ServiceSchedulerInitiated) || ran >= QUICK_MS {
            s.failures = 0;
            return None;
        }
        s.failures = s.failures.saturating_add(1);
        let wait = (FIRST_WAIT_MS << s.failures.min(5).saturating_sub(1)).min(LONGEST_WAIT_MS);
        s.hold_until = now + wait;
        Some((key, s.hold_until))
    }

    /// The service a task key belongs to, if any.
    pub(crate) fn service_of_task(&self, task: &str) -> Option<String> {
        let t = self.tasks.get(task)?;
        Some(service_key(&t.account, &t.cluster, t.service.as_deref()?))
    }
}

/// `maximumPercent` and `minimumHealthyPercent` (200 and 100 by default).
fn percents(s: &Service) -> (i64, i64) {
    let body: Value = serde_json::from_str(&s.body).unwrap_or(Value::Null);
    let get = |k: &str, d: i64| {
        body.pointer(&format!("/deploymentConfiguration/{k}"))
            .and_then(Value::as_i64)
            .unwrap_or(d)
    };
    (
        get("maximumPercent", 200),
        get("minimumHealthyPercent", 100),
    )
}

/// What a later reconcile is asked with.
pub(crate) fn later(region: &str, key: String, at_ms: i64) -> Effect {
    Effect::Later {
        region: region.to_owned(),
        key,
        at_ms,
    }
}
