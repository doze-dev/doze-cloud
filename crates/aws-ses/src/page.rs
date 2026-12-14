//! A page of a list, from the offset a `NextToken` holds.

use aws_wire::ApiError;

use crate::api::Api;
use crate::errors::invalid;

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
