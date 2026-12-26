//! One container engine handle for the server, on the real binary against the fake engine: what ECS's tasks found is the engine
//! Lambda's console view shows, a crash after an engine switch leaves nothing on either engine once the server starts again, and
//! a server that is stopped leaves nothing at all (its data directory may be gone by the next start), without waking an engine.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use aws_containers::fake::{FakeEngine, FakeImage};
use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_doze-cloud");
const TARGET: &str = "AmazonEC2ContainerServiceV20141113";

/// The server, killed (as a crash) when dropped.
struct Server {
    child: Child,
    host: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

/// doze-cloud on `dir/data`, with its engine at `socket`.
fn start(dir: &Path, socket: &Path) -> Server {
    std::fs::write(
        dir.join("doze-cloud-aws.toml"),
        format!(
            "listen = \"127.0.0.1:0\"\ndata-dir = \"data\"\ncontainers-socket = \"{}\"\n",
            socket.display()
        ),
    )
    .unwrap();
    let mut child = Command::new(BIN)
        .arg("aws")
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut host = None;
    for line in lines.by_ref() {
        let line = line.unwrap();
        if let Some(e) = line.trim().strip_prefix("endpoint") {
            host = Some(e.trim().trim_start_matches("http://").to_owned());
        }
        if line.contains("when something looks wrong") {
            break;
        }
    }
    std::thread::spawn(move || lines.for_each(drop));
    Server {
        child,
        host: host.expect("an endpoint in the ready block"),
    }
}

impl Server {
    /// Stops it as a supervisor does, and waits until it has ended.
    fn stop(mut self) {
        let pid = self.child.id().to_string();
        assert!(Command::new("kill").arg(&pid).status().unwrap().success());
        assert!(self.child.wait().unwrap().success());
    }
}

/// One request on its own connection; the body of the answer (not chunked: these answers are small).
fn send(host: &str, head: &str, body: &[u8]) -> Value {
    let mut s = TcpStream::connect(host).unwrap();
    write!(
        s,
        "{head}Host: {host}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .unwrap();
    s.write_all(body).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    serde_json::from_slice(&raw[split + 4..]).unwrap_or(Value::Null)
}

/// A signed ECS call under `--auth trust`.
fn ecs(host: &str, op: &str, body: &Value) -> Value {
    let head = format!(
        "POST / HTTP/1.1\r\nX-Amz-Target: {TARGET}.{op}\r\nContent-Type: application/x-amz-json-1.1\r\n\
         X-Amz-Date: 20261212T000000Z\r\nAuthorization: AWS4-HMAC-SHA256 Credential=test/20261212/us-east-1/ecs/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=00\r\n"
    );
    send(host, &head, body.to_string().as_bytes())
}

fn sleeper() -> FakeImage {
    FakeImage {
        arch: if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "amd64"
        }
        .into(),
        entrypoint: vec!["/bin/sh".into(), "-c".into(), "sleep 60".into()],
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("{what}: not within 20 seconds");
}

/// The fake engine in `dir`.
fn engine(dir: &Path) -> FakeEngine {
    std::fs::create_dir_all(dir).unwrap();
    let fake = FakeEngine::start(dir).unwrap();
    fake.add_image("job:1", sleeper());
    fake
}

/// Runs a task of `job:1` and waits for it to run.
fn run_task(s: &Server) {
    ecs(&s.host, "CreateCluster", &json!({}));
    ecs(
        &s.host,
        "RegisterTaskDefinition",
        &json!({"family": "job", "containerDefinitions": [{"name": "job", "image": "job:1", "memory": 64}]}),
    );
    let ran = ecs(&s.host, "RunTask", &json!({"taskDefinition": "job"}));
    let arn = ran["tasks"][0]["taskArn"]
        .as_str()
        .expect("a task")
        .to_owned();
    until("the task runs", || {
        ecs(&s.host, "DescribeTasks", &json!({"tasks": [arn]}))["tasks"][0]["lastStatus"]
            == "RUNNING"
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_engine_an_ecs_task_found_is_the_one_lambda_shows() {
    let dir = tempfile::tempdir().unwrap();
    let fake = engine(&dir.path().join("engine"));
    let s = start(dir.path(), fake.socket());
    run_task(&s);
    let shown = send(&s.host, "GET /_aws/lambda/containers HTTP/1.1\r\n", b"");
    assert_eq!(shown["engine"], "Docker Engine", "{shown}");
    assert_eq!(shown["socket"], fake.socket().display().to_string());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_after_an_engine_switch_leaves_nothing_on_either_engine() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (engine(&dir.path().join("a")), engine(&dir.path().join("b")));
    // A task on engine A, and a crash.
    let s = start(dir.path(), a.socket());
    run_task(&s);
    drop(s);
    assert_eq!(a.running().len(), 1);
    // The next run is pointed at engine B: what was left on A goes; a task runs on B, and a crash again.
    let s = start(dir.path(), b.socket());
    until("A's leftover is removed", || {
        a.containers().is_empty() && a.networks().is_empty()
    });
    run_task(&s);
    drop(s);
    assert_eq!(b.running().len(), 1);
    // Started again on B: what the second run left on B goes too.
    let again = start(dir.path(), b.socket());
    until("B's leftover is removed", || {
        b.containers().is_empty() && b.networks().is_empty()
    });
    drop(again);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_stopped_with_a_task_running_leaves_nothing_on_the_engine() {
    let dir = tempfile::tempdir().unwrap();
    let fake = engine(&dir.path().join("engine"));
    let s = start(dir.path(), fake.socket());
    run_task(&s);
    assert_eq!(fake.networks().len(), 1);
    s.stop();
    assert!(fake.containers().is_empty());
    assert!(fake.networks().is_empty(), "{:?}", fake.networks());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_whose_tasks_have_ended_stops_without_a_word_to_the_engine() {
    let dir = tempfile::tempdir().unwrap();
    let fake = engine(&dir.path().join("engine"));
    let s = start(dir.path(), fake.socket());
    run_task(&s);
    let task = ecs(&s.host, "ListTasks", &json!({}))["taskArns"][0].clone();
    ecs(&s.host, "StopTask", &json!({"task": task}));
    // The cluster is still there; its network went with its last task, while the engine was awake.
    until("the idle cluster's network is removed", || {
        fake.networks().is_empty()
    });
    let asked = fake.requests().len();
    ecs(&s.host, "DeleteCluster", &json!({"cluster": "default"}));
    s.stop();
    assert_eq!(
        fake.requests().len(),
        asked,
        "{:?}",
        fake.requests().split_off(asked)
    );
}
