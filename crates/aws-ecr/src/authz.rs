//! What a request asks to do, for the authorizer: the IAM action (`ecr:CreateRepository`) and the repository's ARN, or `*` for
//! `GetAuthorizationToken` and the registry's settings. The repository policy is stored, not handed to IAM.

use aws_model_ecr::Operation;
use aws_model_ecr::tables::TABLES;
use aws_peers::Need;
use aws_wire::input::In;
use aws_wire::service::Call;

use crate::core::Core;
use crate::model::repo_arn;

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
        let action = format!("ecr:{op:?}");
        let account = Some(text("registryId"))
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| call.caller.account_id.clone());
        let resource = match op {
            Operation::GetAuthorizationToken => "*".to_owned(),
            registry_wide if crate::settings::serves(registry_wide) => "*".to_owned(),
            Operation::TagResource | Operation::UntagResource | Operation::ListTagsForResource => {
                text("resourceArn")
            }
            Operation::DescribeRepositories => {
                format!("arn:aws:ecr:{}:{account}:repository/*", call.caller.region)
            }
            _ => repo_arn(&call.caller.region, &account, &text("repositoryName")),
        };
        vec![Need::new(&action, resource)]
    }
}
