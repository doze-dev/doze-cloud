//! Vector indexes: made by `CreateTable` (`VectorIndexes`), `UpdateTable` (`VectorIndexUpdates`), an import's table parameters
//! and a restore (kept from the source, or `VectorIndexOverride`), shown by `DescribeTable` and in a backup's features, and searched
//! by `SearchVectors` (`vector_search.rs`).
//!
//! Nothing is filed for a vector index: a search reads the table's items and keeps the nearest (an exact search, not an
//! approximate one), so an index costs no memory and no disk. Its state goes `CREATING` to `ACTIVE` when its window passes, as a
//! global index's does, and `DELETING` to gone.
//!
//! The rules are the model's (the distance functions, the dimension count shared by indexes of one attribute, the search
//! schema's roles); the refusals' wording is `(memory)`: no recording reaches them yet.

use std::collections::{BTreeMap, BTreeSet};

use aws_wire::ApiError;
use serde_json::{Value as Json, json};

use crate::core::{Core, Cx};
use crate::describe::{Shape, projection};
use crate::meta::{Metric, SearchKey, SearchRole, Status, Table, VectorIndex};
use crate::req::{array_of, bad_param, int_of, set, str_of, table_arn, validation};

/// The most dimensions a vector has: the model's bound on `SearchVector`'s length.
pub(crate) const MAX_DIMENSIONS: i64 = 4096;

/// A vector index from its request form (`VectorIndex` or `CreateVectorIndexAction`), `CREATING` until `until_ms`.
pub(crate) fn vector_index(
    e: &Json,
    defs: &BTreeMap<String, char>,
    until_ms: i64,
) -> Result<VectorIndex, ApiError> {
    let name = str_of(e, "IndexName").unwrap_or_default().to_owned();
    crate::schema::check_index_name(&name)?;
    let attribute = e
        .get("VectorAttribute")
        .and_then(|v| str_of(v, "AttributeName"))
        .unwrap_or_default()
        .to_owned();
    if attribute.is_empty() {
        return Err(validation(format!(
            "One or more parameter values were invalid: VectorAttribute is required for vector index {name}"
        )));
    }
    let dimensions = int_of(e, "Dimensions").unwrap_or(0);
    if !(1..=MAX_DIMENSIONS).contains(&dimensions) {
        return Err(validation(format!(
            "One or more parameter values were invalid: Dimensions must be between 1 and {MAX_DIMENSIONS} for vector index {name}"
        )));
    }
    let metric = match str_of(e, "DistanceFunction") {
        Some("COSINE") => Metric::Cosine,
        Some("EUCLIDEAN") => Metric::Euclidean,
        Some("DOT_PRODUCT") => Metric::DotProduct,
        _ => {
            return Err(validation(
                "One or more parameter values were invalid: DistanceFunction must be one of COSINE, EUCLIDEAN, DOT_PRODUCT",
            ));
        }
    };
    let search = search_schema(e, defs, &attribute, &name)?;
    Ok(VectorIndex {
        projection: crate::schema::projection(e.get("Projection"), &name)?,
        name,
        attribute,
        dimensions: u32::try_from(dimensions).unwrap_or(1),
        metric,
        search,
        status: Status::Creating,
        status_until_ms: until_ms,
    })
}

fn search_schema(
    e: &Json,
    defs: &BTreeMap<String, char>,
    attribute: &str,
    index: &str,
) -> Result<Vec<SearchKey>, ApiError> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for s in array_of(e, "SearchSchema") {
        let name = str_of(s, "AttributeName").unwrap_or_default();
        let role = match str_of(s, "SearchSchemaElementType") {
            Some("HASH") => SearchRole::Hash,
            Some("INLINE_FILTER") => SearchRole::InlineFilter,
            _ => {
                return Err(validation(
                    "One or more parameter values were invalid: SearchSchemaElementType must be HASH or INLINE_FILTER",
                ));
            }
        };
        if name.is_empty() || name == attribute || !seen.insert(name) {
            return Err(validation(format!(
                "One or more parameter values were invalid: the search schema of vector index {index} names {name:?} twice, or names its vector attribute"
            )));
        }
        out.push(SearchKey {
            name: name.to_owned(),
            role,
            ty: defs.get(name).copied(),
        });
    }
    Ok(out)
}

/// Every index name of the table is its own, and vector indexes of one attribute agree on their dimensions.
pub(crate) fn check_vectors(t: &Table) -> Result<(), ApiError> {
    let mut names = BTreeSet::new();
    let all = t
        .gsis
        .iter()
        .chain(&t.lsis)
        .map(|i| i.name.as_str())
        .chain(t.vectors.iter().map(|v| v.name.as_str()));
    for n in all {
        if !names.insert(n) {
            return Err(bad_param(&format!("Duplicate index name: {n}")));
        }
    }
    let mut dims: BTreeMap<&str, u32> = BTreeMap::new();
    for v in &t.vectors {
        if *dims.entry(&v.attribute).or_insert(v.dimensions) != v.dimensions {
            return Err(validation(format!(
                "One or more parameter values were invalid: every vector index of attribute {} must have the same number of dimensions",
                v.attribute
            )));
        }
    }
    Ok(())
}

/// The vector indexes of a request member (`VectorIndexes`, `VectorIndexOverride`), each `CREATING` until `until_ms`.
pub(crate) fn vector_indexes(
    body: &Json,
    member: &str,
    defs: &BTreeMap<String, char>,
    until_ms: i64,
) -> Result<Vec<VectorIndex>, ApiError> {
    array_of(body, member)
        .iter()
        .map(|e| vector_index(e, defs, until_ms))
        .collect()
}

impl Core {
    /// `VectorIndexUpdates`: create or delete one vector index. Returns whether anything changed.
    pub(crate) fn update_vectors(&self, t: &mut Table, cx: &Cx<'_>) -> Result<bool, ApiError> {
        let updates = array_of(&cx.body, "VectorIndexUpdates");
        if updates.is_empty() {
            return Ok(false);
        }
        if updates.len() > 1 {
            return Err(bad_param(
                "Only one vector index update is allowed per UpdateTable call",
            ));
        }
        let until = cx.now_ms + self.windows.update_ms;
        for u in updates {
            if let Some(c) = u.get("Create") {
                let mut defs = t.attribute_definitions();
                defs.extend(crate::schema::definitions(&cx.body)?);
                t.vectors.push(vector_index(c, &defs, until)?);
                check_vectors(t)?;
            } else if let Some(d) = u.get("Delete") {
                let name = str_of(d, "IndexName").unwrap_or_default();
                let v = t
                    .vectors
                    .iter_mut()
                    .find(|v| v.name == name && v.status != Status::Deleting)
                    .ok_or_else(|| {
                        ApiError::modeled(
                            "ResourceNotFoundException",
                            format!("Requested resource not found: Vector index: {name} not found"),
                        )
                    })?;
                v.status = Status::Deleting;
                v.status_until_ms = until;
            } else {
                return Err(validation(
                    "One or more parameter values were invalid: a VectorIndexUpdate needs Create or Delete",
                ));
            }
        }
        Ok(true)
    }
}

/// `VectorIndexes` of a table description.
pub(crate) fn describe(t: &Table, region: &str, account: &str, shape: Shape) -> Json {
    let arn = table_arn(region, account, &t.name);
    let list: Vec<Json> = t
        .vectors
        .iter()
        .map(|v| {
            let mut out = info(v);
            set(&mut out, "IndexStatus", json!(v.status.name()));
            if v.status == Status::Creating && shape != Shape::Create {
                set(&mut out, "Backfilling", json!(true));
            }
            // WHY: AWS refreshes these every six hours; nothing is filed for a vector index here, so there is nothing to count.
            set(&mut out, "IndexSizeBytes", json!(0));
            set(&mut out, "ItemCount", json!(0));
            set(
                &mut out,
                "IndexArn",
                json!(format!("{arn}/index/{}", v.name)),
            );
            out
        })
        .collect();
    Json::Array(list)
}

/// A vector index's settings: `VectorIndexInfo`, as a backup's features show it, and the start of its description.
pub(crate) fn info(v: &VectorIndex) -> Json {
    let mut out = json!({
        "IndexName": v.name,
        "VectorAttribute": {"AttributeName": v.attribute},
        "Projection": projection(&v.projection),
        "Dimensions": v.dimensions,
        "DistanceFunction": v.metric.name(),
    });
    if !v.search.is_empty() {
        let schema: Vec<Json> = v
            .search
            .iter()
            .map(|k| {
                let role = match k.role {
                    SearchRole::Hash => "HASH",
                    SearchRole::InlineFilter => "INLINE_FILTER",
                };
                json!({"AttributeName": k.name, "SearchSchemaElementType": role})
            })
            .collect();
        set(&mut out, "SearchSchema", Json::Array(schema));
    }
    out
}
