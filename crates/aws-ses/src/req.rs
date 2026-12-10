//! A request read as JSON (the gateway turned the v1 Query form, or the v2 REST path, query and body, into JSON checked against the
//! model), which API it came through, and the errors both APIs word their own way.

use std::collections::BTreeMap;

use aws_wire::ApiError;
use aws_wire::service::Call;
use serde_json::{Map, Value};

/// Which of the two APIs a call came through: they share one store and differ in names and errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Api {
    /// `email` (2010-12-01), awsQuery.
    V1,
    /// `sesv2` (2019-09-27), REST JSON.
    V2,
}

/// A decoded request (both APIs: the code that reads it knows which).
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
        self.v.get(name).and_then(Value::as_str)
    }

    pub(crate) fn s(&self, name: &str) -> &str {
        self.opt(name).unwrap_or_default()
    }

    pub(crate) fn flag(&self, name: &str) -> Option<bool> {
        self.v.get(name).and_then(Value::as_bool)
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Value> {
        self.v.get(name).filter(|v| !v.is_null())
    }

    pub(crate) fn int(&self, name: &str) -> Option<i64> {
        self.v.get(name).and_then(Value::as_i64)
    }

    pub(crate) fn strings(&self, name: &str) -> Vec<String> {
        strings_of(self.v.get(name))
    }

    pub(crate) fn region(&self) -> &str {
        &self.call.caller.region
    }

    /// The `Tags` member (v2: `Key`/`Value`) as a map.
    pub(crate) fn tags(&self) -> BTreeMap<String, String> {
        tags_of(self.v.get("Tags"), "Key")
    }
}

/// A list of strings, or none.
pub(crate) fn strings_of(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// A tag list (`[{"Key": .., "Value": ..}]`, or `Name` for message tags) as a map.
pub(crate) fn tags_of(v: Option<&Value>, key: &str) -> BTreeMap<String, String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|t| {
                    let get = |k: &str| t.get(k).and_then(Value::as_str).unwrap_or_default();
                    (get(key).to_owned(), get("Value").to_owned())
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A tag map as v2's list.
pub(crate) fn tag_list(tags: &BTreeMap<String, String>) -> Value {
    Value::Array(
        tags.iter()
            .map(|(k, v)| serde_json::json!({"Key": k, "Value": v}))
            .collect(),
    )
}

/// A time in ms as the wire's seconds.
pub(crate) fn secs(ms: i64) -> Value {
    // WHY: a time in ms is far below 2^53, so the conversion loses nothing.
    #[allow(clippy::cast_precision_loss)]
    let s = ms as f64 / 1000.0;
    Value::from(s)
}

/// v2's `BadRequestException`; v1 answers the same mistakes as `InvalidParameterValue`.
pub(crate) fn invalid(api: Api, message: impl Into<String>) -> ApiError {
    match api {
        Api::V2 => ApiError::modeled("BadRequestException", message),
        Api::V1 => ApiError::new(400, "InvalidParameterValue", message),
    }
}

/// Something named that is not there: v2's `NotFoundException`, or the v1 shape given.
pub(crate) fn not_found(api: Api, v1: &'static str, message: impl Into<String>) -> ApiError {
    match api {
        Api::V2 => ApiError::modeled("NotFoundException", message),
        Api::V1 => v1_error(v1, message),
    }
}

/// A name already taken: v2's `AlreadyExistsException`, or the v1 shape given.
pub(crate) fn exists(api: Api, v1: &'static str, message: impl Into<String>) -> ApiError {
    match api {
        Api::V2 => ApiError::modeled("AlreadyExistsException", message),
        Api::V1 => v1_error(v1, message),
    }
}

/// `MessageRejected`, the same in both APIs.
pub(crate) fn rejected(message: impl Into<String>) -> ApiError {
    ApiError::modeled("MessageRejected", message)
}

/// The error an operation that is refused by name gives if it is reached anyway.
pub(crate) fn not_built() -> ApiError {
    ApiError::new(
        501,
        "NotImplemented",
        "This operation is not built in doze-cloud.",
    )
}

/// What a page of a list holds when the caller does not say (v1 and v2 differ; both allow 1,000 at most).
pub(crate) const PAGE: usize = 100;

/// A page of `items` from the offset a `NextToken` holds, at most `size`, and the token for the next page.
pub(crate) fn page<T: Clone>(
    api: Api,
    items: &[T],
    token: Option<&str>,
    size: Option<i64>,
) -> Result<(Vec<T>, Option<String>), ApiError> {
    let start = match token.filter(|t| !t.is_empty()) {
        None => 0,
        Some(t) => t
            .parse::<usize>()
            .map_err(|_| invalid(api, "The NextToken is not valid."))?,
    };
    let size = size
        .and_then(|s| usize::try_from(s).ok())
        .filter(|s| *s > 0)
        .unwrap_or(PAGE)
        .min(1000);
    let shown: Vec<T> = items.iter().skip(start).take(size).cloned().collect();
    let next = (items.len() > start + size).then(|| (start + size).to_string());
    Ok((shown, next))
}

/// A v1 error: a shape of the model when the name is one (`...Exception`), else a code AWS sends with no shape of its own.
pub(crate) fn v1_error(code: &'static str, message: impl Into<String>) -> ApiError {
    if code.ends_with("Exception") || code == "MessageRejected" {
        ApiError::modeled(code, message)
    } else {
        ApiError::new(400, code, message)
    }
}

/// Sets member `key` of an object (nothing, for a value that is not one).
pub(crate) fn put(v: &mut Value, key: &str, x: Value) {
    if let Some(o) = v.as_object_mut() {
        o.insert(key.to_owned(), x);
    }
}
