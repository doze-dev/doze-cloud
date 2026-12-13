//! The runner: what turns a task's record into containers on the engine, and tells the actor how it goes.
//!
//! The actor decides (a task is made, a task is to stop) and returns effects; the runner carries them out off the actor, one
//! supervisor a task, and reports each step back as a [`Change`]. A supervisor:
//!
//! 1. finds the engine (the first task of the server looks for one; none: the task fails to start, with what was tried);
//! 2. makes every image ready (`image.rs`), then the cluster's network;
//! 3. reads the task's secrets, its role's credentials and its log groups over the peer bus (`peer.rs`);
//! 4. creates and starts each container after what it depends on (`plan.rs`, `start.rs`), and sends `awslogs` output to
//!    CloudWatch Logs (`logs.rs`);
//! 5. watches them: an essential container that ends stops the task; a stop asked for stops every container (each after its
//!    `stopTimeout`);
//! 6. removes the containers.
//!
//! When doze-cloud stops, every task's containers are removed (as doze does with the engine it handed). The tasks that were
//! running are stopped on the next start (`resume`), and services start new ones.

mod image;
mod logs;
mod peer;
mod plan;
mod start;
mod watch;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use aws_containers::{Containers, Images};
use aws_peers::Peers;
use doze_runtime::{Clock, Tasks};
use tokio_util::sync::CancellationToken;

use crate::Inner;
use crate::core::Launch;
use crate::taskmodel::Change;

/// What runs tasks.
#[derive(Debug)]
pub(crate) struct Runner {
    pub(crate) containers: Arc<Containers>,
    pub(crate) images: OnceLock<Arc<dyn Images>>,
    pub(crate) peers: Option<Arc<Peers>>,
    /// The gateway's address as a container reaches it, once the server listens (`http://<host>:<port>` by the engine's route
    /// otherwise).
    pub(crate) endpoint: OnceLock<(String, String)>,
    pub(crate) tasks: Tasks,
    pub(crate) dir: PathBuf,
    pub(crate) clock: Arc<dyn Clock>,
    /// Each running supervisor, by task key: its stop switch, and what it cancels once it has ended (its containers removed).
    live: Mutex<HashMap<String, Live>>,
}

impl Runner {
    pub(crate) fn new(
        containers: Arc<Containers>,
        peers: Option<Arc<Peers>>,
        tasks: Tasks,
        dir: PathBuf,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            containers,
            images: OnceLock::new(),
            peers,
            endpoint: OnceLock::new(),
            tasks,
            dir,
            clock,
            live: Mutex::new(HashMap::new()),
        }
    }

    fn live(&self) -> std::sync::MutexGuard<'_, HashMap<String, Live>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a supervisor for a new task.
    pub(crate) fn launch(&self, inner: &Arc<Inner>, launch: Launch) {
        let live = Live {
            stop: CancellationToken::new(),
            ended: CancellationToken::new(),
        };
        let stop = live.stop.clone();
        self.live().insert(launch.key.clone(), live);
        let weak: Weak<Inner> = Arc::downgrade(inner);
        self.tasks.spawn(start::supervise(weak, launch, stop));
    }

    /// Asks a task's supervisor to stop it; `false` when no supervisor has it (a task of an earlier run).
    pub(crate) fn stop(&self, key: &str) -> bool {
        self.live().get(key).is_some_and(|s| {
            s.stop.cancel();
            true
        })
    }

    /// Stops the supervisors of `keys` and waits until each has ended, its containers removed.
    pub(crate) async fn stop_and_wait(&self, keys: &[String]) {
        let ended: Vec<CancellationToken> = {
            let live = self.live();
            keys.iter()
                .filter_map(|k| live.get(k))
                .map(|s| {
                    s.stop.cancel();
                    s.ended.clone()
                })
                .collect()
        };
        for e in ended {
            e.cancelled().await;
        }
    }

    /// A supervisor has ended: it is no longer live, and whoever waits for it is told.
    pub(crate) fn done(&self, key: &str) {
        if let Some(s) = self.live().remove(key) {
            s.ended.cancel();
        }
    }
}

/// A running supervisor.
#[derive(Debug)]
struct Live {
    /// Cancelled to stop the task.
    stop: CancellationToken,
    /// Cancelled once the supervisor has ended.
    ended: CancellationToken,
}

/// A change for the actor, from a supervisor.
pub(crate) async fn tell(inner: &Weak<Inner>, region: &str, key: &str, change: Change) {
    let Some(inner) = inner.upgrade() else { return };
    if let Err(e) = inner.update(region, key, change).await {
        tracing::warn!("ecs: task {key}: {}", e.message);
    }
}

/// Puts an `ECS Task State Change` event on the account's default bus; a bus that is not served is skipped.
pub(crate) async fn event(
    peers: Option<Arc<Peers>>,
    caller: &aws_wire::service::Caller,
    resource: &str,
    detail: &serde_json::Value,
) {
    let Some(peers) = peers else { return };
    let detail = detail.to_string();
    let resources = [resource.to_owned()];
    let event = aws_peers::event_bus::Event {
        bus: None,
        source: "aws.ecs",
        detail_type: "ECS Task State Change",
        detail: &detail,
        resources: &resources,
        time_ms: None,
    };
    if let Err(e) = aws_peers::event_bus::put(&peers, Some("ecs"), caller, &event).await
        && aws_peers::not_running(&e) != Some("events")
    {
        tracing::debug!(
            "ecs: the task's state change was not put on the default bus: {}",
            e.message
        );
    }
}

/// Removes a deleted cluster's network, when the server noted it started containers (else there is none to remove: one is made
/// only by a task about to start, and a start removes those of clusters with nothing running).
pub(crate) async fn drop_network(r: &Runner, cluster: &str) {
    let engine = match r.containers.known() {
        Some(e) => e,
        None if r.containers.ever_started() => match r.containers.engine().await {
            Ok(e) => e,
            Err(_) => return,
        },
        None => return,
    };
    let name = watch::network_name(&r.containers, cluster);
    if let Err(e) = engine.network_remove(&name).await {
        tracing::debug!("ecs: the network {name} was not removed: {e}");
    }
}
