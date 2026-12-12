//! A request read as JSON (the gateway decoded it against the model first), paging, timestamps, and the errors every handler
//! words the same way. No ECS error has been recorded yet: each sentence is from memory of AWS's answers and marked so.

use aws_wire::ApiError;
use aws_wire::service::Call;
use serde_json::{Map, Value};

/// A decoded request.
#[derive(Debug)]
pub(crate) struct Req<'a> {
    pub(crate) call: &'a Call,
    pub(crate) v: Value,
}

impl<'a> Req<'a> {
    pub(crate) fn new(call: &'a Call) -> Self {
        let v = serde_json::from_str(&call.body).unwrap_or(Value::Null);
        Self {
            call,
            v: if v.is_object() {
                v
            } else {
                Value::Object(Map::new())
            },
        }
    }

    pub(crate) fn opt(&self, name: &str) -> Option<&str> {
        self.v
            .get(name)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    }

    pub(crate) fn s(&self, name: &str) -> &str {
        self.opt(name).unwrap_or_default()
    }

    pub(crate) fn int(&self, name: &str) -> Option<i64> {
        self.v.get(name).and_then(Value::as_i64)
    }

    pub(crate) fn list(&self, name: &str) -> &[Value] {
        self.v
            .get(name)
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice)
    }

    /// A list of texts.
    pub(crate) fn texts(&self, name: &str) -> Vec<String> {
        self.list(name)
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect()
    }

    /// Whether `include` names `what` (`TAGS`, `SETTINGS`).
    pub(crate) fn includes(&self, what: &str) -> bool {
        self.list("include")
            .iter()
            .any(|v| v.as_str() == Some(what))
    }

    pub(crate) fn account(&self) -> &str {
        &self.call.caller.account_id
    }

    pub(crate) fn region(&self) -> &str {
        &self.call.caller.region
    }

    /// `tags` as pairs, in the order given.
    pub(crate) fn tags(&self) -> Vec<(String, String)> {
        tags_of(self.list("tags"))
    }
}

/// `[{"key":..,"value":..}]` as pairs.
pub(crate) fn tags_of(list: &[Value]) -> Vec<(String, String)> {
    list.iter()
        .map(|t| {
            let get = |k: &str| t.get(k).and_then(Value::as_str).unwrap_or_default();
            (get("key").to_owned(), get("value").to_owned())
        })
        .collect()
}

/// Pairs as `[{"key":..,"value":..}]`.
pub(crate) fn tags_json(tags: &[(String, String)]) -> Value {
    Value::Array(
        tags.iter()
            .map(|(k, v)| serde_json::json!({"key": k, "value": v}))
            .collect(),
    )
}

/// Adds `tags` to `into`, replacing a key already there.
pub(crate) fn merge_tags(into: &mut Vec<(String, String)>, tags: Vec<(String, String)>) {
    for (k, v) in tags {
        match into.iter_mut().find(|(have, _)| *have == k) {
            Some(slot) => slot.1 = v,
            None => into.push((k, v)),
        }
    }
}

/// The page after the request's `nextToken`, from items in key order, and the token for the page after that. `limit` is the
/// default page size, `max` the largest a request may ask for.
///
/// # Errors
/// `InvalidParameterException` for a token this service did not issue, or a `maxResults` out of range.
pub(crate) fn page<T>(
    items: impl Iterator<Item = (String, T)>,
    r: &Req<'_>,
    (limit, max): (usize, usize),
) -> Result<(Vec<T>, Option<String>), ApiError> {
    let after = match r.opt("nextToken") {
        Some(t) => Some(
            aws_core::base64::decode(t)
                .and_then(|b| String::from_utf8(b).ok())
                // (memory)
                .ok_or_else(|| invalid("Invalid token"))?,
        ),
        None => None,
    };
    let limit = match r.int("maxResults") {
        Some(l) => usize::try_from(l)
            .ok()
            .filter(|l| (1..=max).contains(l))
            // (memory)
            .ok_or_else(|| invalid(format!("maxResults must be between 1 and {max}.")))?,
        None => limit,
    };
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

/// `InvalidParameterException`.
pub(crate) fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::modeled("InvalidParameterException", message)
}

/// `ClientException`: ECS's answer to most requests it cannot act on.
pub(crate) fn client(message: impl Into<String>) -> ApiError {
    ApiError::modeled("ClientException", message)
}

/// (memory) `ClusterNotFoundException`.
pub(crate) fn no_cluster() -> ApiError {
    ApiError::modeled("ClusterNotFoundException", "Cluster not found.")
}

/// The error an operation refused by name gives if it is reached anyway.
pub(crate) fn not_built() -> ApiError {
    ApiError::new(
        501,
        "NotImplemented",
        "This operation is not built in doze-cloud.",
    )
}
