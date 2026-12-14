//! A call's decoded input, read where the gateway left it: the arena and the body its strings point into. It is the one reader of
//! a request: a service's handlers and its `authz::needs` read members, lists, maps and blobs through it, and nothing parses the
//! body a second time (a 6 MB Lambda payload, a 5 MB Kinesis batch).
//!
//! It reads like the part of `serde_json::Value` the handlers used: [`In::get`], [`In::as_str`], [`In::items`], [`In::pairs`],
//! [`In::pointer`], with a structure's members found by the name JSON gives them (the model's `wire` name), and shorthands for a
//! member of the value in hand ([`In::opt`], [`In::s`], [`In::int`], [`In::flag`], [`In::strings`], [`In::list`]).
//!
//! What the decoder already did is not done again: a blob reads as its bytes ([`In::as_bytes`]), base64 undone; a member the model
//! does not have was skipped, and a `null` member is absent.

mod json;
#[cfg(test)]
mod tests;

use aws_schema::arena::{NIL, Val};
use aws_schema::tables::{K_LIST, K_MAP, K_STRUCT, Tables};

use crate::service::{Call, Caller};

/// One value of a call's decoded input.
#[derive(Clone, Copy)]
pub struct In<'a> {
    tables: &'static Tables,
    call: &'a Call,
    val: Val,
    /// The kind of value it is (`K_LIST`, `K_MAP`, a structure's...), and the member that says what its parts are.
    kind: u8,
    target: u32,
}

impl std::fmt::Debug for In<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("In")
            .field("val", &self.val)
            .finish_non_exhaustive()
    }
}

impl<'a> In<'a> {
    /// The input of `call`, whose model is `tables`. A call with no input reads as an empty structure.
    #[must_use]
    pub fn of(tables: &'static Tables, call: &'a Call) -> Self {
        let val = call
            .arena
            .node(call.root)
            .filter(|_| call.root != NIL)
            .map_or(Val::Null, |n| n.val);
        Self {
            tables,
            call,
            val,
            kind: K_STRUCT,
            target: NIL,
        }
    }

    /// A copy of the call with its string member `key` reading `text`, if the input has that member (IAM reads a name typed in
    /// another case in the spelling it was made with, so every handler sees one spelling).
    #[must_use]
    pub fn with_text(&self, key: &str, text: &str) -> Option<Call> {
        let Val::Obj(first) = self.val else {
            return None;
        };
        let mut at = first;
        let mut found = None;
        while let Some(n) = self.call.arena.node(at).filter(|_| at != NIL) {
            if self.tables.member(n.member).is_some_and(|m| m.wire == key) {
                found = Some(at);
            }
            at = n.next;
        }
        let at = found?;
        let mut call = self.call.duplicate();
        let val = call.arena.push_text(text);
        call.arena.set(at, val);
        Some(call)
    }

    /// The call this input belongs to.
    #[must_use]
    pub fn call(&self) -> &'a Call {
        self.call
    }

    /// Who is calling.
    #[must_use]
    pub fn caller(&self) -> &'a Caller {
        &self.call.caller
    }

    /// The caller's account.
    #[must_use]
    pub fn account(&self) -> &'a str {
        &self.call.caller.account_id
    }

    /// The region the call was signed for.
    #[must_use]
    pub fn region(&self) -> &'a str {
        &self.call.caller.region
    }

    /// The value of member `m`.
    fn at(&self, val: Val, member: u32) -> Self {
        let (kind, target) = self
            .tables
            .member(member)
            .map_or((u8::MAX, NIL), |m| (m.kind, m.target));
        Self {
            val,
            kind,
            target,
            ..*self
        }
    }

    /// A structure's member by its JSON name, or a map's value by its key. If the tree holds a name twice, the last one wins, as
    /// [`aws_schema::view::View::get`] takes it. The decoder refuses a repeated member or key, so this only matters for a tree built
    /// some other way.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Self> {
        match (self.kind, self.val) {
            (K_MAP, _) => self
                .pairs()
                .filter(|(k, _)| *k == key)
                .last()
                .map(|(_, v)| v),
            (_, Val::Obj(first)) => {
                let (mut at, mut found) = (first, None);
                while at != NIL {
                    let n = self.call.arena.node(at)?;
                    if self.tables.member(n.member).is_some_and(|m| m.wire == key) {
                        found = Some(self.at(n.val, n.member));
                    }
                    at = n.next;
                }
                found
            }
            _ => None,
        }
    }

    /// A structure's members that are set, by their JSON names, in the order sent.
    pub fn members(self) -> impl Iterator<Item = (&'static str, Self)> + 'a {
        let mut at = match self.val {
            Val::Obj(first) if self.kind != K_MAP => first,
            _ => NIL,
        };
        std::iter::from_fn(move || {
            let n = self.call.arena.node(at).filter(|_| at != NIL)?;
            at = n.next;
            let name = self.tables.member(n.member).map_or("", |m| m.wire);
            Some((name, self.at(n.val, n.member)))
        })
    }

    /// The text of a string (or of a timestamp written as one).
    #[must_use]
    pub fn as_str(&self) -> Option<&'a str> {
        self.call.arena.str_of(&self.call.body, self.val)
    }

    /// The bytes of a blob, already decoded from base64 by the gateway.
    #[must_use]
    pub fn as_bytes(&self) -> Option<&'a [u8]> {
        self.call.arena.bytes_of(self.val)
    }

    /// An integer. A number the model calls fractional reads as one when it has no fraction, as `5` did read from JSON.
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self.val {
            Val::Int(n) => Some(n),
            #[allow(clippy::cast_possible_truncation)]
            // WHY: only a whole number inside i64's range is taken, so the cast is exact.
            Val::Float(f) if f.fract() == 0.0 && f.abs() < 9.0e18 => Some(f as i64),
            _ => None,
        }
    }

    /// A number, whole or not.
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        match self.val {
            #[allow(clippy::cast_precision_loss)]
            Val::Int(n) => Some(n as f64),
            Val::Float(f) => Some(f),
            _ => None,
        }
    }

    /// A boolean.
    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        match self.val {
            Val::Bool(b) => Some(b),
            _ => None,
        }
    }

    /// A list's items; `None` for anything else.
    #[must_use]
    pub fn as_array(&self) -> Option<Vec<Self>> {
        let (K_LIST, Val::Seq(first)) = (self.kind, self.val) else {
            return None;
        };
        let mut items = Vec::new();
        let mut at = first;
        while let Some(n) = self.call.arena.node(at).filter(|_| at != NIL) {
            items.push(self.at(n.val, self.target));
            at = n.next;
        }
        Some(items)
    }

    /// A list's items, none for anything else.
    #[must_use]
    pub fn items(&self) -> Vec<Self> {
        self.as_array().unwrap_or_default()
    }

    /// Whether it is a list with at least one item.
    #[must_use]
    pub fn is_nonempty_list(&self) -> bool {
        matches!((self.kind, self.val), (K_LIST, Val::Seq(first)) if first != NIL)
    }

    /// Whether it is a map.
    #[must_use]
    pub fn is_map(&self) -> bool {
        self.kind == K_MAP && matches!(self.val, Val::Seq(_))
    }

    /// A map's keys and values, in the order sent.
    pub fn pairs(self) -> impl Iterator<Item = (&'a str, Self)> + 'a {
        let first = match (self.kind, self.val) {
            (K_MAP, Val::Seq(first)) => first,
            _ => NIL,
        };
        let mut at = first;
        std::iter::from_fn(move || {
            let k = self.call.arena.node(at).filter(|_| at != NIL)?;
            let v = self.call.arena.node(k.next)?;
            at = v.next;
            let key = self.call.arena.str_of(&self.call.body, k.val)?;
            Some((key, self.at(v.val, self.target.wrapping_add(1))))
        })
    }

    /// A map's keys.
    pub fn keys(self) -> impl Iterator<Item = &'a str> + 'a {
        self.pairs().map(|(k, _)| k)
    }

    /// The value a JSON pointer names (`/routingConfiguration/0/stateMachineVersionArn`).
    #[must_use]
    pub fn pointer(&self, pointer: &str) -> Option<Self> {
        let mut here = *self;
        for part in pointer.split('/').skip(1) {
            here = match here.kind {
                K_LIST => here.as_array()?.into_iter().nth(part.parse().ok()?)?,
                _ => here.get(part)?,
            };
        }
        Some(here)
    }

    /// The text of string member `key`.
    #[must_use]
    pub fn opt(&self, key: &str) -> Option<&'a str> {
        self.get(key)?.as_str()
    }

    /// The text of string member `key`, or `""`.
    #[must_use]
    pub fn s(&self, key: &str) -> &'a str {
        self.opt(key).unwrap_or_default()
    }

    /// The text of string member `key` when it is not empty (ECS reads an empty name as none given).
    #[must_use]
    pub fn nonempty(&self, key: &str) -> Option<&'a str> {
        self.opt(key).filter(|s| !s.is_empty())
    }

    /// Integer member `key`.
    #[must_use]
    pub fn int(&self, key: &str) -> Option<i64> {
        self.get(key)?.as_i64()
    }

    /// Number member `key`.
    #[must_use]
    pub fn num(&self, key: &str) -> Option<f64> {
        self.get(key)?.as_f64()
    }

    /// Boolean member `key`.
    #[must_use]
    pub fn flag(&self, key: &str) -> Option<bool> {
        self.get(key)?.as_bool()
    }

    /// The bytes of blob member `key`.
    #[must_use]
    pub fn bytes(&self, key: &str) -> Option<&'a [u8]> {
        self.get(key)?.as_bytes()
    }

    /// Timestamp member `key`, sent as seconds since the epoch, in milliseconds (rounded). A timestamp written as text reads as
    /// absent, as it did when the handlers read it from JSON.
    #[must_use]
    pub fn time_ms(&self, key: &str) -> Option<i64> {
        #[allow(clippy::cast_possible_truncation)]
        // WHY: seconds since the epoch in ms fit an i64 by far.
        self.num(key).map(|s| (s * 1000.0).round() as i64)
    }

    /// The items of list member `key`, none when it is absent.
    #[must_use]
    pub fn list(&self, key: &str) -> Vec<Self> {
        self.get(key).map(|v| v.items()).unwrap_or_default()
    }

    /// The texts of list member `key`; an item that is no string is left out.
    #[must_use]
    pub fn strings(&self, key: &str) -> Vec<String> {
        self.list(key)
            .iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect()
    }

    /// Map member `key` of strings, as (key, value) pairs in the order sent; a value that is no string reads as `""`.
    #[must_use]
    pub fn string_pairs(&self, key: &str) -> Vec<(String, String)> {
        self.get(key)
            .into_iter()
            .flat_map(Self::pairs)
            .map(|(k, v)| (k.to_owned(), v.as_str().unwrap_or_default().to_owned()))
            .collect()
    }

    /// Map member `key` of strings, by key; a value that is no string reads as `""`.
    #[must_use]
    pub fn string_map(&self, key: &str) -> std::collections::BTreeMap<String, String> {
        self.string_pairs(key).into_iter().collect()
    }

    /// List member `key` of structures with a key and a value (`Tags` of `Key` and `Value`), as pairs in the order sent; a part
    /// that is not there reads as `""`.
    #[must_use]
    pub fn key_values(&self, key: &str, k: &str, v: &str) -> Vec<(String, String)> {
        self.list(key)
            .iter()
            .map(|t| (t.s(k).to_owned(), t.s(v).to_owned()))
            .collect()
    }
}
