//! Publishing a message's events: to each enabled event destination of its configuration set whose types match (SNS topics,
//! EventBridge buses and CloudWatch metrics that doze-cloud runs; Firehose and Pinpoint destinations are kept and not delivered),
//! and, for bounces, complaints and deliveries, to the topics its identity names (SES's older notifications). The JSON is SES's.

use aws_wire::service::Caller;
use serde_json::{Map, Value, json};

use crate::core::Core;
use crate::deliver::{Outbound, Target};
use crate::model::{Mail, MailEvent};

/// The member an event's own object is under (`bounce`, `failure`...).
fn member(kind: &str) -> &'static str {
    match kind {
        "Send" => "send",
        "Delivery" => "delivery",
        "Bounce" => "bounce",
        "Complaint" => "complaint",
        "Reject" => "reject",
        "Rendering Failure" => "failure",
        "DeliveryDelay" => "deliveryDelay",
        _ => "detail",
    }
}

/// The event type as `MatchingEventTypes` names it (`RENDERING_FAILURE`).
fn matching(kind: &str) -> String {
    match kind {
        "Rendering Failure" => "RENDERING_FAILURE".to_owned(),
        "DeliveryDelay" => "DELIVERY_DELAY".to_owned(),
        other => other.to_ascii_uppercase(),
    }
}

/// EventBridge's `detail-type` for the event.
fn detail_type(kind: &str) -> &'static str {
    match kind {
        "Send" => "Email Sent",
        "Delivery" => "Email Delivered",
        "Bounce" => "Email Bounced",
        "Complaint" => "Email Complaint Received",
        "Reject" => "Email Rejected",
        "Rendering Failure" => "Email Rendering Failed",
        "DeliveryDelay" => "Email Delivery Delayed",
        _ => "Email Event",
    }
}

/// CloudWatch's metric name for the event.
fn metric(kind: &str) -> String {
    kind.replace(' ', "")
}

/// What every event of one message shares.
struct Shared<'a> {
    mail: &'a Mail,
    caller: &'a Caller,
    headers: Vec<(String, String)>,
    source_arn: String,
}

impl Shared<'_> {
    /// The `mail` object (`classic` adds what SES's older notifications carry, and leaves the headers to `with_headers`).
    fn mail_object(&self, classic: bool, with_headers: bool) -> Value {
        let m = self.mail;
        let header = |n: &str| {
            self.headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(n))
                .map(|(_, v)| v.clone())
        };
        let mut common =
            json!({"from": m.from, "to": m.to, "messageId": m.id, "subject": m.subject});
        if !m.cc.is_empty() {
            crate::answer::put(&mut common, "cc", json!(m.cc));
        }
        if let Some(d) = header("Date") {
            crate::answer::put(&mut common, "date", json!(d));
        }
        let mut o = json!({
            "timestamp": aws_core::time::format_iso8601_ms(m.at_ms), "source": m.source, "sourceArn": self.source_arn,
            "sendingAccountId": self.caller.account_id, "messageId": m.id,
            "destination": m.destinations().iter().map(|a| crate::address::bare(a)).collect::<Vec<_>>(),
        });
        if classic {
            crate::answer::put(&mut o, "sourceIp", json!("127.0.0.1"));
            crate::answer::put(&mut o, "callerIdentity", json!(self.caller.access_key_id));
        } else {
            crate::answer::put(&mut o, "tags", self.tags());
        }
        if with_headers {
            crate::answer::put(&mut o, "headersTruncated", json!(false));
            crate::answer::put(
                &mut o,
                "headers",
                self.headers
                    .iter()
                    .map(|(n, v)| json!({"name": n, "value": v}))
                    .collect(),
            );
            crate::answer::put(&mut o, "commonHeaders", common);
        }
        o
    }

    fn tags(&self) -> Value {
        let m = self.mail;
        let mut t = Map::new();
        if let Some(set) = &m.configuration_set {
            t.insert("ses:configuration-set".into(), json!([set]));
        }
        t.insert("ses:source-ip".into(), json!(["127.0.0.1"]));
        t.insert(
            "ses:from-domain".into(),
            json!([crate::address::domain(&m.source)]),
        );
        t.insert(
            "ses:caller-identity".into(),
            json!([self.caller.access_key_id]),
        );
        for (k, v) in &m.tags {
            t.insert(k.clone(), json!([v]));
        }
        Value::Object(t)
    }

    fn event_json(&self, e: &MailEvent) -> Value {
        let mut v = json!({"eventType": e.kind, "mail": self.mail_object(false, true)});
        crate::answer::put(&mut v, member(&e.kind), e.detail.clone());
        v
    }
}

impl Core {
    /// Publishes the events of `mail` from the `from`th on, and notes on each where it went.
    pub(crate) fn publish_all(
        &mut self,
        caller: &Caller,
        mail: &mut Mail,
        raw: &[u8],
        from: usize,
    ) {
        let headers = crate::parse::envelope(raw)
            .map(|e| e.headers)
            .unwrap_or_default();
        let sender = crate::address::bare(&mail.source).to_ascii_lowercase();
        let identity = self
            .identity(&mail.region, &sender)
            .or_else(|| self.identity(&mail.region, &crate::address::domain(&sender)))
            .cloned();
        let source_arn = crate::ids::identity_arn(
            &mail.region,
            &caller.account_id,
            identity
                .as_ref()
                .map_or(sender.as_str(), |i| i.name.as_str()),
        );
        let destinations: Vec<Value> = mail
            .configuration_set
            .as_ref()
            .and_then(|s| self.set(&mail.region, s))
            .map(|s| s.destinations.clone())
            .unwrap_or_default();
        let mut events = std::mem::take(&mut mail.events);
        {
            let shared = Shared {
                mail,
                caller,
                headers,
                source_arn,
            };
            for e in events.iter_mut().skip(from) {
                let mut out = Vec::new();
                for d in destinations.iter().filter(|d| wants(d, &e.kind)) {
                    e.published.push(to_destination(&shared, e, d, &mut out));
                }
                if let Some(i) = &identity
                    && let Some(topic) = i.topics.get(e.kind.as_str())
                {
                    let with = i.headers_in.get(e.kind.as_str()).copied().unwrap_or(false);
                    out.push(classic(&shared, e, topic, with));
                    e.published.push(format!("sns:{topic}"));
                }
                self.outbound.extend(out);
            }
        }
        mail.events = events;
    }
}

/// Whether destination `d` is on and takes events of `kind`.
fn wants(d: &Value, kind: &str) -> bool {
    let on = d.get("Enabled").and_then(Value::as_bool).unwrap_or(false);
    let types = strings_of(d.get("MatchingEventTypes"));
    on && types.contains(&matching(kind))
}

/// The publication of `e` to destination `d`; answers where it went.
fn to_destination(s: &Shared<'_>, e: &MailEvent, d: &Value, out: &mut Vec<Outbound>) -> String {
    let caller = s.caller.clone();
    if let Some(topic) = d
        .pointer("/SnsDestination/TopicArn")
        .and_then(Value::as_str)
    {
        let message = s.event_json(e).to_string();
        out.push(Outbound::Publish {
            caller,
            target: Target::Sns {
                topic: topic.to_owned(),
                message,
            },
        });
        return format!("sns:{topic}");
    }
    if let Some(bus) = d
        .pointer("/EventBridgeDestination/EventBusArn")
        .and_then(Value::as_str)
    {
        let target = Target::Bus {
            bus: bus.to_owned(),
            detail_type: detail_type(&e.kind).to_owned(),
            detail: s.event_json(e),
            resources: vec![s.source_arn.clone()],
            at_ms: e.at_ms,
        };
        out.push(Outbound::Publish { caller, target });
        return format!("eventbridge:{bus}");
    }
    if let Some(cw) = d.get("CloudWatchDestination") {
        let body = metric_data(s, e, cw);
        out.push(Outbound::Publish {
            caller,
            target: Target::Metric { body },
        });
        return "cloudwatch:AWS/SES".to_owned();
    }
    if d.get("KinesisFirehoseDestination").is_some() {
        return "firehose (kept, not delivered)".to_owned();
    }
    "pinpoint (kept, not delivered)".to_owned()
}

/// `PutMetricData` for one event: a count of one, with each configured dimension's value from the message's tags or headers, else
/// its default.
fn metric_data(s: &Shared<'_>, e: &MailEvent, cw: &Value) -> Value {
    let dims: Vec<Value> = cw
        .get("DimensionConfigurations")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .map(|c| {
            let name = c
                .get("DimensionName")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let default = c
                .get("DefaultDimensionValue")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let found = match c.get("DimensionValueSource").and_then(Value::as_str) {
                Some("MESSAGE_TAG") => s
                    .mail
                    .tags
                    .iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v.clone()),
                Some("EMAIL_HEADER") => s
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.clone()),
                _ => None,
            };
            json!({"Name": name, "Value": found.unwrap_or_else(|| default.to_owned())})
        })
        .collect();
    json!({"Namespace": "AWS/SES", "MetricData": [{
        "MetricName": metric(&e.kind), "Dimensions": dims, "Value": 1.0, "Unit": "Count",
        "Timestamp": crate::answer::secs(e.at_ms),
    }]})
}

/// SES's older notification (`notificationType`) of a bounce, complaint or delivery to the identity's topic.
fn classic(s: &Shared<'_>, e: &MailEvent, topic: &str, with_headers: bool) -> Outbound {
    let mut v = json!({"notificationType": e.kind, "mail": s.mail_object(true, with_headers)});
    crate::answer::put(&mut v, member(&e.kind), e.detail.clone());
    let target = Target::Sns {
        topic: topic.to_owned(),
        message: v.to_string(),
    };
    Outbound::Publish {
        caller: s.caller.clone(),
        target,
    }
}

/// A list of strings, or none.
pub(crate) fn strings_of(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}
