//! Running as the function's role. A function's process gets credentials for its execution role: an STS session that IAM resolves,
//! so under `--iam enforce` it has the role's permissions and no others, and under `--iam soft` a call it makes that the role
//! does not allow is logged. The session is made with `AssumeRole` over the peer bus (Lambda is the service acting, so the trust
//! policy is not asked), kept until shortly before it ends, and made again for the next process.
//!
//! Whether AWS would accept the role is checked when a function is created or re-pointed: the role must exist and its trust policy
//! must let `lambda.amazonaws.com` assume it. A role IAM has never heard of is accepted unless IAM is enforcing, because a local
//! account is often created without the roles a template names; the function then runs as the local test identity.

use aws_peers::role_sessions::RoleSessions;
use aws_peers::{Mode, Peers};
use aws_wire::service::Caller;
use serde_json::{Value, json};

use crate::rt::spec::Creds;

/// The role name of `arn:aws:iam::<account>:role/<path>/<name>`.
fn role_name(arn: &str) -> Option<&str> {
    arn.split_once(":role/")
        .map(|(_, rest)| rest.rsplit('/').next().unwrap_or(rest))
}

/// Whether a trust policy lets Lambda, for a function of `account`, assume the role.
fn trusts_lambda(document: &str, account: &str) -> bool {
    aws_iam_policy::trusts(
        document,
        &aws_iam_policy::Assumer {
            principals: &["lambda.amazonaws.com"],
            account,
            source_arn: None,
        },
    )
}

/// `Some(true)` when the role exists and trusts Lambda, `Some(false)` when AWS would refuse it, `None` when IAM cannot say.
pub(crate) async fn check(peers: Option<&Peers>, caller: &Caller, role: &str) -> Option<bool> {
    let peers = peers.filter(|p| p.mode() != Mode::Off)?;
    let name = role_name(role)?;
    let acting = Caller {
        service: Some("lambda".to_owned()),
        ..caller.clone()
    };
    match peers
        .call(
            "lambda",
            &acting,
            "iam",
            "GetRole",
            &json!({"RoleName": name}),
        )
        .await
    {
        Ok(got) => {
            let doc = got
                .pointer("/Role/AssumeRolePolicyDocument")
                .and_then(Value::as_str)?;
            Some(trusts_lambda(doc, &caller.account_id) || peers.mode() != Mode::Enforce)
        }
        Err(e) if e.code.starts_with("NoSuchEntity") => {
            (peers.mode() == Mode::Enforce).then_some(false)
        }
        Err(_) => None,
    }
}

/// Credentials for a process of function `name` that runs as `role`: a session (kept by role and function), or the local test
/// identity when there is no role to assume or nothing to assume it.
pub(crate) async fn credentials(
    sessions: &RoleSessions,
    peers: Option<&Peers>,
    caller: &Caller,
    (role, name): (&str, &str),
    now_ms: i64,
) -> Creds {
    let key = format!("{role}/{name}");
    let session = match sessions.fresh(&key, now_ms) {
        Some(s) => s,
        None => {
            let Some(peers) = peers.filter(|p| p.mode() != Mode::Off) else {
                return crate::rt::test_credentials();
            };
            let session_name = format!("awslambda_{name}_{now_ms}");
            match sessions
                .assume(peers, ("lambda", caller), (role, &session_name), &key)
                .await
            {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!("could not assume {role} for {name}: {}", e.message);
                    return crate::rt::test_credentials();
                }
            }
        }
    };
    Creds {
        key: session.access_key_id,
        secret: session.secret_access_key,
        token: session.session_token,
        expires_ms: session.expires_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trust_policy_must_name_lambda() {
        let lambda = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"lambda.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;
        let ec2 = lambda.replace("lambda", "ec2");
        assert!(trusts_lambda(lambda, "1"));
        assert!(!trusts_lambda(&ec2, "1"));
        // The action matters: a role only for web identity does not let Lambda assume it.
        assert!(!trusts_lambda(
            &lambda.replace("sts:AssumeRole", "sts:AssumeRoleWithWebIdentity"),
            "1"
        ));
        assert_eq!(role_name("arn:aws:iam::1:role/service-role/r"), Some("r"));
    }
}
