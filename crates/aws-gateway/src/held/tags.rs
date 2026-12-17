//! Tags on a held resource. The tag operations of a service are built (`TagResource`, `ListTagsForResource`, Lambda's
//! `ListTags`, ...), but the service knows nothing of the resources held for it, and would answer "not found" for one: a Terraform
//! refresh lists the tags of every resource it reads. So a tag call that names a held resource, by its ARN or its id, is
//! answered here: the tags it was made with, changed by the tag calls since.

use aws_schema::tables::{K_LIST, K_MAP, K_STR, K_STRUCT};
use aws_wire::ApiError;
use serde_json::{Map, Value};

use super::Ask;
use super::book::{Book, Held, SEP};
use super::fill::{field, to_names};

/// What a tag call does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verb {
    Tag,
    Untag,
    List,
}

impl Verb {
    pub(super) fn of(name: &str) -> Option<Self> {
        Some(match name {
            "TagResource" | "TagResources" | "AddTagsToResource" => Self::Tag,
            "UntagResource" | "UntagResources" | "RemoveTagsFromResource" => Self::Untag,
            "ListTagsForResource" | "ListTags" | "ListTagsOfResource" | "GetTags" => Self::List,
            _ => return None,
        })
    }
}

/// The family the tags of an API's held resources are kept under (no operation's family starts with `#`).
const FAMILY: &str = "#tags";

/// The answer to a tag call that names a held resource (`None`: it names none, and the service answers it), and whether the book
/// changed.
pub(super) fn answer(book: &mut Book, ask: &Ask<'_>) -> Option<Result<(Value, bool), ApiError>> {
    let t = ask.tables;
    let op = t.op(ask.op)?;
    let verb = Verb::of(op.name)?;
    let input = to_names(t, op.input?, ask.input);
    let resource = named_resource(&input)?;
    let api = [ask.account, ask.region, ask.api, ""].join(&SEP.to_string());
    let rec = book
        .scan(&api)
        .filter(|(k, _)| {
            k.strip_prefix(api.as_str())
                .is_some_and(|rest| !rest.starts_with(FAMILY))
        })
        .map(|(_, h)| h.fields())
        .find(|rec| rec.values().any(|v| v.as_str() == Some(resource)))?;
    let key = format!("{api}{FAMILY}{SEP}{resource}");
    let mut tags = match book.get(&key) {
        Some(h) => pairs(h.fields().get("Tags")),
        None => pairs(field(&rec, "Tags").or_else(|| field(&rec, "TagList"))),
    };
    if verb == Verb::List {
        return Some(Ok((listed(ask, &tags), false)));
    }
    if verb == Verb::Tag {
        let given = ["Tags", "TagList", "TagsToAdd"]
            .iter()
            .find_map(|n| field(&input, n));
        tags.extend(pairs(given));
    } else {
        let keys = ["TagKeys", "Keys", "TagKeysToRemove"]
            .iter()
            .find_map(|n| field(&input, n));
        for k in keys
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            tags.remove(k);
        }
    }
    let fields = Value::Object(Map::from_iter([("Tags".to_owned(), Value::Object(tags))]));
    let held = Held {
        fields: fields.to_string(),
        created_ms: ask.now_ms,
        updated_ms: ask.now_ms,
    };
    book.put(key, held);
    Some(Ok((Value::Object(Map::new()), true)))
}

/// Where the tags of the held resource named `resource` (its ARN or its id) are kept, once a tag call has changed them.
pub(super) fn key(account: &str, region: &str, api: &str, resource: &str) -> String {
    [account, region, api, FAMILY, resource].join(&SEP.to_string())
}

/// Forgets the tags of a held resource once it is removed, so one made again under the same ARN starts with none.
pub(super) fn forget(book: &mut Book, ask: &Ask<'_>, rec: &Map<String, Value>) {
    for v in rec.values().filter_map(Value::as_str) {
        book.remove(&key(ask.account, ask.region, ask.api, v));
    }
}

/// The resource a tag call names: its ARN, or its id (SSM names a maintenance window by `ResourceId`).
fn named_resource(input: &Map<String, Value>) -> Option<&str> {
    input
        .iter()
        .find(|(k, v)| {
            let k = k.to_ascii_lowercase();
            v.is_string()
                && (k.ends_with("arn")
                    || matches!(k.as_str(), "resource" | "resourceid" | "resourcename"))
        })
        .and_then(|(_, v)| v.as_str())
}

/// Tags as a map, from either of the shapes AWS writes them in: a map, or a list of `{Key, Value}`.
pub(super) fn pairs(v: Option<&Value>) -> Map<String, Value> {
    match v {
        Some(Value::Object(m)) => m
            .iter()
            .filter(|(_, v)| v.is_string())
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_object)
            .filter_map(|o| {
                let k = field(o, "Key")?.as_str()?;
                Some((
                    k.to_owned(),
                    field(o, "Value")
                        .cloned()
                        .unwrap_or(Value::String(String::new())),
                ))
            })
            .collect(),
        _ => Map::new(),
    }
}

/// The answer to a list of tags, in the output's shape: its map of tags, or its list of tag structures.
fn listed(ask: &Ask<'_>, tags: &Map<String, Value>) -> Value {
    let t = ask.tables;
    let mut out = Map::new();
    let Some(sh) = t.op(ask.op).and_then(|o| o.output).and_then(|s| t.shape(s)) else {
        return Value::Object(out);
    };
    let members = (sh.first..sh.first + sh.count).filter_map(|i| t.member(i));
    for m in members.filter(|m| m.bind != 7) {
        if m.kind == K_MAP {
            out.insert(m.wire.to_owned(), Value::Object(tags.clone()));
            break;
        }
        let Some(elem) = t
            .member(m.target)
            .filter(|e| m.kind == K_LIST && e.kind == K_STRUCT)
        else {
            continue;
        };
        let Some(tag) = t.shape(elem.target) else {
            continue;
        };
        let wire = |name: &str| {
            (tag.first..tag.first + tag.count)
                .filter_map(|i| t.member(i))
                .find(|f| f.kind == K_STR && f.name.eq_ignore_ascii_case(name))
                .map(|f| f.wire.to_owned())
        };
        let (Some(k), Some(v)) = (wire("Key"), wire("Value")) else {
            continue;
        };
        let items = tags
            .iter()
            .map(|(key, value)| {
                Value::Object(Map::from_iter([
                    (k.clone(), Value::String(key.clone())),
                    (v.clone(), value.clone()),
                ]))
            })
            .collect();
        out.insert(m.wire.to_owned(), Value::Array(items));
        break;
    }
    Value::Object(out)
}
