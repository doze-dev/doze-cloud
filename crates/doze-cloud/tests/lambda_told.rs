//! Lambda is told the gateway's address when the server listens, also when it is not among `--services` and is reached only over
//! the bus: a function SNS invokes is given the advertised address, not one learnt from whoever called.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::cast_possible_truncation
)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_doze-cloud");
const ADVERTISED: &str = "http://127.0.0.1:4599";

/// The server, stopped when dropped.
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

/// A port free now, for the server to listen on (the ready block names the advertised address, not this one).
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn start(dir: &Path, services: &str) -> Server {
    let port = free_port();
    std::fs::write(
        dir.join("doze-cloud-aws.toml"),
        format!(
            "listen = \"127.0.0.1:{port}\"\ndata-dir = \"data\"\nadvertise = \"{ADVERTISED}\"\nservices = [{services}]\nlambda-quiet = true\n"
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
    for line in lines.by_ref() {
        if line.unwrap().contains("when something looks wrong") {
            break;
        }
    }
    std::thread::spawn(move || lines.for_each(drop));
    Server {
        child,
        host: format!("127.0.0.1:{port}"),
    }
}

/// One signed request (`--auth trust`), on its own connection; the status and body.
fn call(host: &str, service: &str, head: &str, body: &[u8]) -> (u16, String) {
    let mut s = TcpStream::connect(host).unwrap();
    write!(
        s,
        "{head}Host: {host}\r\nX-Amz-Date: 20261212T000000Z\r\nAuthorization: AWS4-HMAC-SHA256 \
         Credential=test/20261212/us-east-1/{service}/aws4_request, SignedHeaders=host;x-amz-date, Signature=00\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .unwrap();
    s.write_all(body).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text[9..12].parse().unwrap();
    let body = text
        .split_once("\r\n\r\n")
        .map_or("", |(_, b)| b)
        .to_owned();
    (status, body)
}

fn sns(host: &str, form: &str) -> String {
    let (status, body) = call(
        host,
        "sns",
        "POST / HTTP/1.1\r\nContent-Type: application/x-www-form-urlencoded\r\n",
        form.as_bytes(),
    );
    assert_eq!(status, 200, "{body}");
    body
}

/// A `provided` function that writes the `AWS_ENDPOINT_URL` it was given to `out`, then answers.
fn bootstrap(out: &Path) -> Vec<u8> {
    format!(
        "#!/bin/sh\nwhile true; do\n  H=$(mktemp)\n  curl -sS -D \"$H\" \"http://$AWS_LAMBDA_RUNTIME_API/2018-06-01/runtime/invocation/next\" >/dev/null\n  \
         ID=$(grep -i '^Lambda-Runtime-Aws-Request-Id' \"$H\" | cut -d: -f2 | tr -d ' \\r\\n')\n  rm -f \"$H\"\n  \
         printf '%s' \"$AWS_ENDPOINT_URL\" > {}\n  \
         curl -sS -X POST \"http://$AWS_LAMBDA_RUNTIME_API/2018-06-01/runtime/invocation/$ID/response\" -d '{{}}'\ndone\n",
        out.display()
    )
    .into_bytes()
}

/// A stored zip of one executable `bootstrap`.
fn zip(data: &[u8]) -> Vec<u8> {
    let name = "bootstrap";
    let crc = crc32fast::hash(data);
    let (n, len) = (name.len() as u16, data.len() as u32);
    let mut out = Vec::new();
    out.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
    out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    for v in [crc, len, len] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(data);
    let central_at = out.len() as u32;
    let mut central = Vec::new();
    central.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
    central.extend_from_slice(&[20, 3, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    for v in [crc, len, len] {
        central.extend_from_slice(&v.to_le_bytes());
    }
    central.extend_from_slice(&n.to_le_bytes());
    central.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
    central.extend_from_slice(&(0o100_755_u32 << 16).to_le_bytes());
    central.extend_from_slice(&0_u32.to_le_bytes());
    central.extend_from_slice(name.as_bytes());
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0]);
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&central_at.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out
}

fn have(program: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {program}")])
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn a_function_reached_over_the_bus_is_given_the_advertised_address_when_lambda_is_not_served() {
    if !have("curl") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("endpoint.txt");
    // First, with every service: the function, a topic, and the function subscribed to it.
    let s = start(dir.path(), "\"lambda\", \"sns\"");
    let code = aws_core::base64::encode(&zip(&bootstrap(&out)));
    let made = call(
        &s.host,
        "lambda",
        "POST /2015-03-31/functions HTTP/1.1\r\nContent-Type: application/json\r\n",
        format!(
            r#"{{"FunctionName":"told","Runtime":"provided.al2023","Handler":"x","Role":"arn:aws:iam::000000000000:role/r","Timeout":10,"Code":{{"ZipFile":"{code}"}}}}"#
        )
        .as_bytes(),
    );
    assert_eq!(made.0, 201, "{}", made.1);
    sns(&s.host, "Action=CreateTopic&Name=t&Version=2010-03-31");
    let topic = "arn:aws:sns:us-east-1:000000000000:t";
    let function = "arn:aws:lambda:us-east-1:000000000000:function:told";
    sns(
        &s.host,
        &format!(
            "Action=Subscribe&TopicArn={topic}&Protocol=lambda&Endpoint={function}&Version=2010-03-31"
        ),
    );
    drop(s);
    // Then with SNS alone: Lambda is not served, and SNS invokes the function over the bus.
    let s = start(dir.path(), "\"sns\"");
    sns(
        &s.host,
        &format!("Action=Publish&TopicArn={topic}&Message=hi&Version=2010-03-31"),
    );
    let end = Instant::now() + Duration::from_secs(30);
    while !out.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    let given = std::fs::read_to_string(&out).expect("the function ran");
    assert_eq!(given, ADVERTISED);
}
