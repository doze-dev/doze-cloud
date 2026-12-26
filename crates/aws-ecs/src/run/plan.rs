//! What each container of a task is created with, from its definition, the task's overrides and what the runner found: the
//! image, command, environment (secrets resolved), ports, health check, limits, volumes and network.
//!
//! **Networks.** Every task of a cluster joins the cluster's network. Under `awsvpc` the containers of one task share one
//! network namespace, as they share an interface on AWS: the first container to start that is not run to completion (no
//! `dependsOn` waits for it to COMPLETE or SUCCEED) holds it, and the containers that start after it join it
//! (`container:<id>`), so they reach each other on `localhost`; its names on the cluster's network are every container's name
//! and the service's. A one-shot container that starts before it runs on the cluster's network on its own. AWS holds the
//! namespace with a pause container; here it ends with the container that holds it. Under `bridge` each container is on the cluster's network under its own name. `host` and
//! `none` are passed to the engine as they are.

use std::collections::BTreeMap;

use aws_containers::{Create, Health, PortMap};
use serde_json::{Map, Value};

use super::volumes::{self, Volume};

/// One container, planned.
#[derive(Clone, Debug, Default)]
pub(crate) struct Planned {
    pub(crate) name: String,
    pub(crate) create: Create,
    pub(crate) essential: bool,
    /// `(container, condition)`.
    pub(crate) depends: Vec<(String, String)>,
    pub(crate) has_health: bool,
    pub(crate) stop_secs: u32,
    /// Joins the namespace of the task's owner container once it runs (`awsvpc`).
    pub(crate) joins: bool,
    /// The task's owner of its network namespace (`awsvpc`).
    pub(crate) owner: bool,
    /// `awslogs` options, when its log goes to CloudWatch Logs.
    pub(crate) awslogs: Option<BTreeMap<String, String>>,
}

/// What the runner knows that a definition does not say.
#[derive(Debug, Default)]
pub(crate) struct Given {
    pub(crate) network: String,
    /// The service the task belongs to (a name on the network).
    pub(crate) service: Option<String>,
    pub(crate) labels: BTreeMap<String, String>,
    /// Environment every container gets (`AWS_REGION`, `AWS_ENDPOINT_URL`, credentials), under its own.
    pub(crate) base_env: Vec<(String, String)>,
    /// Secrets, by container then name.
    pub(crate) secrets: BTreeMap<String, Vec<(String, String)>>,
    pub(crate) extra_hosts: Vec<String>,
    /// The container name prefix (`doze-ecs-<task id short>`).
    pub(crate) prefix: String,
    /// The definition's volumes, by name.
    pub(crate) volumes: BTreeMap<String, Volume>,
    /// The engine's platform for a definition's `runtimePlatform`.
    pub(crate) platform: Option<String>,
}

fn text<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn texts(v: &Value, k: &str) -> Option<Vec<String>> {
    v.get(k)?.as_array().map(|a| {
        a.iter()
            .filter_map(|s| s.as_str().map(str::to_owned))
            .collect()
    })
}

fn int(v: &Value, k: &str) -> Option<i64> {
    v.get(k).and_then(Value::as_i64)
}

/// Every container of `def`, in the order they start (each after what it depends on), with what each is created with.
pub(crate) fn plan(def: &Map<String, Value>, overrides: &Value, g: &Given) -> Vec<Planned> {
    let list = def
        .get("containerDefinitions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mode = def
        .get("networkMode")
        .and_then(Value::as_str)
        .unwrap_or("bridge");
    let ordered = order(&list);
    let one_shot = run_to_completion(&list);
    let owner = (mode == "awsvpc")
        .then(|| {
            ordered
                .iter()
                .position(|c| !one_shot.iter().any(|n| Some(n.as_str()) == text(c, "name")))
        })
        .flatten();
    let mut out: Vec<Planned> = ordered
        .iter()
        .map(|c| {
            container(
                c,
                def,
                override_of(overrides, text(c, "name").unwrap_or_default()),
                g,
            )
        })
        .collect();
    for (i, p) in out.iter_mut().enumerate() {
        if mode == "awsvpc" {
            // On AWS each awsvpc task has an interface of its own, so two tasks never meet on a port. Here they publish on this
            // machine, so the engine picks each one's host port (networkBindings says which), or a service's second task could
            // not start.
            p.create.ports.iter_mut().for_each(|port| port.host = None);
        }
        match (mode, owner) {
            ("awsvpc", Some(o)) if i > o => p.joins = true,
            ("awsvpc", Some(o)) if i == o => p.owner = true,
            ("host" | "none", _) => p.create.network_mode = Some(mode.to_owned()),
            _ => {}
        }
    }
    let joined: Vec<(String, Vec<PortMap>)> = out
        .iter()
        .filter(|p| p.joins)
        .map(|p| (p.name.clone(), p.create.ports.clone()))
        .collect();
    let named = out
        .iter()
        .position(|p| p.owner)
        .or_else(|| out.iter().position(|p| p.essential));
    for (i, p) in out.iter_mut().enumerate() {
        if p.joins || p.create.network_mode.is_some() {
            p.create.ports.clear();
            continue;
        }
        p.create.network = Some(g.network.clone());
        p.create.aliases = vec![p.name.clone()];
        if p.owner {
            for (name, ports) in &joined {
                p.create.aliases.push(name.clone());
                p.create.ports.extend(ports.iter().cloned());
            }
        }
        if Some(i) == named
            && let Some(s) = &g.service
        {
            p.create.aliases.push(s.clone());
        }
    }
    out
}

/// The containers some `dependsOn` waits on to end (`COMPLETE`, `SUCCESS`).
fn run_to_completion(list: &[Value]) -> Vec<String> {
    list.iter()
        .filter_map(|c| c.get("dependsOn")?.as_array())
        .flatten()
        .filter(|d| matches!(text(d, "condition"), Some("COMPLETE" | "SUCCESS")))
        .filter_map(|d| text(d, "containerName").map(str::to_owned))
        .collect()
}

/// The containers in an order that starts each after those it depends on (definition order otherwise; a cycle keeps it).
fn order(list: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut left: Vec<Value> = list.to_vec();
    while !left.is_empty() {
        let placed: Vec<String> = out
            .iter()
            .filter_map(|c| text(c, "name").map(str::to_owned))
            .collect();
        let ready = left.iter().position(|c| {
            c.get("dependsOn")
                .and_then(Value::as_array)
                .is_none_or(|d| {
                    d.iter().all(|x| {
                        text(x, "containerName").is_some_and(|n| placed.iter().any(|p| p == n))
                    })
                })
        });
        let at = ready.unwrap_or(0);
        if at < left.len() {
            out.push(left.remove(at));
        } else {
            break;
        }
    }
    out
}

fn override_of<'a>(overrides: &'a Value, name: &str) -> Option<&'a Value> {
    overrides
        .get("containerOverrides")
        .and_then(Value::as_array)?
        .iter()
        .find(|o| text(o, "name") == Some(name))
}

fn container(c: &Value, def: &Map<String, Value>, o: Option<&Value>, g: &Given) -> Planned {
    let name = text(c, "name").unwrap_or_default().to_owned();
    let pick = |k: &str| {
        o.and_then(|o| texts(o, k))
            .filter(|v| !v.is_empty())
            .or_else(|| texts(c, k))
    };
    let mib = |k: &str| {
        o.and_then(|o| int(o, k))
            .or_else(|| int(c, k))
            .map(|m| m.saturating_mul(1024 * 1024))
    };
    let task_mib = def
        .get("memory")
        .and_then(Value::as_str)
        .and_then(|m| m.parse::<i64>().ok());
    let mut labels = g.labels.clone();
    labels.insert("dev.doze.aws.ecs.container".into(), name.clone());
    let create = Create {
        name: Some(format!("{}-{name}", g.prefix).chars().take(120).collect()),
        image: text(c, "image").unwrap_or_default().to_owned(),
        platform: g.platform.clone(),
        env: env(
            c,
            o,
            g.secrets.get(&name).map_or(&[][..], Vec::as_slice),
            &g.base_env,
        ),
        labels,
        entrypoint: texts(c, "entryPoint").filter(|v| !v.is_empty()),
        cmd: pick("command"),
        working_dir: text(c, "workingDirectory").map(str::to_owned),
        memory_bytes: mib("memory").or_else(|| task_mib.map(|m| m.saturating_mul(1024 * 1024))),
        memory_reservation: mib("memoryReservation"),
        cpu_shares: o
            .and_then(|o| int(o, "cpu"))
            .or_else(|| int(c, "cpu"))
            .filter(|c| *c > 1),
        user: text(c, "user").map(str::to_owned),
        hostname: text(c, "hostname").map(str::to_owned),
        ports: ports(c),
        health: health(c),
        binds: volumes::binds(c, def, &g.volumes),
        extra_hosts: extra_hosts(c, &g.extra_hosts),
        stop_timeout: int(c, "stopTimeout").and_then(|s| u32::try_from(s).ok()),
        ..Create::default()
    };
    Planned {
        has_health: create.health.is_some(),
        stop_secs: create.stop_timeout.unwrap_or(30).min(120),
        name,
        create,
        essential: crate::defcheck::essential(c),
        depends: depends(c),
        awslogs: awslogs(c),
        ..Planned::default()
    }
}

/// `awslogs` options, when the container's log goes to CloudWatch Logs.
fn awslogs(c: &Value) -> Option<BTreeMap<String, String>> {
    c.get("logConfiguration")
        .filter(|l| text(l, "logDriver") == Some("awslogs"))
        .and_then(|l| l.get("options"))
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        })
}

/// `dependsOn` as (container, condition).
fn depends(c: &Value) -> Vec<(String, String)> {
    c.get("dependsOn")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|d| {
                    Some((
                        text(d, "containerName")?.to_owned(),
                        text(d, "condition")?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The container's environment: the base (region, endpoint, credentials) under the definition's `environment`, the override's,
/// then its secrets.
fn env(
    c: &Value,
    o: Option<&Value>,
    secrets: &[(String, String)],
    base: &[(String, String)],
) -> Vec<String> {
    let pairs = |v: Option<&Value>| -> Vec<(String, String)> {
        v.and_then(|v| v.get("environment"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|e| {
                        Some((
                            text(e, "name")?.to_owned(),
                            e.get("value")?.as_str()?.to_owned(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut all: BTreeMap<String, String> = base.iter().cloned().collect();
    all.extend(pairs(Some(c)));
    all.extend(pairs(o));
    all.extend(secrets.iter().cloned());
    all.into_iter().map(|(k, v)| format!("{k}={v}")).collect()
}

/// Published ports, on this machine's loopback address: a `hostPort` given as it is (0 or none: the engine picks one), but
/// for `awsvpc` ([`plan`]).
fn ports(c: &Value) -> Vec<PortMap> {
    c.get("portMappings")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let container = u16::try_from(int(p, "containerPort")?).ok()?;
                    Some(PortMap {
                        container,
                        host: int(p, "hostPort")
                            .and_then(|h| u16::try_from(h).ok())
                            .filter(|h| *h > 0),
                        protocol: text(p, "protocol").unwrap_or("tcp").to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `healthCheck` as the engine's: the same command, seconds as given (ECS's defaults: 30 s, 5 s, 3 retries, no start period).
fn health(c: &Value) -> Option<Health> {
    let h = c.get("healthCheck")?;
    let test = texts(h, "command").filter(|t| !t.is_empty())?;
    let secs = |k: &str, d: i64| u32::try_from(int(h, k).unwrap_or(d)).unwrap_or(0);
    Some(Health {
        test,
        interval_secs: secs("interval", 30),
        timeout_secs: secs("timeout", 5),
        retries: secs("retries", 3),
        start_period_secs: secs("startPeriod", 0),
    })
}

fn extra_hosts(c: &Value, given: &[String]) -> Vec<String> {
    let mut out = given.to_vec();
    out.extend(
        c.get("extraHosts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|h| {
                Some(format!(
                    "{}:{}",
                    text(h, "hostname")?,
                    text(h, "ipAddress")?
                ))
            }),
    );
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use serde_json::json;

    use super::*;

    fn given() -> Given {
        Given {
            network: "net".into(),
            service: Some("orders".into()),
            prefix: "doze-ecs-1".into(),
            ..Given::default()
        }
    }

    #[test]
    fn under_awsvpc_one_container_holds_the_network_and_answers_for_all() {
        let def = json!({"networkMode": "awsvpc", "containerDefinitions": [
            {"name": "app", "image": "a", "dependsOn": [{"containerName": "migrate", "condition": "SUCCESS"},
                {"containerName": "proxy", "condition": "HEALTHY"}], "portMappings": [{"containerPort": 80, "hostPort": 80}]},
            {"name": "migrate", "image": "m", "essential": false},
            {"name": "proxy", "image": "p", "essential": false, "portMappings": [{"containerPort": 9000}]}
        ]});
        let p = plan(def.as_object().unwrap(), &json!({}), &given());
        let names: Vec<&str> = p.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            ["migrate", "proxy", "app"],
            "each after what it depends on"
        );
        // The one-shot migration runs on its own; the proxy holds the namespace; the app joins it.
        assert_eq!(p[0].create.network.as_deref(), Some("net"));
        assert!(!p[0].joins && !p[0].owner);
        assert!(p[1].owner);
        assert_eq!(p[1].create.aliases, ["proxy", "app", "orders"]);
        let ports: Vec<u16> = p[1].create.ports.iter().map(|x| x.container).collect();
        assert_eq!(ports, [9000, 80]);
        // Two tasks of one definition must not ask for the same host port.
        assert!(p[1].create.ports.iter().all(|x| x.host.is_none()));
        assert!(p[2].joins && p[2].create.ports.is_empty() && p[2].create.network.is_none());
    }

    #[test]
    fn under_bridge_each_container_answers_by_its_name_and_overrides_win() {
        let def = json!({"networkMode": "bridge", "memory": "512", "containerDefinitions": [
            {"name": "web", "image": "w", "command": ["serve"], "environment": [{"name": "A", "value": "1"}],
             "healthCheck": {"command": ["CMD-SHELL", "true"]}}
        ]});
        let overrides = json!({"containerOverrides": [{"name": "web", "command": ["other"],
            "environment": [{"name": "A", "value": "2"}]}]});
        let mut g = given();
        g.base_env = vec![("AWS_REGION".into(), "eu-west-1".into())];
        let p = plan(def.as_object().unwrap(), &overrides, &g);
        let c = &p[0].create;
        assert_eq!(c.aliases, ["web", "orders"]);
        assert_eq!(c.cmd.as_deref(), Some(&["other".to_owned()][..]));
        assert_eq!(c.env, ["A=2", "AWS_REGION=eu-west-1"]);
        assert_eq!(c.memory_bytes, Some(512 << 20));
        let h = c.health.as_ref().unwrap();
        assert_eq!((h.interval_secs, h.timeout_secs, h.retries), (30, 5, 3));
    }
}
