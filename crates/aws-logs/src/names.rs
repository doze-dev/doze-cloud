//! The log group a request names: `logGroupName`, or `logGroupIdentifier` (a name or an ARN).

use aws_wire::input::In;

/// The name in a log group name or ARN (`arn:aws:logs:r:a:log-group:NAME[:*]`).
pub(crate) fn name_of_identifier(id: &str) -> String {
    match id.split_once(":log-group:") {
        Some((_, rest)) => rest.strip_suffix(":*").unwrap_or(rest).to_owned(),
        None => id.to_owned(),
    }
}

/// The log group the request names: `logGroupName`, or `logGroupIdentifier` (a name or an ARN).
pub(crate) fn group_name(r: &In<'_>) -> Option<String> {
    r.opt("logGroupName")
        .map(str::to_owned)
        .or_else(|| r.opt("logGroupIdentifier").map(name_of_identifier))
}
