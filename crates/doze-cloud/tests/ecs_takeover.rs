//! Capacity providers and task sets made on doze-cloud 0.3.13, which kept them in the gateway's held book, on the real binary of
//! this build, which keeps them in ECS.
//!
//! `held_0_3_13/held.redb` was written by 0.3.13's held path (doze-cloud built from `adea683c`, `--account 111122223333`), by these
//! calls, in us-east-1 unless it says otherwise:
//!
//! - `CreateCapacityProvider` `kept`, tagged `team=core`
//! - `CreateCapacityProvider` `retagged`, tagged `a=1`; `TagResource` on it with `b=2`; `UpdateCapacityProvider` on it
//! - `CreateCapacityProvider` `gone`; `DeleteCapacityProvider` `gone`
//! - `CreateCapacityProvider` `abroad`, in eu-west-1
//! - `CreateTaskSet` on service `ext` of cluster `old`, task definition `web:1`: `blue` (40 percent, tagged `colour=blue`), `green`

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::too_many_lines
)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_doze-cloud");
const HELD: &[u8] = include_bytes!("held_0_3_13/held.redb");

const HOME: &str = "us-east-1";
const BLUE: &str = "fceb6c3af7de69cc9";
const BLUE_ARN: &str =
    "arn:aws:ecs:us-east-1:111122223333:task-set/6b61a0b6-470b-402b-af79-f6ef9a44bae8";
const GREEN: &str = "864c4ded2e71654a2";
const GREEN_ARN: &str =
    "arn:aws:ecs:us-east-1:111122223333:task-set/e3e4c7c5-9fa4-4468-a5ee-6173a08cce23";

/// The server on `dir/data`, killed when dropped (what it answered is already on disk).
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

impl Server {
    fn start(dir: &Path) -> Self {
        std::fs::write(
            dir.join("doze-cloud-aws.toml"),
            "listen = \"127.0.0.1:0\"\ndata-dir = \"data\"\naccount = \"111122223333\"\n",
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
        Self {
            child,
            host: host.expect("an endpoint in the ready block"),
        }
    }

    /// An ECS call in `region`, under `--auth trust`: the answer's body.
    fn ask(&self, region: &str, op: &str, body: &Value) -> Value {
        let body = body.to_string();
        let mut s = TcpStream::connect(&self.host).unwrap();
        write!(
            s,
            "POST / HTTP/1.1\r\nX-Amz-Target: AmazonEC2ContainerServiceV20141113.{op}\r\n\
             Content-Type: application/x-amz-json-1.1\r\nX-Amz-Date: 20261217T000000Z\r\n\
             Authorization: AWS4-HMAC-SHA256 Credential=test/20261217/{region}/ecs/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=00\r\n\
             Host: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.host,
            body.len()
        )
        .unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        serde_json::from_slice(&raw[split + 4..]).unwrap_or(Value::Null)
    }

    fn ok(&self, op: &str, body: &Value) -> Value {
        let out = self.ask(HOME, op, body);
        assert!(out.get("__type").is_none(), "{op}: {out}");
        out
    }

    /// The names `DescribeCapacityProviders` lists in `region`.
    fn providers(&self, region: &str) -> Vec<String> {
        let out = self.ask(region, "DescribeCapacityProviders", &json!({}));
        names(&out["capacityProviders"], "name")
    }

    /// The external ids of the task sets `DescribeServices` shows on `ext`.
    fn task_sets(&self) -> Vec<String> {
        let out = self.ok(
            "DescribeServices",
            &json!({"cluster": "old", "services": ["ext"]}),
        );
        names(&out["services"][0]["taskSets"], "externalId")
    }

    fn tags(&self, arn: &str) -> Value {
        self.ok("ListTagsForResource", &json!({"resourceArn": arn}))["tags"].clone()
    }
}

fn names(list: &Value, member: &str) -> Vec<String> {
    let mut all: Vec<String> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| Some(v[member].as_str()?.to_owned()))
        .collect();
    all.sort();
    all
}

fn provider_arn(name: &str) -> String {
    format!("arn:aws:ecs:{HOME}:111122223333:capacity-provider/{name}")
}

fn put_held(dir: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(dir.join("data/held")).unwrap();
    std::fs::write(dir.join("data/held/held.redb"), bytes).unwrap();
}

/// A data directory as an upgrade finds it: the cluster and its externally controlled service in ECS, the rest held.
fn upgraded(dir: &Path) -> Server {
    let s = Server::start(dir);
    s.ok("CreateCluster", &json!({"clusterName": "old"}));
    s.ok(
        "RegisterTaskDefinition",
        &json!({"family": "web", "containerDefinitions": [{"name": "web", "image": "nginx", "memory": 128}]}),
    );
    s.ok(
        "CreateService",
        &json!({"cluster": "old", "serviceName": "ext", "taskDefinition": "web:1", "desiredCount": 0,
                "deploymentController": {"type": "EXTERNAL"}}),
    );
    drop(s);
    put_held(dir, HELD);
    Server::start(dir)
}

fn all_there(s: &Server) {
    assert_eq!(
        s.providers(HOME),
        ["FARGATE", "FARGATE_SPOT", "kept", "retagged"]
    );
    assert_eq!(
        s.providers("eu-west-1"),
        ["FARGATE", "FARGATE_SPOT", "abroad"]
    );
    assert_eq!(s.task_sets(), ["blue", "green"]);
}

#[test]
fn what_0_3_13_held_is_described_listed_used_and_deleted_for_good() {
    let dir = tempfile::tempdir().unwrap();
    let s = upgraded(dir.path());
    all_there(&s);

    let out = s.ok(
        "DescribeCapacityProviders",
        &json!({"capacityProviders": ["kept", provider_arn("retagged"), "gone"], "include": ["TAGS"]}),
    );
    let kept = &out["capacityProviders"][0];
    assert_eq!(kept["capacityProviderArn"], provider_arn("kept"));
    assert_eq!(
        kept["autoScalingGroupProvider"]["autoScalingGroupArn"],
        "arn:aws:autoscaling:us-east-1:111122223333:autoScalingGroup:0f0f:autoScalingGroupName/kept"
    );
    assert_eq!(kept["tags"], json!([{"key": "team", "value": "core"}]));
    assert_eq!(
        out["capacityProviders"][1]["tags"],
        json!([{"key": "a", "value": "1"}, {"key": "b", "value": "2"}])
    );
    assert_eq!(out["failures"][0]["arn"], "gone");

    let out = s.ok(
        "DescribeTaskSets",
        &json!({"cluster": "old", "service": "ext", "taskSets": [BLUE, GREEN_ARN], "include": ["TAGS"]}),
    );
    let (blue, green) = (&out["taskSets"][0], &out["taskSets"][1]);
    assert_eq!(
        (&blue["id"], &blue["taskSetArn"]),
        (&json!(BLUE), &json!(BLUE_ARN))
    );
    assert_eq!(blue["scale"], json!({"value": 40.0, "unit": "PERCENT"}));
    assert_eq!(blue["tags"], json!([{"key": "colour", "value": "blue"}]));
    assert!(
        blue["taskDefinition"]
            .as_str()
            .unwrap()
            .ends_with("task-definition/web:1")
    );
    assert_eq!(
        (&green["id"], &green["externalId"]),
        (&json!(GREEN), &json!("green"))
    );
    assert_eq!(
        s.tags(BLUE_ARN),
        json!([{"key": "colour", "value": "blue"}])
    );

    // They have left the held book, so a start that finds nothing there changes nothing.
    drop(s);
    let s = Server::start(dir.path());
    all_there(&s);
    // A stop after ECS had them and before they left the book: the next start takes them again, to no effect.
    drop(s);
    put_held(dir.path(), HELD);
    let s = Server::start(dir.path());
    all_there(&s);

    let out = s.ok(
        "PutClusterCapacityProviders",
        &json!({"cluster": "old", "capacityProviders": ["kept", "retagged"], "defaultCapacityProviderStrategy": []}),
    );
    assert_eq!(
        out["cluster"]["capacityProviders"],
        json!(["kept", "retagged"])
    );
    let out = s.ask(
        HOME,
        "PutClusterCapacityProviders",
        &json!({"cluster": "old", "capacityProviders": ["gone"], "defaultCapacityProviderStrategy": []}),
    );
    assert!(
        out["__type"].as_str().unwrap().contains("InvalidParameter"),
        "{out}"
    );
    s.ok(
        "PutClusterCapacityProviders",
        &json!({"cluster": "old", "capacityProviders": ["retagged"], "defaultCapacityProviderStrategy": []}),
    );

    let out = s.ok(
        "DeleteCapacityProvider",
        &json!({"capacityProvider": "kept"}),
    );
    assert_eq!(out["capacityProvider"]["name"], "kept");
    let out = s.ok(
        "DeleteTaskSet",
        &json!({"cluster": "old", "service": "ext", "taskSet": GREEN_ARN}),
    );
    assert_eq!(out["taskSet"]["id"], GREEN);

    drop(s);
    let s = Server::start(dir.path());
    assert_eq!(s.providers(HOME), ["FARGATE", "FARGATE_SPOT", "retagged"]);
    assert_eq!(s.task_sets(), ["blue"]);
}

#[test]
fn a_held_book_that_cannot_be_read_does_not_stop_ecs() {
    let dir = tempfile::tempdir().unwrap();
    put_held(dir.path(), b"not a database");
    let s = Server::start(dir.path());
    s.ok("CreateCluster", &json!({"clusterName": "old"}));
    assert_eq!(s.providers(HOME), ["FARGATE", "FARGATE_SPOT"]);
}
