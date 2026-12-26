//! STS: who a request is, and the sessions that give someone else's identity for a while.
//!
//! With IAM **off** or **soft**, a role can be assumed by anyone and a role that does not exist can be assumed too: a session is
//! made for its ARN. Real accounts refuse both, but a deploy tool's first act is to assume roles (CDK's bootstrap roles) that a
//! local account has never been told about. Under **enforce**, `AssumeRole` needs the role's trust policy (see `authz`).

use aws_model_sts::Operation;
use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

use crate::answer::secs;
use crate::core::Core;
use crate::entity::new_id;
use crate::federated::{self, Federated};
use crate::model::Kind;
use crate::oidc;
use crate::session::{Session, SessionKind};

const MIN_SECS: i64 = 900;
const MAX_ROLE_SECS: i64 = 43_200;
const DEFAULT_ROLE_SECS: i64 = 3600;
const DEFAULT_USER_SECS: i64 = 43_200;
const MAX_USER_SECS: i64 = 129_600;

/// Whom a session is for, and for how long.
struct Who<'a> {
    kind: SessionKind,
    subject: &'a str,
    name: &'a str,
    id: String,
    secs: i64,
}

/// Who a request is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Identity {
    pub(crate) arn: String,
    pub(crate) user_id: String,
    pub(crate) account: String,
}

fn validation(message: impl Into<String>) -> ApiError {
    ApiError::new(400, "ValidationError", message)
}

impl Core {
    /// The identity behind a call: a session if it carried a good token, an IAM user if its key is one, else the account root.
    pub(crate) fn identify(&self, r: &In<'_>) -> Identity {
        let account = r.account().to_owned();
        let key = self.account().signing_key;
        if let Some(token) = r.caller().session_token.as_deref()
            && let Ok(s) = Session::verify(token, &key, self.now_ms())
        {
            return session_identity(&s);
        }
        if let Some(k) = self.keys.get(&r.caller().access_key_id)
            && let Ok(u) = self.entity(Kind::User, &k.user)
        {
            return Identity {
                arn: u.arn.clone(),
                user_id: u.id.clone(),
                account,
            };
        }
        Identity {
            arn: format!("arn:aws:iam::{account}:root"),
            user_id: account.clone(),
            account,
        }
    }

    pub(crate) fn run_sts(&mut self, op: u32, r: &In<'_>) -> Result<Value, ApiError> {
        match Operation::from_index(op) {
            Some(Operation::GetCallerIdentity) => {
                let i = self.identify(r);
                Ok(json!({"UserId": i.user_id, "Account": i.account, "Arn": i.arn}))
            }
            Some(Operation::AssumeRole) => self.assume_role(r),
            Some(Operation::AssumeRoleWithWebIdentity) => {
                self.assume_with_token(r, "WebIdentityToken")
            }
            Some(Operation::AssumeRoleWithSAML) => self.assume_with_saml(r),
            Some(Operation::AssumeRoot) => self.assume_root(r),
            Some(Operation::GetSessionToken) => self.get_session_token(r),
            Some(Operation::GetFederationToken) => self.get_federation_token(r),
            Some(Operation::GetAccessKeyInfo) => self.get_access_key_info(r),
            Some(Operation::GetWebIdentityToken) => self.web_identity_token(r),
            Some(Operation::GetDelegatedAccessToken) => self.delegated_access_token(r),
            Some(Operation::DecodeAuthorizationMessage) => Err(ApiError::modeled(
                "InvalidAuthorizationMessageException",
                "The message is invalid: doze-cloud has not written an authorization failure message that could be decoded.",
            )),
            _ => Err(ApiError::new(
                501,
                "NotImplemented",
                "This operation is not built in doze-cloud.",
            )),
        }
    }

    /// The credentials block for a session.
    pub(crate) fn credentials(&self, s: &Session) -> Value {
        let key = self.account().signing_key;
        json!({
            "AccessKeyId": s.access_key_id(&key), "SecretAccessKey": s.secret_access_key(&key),
            "SessionToken": s.token(&key), "Expiration": secs(s.expires_ms)
        })
    }

    fn session(&self, who: Who<'_>, r: &In<'_>) -> Result<Session, ApiError> {
        Ok(Session {
            kind: who.kind,
            account: r.account().to_owned(),
            subject: who.subject.to_owned(),
            name: who.name.to_owned(),
            id: who.id,
            expires_ms: self.now_ms() + who.secs * 1000,
            policy: r.opt("Policy").map(str::to_owned),
            tags: r.key_values("Tags", "Key", "Value"),
            source_identity: r.opt("SourceIdentity").map(str::to_owned),
            nonce: new_id("")?,
            mfa_ms: None,
        })
    }

    /// Refuses `action` to a caller that holds a session, of whatever kind. The model: a role's temporary credentials "cannot
    /// call the STS GetFederationToken or GetSessionToken API operations", those of `GetSessionToken` "cannot call any STS API
    /// except AssumeRole or GetCallerIdentity", and those of `GetFederationToken` none "except GetCallerIdentity". A user's own
    /// session shows as the user, so it is told by its token and not by how it is named.
    fn long_term(&self, r: &In<'_>, action: &str) -> Result<(), ApiError> {
        let key = self.account().signing_key;
        let held = r
            .caller()
            .session_token
            .as_deref()
            .is_some_and(|token| Session::verify(token, &key, self.now_ms()).is_ok());
        if held {
            // Memory: the words are AWS's; no recording holds them.
            return Err(ApiError::new(
                403,
                "AccessDenied",
                format!("Cannot call {action} with session credentials"),
            ));
        }
        Ok(())
    }

    /// The IAM user behind the call, by name: whose MFA device a `SerialNumber` must be.
    fn calling_user(&self, r: &In<'_>) -> Option<String> {
        let arn = self.identify(r).arn;
        arn.split_once(":user/")
            .and_then(|(_, rest)| rest.rsplit('/').next())
            .map(str::to_owned)
    }

    fn assume_role(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let arn = r.s("RoleArn");
        let name = role_name_of(arn)?;
        let known = self.entity(Kind::Role, name).ok();
        let max = known.map_or(MAX_ROLE_SECS, |e| e.max_session_secs);
        let duration = r
            .int("DurationSeconds")
            .unwrap_or(DEFAULT_ROLE_SECS.min(max));
        if duration < MIN_SECS {
            return Err(validation(format!(
                "1 validation error detected: Value '{duration}' at 'durationSeconds' failed to satisfy constraint: Member must have value greater than or equal to 900"
            )));
        }
        if duration > max {
            return Err(validation(
                "The requested DurationSeconds exceeds the MaxSessionDuration set for this role.",
            ));
        }
        let role_id = known.map_or_else(|| new_id("AROA"), |e| Ok(e.id.clone()))?;
        let user = self.calling_user(r);
        let mfa = self.spend_mfa(r, user.as_deref())?;
        let session_name = r.s("RoleSessionName");
        let mut s = self.session(
            Who {
                kind: SessionKind::Role,
                subject: arn,
                name: session_name,
                id: format!("{role_id}:{session_name}"),
                secs: duration,
            },
            r,
        )?;
        s.mfa_ms = mfa;
        Ok(json!({
            "Credentials": self.credentials(&s),
            "AssumedRoleUser": {"AssumedRoleId": s.id, "Arn": format!("arn:aws:sts::{}:assumed-role/{name}/{session_name}", r.account())},
            "SourceIdentity": s.source_identity,
        }))
    }

    /// `AssumeRoot`: short-lived credentials (at most 900 seconds) for the root of the target account, to do one privileged task.
    /// Like the other soft-mode sessions it carries no policy of its own yet; the task policy is not evaluated.
    fn assume_root(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let target = r.s("TargetPrincipal");
        let duration = r.int("DurationSeconds").unwrap_or(MIN_SECS);
        let s = self.session(
            Who {
                kind: SessionKind::Role,
                subject: &format!("arn:aws:iam::{target}:root"),
                name: "root",
                id: format!("{target}:root"),
                secs: duration,
            },
            r,
        )?;
        Ok(json!({"Credentials": self.credentials(&s), "SourceIdentity": s.source_identity}))
    }

    /// `AssumeRoleWithSAML`: the response's signature is verified against the provider's metadata (`samltrust`), and the signed
    /// assertion is read for its subject, issuer, recipient and AWS attributes, and echoed as AWS echoes them.
    fn assume_with_saml(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let arn = r.s("RoleArn");
        let name = role_name_of(arn)?;
        let duration = r.int("DurationSeconds").unwrap_or(DEFAULT_ROLE_SECS);
        let known = self.entity(Kind::Role, name).ok();
        if duration < MIN_SECS || duration > known.map_or(MAX_ROLE_SECS, |e| e.max_session_secs) {
            return Err(validation("DurationSeconds is out of range for this role."));
        }
        let assertion = self.signed_assertion(r.s("PrincipalArn"), r.s("SAMLAssertion"))?;
        // AWS takes the session name from the assertion's RoleSessionName attribute. (memory) An assertion without one is
        // given a fixed name here.
        let session_name = assertion
            .role_session_name
            .clone()
            .unwrap_or_else(|| "saml-session".to_owned());
        let role_id = known.map_or_else(|| new_id("AROA"), |e| Ok(e.id.clone()))?;
        // The provider's name, from `arn:aws:iam::<account>:saml-provider/<name>`.
        let provider = r
            .s("PrincipalArn")
            .split_once(":saml-provider/")
            .map_or("", |(_, n)| n);
        // (memory) AWS documents NameQualifier as BASE64(SHA1(issuer + account id + "/" + provider name)).
        let qualifier = aws_core::base64::encode(&Sha1::digest(
            format!("{}{}/{provider}", assertion.issuer, r.account()).as_bytes(),
        ));
        self.trusts(
            r,
            Federated {
                action: "sts:AssumeRoleWithSAML",
                role_arn: arn,
                role: name,
                provider: r.s("PrincipalArn"),
                says: federated::saml_keys(&assertion, r.account(), provider, &qualifier),
            },
        )?;
        let mut s = self.session(
            Who {
                kind: SessionKind::Role,
                subject: arn,
                name: &session_name,
                id: format!("{role_id}:{session_name}"),
                secs: duration,
            },
            r,
        )?;
        s.source_identity.clone_from(&assertion.source_identity);
        let audience = if assertion.recipient.is_empty() {
            &assertion.audience
        } else {
            &assertion.recipient
        };
        Ok(json!({
            "Credentials": self.credentials(&s),
            "AssumedRoleUser": {"AssumedRoleId": s.id, "Arn": format!("arn:aws:sts::{}:assumed-role/{name}/{session_name}", r.account())},
            "Subject": assertion.name_id, "SubjectType": assertion.subject_type(), "Issuer": assertion.issuer,
            "Audience": audience, "NameQualifier": qualifier, "SourceIdentity": s.source_identity,
        }))
    }

    /// `AssumeRoleWithWebIdentity`: the token's signature was verified on the way in (`oidc::verify`); its provider, audience and
    /// expiry are checked here (`Core::claims`), then whether the role trusts them (`federated`), and its subject, issuer and audience echoed.
    fn assume_with_token(&mut self, r: &In<'_>, member: &str) -> Result<Value, ApiError> {
        let arn = r.s("RoleArn");
        let name = role_name_of(arn)?;
        let duration = r.int("DurationSeconds").unwrap_or(DEFAULT_ROLE_SECS);
        let known = self.entity(Kind::Role, name).ok();
        if duration < MIN_SECS || duration > known.map_or(MAX_ROLE_SECS, |e| e.max_session_secs) {
            return Err(validation("DurationSeconds is out of range for this role."));
        }
        let role_id = known.map_or_else(|| new_id("AROA"), |e| Ok(e.id.clone()))?;
        let claims = self.claims(r.s(member))?;
        let session_name = r.s("RoleSessionName");
        let issuer = oidc::provider_url(
            claims
                .get("iss")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let provider = self.issuer_arn(issuer).unwrap_or_default();
        self.trusts(
            r,
            Federated {
                action: "sts:AssumeRoleWithWebIdentity",
                role_arn: arn,
                role: name,
                provider: &provider,
                says: federated::web_keys(issuer, &claims),
            },
        )?;
        let s = self.session(
            Who {
                kind: SessionKind::Role,
                subject: arn,
                name: session_name,
                id: format!("{role_id}:{session_name}"),
                secs: duration,
            },
            r,
        )?;
        let assumed = json!({"AssumedRoleId": s.id, "Arn": format!("arn:aws:sts::{}:assumed-role/{name}/{session_name}", r.account())});
        let text = |k: &str| {
            claims
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Ok(json!({
            "Credentials": self.credentials(&s), "AssumedRoleUser": assumed,
            "SubjectFromWebIdentityToken": text("sub"), "Provider": text("iss"), "Audience": text("aud"),
        }))
    }

    fn get_session_token(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let duration = r.int("DurationSeconds").unwrap_or(DEFAULT_USER_SECS);
        if !(MIN_SECS..=MAX_USER_SECS).contains(&duration) {
            return Err(validation(
                "DurationSeconds must be between 900 and 129600.",
            ));
        }
        self.long_term(r, "GetSessionToken")?;
        let who = self.identify(r);
        let user = self.calling_user(r);
        let mfa = self.spend_mfa(r, user.as_deref())?;
        let mut s = self.session(
            Who {
                kind: SessionKind::User,
                subject: &who.arn,
                name: "",
                id: who.user_id,
                secs: duration,
            },
            r,
        )?;
        s.mfa_ms = mfa;
        Ok(json!({"Credentials": self.credentials(&s)}))
    }

    fn get_federation_token(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let duration = r.int("DurationSeconds").unwrap_or(DEFAULT_USER_SECS);
        if !(MIN_SECS..=MAX_USER_SECS).contains(&duration) {
            return Err(validation(
                "DurationSeconds must be between 900 and 129600.",
            ));
        }
        self.long_term(r, "GetFederationToken")?;
        let name = r.s("Name");
        let s = self.session(
            Who {
                kind: SessionKind::Federated,
                subject: name,
                name,
                id: format!("{}:{name}", r.account()),
                secs: duration,
            },
            r,
        )?;
        Ok(json!({
            "Credentials": self.credentials(&s),
            "FederatedUser": {"FederatedUserId": s.id, "Arn": format!("arn:aws:sts::{}:federated-user/{name}", r.account())},
        }))
    }

    fn get_access_key_info(&self, r: &In<'_>) -> Result<Value, ApiError> {
        // Every key in this account belongs to it; a key doze-cloud did not make is told the same.
        Ok(json!({"Account": r.account()}))
    }
}

/// How a session shows as an identity.
fn session_identity(s: &Session) -> Identity {
    let arn = match s.kind {
        SessionKind::Role => {
            let role = s.subject.rsplit('/').next().unwrap_or_default();
            format!("arn:aws:sts::{}:assumed-role/{role}/{}", s.account, s.name)
        }
        SessionKind::User => s.subject.clone(),
        SessionKind::Federated => {
            format!("arn:aws:sts::{}:federated-user/{}", s.account, s.subject)
        }
    };
    Identity {
        arn,
        user_id: s.id.clone(),
        account: s.account.clone(),
    }
}

/// The role name in a role ARN (`arn:aws:iam::<account>:role/<path>/<name>`).
fn role_name_of(arn: &str) -> Result<&str, ApiError> {
    arn.split_once(":role/")
        .and_then(|(_, rest)| rest.rsplit('/').next())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| validation(format!("Invalid role ARN: {arn}")))
}
