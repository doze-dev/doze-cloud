//! The bodies the Docker Engine API is sent and answers with.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use super::who::text;
use crate::api::{Auth, Create, Error, Health, Inspect, Network, PortMap, Volume};
use crate::http::q;

/// A line of a pull's progress: an `error` in it fails the pull.
pub(super) fn pull_line(line: &[u8]) -> Result<(), Error> {
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return Ok(());
    };
    let message = v
        .get("errorDetail")
        .and_then(|d| d.get("message"))
        .or_else(|| v.get("error"))
        .and_then(Value::as_str);
    match message {
        Some(m) => Err(Error {
            status: 500,
            message: m.to_owned(),
        }),
        None => Ok(()),
    }
}

/// `X-Registry-Auth`: the credentials as JSON, in URL-safe base64.
pub(super) fn registry_auth(a: &Auth) -> String {
    let body = json!({"username": a.username, "password": a.password, "serveraddress": a.server});
    aws_core::base64::encode(body.to_string().as_bytes())
        .replace('+', "-")
        .replace('/', "_")
}

pub(super) fn json_of(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or(Value::Null)
}

pub(super) fn create_body(c: &Create) -> Value {
    let mut host = Map::new();
    if let Some(m) = c.memory_bytes {
        host.insert("Memory".into(), json!(m));
        host.insert("MemorySwap".into(), json!(m));
    }
    if let Some(m) = c.memory_reservation {
        host.insert("MemoryReservation".into(), json!(m));
    }
    if let Some(s) = c.cpu_shares {
        host.insert("CpuShares".into(), json!(s));
    }
    let mode = c
        .network_mode
        .clone()
        .or_else(|| c.host_network.then(|| "host".to_owned()))
        .or_else(|| c.network.clone());
    if let Some(m) = mode {
        host.insert("NetworkMode".into(), json!(m));
    }
    if !c.extra_hosts.is_empty() {
        host.insert("ExtraHosts".into(), json!(c.extra_hosts));
    }
    if !c.binds.is_empty() {
        host.insert("Binds".into(), json!(c.binds));
    }
    let mut body = Map::new();
    if !c.ports.is_empty() {
        let (exposed, bindings) = ports(&c.ports);
        host.insert("PortBindings".into(), bindings);
        body.insert("ExposedPorts".into(), exposed);
    }
    body.insert("Image".into(), json!(c.image));
    body.insert("Env".into(), json!(c.env));
    body.insert("Labels".into(), json!(c.labels));
    body.insert("Tty".into(), json!(false));
    body.insert("HostConfig".into(), Value::Object(host));
    if let Some(e) = &c.entrypoint {
        body.insert("Entrypoint".into(), json!(e));
    }
    if let Some(cmd) = &c.cmd {
        body.insert("Cmd".into(), json!(cmd));
    }
    if let Some(w) = &c.working_dir {
        body.insert("WorkingDir".into(), json!(w));
    }
    for (k, v) in [("User", &c.user), ("Hostname", &c.hostname)] {
        if let Some(v) = v {
            body.insert(k.into(), json!(v));
        }
    }
    if let Some(t) = c.stop_timeout {
        body.insert("StopTimeout".into(), json!(t));
    }
    if let Some(h) = &c.health {
        body.insert("Healthcheck".into(), health(h));
    }
    if let (Some(net), None) = (&c.network, &c.network_mode)
        && !c.host_network
    {
        body.insert(
            "NetworkingConfig".into(),
            json!({"EndpointsConfig": {net: {"Aliases": c.aliases}}}),
        );
    }
    Value::Object(body)
}

/// `ExposedPorts` and `PortBindings`: each port on `127.0.0.1`, at the port asked for or one the engine picks.
fn ports(list: &[PortMap]) -> (Value, Value) {
    let mut exposed = Map::new();
    let mut bindings = Map::new();
    for p in list {
        let key = format!(
            "{}/{}",
            p.container,
            if p.protocol.is_empty() {
                "tcp"
            } else {
                &p.protocol
            }
        );
        exposed.insert(key.clone(), json!({}));
        let host = p.host.map_or_else(String::new, |h| h.to_string());
        bindings.insert(key, json!([{"HostIp": "127.0.0.1", "HostPort": host}]));
    }
    (Value::Object(exposed), Value::Object(bindings))
}

/// A health check in nanoseconds, as the engine takes it.
fn health(h: &Health) -> Value {
    let ns = |s: u32| i64::from(s) * 1_000_000_000;
    json!({"Test": h.test, "Interval": ns(h.interval_secs), "Timeout": ns(h.timeout_secs),
        "Retries": h.retries, "StartPeriod": ns(h.start_period_secs)})
}

/// The published ports of an inspected container: container port, port on this machine, protocol.
fn bound(v: &Value) -> Vec<(u16, u16, String)> {
    let Some(ports) = v
        .pointer("/NetworkSettings/Ports")
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, list) in ports {
        let (port, proto) = key.split_once('/').unwrap_or((key, "tcp"));
        let Ok(port) = port.parse::<u16>() else {
            continue;
        };
        for b in list.as_array().into_iter().flatten() {
            if let Some(h) = b
                .get("HostPort")
                .and_then(Value::as_str)
                .and_then(|h| h.parse::<u16>().ok())
                && !out.iter().any(|(c, x, _)| *c == port && *x == h)
            {
                out.push((port, h, proto.to_owned()));
            }
        }
    }
    out.sort();
    out
}

/// Its address on the first network that gives one.
fn address(v: &Value) -> Option<String> {
    v.pointer("/NetworkSettings/Networks")?
        .as_object()?
        .values()
        .filter_map(|n| n.get("IPAddress")?.as_str())
        .find(|a| !a.is_empty())
        .map(str::to_owned)
}

pub(super) fn labels_filter(labels: &BTreeMap<String, String>) -> String {
    let list: Vec<String> = labels.iter().map(|(k, v)| format!("{k}={v}")).collect();
    q(&json!({ "label": list }).to_string())
}

pub(super) fn inspect_of(v: &Value) -> Inspect {
    let state = v.get("State").unwrap_or(&Value::Null);
    let running = state
        .get("Running")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let labels = strings_of(v.pointer("/Config/Labels"));
    Inspect {
        id: text(v, &["Id"]).to_owned(),
        running,
        exit_code: (!running)
            .then(|| state.get("ExitCode").and_then(Value::as_i64))
            .flatten(),
        labels,
        health: state
            .pointer("/Health/Status")
            .and_then(Value::as_str)
            .map(str::to_owned),
        ports: bound(v),
        address: address(v),
    }
}

/// The volumes of a listing (`null` for none, from some engines).
pub(super) fn volumes_of(v: &Value) -> Vec<Volume> {
    v.get("Volumes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|n| Volume {
            name: text(n, &["Name"]).to_owned(),
            labels: strings_of(n.get("Labels")),
        })
        .filter(|n| !n.name.is_empty())
        .collect()
}

/// The networks of a listing.
pub(super) fn networks_of(v: &Value) -> Vec<Network> {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|n| Network {
            id: text(n, &["Id"]).to_owned(),
            name: text(n, &["Name"]).to_owned(),
            labels: strings_of(n.get("Labels")),
        })
        .filter(|n| !n.id.is_empty())
        .collect()
}

/// The networks the containers of a listing are on, by name and by id: the ones each is connected to, and the one it was created
/// on (a container that has not started, or has stopped, may show only that).
pub(super) fn joined_of(v: &Value) -> BTreeSet<String> {
    let mut on = BTreeSet::new();
    for c in v.as_array().into_iter().flatten() {
        on.insert(text(c, &["HostConfig", "NetworkMode"]).to_owned());
        let connected = c
            .pointer("/NetworkSettings/Networks")
            .and_then(Value::as_object);
        for (name, n) in connected.into_iter().flatten() {
            on.insert(name.clone());
            on.insert(text(n, &["NetworkID"]).to_owned());
        }
    }
    on.remove("");
    on
}

/// An object's string values (labels).
fn strings_of(v: Option<&Value>) -> BTreeMap<String, String> {
    v.and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
        .collect()
}

/// A 404 as `None`.
pub(super) fn found<T>(r: Result<T, Error>) -> Result<Option<T>, Error> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.is_not_found() => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pull_fails_on_an_error_line_and_auth_is_url_safe() {
        assert!(pull_line(br#"{"status":"Pulling fs layer"}"#).is_ok());
        let e = pull_line(
            br#"{"errorDetail":{"message":"manifest unknown"},"error":"manifest unknown"}"#,
        )
        .unwrap_err();
        assert_eq!(e.message, "manifest unknown");
        let a = registry_auth(&Auth {
            username: "AWS".into(),
            password: "???>>>".into(),
            server: "x".into(),
        });
        assert!(!a.contains('+') && !a.contains('/'), "{a}");
    }
}
