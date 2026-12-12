//! What a task asks of the other services before it starts, over the peer bus, as ECS (the service acting) for the caller that
//! ran it: its secrets (SSM parameters, Secrets Manager secrets and JSON keys of them), the credentials of its task role, and the
//! log groups its `awslogs` containers write to.

use std::collections::BTreeMap;

use aws_peers::{Mode, Peers};
use aws_wire::service::Caller;
use serde_json::{Value, json};

/// The caller ECS acts for, in `region` when given.
pub(crate) fn acting(caller: &Caller, region: Option<&str>) -> Caller {
    Caller {
        service: Some("ecs".to_owned()),
        region: region.map_or_else(|| caller.region.clone(), str::to_owned),
        ..caller.clone()
    }
}

/// The value of each secret of a container (`[{"name", "valueFrom"}]`), by its variable's name.
///
/// # Errors
/// What could not be read, as ECS's `ResourceInitializationError` says it.
pub(crate) async fn secrets(
    peers: Option<&Peers>,
    caller: &Caller,
    list: &[Value],
) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for s in list {
        let name = s.get("name").and_then(Value::as_str).unwrap_or_default();
        let from = s
            .get("valueFrom")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(peers) = peers else {
            return Err(format!(
                "unable to retrieve secret {from}: no service answers here"
            ));
        };
        let value = if from.contains(":secretsmanager:") {
            secret(peers, caller, from).await?
        } else {
            parameter(peers, caller, from).await?
        };
        out.push((name.to_owned(), value));
    }
    Ok(out)
}

fn region_of(arn: &str) -> Option<&str> {
    arn.strip_prefix("arn:")
        .and_then(|r| r.split(':').nth(2))
        .filter(|r| !r.is_empty())
}

/// An SSM parameter by name or ARN (`arn:aws:ssm:<region>:<account>:parameter/app/db` is `/app/db`; `parameter/db` is `db`).
async fn parameter(peers: &Peers, caller: &Caller, from: &str) -> Result<String, String> {
    let name = match from.split_once(":parameter/") {
        Some((_, tail)) if tail.contains('/') => format!("/{tail}"),
        Some((_, tail)) => tail.to_owned(),
        None => from.to_owned(),
    };
    let got = peers
        .call(
            "ecs",
            &acting(caller, region_of(from)),
            "ssm",
            "GetParameter",
            &json!({"Name": name, "WithDecryption": true}),
        )
        .await
        .map_err(|e| {
            format!(
                "unable to retrieve secret from ssm: {}: {}",
                e.code, e.message
            )
        })?;
    Ok(got
        .pointer("/Parameter/Value")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned())
}

/// A Secrets Manager secret: `<arn>[:<json-key>[:<version-stage>[:<version-id>]]]`.
async fn secret(peers: &Peers, caller: &Caller, from: &str) -> Result<String, String> {
    let parts: Vec<&str> = from.split(':').collect();
    let arn = parts
        .get(..7)
        .map_or_else(|| from.to_owned(), |p| p.join(":"));
    let extra = |i: usize| parts.get(i).copied().filter(|s| !s.is_empty());
    let mut ask = json!({"SecretId": arn});
    if let (Some(stage), Some(o)) = (extra(8), ask.as_object_mut()) {
        o.insert("VersionStage".into(), json!(stage));
    }
    if let (Some(id), Some(o)) = (extra(9), ask.as_object_mut()) {
        o.insert("VersionId".into(), json!(id));
    }
    let got = peers
        .call(
            "ecs",
            &acting(caller, region_of(from)),
            "secretsmanager",
            "GetSecretValue",
            &ask,
        )
        .await
        .map_err(|e| {
            format!(
                "unable to retrieve secret from asm: {}: {}",
                e.code, e.message
            )
        })?;
    let text = got
        .get("SecretString")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let Some(key) = extra(7) else { return Ok(text) };
    let doc: Value = serde_json::from_str(&text)
        .map_err(|_| format!("the secret {arn} is not JSON, so it has no key {key}"))?;
    match doc.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(other) => Ok(other.to_string()),
        None => Err(format!(
            "retrieved secret from Secrets Manager did not contain json key {key}"
        )),
    }
}

/// Credentials for the task role: an STS session of 12 hours, made with `AssumeRole` as ECS; the local test identity when there
/// is no role, IAM is off, or the role cannot be assumed.
pub(crate) async fn credentials(
    peers: Option<&Peers>,
    caller: &Caller,
    role: Option<&str>,
    task: &str,
) -> (String, String, String) {
    let test = ("test".to_owned(), "test".to_owned(), String::new());
    let (Some(peers), Some(role)) = (peers.filter(|p| p.mode() != Mode::Off), role) else {
        return test;
    };
    let ask = json!({"RoleArn": role, "RoleSessionName": task.chars().take(64).collect::<String>(), "DurationSeconds": 43_200});
    match peers
        .call("ecs", &acting(caller, None), "sts", "AssumeRole", &ask)
        .await
    {
        Ok(got) => {
            let t = |k: &str| {
                got.pointer(&format!("/Credentials/{k}"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            };
            (t("AccessKeyId"), t("SecretAccessKey"), t("SessionToken"))
        }
        Err(e) => {
            tracing::warn!(
                "ecs: could not assume {role} for task {task}: {}",
                e.message
            );
            test
        }
    }
}

/// Makes sure an `awslogs` container's group is there: made when `awslogs-create-group` is `true`, refused otherwise, as ECS's
/// log driver refuses.
///
/// # Errors
/// The group does not exist and is not to be made, or Logs refused.
pub(crate) async fn log_group(
    peers: Option<&Peers>,
    caller: &Caller,
    options: &BTreeMap<String, String>,
) -> Result<(), String> {
    let Some(peers) = peers else { return Ok(()) };
    let group = options.get("awslogs-group").cloned().unwrap_or_default();
    if group.is_empty() {
        return Err(
            "failed to validate logger args: must specify a value for log opt 'awslogs-group'"
                .to_owned(),
        );
    }
    let who = acting(caller, options.get("awslogs-region").map(String::as_str));
    let found = peers
        .call(
            "ecs",
            &who,
            "logs",
            "DescribeLogGroups",
            &json!({"logGroupNamePrefix": group}),
        )
        .await
        .map_err(|e| format!("failed to validate logger args: {}", e.message))?;
    let there = found
        .get("logGroups")
        .and_then(Value::as_array)
        .is_some_and(|a| {
            a.iter()
                .any(|g| g.get("logGroupName").and_then(Value::as_str) == Some(group.as_str()))
        });
    if there {
        return Ok(());
    }
    if options.get("awslogs-create-group").map(String::as_str) != Some("true") {
        // (memory)
        return Err(format!(
            "failed to validate logger args: create stream has been retried 1 times: failed to create Cloudwatch log stream: ResourceNotFoundException: The specified log group does not exist. ({group}; set awslogs-create-group to true, or create it)"
        ));
    }
    match peers
        .call(
            "ecs",
            &who,
            "logs",
            "CreateLogGroup",
            &json!({"logGroupName": group}),
        )
        .await
    {
        Err(e) if !e.code.contains("AlreadyExists") => {
            Err(format!("failed to create log group {group}: {}", e.message))
        }
        _ => Ok(()),
    }
}
