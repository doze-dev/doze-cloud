//! Small things several handlers share.

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// A version 4 UUID.
pub(crate) fn uuid() -> Result<String, aws_seal::random::NoRandomness> {
    aws_seal::random::uuid_v4()
}

/// Tags as the API lists them: `[{key, value}]`.
pub(crate) fn tag_list(tags: &BTreeMap<String, String>) -> Value {
    Value::Array(
        tags.iter()
            .map(|(k, v)| json!({"key": k, "value": v}))
            .collect(),
    )
}
