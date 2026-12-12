//! A container's output, as ECS's `awslogs` driver sends it: each line an event in the stream
//! `<awslogs-stream-prefix>/<container>/<task id>` (the container's id with no prefix) of `awslogs-group`, in `awslogs-region`. Lines
//! are sent at most every second, or every 1,000 lines, until the container's output ends.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use aws_containers::LogStream;
use aws_peers::Peers;
use aws_wire::service::Caller;
use doze_runtime::Clock;
use serde_json::{Value, json};

use super::peer::acting;

/// The most lines sent in one `PutLogEvents`.
const BATCH: usize = 1000;
/// The longest a line waits to be sent.
const EVERY: Duration = Duration::from_secs(1);

/// Where a container's lines go.
#[derive(Debug, Clone)]
pub(crate) struct Target {
    pub(crate) group: String,
    pub(crate) stream: String,
    pub(crate) caller: Caller,
}

impl Target {
    /// The target `awslogs` options name for container `name` of task `task` (runtime id `runtime`).
    pub(crate) fn of(
        options: &BTreeMap<String, String>,
        caller: &Caller,
        (name, task, runtime): (&str, &str, &str),
    ) -> Self {
        let stream = match options
            .get("awslogs-stream-prefix")
            .filter(|p| !p.is_empty())
        {
            Some(prefix) => format!("{prefix}/{name}/{task}"),
            None => runtime.to_owned(),
        };
        Self {
            group: options.get("awslogs-group").cloned().unwrap_or_default(),
            stream,
            caller: acting(caller, options.get("awslogs-region").map(String::as_str)),
        }
    }
}

/// Follows `logs` until it ends, sending its lines to `target`.
pub(crate) async fn follow(
    mut logs: LogStream,
    peers: Arc<Peers>,
    target: Target,
    clock: Arc<dyn Clock>,
) {
    let made = peers
        .call(
            "ecs",
            &target.caller,
            "logs",
            "CreateLogStream",
            &json!({"logGroupName": target.group, "logStreamName": target.stream}),
        )
        .await;
    if let Err(e) = made
        && !e.code.contains("AlreadyExists")
    {
        tracing::warn!(
            "ecs: cannot write to {} / {}: {}",
            target.group,
            target.stream,
            e.message
        );
        return;
    }
    let (mut partial, mut lines): (Vec<u8>, Vec<(i64, String)>) = (Vec::new(), Vec::new());
    loop {
        let next = tokio::time::timeout(EVERY, logs.next()).await;
        let ended = matches!(next, Ok(None));
        let quiet = next.is_err();
        if let Ok(Some((_, bytes))) = next {
            partial.extend_from_slice(&bytes);
            while let Some(at) = partial.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = partial.drain(..=at).collect();
                let text = String::from_utf8_lossy(&line)
                    .trim_end_matches(['\n', '\r'])
                    .to_owned();
                lines.push((clock.now_ms(), text));
            }
        }
        if ended && !partial.is_empty() {
            lines.push((
                clock.now_ms(),
                String::from_utf8_lossy(&partial).into_owned(),
            ));
            partial.clear();
        }
        if !lines.is_empty() && (ended || quiet || lines.len() >= BATCH) {
            put(&peers, &target, std::mem::take(&mut lines)).await;
        }
        if ended {
            return;
        }
    }
}

async fn put(peers: &Peers, target: &Target, lines: Vec<(i64, String)>) {
    let events: Vec<Value> = lines
        .into_iter()
        .map(|(t, m)| json!({"timestamp": t, "message": m}))
        .collect();
    let body =
        json!({"logGroupName": target.group, "logStreamName": target.stream, "logEvents": events});
    if let Err(e) = peers
        .call("ecs", &target.caller, "logs", "PutLogEvents", &body)
        .await
    {
        tracing::warn!(
            "ecs: could not write to {} / {}: {}",
            target.group,
            target.stream,
            e.message
        );
    }
}
