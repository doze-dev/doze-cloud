//! Operations that are built but only keep part of what they are given say so, on the real binary: the answer is marked as a held
//! operation's is (`X-Doze-Held: stored, not active`), and the log says it once.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_doze-cloud");

/// The answer to a call of `service`, headers and all; it was a success.
fn call(host: &str, service: &str, line: &str, target: &str, body: &str) -> String {
    let mut s = TcpStream::connect(host).unwrap();
    write!(
        s,
        "{line} HTTP/1.1\r\nHost: {host}\r\nX-Amz-Date: 20260101T000000Z\r\nAuthorization: AWS4-HMAC-SHA256 Credential=test/20260101/us-east-1/{service}/aws4_request, SignedHeaders=host;x-amz-date, Signature=00\r\n{target}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    assert!(out.starts_with("HTTP/1.1 200"), "{line}: {out}");
    out
}

fn marked(answer: &str) -> bool {
    answer.contains("x-doze-held: stored, not active")
}

fn s3(host: &str) {
    let versioned = "<VersioningConfiguration><Status>Enabled</Status></VersioningConfiguration>";
    for bucket in ["from-here", "to-here"] {
        call(host, "s3", &format!("PUT /{bucket}"), "", "");
        let put = call(
            host,
            "s3",
            &format!("PUT /{bucket}?versioning"),
            "",
            versioned,
        );
        assert!(!marked(&put), "{put}");
    }
    let rules = "<ReplicationConfiguration><Role>arn:aws:iam::000000000000:role/r</Role><Rule><ID>all</ID><Status>Enabled</Status><Prefix></Prefix><Destination><Bucket>arn:aws:s3:::to-here</Bucket></Destination></Rule></ReplicationConfiguration>";
    for _ in 0..2 {
        let put = call(host, "s3", "PUT /from-here?replication", "", rules);
        assert!(marked(&put), "{put}");
    }
    assert!(marked(&call(
        host,
        "s3",
        "GET /from-here?replication",
        "",
        ""
    )));
}

fn events(host: &str) {
    let events = |op: &str, body: &str| {
        let target =
            format!("X-Amz-Target: AWSEvents.{op}\r\nContent-Type: application/x-amz-json-1.1\r\n");
        call(host, "events", "POST /", &target, body)
    };
    events(
        "PutRule",
        r#"{"Name":"r","EventPattern":"{\"source\":[\"x\"]}"}"#,
    );
    for (arn, kept) in [
        ("sqs:us-east-1:000000000000:q", false),
        ("ecs:us-east-1:000000000000:cluster/c", true),
    ] {
        let body = format!(r#"{{"Rule":"r","Targets":[{{"Id":"t","Arn":"arn:aws:{arn}"}}]}}"#);
        assert_eq!(marked(&events("PutTargets", &body)), kept, "{arn}");
    }
}

fn schedules(host: &str) {
    for (name, arn, kept) in [
        ("q", "arn:aws:sqs:us-east-1:000000000000:q", false),
        ("t", "arn:aws:ecs:us-east-1:000000000000:cluster/c", true),
        ("u", "arn:aws:scheduler:::aws-sdk:ecs:runTask", true),
    ] {
        let body = format!(
            r#"{{"ScheduleExpression":"rate(1 hour)","FlexibleTimeWindow":{{"Mode":"OFF"}},"Target":{{"Arn":"{arn}","RoleArn":"arn:aws:iam::000000000000:role/r","Input":"{{}}"}}}}"#
        );
        let json = "Content-Type: application/json\r\n";
        let made = call(
            host,
            "scheduler",
            &format!("POST /schedules/{name}"),
            json,
            &body,
        );
        assert_eq!(marked(&made), kept, "{arn}");
    }
}

#[test]
fn what_is_only_kept_is_marked_and_logged_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Command::new(BIN)
        .args(["aws", "--listen", "127.0.0.1:0", "--no-console"])
        .current_dir(dir.path())
        .env("NO_COLOR", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(server.stdout.take().unwrap()).lines();
    let host = lines
        .by_ref()
        .map(Result::unwrap)
        .find_map(|l| {
            let at = l.trim().strip_prefix("endpoint")?.trim().to_owned();
            Some(at.trim_start_matches("http://").to_owned())
        })
        .unwrap();
    let rest =
        std::thread::spawn(move || lines.map_while(Result::ok).collect::<Vec<_>>().join("\n"));
    let checks = std::panic::catch_unwind(|| {
        s3(&host);
        events(&host);
        schedules(&host);
    });
    server.kill().unwrap();
    let mut log = String::new();
    server
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut log)
        .unwrap();
    server.wait().unwrap();
    log.push_str(&rest.join().unwrap());
    checks.unwrap();
    for said in [
        "S3 PutBucketReplication is accepted and stored, not active: no object is copied to another bucket",
        "EventBridge PutTargets is accepted and stored, not active: no event is delivered to a target on ecs",
        "Scheduler CreateSchedule is accepted and stored, not active: a schedule on ecs invokes nothing",
    ] {
        assert_eq!(log.matches(said).count(), 1, "{said}\n{log}");
    }
}
