//! What ECS says of a request its model refuses before any operation runs: ECS has sentences of its own for a few enums and
//! lengths, and answers the rest as the model words them.

use aws_model_ecs::tables::TABLES;
use aws_schema::json::Violation;
use aws_wire::ApiError;

use crate::errors::{client, invalid};

/// The refusal for `violation`.
pub(crate) fn refusal(violation: &Violation) -> ApiError {
    said(violation).unwrap_or_else(|| aws_wire::service::default_invalid(&TABLES, violation))
}

fn said(violation: &Violation) -> Option<ApiError> {
    match violation {
        Violation::Enum { member, .. } => {
            let m = TABLES.member(*member)?;
            let values = TABLES.enum_values(TABLES.cons(m.cons)?.enum_set);
            let message = match m.name {
                "networkMode" => {
                    return Some(client(
                        "Invalid parameter for NetworkMode. Must be one of [bridge,host,none,awsvpc]",
                    ));
                }
                "launchType" => "launch type should be one of [EC2,FARGATE,EXTERNAL]",
                "desiredStatus" => "Desired Status should be one of [RUNNING,PENDING,STOPPED]",
                "name" if values.contains(&"containerInsights") => "Invalid setting 'name'",
                _ => return None,
            };
            Some(invalid(message))
        }
        Violation::Length { member, value } => {
            let m = TABLES.member(*member)?;
            let most = TABLES.cons(m.cons)?.len_max?;
            let too_long = value
                .as_ref()
                .is_some_and(|v| v.chars().count() as u64 > most);
            (m.name == "key" && too_long).then(|| {
                invalid(format!(
                    "Tag key must have length less than or equal to {most}"
                ))
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use serde_json::json;

    use crate::Ecs;

    /// What the gateway answers a request the model refuses, or `None` for one it lets through.
    fn said(op: &str, request: &serde_json::Value) -> Option<(String, String)> {
        let dir = aws_testkit::TempDir::new("ecs-unreadable");
        let ctx = std::sync::Arc::new(doze_runtime::Ctx {
            dir: dir.path().to_path_buf(),
            idle: std::time::Duration::from_secs(300),
            tasks: doze_runtime::Tasks::new(),
            clock: std::sync::Arc::new(doze_runtime::ManualClock::at(0)),
            ext: None,
        });
        let h = aws_testkit::Harness::new(Ecs::new(ctx, std::sync::Arc::default()));
        let e = h.call(h.op(op), request).err()?;
        Some((e.code.to_string(), e.message))
    }

    #[test]
    fn ecs_words_the_refusals_it_has_words_for() {
        let cases = [
            (
                "RegisterTaskDefinition",
                json!({"family": "a", "networkMode": "mesh", "containerDefinitions": []}),
                "ClientException",
                "Invalid parameter for NetworkMode. Must be one of [bridge,host,none,awsvpc]",
            ),
            (
                "CreateService",
                json!({"serviceName": "a", "launchType": "MOON"}),
                "InvalidParameterException",
                "launch type should be one of [EC2,FARGATE,EXTERNAL]",
            ),
            (
                "ListTasks",
                json!({"desiredStatus": "MOON"}),
                "InvalidParameterException",
                "Desired Status should be one of [RUNNING,PENDING,STOPPED]",
            ),
            (
                "CreateCluster",
                json!({"settings": [{"name": "nonsense", "value": "enabled"}]}),
                "InvalidParameterException",
                "Invalid setting 'name'",
            ),
            (
                "TagResource",
                json!({"resourceArn": "a", "tags": [{"key": "k".repeat(129), "value": "x"}]}),
                "InvalidParameterException",
                "Tag key must have length less than or equal to 128",
            ),
        ];
        for (op, request, code, message) in cases {
            let got = said(op, &request);
            assert_eq!(got, Some((code.to_owned(), message.to_owned())), "{op}");
        }
    }

    #[test]
    fn an_include_ecs_does_not_know_is_no_refusal() {
        let request = json!({"clusters": ["a"], "include": ["NOPE"]});
        assert_eq!(said("DescribeClusters", &request), None);
    }
}
