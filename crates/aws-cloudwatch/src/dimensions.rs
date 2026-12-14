//! A metric's dimensions: read as pairs sorted by name, and written as the list an answer carries.

use serde_json::Value;

/// A `Dimensions` list as sorted (name, value) pairs.
pub(crate) fn dimensions(v: Option<&Value>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = v
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|d| {
                    let get = |k: &str| {
                        d.get(k)
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned()
                    };
                    (get("Name"), get("Value"))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// A `Dimensions` list from sorted pairs.
pub(crate) fn dimension_list(dims: &[(String, String)]) -> Value {
    Value::Array(
        dims.iter()
            .map(|(n, v)| serde_json::json!({"Name": n, "Value": v}))
            .collect(),
    )
}

/// The `Dimensions` member of a request (or of one of its data points), as pairs sorted by name.
pub(crate) fn of(r: &aws_wire::input::In<'_>) -> Vec<(String, String)> {
    dimensions(r.json("Dimensions").as_ref())
}
