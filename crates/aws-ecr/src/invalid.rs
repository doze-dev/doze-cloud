//! A request that fails its model's checks, answered as ECR answers it (recorded 2026-12-17): `InvalidParameterException`, naming
//! the member by its way down the request and the constraint it broke, without the value that broke it. A value in a list of
//! scalars is answered for the list, with the constraint wrapped as the member's. The patterns, bounds and enum values are the
//! model's; only the order two enum sets are printed in is kept here. A missing member and a range are worded after the recorded
//! sentences and not recorded themselves.

use aws_model_ecr::tables::TABLES;
use aws_schema::json::Violation;
use aws_schema::tables::{ConsRef, MemberRef, RangeRef};
use aws_wire::ApiError;
use serde_json::Value;

use crate::errors::constraint;

/// The value sets ECR printed in an order that is not the model's (tag mutability, encryption type).
const PRINTED: &[&[&str]] = &[
    &[
        "IMMUTABLE",
        "MUTABLE",
        "MUTABLE_WITH_EXCLUSION",
        "IMMUTABLE_WITH_EXCLUSION",
    ],
    &["AES256", "KMS_DSSE", "KMS"],
];

/// The answer to `violation` in the request `body` (empty when the caller has none: members are then named alone).
pub(crate) fn answer(violation: &Violation, body: &str) -> ApiError {
    let (ix, value) = match violation {
        Violation::Length { member, value }
        | Violation::Range { member, value }
        | Violation::Pattern { member, value }
        | Violation::Enum { member, value } => (*member, value.as_deref()),
        Violation::Missing { member, .. } => (*member, None),
        other => return aws_wire::service::default_invalid(&TABLES, other),
    };
    let Some(m) = TABLES.member(ix) else {
        return aws_wire::service::default_invalid(&TABLES, violation);
    };
    let body: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let found = locate(&body, "", &m, value);
    let (at, in_list) = found.map_or_else(|| (m.wire.to_owned(), false), |f| (f.at, f.in_list));
    let cons = TABLES.cons(m.cons);
    let must = match (violation, cons) {
        (Violation::Missing { .. }, _) => "Member must not be null".to_owned(),
        (Violation::Enum { .. }, Some(c)) => {
            format!("Member must satisfy enum value set: [{}]", values(&c))
        }
        (_, Some(c)) => {
            let rule = rule(violation, &c, value);
            match (in_list, violation) {
                (true, Violation::Pattern { .. }) => format!(
                    "Member must satisfy constraint: [Member must satisfy regular expression pattern: {}]",
                    pattern(&c)
                ),
                (true, _) => format!("Member must satisfy constraint: [Member {rule}]"),
                (false, _) => rule,
            }
        }
        (_, None) => return aws_wire::service::default_invalid(&TABLES, violation),
    };
    constraint(&at, &must)
}

/// The pattern as ECR prints it: without the anchors the tables add, and with a slash unescaped.
fn pattern(c: &ConsRef<'_>) -> String {
    c.pattern
        .unwrap_or_default()
        .trim_start_matches('^')
        .trim_end_matches('$')
        .replace("\\/", "/")
}

fn values(c: &ConsRef<'_>) -> String {
    let mut values = TABLES.enum_values(c.enum_set);
    let printed = PRINTED
        .iter()
        .find(|p| p.len() == values.len() && p.iter().all(|v| values.contains(v)));
    match printed {
        Some(p) => p.join(", "),
        None => {
            values.reverse();
            values.join(", ")
        }
    }
}

/// `must have length less than or equal to 256`: the constraint, in ECR's words.
fn rule(violation: &Violation, c: &ConsRef<'_>, value: Option<&str>) -> String {
    let as_float = |n: i64| n.to_string().parse::<f64>().unwrap_or_default();
    let (what, actual, low, high) = match (violation, c.range) {
        (Violation::Pattern { .. }, _) => {
            return format!("must satisfy regular expression '{}'", pattern(c));
        }
        (Violation::Range { .. }, Some(RangeRef::Int(low, high))) => (
            "value",
            value.and_then(|v| v.parse().ok()),
            low.map(as_float),
            high.map(as_float),
        ),
        (Violation::Range { .. }, Some(RangeRef::Float(low, high))) => {
            ("value", value.and_then(|v| v.parse().ok()), low, high)
        }
        _ => (
            "length",
            value.and_then(|v| v.chars().count().to_string().parse::<f64>().ok()),
            c.len_min.and_then(|n| n.to_string().parse().ok()),
            c.len_max.and_then(|n| n.to_string().parse().ok()),
        ),
    };
    match (low.filter(|l| actual.is_some_and(|a| a < *l)), high, low) {
        (Some(l), _, _) | (None, None, Some(l)) => {
            format!("must have {what} greater than or equal to {l}")
        }
        (None, Some(h), _) => format!("must have {what} less than or equal to {h}"),
        (None, None, None) => format!("must have a valid {what}"),
    }
}

/// Where in the request a member sits.
struct Found {
    /// `encryptionConfiguration.encryptionType`.
    at: String,
    /// The value is one of a list of scalars, and `at` names the list.
    in_list: bool,
}

/// The first place under `v` that holds member `m` with `value` (any value, for one that is not a scalar).
fn locate(v: &Value, prefix: &str, m: &MemberRef<'_>, value: Option<&str>) -> Option<Found> {
    let is = |x: &Value| match (value, x) {
        (None, _) => true,
        (Some(want), Value::String(s)) => s == want,
        (Some(want), Value::Number(n)) => n.to_string() == want,
        _ => false,
    };
    for (key, x) in v.as_object()? {
        let at = format!("{prefix}{key}");
        if key == m.wire && is(x) {
            return Some(Found { at, in_list: false });
        }
        match x {
            Value::Array(items) => {
                if m.wire == "member" && items.iter().any(|i| !i.is_object() && is(i)) {
                    return Some(Found { at, in_list: true });
                }
                for (n, item) in items.iter().enumerate() {
                    let inner = format!("{at}.{}.member.", n + 1);
                    if let Some(found) = locate(item, &inner, m, value) {
                        return Some(found);
                    }
                }
            }
            Value::Object(_) => {
                if let Some(found) = locate(x, &format!("{at}."), m, value) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}
