//! The account's suppression list (v2): addresses SES will not send to, by reason. A bounce or complaint adds its address when the
//! reason is one the account (or the configuration set) suppresses for; a send to a listed address bounces with
//! `OnAccountSuppressionList`.

use aws_wire::ApiError;
use serde_json::{Value, json};

use crate::core::Core;
use crate::ids::key;
use crate::model::Suppressed;
use crate::req::{Api, Req, invalid, not_found, page, secs};

fn missing(address: &str) -> ApiError {
    not_found(
        Api::V2,
        "",
        format!("Email address {address} does not exist on your suppression list."),
    )
}

impl Core {
    pub(crate) fn suppression(&self, region: &str, address: &str) -> Option<&Suppressed> {
        self.suppressed.get(&key(
            region,
            &crate::address::bare(address).to_ascii_lowercase(),
        ))
    }

    /// Puts `address` on the list for `reason` (replacing an earlier entry), noting the message and feedback that put it there.
    pub(crate) fn suppress(
        &mut self,
        region: &str,
        address: &str,
        reason: &str,
        ids: (Option<String>, Option<String>),
    ) {
        let bare = crate::address::bare(address);
        let entry = Suppressed {
            address: bare.clone(),
            reason: reason.to_owned(),
            at_ms: self.now_ms(),
            message_id: ids.0,
            feedback_id: ids.1,
        };
        self.suppressed
            .insert(key(region, &bare.to_ascii_lowercase()), entry);
    }

    pub(crate) fn v2_put_suppressed(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let address = r.s("EmailAddress").to_owned();
        if !crate::address::valid(&address) {
            return Err(invalid(
                Api::V2,
                format!("Invalid email address <{address}>."),
            ));
        }
        let reason = r.s("Reason").to_owned();
        self.suppress(r.region(), &address, &reason, (None, None));
        Ok(json!({}))
    }

    pub(crate) fn v2_get_suppressed(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let address = r.s("EmailAddress");
        let s = self
            .suppression(r.region(), address)
            .ok_or_else(|| missing(address))?;
        let mut v =
            json!({"EmailAddress": s.address, "Reason": s.reason, "LastUpdateTime": secs(s.at_ms)});
        if s.message_id.is_some() || s.feedback_id.is_some() {
            crate::req::put(
                &mut v,
                "Attributes",
                json!({"MessageId": s.message_id, "FeedbackId": s.feedback_id}),
            );
        }
        Ok(json!({"SuppressedDestination": v}))
    }

    pub(crate) fn v2_delete_suppressed(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let address = r.s("EmailAddress");
        let k = key(
            r.region(),
            &crate::address::bare(address).to_ascii_lowercase(),
        );
        self.suppressed.remove(&k).ok_or_else(|| missing(address))?;
        Ok(json!({}))
    }

    pub(crate) fn v2_list_suppressed(&mut self, r: &Req<'_>) -> Result<Value, ApiError> {
        let reasons = r.strings("Reasons");
        let ms = |name: &str| {
            r.v.get(name)
                .and_then(Value::as_f64)
                .map(|s| (s * 1000.0) as i64)
        };
        let (start, end) = (ms("StartDate"), ms("EndDate"));
        let prefix = format!("{}/", r.region());
        let all: Vec<Value> = self
            .suppressed
            .with_prefix(&prefix)
            .map(|(_, s)| s)
            .filter(|s| reasons.is_empty() || reasons.contains(&s.reason))
            .filter(|s| start.is_none_or(|t| s.at_ms >= t) && end.is_none_or(|t| s.at_ms <= t))
            .map(|s| json!({"EmailAddress": s.address, "Reason": s.reason, "LastUpdateTime": secs(s.at_ms)}))
            .collect();
        let (shown, next) = page(Api::V2, &all, r.opt("NextToken"), r.int("PageSize"))?;
        Ok(json!({"SuppressedDestinationSummaries": shown, "NextToken": next}))
    }
}
