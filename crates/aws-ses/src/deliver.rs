//! What a send asks to be done once its answer is on disk, off the actor: events published through the peer bus (SNS `Publish`,
//! EventBridge `PutEvents`, CloudWatch `PutMetricData`), and copies sent through the relay. Nothing here can fail the send: AWS
//! publishes after it has answered too, and a destination that is gone loses the event.

use std::sync::Arc;

use aws_peers::Peers;
use aws_wire::service::Caller;
use serde_json::{Value, json};

/// Where one event goes.
#[derive(Clone, Debug)]
pub(crate) enum Target {
    Sns {
        topic: String,
        message: String,
    },
    Bus {
        bus: String,
        detail_type: String,
        detail: Value,
        resources: Vec<String>,
        at_ms: i64,
    },
    Metric {
        body: Value,
    },
}

/// One thing to do after a send.
#[derive(Clone, Debug)]
pub(crate) enum Outbound {
    /// An event to publish, as SES acting for the caller.
    Publish { caller: Caller, target: Target },
    /// A copy to send through the relay.
    Relay(crate::relay::Copy),
}

/// Does `work`, each item in a task of its own.
pub(crate) fn spawn_all(
    peers: Option<&Arc<Peers>>,
    tasks: &doze_runtime::Tasks,
    relayed: &crate::relay::Done,
    work: Vec<Outbound>,
) {
    for item in work {
        match item {
            Outbound::Publish { caller, target } => {
                let Some(peers) = peers.cloned() else {
                    continue;
                };
                tasks.spawn(async move { publish(&peers, &caller, target).await });
            }
            Outbound::Relay(copy) => {
                let done = relayed.clone();
                tasks.spawn(async move { crate::relay::send(copy, done).await });
            }
        }
    }
}

pub(crate) async fn publish(peers: &Peers, caller: &Caller, target: Target) {
    let (service, op, body) = match target {
        Target::Sns { topic, message } => (
            "sns",
            "Publish",
            json!({"TopicArn": topic, "Message": message}),
        ),
        Target::Bus {
            bus,
            detail_type,
            detail,
            resources,
            at_ms,
        } => {
            // WHY: a time in ms is far below 2^53.
            #[allow(clippy::cast_precision_loss)]
            let time = at_ms as f64 / 1000.0;
            let entry = json!({
                "Source": "aws.ses", "DetailType": detail_type, "Detail": detail.to_string(),
                "Resources": resources, "EventBusName": bus, "Time": time,
            });
            ("events", "PutEvents", json!({"Entries": [entry]}))
        }
        Target::Metric { body } => ("monitoring", "PutMetricData", body),
    };
    match peers.call("ses", caller, service, op, &body).await {
        Ok(answer)
            if answer
                .get("FailedEntryCount")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                > 0 =>
        {
            let why = answer
                .pointer("/Entries/0/ErrorMessage")
                .and_then(Value::as_str)
                .unwrap_or("refused");
            tracing::warn!("ses: an event was not put on EventBridge: {why}");
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(
            "ses: an event was not published to {service}: {}",
            e.message
        ),
    }
}
