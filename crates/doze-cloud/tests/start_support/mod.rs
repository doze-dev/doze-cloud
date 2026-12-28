//! A `doze-cloud aws` a test starts on its own data folder (`data` in the test's), with what it said on stderr in `stderr`.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_doze-cloud");

/// Killed when dropped.
pub(crate) struct Server {
    child: Child,
    host: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

fn command(dir: &Path, more: &[&str]) -> Command {
    let mut c = Command::new(BIN);
    c.arg("aws")
        .args(["--listen", "127.0.0.1:0", "--console", "off"])
        .args(more)
        .current_dir(dir)
        .env("NO_COLOR", "1");
    if !more.contains(&"--data-dir") {
        c.args(["--data-dir", "data"]);
    }
    c
}

/// A start that is expected to end by itself.
pub(crate) fn refused(dir: &Path, more: &[&str]) -> Output {
    command(dir, more).output().unwrap()
}

pub(crate) fn start(dir: &Path, more: &[&str]) -> Server {
    let mut child = command(dir, more)
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(dir.join("stderr")).unwrap())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let host = lines
        .by_ref()
        .map_while(Result::ok)
        .find_map(|l| Some(l.trim().strip_prefix("endpoint")?.trim().to_owned()))
        .expect("the server says its endpoint");
    std::thread::spawn(move || lines.for_each(drop));
    Server {
        child,
        host: host.trim_start_matches("http://").to_owned(),
    }
}

impl Server {
    /// Stops it as a person does, and waits for its end.
    #[cfg(unix)]
    pub(crate) fn stop(mut self) {
        let asked = Command::new("kill")
            .arg(self.child.id().to_string())
            .status()
            .unwrap();
        assert!(asked.success());
        let ended = self.child.wait().unwrap();
        assert!(ended.success(), "it ended by itself: {ended}");
    }

    /// A JSON call of `service`, signed for `region` with the test keys; the whole answer.
    pub(crate) fn call(&self, (service, region): (&str, &str), target: &str, body: &str) -> String {
        let kind = format!("X-Amz-Target: {target}\r\nContent-Type: application/x-amz-json-1.0");
        self.exchange((service, region), ("POST /", &kind), body)
    }

    /// A call of a form service.
    pub(crate) fn form(&self, place: (&str, &str), body: &str) -> String {
        let kind = "Content-Type: application/x-www-form-urlencoded";
        self.exchange(place, ("POST /", kind), body)
    }

    pub(crate) fn get(&self, place: (&str, &str), path: &str) -> String {
        self.exchange(place, (&format!("GET {path}"), "Accept: */*"), "")
    }

    /// The names of the services it runs.
    pub(crate) fn services(&self) -> Vec<String> {
        let said = self.get(("s3", "us-east-1"), "/_doze/health");
        let json: serde_json::Value =
            serde_json::from_str(said.split_once("\r\n\r\n").unwrap().1).unwrap();
        let names = json["services"].as_array().unwrap();
        names
            .iter()
            .map(|n| n.as_str().unwrap().to_owned())
            .collect()
    }

    pub(crate) fn exchange(
        &self,
        (service, region): (&str, &str),
        (line, kind): (&str, &str),
        body: &str,
    ) -> String {
        let mut s = TcpStream::connect(&self.host).unwrap();
        write!(
            s,
            "{line} HTTP/1.1\r\nHost: {}\r\n{kind}\r\n\
             X-Amz-Date: 20261226T000000Z\r\nAuthorization: AWS4-HMAC-SHA256 Credential=test/20261226/{region}/{service}/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=00\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.host,
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    pub(crate) fn dynamodb(&self, op: &str, body: &str) -> String {
        self.call(
            ("dynamodb", "us-east-1"),
            &format!("DynamoDB_20120810.{op}"),
            body,
        )
    }
}
