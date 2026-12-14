//! A task's supervisor once its containers run: each container's end and health reported, the task stopped when an essential
//! container ends or a stop is asked for, and its containers removed. Also the cluster's network and the gateway's address.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use aws_containers::{Containers, Engine, HostRoute};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::start::{CLUSTER_LABEL, Started};
use super::{Runner, tell};
use crate::Inner;
use crate::core::Launch;
use crate::health_status::HealthStatus;
use crate::stop_code::StopCode;
use crate::task_status::TaskStatus;
use crate::taskmodel::{Change, CtrChange};

/// How often health is read from the engine.
const HEALTH_EVERY: Duration = Duration::from_secs(2);

/// The cluster's network, made the first time a task of it runs: `doze-ecs-<scope>-<cluster>`, labelled as the containers are.
pub(crate) async fn network(
    engine: &dyn Engine,
    containers: &Containers,
    cluster: &str,
) -> Result<String, String> {
    let name = network_name(containers, cluster);
    let mut labels = containers.owner_labels();
    labels.insert(CLUSTER_LABEL.into(), cluster.to_owned());
    match engine.network_create(&name, &labels).await {
        Ok(_) => Ok(name),
        Err(e) if e.status == 409 || e.message.contains("already exists") => Ok(name),
        Err(e) => Err(e.to_string()),
    }
}

/// The name of a cluster's network: `doze-ecs-<scope>-<cluster>`.
pub(crate) fn network_name(containers: &Containers, cluster: &str) -> String {
    let labels = containers.owner_labels();
    let scope: String = labels
        .get(aws_containers::SCOPE_LABEL)
        .map_or("", String::as_str)
        .chars()
        .take(8)
        .collect();
    format!("doze-ecs-{scope}-{cluster}")
}

/// The `/etc/hosts` line that gives a task on a bridge network the engine's gateway as `host.docker.internal`.
const HOST_GATEWAY: &str = "host.docker.internal:host-gateway";

/// The gateway's address for a task's containers (`AWS_ENDPOINT_URL`), and an `/etc/hosts` line that makes the engine's name for
/// this machine work where the engine does not add it (Docker Engine on Linux). Functions' rule (aws-containers' `handed.rs`):
/// the advertised address by its `.doze` name on doze's engine, at the advertised port when that is on loopback, else at the port
/// the gateway listens on.
pub(crate) async fn endpoint(r: &Runner, engine: &dyn Engine) -> (Option<String>, Option<String>) {
    let about = engine.about();
    // A task is on the cluster's bridge network, not the host's (as a Lambda container is on Linux): it reaches this machine by
    // the engine's gateway, under the name the other engines give it, where 127.0.0.1 would be the task itself.
    let bridged = matches!(about.route, HostRoute::HostNetwork);
    if let Some(url) = r.containers.gateway_for(about).await {
        return match url.strip_prefix("http://127.0.0.1:") {
            Some(port) if bridged => (
                Some(format!("http://host.docker.internal:{port}")),
                Some(HOST_GATEWAY.to_owned()),
            ),
            _ => (Some(url), None),
        };
    }
    // The port the gateway listens on, which the bus owns (`aws_peers::Peers::bound`).
    let bound = aws_peers::Peers::bound_of(r.peers.as_deref());
    let Some(port) = bound.rsplit(':').next().filter(|p| !p.is_empty()) else {
        return (None, None);
    };
    match &about.route {
        HostRoute::HostNetwork => (
            Some(format!("http://host.docker.internal:{port}")),
            Some(HOST_GATEWAY.to_owned()),
        ),
        HostRoute::Name(host) => (Some(format!("http://{host}:{port}")), None),
        HostRoute::Unreachable(why) => {
            tracing::warn!("ecs: tasks cannot reach doze-cloud: {why}");
            (None, None)
        }
    }
}

/// Watches a running task until it ends, then removes its containers.
pub(crate) async fn watch(
    inner: &Weak<Inner>,
    launch: &Launch,
    engine: Arc<dyn Engine>,
    started: Vec<Started>,
    stop: CancellationToken,
) {
    let (tx, mut ended) = mpsc::channel::<(String, i64)>(started.len().max(1));
    for s in &started {
        let (engine, tx, s) = (Arc::clone(&engine), tx.clone(), s.clone());
        tokio::spawn(async move {
            let code = engine.wait(&s.id).await.unwrap_or(-1);
            drop(tx.send((s.name, code)).await);
        });
    }
    drop(tx);
    let shutdown = inner
        .upgrade()
        .map(|i| i.runner.tasks.stopping())
        .unwrap_or_default();
    let mut health: BTreeMap<String, HealthStatus> = BTreeMap::new();
    let mut left = started.len();
    let outcome = loop {
        tokio::select! {
            () = stop.cancelled() => break Some((StopCode::UserInitiated, "Task stopped by user".to_owned())),
            () = shutdown.cancelled() => break None,
            got = ended.recv() => {
                let Some((name, code)) = got else { break Some((StopCode::EssentialContainerExited, "Essential container in task exited".into())) };
                left = left.saturating_sub(1);
                let change = CtrChange { name: name.clone(), last_status: Some(TaskStatus::Stopped), exit_code: Some(code), ..CtrChange::default() };
                tell(inner, &launch.region, &launch.key, Change::Container(Box::new(change))).await;
                if started.iter().any(|s| s.name == name && s.essential) || left == 0 {
                    break Some((StopCode::EssentialContainerExited, "Essential container in task exited".into()));
                }
            }
            () = tokio::time::sleep(HEALTH_EVERY), if started.iter().any(|s| s.has_health) => {
                read_health(inner, launch, engine.as_ref(), &started, &mut health).await;
            }
        }
    };
    let Some((code, reason)) = outcome else {
        // doze-cloud is stopping: its containers go with it; the next start says the task stopped.
        remove_all(engine.as_ref(), &started).await;
        return;
    };
    finish(inner, launch, engine.as_ref(), &started, code, reason).await;
}

/// Stops a task whose end was decided: each container stopped, its exit code reported, the containers removed.
async fn finish(
    inner: &Weak<Inner>,
    launch: &Launch,
    engine: &dyn Engine,
    started: &[Started],
    code: StopCode,
    reason: String,
) {
    tell(
        inner,
        &launch.region,
        &launch.key,
        Change::Stopping {
            code,
            reason: reason.clone(),
        },
    )
    .await;
    stop_all(engine, started).await;
    for s in started {
        let code = engine
            .inspect(&s.id)
            .await
            .ok()
            .flatten()
            .and_then(|i| i.exit_code);
        let change = CtrChange {
            name: s.name.clone(),
            last_status: Some(TaskStatus::Stopped),
            exit_code: code,
            ..CtrChange::default()
        };
        tell(
            inner,
            &launch.region,
            &launch.key,
            Change::Container(Box::new(change)),
        )
        .await;
    }
    remove_all(engine, started).await;
    tell(
        inner,
        &launch.region,
        &launch.key,
        Change::Stopped { code, reason },
    )
    .await;
}

/// Each container's health, and the task's: `HEALTHY` when every essential container with a check is, `UNHEALTHY` when one is not.
async fn read_health(
    inner: &Weak<Inner>,
    launch: &Launch,
    engine: &dyn Engine,
    started: &[Started],
    seen: &mut BTreeMap<String, HealthStatus>,
) {
    let mut task = HealthStatus::Healthy;
    for s in started.iter().filter(|s| s.has_health) {
        let h = match engine
            .inspect(&s.id)
            .await
            .ok()
            .flatten()
            .and_then(|i| i.health)
        {
            Some(h) if h == "healthy" => HealthStatus::Healthy,
            Some(h) if h == "unhealthy" => HealthStatus::Unhealthy,
            _ => HealthStatus::Unknown,
        };
        if s.essential && h != HealthStatus::Healthy && task != HealthStatus::Unhealthy {
            task = if h == HealthStatus::Unhealthy {
                HealthStatus::Unhealthy
            } else {
                HealthStatus::Unknown
            };
        }
        if seen.get(&s.name) != Some(&h) {
            seen.insert(s.name.clone(), h);
            let change = CtrChange {
                name: s.name.clone(),
                health: Some(h),
                ..CtrChange::default()
            };
            tell(
                inner,
                &launch.region,
                &launch.key,
                Change::Container(Box::new(change)),
            )
            .await;
        }
    }
    if seen.get("") != Some(&task) {
        seen.insert(String::new(), task);
        tell(inner, &launch.region, &launch.key, Change::Health(task)).await;
    }
}

/// Stops every container, the last started first, each after its grace.
async fn stop_all(engine: &dyn Engine, started: &[Started]) {
    for s in started.iter().rev() {
        if let Err(e) = engine.stop(&s.id, s.stop_secs).await {
            tracing::debug!("ecs: stopping {}: {e}", s.name);
        }
    }
}

async fn remove_all(engine: &dyn Engine, started: &[Started]) {
    for s in started.iter().rev() {
        if let Err(e) = engine.remove(&s.id).await {
            tracing::warn!(
                "ecs: container {} ({}) could not be removed: {e}",
                s.name,
                s.id
            );
        }
    }
}

/// Removes what a task that did not start had created.
pub(crate) async fn take_down(inner: &Weak<Inner>, _launch: &Launch, started: &[Started]) {
    if started.is_empty() {
        return;
    }
    let Some(engine) = inner.upgrade().and_then(|i| i.runner.containers.known()) else {
        return;
    };
    stop_all(engine.as_ref(), started).await;
    remove_all(engine.as_ref(), started).await;
}
