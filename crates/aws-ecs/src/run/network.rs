//! What a task holds on the engine beside its containers: its cluster's network and its own volumes, from before its containers
//! are made until they are removed. The volumes go with it, and the last task to leave takes the network
//! (`aws_containers::Containers::network_done`), so an idle cluster, a deleted one and a server that stopped have none; the
//! cluster's next task makes it again.

use std::sync::Arc;

use aws_containers::{Containers, Engine, NetworkUse, SCOPE_LABEL};

use super::start::CLUSTER_LABEL;
use super::volumes::Volume;

/// A task's hold on its cluster's network and its volumes. It keeps the engine and the handle itself: a server that is stopping has let go of
/// the service by the time its tasks end.
#[derive(Debug)]
pub(crate) struct Joined {
    pub(crate) engine: Arc<dyn Engine>,
    containers: Arc<Containers>,
    used: NetworkUse,
    /// The volumes that go with the task.
    volumes: Vec<String>,
}

impl Joined {
    /// Counts the task in; the network is made by [`Self::ready`]. Apart, so that a task stopped while the engine makes it still
    /// has a hold to give back.
    pub(crate) async fn new(
        engine: &Arc<dyn Engine>,
        containers: &Arc<Containers>,
        cluster: &str,
    ) -> Self {
        let used = containers
            .network_use(engine.about(), &network_name(containers, cluster))
            .await;
        Self {
            engine: Arc::clone(engine),
            containers: Arc::clone(containers),
            used,
            volumes: Vec::new(),
        }
    }

    /// Makes the network if it is not there, labelled as the containers are; its name.
    pub(crate) async fn ready(&self, cluster: &str) -> Result<String, String> {
        self.containers
            .network_ready(
                self.engine.as_ref(),
                &self.used,
                &[(CLUSTER_LABEL, cluster)],
            )
            .await
            .map_err(|e| e.to_string())?;
        Ok(network_name(&self.containers, cluster))
    }

    /// Makes each volume the engine keeps for the task, labelled as the containers are.
    pub(crate) async fn volumes<'a>(
        &mut self,
        cluster: &str,
        volumes: impl Iterator<Item = &'a Volume>,
    ) -> Result<(), String> {
        for v in volumes {
            let Volume::Named { name, keep } = v else {
                continue;
            };
            if !keep {
                self.volumes.push(name.clone());
            }
            self.containers
                .volume_ready(
                    self.engine.as_ref(),
                    name,
                    *keep,
                    &[(CLUSTER_LABEL, cluster)],
                )
                .await
                .map_err(|e| format!("{name}: {e}"))?;
        }
        Ok(())
    }

    /// The task is over and its containers are removed.
    pub(crate) async fn leave(self) {
        for name in &self.volumes {
            if let Err(e) = self.engine.volume_remove(name).await {
                tracing::warn!("ecs: the volume {name} was not removed: {e}");
            }
        }
        self.containers
            .network_done(self.engine.as_ref(), self.used)
            .await;
    }
}

/// The name of a cluster's network: `doze-ecs-<scope>-<cluster>`.
fn network_name(containers: &Containers, cluster: &str) -> String {
    format!("{}-{cluster}", server_name(containers))
}

/// What the names of what this server keeps on an engine for its clusters begin with: `doze-ecs-<scope>`.
pub(crate) fn server_name(containers: &Containers) -> String {
    let labels = containers.owner_labels();
    let scope: String = labels
        .get(SCOPE_LABEL)
        .map_or("", String::as_str)
        .chars()
        .take(8)
        .collect();
    format!("doze-ecs-{scope}")
}
