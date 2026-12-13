//! The types doze-cloud makes ([`MAPPED`], and the ones CloudFormation makes itself), and the mapped type a misspelt one probably
//! is (`near_miss`). The tests hold the list against the dispatch in `mod.rs` and the handlers that serve each type.

/// The mapped types of the served families.
const MAPPED: &[&str] = &[
    "AWS::SQS::Queue",
    "AWS::SQS::QueuePolicy",
    "AWS::SQS::QueueInlinePolicy",
    "AWS::SNS::Topic",
    "AWS::SNS::Subscription",
    "AWS::SNS::TopicPolicy",
    "AWS::SNS::TopicInlinePolicy",
    "AWS::SSM::Parameter",
    "AWS::SSM::Document",
    "AWS::S3::Bucket",
    "AWS::S3::BucketPolicy",
    "AWS::DynamoDB::Table",
    "AWS::DynamoDB::GlobalTable",
    "AWS::IAM::Role",
    "AWS::IAM::User",
    "AWS::IAM::Group",
    "AWS::IAM::Policy",
    "AWS::IAM::RolePolicy",
    "AWS::IAM::UserPolicy",
    "AWS::IAM::GroupPolicy",
    "AWS::IAM::ManagedPolicy",
    "AWS::IAM::AccessKey",
    "AWS::IAM::UserToGroupAddition",
    "AWS::IAM::InstanceProfile",
    "AWS::IAM::ServiceLinkedRole",
    "AWS::IAM::OIDCProvider",
    "AWS::IAM::SAMLProvider",
    "AWS::Logs::LogGroup",
    "AWS::Logs::LogStream",
    "AWS::Logs::MetricFilter",
    "AWS::Logs::SubscriptionFilter",
    "AWS::Logs::ResourcePolicy",
    "AWS::Logs::QueryDefinition",
    "AWS::Lambda::Function",
    "AWS::Lambda::Permission",
    "AWS::Lambda::Version",
    "AWS::Lambda::Alias",
    "AWS::Lambda::EventSourceMapping",
    "AWS::Lambda::Url",
    "AWS::Lambda::LayerVersion",
    "AWS::Lambda::LayerVersionPermission",
    "AWS::Lambda::EventInvokeConfig",
    "AWS::Kinesis::Stream",
    "AWS::Kinesis::StreamConsumer",
    "AWS::KMS::Key",
    "AWS::KMS::Alias",
    "AWS::SecretsManager::Secret",
    "AWS::SecretsManager::ResourcePolicy",
    "AWS::Events::Rule",
    "AWS::Events::EventBus",
    "AWS::Events::EventBusPolicy",
    "AWS::Events::Archive",
    "AWS::Events::Connection",
    "AWS::Events::ApiDestination",
    "AWS::Scheduler::Schedule",
    "AWS::Scheduler::ScheduleGroup",
    "AWS::CloudWatch::Alarm",
    "AWS::CloudWatch::CompositeAlarm",
    "AWS::CloudWatch::Dashboard",
    "AWS::CloudFormation::Stack",
    "AWS::CloudFormation::CustomResource",
    "AWS::StepFunctions::StateMachine",
    "AWS::StepFunctions::Activity",
    "AWS::StepFunctions::StateMachineVersion",
    "AWS::StepFunctions::StateMachineAlias",
    "AWS::ApiGateway::RestApi",
    "AWS::ApiGateway::Resource",
    "AWS::ApiGateway::Method",
    "AWS::ApiGateway::Deployment",
    "AWS::ApiGateway::Stage",
    "AWS::ApiGateway::Authorizer",
    "AWS::ApiGateway::ApiKey",
    "AWS::ApiGateway::UsagePlan",
    "AWS::ApiGateway::UsagePlanKey",
    "AWS::ApiGateway::Model",
    "AWS::ApiGateway::RequestValidator",
    "AWS::ApiGateway::GatewayResponse",
    "AWS::ApiGatewayV2::Api",
    "AWS::ApiGatewayV2::Route",
    "AWS::ApiGatewayV2::Integration",
    "AWS::ApiGatewayV2::Stage",
    "AWS::ApiGatewayV2::Deployment",
    "AWS::ApiGatewayV2::Authorizer",
    "AWS::ApiGatewayV2::RouteResponse",
    "AWS::ApiGatewayV2::IntegrationResponse",
];

/// Types CloudFormation itself makes: nothing to call.
pub(crate) fn natively_made(ty: &str) -> bool {
    matches!(
        ty,
        "AWS::CDK::Metadata"
            | "AWS::CloudFormation::WaitConditionHandle"
            | "AWS::CloudFormation::WaitCondition"
    )
}

/// The mapped type `ty` is probably a misspelling of: the same family (or a family one letter away) and a type name one letter away
/// (two for a name of five letters or more), or the same but for case. `None` for a type that is not near one.
pub(crate) fn near_miss(ty: &str) -> Option<&'static str> {
    let (family, name) = split(ty)?;
    MAPPED.iter().copied().find(|m| {
        let Some((mf, mn)) = split(m) else {
            return false;
        };
        let family_near = family == mf || (mf.len() > 2 && distance(family, mf) <= 1);
        let name_near = name.eq_ignore_ascii_case(mn)
            || distance(name, mn) <= if mn.len() >= 5 { 2 } else { 1 };
        family_near && name_near && ty != *m
    })
}

/// The family and the type name of `AWS::<family>::<name>`.
fn split(ty: &str) -> Option<(&str, &str)> {
    let rest = ty.strip_prefix("AWS::")?;
    rest.split_once("::")
}

/// The edit distance between two names (letters inserted, removed or changed).
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row.first().copied().unwrap_or(0);
        if let Some(first) = row.first_mut() {
            *first = i + 1;
        }
        for (j, cb) in b.iter().enumerate() {
            let above = row.get(j + 1).copied().unwrap_or(usize::MAX);
            let left = row.get(j).copied().unwrap_or(usize::MAX);
            let cost = prev + usize::from(ca != *cb);
            prev = above;
            if let Some(cell) = row.get_mut(j + 1) {
                *cell = cost.min(above + 1).min(left + 1);
            }
        }
    }
    row.last().copied().unwrap_or(0)
}

/// Whether `ty` is a mapped type.
pub(crate) fn mapped(ty: &str) -> bool {
    MAPPED.contains(&ty) || natively_made(ty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::res::family;

    /// The handlers' sources: every mapped type is named in the one that serves it.
    const HANDLERS: &[&str] = &[
        include_str!("apigw.rs"),
        include_str!("apigwv2.rs"),
        include_str!("cloudwatch.rs"),
        include_str!("ddb.rs"),
        include_str!("events.rs"),
        include_str!("iam.rs"),
        include_str!("kinesis.rs"),
        include_str!("kms.rs"),
        include_str!("lambda.rs"),
        include_str!("logs.rs"),
        include_str!("cloudformation_types.rs"),
        include_str!("s3.rs"),
        include_str!("s3_config.rs"),
        include_str!("scheduler.rs"),
        include_str!("secrets.rs"),
        include_str!("sfn.rs"),
        include_str!("sns.rs"),
        include_str!("sqs.rs"),
        include_str!("ssm.rs"),
        include_str!("ssm_doc.rs"),
        include_str!("../custom.rs"),
    ];

    /// The families `create` in `mod.rs` sends to a handler of their own (`"SQS" => Box::pin(sqs::create(...`).
    fn dispatched() -> Vec<&'static str> {
        let src = include_str!("mod.rs");
        let start = src.find("pub(crate) async fn create(").unwrap();
        let body = &src[start..];
        let body = &body[..body.find("\n}\n").unwrap()];
        body.lines()
            .filter_map(|l| l.trim().strip_prefix('"')?.split_once('"'))
            .map(|(family, _)| family)
            .collect()
    }

    /// Whether a handler's source names `ty`: as a string (`"AWS::SQS::Queue"` or a match arm's `::Queue"`), or in
    /// its header, which says which types the file serves (ddb.rs takes every DynamoDB type but GlobalTable as a table).
    fn names(src: &str, ty: &str) -> bool {
        let short = ty.rsplit("::").next().unwrap();
        src.contains(&format!("\"{ty}\""))
            || src.contains(&format!("::{short}\""))
            || src
                .lines()
                .take_while(|l| l.starts_with("//!"))
                .any(|l| l.contains(&format!("`{ty}`")))
    }

    #[test]
    fn every_mapped_type_is_dispatched_and_named_by_a_handler() {
        let families = dispatched();
        assert!(families.len() > 10, "{families:?}");
        for ty in MAPPED {
            let family = family(ty);
            assert!(
                families.contains(&family) || family == "CloudFormation",
                "{ty}: its family is not in the dispatch"
            );
            assert!(
                HANDLERS.iter().any(|h| names(h, ty)),
                "{ty}: no handler names it"
            );
        }
        for f in families {
            assert!(
                MAPPED.iter().any(|t| family(t) == f),
                "{f} is dispatched but none of its types is mapped"
            );
        }
    }

    #[test]
    fn a_misspelt_type_names_the_type_it_probably_is() {
        assert_eq!(near_miss("AWS::SQS::Queu"), Some("AWS::SQS::Queue"));
        assert_eq!(near_miss("AWS::SQS::queue"), Some("AWS::SQS::Queue"));
        assert_eq!(near_miss("AWS::SQS::Queue"), None);
        assert!(mapped("AWS::CDK::Metadata"));
        assert!(!mapped("AWS::EC2::Instance"));
    }
}
