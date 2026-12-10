//! One held call: what its kind does to the book, and the answer it makes. No I/O here: the caller commits what changed.

use aws_schema::patterns::Patterns;
use aws_schema::tables::Tables;
use aws_wire::ApiError;
use serde_json::{Map, Value};

use super::book::{Book, Held, SEP};
use super::fill::{Filler, field, to_names};
use super::synth::{Ctx, fresh, uuid};
use super::verb::{self, Kind};

/// What a held call is.
#[derive(Debug)]
pub struct Ask<'a> {
    /// The service's model.
    pub tables: &'static Tables,
    /// Its patterns.
    pub patterns: Patterns,
    /// The API's SDK id (`SSM`), as the notes name it.
    pub api: &'a str,
    /// Its signing name (`ssm`), for ARNs.
    pub service: &'a str,
    /// The operation.
    pub op: u32,
    pub account: &'a str,
    pub region: &'a str,
    /// The decoded input, with the wire's keys.
    pub input: &'a Value,
    pub now_ms: i64,
}

/// What a call does, worked out once.
struct Plan<'a> {
    ask: &'a Ask<'a>,
    name: &'static str,
    kind: Kind,
    family: String,
    /// The account, region, API and family: the start of every key of the family.
    prefix: String,
    /// The input, by member name.
    input: Map<String, Value>,
    /// The input members that name a resource, with their values.
    ids: Vec<(String, String)>,
}

/// The answer to a held call, as JSON with the wire's keys (`Value::Null` for an operation with no output), and whether the book
/// changed.
///
/// # Errors
/// The operation's modelled not-found error for a resource that is not held, or its already-exists error for a create of one
/// that is.
pub fn answer(book: &mut Book, ask: &Ask<'_>) -> Result<(Value, bool), ApiError> {
    let plan = plan(ask)?;
    let out = match plan.kind {
        Kind::Store => return store(book, &plan).map(|v| (v, true)),
        Kind::Read => read(book, &plan),
        Kind::List => list(book, &plan),
        Kind::Merge => return merge(book, &plan).map(|v| (v, true)),
        Kind::Remove => return remove(book, &plan).map(|v| (v, true)),
        Kind::Ack => {
            let seed = uuid(&[&plan.prefix, &ask.input.to_string()]);
            Ok(fill(&plan, &seed, &plan.input, (ask.now_ms, ask.now_ms), false).0)
        }
    }?;
    Ok((out, false))
}

fn plan<'a>(ask: &'a Ask<'a>) -> Result<Plan<'a>, ApiError> {
    let t = ask.tables;
    let op = t
        .op(ask.op)
        .ok_or_else(|| ApiError::internal("no such operation"))?;
    let family = verb::family(op.name);
    let input = op
        .input
        .map(|s| to_names(t, s, ask.input))
        .unwrap_or_default();
    let strings =
        |pick: &dyn Fn(&aws_schema::tables::MemberRef<'_>) -> bool| -> Vec<(String, String)> {
            let Some(sh) = op.input.and_then(|s| t.shape(s)) else {
                return Vec::new();
            };
            (sh.first..sh.first + sh.count)
                .filter_map(|i| t.member(i))
                .filter(|m| pick(m))
                .filter_map(|m| match input.get(m.name) {
                    Some(Value::String(s)) => Some((m.name.to_owned(), s.clone())),
                    _ => None,
                })
                .collect()
        };
    let mut ids = strings(&|m| verb::names_resource(m.name, m.bind));
    if ids.is_empty() {
        // No member is named like an id: the required strings name the resource (a patch group).
        ids = strings(&|m| m.flags & aws_schema::tables::F_REQUIRED != 0);
    }
    let prefix = [ask.account, ask.region, ask.api, &family, ""].join(&SEP.to_string());
    Ok(Plan {
        ask,
        name: op.name,
        kind: verb::kind(ask.api, t, ask.op, op.name),
        family,
        prefix,
        input,
        ids,
    })
}

/// The answer from `rec`, and the ids made for it.
fn fill(
    plan: &Plan<'_>,
    seed: &str,
    rec: &Map<String, Value>,
    (created, updated): (i64, i64),
    full: bool,
) -> (Value, Map<String, Value>) {
    let ask = plan.ask;
    let Some(shape) = ask.tables.op(ask.op).and_then(|o| o.output) else {
        return (Value::Null, Map::new());
    };
    let ctx = Ctx {
        tables: ask.tables,
        patterns: ask.patterns,
        account: ask.account,
        region: ask.region,
        service: ask.service,
        seed,
        created: created as f64 / 1000.0,
        updated: updated as f64 / 1000.0,
    };
    let mut filler = Filler::new(&ctx, &plan.family, full);
    let out = filler.object(shape, rec, 0);
    (Value::Object(out), filler.made)
}

/// The member whose value keys a stored resource: one naming it (`Name`, `detectorName` for `LogAnomalyDetector`).
fn name_like(plan: &Plan<'_>) -> Option<String> {
    let family = plan.family.to_ascii_lowercase();
    plan.ids
        .iter()
        .find(|(n, _)| {
            let stem = n.strip_suffix("Name").or_else(|| n.strip_suffix("name"));
            stem.is_some_and(|s| family.contains(&s.to_ascii_lowercase()))
        })
        .map(|(_, v)| v.clone())
}

fn store(book: &mut Book, plan: &Plan<'_>) -> Result<Value, ApiError> {
    let ask = plan.ask;
    if let Some(items) = batch(plan) {
        // One resource per item (`PutManagedInsightRules`), each under a key made from what it holds, so a second put of the
        // same item replaces it.
        for item in items {
            let seed = uuid(&[&plan.prefix, &Value::Object(item.clone()).to_string()]);
            keep(book, plan, item, &seed);
        }
        let now = ask.now_ms;
        return Ok(fill(plan, &plan.family, &plan.input, (now, now), false).0);
    }
    let override_key = super::notes::key_of(ask.api, plan.name);
    // A resource with a name of its own is kept under it (a second Put of it replaces it); any other gets a new key.
    let named = name_like(plan).filter(|_| override_key.is_none());
    let seed = named.unwrap_or_else(|| fresh(ask.now_ms));
    if book.get(&format!("{}{seed}", plan.prefix)).is_some()
        && plan.name.starts_with("Create")
        && let Some(e) = modelled(
            plan,
            "AlreadyExists",
            &format!("{} {seed} already exists.", plan.family),
        )
    {
        return Err(e);
    }
    Ok(keep(book, plan, plan.input.clone(), &seed))
}

/// The items of a store whose input is one list of structures and names nothing else.
fn batch(plan: &Plan<'_>) -> Option<Vec<Map<String, Value>>> {
    if !plan.ids.is_empty() {
        return None;
    }
    let t = plan.ask.tables;
    let sh = t.op(plan.ask.op)?.input.and_then(|s| t.shape(s))?;
    let lists: Vec<_> = (sh.first..sh.first + sh.count)
        .filter_map(|i| t.member(i))
        .filter(|m| m.flags & aws_schema::tables::F_REQUIRED != 0)
        .collect();
    let [only] = lists.as_slice() else {
        return None;
    };
    let elem = t
        .member(only.target)
        .filter(|_| only.kind == aws_schema::tables::K_LIST)?;
    if elem.kind != aws_schema::tables::K_STRUCT {
        return None;
    }
    let Some(Value::Array(items)) = plan.input.get(only.name) else {
        return None;
    };
    Some(
        items
            .iter()
            .filter_map(|v| v.as_object().cloned())
            .collect(),
    )
}

/// Keeps `rec` as a resource made from `seed` (replacing one kept under the same key); the store's answer.
fn keep(book: &mut Book, plan: &Plan<'_>, mut rec: Map<String, Value>, seed: &str) -> Value {
    let ask = plan.ask;
    let old = book
        .get(&format!("{}{seed}", plan.prefix))
        .map(|h| h.created_ms);
    let created = old.unwrap_or(ask.now_ms);
    let (out, made) = fill(plan, seed, &rec, (created, ask.now_ms), true);
    for (k, v) in made {
        rec.entry(k).or_insert(v);
    }
    let key = super::notes::key_of(ask.api, plan.name)
        .and_then(|m| field(&rec, m))
        .and_then(Value::as_str)
        .map_or_else(|| seed.to_owned(), str::to_owned);
    rec.insert(SEED.to_owned(), Value::String(seed.to_owned()));
    rec.insert(
        super::kept::MADE_BY.to_owned(),
        Value::String(plan.name.to_owned()),
    );
    let held = Held {
        fields: Value::Object(rec).to_string(),
        created_ms: created,
        updated_ms: ask.now_ms,
    };
    book.put(format!("{}{key}", plan.prefix), held);
    out
}

/// The member a record keeps its own key under (not in any model: a name no AWS member has).
pub(super) const SEED: &str = "doze:key";

/// The resource the call names: by the ids in its input; the family's only resource when it names none.
fn find(book: &Book, plan: &Plan<'_>) -> Option<(String, Held, Map<String, Value>)> {
    book.scan(&plan.prefix)
        .map(|(k, h)| (k, h, h.fields()))
        .find(|(_, _, rec)| matches(&plan.ids, rec))
        .map(|(k, h, rec)| (k.to_owned(), h.clone(), rec))
}

/// Whether a record is the one `ids` name: no id it holds under the same name differs, and one of them is among its values.
fn matches(ids: &[(String, String)], rec: &Map<String, Value>) -> bool {
    if ids.is_empty() {
        return true;
    }
    let differs = ids.iter().any(|(n, v)| {
        field(rec, n)
            .and_then(Value::as_str)
            .is_some_and(|have| have != v)
    });
    let named = ids
        .iter()
        .any(|(_, v)| rec.values().any(|x| x.as_str() == Some(v.as_str())));
    !differs && named
}

fn seed_of(rec: &Map<String, Value>) -> String {
    rec.get(SEED)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn read(book: &Book, plan: &Plan<'_>) -> Result<Value, ApiError> {
    if let Some((_, held, rec)) = find(book, plan) {
        let times = (held.created_ms, held.updated_ms);
        return Ok(fill(plan, &seed_of(&rec), &rec, times, true).0);
    }
    if plan.ids.is_empty() {
        // Nothing named and nothing held: the account's settings, as they are before anything is set.
        let now = plan.ask.now_ms;
        return Ok(fill(plan, &plan.family, &Map::new(), (now, now), false).0);
    }
    Err(not_found(plan))
}

fn list(book: &Book, plan: &Plan<'_>) -> Result<Value, ApiError> {
    let ask = plan.ask;
    let now = ask.now_ms;
    let (mut out, _) = fill(plan, &plan.family, &Map::new(), (now, now), false);
    let Some(lm) = verb::list_member(ask.tables, ask.op).and_then(|i| ask.tables.member(i)) else {
        return Ok(out);
    };
    let Some(elem) = ask.tables.member(lm.target) else {
        return Ok(out);
    };
    // The resources the input narrows to: an id it names that a record holds under the same name must match.
    let items: Vec<Value> = book
        .scan(&plan.prefix)
        .map(|(_, h)| (h, h.fields()))
        .filter(|(_, rec)| {
            !plan.ids.iter().any(|(n, v)| {
                field(rec, n)
                    .and_then(Value::as_str)
                    .is_some_and(|x| x != v)
            })
        })
        .map(|(h, rec)| {
            let seed = seed_of(&rec);
            if elem.kind == aws_schema::tables::K_STRUCT {
                fill_struct(plan, &seed, elem.target, &rec, (h.created_ms, h.updated_ms))
            } else {
                // A list of names or ids: the resource's own key.
                Value::String(seed)
            }
        })
        .collect();
    // A list the model says is never empty (the versions of one association) has nothing to say of what is not held.
    let least = ask
        .tables
        .cons(lm.cons)
        .filter(|_| lm.cons != 0)
        .and_then(|c| c.len_min);
    if items.is_empty() && least.is_some_and(|n| n > 0) {
        return Err(not_found(plan));
    }
    if let Value::Object(map) = &mut out {
        map.insert(lm.wire.to_owned(), Value::Array(items));
    }
    Ok(out)
}

fn fill_struct(
    plan: &Plan<'_>,
    seed: &str,
    shape: u32,
    rec: &Map<String, Value>,
    (created, updated): (i64, i64),
) -> Value {
    let ask = plan.ask;
    let ctx = Ctx {
        tables: ask.tables,
        patterns: ask.patterns,
        account: ask.account,
        region: ask.region,
        service: ask.service,
        seed,
        created: created as f64 / 1000.0,
        updated: updated as f64 / 1000.0,
    };
    Value::Object(Filler::new(&ctx, &plan.family, true).object(shape, rec, 0))
}

fn merge(book: &mut Book, plan: &Plan<'_>) -> Result<Value, ApiError> {
    let (key, held, mut rec) = find(book, plan).ok_or_else(|| not_found(plan))?;
    for (k, v) in &plan.input {
        if !v.is_null() {
            rec.insert(k.clone(), v.clone());
        }
    }
    let now = plan.ask.now_ms;
    let out = fill(plan, &seed_of(&rec), &rec, (held.created_ms, now), true).0;
    book.put(
        key,
        Held {
            fields: Value::Object(rec).to_string(),
            created_ms: held.created_ms,
            updated_ms: now,
        },
    );
    Ok(out)
}

fn remove(book: &mut Book, plan: &Plan<'_>) -> Result<Value, ApiError> {
    let (key, held, rec) = find(book, plan).ok_or_else(|| not_found(plan))?;
    book.remove(&key);
    super::tags::forget(book, plan.ask, &rec);
    Ok(fill(
        plan,
        &seed_of(&rec),
        &rec,
        (held.created_ms, held.updated_ms),
        true,
    )
    .0)
}

/// The operation's own error whose code holds one of `words`, as the model names it.
fn modelled(plan: &Plan<'_>, words: &str, message: &str) -> Option<ApiError> {
    let t = plan.ask.tables;
    let op = t.op(plan.ask.op)?;
    let words: Vec<&str> = words.split('|').collect();
    t.op_errors(&op)
        .filter_map(|e| t.shape(e.shape))
        .find(|s| words.iter().any(|w| s.name.contains(w)))
        .map(|s| ApiError::modeled(s.name, message.to_owned()))
}

/// The operation's own not-found error (`ResourceNotFoundException`, `DoesNotExistException`, `NoSuch...`); else
/// `ResourceNotFoundException`, 400.
fn not_found(plan: &Plan<'_>) -> ApiError {
    let named = plan.ids.first().map_or("", |(_, v)| v.as_str());
    let message = format!("{} {named} does not exist.", plan.family);
    if let Some(e) = modelled(plan, "NotFound|DoesNotExist|NoSuch", &message) {
        return e;
    }
    match super::notes::missing_of(plan.ask.api, plan.name) {
        Some((status, code)) => ApiError::new(status, code, message),
        None => ApiError::new(400, "ResourceNotFoundException", message),
    }
}

/// A value of structure `shape` with every required member: from `known` (member names) where it holds one, else made to the
/// model's constraints. For tests that call held operations as a client would.
#[must_use]
pub fn sample(
    tables: &'static Tables,
    patterns: Patterns,
    shape: u32,
    known: &Map<String, Value>,
    seed: &str,
) -> Value {
    let ctx = Ctx {
        tables,
        patterns,
        account: "000000000000",
        region: "us-east-1",
        service: "test",
        seed,
        created: 0.0,
        updated: 0.0,
    };
    Value::Object(Filler::new(&ctx, "", false).object(shape, known, 0))
}
