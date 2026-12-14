//! Times as a timestamp member carries them, and setting a member of an answer's JSON.

use serde_json::Value;

/// Milliseconds as the seconds a timestamp member carries.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn secs(ms: i64) -> Value {
    serde_json::json!(ms as f64 / 1000.0)
}

/// Sets a member of a JSON object (indexing a `Value` can panic; this cannot).
pub(crate) trait Put {
    fn put(&mut self, key: &str, value: Value);
}

impl Put for Value {
    fn put(&mut self, key: &str, value: Value) {
        if let Self::Object(m) = self {
            m.insert(key.to_owned(), value);
        }
    }
}
