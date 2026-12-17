//! How each API words a request its model refuses: v1 as `ValidationError`, v2 as `BadRequestException` with the member's path,
//! neither repeating the value, and v2 with words of its own for a few members.

use aws_schema::json::Violation;
use aws_schema::patterns::Patterns;
use aws_schema::tables::Tables;
use aws_wire::ApiError;
use aws_wire::located::{enum_order, place};
use aws_wire::service::default_invalid;

/// The member that broke a constraint, and the value it was given. `None` for a request that fails another way.
fn constraint(violation: &Violation) -> Option<(u32, Option<&str>)> {
    match violation {
        Violation::Length { member, value }
        | Violation::Range { member, value }
        | Violation::Pattern { member, value }
        | Violation::Enum { member, value } => Some((*member, value.as_deref())),
        _ => None,
    }
}

/// v1's answer.
pub(crate) fn v1(violation: &Violation) -> ApiError {
    let error = default_invalid(&aws_model_ses::tables::TABLES, violation);
    if constraint(violation).is_none() {
        return error;
    }
    ApiError::new(400, "ValidationError", without_value(&error.message))
}

/// v2's answer. `body` is the request as it was decoded, where the member's path is read from.
pub(crate) fn v2(patterns: &Patterns, violation: &Violation, body: Option<&str>) -> ApiError {
    let tables = &aws_model_sesv2::tables::TABLES;
    let error = default_invalid(tables, violation);
    let name = |ix: u32| tables.member(ix).map_or("", |m| m.name);
    if let Violation::Missing { member, .. } = violation
        && name(*member) == "TagKeys"
    {
        return ApiError::new(400, "ValidationException", "");
    }
    let Some((member, value)) = constraint(violation) else {
        return error;
    };
    let mut placed = match body {
        Some(body) => at_its_path(tables, patterns, error, body, violation),
        None => error,
    };
    let path = path_of(&placed.message);
    let message = if path.contains("matchingEventTypes") {
        "The event destination contains an invalid event type.".to_owned()
    } else if path.ends_with("dimensionValueSource") {
        "invalid CloudWatch dimension source".to_owned()
    } else if path.contains("uppressedReasons") {
        format!(
            "Reason {} is invalid, must be one of [BOUNCE, COMPLAINT].",
            value.unwrap_or("null")
        )
    } else {
        // This one enum is printed in the model's order, not the reverse of it.
        if name(member) == "NextSigningKeyLength"
            && let Some(cons) = tables.member(member).and_then(|m| tables.cons(m.cons))
        {
            placed = enum_order(placed, &tables.enum_values(cons.enum_set));
        }
        without_value(&placed.message)
    };
    ApiError::modeled("BadRequestException", message)
}

/// `error` naming the member by its path in the input (`deliveryOptions.tlsPolicy`). A member belongs to one structure, so the
/// first operation whose input holds it at a path below the top is the one that says where it is.
fn at_its_path(
    tables: &Tables,
    patterns: &Patterns,
    error: ApiError,
    body: &str,
    violation: &Violation,
) -> ApiError {
    let shapes = (0..)
        .map_while(|op| tables.op(op))
        .filter_map(|op| op.input);
    for shape in shapes {
        let placed = place(error.clone(), tables, patterns, shape, body, violation);
        if placed.message != error.message {
            return placed;
        }
    }
    error
}

/// The path a constraint message names, or nothing.
fn path_of(message: &str) -> String {
    let after = message.split_once("' at '").map_or("", |(_, rest)| rest);
    after.split('\'').next().unwrap_or_default().to_owned()
}

/// `Value 'x' at 'member' ...` as `Value at 'member' ...`.
fn without_value(message: &str) -> String {
    let (Some(start), Some(end)) = (message.find("Value '"), message.find("' at '")) else {
        return message.to_owned();
    };
    let (head, tail) = (
        message.get(..start).unwrap_or_default(),
        message.get(end + 1..).unwrap_or_default(),
    );
    format!("{head}Value{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_value_is_left_out() {
        assert_eq!(
            without_value("1 validation error detected: Value 'it's' at 'a.b' failed"),
            "1 validation error detected: Value at 'a.b' failed"
        );
        assert_eq!(without_value("Unable to parse."), "Unable to parse.");
    }
}
