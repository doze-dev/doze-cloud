//! One send, whichever operation of either API made it: the account and configuration set are checked, the sender must be a
//! verified identity, the sandbox (when on) holds recipients and the quota, the message is built (or a raw one read), kept, and its
//! events worked out and published.

use aws_wire::ApiError;
use aws_wire::service::Caller;

use crate::address::simulated;
use crate::api::Api;
use crate::core::Core;
use crate::errors::{invalid, not_found, rejected, v1_error};
use crate::mime::{Head, Simple};
use crate::model::Mail;

/// (model, v2 `RawMessage`) The largest message SES takes, headers and attachments included, after encoding.
pub(crate) const MAX_MESSAGE: usize = 40 * 1024 * 1024;
/// (doc) The most recipients of one message, To, Cc and Bcc together.
const MAX_RECIPIENTS: usize = 50;

/// What a send carries.
#[derive(Clone, Debug)]
pub(crate) enum Body {
    /// The parts, to be built into a message.
    Simple(Simple),
    /// A whole message as the caller wrote it.
    Raw(Vec<u8>),
    /// A template that could not be rendered: accepted, and failed (the `Rendering Failure` event says why).
    Failed { template: String, error: String },
}

/// A send, as both APIs read it.
#[derive(Clone, Debug)]
pub(crate) struct Outgoing {
    pub(crate) api: Api,
    /// The operation (`SendEmail`, `SendRawEmail`, ...), for the record.
    pub(crate) op: &'static str,
    /// `Source` or `FromEmailAddress`; empty for a raw send that leaves it to the From header.
    pub(crate) source: String,
    pub(crate) to: Vec<String>,
    pub(crate) cc: Vec<String>,
    pub(crate) bcc: Vec<String>,
    pub(crate) reply_to: Vec<String>,
    pub(crate) body: Body,
    pub(crate) tags: Vec<(String, String)>,
    pub(crate) set: Option<String>,
    pub(crate) template: Option<String>,
    /// `ListManagementOptions`: the contact list, and the topic.
    pub(crate) list: Option<(String, Option<String>)>,
    /// The scheme and host the caller used, for the unsubscribe address.
    pub(crate) endpoint: String,
}

impl Outgoing {
    pub(crate) fn new(api: Api, op: &'static str, body: Body) -> Self {
        Self {
            api,
            op,
            source: String::new(),
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            reply_to: Vec::new(),
            body,
            tags: Vec::new(),
            set: None,
            template: None,
            list: None,
            endpoint: String::new(),
        }
    }

    fn recipients(&self) -> Vec<String> {
        self.to
            .iter()
            .chain(&self.cc)
            .chain(&self.bcc)
            .cloned()
            .collect()
    }
}

/// The sending identity's words for the API's "not verified" refusal.
fn not_verified(region: &str, addresses: &[String]) -> ApiError {
    rejected(format!(
        "Email address is not verified. The following identities failed the check in region {}: {}",
        region.to_ascii_uppercase(),
        addresses.join(", ")
    ))
}

impl Core {
    /// Sends `out` for `caller`; answers the message id.
    pub(crate) fn send(&mut self, caller: &Caller, mut out: Outgoing) -> Result<String, ApiError> {
        let region = caller.region.clone();
        self.may_send(out.api, &region)?;
        self.read_raw_envelope(&mut out)?;
        let set = self.effective_set(&out, &region)?;
        self.check_addresses(&out, &region)?;
        let counted = out
            .recipients()
            .iter()
            .filter(|a| simulated(a).is_none())
            .count() as u64;
        self.within_quota(out.api, &region, counted)?;
        let now = self.now_ms();
        let id = crate::ids::message_id(now)?;
        let raw = self.message_bytes(&out, &id, now)?;
        let mail = Mail {
            id: id.clone(),
            region: region.clone(),
            account: caller.account_id.clone(),
            at_ms: now,
            source: out.source.clone(),
            from: vec![out.source.clone()],
            to: out.to.clone(),
            cc: out.cc.clone(),
            bcc: out.bcc.clone(),
            reply_to: out.reply_to.clone(),
            subject: subject_of(&out, &raw),
            api: out.op.to_owned(),
            template: out.template.clone(),
            configuration_set: set,
            tags: out.tags.clone(),
            size: raw.len() as u64,
            events: Vec::new(),
            relay: None,
        };
        self.dispatch_mail(caller, mail, raw, &out.body);
        Ok(id)
    }

    /// Refuses a send while the account's sending is paused.
    fn may_send(&self, api: Api, region: &str) -> Result<(), ApiError> {
        if !self.sending_paused(region) {
            return Ok(());
        }
        Err(match api {
            Api::V1 => ApiError::modeled(
                "AccountSendingPausedException",
                "Email sending is disabled for your entire Amazon SES account.",
            ),
            Api::V2 => ApiError::modeled(
                "SendingPausedException",
                "Email sending is disabled for your entire Amazon SES account.",
            ),
        })
    }

    /// A raw send's sender and recipients, from its headers when the call does not give them.
    fn read_raw_envelope(&self, out: &mut Outgoing) -> Result<(), ApiError> {
        let Body::Raw(raw) = &out.body else {
            return Ok(());
        };
        let env = crate::parse::envelope(raw).ok_or_else(|| {
            invalid(
                out.api,
                "The raw message could not be read as an email message.",
            )
        })?;
        if out.source.is_empty() {
            out.source = env.from.first().cloned().unwrap_or_default();
        }
        if out.recipients().is_empty() {
            out.to = env.to;
            out.cc = env.cc;
            out.bcc = env.bcc;
        }
        if out.reply_to.is_empty() {
            out.reply_to = env.reply_to;
        }
        Ok(())
    }

    /// The configuration set the send names, else its identity's default; refused when it is missing or paused.
    fn effective_set(&self, out: &Outgoing, region: &str) -> Result<Option<String>, ApiError> {
        let name = out.set.clone().filter(|s| !s.is_empty()).or_else(|| {
            let from = crate::address::bare(&out.source);
            self.identity(region, &from)
                .or_else(|| self.identity(region, &crate::address::domain(&from)))
                .and_then(|i| i.configuration_set.clone())
        });
        let Some(name) = name else {
            return Ok(None);
        };
        let Some(set) = self.set(region, &name) else {
            return Err(not_found(
                out.api,
                "ConfigurationSetDoesNotExistException",
                format!("Configuration set <{name}> does not exist."),
            ));
        };
        if !set.sending() {
            return Err(match out.api {
                Api::V1 => v1_error(
                    "ConfigurationSetSendingPausedException",
                    format!("Sending is paused for configuration set {name}."),
                ),
                Api::V2 => ApiError::modeled(
                    "SendingPausedException",
                    format!("Sending is paused for configuration set {name}."),
                ),
            });
        }
        Ok(Some(name))
    }

    /// The sender is a verified identity; the recipients are addresses, at most 50; in the sandbox each is verified too.
    fn check_addresses(&self, out: &Outgoing, region: &str) -> Result<(), ApiError> {
        if out.source.is_empty() || !crate::address::valid(&out.source) {
            return Err(invalid(
                out.api,
                format!(
                    "Missing final '@domain' or illegal address: <{}>.",
                    out.source
                ),
            ));
        }
        let all = out.recipients();
        if all.is_empty() {
            return Err(invalid(out.api, "Missing required header 'To'."));
        }
        if all.len() > MAX_RECIPIENTS {
            return Err(invalid(out.api, "Recipient count exceeds 50."));
        }
        if let Some(bad) = all.iter().find(|a| !crate::address::valid(a)) {
            return Err(invalid(out.api, format!("Illegal address: <{bad}>.")));
        }
        let from = crate::address::bare(&out.source);
        if !self.verified(region, &from) {
            return Err(not_verified(region, &[from]));
        }
        if self.settings.sandbox {
            let unverified: Vec<String> = all
                .iter()
                .filter(|a| simulated(a).is_none() && !self.verified(region, a))
                .map(|a| crate::address::bare(a))
                .collect();
            if !unverified.is_empty() {
                return Err(not_verified(region, &unverified));
            }
        }
        Ok(())
    }

    /// The bytes of the message as it is sent.
    fn message_bytes(&self, out: &Outgoing, id: &str, now: i64) -> Result<Vec<u8>, ApiError> {
        let date = rfc5322_date(now);
        let raw = match &out.body {
            Body::Raw(raw) => crate::parse::as_sent(raw, id, &date),
            Body::Simple(simple) => {
                let head = Head {
                    message_id: id.to_owned(),
                    date,
                    from: out.source.clone(),
                    to: out.to.clone(),
                    cc: out.cc.clone(),
                    reply_to: out.reply_to.clone(),
                    extra: self.list_headers(out),
                };
                crate::mime::build(&head, simple, id.get(4..16).unwrap_or(id))
            }
            Body::Failed { .. } => Vec::new(),
        };
        if raw.len() > MAX_MESSAGE {
            return Err(rejected("Message length is more than 40 MB."));
        }
        Ok(raw)
    }
}

/// The subject a message carries.
fn subject_of(out: &Outgoing, raw: &[u8]) -> String {
    match &out.body {
        Body::Simple(s) => s.subject.clone(),
        Body::Raw(_) => crate::parse::envelope(raw)
            .map(|e| e.subject)
            .unwrap_or_default(),
        Body::Failed { .. } => String::new(),
    }
}

/// A time as RFC 5322 writes it (`Tue, 14 Nov 2023 22:13:20 +0000`).
pub(crate) fn rfc5322_date(ms: i64) -> String {
    aws_core::time::format_http_date(ms.div_euclid(1000)).replace(" GMT", " +0000")
}
