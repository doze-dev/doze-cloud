//! v2's identity operations: `CreateEmailIdentity` and the `PutEmailIdentity*` family, and identity policies.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::answer::secs;
use crate::api::Api;
use crate::core::Core;
use crate::errors::{exists, invalid, not_found};
use crate::identities::dkim_tokens;
use crate::ids::key;
use crate::model::Identity;
use crate::page::page;

/// v2's `DkimAttributes` of an identity.
fn dkim(i: &Identity) -> Value {
    let status = if i.domain { "SUCCESS" } else { "NOT_STARTED" };
    let mut v = json!({
        "SigningEnabled": i.dkim_enabled,
        "Status": status,
        "SigningAttributesOrigin": i.dkim_origin,
    });
    if !i.dkim_tokens.is_empty() {
        crate::answer::put(&mut v, "Tokens", json!(i.dkim_tokens));
        crate::answer::put(&mut v, "CurrentSigningKeyLength", json!("RSA_2048_BIT"));
        crate::answer::put(&mut v, "NextSigningKeyLength", json!("RSA_2048_BIT"));
        crate::answer::put(&mut v, "LastKeyGenerationTimestamp", secs(i.created_ms));
    }
    v
}

fn kind(i: &Identity) -> &'static str {
    if i.domain { "DOMAIN" } else { "EMAIL_ADDRESS" }
}

impl Core {
    pub(crate) fn v2_create_identity(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("EmailIdentity").to_owned();
        if self.identity(r.region(), &name).is_some() {
            return Err(exists(
                Api::V2,
                "",
                format!("Email identity {name} already exist."),
            ));
        }
        if let Some(set) = r.opt("ConfigurationSetName")
            && self.set(r.region(), set).is_none()
        {
            return Err(not_found(
                Api::V2,
                "",
                format!("Configuration set <{set}> does not exist."),
            ));
        }
        let tags = r.key_values("Tags", "Key", "Value").into_iter().collect();
        let set = r.opt("ConfigurationSetName").map(str::to_owned);
        let external = r
            .get("DkimSigningAttributes")
            .and_then(|d| d.get("DomainSigningPrivateKey"))
            .is_some();
        let i = self.make_identity(Api::V2, r.region(), &name)?;
        i.tags = tags;
        i.configuration_set = set;
        if external {
            i.dkim_origin = "EXTERNAL".to_owned();
            i.dkim_tokens = Vec::new();
        }
        Ok(json!({
            "IdentityType": kind(i),
            "VerifiedForSendingStatus": true,
            "DkimAttributes": dkim(i),
        }))
    }

    pub(crate) fn v2_get_identity(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        let mut v = json!({
            "IdentityType": kind(i),
            "FeedbackForwardingStatus": i.forwarding,
            "VerifiedForSendingStatus": i.status == crate::identities::SUCCESS,
            "DkimAttributes": dkim(i),
            "Policies": i.policies,
            "Tags": aws_wire::tags::list(&i.tags),
            "VerificationStatus": i.status,
            "VerificationInfo": {"LastCheckedTimestamp": secs(i.created_ms), "LastSuccessTimestamp": secs(i.created_ms)},
        });
        if !i.mail_from.is_empty() {
            crate::answer::put(
                &mut v,
                "MailFromAttributes",
                json!({
                    "MailFromDomain": i.mail_from, "MailFromDomainStatus": "SUCCESS",
                    "BehaviorOnMxFailure": i.mail_from_mx_failure,
                }),
            );
        }
        if let Some(set) = &i.configuration_set {
            crate::answer::put(&mut v, "ConfigurationSetName", json!(set));
        }
        Ok(v)
    }

    pub(crate) fn v2_list_identities(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let all: Vec<Value> = self
            .identities_in(r.region())
            .into_iter()
            .map(|i| {
                json!({"IdentityType": kind(i), "IdentityName": i.name, "SendingEnabled": true,
                    "VerificationStatus": i.status})
            })
            .collect();
        let (shown, next) = page(Api::V2, &all, r.opt("NextToken"), r.int("PageSize"))?;
        Ok(json!({"EmailIdentities": shown, "NextToken": next}))
    }

    pub(crate) fn v2_delete_identity(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("EmailIdentity");
        self.identity_or(Api::V2, r.region(), name)?;
        self.identities
            .remove(&key(r.region(), &name.trim().to_ascii_lowercase()));
        Ok(json!({}))
    }

    pub(crate) fn v2_put_dkim(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let on = r.flag("SigningEnabled").unwrap_or(false);
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        i.dkim_enabled = on;
        Ok(json!({}))
    }

    pub(crate) fn v2_put_dkim_signing(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let origin = r.s("SigningAttributesOrigin").to_owned();
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        if !i.domain {
            return Err(invalid(
                Api::V2,
                "DKIM signing attributes apply to domain identities only.",
            ));
        }
        i.dkim_tokens = if origin == "EXTERNAL" {
            Vec::new()
        } else {
            dkim_tokens()?
        };
        i.dkim_origin = origin;
        let mut v = json!({"DkimStatus": "SUCCESS"});
        if !i.dkim_tokens.is_empty() {
            crate::answer::put(&mut v, "DkimTokens", json!(i.dkim_tokens));
        }
        Ok(v)
    }

    pub(crate) fn v2_put_feedback(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let on = r.flag("EmailForwardingEnabled").unwrap_or(false);
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        i.forwarding = on;
        Ok(json!({}))
    }

    pub(crate) fn v2_put_mail_from(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let domain = r.s("MailFromDomain").to_owned();
        let behaviour = r.opt("BehaviorOnMxFailure").map(str::to_owned);
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        i.mail_from = domain;
        if let Some(b) = behaviour {
            i.mail_from_mx_failure = b;
        }
        Ok(json!({}))
    }

    pub(crate) fn v2_put_identity_set(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let set = r
            .opt("ConfigurationSetName")
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if let Some(s) = &set
            && self.set(r.region(), s).is_none()
        {
            return Err(not_found(
                Api::V2,
                "",
                format!("Configuration set <{s}> does not exist."),
            ));
        }
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        i.configuration_set = set;
        Ok(json!({}))
    }

    pub(crate) fn v2_put_policy(&mut self, r: &In<'_>, create: bool) -> Result<Value, ApiError> {
        let (name, policy) = (r.s("PolicyName").to_owned(), r.s("Policy").to_owned());
        if serde_json::from_str::<Value>(&policy).map_or(true, |p| !p.is_object()) {
            return Err(invalid(Api::V2, "Policy is not valid JSON."));
        }
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        match (create, i.policies.contains_key(&name)) {
            (true, true) => Err(exists(
                Api::V2,
                "",
                format!("Policy {name} already exists."),
            )),
            (false, false) => Err(not_found(
                Api::V2,
                "",
                format!("Policy {name} does not exist."),
            )),
            _ => {
                i.policies.insert(name, policy);
                Ok(json!({}))
            }
        }
    }

    pub(crate) fn v2_delete_policy(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("PolicyName").to_owned();
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        i.policies
            .remove(&name)
            .ok_or_else(|| not_found(Api::V2, "", format!("Policy {name} does not exist.")))?;
        Ok(json!({}))
    }

    pub(crate) fn v2_get_policies(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        Ok(json!({"Policies": i.policies}))
    }
}
