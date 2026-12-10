//! What is held, for a reader outside the gateway: the console lists a service's held resources apart from its live ones, so a
//! developer sees what a Terraform apply made that nothing runs.

use serde_json::{Map, Value};

use super::book::{Book, SEP};

/// One held resource, as a list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub account: String,
    pub region: String,
    /// The API's SDK id (`SSM`, `CloudWatch Logs`).
    pub api: String,
    /// What it is, as the operation that made it names it (`MaintenanceWindow`, `DeliverySource`).
    pub family: String,
    /// Its name, or the key it was made under when it was given none.
    pub name: String,
    /// Its ARN, when it has one.
    pub arn: Option<String>,
    /// Its own id (`WindowId`, `AssociationId`), when it has one and it is not its name.
    pub id: Option<String>,
    /// The operation that made it (`CreateMaintenanceWindow`).
    pub made_by: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

/// The member a record keeps the operation that made it under (no AWS member has the name).
pub(super) const MADE_BY: &str = "doze:op";

/// Every resource in `book`, in key order (by account, region, API, family, then name). Tags kept for held resources are not
/// resources and are left out.
pub(super) fn all(book: &Book) -> Vec<Kept> {
    book.scan("")
        .filter_map(|(key, held)| {
            let mut parts = key.split(SEP);
            let (account, region, api, family) =
                (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
            if family.starts_with('#') {
                return None;
            }
            let rec = held.fields();
            let name = text(&rec, super::engine::SEED)
                .unwrap_or_else(|| parts.collect::<Vec<_>>().join(""));
            Some(Kept {
                account: account.to_owned(),
                region: region.to_owned(),
                api: api.to_owned(),
                family: family.to_owned(),
                arn: ending(&rec, &["Arn", "ARN", "arn"]),
                id: ending(&rec, &["Id"]).filter(|id| *id != name),
                made_by: text(&rec, MADE_BY),
                name,
                created_ms: held.created_ms,
                updated_ms: held.updated_ms,
            })
        })
        .collect()
}

fn text(rec: &Map<String, Value>, member: &str) -> Option<String> {
    rec.get(member).and_then(Value::as_str).map(str::to_owned)
}

/// The first string member whose name ends with one of `suffixes`.
fn ending(rec: &Map<String, Value>, suffixes: &[&str]) -> Option<String> {
    rec.iter()
        .filter(|(k, _)| suffixes.iter().any(|s| k.ends_with(s)))
        .find_map(|(_, v)| v.as_str().map(str::to_owned))
}
