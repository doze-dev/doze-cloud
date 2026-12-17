//! v1's configuration set calls, read into the v2 shape the store keeps and written back out of it.

use std::collections::BTreeMap;

use aws_wire::ApiError;
use aws_wire::input::In;
use serde_json::{Map, Value, json};

use crate::api::Api;
use crate::core::Core;
use crate::errors::v1_error;
use crate::identities::{v1_word, v2_word};
use crate::page::page;

/// A v1 event type (`renderingFailure`) as v2 spells it (`RENDERING_FAILURE`).
fn v2_type(t: &str) -> String {
    let mut c = t.chars();
    let upper = c
        .next()
        .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
        .unwrap_or_default();
    v2_word(&upper)
}

/// A v2 event type as v1 spells it, when v1 has it.
fn v1_type(t: &str) -> Option<String> {
    let w = v1_word(t);
    let mut c = w.chars();
    let lower = c
        .next()
        .map(|f| f.to_ascii_lowercase().to_string() + c.as_str())?;
    const V1: &[&str] = &[
        "send",
        "reject",
        "bounce",
        "complaint",
        "delivery",
        "open",
        "click",
        "renderingFailure",
    ];
    V1.contains(&lower.as_str()).then_some(lower)
}

/// A v2 dimension source (`MESSAGE_TAG`) as v1 spells it (`messageTag`).
fn v1_source(s: &str) -> String {
    let w = v1_word(s);
    let mut c = w.chars();
    c.next()
        .map(|f| f.to_ascii_lowercase().to_string() + c.as_str())
        .unwrap_or_default()
}

/// Renames the keys of an object.
fn renamed(v: Option<&Value>, pairs: &[(&str, &str)]) -> Option<Value> {
    let o = v?.as_object()?;
    let mut out = Map::new();
    for (k, x) in o {
        let to = pairs
            .iter()
            .find(|(a, _)| a == k)
            .map_or(k.as_str(), |(_, b)| b);
        out.insert(to.to_owned(), x.clone());
    }
    Some(Value::Object(out))
}

/// The dimension configurations with their value source respelled by `f`.
fn dimensions(v: Option<&Value>, f: impl Fn(&str) -> String) -> Option<Value> {
    let dims = v?.get("DimensionConfigurations")?.as_array()?;
    let out: Vec<Value> = dims
        .iter()
        .map(|d| {
            let mut d = d.clone();
            if let Some(src) = d
                .get("DimensionValueSource")
                .and_then(Value::as_str)
                .map(&f)
            {
                crate::answer::put(&mut d, "DimensionValueSource", json!(src));
            }
            d
        })
        .collect();
    Some(json!({"DimensionConfigurations": out}))
}

/// v1's `EventDestination` as the store keeps it.
pub(crate) fn from_v1(d: &Value) -> Value {
    let types: Vec<String> = crate::publish::strings_of(d.get("MatchingEventTypes"))
        .iter()
        .map(|t| v2_type(t))
        .collect();
    let mut out = json!({
        "Name": d.get("Name"), "Enabled": d.get("Enabled").and_then(Value::as_bool).unwrap_or(false),
        "MatchingEventTypes": types,
    });
    if let Some(s) = renamed(d.get("SNSDestination"), &[("TopicARN", "TopicArn")]) {
        crate::answer::put(&mut out, "SnsDestination", s);
    }
    let firehose = [
        ("IAMRoleARN", "IamRoleArn"),
        ("DeliveryStreamARN", "DeliveryStreamArn"),
    ];
    if let Some(f) = renamed(d.get("KinesisFirehoseDestination"), &firehose) {
        crate::answer::put(&mut out, "KinesisFirehoseDestination", f);
    }
    if let Some(c) = dimensions(d.get("CloudWatchDestination"), v2_type) {
        crate::answer::put(&mut out, "CloudWatchDestination", c);
    }
    out
}

/// A stored destination as v1 writes it (what v1 cannot say, EventBridge and Pinpoint, is left out).
pub(crate) fn to_v1(d: &Value) -> Value {
    let types: Vec<String> = crate::publish::strings_of(d.get("MatchingEventTypes"))
        .iter()
        .filter_map(|t| v1_type(t))
        .collect();
    let mut out =
        json!({"Name": d.get("Name"), "Enabled": d.get("Enabled"), "MatchingEventTypes": types});
    if let Some(s) = renamed(d.get("SnsDestination"), &[("TopicArn", "TopicARN")]) {
        crate::answer::put(&mut out, "SNSDestination", s);
    }
    let firehose = [
        ("IamRoleArn", "IAMRoleARN"),
        ("DeliveryStreamArn", "DeliveryStreamARN"),
    ];
    if let Some(f) = renamed(d.get("KinesisFirehoseDestination"), &firehose) {
        crate::answer::put(&mut out, "KinesisFirehoseDestination", f);
    }
    if let Some(c) = dimensions(d.get("CloudWatchDestination"), v1_source) {
        crate::answer::put(&mut out, "CloudWatchDestination", c);
    }
    out
}

impl Core {
    pub(crate) fn v1_create_set(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let name = r.get("ConfigurationSet").and_then(|s| s.opt("Name"));
        self.make_set(
            Api::V1,
            r.region(),
            name.unwrap_or_default(),
            BTreeMap::new(),
            BTreeMap::new(),
        )?;
        Ok(json!({}))
    }

    pub(crate) fn v1_describe_set(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let asked = r.strings("ConfigurationSetAttributeNames");
        let s = self.set_or(Api::V1, r.region(), r.s("ConfigurationSetName"))?;
        let mut out = json!({"ConfigurationSet": {"Name": s.name}});
        let wants = |a: &str| asked.iter().any(|x| x == a);
        if wants("eventDestinations") {
            crate::answer::put(
                &mut out,
                "EventDestinations",
                s.destinations
                    .iter()
                    .map(|d| to_v1(&crate::config_sets::shown(d)))
                    .collect(),
            );
        }
        if wants("trackingOptions")
            && let Some(t) = s
                .options
                .get("TrackingOptions")
                .and_then(|t| t.get("CustomRedirectDomain"))
        {
            crate::answer::put(
                &mut out,
                "TrackingOptions",
                json!({"CustomRedirectDomain": t}),
            );
        }
        if wants("deliveryOptions")
            && let Some(t) = s
                .options
                .get("DeliveryOptions")
                .and_then(|d| d.get("TlsPolicy"))
                .and_then(Value::as_str)
        {
            crate::answer::put(
                &mut out,
                "DeliveryOptions",
                json!({"TlsPolicy": v1_word(t)}),
            );
        }
        if wants("reputationOptions") {
            let metrics = s
                .options
                .get("ReputationOptions")
                .and_then(|o| o.get("ReputationMetricsEnabled"));
            crate::answer::put(
                &mut out,
                "ReputationOptions",
                json!({"SendingEnabled": s.sending(), "ReputationMetricsEnabled": metrics.and_then(Value::as_bool).unwrap_or(false)}),
            );
        }
        Ok(out)
    }

    pub(crate) fn v1_list_sets(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let prefix = format!("{}/", r.region());
        let all: Vec<Value> = self
            .sets
            .with_prefix(&prefix)
            .map(|(_, s)| json!({"Name": s.name}))
            .collect();
        let (shown, next) = page(Api::V1, &all, r.opt("NextToken"), r.int("MaxItems"))?;
        Ok(json!({"ConfigurationSets": shown, "NextToken": next}))
    }

    pub(crate) fn v1_put_destination(
        &mut self,
        r: &In<'_>,
        replace: bool,
    ) -> Result<Value, ApiError> {
        let dest = from_v1(&r.json("EventDestination").unwrap_or(Value::Null));
        let set = r.s("ConfigurationSetName");
        self.put_destination(Api::V1, (r.region(), set), dest, replace)?;
        Ok(json!({}))
    }

    /// Sets one member of an option group (`SendingOptions.SendingEnabled`), keeping the group's others.
    pub(crate) fn v1_set_option(
        &mut self,
        r: &In<'_>,
        (group, member): (&str, &str),
        value: Value,
    ) -> Result<Value, ApiError> {
        let s = self.set_or(Api::V1, r.region(), r.s("ConfigurationSetName"))?;
        let entry = s
            .options
            .entry(group.to_owned())
            .or_insert_with(|| json!({}));
        crate::answer::put(entry, member, value);
        Ok(json!({}))
    }

    /// v1's tracking options: create refuses when they exist, update and delete when they do not.
    pub(crate) fn v1_tracking(&mut self, r: &In<'_>, verb: &str) -> Result<Value, ApiError> {
        let domain = r
            .get("TrackingOptions")
            .and_then(|t| t.get("CustomRedirectDomain"))
            .map(|d| d.to_json());
        let name = r.s("ConfigurationSetName").to_owned();
        let s = self.set_or(Api::V1, r.region(), &name)?;
        let has = s.options.contains_key("TrackingOptions");
        match (verb, has) {
            ("create", true) => Err(v1_error(
                "TrackingOptionsAlreadyExistsException",
                format!("Tracking options for configuration set {name} already exist."),
            )),
            ("update" | "delete", false) => Err(v1_error(
                "TrackingOptionsDoesNotExistException",
                format!("Tracking options for configuration set {name} do not exist."),
            )),
            ("delete", true) => {
                s.options.remove("TrackingOptions");
                Ok(json!({}))
            }
            _ => {
                s.options.insert(
                    "TrackingOptions".into(),
                    json!({"CustomRedirectDomain": domain}),
                );
                Ok(json!({}))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_destination_survives_both_spellings() {
        let v1 = json!({"Name": "d", "Enabled": true, "MatchingEventTypes": ["send", "renderingFailure"],
            "SNSDestination": {"TopicARN": "arn:aws:sns:us-east-1:000000000000:t"},
            "CloudWatchDestination": {"DimensionConfigurations": [{"DimensionName": "n", "DimensionValueSource": "messageTag", "DefaultDimensionValue": "x"}]}});
        let v2 = from_v1(&v1);
        assert_eq!(
            v2["MatchingEventTypes"],
            json!(["SEND", "RENDERING_FAILURE"])
        );
        assert_eq!(
            v2["SnsDestination"]["TopicArn"],
            json!("arn:aws:sns:us-east-1:000000000000:t")
        );
        assert_eq!(
            v2["CloudWatchDestination"]["DimensionConfigurations"][0]["DimensionValueSource"],
            json!("MESSAGE_TAG")
        );
        assert_eq!(to_v1(&v2), v1);
    }
}
