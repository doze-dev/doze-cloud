//! v2's identity operations: `CreateEmailIdentity` and the `PutEmailIdentity*` family, and identity policies.

use std::collections::BTreeMap;

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::answer::secs;
use crate::api::Api;
use crate::core::Core;
use crate::errors::{exists, invalid, not_found};
use crate::identities::{check_mail_from, dkim_tokens};
use crate::ids::key;
use crate::model::{DkimKeys, Identity};
use crate::page::{check_size, page_or};

/// The zone Easy DKIM's CNAME records point into.
const HOSTED_ZONE: &str = "dkim.amazonses.com";

/// The key length of an identity that was given none.
const DEFAULT_KEY: &str = "RSA_2048_BIT";

/// v2's `DkimAttributes` of an identity, with the key lengths it was given.
fn dkim(i: &Identity, keys: Option<&DkimKeys>) -> Value {
    let status = if i.domain { "SUCCESS" } else { "NOT_STARTED" };
    let mut v = json!({
        "SigningEnabled": i.dkim_enabled,
        "Status": status,
        "SigningAttributesOrigin": i.dkim_origin,
    });
    if !i.dkim_tokens.is_empty() {
        crate::answer::put(&mut v, "Tokens", json!(i.dkim_tokens));
        let (current, next) = keys.map_or((DEFAULT_KEY, DEFAULT_KEY), |k| {
            (k.current.as_str(), k.next.as_str())
        });
        crate::answer::put(&mut v, "SigningHostedZone", json!(HOSTED_ZONE));
        crate::answer::put(&mut v, "CurrentSigningKeyLength", json!(current));
        crate::answer::put(&mut v, "NextSigningKeyLength", json!(next));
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
        let signing = r.get("DkimSigningAttributes");
        let external = signing
            .as_ref()
            .and_then(|d| d.get("DomainSigningPrivateKey"))
            .is_some();
        let length = signing
            .as_ref()
            .and_then(|d| d.opt("NextSigningKeyLength"))
            .filter(|l| *l != DEFAULT_KEY)
            .map(str::to_owned);
        let i = self.make_identity(Api::V2, r.region(), &name)?;
        i.tags = tags;
        i.configuration_set = set;
        if external {
            i.dkim_origin = "EXTERNAL".to_owned();
            i.dkim_tokens = Vec::new();
        }
        let made = i.clone();
        let k = key(r.region(), &name.trim().to_ascii_lowercase());
        // A new identity's first key is of the length asked for, so both lengths are that.
        if let Some(l) = length {
            let both = DkimKeys {
                current: l.clone(),
                next: l,
            };
            self.dkim_keys.insert(k.clone(), both);
        }
        Ok(json!({
            "IdentityType": kind(&made),
            "VerifiedForSendingStatus": true,
            "DkimAttributes": dkim(&made, self.dkim_keys.get(&k)),
        }))
    }

    pub(crate) fn v2_get_identity(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let keys = self
            .dkim_keys
            .get(&key(
                r.region(),
                &r.s("EmailIdentity").trim().to_ascii_lowercase(),
            ))
            .cloned();
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        let mut mail_from = json!({"BehaviorOnMxFailure": i.mail_from_mx_failure});
        if !i.mail_from.is_empty() {
            crate::answer::put(&mut mail_from, "MailFromDomain", json!(i.mail_from));
            crate::answer::put(&mut mail_from, "MailFromDomainStatus", json!("SUCCESS"));
        }
        let mut v = json!({
            "IdentityType": kind(i),
            "FeedbackForwardingStatus": i.forwarding,
            "VerifiedForSendingStatus": i.status == crate::identities::SUCCESS,
            "DkimAttributes": dkim(i, keys.as_ref()),
            "MailFromAttributes": mail_from,
            "Policies": compacted(&i.policies),
            "Tags": aws_wire::tags::list(&i.tags),
            "VerificationStatus": i.status,
            "VerificationInfo": {"LastCheckedTimestamp": secs(i.created_ms), "LastSuccessTimestamp": secs(i.created_ms)},
        });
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
        let size = r.int("PageSize");
        check_size(size, 1000, |n| {
            format!(
                "Value {n} for parameter PageSize is invalid. PageSize must be between 1 and 1000."
            )
        })?;
        let (shown, next) = page_or(&all, r.opt("NextToken"), size, |t| {
            invalid(Api::V2, format!("Invalid NextToken <{t}>."))
        })?;
        Ok(json!({"EmailIdentities": shown, "NextToken": next}))
    }

    pub(crate) fn v2_delete_identity(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("EmailIdentity");
        if !self.remove_identity(r.region(), name) {
            return Err(not_found(
                Api::V2,
                "",
                format!("Email identity {name} does not exist."),
            ));
        }
        Ok(json!({}))
    }

    pub(crate) fn v2_put_dkim(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (on, name) = (
            r.flag("SigningEnabled").unwrap_or(false),
            r.s("EmailIdentity"),
        );
        let i = self.identity_mut(r.region(), name).ok_or_else(|| {
            invalid(
                Api::V2,
                format!("Domain {name} is not verified for DKIM signing."),
            )
        })?;
        i.dkim_enabled = on;
        Ok(json!({}))
    }

    pub(crate) fn v2_put_dkim_signing(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let origin = r.s("SigningAttributesOrigin").to_owned();
        let length = r
            .pointer("/SigningAttributes/NextSigningKeyLength")
            .and_then(|l| l.as_str().map(str::to_owned));
        let k = key(
            r.region(),
            &r.s("EmailIdentity").trim().to_ascii_lowercase(),
        );
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        if !i.domain {
            return Err(invalid(
                Api::V2,
                "DKIM signing attributes apply to domain identities only.",
            ));
        }
        // Easy DKIM keeps its CNAME records when only its settings change: the tokens are made once.
        if origin == "EXTERNAL" {
            i.dkim_tokens = Vec::new();
        } else if i.dkim_tokens.is_empty() {
            i.dkim_tokens = dkim_tokens()?;
        }
        i.dkim_origin = origin;
        let mut v = json!({"DkimStatus": "SUCCESS"});
        if !i.dkim_tokens.is_empty() {
            crate::answer::put(&mut v, "DkimTokens", json!(i.dkim_tokens));
            crate::answer::put(&mut v, "SigningHostedZone", json!(HOSTED_ZONE));
        }
        if let Some(next) = length {
            // The key in use stays until SES rotates to the next one.
            let current = self
                .dkim_keys
                .get(&k)
                .map_or_else(|| DEFAULT_KEY.to_owned(), |d| d.current.clone());
            self.dkim_keys.insert(k, DkimKeys { current, next });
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
        check_mail_from(Api::V2, &i.name, &domain)?;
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
            return Err(invalid(Api::V2, "Unable to parse policy."));
        }
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        match (create, i.policies.contains_key(&name)) {
            (true, true) => Err(exists(
                Api::V2,
                "",
                format!("Policy <{name}> already exists"),
            )),
            (false, false) => Err(no_policy(&name)),
            _ => {
                i.policies.insert(name, policy);
                Ok(json!({}))
            }
        }
    }

    pub(crate) fn v2_delete_policy(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("PolicyName").to_owned();
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        i.policies.remove(&name).ok_or_else(|| no_policy(&name))?;
        Ok(json!({}))
    }

    pub(crate) fn v2_get_policies(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let i = self.identity_or(Api::V2, r.region(), r.s("EmailIdentity"))?;
        Ok(json!({"Policies": compacted(&i.policies)}))
    }
}

fn no_policy(name: &str) -> ApiError {
    not_found(Api::V2, "", format!("Policy <{name}> does not exist"))
}

/// The policies as SES gives them back: each document without the whitespace between its tokens, its members in the order
/// they were written.
fn compacted(policies: &BTreeMap<String, String>) -> BTreeMap<&String, String> {
    policies.iter().map(|(n, p)| (n, compact(p))).collect()
}

/// `json` without the whitespace outside its strings.
fn compact(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    let (mut in_string, mut escaped) = (false, false);
    for c in json.chars() {
        if in_string {
            out.push(c);
            (in_string, escaped) = (escaped || c != '"', !escaped && c == '\\');
        } else if !matches!(c, ' ' | '\t' | '\n' | '\r') {
            out.push(c);
            in_string = c == '"';
        }
    }
    out
}
