//! How an IAM answer is written: paged, with times as seconds, and policy documents URL-encoded.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Map, Value, json};

/// IAM's paging: `MaxItems` (default 100) and `Marker` (here the offset), answered as `IsTruncated` and `Marker`.
pub(crate) fn page(r: &In<'_>, items: Vec<Value>, member: &str) -> Result<Value, ApiError> {
    let limit = r
        .int("MaxItems")
        .map_or(100, |n| usize::try_from(n).unwrap_or(100))
        .max(1);
    let start = match r.opt("Marker") {
        Some(m) => m
            .parse::<usize>()
            .map_err(|_| ApiError::modeled("InvalidInputException", "Invalid Marker."))?,
        None => 0,
    };
    let more = items.len() > start + limit;
    let shown: Vec<Value> = items.into_iter().skip(start).take(limit).collect();
    let mut out = Map::new();
    out.insert(member.to_owned(), Value::Array(shown));
    out.insert("IsTruncated".to_owned(), Value::Bool(more));
    if more {
        out.insert(
            "Marker".to_owned(),
            Value::String((start + limit).to_string()),
        );
    }
    Ok(Value::Object(out))
}

/// The seconds since the epoch, as a timestamp member.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn secs(ms: i64) -> Value {
    json!(ms as f64 / 1000.0)
}

/// A policy document as IAM writes one in an answer: URL-encoded.
pub(crate) fn encoded(document: &str) -> String {
    aws_core::uri::encode(document.as_bytes(), false)
}
