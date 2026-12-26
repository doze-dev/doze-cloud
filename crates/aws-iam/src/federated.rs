//! A role's trust in an identity provider: whether the role's trust policy lets somebody with a token of an OpenID Connect provider
//! (`AssumeRoleWithWebIdentity`) or an assertion of a SAML provider (`AssumeRoleWithSAML`) assume it. The provider is the
//! `Federated` principal, and what the token or assertion says is what the policy's conditions read. As for every other permission,
//! soft mode logs a refusal and goes on, and enforce mode refuses.

use aws_iam_policy::{Context, Policies, Request, Subject, Verdict};
use aws_peers::Mode;
use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::Value;

use crate::accesslog::Seen;
use crate::core::Core;
use crate::model::Kind;
use crate::saml::Assertion;

/// Who asks for which role, and what is known of them.
pub(crate) struct Federated<'a> {
    pub(crate) action: &'a str,
    pub(crate) role_arn: &'a str,
    pub(crate) role: &'a str,
    /// The provider's ARN.
    pub(crate) provider: &'a str,
    /// The condition keys of the token or the assertion.
    pub(crate) says: Context,
}

/// The condition keys of a web identity token: `<issuer>:aud`, `:sub` and `:amr`. (memory) AWS reads `aud` from the token's `azp`
/// when it has one. AWS has no keys for a provider's other claims.
pub(crate) fn web_keys(issuer: &str, claims: &Value) -> Context {
    let mut c = Context::new();
    let texts = |claim: &str| -> Vec<String> {
        match claims.get(claim) {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        }
    };
    let azp = texts("azp");
    let aud = if azp.is_empty() { texts("aud") } else { azp };
    for (key, values) in [("aud", aud), ("sub", texts("sub")), ("amr", texts("amr"))] {
        if !values.is_empty() {
            c.set_many(&format!("{issuer}:{key}"), values);
        }
    }
    c
}

/// The condition keys of a SAML assertion (AWS's list for IAM; the `eduPerson` attributes are not read).
pub(crate) fn saml_keys(a: &Assertion, account: &str, provider: &str, qualifier: &str) -> Context {
    let mut c = Context::new();
    c.set("saml:aud", a.recipient.clone())
        .set("saml:iss", a.issuer.clone())
        .set("saml:sub", a.name_id.clone())
        .set("saml:sub_type", a.subject_type())
        .set("saml:namequalifier", qualifier)
        .set("saml:doc", format!("{account}/{provider}"));
    c
}

impl Core {
    /// Whether the role trusts them.
    ///
    /// # Errors
    /// In enforce mode, AWS's `AccessDenied` when it does not. A role this account does not have trusts nobody.
    pub(crate) fn trusts(&mut self, r: &In<'_>, who: Federated<'_>) -> Result<(), ApiError> {
        if self.mode == Mode::Off {
            return Ok(());
        }
        let mut context = self.base_context(r.caller(), who.says);
        context.set(
            "sts:RoleSessionName",
            r.opt("RoleSessionName").unwrap_or_default(),
        );
        let trust = self
            .entity(Kind::Role, who.role)
            .ok()
            .and_then(|role| role.trust.as_deref())
            .and_then(aws_iam_policy::parse)
            .and_then(Result::ok);
        let trust: Vec<_> = trust.iter().collect();
        let decision = aws_iam_policy::evaluate(
            &Policies {
                resource: Some(&trust),
                ..Policies::default()
            },
            &Request {
                action: who.action,
                resource: who.role_arn,
                context: &context,
                subject: &Subject {
                    arns: vec![who.provider.to_owned()],
                    ..Subject::default()
                },
            },
        );
        let reason = match decision.verdict {
            Verdict::Allow => "the role's trust policy names the identity provider",
            Verdict::ExplicitDeny => "with an explicit deny in the role's trust policy",
            Verdict::ImplicitDeny => {
                "because the role's trust policy does not allow it for this identity provider and what its token says"
            }
        };
        self.seen.push(Seen {
            principal: who.provider.to_owned(),
            role: None,
            action: who.action.to_owned(),
            resource: who.role_arn.to_owned(),
            decision: match decision.verdict {
                Verdict::Allow => "allowed",
                Verdict::ExplicitDeny => "explicitDeny",
                Verdict::ImplicitDeny => "implicitDeny",
            },
            reason: reason.into(),
            by: None,
            at_ms: self.now_ms(),
        });
        if decision.allowed() {
            return Ok(());
        }
        // (memory) AWS's sentence, as commonly reported; it names neither the role nor the reason.
        let message = format!("Not authorized to perform {}", who.action);
        if self.mode == Mode::Enforce {
            return Err(ApiError::new(403, "AccessDenied", message));
        }
        tracing::warn!(
            action = %who.action,
            resource = %who.role_arn,
            unreliable = !decision.unsupplied.is_empty(),
            "iam soft mode: this request would be refused: {message}: {} for {}, {reason}",
            who.role_arn,
            who.provider,
        );
        Ok(())
    }
}
