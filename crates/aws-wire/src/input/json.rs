//! A part of the input as a `serde_json::Value`, for a handler that keeps what it was sent as JSON (a stored definition, a document
//! it hands on). It is built from the decoded tree, not by reading the body again.

use aws_schema::arena::{NIL, Val};
use aws_schema::tables::{K_LIST, K_MAP, K_STRUCT};
use serde_json::{Map, Value};

use super::In;

impl In<'_> {
    /// The value as JSON, as the request wrote it: a structure's members by their JSON names, a map's keys, a list's items, a blob
    /// as base64 text. A member sent as `null` is absent, as the decoder leaves it.
    #[must_use]
    pub fn to_json(&self) -> Value {
        match self.val {
            // The input of a call with none reads as an empty structure.
            Val::Null if self.kind == K_STRUCT && self.target == NIL => Value::Object(Map::new()),
            Val::Null => Value::Null,
            Val::Bool(b) => Value::Bool(b),
            Val::Int(n) => Value::from(n),
            Val::Float(f) => Value::from(f),
            Val::Str(..) | Val::Esc(..) => self.as_str().map_or(Value::Null, Value::from),
            Val::Blob(..) => self
                .as_bytes()
                .map_or(Value::Null, |b| Value::from(aws_core::base64::encode(b))),
            Val::Seq(_) if self.kind == K_LIST => {
                Value::Array(self.items().iter().map(Self::to_json).collect())
            }
            Val::Seq(_) if self.kind == K_MAP => Value::Object(
                self.pairs()
                    .map(|(k, v)| (k.to_owned(), v.to_json()))
                    .collect::<Map<_, _>>(),
            ),
            Val::Seq(_) => Value::Null,
            Val::Obj(_) => Value::Object(
                self.members()
                    .map(|(k, v)| (k.to_owned(), v.to_json()))
                    .collect::<Map<_, _>>(),
            ),
        }
    }

    /// Member `key` as JSON, when it is there.
    #[must_use]
    pub fn json(&self, key: &str) -> Option<Value> {
        self.get(key).map(|v| v.to_json())
    }
}
