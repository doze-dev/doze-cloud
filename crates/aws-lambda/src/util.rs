//! Small helpers of the whole crate: a service directory's region, and JSON numbers and members.

use std::path::Path;

use serde_json::Value;

use crate::HOME_REGION;

/// The region a service directory is for: `regions/<region>` below the service's own, or the home region.
pub(crate) fn region_of(dir: &Path) -> String {
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(HOME_REGION);
    let in_regions = dir
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|p| p == "regions");
    if in_regions {
        name.to_owned()
    } else {
        HOME_REGION.to_owned()
    }
}

/// The JSON `Value` of a number as the integer it is, for the sake of callers that compare.
pub(crate) fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))
}

/// Sets a member of a JSON object (a value that is not one is left as it is).
pub(crate) fn set(v: &mut Value, key: &str, value: Value) {
    if let Some(o) = v.as_object_mut() {
        o.insert(key.to_owned(), value);
    }
}
