//! How an ECS answer is written: a page of items with its next token, and times as seconds.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::Value;

use crate::errors::invalid;

/// The page after the request's `nextToken`, from items in key order, and the token for the page after that. `limit` is the
/// default page size, `max` the largest a request may ask for.
///
/// # Errors
/// `InvalidParameterException` for a token this service did not issue, or a `maxResults` out of range.
pub(crate) fn page<T>(
    items: impl Iterator<Item = (String, T)>,
    r: &In<'_>,
    (limit, max): (usize, usize),
) -> Result<(Vec<T>, Option<String>), ApiError> {
    let after = match r.nonempty("nextToken") {
        Some(t) => Some(
            aws_core::base64::decode(t)
                .and_then(|b| String::from_utf8(b).ok())
                // (memory)
                .ok_or_else(|| invalid("Invalid token"))?,
        ),
        None => None,
    };
    let limit = limit_of(r, (limit, max))?;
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

/// The page size a request asks for: `limit` when it names none, and never more than `max`.
///
/// # Errors
/// `InvalidParameterException` for a `maxResults` out of range.
pub(crate) fn limit_of(r: &In<'_>, (limit, max): (usize, usize)) -> Result<usize, ApiError> {
    let Some(asked) = r.int("maxResults") else {
        return Ok(limit);
    };
    match usize::try_from(asked) {
        Ok(n) if n > max => Err(invalid(format!(
            "Max results can not be greater than {max}"
        ))),
        Ok(n) if n > 0 => Ok(n),
        _ => Err(invalid("Max results can not be lesser than 1")),
    }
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

/// Whether the request's `include` asks the answer to hold `what` (`TAGS`, `SETTINGS`).
pub(crate) fn includes(r: &In<'_>, what: &str) -> bool {
    r.list("include").iter().any(|v| v.as_str() == Some(what))
}
