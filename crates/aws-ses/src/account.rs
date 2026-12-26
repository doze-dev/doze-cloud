//! The account, per region: sending paused or not, the details and suppression attributes set through v2, the quota (the sandbox's
//! when doze-cloud is told to act as a sandboxed account), and the counts `GetSendStatistics` reports, all from what was really sent.

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Value, json};

use crate::answer::secs;
use crate::api::Api;
use crate::core::Core;
use crate::model::Account;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// `GetSendStatistics` reports fifteen-minute buckets of the last two weeks.
const BUCKET_MS: i64 = 15 * 60 * 1000;
const STATS_MS: i64 = 14 * DAY_MS;
/// (doc) A sandboxed account: 200 messages in 24 hours, one a second.
pub(crate) const SANDBOX_DAY: u64 = 200;
const SANDBOX_RATE: f64 = 1.0;
/// (memory) What a new production account is usually granted; locally nothing is held to it.
const PRODUCTION_DAY: u64 = 50_000;
const PRODUCTION_RATE: f64 = 14.0;

/// Which count of a statistics bucket.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Count {
    Attempts = 0,
    Bounces = 1,
    Complaints = 2,
    Rejects = 3,
}

impl Core {
    pub(crate) fn account(&self, region: &str) -> Account {
        self.accounts.get(region).cloned().unwrap_or_default()
    }

    /// The region's account record, made when it has none.
    fn account_mut(&mut self, region: &str) -> Option<&mut Account> {
        if self.accounts.get(region).is_none() {
            self.accounts.insert(region.to_owned(), Account::default());
        }
        self.accounts.get_mut(region)
    }

    /// Messages accepted in the last 24 hours.
    pub(crate) fn sent_last_day(&self, region: &str) -> u64 {
        let since = self.now_ms() - DAY_MS;
        let acct = self.accounts.get(region);
        acct.map_or(0, |a| {
            a.sent_ms.iter().filter(|t| **t > since).count() as u64
        })
    }

    /// The quota: the sandbox's, or a production account's.
    pub(crate) fn quota(&self) -> (u64, f64) {
        if self.settings.sandbox {
            (SANDBOX_DAY, SANDBOX_RATE)
        } else {
            (PRODUCTION_DAY, PRODUCTION_RATE)
        }
    }

    /// Refuses a send past the sandbox's daily quota. Outside the sandbox nothing is held to a quota.
    pub(crate) fn within_quota(
        &self,
        api: Api,
        region: &str,
        messages: u64,
    ) -> Result<(), ApiError> {
        if !self.settings.sandbox || self.sent_last_day(region) + messages <= SANDBOX_DAY {
            return Ok(());
        }
        // (memory) AWS's words for the daily quota.
        Err(match api {
            Api::V1 => ApiError::new(400, "Throttling", "Daily message quota exceeded."),
            Api::V2 => ApiError::modeled("LimitExceededException", "Daily message quota exceeded."),
        })
    }

    /// Counts what happened, now, in the region's statistics; a send (`Attempts`) also counts toward the quota unless `simulated`.
    pub(crate) fn count(&mut self, region: &str, what: Count, n: u64, simulated: bool) {
        let now = self.now_ms();
        let Some(a) = self.account_mut(region) else {
            return;
        };
        if matches!(what, Count::Attempts) && !simulated {
            a.sent_ms.retain(|t| *t > now - DAY_MS);
            for _ in 0..n {
                a.sent_ms.push(now);
            }
        }
        a.stats.retain(|t, _| *t > now - STATS_MS);
        let bucket = now - now.rem_euclid(BUCKET_MS);
        if let Some(slot) = a.stats.entry(bucket).or_default().get_mut(what as usize) {
            *slot += n;
        }
    }

    /// The reasons bounces and complaints add an address to the suppression list for: the set's own, else the account's, else
    /// both (AWS's default for an account).
    pub(crate) fn suppressed_reasons(&self, region: &str, set: Option<&str>) -> Vec<String> {
        if let Some(r) = set
            .and_then(|s| self.set(region, s))
            .and_then(|s| s.suppressed_reasons())
        {
            return r;
        }
        self.accounts
            .get(region)
            .and_then(|a| a.suppressed_reasons.clone())
            .unwrap_or_else(|| vec!["BOUNCE".to_owned(), "COMPLAINT".to_owned()])
    }

    pub(crate) fn sending_paused(&self, region: &str) -> bool {
        self.accounts.get(region).is_some_and(|a| a.paused)
    }

    fn send_quota(&self, region: &str) -> Value {
        let (day, rate) = self.quota();
        #[allow(clippy::cast_precision_loss)]
        let sent = self.sent_last_day(region) as f64;
        #[allow(clippy::cast_precision_loss)]
        let day = day as f64;
        json!({"Max24HourSend": day, "MaxSendRate": rate, "SentLast24Hours": sent})
    }

    pub(crate) fn v1_send_quota(&mut self, r: &In<'_>) -> Value {
        self.send_quota(r.region())
    }

    pub(crate) fn v1_send_statistics(&mut self, r: &In<'_>) -> Value {
        let points: Vec<Value> = self
            .account(r.region())
            .stats
            .iter()
            .map(|(t, c)| {
                let n = |i: usize| c.get(i).copied().unwrap_or(0);
                json!({"Timestamp": secs(*t), "DeliveryAttempts": n(0), "Bounces": n(1), "Complaints": n(2), "Rejects": n(3)})
            })
            .collect();
        json!({"SendDataPoints": points})
    }

    pub(crate) fn v1_sending_enabled(&mut self, r: &In<'_>) -> Value {
        json!({"Enabled": !self.sending_paused(r.region())})
    }

    pub(crate) fn set_sending(&mut self, region: &str, enabled: bool) -> Value {
        if let Some(a) = self.account_mut(region) {
            a.paused = !enabled;
        }
        json!({})
    }

    pub(crate) fn v2_get_account(&mut self, r: &In<'_>) -> Value {
        let region = r.region();
        let a = self.account(region);
        let mut v = json!({
            "DedicatedIpAutoWarmupEnabled": true,
            "EnforcementStatus": "HEALTHY",
            "PricingAttributes": {"CurrentPlan": "ESSENTIALS"},
            "ProductionAccessEnabled": !self.settings.sandbox,
            "SendQuota": self.send_quota(region),
            "SendingEnabled": !a.paused,
            "SuppressionAttributes": {"SuppressedReasons": self.suppressed_reasons(region, None)},
        });
        if let Some(d) = &a.details {
            let mut d = d.clone();
            if let Some(o) = d.as_object_mut() {
                o.remove("ProductionAccessEnabled");
                o.insert(
                    "ReviewDetails".into(),
                    json!({"Status": "GRANTED", "CaseId": "doze-local"}),
                );
            }
            crate::answer::put(&mut v, "Details", d);
        }
        v
    }

    pub(crate) fn v2_put_details(&mut self, r: &In<'_>) -> Value {
        let details = r.to_json();
        if let Some(a) = self.account_mut(r.region()) {
            a.details = Some(details);
        }
        json!({})
    }

    pub(crate) fn v2_put_suppression(&mut self, r: &In<'_>) -> Value {
        let reasons = r.strings("SuppressedReasons");
        if let Some(a) = self.account_mut(r.region()) {
            a.suppressed_reasons = Some(reasons);
        }
        json!({})
    }
}
