//! A held answer, built from the operation's output shape in the model: every member the record holds under the same name is
//! copied (fitted to the output's type), a structure the record does not name is filled from the same record, and what is
//! required and still missing is made (`synth`). Records are kept by member name; answers are written with the wire's keys.

use aws_schema::tables::{
    F_REQUIRED, K_BLOB, K_BOOL, K_EVENT, K_FLOAT, K_INT, K_LIST, K_MAP, K_STR, K_STREAM, K_STRUCT,
    K_TS, K_UNION, MemberRef,
};
use serde_json::{Map, Value};

use super::synth::Ctx;

/// How deep a structure is filled from a record that does not name it.
const MOST_DEPTH: u32 = 4;

/// Builds answers for one record.
#[derive(Debug)]
pub(super) struct Filler<'a> {
    pub(super) ctx: &'a Ctx<'a>,
    pub(super) family: &'a str,
    /// Every member the record can give (a read); otherwise only what the output requires (an acknowledgement).
    pub(super) full: bool,
    /// How many members were copied from the record.
    matched: usize,
    /// How many statuses were made: a structure the record does not name is shown when it says one (an association's
    /// `Overview`, a rule's `RuleState`), since clients read them.
    stated: usize,
    /// The ids and ARNs made for this answer, by member name: a store keeps them, so a later read finds the resource by them.
    pub(super) made: Map<String, Value>,
}

/// The value under `name`, matched exactly, else ignoring case; an answer's `XResult` is the input's `X`
/// (`JournalTableConfigurationResult` of a `JournalTableConfiguration`).
pub(super) fn field<'m>(rec: &'m Map<String, Value>, name: &str) -> Option<&'m Value> {
    let named = |name: &str| {
        rec.get(name).or_else(|| {
            rec.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v)
        })
    };
    named(name).or_else(|| name.strip_suffix("Result").and_then(named))
}

fn required(m: &MemberRef<'_>) -> bool {
    m.flags & F_REQUIRED != 0
}

/// Whether a member is one an answer shows when it can: an id, an ARN, a status, a time.
/// Not another resource's id (`InstanceId` of an association), and not a time of something that never happens here
/// (`LastExecutionDate`): only the resource's own id or ARN, its status, and when it was made or changed.
fn telling(m: &MemberRef<'_>, family: &str) -> bool {
    let lower = m.name.to_ascii_lowercase();
    match m.kind {
        K_STR if lower.ends_with("status") || lower.ends_with("state") => true,
        K_STR => ["id", "arn"].iter().any(|s| {
            lower
                .strip_suffix(s)
                .is_some_and(|stem| family.to_ascii_lowercase().contains(stem))
        }),
        K_TS => ["creat", "modif", "updat"]
            .iter()
            .any(|s| lower.contains(s)),
        // A resource is on unless it was told otherwise (a maintenance window's `Enabled`).
        K_BOOL => lower == "enabled",
        _ => false,
    }
}

/// Whether every required member of structure `shape` is a list or a map that may be empty: one AWS answers as empty
/// containers when nothing is set (a patch baseline's `ApprovalRules` with no `PatchRules`), and that clients read without
/// checking for it. A list that must hold an item (an alarm configuration's `Alarms`) would have to be invented, so is not.
fn hollow(t: &aws_schema::tables::Tables, shape: u32) -> bool {
    t.shape(shape).is_some_and(|sh| {
        let required: Vec<MemberRef<'_>> = (sh.first..sh.first + sh.count)
            .filter_map(|i| t.member(i))
            .filter(required)
            .collect();
        let may_be_empty = |m: &MemberRef<'_>| {
            m.cons == 0 || t.cons(m.cons).and_then(|c| c.len_min).unwrap_or(0) == 0
        };
        !sh.union
            && !required.is_empty()
            && required
                .iter()
                .all(|m| matches!(m.kind, K_LIST | K_MAP) && may_be_empty(m))
    })
}

impl<'a> Filler<'a> {
    pub(super) fn new(ctx: &'a Ctx<'a>, family: &'a str, full: bool) -> Self {
        Self {
            ctx,
            family,
            full,
            matched: 0,
            stated: 0,
            made: Map::new(),
        }
    }

    /// Structure `shape`, from the record `rec`.
    pub(super) fn object(
        &mut self,
        shape: u32,
        rec: &Map<String, Value>,
        depth: u32,
    ) -> Map<String, Value> {
        let t = self.ctx.tables;
        let mut out = Map::new();
        let Some(sh) = t.shape(shape) else {
            return out;
        };
        for i in sh.first..sh.first + sh.count {
            let Some(m) = t.member(i) else { continue };
            if m.bind == 7 || !(self.full || required(&m)) {
                continue;
            }
            if let Some(v) = self.member(&m, rec, depth) {
                out.insert(m.wire.to_owned(), v);
                if sh.union {
                    break;
                }
            }
        }
        if sh.union && out.is_empty() {
            // A union must say one of its members: the first, made.
            if let Some(m) = t.member(sh.first)
                && let Some(v) = self.make(&m, depth)
            {
                out.insert(m.wire.to_owned(), v);
            }
        }
        out
    }

    fn member(&mut self, m: &MemberRef<'_>, rec: &Map<String, Value>, depth: u32) -> Option<Value> {
        if let Some(v) = field(rec, m.name).and_then(|v| self.fit(m, v, depth)) {
            return Some(v);
        }
        if matches!(m.kind, K_STRUCT | K_UNION) && self.full && depth < MOST_DEPTH {
            let (before, stated, made) = (self.matched, self.stated, self.made.clone());
            let sub = self.object(m.target, rec, depth + 1);
            let told = self.matched > before || self.stated > stated;
            // Only at the top of an answer: deeper, an empty structure is a block the caller did not write (a routing rule's
            // `MatchHeaders` beside its `MatchBasePaths`).
            if told || required(m) || (depth == 0 && hollow(self.ctx.tables, m.target)) {
                return Some(Value::Object(sub));
            }
            self.made = made;
            return None;
        }
        if required(m) || (self.full && telling(m, self.family)) {
            let lower = m.name.to_ascii_lowercase();
            if m.kind == K_STR && (lower.ends_with("status") || lower.ends_with("state")) {
                self.stated += 1;
            }
            return self.make(m, depth);
        }
        None
    }

    /// A value the record does not hold, for member `m`.
    fn make(&mut self, m: &MemberRef<'_>, depth: u32) -> Option<Value> {
        let c = self.ctx;
        Some(match m.kind {
            K_STR => {
                let s = c.string(m, self.family);
                let lower = m.name.to_ascii_lowercase();
                if lower.ends_with("id") || lower.ends_with("arn") {
                    self.made
                        .insert(m.name.to_owned(), Value::String(s.clone()));
                }
                Value::String(s)
            }
            K_INT => Value::from(c.int(m)),
            K_FLOAT => Value::from(c.int(m) as f64),
            K_TS => Value::from(c.time(m)),
            K_BOOL => Value::Bool(m.name.eq_ignore_ascii_case("enabled")),
            K_BLOB => Value::String(String::new()),
            K_LIST => {
                // As many items as the list must have, made.
                let least = c
                    .tables
                    .cons(m.cons)
                    .filter(|_| m.cons != 0)
                    .and_then(|k| k.len_min)
                    .unwrap_or(0);
                let elem = c.tables.member(m.target)?;
                Value::Array(
                    (0..least.min(4))
                        .filter_map(|_| self.make(&elem, depth + 1))
                        .collect(),
                )
            }
            K_MAP => Value::Object(Map::new()),
            K_STRUCT | K_UNION if depth < MOST_DEPTH + 2 => {
                let full = std::mem::replace(&mut self.full, false);
                let sub = self.object(m.target, &Map::new(), depth + 1);
                self.full = full;
                Value::Object(sub)
            }
            _ => return None,
        })
    }

    /// `v`, held under a member's name in a record, as member `m` of the answer wants it; `None` when it cannot be.
    fn fit(&mut self, m: &MemberRef<'_>, v: &Value, depth: u32) -> Option<Value> {
        let t = self.ctx.tables;
        let out = match (m.kind, v) {
            (_, Value::Null) | (K_STREAM | K_EVENT, _) => return None,
            (K_STRUCT | K_UNION, Value::Object(o)) if depth < MOST_DEPTH + 2 => {
                Value::Object(self.object(m.target, o, depth + 1))
            }
            (K_LIST, Value::Array(items)) => {
                let elem = t.member(m.target)?;
                Value::Array(
                    items
                        .iter()
                        .filter_map(|x| self.fit(&elem, x, depth + 1))
                        .collect(),
                )
            }
            (K_LIST, one) => {
                let elem = t.member(m.target)?;
                Value::Array(vec![self.fit(&elem, one, depth + 1)?])
            }
            (K_MAP, Value::Object(o)) => {
                let val = t.member(m.target + 1)?;
                let map = o
                    .iter()
                    .filter_map(|(k, x)| Some((k.clone(), self.fit(&val, x, depth + 1)?)))
                    .collect();
                Value::Object(map)
            }
            (_, Value::Array(items)) if items.len() == 1 => {
                return items.first().and_then(|x| self.fit(m, x, depth));
            }
            _ => scalar(m.kind, v)?,
        };
        // A value the answer's constraints refuse (another enum, a shorter limit) is not shown: a required member is made instead.
        if let (K_STR, Value::String(s)) = (m.kind, &out)
            && !self.ctx.fits(m, s)
        {
            return None;
        }
        self.matched += 1;
        Some(out)
    }
}

/// A scalar of kind `kind` from what the record holds.
fn scalar(kind: u8, v: &Value) -> Option<Value> {
    Some(match (kind, v) {
        (K_STR | K_BLOB, Value::String(_)) | (K_BOOL, Value::Bool(_)) => v.clone(),
        (K_STR, Value::Number(n)) => Value::String(n.to_string()),
        (K_STR, Value::Bool(b)) => Value::String(b.to_string()),
        (K_INT, Value::Number(n)) => Value::from(n.as_i64()?),
        (K_INT, Value::String(s)) => Value::from(s.parse::<i64>().ok()?),
        (K_FLOAT, Value::Number(_)) => v.clone(),
        (K_FLOAT, Value::String(s)) => Value::from(s.parse::<f64>().ok()?),
        (K_TS, Value::Number(_)) => v.clone(),
        (K_TS, Value::String(s)) if aws_schema::time::valid(s) => v.clone(),
        (K_BOOL, Value::String(s)) => Value::Bool(s.parse::<bool>().ok()?),
        _ => return None,
    })
}

/// A request's input (wire keys) as a record (member names), through the model: nested structures too.
pub(super) fn to_names(
    t: &aws_schema::tables::Tables,
    shape: u32,
    v: &Value,
) -> Map<String, Value> {
    let mut out = Map::new();
    let (Some(sh), Value::Object(o)) = (t.shape(shape), v) else {
        return out;
    };
    for i in sh.first..sh.first + sh.count {
        let Some(m) = t.member(i) else { continue };
        if let Some(x) = o.get(m.wire) {
            out.insert(m.name.to_owned(), named(t, &m, x));
        }
    }
    out
}

fn named(t: &aws_schema::tables::Tables, m: &MemberRef<'_>, v: &Value) -> Value {
    match (m.kind, v) {
        (K_STRUCT | K_UNION, Value::Object(_)) => Value::Object(to_names(t, m.target, v)),
        (K_LIST, Value::Array(items)) => match t.member(m.target) {
            Some(elem) => Value::Array(items.iter().map(|x| named(t, &elem, x)).collect()),
            None => v.clone(),
        },
        (K_MAP, Value::Object(o)) => match t.member(m.target + 1) {
            Some(val) => Value::Object(
                o.iter()
                    .map(|(k, x)| (k.clone(), named(t, &val, x)))
                    .collect(),
            ),
            None => v.clone(),
        },
        _ => v.clone(),
    }
}
