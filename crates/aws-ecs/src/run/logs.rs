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
    let mut held = Held::default();
    loop {
        let read = read(&mut logs, held.due).await;
        let ended = matches!(read, Ok(None));
        if let Ok(Some((_, bytes))) = &read {
            held.take(bytes, clock.now_ms());
        }
        if ended {
            held.end(clock.now_ms());
        }
        let due = ended || read.is_err() || held.lines.len() >= BATCH;
        if due && !held.lines.is_empty() {
            held.due = None;
            put(&peers, &target, std::mem::take(&mut held.lines)).await;
        }
        if ended {
            return;
        }
    }
}

/// A piece of the container's output, or `None` at its end.
type Read = <aws_containers::Next<'static> as Future>::Output;

/// The oldest line held has waited [`EVERY`].
#[derive(Debug, PartialEq, Eq)]
struct Due;

/// The container's next output, or the moment the lines held are due. With no line held there is nothing to be late with: the
/// follower sleeps until the container writes, however long that is, and a silent container costs no wake-up.
async fn read(logs: &mut LogStream, due: Option<tokio::time::Instant>) -> Result<Read, Due> {
    match due {
        Some(at) => tokio::time::timeout_at(at, logs.next())
            .await
            .map_err(|_| Due),
        None => Ok(logs.next().await),
    }
}

/// The lines read and not yet sent, with the text after the last line end.
#[derive(Debug, Default)]
struct Held {
    partial: Vec<u8>,
    lines: Vec<(i64, String)>,
    /// When the oldest line held is sent at the latest.
    due: Option<tokio::time::Instant>,
}

impl Held {
    /// Takes a piece of output: each whole line in it becomes an event at `now`. One pass over the piece, whatever the number
    /// of lines in it.
    fn take(&mut self, bytes: &[u8], now: i64) {
        let mut rest = bytes;
        while let Some(at) = rest.iter().position(|b| *b == b'\n') {
            let (line, after) = rest.split_at(at);
            self.partial.extend_from_slice(line);
            self.line(now);
            rest = after.get(1..).unwrap_or_default();
        }
        self.partial.extend_from_slice(rest);
    }

    /// The output ended: what follows the last line end is a line too.
    fn end(&mut self, now: i64) {
        if !self.partial.is_empty() {
            self.line(now);
        }
    }

    fn line(&mut self, now: i64) {
        let text = String::from_utf8_lossy(&self.partial)
            .trim_end_matches('\r')
            .to_owned();
        self.partial.clear();
        self.lines.push((now, text));
        if self.due.is_none() {
            self.due = Some(tokio::time::Instant::now() + EVERY);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A container that has written what it was given and now says nothing.
    struct Silent(Vec<&'static str>);

    impl aws_containers::Source for Silent {
        fn next(&mut self) -> aws_containers::Next<'_> {
            Box::pin(async move {
                if self.0.is_empty() {
                    std::future::pending::<()>().await;
                }
                Some((aws_containers::Output::Stdout, self.0.remove(0).into()))
            })
        }
    }

    #[test]
    fn output_is_cut_into_lines_across_pieces() {
        let mut held = Held::default();
        held.take(b"one\r\ntw", 1);
        held.take(b"o\n\nthr", 2);
        held.end(3);
        let lines: Vec<(i64, &str)> = held.lines.iter().map(|(t, l)| (*t, l.as_str())).collect();
        assert_eq!(lines, [(1, "one"), (2, "two"), (2, ""), (3, "thr")]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_container_is_waited_on_with_no_timer_until_a_line_is_held() {
        let mut logs = LogStream(Box::new(Silent(vec!["a\n"])));
        let mut held = Held::default();
        // Nothing held: no moment to wake at, however long the container says nothing first.
        assert_eq!(held.due, None);
        let Ok(Some((_, bytes))) = read(&mut logs, held.due).await else {
            panic!("the container wrote");
        };
        held.take(&bytes, 0);
        // A line is held: it is sent a second after it was read.
        let due = held.due.expect("a held line has a moment it is sent by");
        assert_eq!(due, tokio::time::Instant::now() + EVERY);
        assert_eq!(read(&mut logs, held.due).await.err(), Some(Due));
        // Sent, and nothing held again: an hour of silence returns nothing.
        held.lines.clear();
        held.due = None;
        let waited =
            tokio::time::timeout(Duration::from_secs(3600), read(&mut logs, held.due)).await;
        assert!(waited.is_err(), "the follower woke with nothing to send");
    }
}
