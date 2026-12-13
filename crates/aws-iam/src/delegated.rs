//! What a finalized delegation request (`delegation`) gives: its exchange token, the credentials STS's `GetDelegatedAccessToken`
//! trades it for, and IAM's `GetHumanReadableSummary` of a request.
//!
//! The exchange token is a JSON Web Token signed with HMAC-SHA-256 under the account's session key (the user guide's example token
//! begins with an HS256 header). It names the request and the identity that accepted it, and is good until the delegated access ends:
//! "Credentials expire at: release time + approved duration"; it may be exchanged more than once in that time, and every set of
//! credentials ends then too.
//!
//! AWS writes the summary with a language model; here it is a fixed, plain sentence per fact of the request, in English whatever the
//! locale asked (the locale is echoed).

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::core::Core;
use crate::delegation::{Delegation, State};
use crate::entity::new_id;
use crate::errors::invalid_input;
use crate::model::Kind;
use crate::outbound::b64url;
use crate::session::{Session, SessionKind, mac, same};

fn invalid_token() -> ApiError {
    ApiError::new(
        400,
        "ValidationError",
        "The trade-in token is not valid: it was not issued by this account's IAM.",
    )
}

impl Core {
    /// The exchange token of a finalized request.
    pub(crate) fn trade_in_token(&self, d: &Delegation) -> String {
        let header = b64url(br#"{"alg":"HS256","typ":"JWT"}"#);
        let claims = json!({
            "jti": d.id, "sub": d.approver, "iss": format!("arn:aws:iam::{}:root", d.owner_account.as_deref().unwrap_or(&d.requestor)),
            "iat": d.updated_ms / 1000, "exp": (d.updated_ms / 1000) + d.session_secs,
        });
        let signed = format!("{header}.{}", b64url(claims.to_string().as_bytes()));
        let tag = mac(&self.account().signing_key, signed.as_bytes());
        format!("{signed}.{}", b64url(&tag))
    }

    /// The request an exchange token names, if this account signed the token.
    fn redeem(&self, token: &str) -> Result<(Delegation, i64), ApiError> {
        let (signed, tag) = token.rsplit_once('.').ok_or_else(invalid_token)?;
        let tag = aws_webhook::jwt::b64url(tag).ok_or_else(invalid_token)?;
        if !same(&mac(&self.account().signing_key, signed.as_bytes()), &tag) {
            return Err(invalid_token());
        }
        let claims = signed
            .split('.')
            .nth(1)
            .and_then(aws_webhook::jwt::b64url)
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .ok_or_else(invalid_token)?;
        let id = claims
            .get("jti")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let exp = claims.get("exp").and_then(Value::as_i64).unwrap_or(0);
        let d = self
            .held
            .delegations
            .get(id)
            .filter(|d| d.state == State::Finalized)
            .ok_or_else(invalid_token)?;
        Ok((d.clone(), exp * 1000))
    }

    /// STS `GetDelegatedAccessToken`: credentials of the identity that accepted the request, until the delegated access ends.
    pub(crate) fn delegated_access_token(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let (d, expires_ms) = self.redeem(r.s("TradeInToken"))?;
        if expires_ms <= self.now_ms() {
            return Err(ApiError::modeled(
                "ExpiredTradeInTokenException",
                "The trade-in token has expired.",
            ));
        }
        let account = d
            .owner_account
            .clone()
            .unwrap_or_else(|| d.requestor.clone());
        let approver = d
            .approver
            .clone()
            .unwrap_or_else(|| format!("arn:aws:iam::{account}:root"));
        let mut s = Session {
            kind: SessionKind::User,
            account: account.clone(),
            subject: approver.clone(),
            name: String::new(),
            id: account.clone(),
            expires_ms,
            policy: None,
            tags: Vec::new(),
            source_identity: None,
            nonce: new_id("")?,
            mfa_ms: None,
        };
        if let Some((_, rest)) = approver.split_once(":assumed-role/")
            && let Some((role, name)) = rest.split_once('/')
        {
            let role_id = self
                .entity(Kind::Role, role)
                .map_or_else(|_| new_id("AROA"), |e| Ok(e.id.clone()))?;
            s.kind = SessionKind::Role;
            s.subject = format!("arn:aws:iam::{account}:role/{role}");
            s.name = name.to_owned();
            s.id = format!("{role_id}:{name}");
        } else if let Some((_, rest)) = approver.split_once(":user/")
            && let Ok(u) = self.entity(Kind::User, rest.rsplit('/').next().unwrap_or(rest))
        {
            s.id.clone_from(&u.id);
        }
        Ok(json!({"Credentials": self.credentials(&s), "AssumedPrincipal": approver}))
    }

    /// `GetHumanReadableSummary` of a delegation request (the only entity type the model names).
    pub(crate) fn human_readable_summary(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let arn = r.s("EntityArn");
        let Some((_, id)) = arn.split_once(":delegation-request/") else {
            return Err(invalid_input(format!(
                "{arn} is not a delegation request: delegation-request is the only entity type that can be summarized."
            )));
        };
        let d = self.delegation(id)?;
        Ok(json!({
            "SummaryContent": summary(d, self.now_ms()),
            "Locale": r.opt("Locale").unwrap_or("en"),
            "SummaryState": "AVAILABLE",
        }))
    }
}

/// The plain summary of a request: who asks, for what, for how long, and where it stands.
fn summary(d: &Delegation, now: i64) -> String {
    let permissions: Value = serde_json::from_str(&d.permissions).unwrap_or(Value::Null);
    let mut out = format!(
        "Account {} asks for temporary access to {} for {}.",
        d.requestor,
        d.owner_account.as_deref().map_or_else(
            || "any account that takes this request".to_owned(),
            |a| format!("account {a}")
        ),
        duration(d.session_secs)
    );
    if let Some(t) = permissions.get("PolicyTemplateArn").and_then(Value::as_str) {
        out.push_str(&format!(
            " The permissions come from the policy template {t}."
        ));
    }
    for p in permissions
        .get("Parameters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = p.get("Name").and_then(Value::as_str).unwrap_or_default();
        let values: Vec<&str> = p
            .get("Values")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        out.push_str(&format!(" {name} is {}.", values.join(", ")));
    }
    out.push_str(&format!(
        " The requestor describes it as \"{}\".",
        d.description
    ));
    if let Some(m) = &d.message {
        out.push_str(&format!(" Its message: \"{}\".", m.trim_end_matches('.')));
    }
    out.push_str(&format!(
        " The request is {}.",
        d.state_at(now).to_lowercase().replace('_', " ")
    ));
    out
}

fn duration(secs: i64) -> String {
    let (h, m) = (secs / 3600, (secs % 3600) / 60);
    match (h, m) {
        (0, m) => format!("{m} minutes"),
        (1, 0) => "1 hour".to_owned(),
        (h, 0) => format!("{h} hours"),
        (h, m) => format!("{h} hours {m} minutes"),
    }
}
