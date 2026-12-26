//! Every address under `/_doze/`, and who may use it when the server verifies signatures: only those in `OPEN` answer without the
//! secret key. The list is held against the source, so an address added there without a line here fails, and an address no service
//! has thought about is refused by the gateway itself.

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

const BIN: &str = env!("CARGO_BIN_EXE_doze-cloud");
const KEY: &str = "s3cret";

/// Answered to anybody: they show and change nothing of the person's.
const OPEN: &[(&str, &str)] = &[
    ("GET", "/_doze/health"),
    (
        "GET",
        "/_doze/sts/issuer/abc/.well-known/openid-configuration",
    ),
    ("GET", "/_doze/sts/issuer/abc/.well-known/jwks.json"),
];

/// Everything else shows data or changes something, and asks for the key.
const KEYED: &[(&str, &str)] = &[
    ("GET", "/_doze/data"),
    ("GET", "/_doze/data?service=s3"),
    ("POST", "/_doze/data/empty"),
    ("POST", "/_doze/data/reset"),
    ("POST", "/_doze/data/compact"),
    ("GET", "/_doze/iam/DozeAccessLog"),
    ("GET", "/_doze/iam/DozeAccessLog?Reset=true"),
    ("GET", "/_doze/iam/DozeGeneratePolicy"),
    ("GET", "/_doze/iam/DozePrincipals"),
    ("GET", "/_doze/iam/DozeDelegationRequest"),
    ("POST", "/_doze/scheduler/us-east-1/default/nightly/fire"),
    ("GET", "/_doze/ses/messages"),
    ("DELETE", "/_doze/ses/messages"),
    ("GET", "/_doze/ses/recipients"),
    ("GET", "/_doze/ses/settings"),
    ("GET", "/_doze/ses/unsubscribe?list=l&address=a@b.example"),
    ("GET", "/_doze/ses/messages/abc"),
    ("GET", "/_doze/ses/messages/abc/raw"),
    ("GET", "/_doze/ses/messages/abc/attachments/1"),
    ("POST", "/_doze/ses/messages/abc/bounce"),
    ("POST", "/_doze/ses/messages/abc/complaint"),
    ("GET", "/_doze/sns/DozeSmsSandbox?Region=us-east-1"),
    ("GET", "/_doze/sqs/us-east-1/q/peek"),
];

struct Server {
    child: Child,
    host: String,
    _dir: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

fn start() -> Server {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(BIN)
        .args(["aws", "--listen", "127.0.0.1:0", "--auth", "verify"])
        .args(["--access-key", "shop", "--secret-key", KEY])
        .current_dir(dir.path())
        .env("NO_COLOR", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let host = lines
        .by_ref()
        .map(Result::unwrap)
        .find_map(|l| Some(l.trim().strip_prefix("endpoint")?.trim().to_owned()))
        .expect("an endpoint in the ready block");
    std::thread::spawn(move || lines.for_each(drop));
    Server {
        child,
        host: host.trim_start_matches("http://").to_owned(),
        _dir: dir,
    }
}

/// The status of the answer.
fn status(s: &Server, (method, path): (&str, &str), key: Option<&str>) -> u16 {
    let mut c = TcpStream::connect(&s.host).unwrap();
    let key = key.map_or_else(String::new, |k| format!("X-Doze-Key: {k}\r\n"));
    write!(
        c,
        "{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\n{key}Content-Length: 2\r\nConnection: close\r\n\r\n{{}}",
        s.host
    )
    .unwrap();
    let mut answer = String::new();
    c.read_to_string(&mut answer).unwrap();
    answer.split(' ').nth(1).unwrap().parse().unwrap()
}

#[test]
fn only_the_open_ones_answer_without_the_key() {
    let s = start();
    for &at in KEYED {
        assert_eq!(status(&s, at, None), 403, "{at:?} without the key");
        assert_eq!(
            status(&s, at, Some("wrong")),
            403,
            "{at:?} with another key"
        );
        // The reset would take the server's own data away from the calls after it.
        if at.1 != "/_doze/data/reset" {
            assert_ne!(status(&s, at, Some(KEY)), 403, "{at:?} with the key");
        }
    }
    for &at in OPEN {
        assert_ne!(status(&s, at, None), 403, "{at:?} is open");
    }
    // A name nobody has listed, under each service that answers here.
    for path in ["iam/New", "scheduler/new", "ses/new", "sqs/new", "data/new"] {
        let path = format!("/_doze/{path}");
        assert_eq!(status(&s, ("GET", &path), None), 403, "{path}");
    }
}

/// Every `/_doze/...` the crates' code (not its tests) writes as a string is under an address listed here.
#[test]
fn every_address_in_the_source_is_listed() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let listed = |found: &str| {
        OPEN.iter()
            .chain(KEYED)
            .any(|(_, path)| path.starts_with(found))
    };
    let mut seen = 0;
    let mut folders = vec![crates.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if !["tests", "web-dist", "fuzz", "target"].contains(&name.as_str()) {
                    folders.push(path);
                }
                continue;
            }
            if !name.ends_with(".rs") || name.contains("tests") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for part in text.split("\"/_doze/").skip(1) {
                let end = part.find(['"', '{', '?']).unwrap();
                let found = format!("/_doze/{}", &part[..end]);
                assert!(
                    listed(&found),
                    "{} has {found}, which is in neither list of this test",
                    path.display()
                );
                seen += 1;
            }
        }
    }
    assert!(seen > 10, "the source was read: {seen}");
}
