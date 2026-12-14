//! What an answer's JSON is written with: times as seconds, members set only when there.

use serde_json::{Map, Value};

/// Seconds since the epoch, as a JSON number, for a timestamp member.
pub(crate) fn secs(ms: i64) -> Value {
    #[allow(clippy::cast_precision_loss)]
    Value::from(ms as f64 / 1000.0)
}

/// A JSON object member set only when the value is there.
pub(crate) fn put(m: &mut Map<String, Value>, k: &str, v: Option<Value>) {
    if let Some(v) = v {
        m.insert(k.to_owned(), v);
    }
}

/// Sets member `k` of a JSON object.
pub(crate) fn set(v: &mut Value, k: &str, x: Value) {
    if let Some(m) = v.as_object_mut() {
        m.insert(k.to_owned(), x);
    }
}
