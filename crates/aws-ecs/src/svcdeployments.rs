//! `ListServiceDeployments` and `DescribeServiceDeployments`: a service's deployments read as resources of their own, under the
//! number each already has.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::answer::secs;
use crate::core::Core;
use crate::errors::invalid;
use crate::model::{arn_parts, cluster_arn};
use crate::rollout_state::RolloutState;
use crate::services::not_found;
use crate::svcmodel::{Deployment, Service, service_arn, service_key};
use crate::svcview::revision_arn;

fn status(d: &Deployment) -> &'static str {
    match d.rollout {
        RolloutState::InProgress => "IN_PROGRESS",
        RolloutState::Completed => "SUCCESSFUL",
        RolloutState::Failed => "STOPPED",
    }
}

fn number(d: &Deployment) -> &str {
    d.id.rsplit('/').next().unwrap_or(&d.id)
}

fn arn(region: &str, s: &Service, d: &Deployment) -> String {
    format!(
        "arn:aws:ecs:{region}:{}:service-deployment/{}/{}/{}",
        s.account,
        s.cluster,
        s.name,
        number(d)
    )
}

impl Core {
    pub(crate) fn list_service_deployments(&self, r: &In<'_>) -> Result<Value, ApiError> {
        self.cluster(r)?;
        let (_, s) = self.service_of(r, r.s("service")).ok_or_else(not_found)?;
        let wanted = r.strings("status");
        let region = r.region();
        let found: Vec<Value> = s
            .deployments
            .iter()
            .filter(|d| wanted.is_empty() || wanted.iter().any(|w| w == status(d)))
            .map(|d| {
                json!({
                    "serviceDeploymentArn": arn(region, s, d),
                    "serviceArn": service_arn(region, &s.account, &s.cluster, &s.name),
                    "clusterArn": cluster_arn(region, &s.account, &s.cluster),
                    "targetServiceRevisionArn": revision_arn(region, s, d),
                    "status": status(d),
                    "createdAt": secs(d.created_ms),
                    "startedAt": secs(d.created_ms),
                })
            })
            .collect();
        Ok(json!({"serviceDeployments": found}))
    }

    pub(crate) fn describe_service_deployments(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let (mut found, mut failures) = (Vec::new(), Vec::new());
        for asked in r.strings("serviceDeploymentArns") {
            let (cluster, name, id) =
                named(&asked).ok_or_else(|| invalid("The ServiceDeployment ARN is invalid."))?;
            let region = r.region();
            let held = self
                .services
                .get(&service_key(r.account(), &cluster, &name))
                .and_then(|s| Some((s, s.deployments.iter().find(|d| number(d) == id)?)));
            match held {
                Some((s, d)) => found.push(json!({
                    "serviceDeploymentArn": asked,
                    "serviceArn": service_arn(region, &s.account, &s.cluster, &s.name),
                    "clusterArn": cluster_arn(region, &s.account, &s.cluster),
                    "targetServiceRevision": {"arn": revision_arn(region, s, d)},
                    "status": status(d),
                    "statusReason": d.rollout_reason,
                    "createdAt": secs(d.created_ms),
                    "startedAt": secs(d.created_ms),
                    "updatedAt": secs(d.updated_ms),
                })),
                None => failures.push(json!({"arn": asked, "reason": "MISSING"})),
            }
        }
        Ok(json!({"serviceDeployments": found, "failures": failures}))
    }
}

/// The cluster, service and number a service deployment's ARN names.
fn named(text: &str) -> Option<(String, String, String)> {
    let (_, _, kind, rest) = arn_parts(text)?;
    let mut parts = rest.split('/');
    let (cluster, service, id) = (parts.next()?, parts.next()?, parts.next()?);
    let numbered = id.len() == 19 && id.bytes().all(|b| b.is_ascii_digit());
    (kind == "service-deployment" && numbered && parts.next().is_none())
        .then(|| (cluster.to_owned(), service.to_owned(), id.to_owned()))
}
