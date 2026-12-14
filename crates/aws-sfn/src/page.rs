//! Paging a list: where a page starts (`nextToken`), how long it is (`maxResults`), and the token for the next.

use aws_wire::ApiError;
use aws_wire::input::In;

/// The token for the page that starts at `at`.
pub(crate) fn token(at: usize) -> String {
    format!("doze-{at}")
}

/// The paging position of `nextToken`, or 0.
pub(crate) fn page_from(r: &In<'_>) -> Result<usize, ApiError> {
    match r.opt("nextToken") {
        None | Some("") => Ok(0),
        Some(t) => t
            .strip_prefix("doze-")
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| ApiError::modeled("InvalidToken", format!("Invalid Token: '{t}'"))),
    }
}

/// `maxResults`, 0 meaning the service's default.
pub(crate) fn page_size(r: &In<'_>, default: usize) -> usize {
    match r.int("maxResults") {
        Some(n) if n > 0 => usize::try_from(n).unwrap_or(default).min(1000),
        _ => default,
    }
}
