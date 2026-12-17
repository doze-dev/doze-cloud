//! A cluster's `statistics` (`DescribeClusters` with `include: ["STATISTICS"]`): its tasks and services counted by launch type, in
//! the order ECS lists them.

use serde_json::{Value, json};

use crate::core::Core;
use crate::model::Cluster;
use crate::service_status::ServiceStatus;
use crate::task_status::TaskStatus;

/// A launch type as the statistics' names spell it, and as a task or service records it.
const EC2: (&str, &str) = ("EC2", "EC2");
const FARGATE: (&str, &str) = ("Fargate", "FARGATE");
const EXTERNAL: (&str, &str) = ("External", "EXTERNAL");
const MANAGED: (&str, &str) = ("ManagedInstances", "MANAGED_INSTANCES");

impl Core {
    pub(crate) fn statistics(&self, c: &Cluster) -> Value {
        let prefix = format!("{}/{}/", c.account, c.name);
        let tasks = |running: bool, kind: &str| {
            self.tasks
                .with_prefix(&prefix)
                .filter(|(_, t)| t.launch_type == kind)
                .filter(|(_, t)| match t.last_status {
                    TaskStatus::Running => running,
                    TaskStatus::Stopped => false,
                    TaskStatus::Provisioning | TaskStatus::Pending | TaskStatus::Deprovisioning => {
                        !running
                    }
                })
                .count()
        };
        let services = |status: ServiceStatus, kind: &str| {
            self.services
                .with_prefix(&prefix)
                .filter(|(_, s)| s.status == status && s.launch_type == kind)
                .count()
        };
        let stat = |name: String, n: usize| json!({"name": name, "value": n.to_string()});
        let mut out = Vec::new();
        for pair in [[EC2, FARGATE], [EXTERNAL, ("", "")], [MANAGED, ("", "")]] {
            for running in [true, false] {
                let word = if running { "running" } else { "pending" };
                for (name, kind) in pair.iter().filter(|p| !p.0.is_empty()) {
                    out.push(stat(
                        format!("{word}{name}TasksCount"),
                        tasks(running, kind),
                    ));
                }
            }
        }
        let draining = ServiceStatus::Draining;
        for (name, kind) in [EC2, FARGATE] {
            out.push(stat(
                format!("active{name}ServiceCount"),
                services(ServiceStatus::Active, kind),
            ));
        }
        for (name, kind) in [EC2, FARGATE] {
            out.push(stat(
                format!("draining{name}ServiceCount"),
                services(draining, kind),
            ));
        }
        for (name, kind) in [EXTERNAL, MANAGED] {
            out.push(stat(
                format!("active{name}ServiceCount"),
                services(ServiceStatus::Active, kind),
            ));
            out.push(stat(
                format!("draining{name}ServiceCount"),
                services(draining, kind),
            ));
        }
        Value::Array(out)
    }
}
