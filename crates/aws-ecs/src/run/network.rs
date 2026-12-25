//! The cluster's network, as a task holds it: joined before the task's containers are made, left once they are removed. The last
//! task to leave takes the network with it (`aws_containers::Containers::network_done`), so an idle cluster, a deleted one and a
//! server that stopped have none; the cluster's next task makes it again.

use std::sync::Arc;

use aws_containers::{Containers, Engine, NetworkUse, SCOPE_LABEL};

use super::start::CLUSTER_LABEL;

/// A task's hold on its cluster's network. It keeps the engine and the handle itself: a server that is stopping has let go of
/// the service by the time its tasks end.
#[derive(Debug)]
pub(crate) struct Joined {
    pub(crate) engine: Arc<dyn Engine>,
    containers: Arc<Containers>,
    used: NetworkUse,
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

    /// The task is over and its containers are removed.
    pub(crate) async fn leave(self) {
        self.containers
            .network_done(self.engine.as_ref(), self.used)
            .await;
    }
}

/// The name of a cluster's network: `doze-ecs-<scope>-<cluster>`.
fn network_name(containers: &Containers, cluster: &str) -> String {
    let labels = containers.owner_labels();
    let scope: String = labels
        .get(SCOPE_LABEL)
        .map_or("", String::as_str)
        .chars()
        .take(8)
        .collect();
    format!("doze-ecs-{scope}-{cluster}")
}
