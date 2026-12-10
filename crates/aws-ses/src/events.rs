//! What happens to a sent message: `Send`, then for each recipient a `Delivery`, a `Bounce` or a `Complaint`, as the mailbox
//! simulator and the suppression list decide (every other address is delivered: locally there is no receiving server to refuse
//! it); a `Reject` for a message carrying a virus (the EICAR test file, as AWS documents); a `Rendering Failure` for a template
//! that could not be rendered. Each event is kept on the message, counted, and published (`publish.rs`).

use aws_wire::service::Caller;
use serde_json::{Value, json};

use crate::account::Count;
use crate::address::{Simulated, simulated};
use crate::core::Core;
use crate::model::{Mail, MailEvent};
use crate::send::Body;

/// (doc) The EICAR anti-virus test file: SES rejects a message that carries it.
const EICAR: &[u8] = b"X5O!P%@AP[4\\PZX54(P^)7CC)7}$EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*";

/// A time as SES's events write it (`2016-10-14T05:02:16.645Z`).
pub(crate) fn iso(ms: i64) -> String {
    let base = aws_core::time::format_iso8601(ms.div_euclid(1000));
    base.replace(".000Z", &format!(".{:03}Z", ms.rem_euclid(1000)))
}

/// What became of one recipient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fate {
    Delivered,
    /// Delivered, then complained about.
    Complained,
    /// Bounced: type, subtype, status, diagnostic code.
    Bounced(&'static str, &'static str, &'static str, &'static str),
}

impl Core {
    /// What becomes of `address`, sent through set `set` in `region`.
    pub(crate) fn fate(&self, region: &str, set: Option<&str>, address: &str) -> Fate {
        match simulated(address) {
            Some(Simulated::Success | Simulated::OutOfOffice) => return Fate::Delivered,
            Some(Simulated::Complaint) => return Fate::Complained,
            Some(Simulated::Bounce) => {
                return Fate::Bounced(
                    "Permanent",
                    "General",
                    "5.1.1",
                    "smtp; 550 5.1.1 user unknown",
                );
            }
            Some(Simulated::SuppressionList) => {
                return Fate::Bounced(
                    "Permanent",
                    "Suppressed",
                    "5.1.1",
                    "Amazon SES has suppressed sending to this address because it has a recent history of bouncing as an invalid address.",
                );
            }
            None => {}
        }
        let reasons = self.suppressed_reasons(region, set);
        let listed = self
            .suppression(region, address)
            .filter(|s| reasons.contains(&s.reason));
        if listed.is_some() {
            return Fate::Bounced(
                "Permanent",
                "OnAccountSuppressionList",
                "5.1.1",
                "Amazon SES did not send the message to this address because it is on the suppression list for your account.",
            );
        }
        Fate::Delivered
    }

    /// Works out the message's events, counts them, publishes them, keeps the message and says so in the log.
    pub(crate) fn dispatch_mail(
        &mut self,
        caller: &Caller,
        mut mail: Mail,
        raw: Vec<u8>,
        body: &Body,
    ) {
        let now = mail.at_ms;
        let all = mail.destinations();
        let real = all.iter().filter(|a| simulated(a).is_none()).count() as u64;
        let mut events = Vec::new();
        if let Body::Failed { template, error } = body {
            let failure = json!({"templateName": template, "errorMessage": error});
            events.push(event("Rendering Failure", now, &all, failure));
        } else if carries_virus(&raw, body) {
            events.push(event("Reject", now, &all, json!({"reason": "Bad content"})));
            self.count(&mail.region, Count::Rejects, 1, false);
        } else {
            events.push(event("Send", now, &all, json!({})));
            self.count(&mail.region, Count::Attempts, real, false);
            self.count(&mail.region, Count::Attempts, all.len() as u64 - real, true);
            for address in &all {
                let fate = self.fate(&mail.region, mail.configuration_set.as_deref(), address);
                events.extend(self.outcome(&mail, address, &fate, now));
            }
        }
        mail.events = events;
        self.publish_all(caller, &mut mail, &raw, 0);
        self.log_send(&mail);
        if mail.events.first().is_some_and(|e| e.kind == "Send") {
            mail.relay = self.relay_copy(&mail, &raw);
        }
        self.keep(mail, raw);
    }

    /// The events one recipient's fate makes, counted.
    pub(crate) fn outcome(
        &mut self,
        mail: &Mail,
        address: &str,
        fate: &Fate,
        now: i64,
    ) -> Vec<MailEvent> {
        let one = vec![address.to_owned()];
        let delivery = || {
            event(
                "Delivery",
                now,
                &one,
                json!({
                    "timestamp": iso(now), "processingTimeMillis": 0, "recipients": [crate::address::bare(address)],
                    "smtpResponse": "250 2.6.0 Message received", "reportingMTA": "a8-70.smtp-out.amazonses.com",
                    "remoteMtaIp": "127.0.0.1",
                }),
            )
        };
        match fate {
            Fate::Delivered => vec![delivery()],
            Fate::Complained => {
                self.count(&mail.region, Count::Complaints, 1, false);
                vec![delivery(), complaint(address, now)]
            }
            Fate::Bounced(kind, sub, status, diagnostic) => {
                self.count(&mail.region, Count::Bounces, 1, false);
                let bounced = json!({
                    "bounceType": kind, "bounceSubType": sub,
                    "bouncedRecipients": [{"emailAddress": crate::address::bare(address), "action": "failed", "status": status, "diagnosticCode": diagnostic}],
                    "timestamp": iso(now), "feedbackId": crate::ids::feedback_id(now),
                    "remoteMtaIp": "127.0.0.1", "reportingMTA": "dsn; a8-70.smtp-out.amazonses.com",
                });
                vec![event("Bounce", now, &one, bounced)]
            }
        }
    }

    fn log_send(&self, mail: &Mail) {
        let link = self
            .settings
            .console
            .as_ref()
            .map_or_else(String::new, |c| {
                format!(" {c}/resources/ses/sent/{}", mail.id)
            });
        let outcome = mail.events.last().map_or("", |e| e.kind.as_str());
        tracing::info!(
            "ses: {} from {} to {} \"{}\" ({}) {}{link}",
            mail.api,
            crate::address::bare(&mail.source),
            mail.destinations()
                .iter()
                .map(|a| crate::address::bare(a))
                .collect::<Vec<_>>()
                .join(", "),
            mail.subject,
            outcome,
            mail.id,
        );
    }
}

/// A complaint about `address`, as the simulator makes it.
pub(crate) fn complaint(address: &str, now: i64) -> MailEvent {
    let detail = json!({
        "complainedRecipients": [{"emailAddress": crate::address::bare(address)}],
        "timestamp": iso(now), "feedbackId": crate::ids::feedback_id(now),
        "complaintSubType": Value::Null, "userAgent": "Amazon SES Mailbox Simulator",
        "complaintFeedbackType": "abuse", "arrivalDate": iso(now),
    });
    event("Complaint", now, &[address.to_owned()], detail)
}

pub(crate) fn event(kind: &str, at_ms: i64, recipients: &[String], detail: Value) -> MailEvent {
    MailEvent {
        kind: kind.to_owned(),
        at_ms,
        recipients: recipients.to_vec(),
        detail,
        published: Vec::new(),
    }
}

/// Whether the message carries the EICAR test file, in a part SES's scan would read.
fn carries_virus(raw: &[u8], body: &Body) -> bool {
    let has = |bytes: &[u8]| bytes.windows(EICAR.len()).any(|w| w == EICAR);
    if let Body::Simple(s) = body {
        return s.attachments.iter().any(|a| has(&a.data));
    }
    has(raw) || crate::parse::attachment_bytes(raw).iter().any(|a| has(a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_times_keep_milliseconds() {
        assert_eq!(iso(1_476_421_336_645), "2016-10-14T05:02:16.645Z");
        assert_eq!(iso(1_476_421_336_000), "2016-10-14T05:02:16.000Z");
    }
}
