//! What `RegisterTaskDefinition` checks before it keeps a revision, and the defaults ECS fills in when it describes one. The
//! sentences are from memory of AWS's answers (none is recorded yet).

use std::collections::HashSet;

use aws_wire::ApiError;
use serde_json::{Map, Value, json};

use crate::errors::client;
use crate::model::is_name;

const NETWORK_MODES: [&str; 4] = ["bridge", "host", "awsvpc", "none"];
const CONDITIONS: [&str; 4] = ["START", "COMPLETE", "SUCCESS", "HEALTHY"];

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

/// Whether the definition asks for Fargate.
fn fargate(body: &Map<String, Value>) -> bool {
    body.get("requiresCompatibilities")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|c| c.as_str() == Some("FARGATE")))
}

/// Refuses a definition ECS would refuse.
///
/// # Errors
/// `ClientException` with what is wrong.
pub(crate) fn check(body: &Map<String, Value>) -> Result<(), ApiError> {
    let containers = body
        .get("containerDefinitions")
        .and_then(Value::as_array)
        .filter(|a| !a.is_empty())
        // (memory)
        .ok_or_else(|| client("Container list cannot be empty."))?;
    let mode = body
        .get("networkMode")
        .and_then(Value::as_str)
        .unwrap_or("bridge");
    if !NETWORK_MODES.contains(&mode) {
        // (memory)
        return Err(client(format!("Network mode '{mode}' is not valid.")));
    }
    let task_memory = body
        .get("memory")
        .and_then(Value::as_str)
        .is_some_and(|m| !m.is_empty());
    if fargate(body) {
        fargate_rules(body, mode)?;
    }
    let mut names = HashSet::new();
    for c in containers {
        let name = text(c, "name");
        if !is_name(name) {
            // (memory)
            return Err(client(
                "Container name should not be null or empty, and can contain letters, numbers, hyphens and underscores.",
            ));
        }
        if !names.insert(name) {
            // (memory)
            return Err(client(format!(
                "Duplicate container name '{name}' in container definitions."
            )));
        }
        if text(c, "image").trim().is_empty() {
            // (memory)
            return Err(client("Container.image should not be null or empty."));
        }
        let own_memory = c.get("memory").is_some() || c.get("memoryReservation").is_some();
        if !task_memory && !own_memory {
            // (memory)
            return Err(client(format!(
                "Invalid setting for container '{name}'. At least one of 'memory' or 'memoryReservation' must be specified."
            )));
        }
    }
    if !containers.iter().any(essential) {
        // (memory)
        return Err(client(
            "A task definition must have at least one essential container.",
        ));
    }
    for c in containers {
        dependencies(c, &names)?;
    }
    Ok(())
}

fn fargate_rules(body: &Map<String, Value>, mode: &str) -> Result<(), ApiError> {
    if mode != "awsvpc" {
        // (memory)
        return Err(client("Fargate only supports network mode 'awsvpc'."));
    }
    if body
        .get("cpu")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        // (memory)
        return Err(client(
            "Fargate requires that 'cpu' be defined at the task level.",
        ));
    }
    if body
        .get("memory")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        // (memory)
        return Err(client(
            "Fargate requires that 'memory' be defined at the task level.",
        ));
    }
    Ok(())
}

/// A container is essential unless it says it is not.
pub(crate) fn essential(c: &Value) -> bool {
    c.get("essential").and_then(Value::as_bool).unwrap_or(true)
}

fn dependencies(c: &Value, names: &HashSet<&str>) -> Result<(), ApiError> {
    let name = text(c, "name");
    for d in c
        .get("dependsOn")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let other = text(d, "containerName");
        if !names.contains(other) || other == name {
            // (memory)
            return Err(client(format!(
                "Container '{name}' depends on '{other}', which is not a container of this task definition."
            )));
        }
        let cond = text(d, "condition");
        if !CONDITIONS.contains(&cond) {
            // (memory)
            return Err(client(format!(
                "Invalid condition '{cond}' for container '{name}'."
            )));
        }
    }
    Ok(())
}

/// The defaults ECS shows on a described definition: `networkMode` `bridge`, each container's `essential`, `cpu`, empty lists,
/// and a port mapping's `protocol` (and `hostPort` equal to `containerPort` under `awsvpc` and `host`).
pub(crate) fn fill(body: &mut Map<String, Value>) {
    let mode = body
        .get("networkMode")
        .and_then(Value::as_str)
        .unwrap_or("bridge")
        .to_owned();
    body.insert("networkMode".into(), json!(mode));
    for k in ["volumes", "placementConstraints"] {
        body.entry(k).or_insert_with(|| json!([]));
    }
    let Some(list) = body
        .get_mut("containerDefinitions")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for c in list.iter_mut().filter_map(Value::as_object_mut) {
        c.entry("cpu").or_insert_with(|| json!(0));
        c.entry("essential").or_insert_with(|| json!(true));
        for k in [
            "portMappings",
            "environment",
            "mountPoints",
            "volumesFrom",
            "systemControls",
        ] {
            c.entry(k).or_insert_with(|| json!([]));
        }
        let same_port = mode == "awsvpc" || mode == "host";
        for p in c
            .get_mut("portMappings")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
            .filter_map(Value::as_object_mut)
        {
            p.entry("protocol").or_insert_with(|| json!("tcp"));
            if same_port && let Some(port) = p.get("containerPort").cloned() {
                p.entry("hostPort").or_insert(port);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn definitions_are_checked_as_ecs_checks_them() {
        let ok = body(
            json!({"containerDefinitions": [{"name": "web", "image": "nginx", "memory": 128}]}),
        );
        assert!(check(&ok).is_ok());
        let cases = [
            (json!({"containerDefinitions": []}), "empty"),
            (
                json!({"containerDefinitions": [{"name": "web", "memory": 1}]}),
                "image",
            ),
            (
                json!({"containerDefinitions": [{"name": "web", "image": "x"}]}),
                "memoryReservation",
            ),
            (
                json!({"containerDefinitions": [{"name": "a", "image": "x", "memory": 1}, {"name": "a", "image": "x", "memory": 1}]}),
                "Duplicate",
            ),
            (
                json!({"containerDefinitions": [{"name": "a", "image": "x", "memory": 1, "essential": false}]}),
                "essential",
            ),
            (
                json!({"containerDefinitions": [{"name": "a", "image": "x", "memory": 1, "dependsOn": [{"containerName": "b", "condition": "START"}]}]}),
                "depends",
            ),
            (
                json!({"requiresCompatibilities": ["FARGATE"], "cpu": "256", "memory": "512", "containerDefinitions": [{"name": "a", "image": "x"}]}),
                "awsvpc",
            ),
            (
                json!({"requiresCompatibilities": ["FARGATE"], "networkMode": "awsvpc", "memory": "512", "containerDefinitions": [{"name": "a", "image": "x"}]}),
                "'cpu'",
            ),
        ];
        for (v, word) in cases {
            let e = check(&body(v.clone())).unwrap_err();
            assert!(e.message.contains(word), "{v}: {}", e.message);
        }
    }

    #[test]
    fn defaults_are_filled() {
        let mut b = body(
            json!({"networkMode": "awsvpc", "containerDefinitions": [{"name": "web", "image": "x", "portMappings": [{"containerPort": 80}]}]}),
        );
        fill(&mut b);
        let c = &b["containerDefinitions"][0];
        assert_eq!(c["essential"], json!(true));
        assert_eq!(
            c["portMappings"][0],
            json!({"containerPort": 80, "hostPort": 80, "protocol": "tcp"})
        );
        assert_eq!(b["volumes"], json!([]));
    }
}
