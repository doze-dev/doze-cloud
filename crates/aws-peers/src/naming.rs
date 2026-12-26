//! What a call acted on, read from its decoded input: one generic table of the input members that name a resource, shared by
//! the gateway (a call from the wire) and the bus (a call between services), so every service is named the same way without a
//! line of its own.
//!
//! Only the input's top-level members are looked at, in the order of [`MEMBERS`]: the first one present names the resource. A
//! member is matched by its model name, case aside (Step Functions writes `stateMachineArn`, Logs `logGroupName`). Nothing is
//! copied: the value is borrowed from the call's body or arena.

use std::borrow::Cow;

use aws_schema::arena::{Arena, NIL, Val};
use aws_schema::tables::Tables;

/// The input members that name what a call acts on, most specific first. `Name` is near the end: it names the thing a create makes
/// (`CreateTopic`, `CreateSecret`, SSM's `PutParameter`), and in an input that has a more specific member it is something else.
/// After it comes a rule's bus, which names where a rule lives, not the rule (`PutRule` has `Name` and `EventBusName`,
/// `PutTargets` `Rule` and `EventBusName`): it names the call only when nothing else does. (`GroupName` stays above: it is an
/// IAM group's name first, and `AttachGroupPolicy` acts on the group; a schedule given with its group is named by both.)
pub const MEMBERS: &[&str] = &[
    "QueueUrl",
    "QueueName",
    "TableName",
    "FunctionName",
    "TopicArn",
    "TargetArn",
    "SubscriptionArn",
    "StreamName",
    "StreamARN",
    "LogGroupName",
    "LogGroupIdentifier",
    "StateMachineArn",
    "ExecutionArn",
    // A worker polls for an activity by its ARN (`GetActivityTask`).
    "ActivityArn",
    "SecretId",
    "KeyId",
    // `AttachRolePolicy` and its kin name a policy and who it goes to: the call is the policy's (its page lists what attached it). A group
    // membership (`AddUserToGroup`) is the group's.
    "PolicyArn",
    "RoleName",
    "GroupName",
    "UserName",
    // IAM's delegation requests (`AcceptDelegationRequest` and its kin), so a request's page lists the calls that moved it.
    "DelegationRequestId",
    "StackName",
    "RestApiId",
    "ApiId",
    "Rule",
    "ScheduleName",
    "AlarmName",
    // CloudWatch dashboards (`PutDashboard`, `GetDashboard`) are named by their name, so a dashboard page lists the calls that touched it.
    "DashboardName",
    // SES: an identity (v2's label, v1's `Identity`), a template, a send by its sender, a configuration set, a v1 verification and
    // a suppressed address. A send names its set too: it is the sender's (an identity's page lists what it sent); a template
    // names the sender its verification mail comes from, and is still the template's.
    "EmailIdentity",
    "TemplateName",
    "FromEmailAddress",
    "ConfigurationSetName",
    "Identity",
    "EmailAddress",
    // ECR: a repository (`DescribeImages`, `PutLifecyclePolicy`), so a repository's page lists the calls that touched it.
    "RepositoryName",
    // A layer, a KMS alias (its key's id is a member of its own, `TargetKeyId`), an archive, a replay and a usage plan.
    "LayerName",
    "AliasName",
    "ArchiveName",
    "ReplayName",
    "UsagePlanId",
    "Bucket",
    "Name",
    "EventBusName",
    // ECS: a service or a task before the cluster it is in, and what `RunTask` runs before where.
    "ServiceName",
    "Service",
    "Task",
    "TaskDefinition",
    "ClusterName",
    "Cluster",
    // STS's `AssumeRole` acts on the role it names; last, because other inputs carry a role's ARN beside what they act on
    // (`CreateStack`'s `RoleARN`).
    "RoleArn",
];

/// The member of `MEMBERS` that names the resource of a call with input `root` (decoded from `body` into `arena`), and its
/// value; `None` when the input has none of them, or it is not a string. A call on an S3 bucket that names a `Key` acts on the
/// object, as the path of a call from the wire does: its member is empty and its value `bucket/key`. A schedule is `group/name`, and an
/// ECS service or task `cluster/name`, as their pages name them.
#[must_use]
pub fn resource_of<'a>(
    tables: &'static Tables,
    arena: &'a Arena,
    body: &'a str,
    root: u32,
) -> Option<(&'static str, Cow<'a, str>)> {
    if root == NIL {
        return None;
    }
    let Val::Obj(first) = arena.node(root)?.val else {
        return None;
    };
    let mut best: Option<(usize, &'static str, &'a str)> = None;
    // What a name is given beside, where the name alone is not the whole of it.
    let (mut key, mut name, mut cluster) = (None, None, None);
    let mut at = first;
    while at != NIL {
        let node = arena.node(at)?;
        let beside = match tables.member(node.member).map(|m| m.name) {
            Some("Key") => Some(&mut key),
            Some("Name") => Some(&mut name),
            Some("cluster") => Some(&mut cluster),
            _ => None,
        };
        if let Some(beside) = beside {
            *beside = arena.str_of(body, node.val).filter(|k| !k.is_empty());
        }
        if let Some(member) = tables.member(node.member)
            && let Some(rank) = MEMBERS
                .iter()
                .position(|m| m.eq_ignore_ascii_case(member.name))
            && best.is_none_or(|(r, _, _)| rank < r)
            && let Some(value) = arena.str_of(body, node.val).filter(|v| !v.is_empty())
        {
            best = Some((rank, member.name, value));
        }
        at = node.next;
    }
    match best {
        Some((_, "Bucket", bucket)) if key.is_some() => {
            let key = key.unwrap_or_default();
            Some(("", Cow::Owned(format!("{bucket}/{key}"))))
        }
        Some((_, "GroupName", group)) if name.is_some() => {
            let name = name.unwrap_or_default();
            Some(("Name", Cow::Owned(format!("{group}/{name}"))))
        }
        // An ARN, and a name written with its cluster, say the cluster themselves.
        Some((_, member @ ("service" | "serviceName" | "task"), value))
            if !value.contains('/') && tables.find_op("RunTask").is_some() =>
        {
            let cluster = cluster.map_or("default", |c| c.rsplit('/').next().unwrap_or(c));
            Some((member, Cow::Owned(format!("{cluster}/{value}"))))
        }
        Some((_, member, value)) => Some((member, Cow::Borrowed(value))),
        None => events_bus(tables, arena, body, first)
            .or_else(|| tables_of(tables, arena, body, first))
            .map(|(m, v)| (m, Cow::Borrowed(v))),
    }
}

/// What `PutEvents` acts on: it has no member of its own at the top, only `Entries`, so its first entry names it, by the bus it is
/// put on (`default` for an entry that names none). An input that has other members of `MEMBERS` never comes here.
fn events_bus<'a>(
    tables: &'static Tables,
    arena: &'a Arena,
    body: &'a str,
    first: u32,
) -> Option<(&'static str, &'a str)> {
    let mut at = first;
    while at != NIL {
        let node = arena.node(at)?;
        if tables.member(node.member)?.name == "Entries"
            && let Val::Seq(entry) = node.val
            && let Val::Obj(mut field) = arena.node(entry)?.val
        {
            let mut seen = false;
            while field != NIL {
                let f = arena.node(field)?;
                let name = tables.member(f.member)?.name;
                if name == "EventBusName"
                    && let Some(bus) = arena.str_of(body, f.val).filter(|b| !b.is_empty())
                {
                    return Some(("EventBusName", bus));
                }
                seen |= name == "DetailType";
                field = f.next;
            }
            return seen.then_some(("EventBusName", "default"));
        }
        at = node.next;
    }
    None
}

/// What a DynamoDB batch or transaction acts on: it has no `TableName` at the top, only `RequestItems` (a map keyed by table: `BatchGetItem`,
/// `BatchWriteItem`) or `TransactItems` (a list whose entries each hold a `Put`, `Update`, `Delete`, `ConditionCheck` or `Get` with its own
/// `TableName`), so its first table names it. A call that spans several tables is the first one's page's; the rest are not looked for.
fn tables_of<'a>(
    tables: &'static Tables,
    arena: &'a Arena,
    body: &'a str,
    first: u32,
) -> Option<(&'static str, &'a str)> {
    let mut at = first;
    while at != NIL {
        let node = arena.node(at)?;
        match (tables.member(node.member)?.name, node.val) {
            ("RequestItems", Val::Seq(key)) => {
                let table = arena
                    .str_of(body, arena.node(key)?.val)
                    .filter(|t| !t.is_empty())?;
                return Some(("TableName", table));
            }
            ("TransactItems", Val::Seq(entry)) => {
                let Val::Obj(kind) = arena.node(entry)?.val else {
                    return None;
                };
                let Val::Obj(mut field) = arena.node(kind)?.val else {
                    return None;
                };
                while field != NIL {
                    let f = arena.node(field)?;
                    if tables.member(f.member)?.name == "TableName" {
                        let table = arena.str_of(body, f.val).filter(|t| !t.is_empty())?;
                        return Some(("TableName", table));
                    }
                    field = f.next;
                }
                return None;
            }
            _ => at = node.next,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use aws_schema::json::decode;
    use aws_schema::patterns::Patterns;
    use aws_wire::service::Service;

    use super::*;

    fn named(op: &str, body: &str) -> Option<(&'static str, String)> {
        let dir = std::env::temp_dir().join(format!("doze-cloud-naming-{}", std::process::id()));
        let ctx = doze_runtime::Ctx {
            dir,
            idle: std::time::Duration::from_secs(60),
            tasks: doze_runtime::Tasks::new(),
            clock: std::sync::Arc::new(doze_runtime::SystemClock),
            ext: None,
        };
        let kms = aws_kms::Kms::new(std::sync::Arc::new(ctx));
        let tables = kms.tables();
        let shape = tables
            .op(tables.find_op(op).unwrap())
            .unwrap()
            .input
            .unwrap();
        let mut arena = Arena::new();
        let root = decode(tables, &Patterns::new(tables), shape, body, &mut arena).unwrap();
        resource_of(tables, &arena, body, root).map(|(m, v)| (m, v.into_owned()))
    }

    #[test]
    fn the_member_that_names_the_resource_is_found_in_any_input() {
        assert_eq!(
            named("DescribeKey", r#"{"KeyId":"alias/orders"}"#),
            Some(("KeyId", "alias/orders".to_owned()))
        );
        // An input that names nothing names nothing.
        assert_eq!(named("ListKeys", "{}"), None);
        assert_eq!(named("CreateKey", r#"{"Description":"x"}"#), None);
    }

    fn put(body: &str) -> Option<(&'static str, String)> {
        let tables = &aws_model_eventbridge::tables::TABLES;
        let shape = tables
            .op(tables.find_op("PutEvents").unwrap())
            .unwrap()
            .input
            .unwrap();
        let mut arena = Arena::new();
        let root = decode(tables, &Patterns::new(tables), shape, body, &mut arena).unwrap();
        resource_of(tables, &arena, body, root).map(|(m, v)| (m, v.into_owned()))
    }

    #[test]
    fn an_ses_call_is_its_identity_s_template_s_or_sender_s() {
        let tables = &aws_model_sesv2::tables::TABLES;
        let named = |op: &str, body: &str| {
            let shape = tables
                .op(tables.find_op(op).unwrap())
                .unwrap()
                .input
                .unwrap();
            let mut arena = Arena::new();
            let root = decode(tables, &Patterns::new(tables), shape, body, &mut arena).unwrap();
            resource_of(tables, &arena, body, root).map(|(m, v)| (m, v.into_owned()))
        };
        assert_eq!(
            named(
                "CreateEmailIdentity",
                r#"{"EmailIdentity":"market.example","ConfigurationSetName":"tx"}"#
            ),
            Some(("EmailIdentity", "market.example".to_owned()))
        );
        // A send is its sender's, not its configuration set's.
        assert_eq!(
            named(
                "SendEmail",
                r#"{"FromEmailAddress":"orders@market.example","ConfigurationSetName":"tx","Content":{}}"#
            ),
            Some(("FromEmailAddress", "orders@market.example".to_owned()))
        );
        assert_eq!(
            named("SendEmail", r#"{"ConfigurationSetName":"tx","Content":{}}"#),
            Some(("ConfigurationSetName", "tx".to_owned()))
        );
        assert_eq!(
            named("GetEmailTemplate", r#"{"TemplateName":"verify-email"}"#),
            Some(("TemplateName", "verify-email".to_owned()))
        );
    }

    #[test]
    fn events_put_on_a_bus_are_the_buss() {
        let entry = r#""Source":"a","DetailType":"b","Detail":"{}""#;
        assert_eq!(
            put(&format!(
                r#"{{"Entries":[{{"EventBusName":"market",{entry}}}]}}"#
            )),
            Some(("EventBusName", "market".to_owned()))
        );
        // An entry that names no bus is put on the default one.
        assert_eq!(
            put(&format!(r#"{{"Entries":[{{{entry}}}]}}"#)),
            Some(("EventBusName", "default".to_owned()))
        );
        assert_eq!(put(r#"{"Entries":[{"Source":"a"}]}"#), None);
    }

    #[test]
    fn an_object_is_named_by_its_bucket_and_key_as_the_path_of_a_request_is() {
        let tables = &aws_model_s3::tables::TABLES;
        let named = |op: &str, body: &str| {
            let shape = tables
                .op(tables.find_op(op).unwrap())
                .unwrap()
                .input
                .unwrap();
            let mut arena = Arena::new();
            let root = decode(tables, &Patterns::new(tables), shape, body, &mut arena).unwrap();
            resource_of(tables, &arena, body, root).map(|(m, v)| (m, v.into_owned()))
        };
        // The key joins the bucket, and the member is empty, as for an address the gateway reads (`bucket/key`).
        assert_eq!(
            named("GetObject", r#"{"Bucket":"pics","Key":"a/one.txt"}"#),
            Some(("", "pics/a/one.txt".to_owned()))
        );
        // A call that names no key acts on the bucket.
        assert_eq!(
            named("ListObjectsV2", r#"{"Bucket":"pics"}"#),
            Some(("Bucket", "pics".to_owned()))
        );
    }

    #[test]
    fn a_schedule_is_named_with_its_group_and_an_ecs_service_with_its_cluster() {
        let named = |tables: &'static Tables, op: &str, body: &str| {
            let shape = tables
                .op(tables.find_op(op).unwrap())
                .unwrap()
                .input
                .unwrap();
            let mut arena = Arena::new();
            let root = decode(tables, &Patterns::new(tables), shape, body, &mut arena).unwrap();
            resource_of(tables, &arena, body, root)
                .map(|(m, v)| (m, v.into_owned()))
                .unwrap()
        };
        let scheduler = &aws_model_scheduler::tables::TABLES;
        let ecs = &aws_model_ecs::tables::TABLES;
        let arn = "arn:aws:ecs:us-east-1:000000000000:service/market/web";
        for (tables, op, body, want) in [
            (scheduler, "GetSchedule", r#"{"Name":"bread","GroupName":"nightly"}"#.to_owned(), ("Name", "nightly/bread")),
            (scheduler, "GetSchedule", r#"{"Name":"bread"}"#.into(), ("Name", "bread")),
            (scheduler, "ListSchedules", r#"{"GroupName":"nightly"}"#.into(), ("GroupName", "nightly")),
            (ecs, "UpdateService", r#"{"cluster":"market","service":"web","taskDefinition":"web:5"}"#.into(), ("service", "market/web")),
            (ecs, "DeleteService", r#"{"cluster":"arn:aws:ecs:us-east-1:000000000000:cluster/market","service":"web"}"#.into(), ("service", "market/web")),
            (ecs, "DeleteService", r#"{"service":"web"}"#.into(), ("service", "default/web")),
            (ecs, "DeleteService", format!(r#"{{"service":"{arn}"}}"#), ("service", arn)),
            (ecs, "RunTask", r#"{"cluster":"market","taskDefinition":"web:5"}"#.into(), ("taskDefinition", "web:5")),
            (ecs, "ListTasks", r#"{"cluster":"market"}"#.into(), ("cluster", "market")),
        ] {
            assert_eq!(named(tables, op, &body), (want.0, want.1.to_owned()), "{op} {body}");
        }
    }

    fn ddb(op: &str, body: &str) -> Option<(&'static str, String)> {
        let tables = &aws_model_dynamodb::tables::TABLES;
        let shape = tables
            .op(tables.find_op(op).unwrap())
            .unwrap()
            .input
            .unwrap();
        let mut arena = Arena::new();
        let root = decode(tables, &Patterns::new(tables), shape, body, &mut arena).unwrap();
        resource_of(tables, &arena, body, root).map(|(m, v)| (m, v.into_owned()))
    }

    #[test]
    fn a_batch_or_a_transaction_is_its_first_tables() {
        let put = r#"{"PutRequest":{"Item":{"id":{"S":"a"}}}}"#;
        assert_eq!(
            ddb(
                "BatchWriteItem",
                &format!(r#"{{"RequestItems":{{"orders":[{put}],"other":[{put}]}}}}"#)
            ),
            Some(("TableName", "orders".to_owned()))
        );
        assert_eq!(
            ddb(
                "BatchGetItem",
                r#"{"RequestItems":{"orders":{"Keys":[{"id":{"S":"a"}}]}}}"#
            ),
            Some(("TableName", "orders".to_owned()))
        );
        assert_eq!(
            ddb(
                "TransactWriteItems",
                r#"{"TransactItems":[{"Put":{"TableName":"orders","Item":{"id":{"S":"a"}}}}]}"#
            ),
            Some(("TableName", "orders".to_owned()))
        );
        assert_eq!(
            ddb(
                "TransactGetItems",
                r#"{"TransactItems":[{"Get":{"TableName":"carts","Key":{"id":{"S":"a"}}}}]}"#
            ),
            Some(("TableName", "carts".to_owned()))
        );
        // A call with a table of its own at the top is still named by it,.
        assert_eq!(
            ddb(
                "GetItem",
                r#"{"TableName":"orders","Key":{"id":{"S":"a"}}}"#
            ),
            Some(("TableName", "orders".to_owned()))
        );
    }
}
