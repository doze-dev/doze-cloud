//! `SELECT ... ORDER BY`: the items the statement's scan finds, every page of it, put in the order of the key attributes named
//! (each ascending, or `DESC`), as DynamoDB orders key values: strings and binary by their bytes, numbers by value. `Limit` cuts the
//! ordered list, and `NextToken` carries on from where the last answer stopped.

use std::cmp::Ordering;

use aws_wire::ApiError;
use serde_json::{Value as Json, json};

use crate::core::{Core, Cx};

/// What a `NextToken` of an ordered read holds: how many ordered items were already answered.
const OFFSET: &str = "doze-ordered-offset";

/// An ordered read, planned.
pub(crate) struct Ordered {
    /// The scan, without `Limit` or a start key.
    pub(crate) body: Json,
    pub(crate) order: Vec<(String, bool)>,
    /// The `NextToken` given, read.
    pub(crate) start: Option<Json>,
    pub(crate) limit: Option<u64>,
}

/// An attribute's value as the bytes it sorts by (none when the item lacks it).
fn sort_bytes(item: &Json, name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(v) = item
        .get(name)
        .and_then(|j| aws_expr::Value::from_json(j).ok())
    {
        crate::keys::encode(&v, &mut out);
    }
    out
}

fn compare(a: &Json, b: &Json, order: &[(String, bool)]) -> Ordering {
    for (name, desc) in order {
        let o = sort_bytes(a, name).cmp(&sort_bytes(b, name));
        let o = if *desc { o.reverse() } else { o };
        if o != Ordering::Equal {
            return o;
        }
    }
    Ordering::Equal
}

impl Core {
    pub(super) fn run_ordered(&mut self, cx: &Cx<'_>, o: Ordered) -> Result<Json, ApiError> {
        let offset = match &o.start {
            None => 0,
            Some(t) => t
                .get(OFFSET)
                .and_then(Json::as_u64)
                .ok_or_else(|| crate::req::validation("Invalid NextToken"))?,
        };
        let mut items = Vec::new();
        let mut body = o.body.clone();
        let last_out = loop {
            let out = self.scan(&Cx {
                call: cx.call,
                body: body.clone(),
                now_ms: cx.now_ms,
            })?;
            items.extend(
                out.get("Items")
                    .and_then(Json::as_array)
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
            let Some(last) = out.get("LastEvaluatedKey").cloned() else {
                break out;
            };
            crate::req::set(&mut body, "ExclusiveStartKey", last);
        };
        items.sort_by(|a, b| compare(a, b, &o.order));
        let from = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(items.len());
        let take = o
            .limit
            .and_then(|l| usize::try_from(l).ok())
            .unwrap_or(usize::MAX);
        let end = from.saturating_add(take).min(items.len());
        let page: Vec<Json> = items
            .get(from..end)
            .map(<[Json]>::to_vec)
            .unwrap_or_default();
        let mut answer = json!({ "Items": page });
        if end < items.len() {
            let token = json!({ OFFSET: end });
            crate::req::set(
                &mut answer,
                "NextToken",
                json!(aws_core::base64::encode(token.to_string().as_bytes())),
            );
        }
        Ok(super::with_capacity(answer, &last_out))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    #[test]
    fn numbers_order_by_value_and_desc_reverses() {
        let mut items = [
            json!({"n": {"N": "10"}, "s": {"S": "b"}}),
            json!({"n": {"N": "9"}, "s": {"S": "a"}}),
            json!({"n": {"N": "-1"}, "s": {"S": "a"}}),
        ];
        items.sort_by(|a, b| compare(a, b, &[("n".into(), false)]));
        assert_eq!(items[0]["n"]["N"], "-1");
        assert_eq!(items[2]["n"]["N"], "10");
        items.sort_by(|a, b| compare(a, b, &[("s".into(), true), ("n".into(), false)]));
        assert_eq!(items[0]["s"]["S"], "b");
        assert_eq!(items[1]["n"]["N"], "-1");
    }
}
