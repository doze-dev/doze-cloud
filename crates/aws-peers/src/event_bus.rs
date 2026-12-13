//! Putting an event on an EventBridge bus from another service: S3's object events, Step Functions' and ECS's status changes,
//! SES's sending events, a Lambda destination, a Scheduler target. The event goes over the bus as a `PutEvents` made by the
//! sending service, so it is matched against the rules, archived and delivered like any other, and is not asked of the
//! authorizer again (the service's own caller was).

use aws_wire::ApiError;
use aws_wire::service::Caller;
use serde_json::{Map, Value, json};

use crate::Peers;

/// One event to put.
#[derive(Clone, Copy, Debug)]
pub struct Event<'a> {
    /// The bus, by name or ARN; the caller's default bus when `None`.
    pub bus: Option<&'a str>,
    /// `aws.s3`.
    pub source: &'a str,
    /// `Object Created`.
    pub detail_type: &'a str,
    /// The event's `detail`, as JSON text.
    pub detail: &'a str,
    /// The ARNs the event is about.
    pub resources: &'a [String],
    /// When it happened, in milliseconds since the epoch; when EventBridge takes it when `None`.
    pub time_ms: Option<i64>,
}

/// The `PutEvents` entry of `event`.
fn entry(event: &Event<'_>) -> Value {
    let mut entry = Map::new();
    if let Some(bus) = event.bus {
        entry.insert("EventBusName".into(), json!(bus));
    }
    entry.insert("Source".into(), json!(event.source));
    entry.insert("DetailType".into(), json!(event.detail_type));
    entry.insert("Detail".into(), json!(event.detail));
    entry.insert("Resources".into(), json!(event.resources));
    if let Some(ms) = event.time_ms {
        // WHY: a time in ms is far below 2^53, so the conversion to seconds loses nothing.
        #[allow(clippy::cast_precision_loss)]
        entry.insert("Time".into(), json!(ms as f64 / 1000.0));
    }
    Value::Object(entry)
}

/// Puts `event` on its bus, as service `acting` (`s3`) for `caller`, or as `caller` itself (a role's session) when `acting` is
/// `None`. The default bus is the one of the caller's account and Region.
///
/// # Errors
/// EventBridge's own error (a call to it when it is not running is told by [`crate::not_running`]), or the bus's refusal of the
/// entry: its `ErrorCode` and `ErrorMessage`, as a 400.
pub async fn put(
    peers: &Peers,
    acting: Option<&str>,
    caller: &Caller,
    event: &Event<'_>,
) -> Result<(), ApiError> {
    let body = json!({"Entries": [entry(event)]});
    let answer = match acting {
        Some(acting) => {
            peers
                .call(acting, caller, "events", "PutEvents", &body)
                .await?
        }
        None => peers.call_as(caller, "events", "PutEvents", &body).await?,
    };
    if answer
        .get("FailedEntryCount")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        == 0
    {
        return Ok(());
    }
    let text = |k: &str| {
        answer
            .pointer(&format!("/Entries/0/{k}"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    Err(ApiError::new(
        400,
        text("ErrorCode").unwrap_or_else(|| "PutEventsFailed".to_owned()),
        text("ErrorMessage").unwrap_or_else(|| "EventBridge refused the event".to_owned()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_carries_what_the_event_says_and_nothing_it_does_not() {
        let resources = ["arn:aws:s3:::b".to_owned()];
        let mut event = Event {
            bus: None,
            source: "aws.s3",
            detail_type: "Object Created",
            detail: r#"{"bucket":{"name":"b"}}"#,
            resources: &resources,
            time_ms: Some(1_500),
        };
        assert_eq!(
            entry(&event),
            json!({"Source": "aws.s3", "DetailType": "Object Created", "Detail": "{\"bucket\":{\"name\":\"b\"}}",
                "Resources": ["arn:aws:s3:::b"], "Time": 1.5})
        );
        event.bus = Some("orders");
        event.time_ms = None;
        assert_eq!(entry(&event).get("EventBusName"), Some(&json!("orders")));
        assert!(entry(&event).get("Time").is_none());
    }
}
