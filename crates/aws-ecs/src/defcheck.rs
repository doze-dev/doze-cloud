//! What `RegisterTaskDefinition` checks before it keeps a revision, and the defaults ECS fills in when it describes one. The
//! sentences are AWS's, from the recording (`conformance/snapshots/test_ecs.json`); those marked `(unrecorded)` are doze-cloud's
//! own, for a rule the recording does not reach.

use std::collections::HashSet;

use aws_wire::ApiError;
use serde_json::{Map, Value, json};

use crate::errors::client;
use crate::fargate;
use crate::model::is_name;

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or_default()
}

fn items(v: Option<&Value>) -> impl Iterator<Item = &Value> {
    v.and_then(Value::as_array).into_iter().flatten()
}

/// Refuses a family name ECS would refuse.
///
/// # Errors
/// `ClientException` saying whether it is the length or a character.
pub(crate) fn family(name: &str) -> Result<(), ApiError> {
    if name.chars().count() > 255 {
        return Err(client("Family should be 255 characters or less."));
    }
    if !is_name(name) {
        return Err(client("Family contains invalid characters."));
    }
    Ok(())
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
        .ok_or_else(|| client("Container list cannot be empty."))?;
    let mode = body
        .get("networkMode")
        .and_then(Value::as_str)
        .unwrap_or("bridge");
    fargate::check(body, mode)?;
    let volumes = volume_names(body)?;
    let task_memory = body
        .get("memory")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty());
    let mut names = HashSet::new();
    for c in containers {
        let name = container_name(c)?;
        if !names.insert(name) {
            return Err(client(
                "Container names must be unique within a task definition.",
            ));
        }
        if text(c, "image").trim().is_empty() {
            return Err(client("Container.image should not be null or empty."));
        }
        memory(c, name, task_memory)?;
        ports(c, name, mode)?;
        mounts(c, &volumes)?;
    }
    if !containers.iter().any(essential) {
        return Err(client(
            "Task definition doesn't have any essential container.",
        ));
    }
    for c in containers {
        dependencies(c, &names)?;
    }
    Ok(())
}

fn container_name(c: &Value) -> Result<&str, ApiError> {
    let name = text(c, "name");
    if name.is_empty() {
        return Err(client("Container.name should not be null or empty."));
    }
    if !is_name(name) {
        // (unrecorded)
        return Err(client(
            "Container.name can contain up to 255 letters, numbers, hyphens and underscores.",
        ));
    }
    Ok(name)
}

fn volume_names(body: &Map<String, Value>) -> Result<HashSet<&str>, ApiError> {
    items(body.get("volumes"))
        .map(|v| match text(v, "name") {
            "" => Err(client("volume.name should not be null or empty.")),
            name => Ok(name),
        })
        .collect()
}

fn memory(c: &Value, name: &str, task_memory: Option<&str>) -> Result<(), ApiError> {
    let limit = c.get("memory").and_then(Value::as_i64);
    let reserved = c.get("memoryReservation").and_then(Value::as_i64);
    if task_memory.is_none() && limit.is_none() && reserved.is_none() {
        return Err(client(format!(
            "Invalid setting for container '{name}'. At least one of 'memory' or 'memoryReservation' must be specified."
        )));
    }
    if let (Some(l), Some(r)) = (limit, reserved)
        && l < r
    {
        return Err(client(format!(
            "Invalid setting for container '{name}'. 'memory' must be greater than or equal to 'memoryReservation'."
        )));
    }
    if let (Some(l), Some(task)) = (limit, task_memory.and_then(fargate::memory_mib))
        && l > task
    {
        return Err(client(format!(
            "The 'memory' setting for container '{name}' is greater than for the task."
        )));
    }
    Ok(())
}

fn ports(c: &Value, name: &str, mode: &str) -> Result<(), ApiError> {
    for p in items(c.get("portMappings")) {
        let inside = p.get("containerPort").and_then(Value::as_i64);
        let outside = p.get("hostPort").and_then(Value::as_i64);
        if inside.is_some_and(|port| !(1..=65535).contains(&port)) {
            return Err(client(format!(
                "Invalid 'containerPort' setting for container '{name}'."
            )));
        }
        if outside.is_some_and(|port| !(0..=65535).contains(&port)) {
            // (unrecorded) the same sentence, for the other port.
            return Err(client(format!(
                "Invalid 'hostPort' setting for container '{name}'."
            )));
        }
        if mode == "awsvpc"
            && let (Some(i), Some(o)) = (inside, outside)
            && i != o
        {
            return Err(client(
                "When networkMode=awsvpc, the host ports and container ports in port mappings must match.",
            ));
        }
    }
    Ok(())
}

fn mounts(c: &Value, volumes: &HashSet<&str>) -> Result<(), ApiError> {
    for m in items(c.get("mountPoints")) {
        let from = text(m, "sourceVolume");
        if !volumes.contains(from) {
            return Err(client(format!("Unknown volume '{from}'.")));
        }
    }
    Ok(())
}

/// A container is essential unless it says it is not.
pub(crate) fn essential(c: &Value) -> bool {
    c.get("essential").and_then(Value::as_bool).unwrap_or(true)
}

fn dependencies(c: &Value, names: &HashSet<&str>) -> Result<(), ApiError> {
    let name = text(c, "name");
    for d in items(c.get("dependsOn")) {
        let other = text(d, "containerName");
        if !names.contains(other) {
            return Err(client(format!(
                "Cannot depend on container + '{other}' because it does not exist"
            )));
        }
        if other == name {
            // (unrecorded)
            return Err(client(format!(
                "Container '{name}' cannot depend on itself."
            )));
        }
    }
    Ok(())
}

/// The defaults ECS shows on a described definition: each container's `essential`, `cpu`, empty lists, a port mapping's
/// `protocol` (and `hostPort` equal to `containerPort` under `awsvpc` and `host`), and an empty `host` on a volume that says
/// nothing of where it is. `networkMode` is not one of them: a definition registered without it is described without it, and
/// runs as `bridge`.
pub(crate) fn fill(body: &mut Map<String, Value>) {
    let mode = body
        .get("networkMode")
        .and_then(Value::as_str)
        .unwrap_or("bridge")
        .to_owned();
    for k in ["volumes", "placementConstraints"] {
        body.entry(k).or_insert_with(|| json!([]));
    }
    for v in body
        .get_mut("volumes")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        if v.keys().all(|k| k == "name") {
            v.insert("host".into(), json!({}));
        }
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

    fn one(container: &Value) -> Map<String, Value> {
        body(json!({"containerDefinitions": [container]}))
    }

    #[test]
    fn definitions_are_refused_in_awss_words() {
        let web = json!({"name": "web", "image": "nginx", "memory": 128});
        assert!(check(&one(&web)).is_ok());
        let cases = [
            (
                json!({"containerDefinitions": []}),
                "Container list cannot be empty.",
            ),
            (
                json!({"containerDefinitions": [{"name": "web", "memory": 1}]}),
                "Container.image should not be null or empty.",
            ),
            (
                json!({"containerDefinitions": [{"image": "x", "memory": 1}]}),
                "Container.name should not be null or empty.",
            ),
            (
                json!({"containerDefinitions": [{"name": "web", "image": "x"}]}),
                "Invalid setting for container 'web'. At least one of 'memory' or 'memoryReservation' must be specified.",
            ),
            (
                json!({"containerDefinitions": [{"name": "web", "image": "x", "memory": 64, "memoryReservation": 128}]}),
                "Invalid setting for container 'web'. 'memory' must be greater than or equal to 'memoryReservation'.",
            ),
            (
                json!({"memory": "128", "containerDefinitions": [{"name": "web", "image": "x", "memory": 512}]}),
                "The 'memory' setting for container 'web' is greater than for the task.",
            ),
            (
                json!({"containerDefinitions": [{"name": "a", "image": "x", "memory": 1}, {"name": "a", "image": "x", "memory": 1}]}),
                "Container names must be unique within a task definition.",
            ),
            (
                json!({"containerDefinitions": [{"name": "a", "image": "x", "memory": 1, "essential": false}]}),
                "Task definition doesn't have any essential container.",
            ),
            (
                json!({"containerDefinitions": [{"name": "a", "image": "x", "memory": 1, "dependsOn": [{"containerName": "b", "condition": "START"}]}]}),
                "Cannot depend on container + 'b' because it does not exist",
            ),
            (
                json!({"containerDefinitions": [{"name": "web", "image": "x", "memory": 1, "portMappings": [{"containerPort": 70000}]}]}),
                "Invalid 'containerPort' setting for container 'web'.",
            ),
            (
                json!({"networkMode": "awsvpc", "containerDefinitions": [{"name": "web", "image": "x", "memory": 1, "portMappings": [{"containerPort": 80, "hostPort": 8080}]}]}),
                "When networkMode=awsvpc, the host ports and container ports in port mappings must match.",
            ),
            (
                json!({"volumes": [{"host": {"sourcePath": "/tmp"}}], "containerDefinitions": [web]}),
                "volume.name should not be null or empty.",
            ),
            (
                json!({"containerDefinitions": [{"name": "web", "image": "x", "memory": 1, "mountPoints": [{"sourceVolume": "ghost", "containerPath": "/x"}]}]}),
                "Unknown volume 'ghost'.",
            ),
        ];
        for (v, message) in cases {
            let e = check(&body(v.clone())).unwrap_err();
            assert_eq!(e.message, message, "{v}");
        }
    }

    #[test]
    fn what_a_local_definition_usually_says_is_accepted() {
        let ok = body(json!({
            "volumes": [{"name": "data"}],
            "containerDefinitions": [
                {"name": "init", "image": "x", "memoryReservation": 32, "essential": false},
                {"name": "web", "image": "x", "memory": 64, "memoryReservation": 64,
                 "portMappings": [{"containerPort": 80, "hostPort": 8080}, {"containerPortRange": "9000-9010"}],
                 "mountPoints": [{"sourceVolume": "data", "containerPath": "/data"}],
                 "dependsOn": [{"containerName": "init", "condition": "SUCCESS"}]},
            ],
        }));
        assert!(check(&ok).is_ok());
    }

    #[test]
    fn a_family_is_refused_for_its_length_or_its_characters() {
        assert!(family("orders-api_2").is_ok());
        assert_eq!(
            family("orders api").unwrap_err().message,
            "Family contains invalid characters."
        );
        assert_eq!(
            family(&"x".repeat(256)).unwrap_err().message,
            "Family should be 255 characters or less."
        );
    }

    #[test]
    fn defaults_are_filled() {
        let mut b = body(
            json!({"networkMode": "awsvpc", "volumes": [{"name": "scratch"}, {"name": "efs", "efsVolumeConfiguration": {"fileSystemId": "fs-1"}}],
                "containerDefinitions": [{"name": "web", "image": "x", "portMappings": [{"containerPort": 80}]}]}),
        );
        fill(&mut b);
        let c = &b["containerDefinitions"][0];
        assert_eq!(c["essential"], json!(true));
        assert_eq!(
            c["portMappings"][0],
            json!({"containerPort": 80, "hostPort": 80, "protocol": "tcp"})
        );
        assert_eq!(b["volumes"][0], json!({"name": "scratch", "host": {}}));
        assert!(b["volumes"][1].get("host").is_none());

        let mut plain = one(&json!({"name": "web", "image": "x"}));
        fill(&mut plain);
        assert!(plain.get("networkMode").is_none());
        assert_eq!(plain["volumes"], json!([]));
    }
}
