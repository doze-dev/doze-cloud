//! Invoking as the schedule's execution role. Scheduler assumes the role (`RoleArn` of the target) and calls the target with the
//! role's credentials, so the target service asks IAM about the role: under `--iam enforce` an invocation may do what the role allows
//! and nothing else; under `--iam soft` what it would be refused is logged and goes through; under `--iam off` nothing is asked.
//!
//! AWS requires the role to trust `scheduler.amazonaws.com`. A role IAM does not know, or one that does not trust Scheduler, fails
//! the invocation under enforce (and is dead-lettered like any failure); under soft the log says so and the invocation is made as
//! Scheduler itself. The session is made with `AssumeRole` over the bus and kept until shortly before it ends.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use aws_peers::role_sessions::{RoleSessions, Session};
use aws_peers::{Mode, Peers};
use aws_wire::service::Caller;
use serde_json::{Value, json};

use crate::deliver::{Failure, Outcome};

/// How long a role stays warned about under soft before a firing says so again.
const WARN_AGAIN_MS: i64 = 60 * 60 * 1000;

/// The sessions made so far, by role, and when each role was last warned about under soft (said once an hour, not on every
/// firing; a role warned about longer ago is forgotten).
#[derive(Debug, Default)]
pub(crate) struct Sessions {
    made: RoleSessions,
    warned: Mutex<HashMap<String, i64>>,
}

impl Sessions {
    /// The caller an invocation is made as: the role's session; Scheduler itself when IAM is off, or (logged) when the role cannot
    /// be assumed under soft. `Err` is the failure of an invocation whose role cannot be assumed under enforce.
    pub(crate) async fn caller(
        &self,
        peers: &Peers,
        base: &Caller,
        role: &str,
        now_ms: i64,
    ) -> Result<Caller, Outcome> {
        let as_service = Caller {
            service: Some("scheduler".to_owned()),
            ..base.clone()
        };
        if peers.mode() == Mode::Off {
            return Ok(as_service);
        }
        if let Some(s) = self.made.fresh(role, now_ms) {
            return Ok(s.caller(base));
        }
        match assume(&self.made, peers, base, role, now_ms).await {
            Ok(s) => Ok(s.caller(base)),
            Err(why) if peers.mode() == Mode::Enforce => {
                Err(Failure::fatal("AccessDeniedException", why))
            }
            Err(why) => {
                if self.first_warning(role, now_ms) {
                    tracing::warn!(
                        "iam soft mode: EventBridge Scheduler invocations as {role} would fail under --iam enforce: {why} (said once an hour per role; invocations go on as Scheduler itself)"
                    );
                }
                Ok(as_service)
            }
        }
    }

    /// Whether `role` has not been warned about within the hour; notes it as warned now. Older notes are forgotten.
    fn first_warning(&self, role: &str, now_ms: i64) -> bool {
        let mut warned = self.warned.lock().unwrap_or_else(PoisonError::into_inner);
        warned.retain(|_, at| now_ms - *at < WARN_AGAIN_MS);
        if warned.contains_key(role) {
            return false;
        }
        warned.insert(role.to_owned(), now_ms);
        true
    }
}

/// Checks the role trusts Scheduler and makes a session for it. The error says what to fix.
async fn assume(
    sessions: &RoleSessions,
    peers: &Peers,
    caller: &Caller,
    role: &str,
    now_ms: i64,
) -> Result<Session, String> {
    let name = role
        .split_once(":role/")
        .map(|(_, rest)| rest.rsplit('/').next().unwrap_or(rest))
        .ok_or_else(|| format!("{role} is not a role ARN"))?;
    let got = peers
        .call("scheduler", caller, "iam", "GetRole", &json!({"RoleName": name}))
        .await
        .map_err(|e| format!("the execution role {role} cannot be read ({}): create it, trusting scheduler.amazonaws.com", e.message))?;
    let trusted = got
        .pointer("/Role/AssumeRolePolicyDocument")
        .and_then(Value::as_str)
        .is_none_or(|doc| trusts_scheduler(doc, &caller.account_id));
    if !trusted {
        // (memory) the wording of AWS's refusal is not recorded.
        return Err(format!(
            "the execution role {role} does not trust scheduler.amazonaws.com: add it as a Service principal of the role's trust policy"
        ));
    }
    let session_name = format!("scheduler-{now_ms}");
    sessions
        .assume(peers, ("scheduler", caller), (role, &session_name), role)
        .await
        .map_err(|e| {
            format!(
                "the execution role {role} could not be assumed: {}",
                e.message
            )
        })
}

/// Whether a trust policy lets EventBridge Scheduler, for a schedule of `account`, assume the role.
pub(crate) fn trusts_scheduler(document: &str, account: &str) -> bool {
    aws_iam_policy::trusts(
        document,
        &aws_iam_policy::Assumer {
            principals: &["scheduler.amazonaws.com"],
            account,
            source_arn: None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_is_warned_about_once_an_hour_and_forgotten_after() {
        let s = Sessions::default();
        assert!(s.first_warning("r", 0));
        assert!(!s.first_warning("r", 1000));
        assert!(s.first_warning("r2", 2000));
        let count = || {
            s.warned
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .len()
        };
        assert_eq!(count(), 2);
        // An hour on, both are forgotten: the set holds only the roles warned about within the hour.
        assert!(s.first_warning("r3", WARN_AGAIN_MS + 2000));
        assert_eq!(count(), 1);
        assert!(s.first_warning("r", WARN_AGAIN_MS + 3000));
    }
}
