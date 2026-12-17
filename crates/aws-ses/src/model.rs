//! What SES keeps. Every record is keyed by region first (`us-east-1/name`): one store serves both APIs and every region, so the
//! bound on sent mail is one bound for the whole process.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// JSON values kept on disk as their text: the record format cannot read a self-describing value back (it reads a type, not what
/// the bytes say), so a record holding a `Value` saved and then failed to open.
mod json_text {
    use serde::de::DeserializeOwned;
    use serde::{Deserializer, Serialize, Serializer};

    pub(super) fn serialize<T: Serialize, S: Serializer>(v: &T, s: S) -> Result<S::Ok, S::Error> {
        let text = serde_json::to_string(v).map_err(serde::ser::Error::custom)?;
        s.serialize_str(&text)
    }

    /// An empty text is what an empty map, list or `None` was saved as before this form (one zero byte, the same as an empty
    /// string), so a store written then still opens: it reads as the empty value.
    pub(super) fn deserialize<'de, T: DeserializeOwned + Default, D: Deserializer<'de>>(
        d: D,
    ) -> Result<T, D::Error> {
        let text = <String as serde::Deserialize>::deserialize(d)?;
        if text.is_empty() {
            return Ok(T::default());
        }
        serde_json::from_str(&text).map_err(serde::de::Error::custom)
    }
}

/// An email address or a domain that may send.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Identity {
    pub(crate) name: String,
    /// A domain (else an email address).
    pub(crate) domain: bool,
    pub(crate) created_ms: i64,
    /// `SUCCESS` or `PENDING` (v2 spelling; v1 reads it as `Success`/`Pending`).
    pub(crate) status: String,
    /// The TXT record value a v1 domain verification asks for.
    pub(crate) token: String,
    pub(crate) dkim_tokens: Vec<String>,
    pub(crate) dkim_enabled: bool,
    /// `AWS_SES` or `EXTERNAL`.
    pub(crate) dkim_origin: String,
    pub(crate) mail_from: String,
    /// `USE_DEFAULT_VALUE` or `REJECT_MESSAGE`.
    pub(crate) mail_from_mx_failure: String,
    pub(crate) forwarding: bool,
    /// Bounce, Complaint and Delivery topics (classic notifications), by notification type.
    pub(crate) topics: BTreeMap<String, String>,
    /// `HeadersIn<Type>NotificationsEnabled`, by notification type.
    pub(crate) headers_in: BTreeMap<String, bool>,
    pub(crate) policies: BTreeMap<String, String>,
    pub(crate) tags: BTreeMap<String, String>,
    pub(crate) configuration_set: Option<String>,
}

/// The DKIM key lengths of a domain identity that was given one (`RSA_1024_BIT` or `RSA_2048_BIT`); an identity with no row
/// signs with 2048 bits. A table of its own, so an identity's record keeps the shape older stores hold.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct DkimKeys {
    pub(crate) current: String,
    pub(crate) next: String,
}

/// A stored email template.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Template {
    pub(crate) name: String,
    pub(crate) subject: Option<String>,
    pub(crate) text: Option<String>,
    pub(crate) html: Option<String>,
    pub(crate) created_ms: i64,
    pub(crate) tags: BTreeMap<String, String>,
}

/// A configuration set. Its option groups are kept as the v2 API spells them (`TrackingOptions`, `DeliveryOptions`, ...).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct ConfigSet {
    pub(crate) name: String,
    pub(crate) created_ms: i64,
    #[serde(with = "json_text")]
    pub(crate) options: BTreeMap<String, Value>,
    /// Event destinations by name, each as v2's `EventDestination` with its `Name`.
    #[serde(with = "json_text")]
    pub(crate) destinations: Vec<Value>,
    pub(crate) tags: BTreeMap<String, String>,
}

impl ConfigSet {
    /// Whether sending through it is on. A set made without `SendingOptions` sends (v1's model: "The default value is
    /// true"); given `SendingOptions`, a missing `SendingEnabled` is the member's model default, false: an SDK that writes
    /// a false boolean by leaving it out (Go's v2) sends `{}` to pause a set.
    pub(crate) fn sending(&self) -> bool {
        self.options.get("SendingOptions").is_none_or(|o| {
            o.get("SendingEnabled")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
    }

    /// The reasons its own suppression options name, when it has them (they then replace the account's).
    pub(crate) fn suppressed_reasons(&self) -> Option<Vec<String>> {
        let o = self.options.get("SuppressionOptions")?;
        let reasons = o.get("SuppressedReasons")?.as_array()?;
        Some(
            reasons
                .iter()
                .filter_map(|r| r.as_str().map(str::to_owned))
                .collect(),
        )
    }
}

/// An address on the account's suppression list.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Suppressed {
    pub(crate) address: String,
    /// `BOUNCE` or `COMPLAINT`.
    pub(crate) reason: String,
    pub(crate) at_ms: i64,
    pub(crate) message_id: Option<String>,
    pub(crate) feedback_id: Option<String>,
}

/// A contact list and its topics.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct ContactList {
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    /// v2's `Topic` objects.
    #[serde(with = "json_text")]
    pub(crate) topics: Vec<Value>,
    pub(crate) created_ms: i64,
    pub(crate) updated_ms: i64,
    pub(crate) tags: BTreeMap<String, String>,
}

/// A contact on a list.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Contact {
    pub(crate) list: String,
    pub(crate) address: String,
    /// v2's `TopicPreference` objects.
    #[serde(with = "json_text")]
    pub(crate) preferences: Vec<Value>,
    pub(crate) unsubscribe_all: bool,
    pub(crate) attributes: Option<String>,
    pub(crate) created_ms: i64,
    pub(crate) updated_ms: i64,
}

/// One region's account settings and counts.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Account {
    /// Sending paused (`UpdateAccountSendingEnabled false`, `PutAccountSendingAttributes`).
    pub(crate) paused: bool,
    /// `PutAccountDetails`, as given.
    #[serde(with = "json_text")]
    pub(crate) details: Option<Value>,
    /// `BOUNCE`, `COMPLAINT`: what bounces and complaints add to the suppression list. `None` is AWS's default, both.
    pub(crate) suppressed_reasons: Option<Vec<String>>,
    /// When each message of the last 24 hours was accepted, oldest first (the quota counts them).
    pub(crate) sent_ms: Vec<i64>,
    /// Fifteen-minute buckets of the last two weeks, by bucket start: attempts, bounces, complaints, rejects.
    pub(crate) stats: BTreeMap<i64, [u64; 4]>,
}

/// One event in a sent message's life, as the console and the test endpoint show it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct MailEvent {
    /// `Send`, `Delivery`, `Bounce`, `Complaint`, `Reject`, `Rendering Failure`, `DeliveryDelay`.
    pub(crate) kind: String,
    pub(crate) at_ms: i64,
    pub(crate) recipients: Vec<String>,
    /// The event's own object (`bounce`, `delivery`, ...), as SES publishes it.
    #[serde(with = "json_text")]
    pub(crate) detail: Value,
    /// Where it was published: `sns:<arn>`, `eventbridge:<arn>`, `cloudwatch`, `firehose (stored, not delivered)`.
    pub(crate) published: Vec<String>,
}

/// What the relay did with a message.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Relayed {
    /// `sending`, `sent`, `failed`, or `skipped` (no recipient is on the allowlist).
    pub(crate) state: String,
    pub(crate) to: Vec<String>,
    pub(crate) skipped: Vec<String>,
    pub(crate) error: Option<String>,
    pub(crate) at_ms: i64,
}

/// A sent message's metadata. Its bytes are a row of their own, read only when asked for.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Mail {
    pub(crate) id: String,
    pub(crate) region: String,
    /// The account that sent it.
    pub(crate) account: String,
    pub(crate) at_ms: i64,
    /// The envelope sender (`Source`, or the From address).
    pub(crate) source: String,
    pub(crate) from: Vec<String>,
    pub(crate) to: Vec<String>,
    pub(crate) cc: Vec<String>,
    pub(crate) bcc: Vec<String>,
    pub(crate) reply_to: Vec<String>,
    pub(crate) subject: String,
    /// `SendEmail` (v2), `SendRawEmail` (v1)...
    pub(crate) api: String,
    pub(crate) template: Option<String>,
    pub(crate) configuration_set: Option<String>,
    pub(crate) tags: Vec<(String, String)>,
    pub(crate) size: u64,
    pub(crate) events: Vec<MailEvent>,
    pub(crate) relay: Option<Relayed>,
}

impl Mail {
    /// Every recipient of the envelope: To, Cc and Bcc.
    pub(crate) fn destinations(&self) -> Vec<String> {
        self.to
            .iter()
            .chain(&self.cc)
            .chain(&self.bcc)
            .cloned()
            .collect()
    }
}
