//! How an ECR answer is written: a page of items with its next token, and times as seconds.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::Value;

use crate::errors::invalid;

/// The page after the request's `nextToken`, from items in key order, and the token for the page after that. `limit` is the
/// default page size.
///
/// # Errors
/// `InvalidParameterException` for a token this service did not issue.
pub(crate) fn page<T>(
    items: impl Iterator<Item = (String, T)>,
    r: &In<'_>,
    limit: usize,
) -> Result<(Vec<T>, Option<String>), ApiError> {
    let after = match r.opt("nextToken") {
        Some(t) => Some(
            aws_core::base64::decode(t)
                .and_then(|b| String::from_utf8(b).ok())
                // (memory)
                .ok_or_else(|| invalid("Invalid parameter at 'nextToken' failed to satisfy constraint: 'Invalid token'"))?,
        ),
        None => None,
    };
    let limit = r
        .int("maxResults")
        .and_then(|l| usize::try_from(l).ok())
        .filter(|l| *l > 0)
        .unwrap_or(limit);
    let mut rest = items.filter(|(k, _)| after.as_ref().is_none_or(|a| k.as_str() >= a.as_str()));
    let mut out: Vec<T> = Vec::new();
    for (key, item) in rest.by_ref() {
        if out.len() == limit {
            return Ok((out, Some(aws_core::base64::encode(key.as_bytes()))));
        }
        out.push(item);
    }
    Ok((out, None))
}

/// Adds `nextToken` to an answer when there is one.
pub(crate) fn with_token(mut answer: Value, token: Option<String>) -> Value {
    if let (Some(t), Some(map)) = (token, answer.as_object_mut()) {
        map.insert("nextToken".to_owned(), Value::String(t));
    }
    answer
}

/// A timestamp as the wire carries it: seconds since the epoch, with milliseconds.
pub(crate) fn secs(ms: i64) -> Value {
    #[allow(clippy::cast_precision_loss)] // WHY: a time in ms is far below 2^53.
    Value::from(ms as f64 / 1000.0)
}
