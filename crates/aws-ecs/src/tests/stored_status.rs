//! Statuses are kept as their names: a record written when each status was a `String` opens as the enums, and is written
//! back byte for byte. The `Old*` structs are the records' shapes before the enums, field for field.

use doze_store::record::{decode, encode};
use serde::{Deserialize, Serialize};

use crate::cluster_status::ClusterStatus;
use crate::deployment_status::DeploymentStatus;
use crate::health_status::HealthStatus;
use crate::model::{Cluster, TaskDef};
use crate::rollout_state::RolloutState;
use crate::service_status::ServiceStatus;
use crate::stop_code::StopCode;
use crate::svcmodel::Service;
use crate::task_def_status::TaskDefStatus;
use crate::task_status::TaskStatus;
use crate::taskmodel::Task;

#[derive(Default, Serialize, Deserialize)]
struct OldCluster {
    account: String,
    name: String,
    status: String,
    created_ms: i64,
    tags: Vec<(String, String)>,
    settings: Vec<(String, String)>,
    configuration: Option<String>,
    capacity_providers: Vec<String>,
    strategy: Option<String>,
    namespace: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct OldTaskDef {
    account: String,
    family: String,
    revision: u32,
    status: String,
    registered_ms: i64,
    deregistered_ms: Option<i64>,
    registered_by: String,
    body: String,
    tags: Vec<(String, String)>,
}

#[derive(Default, Serialize, Deserialize)]
struct OldTask {
    account: String,
    cluster: String,
    id: String,
    family: String,
    revision: u32,
    group: String,
    started_by: Option<String>,
    launch_type: String,
    last_status: String,
    desired_status: String,
    health: String,
    created_ms: i64,
    pull_started_ms: Option<i64>,
    pull_stopped_ms: Option<i64>,
    started_ms: Option<i64>,
    stopping_ms: Option<i64>,
    stopped_ms: Option<i64>,
    stop_code: Option<String>,
    stopped_reason: Option<String>,
    containers: Vec<OldCtr>,
    overrides: String,
    tags: Vec<(String, String)>,
    cpu: Option<String>,
    memory: Option<String>,
    service: Option<String>,
    version: u64,
    exec: bool,
    access_key: String,
}

#[derive(Default, Serialize, Deserialize)]
struct OldCtr {
    name: String,
    image: String,
    uid: String,
    runtime_id: Option<String>,
    last_status: String,
    exit_code: Option<i64>,
    reason: Option<String>,
    health: String,
    essential: bool,
    bindings: Vec<(u16, u16, String)>,
    address: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct OldService {
    account: String,
    cluster: String,
    name: String,
    status: String,
    desired: u32,
    launch_type: String,
    created_ms: i64,
    created_by: String,
    body: String,
    deployments: Vec<OldDeployment>,
    events: Vec<(String, i64, String)>,
    tags: Vec<(String, String)>,
    hold_until: i64,
    failures: u32,
}

#[derive(Default, Serialize, Deserialize)]
struct OldDeployment {
    id: String,
    status: String,
    family: String,
    revision: u32,
    desired: u32,
    created_ms: i64,
    updated_ms: i64,
    rollout: String,
    rollout_reason: String,
}

/// `old` encoded, decoded as `New`, encoded again: the same bytes. The decoded record is returned for its fields to be read.
fn same_bytes<Old: Serialize, New: Serialize + serde::de::DeserializeOwned>(old: &Old) -> New {
    let bytes = encode("old", 1, old).unwrap();
    let new: New = decode("new", 1, &bytes).unwrap();
    assert_eq!(encode("new", 1, &new).unwrap(), bytes);
    new
}

#[test]
fn every_status_ever_written_opens_and_is_written_back_the_same() {
    for (cluster, want) in [
        ("ACTIVE", ClusterStatus::Active),
        ("INACTIVE", ClusterStatus::Inactive),
    ] {
        let old = OldCluster {
            name: "orders".into(),
            status: cluster.into(),
            ..OldCluster::default()
        };
        assert_eq!(same_bytes::<_, Cluster>(&old).status, want);
    }
    for (def, want) in [
        ("ACTIVE", TaskDefStatus::Active),
        ("INACTIVE", TaskDefStatus::Inactive),
        ("DELETE_IN_PROGRESS", TaskDefStatus::DeleteInProgress),
    ] {
        let old = OldTaskDef {
            family: "web".into(),
            status: def.into(),
            ..OldTaskDef::default()
        };
        assert_eq!(same_bytes::<_, TaskDef>(&old).status, want);
    }
    for name in TaskStatus::NAMES {
        for (health, want) in [
            ("UNKNOWN", HealthStatus::Unknown),
            ("HEALTHY", HealthStatus::Healthy),
            ("UNHEALTHY", HealthStatus::Unhealthy),
        ] {
            let ctr = OldCtr {
                name: "web".into(),
                last_status: (*name).into(),
                health: health.into(),
                ..OldCtr::default()
            };
            let old = OldTask {
                last_status: (*name).into(),
                desired_status: "RUNNING".into(),
                health: health.into(),
                containers: vec![ctr],
                ..OldTask::default()
            };
            let task: Task = same_bytes(&old);
            assert_eq!(task.last_status.as_str(), *name);
            assert_eq!(task.desired_status, TaskStatus::Running);
            assert_eq!(task.health, want);
            assert_eq!(task.containers[0].health, want);
        }
    }
    for name in StopCode::NAMES {
        let old = OldTask {
            last_status: "STOPPED".into(),
            desired_status: "STOPPED".into(),
            health: "UNKNOWN".into(),
            stop_code: Some((*name).into()),
            ..OldTask::default()
        };
        let task: Task = same_bytes(&old);
        assert_eq!(task.stop_code.map(StopCode::as_str), Some(*name));
    }
    for (service, deployment, rollout) in [
        ("ACTIVE", "PRIMARY", "IN_PROGRESS"),
        ("DRAINING", "ACTIVE", "COMPLETED"),
        ("INACTIVE", "INACTIVE", "FAILED"),
    ] {
        let d = OldDeployment {
            id: "ecs-svc/1".into(),
            status: deployment.into(),
            rollout: rollout.into(),
            ..OldDeployment::default()
        };
        let old = OldService {
            name: "web".into(),
            status: service.into(),
            deployments: vec![d],
            ..OldService::default()
        };
        let s: Service = same_bytes(&old);
        assert_eq!(s.status.as_str(), service);
        assert_eq!(s.deployments[0].status.as_str(), deployment);
        assert_eq!(s.deployments[0].rollout.as_str(), rollout);
    }
    assert_eq!(ServiceStatus::NAMES.len(), 3);
    assert_eq!(DeploymentStatus::NAMES.len(), 3);
    assert_eq!(RolloutState::NAMES.len(), 3);
}

#[test]
fn a_status_no_variant_has_is_refused_not_guessed() {
    let old = OldCluster {
        status: "PROVISIONING".into(),
        ..OldCluster::default()
    };
    let bytes = encode("old", 1, &old).unwrap();
    // postcard words every refusal alike; the record is refused (not opened as some other status).
    assert!(decode::<Cluster>("cluster", 1, &bytes).is_err());
    assert_eq!(ClusterStatus::parse("PROVISIONING"), None);
}
