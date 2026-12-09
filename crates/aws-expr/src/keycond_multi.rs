//! The key condition of a query on a global secondary index whose key has several partition or sort attributes (a multi-attribute
//! key): an equality on every partition attribute, and conditions on the sort attributes taken left to right, with no gap, every
//! one but the last an equality.
//!
//! The rules are the developer guide's ("you must specify all partition key attributes using equality conditions", "you cannot skip
//! attributes in the middle", "inequality conditions ... must be the last condition"); the refusals' wording is `(memory)` but for
//! "Query key condition not supported", which the guide's own example shows.

use crate::Invalid;
use crate::ast::Cond;
use crate::keycond::{Range, check_type, term, unsupported};
use crate::parse_cond::parse_condition;
use crate::scope::{Kind, Scope};
use crate::value::Value;

/// A parsed multi-attribute key condition.
#[derive(Clone, Debug, PartialEq)]
pub struct MultiKeyCondition {
    /// The value of each partition attribute, in the key schema's order.
    pub hash: Vec<Value>,
    /// The values of the leading sort attributes held equal, before the last condition.
    pub sort_eq: Vec<Value>,
    /// The condition on the sort attribute after those (`sort_eq.len()`), if any.
    pub range: Option<Range>,
}

/// Reads and checks a key condition against the partition attributes `hash` and the sort attributes `range`, each a name and
/// its scalar type (`S`, `N` or `B`), in the key schema's order.
///
/// # Errors
/// The refusal of the text or of what it asks.
pub fn parse_multi_key_condition(
    text: &str,
    scope: &mut Scope<'_>,
    hash: &[(&str, &str)],
    range: &[(&str, &str)],
) -> Result<MultiKeyCondition, Invalid> {
    let cond = parse_condition(text, Kind::KeyCondition, scope)?;
    let mut terms = Vec::new();
    flatten(cond, &mut terms);
    let mut hash_values: Vec<Option<Value>> = vec![None; hash.len()];
    let mut sort: Vec<Option<Range>> = vec![None; range.len()];
    for t in terms {
        let (name, r) = term(t)?;
        if let Some(at) = hash.iter().position(|(n, _)| *n == name) {
            let Range::Eq(v) = r else {
                return Err(unsupported());
            };
            check_type(&Range::Eq(v.clone()), hash.get(at).map_or("", |h| h.1))?;
            place(hash_values.get_mut(at), v)?;
        } else if let Some(at) = range.iter().position(|(n, _)| *n == name) {
            check_type(&r, range.get(at).map_or("", |s| s.1))?;
            place(sort.get_mut(at), r)?;
        } else {
            return Err(unsupported());
        }
    }
    let mut hash_out = Vec::new();
    for (value, (name, _)) in hash_values.into_iter().zip(hash) {
        hash_out.push(value.ok_or_else(|| {
            Invalid(format!("Query condition missed key schema element: {name}"))
        })?);
    }
    let given = sort.iter().take_while(|s| s.is_some()).count();
    // A gap: a condition on a sort attribute after one with none.
    if sort.iter().skip(given).any(Option::is_some) {
        return Err(unsupported());
    }
    let mut conds: Vec<Range> = sort.into_iter().flatten().collect();
    let last = conds.pop();
    let mut sort_eq = Vec::new();
    for c in conds {
        // Only the last condition may be other than an equality.
        let Range::Eq(v) = c else {
            return Err(unsupported());
        };
        sort_eq.push(v);
    }
    Ok(MultiKeyCondition {
        hash: hash_out,
        sort_eq,
        range: last,
    })
}

fn flatten(c: Cond, out: &mut Vec<Cond>) {
    match c {
        Cond::And(a, b) => {
            flatten(*a, out);
            flatten(*b, out);
        }
        one => out.push(one),
    }
}

fn place<T>(slot: Option<&mut Option<T>>, v: T) -> Result<(), Invalid> {
    match slot {
        Some(s) if s.is_none() => {
            *s = Some(v);
            Ok(())
        }
        _ => Err(Kind::KeyCondition
            .invalid("KeyConditionExpressions must only contain one condition per key")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{NameMap, ValueMap};
    use crate::number::Number;

    fn parse(text: &str) -> Result<MultiKeyCondition, String> {
        let values: ValueMap = [
            (":t".to_owned(), Value::S("t1".into())),
            (":r".to_owned(), Value::S("eu".into())),
            (":b".to_owned(), Value::S("upper".into())),
            (":n".to_owned(), Value::N(Number::from_i64(2))),
            (":m".to_owned(), Value::N(Number::from_i64(4))),
        ]
        .into();
        let names = NameMap::new();
        parse_multi_key_condition(
            text,
            &mut Scope::new(&names, &values),
            &[("tid", "S"), ("cohort", "S")],
            &[("bracket", "S"), ("round", "N"), ("match", "N")],
        )
        .map_err(|e| e.0)
    }

    #[test]
    fn every_partition_attribute_then_sort_attributes_left_to_right() {
        let k = parse("tid = :t AND cohort = :r").unwrap();
        assert_eq!(k.hash.len(), 2);
        assert!(k.sort_eq.is_empty() && k.range.is_none());
        let k =
            parse("cohort = :r AND tid = :t AND bracket = :b AND round BETWEEN :n AND :m").unwrap();
        assert_eq!(k.sort_eq, vec![Value::S("upper".into())]);
        assert!(matches!(k.range, Some(Range::Between(..))));
        let k = parse("tid = :t AND cohort = :r AND begins_with(bracket, :b)").unwrap();
        assert!(matches!(k.range, Some(Range::BeginsWith(_))));
    }

    #[test]
    fn refusals() {
        assert_eq!(
            parse("tid = :t").unwrap_err(),
            "Query condition missed key schema element: cohort"
        );
        assert_eq!(
            parse("tid = :t AND cohort > :r").unwrap_err(),
            "Query key condition not supported"
        );
        // A skipped sort attribute.
        assert_eq!(
            parse("tid = :t AND cohort = :r AND round = :n").unwrap_err(),
            "Query key condition not supported"
        );
        // An inequality before the last condition.
        assert_eq!(
            parse("tid = :t AND cohort = :r AND bracket > :b AND round = :n").unwrap_err(),
            "Query key condition not supported"
        );
        assert!(
            parse("tid = :t AND cohort = :r AND round = :n AND round = :m")
                .unwrap_err()
                .contains("one condition per key")
        );
        assert!(
            parse("tid = :t AND cohort = :r AND bracket = :n")
                .unwrap_err()
                .contains("does not match schema type")
        );
        assert_eq!(
            parse("tid = :t AND cohort = :r OR bracket = :b").unwrap_err(),
            "Query key condition not supported"
        );
    }
}
