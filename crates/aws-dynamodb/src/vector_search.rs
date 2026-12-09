//! `SearchVectors`: an exact nearest-neighbour search over a vector index. The table's items are read in key order, each one whose
//! vector attribute is a list of `Dimensions` numbers is scored against the search vector, and only the best `TopK` are kept (a
//! bounded heap of scores and keys, so a search of any table holds `TopK` entries); those items are read again and shaped by the
//! index's projection. An item without a usable vector is not in the index, as an item without a key attribute is not in a global
//! secondary index.
//!
//! Scores are the model's: `COSINE` is one minus the cosine similarity (0 identical, 2 opposite) and `EUCLIDEAN` the distance,
//! lowest first; `DOT_PRODUCT` the dot product, highest first. Each element is read as a 32-bit float, as the model says. The model
//! has no pagination for the operation, and none is served. The refusals' wording is `(memory)`.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use aws_expr::{Cmp, Cond, Item, Kind, Operand, Path, Value, item_to_json, parse_condition};
use aws_wire::ApiError;
use serde_json::{Value as Json, json};

use crate::condition::{narrowed, projection, used};
use crate::core::{Core, Cx};
use crate::disk::Flow;
use crate::keys::{self, Space};
use crate::meta::{Metric, Projection, SearchRole, Status, Table, VectorIndex};
use crate::req::{Exprs, finish, int_of, inv, str_of, validation};
use crate::stage::{decode_item, item_key, key_of};

/// A kept result: its score, ordered so the heap's top is the worst kept, and the item's primary key bytes.
#[derive(Debug, PartialEq)]
struct Kept {
    /// Lower is better (a dot product is kept negated).
    rank: f64,
    pk: Vec<u8>,
}

impl Eq for Kept {}

impl PartialOrd for Kept {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Kept {
    fn cmp(&self, other: &Self) -> Ordering {
        self.rank
            .total_cmp(&other.rank)
            .then_with(|| self.pk.cmp(&other.pk))
    }
}

/// A search, checked.
struct Search {
    t: Table,
    v: VectorIndex,
    query: Vec<f32>,
    top: usize,
    filter: Option<Cond>,
    proj: Option<Vec<Path>>,
}

impl Core {
    pub(crate) fn search_vectors(&mut self, cx: &Cx<'_>) -> Result<Json, ApiError> {
        let s = self.plan_search(cx)?;
        let mut heap: BinaryHeap<Kept> = BinaryHeap::new();
        let mut failure = None;
        self.disk
            .scan(
                Space::Items,
                &s.t.id,
                &keys::prefix_end(&s.t.id),
                false,
                |k, bytes| {
                    let item = match decode_item(bytes) {
                        Ok(i) => i,
                        Err(e) => {
                            failure = Some(e);
                            return Flow::Stop;
                        }
                    };
                    if let Some(rank) = rank_of(&s, &item) {
                        let pk = k.get(s.t.id.len()..).unwrap_or_default().to_vec();
                        heap.push(Kept { rank, pk });
                        if heap.len() > s.top {
                            heap.pop();
                        }
                    }
                    Flow::Continue
                },
            )
            .map_err(|e| ApiError::internal(e.to_string()))?;
        if let Some(e) = failure {
            return Err(e);
        }
        let mut results = Vec::new();
        for kept in heap.into_sorted_vec() {
            let Some(item) = self.read_item(&item_key(&s.t, &kept.pk))? else {
                continue;
            };
            let shown = narrowed(&projected(&s.t, &s.v, &item), s.proj.as_deref());
            let score = if s.v.metric == Metric::DotProduct {
                -kept.rank
            } else {
                kept.rank
            };
            results.push(json!({"Item": item_to_json(&shown), "Score": score}));
        }
        Ok(json!({ "SearchResults": results }))
    }

    fn plan_search(&self, cx: &Cx<'_>) -> Result<Search, ApiError> {
        let t = self.table(&cx.table_name("TableName")?)?;
        let name = str_of(&cx.body, "IndexName").unwrap_or_default();
        let v = t.vector(name).cloned().ok_or_else(|| {
            ApiError::modeled(
                "ResourceNotFoundException",
                format!("Requested resource not found: Vector index: {name} not found"),
            )
        })?;
        if v.status != Status::Active {
            return Err(validation(format!(
                "Vector index {name} is not ACTIVE: its status is {}",
                v.status.name()
            )));
        }
        let query = search_vector(&cx.body, &v)?;
        let top = int_of(&cx.body, "TopK")
            .and_then(|k| usize::try_from(k).ok())
            .filter(|k| *k >= 1)
            .ok_or_else(|| validation("TopK must be at least 1"))?;
        let ex = Exprs::of(&cx.body)?;
        let mut scope = ex.scope();
        let filter = match str_of(&cx.body, "SearchConditionExpression") {
            Some(text) => Some(parse_condition(text, Kind::Filter, &mut scope).map_err(inv)?),
            None => None,
        };
        check_condition(&v, filter.as_ref())?;
        let proj = projection(&cx.body, &mut scope)?;
        let labels = used(
            &cx.body,
            &["SearchConditionExpression", "ProjectionExpression"],
        );
        finish(&scope, &labels, "SearchConditionExpression")?;
        Ok(Search {
            t,
            v,
            query,
            top,
            filter,
            proj,
        })
    }
}

/// `SearchVector`: as many numbers as the index has dimensions, each a finite 32-bit float.
fn search_vector(body: &Json, v: &VectorIndex) -> Result<Vec<f32>, ApiError> {
    let list = body
        .get("SearchVector")
        .and_then(Json::as_array)
        .cloned()
        .unwrap_or_default();
    if list.len() != v.dimensions as usize {
        return Err(validation(format!(
            "The search vector has {} dimensions; vector index {} has {}",
            list.len(),
            v.name,
            v.dimensions
        )));
    }
    let numbers: Option<Vec<f32>> = list
        .iter()
        .map(|e| {
            str_of(e, "N")
                .and_then(|n| n.trim().parse::<f32>().ok())
                .filter(|f| f.is_finite())
        })
        .collect();
    let numbers = numbers.ok_or_else(|| {
        validation(
            "Each element of the search vector must be a number (N) that fits a 32-bit float",
        )
    })?;
    if v.metric == Metric::Cosine && numbers.iter().all(|f| *f == 0.0) {
        return Err(validation(
            "The search vector cannot be all zeros for a vector index whose distance function is COSINE",
        ));
    }
    Ok(numbers)
}

/// The condition may name only the search schema's attributes, a partition (`HASH`) only with `=`, and must hold every partition
/// equal to a value.
fn check_condition(v: &VectorIndex, cond: Option<&Cond>) -> Result<(), ApiError> {
    let hashes: Vec<&str> = v
        .search
        .iter()
        .filter(|k| k.role == SearchRole::Hash)
        .map(|k| k.name.as_str())
        .collect();
    if let Some(c) = cond {
        if let Some(r) = c
            .roots()
            .into_iter()
            .find(|r| !v.search.iter().any(|k| k.name == *r))
        {
            return Err(validation(format!(
                "SearchConditionExpression can only name attributes of the search schema of vector index {}: {r}",
                v.name
            )));
        }
        if let Some(h) = hashes.iter().find(|h| hash_misused(c, h)) {
            return Err(validation(format!(
                "Only the equality operator (=) is supported for the HASH attribute {h} of the search schema"
            )));
        }
    }
    for h in &hashes {
        if !cond.is_some_and(|c| fixes(c, h)) {
            return Err(validation(format!(
                "SearchConditionExpression must give the value of the HASH attribute {h} of vector index {}",
                v.name
            )));
        }
    }
    Ok(())
}

fn names(o: &Operand, attr: &str) -> bool {
    matches!(o, Operand::Path(p) if p.root() == attr)
        || matches!(o, Operand::Size(p) if p.root() == attr)
}

/// Whether `attr` appears anywhere but in `attr = :value`.
fn hash_misused(c: &Cond, attr: &str) -> bool {
    match c {
        Cond::And(a, b) | Cond::Or(a, b) => hash_misused(a, attr) || hash_misused(b, attr),
        Cond::Not(a) => hash_misused(a, attr),
        Cond::Cmp(Cmp::Eq, Operand::Path(p), Operand::Value(_))
        | Cond::Cmp(Cmp::Eq, Operand::Value(_), Operand::Path(p)) => {
            p.root() == attr && p.0.len() != 1
        }
        Cond::Cmp(_, a, b) => names(a, attr) || names(b, attr),
        Cond::Between(a, b, c) => [a, b, c].into_iter().any(|o| names(o, attr)),
        Cond::In(a, rest) => std::iter::once(a).chain(rest).any(|o| names(o, attr)),
        Cond::Func(_, args) => args.iter().any(|o| names(o, attr)),
    }
}

/// Whether the condition holds `attr` equal to a value in every case: an equality on it, joined by `AND` to the rest.
fn fixes(c: &Cond, attr: &str) -> bool {
    match c {
        Cond::And(a, b) => fixes(a, attr) || fixes(b, attr),
        Cond::Cmp(Cmp::Eq, Operand::Path(p), Operand::Value(_))
        | Cond::Cmp(Cmp::Eq, Operand::Value(_), Operand::Path(p)) => p.root() == attr,
        _ => false,
    }
}

/// The rank of an item (lower is nearer), or `None` when it is not in the index or the condition turns it away.
fn rank_of(s: &Search, item: &Item) -> Option<f64> {
    let Value::L(list) = item.get(&s.v.attribute)? else {
        return None;
    };
    if list.len() != s.query.len() {
        return None;
    }
    if s.filter.as_ref().is_some_and(|f| !f.eval(item)) {
        return None;
    }
    let mut dot = 0.0_f64;
    let (mut qq, mut vv, mut dd) = (0.0_f64, 0.0_f64, 0.0_f64);
    for (q, e) in s.query.iter().zip(list) {
        let Value::N(n) = e else { return None };
        let x = f64::from(
            n.to_string()
                .parse::<f32>()
                .ok()
                .filter(|f| f.is_finite())?,
        );
        let q = f64::from(*q);
        dot += q * x;
        qq += q * q;
        vv += x * x;
        dd += (q - x) * (q - x);
    }
    match s.v.metric {
        Metric::Euclidean => Some(dd.sqrt()),
        Metric::DotProduct => Some(-dot),
        Metric::Cosine if vv == 0.0 => None,
        Metric::Cosine => Some(1.0 - dot / (qq.sqrt() * vv.sqrt())),
    }
}

/// What the vector index holds of an item: all of it, or its table key, its search schema attributes, its vector and the
/// attributes the projection names.
fn projected(t: &Table, v: &VectorIndex, item: &Item) -> Item {
    let names: &[String] = match &v.projection {
        Projection::All => return item.clone(),
        Projection::KeysOnly => &[],
        Projection::Include(n) => n,
    };
    let mut out = key_of(t, item);
    let kept = v
        .search
        .iter()
        .map(|k| &k.name)
        .chain(std::iter::once(&v.attribute))
        .chain(names);
    for n in kept {
        if let Some(x) = item.get(n) {
            out.insert(n.clone(), x.clone());
        }
    }
    out
}
