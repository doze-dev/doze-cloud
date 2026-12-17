//! A service as ECS describes it: what it was given, the defaults ECS shows for what it was not, its deployments and the
//! revisions they run.

use serde_json::{Map, Value, json};

use crate::answer::secs;
use crate::core::Core;
use crate::deployment_status::DeploymentStatus;
use crate::model::{cluster_arn, def_arn};
use crate::service_status::ServiceStatus;
use crate::svcmodel::{Deployment, Service, service_arn};
use crate::tags::tags_json;

impl Core {
    /// A service as `DescribeServices` shows it.
    pub(crate) fn service_view(&self, region: &str, s: &Service, tags: bool) -> Value {
        let mut out: Map<String, Value> = serde_json::from_str(&s.body).unwrap_or_default();
        out.insert(
            "serviceArn".into(),
            json!(service_arn(region, &s.account, &s.cluster, &s.name)),
        );
        out.insert("serviceName".into(), json!(s.name));
        out.insert(
            "clusterArn".into(),
            json!(cluster_arn(region, &s.account, &s.cluster)),
        );
        out.insert("status".into(), json!(s.status));
        out.insert("desiredCount".into(), json!(s.desired));
        let (running, pending) = self.service_counts(s, None);
        out.insert("runningCount".into(), json!(running));
        out.insert("pendingCount".into(), json!(pending));
        out.insert("launchType".into(), json!(s.launch_type));
        out.insert("createdAt".into(), secs(s.created_ms));
        out.insert(
            "createdBy".into(),
            json!(format!("arn:aws:iam::{}:root", s.account)),
        );
        if let Some(p) = s.primary() {
            out.insert(
                "taskDefinition".into(),
                json!(def_arn(region, &s.account, &p.family, p.revision)),
            );
        }
        let live: Vec<&Deployment> = s
            .deployments
            .iter()
            .filter(|d| d.status != DeploymentStatus::Inactive)
            .collect();
        let deployments: Vec<Value> = live
            .iter()
            .map(|d| self.deployment_view(region, s, d))
            .collect();
        out.insert("deployments".into(), Value::Array(deployments));
        let events: Vec<Value> = s
            .events
            .iter()
            .map(|(id, at, message)| json!({"id": id, "createdAt": secs(*at), "message": message}))
            .collect();
        out.insert("events".into(), Value::Array(events));
        defaults(&mut out);
        let active = s.status == ServiceStatus::Active;
        let given = out.remove("deploymentConfiguration");
        out.insert(
            "deploymentConfiguration".into(),
            configuration(given, active),
        );
        if active && !live.is_empty() {
            let revisions: Vec<Value> = live
                .iter()
                .map(|d| self.revision_view(region, s, d))
                .collect();
            out.insert("currentServiceRevisions".into(), Value::Array(revisions));
        }
        if crate::tasksets::external(&out) {
            out.insert("taskSets".into(), self.task_sets_of(region, s));
        }
        if tags {
            out.insert("tags".into(), tags_json(&s.tags));
        }
        Value::Object(out)
    }

    fn deployment_view(&self, region: &str, s: &Service, d: &Deployment) -> Value {
        let (running, pending) = self.service_counts(s, Some(&d.id));
        json!({
            "id": d.id, "status": d.status,
            "taskDefinition": def_arn(region, &s.account, &d.family, d.revision),
            "desiredCount": d.desired, "runningCount": running, "pendingCount": pending, "failedTasks": 0,
            "createdAt": secs(d.created_ms), "updatedAt": secs(d.updated_ms), "launchType": s.launch_type,
            "rolloutState": d.rollout, "rolloutStateReason": d.rollout_reason,
        })
    }

    fn revision_view(&self, region: &str, s: &Service, d: &Deployment) -> Value {
        let (running, pending) = self.service_counts(s, Some(&d.id));
        json!({
            "arn": revision_arn(region, s, d),
            "requestedTaskCount": d.desired, "runningTaskCount": running, "pendingTaskCount": pending,
        })
    }
}

/// The ARN of the service revision a deployment runs, which shares the deployment's number.
pub(crate) fn revision_arn(region: &str, s: &Service, d: &Deployment) -> String {
    let number = d.id.rsplit('/').next().unwrap_or(&d.id);
    format!(
        "arn:aws:ecs:{region}:{}:service-revision/{}/{}/{number}",
        s.account, s.cluster, s.name
    )
}

/// What ECS shows for the members a service was not given.
fn defaults(out: &mut Map<String, Value>) {
    let shown = [
        ("availabilityZoneRebalancing", json!("ENABLED")),
        ("deploymentController", json!({"type": "ECS"})),
        ("enableECSManagedTags", json!(false)),
        ("enableExecuteCommand", json!(false)),
        ("healthCheckGracePeriodSeconds", json!(0)),
        ("loadBalancers", json!([])),
        ("placementConstraints", json!([])),
        ("placementStrategy", json!([])),
        ("propagateTags", json!("NONE")),
        ("resourceManagementType", json!("CUSTOMER")),
        ("schedulingStrategy", json!("REPLICA")),
        ("serviceRegistries", json!([])),
    ];
    for (member, value) in shown {
        out.entry(member).or_insert(value);
    }
}

/// A service's `deploymentConfiguration`: what it was given over ECS's defaults. A service being deleted shows the shorter form.
fn configuration(given: Option<Value>, active: bool) -> Value {
    let mut out = json!({
        "maximumPercent": 200,
        "minimumHealthyPercent": 100,
        "strategy": "ROLLING",
        "deploymentCircuitBreaker": {"enable": false, "rollback": false},
    });
    if active {
        out = json!({
            "bakeTimeInMinutes": 0,
            "maximumPercent": 200,
            "minimumHealthyPercent": 100,
            "strategy": "ROLLING",
            "deploymentCircuitBreaker": {
                "enable": false, "rollback": false, "resetOnHealthyTask": true,
                "thresholdConfiguration": {"type": "BOUNDED_PERCENT", "value": 50},
            },
        });
    }
    if let Some(Value::Object(given)) = given {
        overlay(&mut out, given);
    }
    out
}

fn overlay(under: &mut Value, over: Map<String, Value>) {
    let Some(map) = under.as_object_mut() else {
        return;
    };
    for (k, v) in over {
        match (map.get_mut(&k), v) {
            (Some(slot @ Value::Object(_)), Value::Object(inner)) => overlay(slot, inner),
            (_, v) => {
                map.insert(k, v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configuration_is_what_was_given_over_the_defaults() {
        let given = json!({"maximumPercent": 150, "deploymentCircuitBreaker": {"enable": true, "rollback": true}});
        let out = configuration(Some(given.clone()), true);
        assert_eq!(out["maximumPercent"], 150);
        assert_eq!(out["minimumHealthyPercent"], 100);
        assert_eq!(out["deploymentCircuitBreaker"]["enable"], true);
        assert_eq!(out["deploymentCircuitBreaker"]["resetOnHealthyTask"], true);
        let draining = configuration(Some(given), false);
        assert!(draining.get("bakeTimeInMinutes").is_none());
        assert_eq!(
            draining["deploymentCircuitBreaker"],
            json!({"enable": true, "rollback": true})
        );
    }
}
