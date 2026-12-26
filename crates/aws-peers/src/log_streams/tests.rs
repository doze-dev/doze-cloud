//! Writing a service's own lines to the logs service on the bus, and what a watcher sees of it.
#![allow(clippy::unwrap_used)]
use std::sync::{Arc, Mutex};

use doze_runtime::{Ctx, SystemClock, Tasks};
use serde_json::json;

use super::*;
use crate::{BusCall, CallWatcher};

/// Every call told, as `Operation 200` or `Operation Code`.
#[derive(Default)]
struct Told(Mutex<Vec<String>>);

impl CallWatcher for Told {
    fn called(&self, c: &BusCall<'_>) {
        let how = if c.code.is_empty() { "ok" } else { c.code };
        self.0
            .lock()
            .unwrap()
            .push(format!("{} {how}", c.operation));
    }
}

impl Told {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

fn caller(region: &str) -> Caller {
    Caller {
        access_key_id: "test".into(),
        account_id: "000000000000".into(),
        region: region.into(),
        endpoint: "http://localhost".into(),
        service: None,
        session_token: None,
    }
}

fn bus(dir: &std::path::Path) -> (Arc<Peers>, Arc<Told>) {
    let peers = Peers::new();
    peers.register(Arc::new(aws_logs::Logs::new(Arc::new(Ctx {
        dir: dir.to_path_buf(),
        idle: std::time::Duration::from_secs(60),
        tasks: Tasks::new(),
        clock: Arc::new(SystemClock),
        ext: None,
    }))));
    let told = Arc::new(Told::default());
    peers.watch_calls(Arc::clone(&told) as Arc<dyn CallWatcher>);
    (peers, told)
}

fn line(text: &str) -> Vec<Value> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    vec![json!({"timestamp": u64::try_from(now).unwrap(), "message": text})]
}

const FUNCTION: LogStream<'static> = LogStream {
    group: "/aws/lambda/resize",
    stream: "s",
    makes_group: true,
};

#[tokio::test]
async fn a_stream_is_made_once_and_no_write_is_refused_for_one_that_is_there() {
    let dir = std::env::temp_dir().join(format!("doze-cloud-log-streams-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&dir));
    let us = caller("us-east-1");
    let (peers, told) = bus(&dir);
    for text in ["one", "two"] {
        peers
            .put_log_events("lambda", &us, FUNCTION, line(text))
            .await
            .unwrap();
    }
    assert_eq!(
        told.take(),
        [
            "CreateLogGroup ok",
            "CreateLogStream ok",
            "PutLogEvents ok",
            "PutLogEvents ok"
        ]
    );
    // A second stream of the group does not make the group again, though the stream's name begins as the first one's.
    let next = LogStream {
        stream: "s2",
        ..FUNCTION
    };
    peers
        .put_log_events("lambda", &us, next, line("three"))
        .await
        .unwrap();
    assert_eq!(told.take(), ["CreateLogStream ok", "PutLogEvents ok"]);
    // A server that starts again has forgotten, looks, and finds them.
    *peers.log_streams.0.lock().await = HashSet::new();
    peers
        .put_log_events("lambda", &us, FUNCTION, line("four"))
        .await
        .unwrap();
    assert_eq!(told.take(), ["PutLogEvents ok"]);
    // Another region's is another group.
    peers
        .put_log_events("lambda", &caller("eu-west-1"), FUNCTION, line("five"))
        .await
        .unwrap();
    assert_eq!(told.take().len(), 3);
    drop(std::fs::remove_dir_all(&dir));
}

#[tokio::test]
async fn a_group_deleted_under_a_writer_is_made_again_and_a_users_missing_group_is_an_error() {
    let dir = std::env::temp_dir().join(format!("doze-cloud-log-gone-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&dir));
    let us = caller("us-east-1");
    let (peers, told) = bus(&dir);
    peers
        .put_log_events("lambda", &us, FUNCTION, line("one"))
        .await
        .unwrap();
    let group = json!({"logGroupName": FUNCTION.group});
    peers
        .call("test", &us, "logs", "DeleteLogGroup", &group)
        .await
        .unwrap();
    peers
        .put_log_events("lambda", &us, FUNCTION, line("two"))
        .await
        .unwrap();
    let kept = peers
        .call("test", &us, "logs", "FilterLogEvents", &group)
        .await
        .unwrap();
    assert_eq!(kept["events"][0]["message"], "two");
    told.take();
    let users = LogStream {
        group: "/not/made",
        stream: "rule",
        makes_group: false,
    };
    let e = peers
        .put_log_events("events", &us, users, line("x"))
        .await
        .unwrap_err();
    assert_eq!(e.code, "ResourceNotFoundException");
    // What the person sees refused is the call AWS makes.
    assert_eq!(told.take(), ["CreateLogStream ResourceNotFoundException"]);
    drop(std::fs::remove_dir_all(&dir));
}
