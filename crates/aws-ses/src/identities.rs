//! Identities both APIs share: made verified at once (there is no DNS or inbox to check locally), found by name, and asked whether
//! they cover an address.

use aws_wire::ApiError;

use crate::api::Api;
use crate::core::Core;
use crate::errors::{invalid, not_found};
use crate::ids::{key, token};
use crate::model::Identity;

/// The status of a verified identity, as v2 spells it.
pub(crate) const SUCCESS: &str = "SUCCESS";

/// v2's spelling (`TEMPORARY_FAILURE`) as v1 writes it (`TemporaryFailure`).
pub(crate) fn v1_word(v2: &str) -> String {
    v2.split('_')
        .map(|w| {
            let lower = w.to_ascii_lowercase();
            let mut c = lower.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

/// v1's spelling (`UseDefaultValue`) as v2 writes it (`USE_DEFAULT_VALUE`).
pub(crate) fn v2_word(v1: &str) -> String {
    let mut out = String::new();
    for (i, c) in v1.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_uppercase());
    }
    out
}

/// Whether `name` is a domain (no `@`).
pub(crate) fn is_domain(name: &str) -> bool {
    !name.contains('@')
}

impl Core {
    /// The identity called `name` in `region`, any case.
    pub(crate) fn identity(&self, region: &str, name: &str) -> Option<&Identity> {
        self.identities
            .get(&key(region, &name.trim().to_ascii_lowercase()))
    }

    pub(crate) fn identity_mut(&mut self, region: &str, name: &str) -> Option<&mut Identity> {
        self.identities
            .get_mut(&key(region, &name.trim().to_ascii_lowercase()))
    }

    /// The identity, or the API's not-found error.
    pub(crate) fn identity_or(
        &mut self,
        api: Api,
        region: &str,
        name: &str,
    ) -> Result<&mut Identity, ApiError> {
        self.identity_mut(region, name).ok_or_else(|| {
            not_found(
                api,
                "InvalidParameterValue",
                format!("Email identity <{name}> does not exist."),
            )
        })
    }

    /// Makes identity `name` (verified at once) unless it exists; answers it either way.
    pub(crate) fn make_identity(
        &mut self,
        api: Api,
        region: &str,
        name: &str,
    ) -> Result<&mut Identity, ApiError> {
        let name = name.trim();
        let domain = is_domain(name);
        let ok = if domain {
            valid_domain(name)
        } else {
            crate::address::valid(name) && !name.contains('<')
        };
        if !ok {
            return Err(invalid(
                api,
                format!("Invalid email address or domain <{name}>."),
            ));
        }
        let k = key(region, &name.to_ascii_lowercase());
        if self.identities.get(&k).is_none() {
            let identity = Identity {
                name: name.to_owned(),
                domain,
                created_ms: self.now_ms(),
                status: SUCCESS.to_owned(),
                token: format!("{}=", token(43)?),
                dkim_tokens: if domain { dkim_tokens()? } else { Vec::new() },
                dkim_enabled: domain,
                dkim_origin: "AWS_SES".to_owned(),
                mail_from_mx_failure: "USE_DEFAULT_VALUE".to_owned(),
                forwarding: true,
                ..Identity::default()
            };
            self.identities.insert(k.clone(), identity);
        }
        self.identities
            .get_mut(&k)
            .ok_or_else(|| ApiError::internal("the identity was not kept"))
    }

    /// Whether `address` may be used as a sender or (in the sandbox) a recipient in `region`: it is a verified identity itself, or
    /// its domain (or a parent of it) is.
    pub(crate) fn verified(&self, region: &str, address: &str) -> bool {
        let a = crate::address::bare(address).to_ascii_lowercase();
        let ok = |name: &str| {
            self.identities
                .get(&key(region, name))
                .is_some_and(|i| i.status == SUCCESS)
        };
        if ok(&a) {
            return true;
        }
        let mut dom = crate::address::domain(&a);
        while !dom.is_empty() {
            if ok(&dom) {
                return true;
            }
            dom = dom
                .split_once('.')
                .map(|(_, rest)| rest.to_owned())
                .unwrap_or_default();
        }
        false
    }

    /// The identities of `region`, in name order.
    pub(crate) fn identities_in(&self, region: &str) -> Vec<&Identity> {
        let prefix = format!("{region}/");
        self.identities
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(_, i)| i)
            .collect()
    }
}

/// Three DKIM tokens, as SES makes for Easy DKIM.
pub(crate) fn dkim_tokens() -> Result<Vec<String>, aws_seal::random::NoRandomness> {
    (0..3).map(|_| token(32)).collect()
}

/// Whether `name` is a domain SES would take: labels of letters, digits and hyphens, at least two.
pub(crate) fn valid_domain(name: &str) -> bool {
    let labels: Vec<&str> = name.split('.').collect();
    labels.len() >= 2
        && name.len() <= 253
        && labels.iter().all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_change_spelling_between_the_apis() {
        assert_eq!(v1_word("TEMPORARY_FAILURE"), "TemporaryFailure");
        assert_eq!(v1_word("SUCCESS"), "Success");
        assert_eq!(v2_word("UseDefaultValue"), "USE_DEFAULT_VALUE");
        assert_eq!(v2_word("RejectMessage"), "REJECT_MESSAGE");
    }

    #[test]
    fn domains_are_checked_label_by_label() {
        assert!(valid_domain("example.com"));
        assert!(valid_domain("mail.example.co.uk"));
        assert!(!valid_domain("example"));
        assert!(!valid_domain("-a.com"));
        assert!(!valid_domain("a..com"));
    }
}
