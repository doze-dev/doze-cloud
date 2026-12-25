//! The fake engine's volumes: a name and the labels it was made with. They hold nothing: a fake container is a host process, and
//! what it was asked to mount is read from its creation.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use hyper::{Response, StatusCode};
use serde_json::{Value, json};

use super::{Body, FakeEngine, State, missing, reply, wanted_labels};

/// `POST /volumes/create`: one already there is answered as it is, as Docker Engine does.
pub(super) fn create(state: &Arc<Mutex<State>>, body: &Value) -> Response<Body> {
    let name = body.get("Name").and_then(Value::as_str).unwrap_or_default();
    let labels = body.get("Labels").cloned().unwrap_or(Value::Null);
    let mut s = state.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = s.volumes.entry(name.to_owned()).or_insert(labels).clone();
    drop(s);
    reply(StatusCode::CREATED, json!({"Name": name, "Labels": kept}))
}

/// `GET /volumes`, by label.
pub(super) fn list(state: &Arc<Mutex<State>>, q: &HashMap<String, String>) -> Response<Body> {
    let wanted = wanted_labels(q);
    let s = state.lock().unwrap_or_else(PoisonError::into_inner);
    let found: Vec<Value> = s
        .volumes
        .iter()
        .filter(|(_, l)| {
            wanted
                .iter()
                .all(|(k, v)| l.get(k).and_then(Value::as_str) == Some(v))
        })
        .map(|(n, l)| json!({"Name": n, "Labels": l}))
        .collect();
    drop(s);
    reply(StatusCode::OK, json!({"Volumes": found, "Warnings": []}))
}

/// `DELETE /volumes/{name}`.
pub(super) fn remove(state: &Arc<Mutex<State>>, name: &str) -> Response<Body> {
    let mut s = state.lock().unwrap_or_else(PoisonError::into_inner);
    let gone = s.volumes.remove(name);
    drop(s);
    gone.map_or_else(
        || missing("volume"),
        |_| reply(StatusCode::NO_CONTENT, Value::Null),
    )
}

impl FakeEngine {
    /// The names of the volumes there are, in order.
    #[must_use]
    pub fn volumes(&self) -> Vec<String> {
        self.with(|s| s.volumes.keys().cloned().collect())
    }
}
