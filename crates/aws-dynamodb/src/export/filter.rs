//! An export's `FilterSpecification`: which items go in (a key condition on one partition, a filter), and which of their
//! attributes (a projection). The expressions read as `Query` reads them.

use aws_expr::{Cond, Item, Kind, Path, parse_condition, parse_key_condition};
use aws_wire::ApiError;
use serde_json::Value as Json;

use crate::condition::{narrowed, projection, used};
use crate::meta::Table;
use crate::req::{Exprs, finish, inv, str_of};

/// A filter specification, read.
pub(super) struct Filter {
    key: Option<Cond>,
    filter: Option<Cond>,
    projection: Option<Vec<Path>>,
}

impl Filter {
    /// The request's `FilterSpecification`, if it has one.
    pub(super) fn of(body: &Json, t: &Table) -> Result<Option<Self>, ApiError> {
        let Some(spec) = body.get("FilterSpecification") else {
            return Ok(None);
        };
        let ex = Exprs::of(spec)?;
        let mut scope = ex.scope();
        let key = match str_of(spec, "KeyConditionExpression") {
            Some(text) => {
                let hash_ty = t.hash.ty.to_string();
                let range_ty = t.range.as_ref().map(|r| r.ty.to_string());
                let range = t
                    .range
                    .as_ref()
                    .zip(range_ty.as_deref())
                    .map(|(r, ty)| (r.name.as_str(), ty));
                // Read as a key condition first, for its rules (one partition, the sort key compared once), then as a test.
                parse_key_condition(text, &mut scope, (&t.hash.name, &hash_ty), range)
                    .map_err(inv)?;
                Some(parse_condition(text, Kind::KeyCondition, &mut scope).map_err(inv)?)
            }
            None => None,
        };
        let filter = match str_of(spec, "FilterExpression") {
            Some(text) => Some(parse_condition(text, Kind::Filter, &mut scope).map_err(inv)?),
            None => None,
        };
        if key.is_some() {
            crate::query::forbid_key_filter(
                filter.as_ref(),
                &std::iter::once(&t.hash)
                    .chain(t.range.as_ref())
                    .collect::<Vec<_>>(),
            )?;
        }
        let projection = projection(spec, &mut scope)?;
        let labels = used(
            spec,
            &[
                "KeyConditionExpression",
                "FilterExpression",
                "ProjectionExpression",
            ],
        );
        finish(&scope, &labels, "FilterExpression")?;
        Ok(Some(Self {
            key,
            filter,
            projection,
        }))
    }

    /// Whether an item goes in.
    pub(super) fn keeps(&self, item: &Item) -> bool {
        self.key.as_ref().is_none_or(|c| c.eval(item))
            && self.filter.as_ref().is_none_or(|c| c.eval(item))
    }

    /// The attributes of an item that go in.
    pub(super) fn shape(&self, item: &Item) -> Item {
        narrowed(item, self.projection.as_deref())
    }
}
