//! What an answer's JSON is written with.

use serde_json::Value;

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

/// The seconds since the epoch, as a timestamp member.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn secs(ms: i64) -> Value {
    serde_json::json!(ms as f64 / 1000.0)
}
