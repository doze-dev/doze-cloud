//! The bodies the Docker Engine API is sent and answers with.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use super::who::text;
use crate::api::{Auth, Create, Error, Inspect};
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
    if c.host_network {
        host.insert("NetworkMode".into(), json!("host"));
    }
    let mut body = Map::new();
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
    Value::Object(body)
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
    let labels = v
        .get("Config")
        .and_then(|c| c.get("Labels"))
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    Inspect {
        id: text(v, &["Id"]).to_owned(),
        running,
        exit_code: (!running)
            .then(|| state.get("ExitCode").and_then(Value::as_i64))
            .flatten(),
        labels,
    }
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
