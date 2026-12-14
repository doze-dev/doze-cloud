//! A request as the operations read it: the decoded input as JSON (`aws_wire::input::In::to_json`, members by their JSON names,
//! from the path, query, headers and body the gateway decoded), who is calling, and what an operation answers. The operations
//! keep much of what they are sent as documents, so they read JSON; it is built from the decoded tree, not by parsing the body.

use aws_schema::tables::Tables;
use aws_wire::ApiError;
use aws_wire::input::In;
use aws_wire::service::{Call, Caller};
use serde_json::Value;

/// One decoded request.
#[derive(Debug)]
pub(crate) struct Req {
    pub(crate) body: Value,
    pub(crate) caller: Caller,
    /// The time of the request, epoch milliseconds.
    pub(crate) now_ms: i64,
    /// A client certificate made before the actor ran (`GenerateClientCertificate`): its PEM and its private key.
    pub(crate) made: Option<(String, String)>,
}

impl Req {
    /// The request `call` of the model `tables` (v1's or v2's).
    pub(crate) fn new(call: &Call, tables: &'static Tables, now_ms: i64) -> Self {
        Self {
            body: In::of(tables, call).to_json(),
            // WHY: the call is consumed by the actor; the caller travels with the parsed request.
            caller: call.caller.clone(),
            now_ms,
            made: None,
        }
    }

    pub(crate) fn region(&self) -> &str {
        &self.caller.region
    }

    pub(crate) fn account(&self) -> &str {
        &self.caller.account_id
    }

    /// A string member, or `""`.
    pub(crate) fn s(&self, key: &str) -> &str {
        self.opt(key).unwrap_or_default()
    }

    pub(crate) fn opt(&self, key: &str) -> Option<&str> {
        self.body.get(key).and_then(Value::as_str)
    }

    pub(crate) fn flag(&self, key: &str) -> Option<bool> {
        self.body.get(key).and_then(Value::as_bool)
    }

    pub(crate) fn int(&self, key: &str) -> Option<i64> {
        self.body.get(key).and_then(Value::as_i64)
    }

    pub(crate) fn value(&self, key: &str) -> Option<&Value> {
        self.body.get(key).filter(|v| !v.is_null())
    }

    /// Epoch seconds, as v1 writes a timestamp, to the millisecond (two things made in one second are told apart, as AWS's slower
    /// calls are).
    pub(crate) fn now_secs(&self) -> f64 {
        self.now_ms as f64 / 1000.0
    }

    /// ISO 8601, as v2 writes a timestamp.
    pub(crate) fn now_iso(&self) -> String {
        aws_core::time::format_iso8601_ms(self.now_ms)
    }

    /// The patch operations of an `Update*`.
    pub(crate) fn patches(&self) -> Vec<crate::patch::Patch> {
        crate::patch::of(self.value("patchOperations"))
    }
}

/// What an operation answers: its output as JSON, and a status when it is not the model's.
#[derive(Debug, Default)]
pub(crate) struct Out {
    pub(crate) json: Value,
    pub(crate) status: Option<u16>,
    /// A test invocation found by the actor, served after it answers (its result is the operation's output).
    pub(crate) pending: Option<Box<crate::plane::test::Pending>>,
}

impl From<Value> for Out {
    fn from(json: Value) -> Self {
        Self {
            json,
            status: None,
            pending: None,
        }
    }
}

/// An operation's result.
pub(crate) type Res = Result<Out, ApiError>;

/// An answer with nothing in it.
pub(crate) fn none() -> Res {
    Ok(Out::default())
}

/// A random id of `n` characters from `[a-z0-9]`, as API Gateway's ids are.
pub(crate) fn new_id(n: usize) -> Result<String, aws_seal::random::NoRandomness> {
    aws_seal::random::text(b"abcdefghijklmnopqrstuvwxyz0123456789", n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_lower_case_letters_and_digits() -> Result<(), aws_seal::random::NoRandomness> {
        let id = new_id(10)?;
        assert_eq!(id.len(), 10);
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        );
        assert_ne!(id, new_id(10)?);
        Ok(())
    }
}
