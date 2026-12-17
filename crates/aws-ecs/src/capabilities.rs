//! What ECS reads off a task definition when it describes it: where the definition could run (`compatibilities`) and what a
//! container instance must be able to do to run it (`requiresAttributes`). Neither is stored: both follow from the definition.

use serde_json::{Map, Value, json};

use crate::fargate;

/// Where a definition could run. Without `awsvpc` that is a registered machine or an EC2 instance. With it, EC2 and managed
/// instances, and Fargate when the definition asks for it (ECS lists Fargate last when it was the only thing asked for).
pub(crate) fn compatibilities(body: &Map<String, Value>) -> Vec<&'static str> {
    if body.get("networkMode").and_then(Value::as_str) != Some("awsvpc") {
        return vec!["EXTERNAL", "EC2"];
    }
    if !fargate::asked(body) {
        return vec!["EC2", "MANAGED_INSTANCES"];
    }
    let asked = body
        .get("requiresCompatibilities")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    if asked == 1 {
        vec!["EC2", "MANAGED_INSTANCES", "FARGATE"]
    } else {
        vec!["EC2", "FARGATE", "MANAGED_INSTANCES"]
    }
}

const DOCKER: &str = "com.amazonaws.ecs.capability.docker-remote-api.";

/// What a container instance must have for this definition, in the order ECS lists it; empty when it needs nothing special.
pub(crate) fn requires_attributes(body: &Map<String, Value>) -> Vec<Value> {
    let containers: Vec<&Value> = body
        .get("containerDefinitions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let any = |member: &str| containers.iter().any(|c| has(c.get(member)));
    let health = |member: &str| {
        containers
            .iter()
            .any(|c| has(c.get("healthCheck").and_then(|h| h.get(member))))
    };
    let awsvpc = body.get("networkMode").and_then(Value::as_str) == Some("awsvpc");
    let mut out: Vec<String> = Vec::new();
    let mut add = |name: String| {
        if !out.contains(&name) {
            out.push(name);
        }
    };
    let mut drivers = containers.iter().filter_map(|c| {
        c.get("logConfiguration")
            .and_then(|l| l.get("logDriver"))
            .and_then(Value::as_str)
    });
    if let Some(first) = drivers.next() {
        for driver in std::iter::once(first).chain(drivers) {
            add(format!(
                "com.amazonaws.ecs.capability.logging-driver.{driver}"
            ));
        }
        add(format!("{DOCKER}1.19"));
    }
    if any("memoryReservation") {
        add(format!("{DOCKER}1.21"));
    }
    if any("healthCheck") {
        add("ecs.capability.container-health-check".to_owned());
    }
    if any("dependsOn") {
        add("ecs.capability.container-ordering".to_owned());
    }
    if has(body.get("taskRoleArn")) {
        add("com.amazonaws.ecs.capability.task-iam-role".to_owned());
    }
    if awsvpc || any("ulimits") || any("dockerLabels") {
        add(format!("{DOCKER}1.18"));
    }
    if health("startPeriod") {
        add(format!("{DOCKER}1.29"));
    }
    if awsvpc {
        add("ecs.capability.task-eni".to_owned());
    }
    out.into_iter().map(|name| json!({"name": name})).collect()
}

/// Whether a member says something: present, and not null or an empty list.
fn has(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Array(a)) => !a.is_empty(),
        Some(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: &Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap_or_default()
    }

    fn names(v: &Value) -> Vec<String> {
        requires_attributes(&body(v))
            .iter()
            .map(|a| a["name"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    #[test]
    fn where_a_definition_can_run() {
        let of = |v: Value| compatibilities(&body(&v));
        assert_eq!(of(json!({})), ["EXTERNAL", "EC2"]);
        assert_eq!(
            of(json!({"networkMode": "awsvpc"})),
            ["EC2", "MANAGED_INSTANCES"]
        );
        assert_eq!(
            of(json!({"networkMode": "awsvpc", "requiresCompatibilities": ["FARGATE"]})),
            ["EC2", "MANAGED_INSTANCES", "FARGATE"]
        );
        assert_eq!(
            of(json!({"networkMode": "awsvpc", "requiresCompatibilities": ["EC2", "FARGATE"]})),
            ["EC2", "FARGATE", "MANAGED_INSTANCES"]
        );
    }

    #[test]
    fn what_a_definition_needs_of_an_instance() {
        assert!(names(&json!({"containerDefinitions": [{"name": "web"}]})).is_empty());
        assert_eq!(
            names(&json!({"taskRoleArn": "arn:aws:iam::1:role/r"})),
            ["com.amazonaws.ecs.capability.task-iam-role"]
        );
        assert_eq!(
            names(&json!({"networkMode": "awsvpc"})),
            [
                "com.amazonaws.ecs.capability.docker-remote-api.1.18",
                "ecs.capability.task-eni"
            ]
        );
        let full = json!({"containerDefinitions": [
            {"name": "init"},
            {"name": "web", "memoryReservation": 32, "logConfiguration": {"logDriver": "awslogs"},
             "healthCheck": {"command": ["CMD-SHELL", "true"], "startPeriod": 0},
             "dependsOn": [{"containerName": "init", "condition": "SUCCESS"}],
             "ulimits": [{"name": "nofile", "softLimit": 1, "hardLimit": 2}]},
        ]});
        assert_eq!(
            names(&full),
            [
                "com.amazonaws.ecs.capability.logging-driver.awslogs",
                "com.amazonaws.ecs.capability.docker-remote-api.1.19",
                "com.amazonaws.ecs.capability.docker-remote-api.1.21",
                "ecs.capability.container-health-check",
                "ecs.capability.container-ordering",
                "com.amazonaws.ecs.capability.docker-remote-api.1.18",
                "com.amazonaws.ecs.capability.docker-remote-api.1.29",
            ]
        );
    }
}
