//! A service as ECS keeps it: the task definition it runs, how many tasks it keeps running, and its deployments (the newest is
//! `PRIMARY`; an older one is `ACTIVE` until its tasks are replaced). Keyed `<account>/<cluster>/<name>`.

use serde::{Deserialize, Serialize};

use crate::deployment_status::DeploymentStatus;
use crate::rollout_state::RolloutState;
use crate::service_status::ServiceStatus;

/// The most events a service keeps (AWS shows the newest 100).
pub(crate) const MAX_EVENTS: usize = 100;

/// A service.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Service {
    pub(crate) account: String,
    pub(crate) cluster: String,
    pub(crate) name: String,
    pub(crate) status: ServiceStatus,
    pub(crate) desired: u32,
    pub(crate) launch_type: String,
    pub(crate) created_ms: i64,
    pub(crate) created_by: String,
    /// What the request gave that is answered as given (`networkConfiguration`, `deploymentConfiguration`, `loadBalancers`,
    /// `serviceRegistries`, `placementConstraints`, ...), JSON text.
    pub(crate) body: String,
    pub(crate) deployments: Vec<Deployment>,
    /// The newest first: id, time, message.
    pub(crate) events: Vec<(String, i64, String)>,
    pub(crate) tags: Vec<(String, String)>,
    /// When a replacement may next be started (after tasks that failed quickly), ms.
    pub(crate) hold_until: i64,
    /// Tasks that stopped soon after starting, in a row.
    pub(crate) failures: u32,
}

/// One deployment of a service.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Deployment {
    /// `ecs-svc/<19 digits>`.
    pub(crate) id: String,
    pub(crate) status: DeploymentStatus,
    pub(crate) family: String,
    pub(crate) revision: u32,
    pub(crate) desired: u32,
    pub(crate) created_ms: i64,
    pub(crate) updated_ms: i64,
    pub(crate) rollout: RolloutState,
    pub(crate) rollout_reason: String,
}

pub(crate) fn service_key(account: &str, cluster: &str, name: &str) -> String {
    format!("{account}/{cluster}/{name}")
}

pub(crate) fn service_arn(region: &str, account: &str, cluster: &str, name: &str) -> String {
    format!("arn:aws:ecs:{region}:{account}:service/{cluster}/{name}")
}

impl Service {
    /// The `PRIMARY` deployment.
    pub(crate) fn primary(&self) -> Option<&Deployment> {
        self.deployments
            .iter()
            .find(|d| d.status == DeploymentStatus::Primary)
    }

    /// Keeps an event, the newest first, under an id of its own. An event that cannot be given an id is not kept: it is a
    /// note, and the service's state does not depend on it.
    pub(crate) fn event(&mut self, at: i64, message: String) {
        match crate::tasks::new_id() {
            Ok(id) => {
                self.events.insert(0, (id, at, message));
                self.events.truncate(MAX_EVENTS);
            }
            Err(e) => tracing::warn!("ecs: an event of {} was not kept: {e}", self.name),
        }
    }
}
