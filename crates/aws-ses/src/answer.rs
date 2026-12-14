//! What an answer's JSON is written with: times as seconds, members set.

use serde_json::Value;

/// A time in ms as the wire's seconds.
pub(crate) fn secs(ms: i64) -> Value {
    // WHY: a time in ms is far below 2^53, so the conversion loses nothing.
    #[allow(clippy::cast_precision_loss)]
    let s = ms as f64 / 1000.0;
    Value::from(s)
}

/// Sets member `key` of an object (nothing, for a value that is not one).
pub(crate) fn put(v: &mut Value, key: &str, x: Value) {
    if let Some(o) = v.as_object_mut() {
        o.insert(key.to_owned(), x);
    }
}
