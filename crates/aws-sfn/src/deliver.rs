//! Log records and status-change events, sent outside the actor. Records go to CloudWatch Logs
//! ([`Peers::put_log_events`]; a group that does not exist is reported once in doze's own log). Status changes go to the account's default event
//! bus as `aws.states` / `Step Functions Execution Status Change`. A service that is not running is skipped without complaint.

use std::sync::Arc;

use aws_peers::Peers;
use aws_wire::service::Caller;
use serde_json::{Value, json};

use crate::effects::LogWrite;

pub(crate) async fn send(
    peers: Arc<Peers>,
    caller: Caller,
    logs: Vec<LogWrite>,
    notices: Vec<(Value, String, String, String)>,
) {
    for w in logs {
        write(&peers, &caller, w).await;
    }
    for (detail, resource, region, account) in notices {
        let as_account = Caller {
            region,
            account_id: account,
            ..caller.clone()
        };
        let detail = detail.to_string();
        let resources = [resource];
        let event = aws_peers::event_bus::Event {
            bus: None,
            source: "aws.states",
            detail_type: "Step Functions Execution Status Change",
            detail: &detail,
            resources: &resources,
            time_ms: None,
        };
        if let Err(e) = aws_peers::event_bus::put(&peers, Some("states"), &as_account, &event).await
            && aws_peers::not_running(&e) != Some("events")
        {
            tracing::debug!(
                "step functions: the status event was not put on the default bus: {}",
                e.message
            );
        }
    }
}

async fn write(peers: &Peers, caller: &Caller, w: LogWrite) {
    let group = w
        .group_arn
        .split_once(":log-group:")
        .map_or(w.group_arn.as_str(), |(_, g)| g)
        .trim_end_matches(":*");
    let as_account = Caller {
        region: w.region.clone(),
        account_id: w.account.clone(),
        ..caller.clone()
    };
    let events: Vec<Value> = w
        .records
        .iter()
        .map(|(ms, m)| json!({"timestamp": ms, "message": m}))
        .collect();
    let to = aws_peers::LogStream {
        group,
        stream: &w.stream,
        makes_group: false,
    };
    if let Err(e) = peers
        .put_log_events("states", &as_account, to, events)
        .await
        && aws_peers::not_running(&e) != Some("logs")
    {
        tracing::warn!("step functions: cannot log to {group}: {}", e.message);
    }
}
