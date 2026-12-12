//! What a request asks to do, for the authorizer: the IAM action (`ecs:RunTask`) and the resource it acts on, as the ECS
//! service authorization reference names them: the cluster for cluster calls, the task definition for a describe or
//! deregister, the ARN for tags, `*` for registering and listing.

use aws_model_ecs::Operation;
use aws_model_ecs::tables::TABLES;
use aws_peers::Need;
use aws_peers::input::In;
use aws_wire::service::Call;

use crate::clusters::name_of;
use crate::core::Core;
use crate::model::{arn_parts, cluster_arn};

impl Core {
    /// Every thing `call` asks to do.
    pub(crate) fn needs(&self, call: &Call) -> Vec<Need> {
        let Some(op) = Operation::from_index(call.op) else {
            return Vec::new();
        };
        let body = In::of(&TABLES, call);
        let text = |m: &str| {
            body.get(m)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned()
        };
        let (region, account) = (&call.caller.region, &call.caller.account_id);
        let cluster = |m: &str| {
            let given = text(m);
            let name = if given.is_empty() {
                "default".to_owned()
            } else {
                name_of(&given)
            };
            cluster_arn(region, account, &name)
        };
        use Operation as O;
        let resource = match op {
            O::TagResource | O::UntagResource | O::ListTagsForResource => text("resourceArn"),
            O::CreateCluster => cluster("clusterName"),
            O::DeleteCluster
            | O::UpdateCluster
            | O::UpdateClusterSettings
            | O::PutClusterCapacityProviders => cluster("cluster"),
            O::DescribeTaskDefinition | O::DeregisterTaskDefinition | O::RunTask | O::StartTask => {
                let t = text("taskDefinition");
                if arn_parts(&t).is_some() {
                    t
                } else {
                    format!("arn:aws:ecs:{region}:{account}:task-definition/{t}")
                }
            }
            _ => "*".to_owned(),
        };
        vec![Need::new(format!("ecs:{op:?}"), resource)]
    }
}
