//! v1's identity operations: `Verify*`, `Get/Set Identity*`, identity policies, and the old verified-address calls.

use std::collections::BTreeMap;

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Map, Value, json};

use crate::api::Api;
use crate::core::Core;
use crate::errors::invalid;
use crate::identities::{check_mail_from, dkim_tokens, is_domain, v1_word, v2_word};
use crate::model::Identity;
use crate::page::page;

impl Core {
    pub(crate) fn v1_verify_email(&mut self, r: &In<'_>, field: &str) -> Result<Value, ApiError> {
        let name = r.s(field).to_owned();
        if is_domain(&name) {
            return Err(invalid(Api::V1, format!("Invalid email address<{name}>.")));
        }
        self.make_identity(Api::V1, r.region(), &name)?;
        Ok(json!({}))
    }

    pub(crate) fn v1_verify_domain(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("Domain").to_owned();
        if !is_domain(&name) {
            return Err(invalid(Api::V1, format!("Invalid domain name {name}.")));
        }
        let i = self.make_identity(Api::V1, r.region(), &name)?;
        Ok(json!({"VerificationToken": i.token}))
    }

    pub(crate) fn v1_verify_dkim(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("Domain").to_owned();
        if !is_domain(&name) {
            return Err(invalid(Api::V1, format!("Invalid domain name {name}.")));
        }
        let i = self.make_identity(Api::V1, r.region(), &name)?;
        if i.dkim_tokens.is_empty() {
            i.dkim_tokens = dkim_tokens()?;
        }
        Ok(json!({"DkimTokens": i.dkim_tokens}))
    }

    pub(crate) fn v1_delete_identity(
        &mut self,
        r: &In<'_>,
        field: &str,
    ) -> Result<Value, ApiError> {
        // AWS answers a delete of an identity that is not there as a success.
        self.remove_identity(r.region(), r.s(field));
        Ok(json!({}))
    }

    pub(crate) fn v1_list_identities(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        if let Some(n) = r.int("MaxItems").filter(|n| !(1..=1000).contains(n)) {
            return Err(invalid(
                Api::V1,
                format!(
                    "Value {n} for parameter MaxItems is invalid. MaxItems must be between 1 and 1000."
                ),
            ));
        }
        let kind = r.opt("IdentityType");
        let names: Vec<String> = self
            .identities_in(r.region())
            .into_iter()
            .filter(|i| match kind {
                Some("Domain") => i.domain,
                Some("EmailAddress") => !i.domain,
                _ => true,
            })
            .map(|i| i.name.clone())
            .collect();
        let (shown, next) = page(Api::V1, &names, r.opt("NextToken"), r.int("MaxItems"))?;
        Ok(json!({"Identities": shown, "NextToken": next}))
    }

    pub(crate) fn v1_list_verified(&mut self, r: &In<'_>) -> Value {
        let names: Vec<String> = self
            .identities_in(r.region())
            .into_iter()
            .filter(|i| !i.domain)
            .map(|i| i.name.clone())
            .collect();
        json!({"VerifiedEmailAddresses": names})
    }

    /// Each named identity that exists, through `f`, as a map by the name asked for. One call asks about 100 at most;
    /// `what` is what the refusal of more calls the attributes.
    fn per_identity(
        &self,
        r: &In<'_>,
        what: &str,
        f: impl Fn(&Identity) -> Value,
    ) -> Result<Map<String, Value>, ApiError> {
        let names = r.strings("Identities");
        if names.len() > 100 {
            return Err(invalid(
                Api::V1,
                format!("Can only get {what} attributes for up to 100 identities at a time."),
            ));
        }
        Ok(names
            .into_iter()
            .filter_map(|n| self.identity(r.region(), &n).map(|i| (n, f(i))))
            .collect())
    }

    pub(crate) fn v1_verification_attributes(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let attrs = self.per_identity(r, "verification", |i| {
            let mut v = json!({"VerificationStatus": v1_word(&i.status)});
            if i.domain {
                crate::answer::put(&mut v, "VerificationToken", json!(i.token));
            }
            v
        })?;
        Ok(json!({"VerificationAttributes": attrs}))
    }

    pub(crate) fn v1_dkim_attributes(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let attrs = self.per_identity(r, "DKIM", |i| {
            let status = if i.domain { "Success" } else { "NotStarted" };
            let mut v = json!({"DkimEnabled": i.dkim_enabled, "DkimVerificationStatus": status});
            if !i.dkim_tokens.is_empty() {
                crate::answer::put(&mut v, "DkimTokens", json!(i.dkim_tokens));
            }
            v
        })?;
        Ok(json!({"DkimAttributes": attrs}))
    }

    pub(crate) fn v1_set_dkim(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let enabled = r.flag("DkimEnabled").unwrap_or(false);
        let i = self.identity_or(Api::V1, r.region(), r.s("Identity"))?;
        i.dkim_enabled = enabled;
        Ok(json!({}))
    }

    pub(crate) fn v1_notification_attributes(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let attrs = self.per_identity(r, "notification", |i| {
            let headers = |t: &str| i.headers_in.get(t).copied().unwrap_or(false);
            let mut v = json!({
                "ForwardingEnabled": i.forwarding,
                "HeadersInBounceNotificationsEnabled": headers("Bounce"),
                "HeadersInComplaintNotificationsEnabled": headers("Complaint"),
                "HeadersInDeliveryNotificationsEnabled": headers("Delivery"),
            });
            for (kind, topic) in &i.topics {
                crate::answer::put(&mut v, &format!("{kind}Topic"), json!(topic));
            }
            v
        })?;
        Ok(json!({"NotificationAttributes": attrs}))
    }

    pub(crate) fn v1_set_topic(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let kind = r.s("NotificationType").to_owned();
        let topic = r
            .opt("SnsTopic")
            .filter(|t| !t.is_empty())
            .map(str::to_owned);
        if let Some(t) = &topic
            && !t.starts_with("arn:")
        {
            return Err(invalid(Api::V1, format!("SNS topic {t} is invalid.")));
        }
        let i = self.identity_or(Api::V1, r.region(), r.s("Identity"))?;
        match topic {
            Some(t) => i.topics.insert(kind, t),
            None => i.topics.remove(&kind),
        };
        Ok(json!({}))
    }

    pub(crate) fn v1_set_forwarding(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let on = r.flag("ForwardingEnabled").unwrap_or(true);
        let i = self.identity_or(Api::V1, r.region(), r.s("Identity"))?;
        if !on && !i.topics.contains_key("Bounce") || !on && !i.topics.contains_key("Complaint") {
            // (model) forwarding may be turned off only when bounce and complaint topics are both set.
            return Err(invalid(
                Api::V1,
                "Feedback notification topic not set for Bounce and Complaint. Set both before disabling email feedback forwarding.",
            ));
        }
        i.forwarding = on;
        Ok(json!({}))
    }

    pub(crate) fn v1_set_headers_in(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (kind, on) = (
            r.s("NotificationType").to_owned(),
            r.flag("Enabled").unwrap_or(false),
        );
        let i = self.identity_or(Api::V1, r.region(), r.s("Identity"))?;
        i.headers_in.insert(kind, on);
        Ok(json!({}))
    }

    pub(crate) fn v1_mail_from_attributes(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let attrs = self.per_identity(r, "MAIL FROM domain", |i| {
            let mut v = json!({"BehaviorOnMXFailure": v1_word(&i.mail_from_mx_failure)});
            if !i.mail_from.is_empty() {
                crate::answer::put(&mut v, "MailFromDomain", json!(i.mail_from));
                crate::answer::put(&mut v, "MailFromDomainStatus", json!("Success"));
            }
            v
        })?;
        Ok(json!({"MailFromDomainAttributes": attrs}))
    }

    pub(crate) fn v1_set_mail_from(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let domain = r.s("MailFromDomain").to_owned();
        let behaviour = r.opt("BehaviorOnMXFailure").map(v2_word);
        let i = self.identity_or(Api::V1, r.region(), r.s("Identity"))?;
        check_mail_from(Api::V1, &i.name, &domain)?;
        i.mail_from = domain;
        if let Some(b) = behaviour {
            i.mail_from_mx_failure = b;
        }
        Ok(json!({}))
    }

    pub(crate) fn v1_put_policy(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let (name, policy) = (r.s("PolicyName").to_owned(), r.s("Policy").to_owned());
        if serde_json::from_str::<Value>(&policy).map_or(true, |p| !p.is_object()) {
            return Err(ApiError::modeled(
                "InvalidPolicyException",
                "Policy is not valid JSON.",
            ));
        }
        let i = self.identity_or(Api::V1, r.region(), r.s("Identity"))?;
        i.policies.insert(name, policy);
        Ok(json!({}))
    }

    pub(crate) fn v1_delete_policy(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.s("PolicyName").to_owned();
        let i = self.identity_or(Api::V1, r.region(), r.s("Identity"))?;
        i.policies.remove(&name);
        Ok(json!({}))
    }

    pub(crate) fn v1_get_policies(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let names = r.strings("PolicyNames");
        let i = self.identity_or(Api::V1, r.region(), r.s("Identity"))?;
        let found: BTreeMap<&String, &String> = i
            .policies
            .iter()
            .filter(|(n, _)| names.contains(n))
            .collect();
        Ok(json!({"Policies": found}))
    }

    pub(crate) fn v1_list_policies(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let i = self.identity_or(Api::V1, r.region(), r.s("Identity"))?;
        let names: Vec<&String> = i.policies.keys().collect();
        Ok(json!({"PolicyNames": names}))
    }
}
