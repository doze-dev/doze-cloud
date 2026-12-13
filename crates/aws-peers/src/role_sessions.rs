//! Sessions a service makes for a role it acts as (a function's execution role, a state machine's, a schedule's): `AssumeRole`
//! over the bus, kept until shortly before they end, and forgotten once they have. Each service keys its sessions as it needs
//! (Lambda by role and function, Step Functions and Scheduler by role).

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use aws_wire::ApiError;
use aws_wire::service::Caller;
use serde_json::{Value, json};

use crate::Peers;

/// How long a session is asked for, in seconds: STS's default and the most a role allows unless it says more.
pub const SESSION_SECONDS: u32 = 3600;

/// A session this close to its end is made again rather than handed out: a call that starts with it must not outlive it.
pub const RENEW_BEFORE_MS: i64 = 10 * 60 * 1000;

/// Credentials for a role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: String,
    /// When they stop working, in milliseconds since the epoch; 0 when STS did not say.
    pub expires_ms: i64,
}

impl Session {
    /// `base` acting as this session: its keys, no service.
    #[must_use]
    pub fn caller(&self, base: &Caller) -> Caller {
        Caller {
            access_key_id: self.access_key_id.clone(),
            session_token: Some(self.session_token.clone()),
            service: None,
            ..base.clone()
        }
    }
}

/// The sessions made so far, by the key each service gives.
#[derive(Debug, Default)]
pub struct RoleSessions {
    made: Mutex<HashMap<String, Session>>,
}

impl RoleSessions {
    /// The session kept under `key`, when it is not near its end. Sessions that have ended are forgotten.
    #[must_use]
    pub fn fresh(&self, key: &str, now_ms: i64) -> Option<Session> {
        let mut made = self.lock();
        made.retain(|_, s| s.expires_ms > now_ms);
        made.get(key)
            .filter(|s| s.expires_ms - now_ms > RENEW_BEFORE_MS)
            .cloned()
    }

    /// Assumes `role` as service `acting` for `caller`, with session name `name`, and keeps the session under `key`.
    ///
    /// # Errors
    /// STS's refusal, or an internal error when it answered no credentials.
    pub async fn assume(
        &self,
        peers: &Peers,
        (acting, caller): (&str, &Caller),
        (role, name): (&str, &str),
        key: &str,
    ) -> Result<Session, ApiError> {
        let session = assume(peers, (acting, caller), (role, name), SESSION_SECONDS).await?;
        self.lock().insert(key.to_owned(), session.clone());
        Ok(session)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Session>> {
        self.made.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    fn keep(&self, key: &str, session: Session) {
        self.lock().insert(key.to_owned(), session);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.lock().len()
    }
}

/// Assumes `role` as service `acting` for `caller`, with session name `name` (cut to STS's 64 characters), for `seconds`; the
/// session is not kept (a task's own session, a session made for one check).
///
/// # Errors
/// STS's refusal, or an internal error when it answered no credentials.
pub async fn assume(
    peers: &Peers,
    (acting, caller): (&str, &Caller),
    (role, name): (&str, &str),
    seconds: u32,
) -> Result<Session, ApiError> {
    let name: String = name.chars().take(64).collect();
    let ask = json!({"RoleArn": role, "RoleSessionName": name, "DurationSeconds": seconds});
    let got = peers
        .call(acting, caller, "sts", "AssumeRole", &ask)
        .await?;
    let c = got.get("Credentials").ok_or_else(|| {
        ApiError::internal(format!("{role} was assumed and no credentials came back"))
    })?;
    Ok(Session {
        access_key_id: text(c, "AccessKeyId"),
        secret_access_key: text(c, "SecretAccessKey"),
        session_token: text(c, "SessionToken"),
        expires_ms: expiration_ms(c.get("Expiration")),
    })
}

fn text(c: &Value, key: &str) -> String {
    c.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// STS's `Expiration`: seconds since the epoch over the bus, or an RFC 3339 time.
fn expiration_ms(v: Option<&Value>) -> i64 {
    match v {
        #[allow(clippy::cast_possible_truncation)]
        // WHY: seconds since the epoch in milliseconds fit an i64 by far.
        Some(Value::Number(n)) => n.as_f64().map_or(0, |s| (s * 1000.0) as i64),
        Some(Value::String(s)) => aws_core::time::parse_rfc3339(s).map_or(0, |s| s * 1000),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ending(at: i64) -> Session {
        Session {
            access_key_id: "ASIA".into(),
            secret_access_key: "s".into(),
            session_token: "t".into(),
            expires_ms: at,
        }
    }

    #[test]
    fn a_session_is_handed_out_until_near_its_end_and_forgotten_after() {
        let sessions = RoleSessions::default();
        let now = 1_000_000_000;
        sessions.keep("r", ending(now + RENEW_BEFORE_MS + 1));
        sessions.keep("old", ending(now - 1));
        assert_eq!(
            sessions.fresh("r", now),
            Some(ending(now + RENEW_BEFORE_MS + 1))
        );
        // The ended one went when the cache was next read.
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions.fresh("r", now + 2), None);
        assert_eq!(
            sessions.len(),
            1,
            "near its end is renewed, not yet forgotten"
        );
        assert_eq!(sessions.fresh("r", now + RENEW_BEFORE_MS + 1), None);
        assert_eq!(sessions.len(), 0);
    }

    #[test]
    fn an_expiration_is_read_as_seconds_or_as_a_time() {
        assert_eq!(
            expiration_ms(Some(&json!(1_700_000_000))),
            1_700_000_000_000
        );
        assert_eq!(
            expiration_ms(Some(&json!("2023-11-14T22:13:20Z"))),
            1_700_000_000_000
        );
        assert_eq!(expiration_ms(None), 0);
    }
}
