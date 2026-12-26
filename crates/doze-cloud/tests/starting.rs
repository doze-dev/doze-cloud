//! What a start says, on the real binary: a taken port is refused before anything is made or said about the console, a template's
//! outputs name the address people are told, and `doctor` repeats the flags it was given.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_doze-cloud");

/// Stops the server however the test ends.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(BIN);
    c.arg("aws")
        .args(args)
        .current_dir(dir)
        .env_remove("AWS_ENDPOINT_URL")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null());
    c
}

fn run(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = command(dir, args).output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (
        out.status.code().unwrap_or(-1),
        text(&out.stdout),
        text(&out.stderr),
    )
}

#[test]
fn a_taken_port_is_all_that_is_said_and_nothing_is_made() {
    let dir = tempfile::tempdir().unwrap();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    // The console's port, the one after, is taken too where it can be.
    let beside = port
        .checked_add(1)
        .map(|p| TcpListener::bind(("127.0.0.1", p)));
    let (code, out, err) = run(dir.path(), &["--listen", &format!("127.0.0.1:{port}")]);
    drop(beside);
    assert_eq!(code, 1);
    let said = format!("{out}{err}");
    assert!(
        said.trim_start()
            .starts_with(&format!("doze-cloud cannot listen on 127.0.0.1:{port}")),
        "{said}"
    );
    assert!(!said.contains("console"), "{said}");
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        0,
        "a folder was made"
    );
}

#[test]
fn a_templates_outputs_name_the_address_people_are_told() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("t.yaml"),
        "Resources:\n  Q:\n    Type: AWS::SQS::Queue\n    Properties:\n      QueueName: told\nOutputs:\n  Url:\n    Value: !Ref Q\n",
    )
    .unwrap();
    let args = [
        "--listen",
        "127.0.0.1:0",
        "--no-console",
        "--template",
        "t.yaml",
    ];
    let mut server = Server(
        command(dir.path(), &args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let mut endpoint = String::new();
    for line in BufReader::new(server.0.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        if let Some(e) = line.trim().strip_prefix("endpoint") {
            endpoint = e.trim().to_owned();
        }
        if line.contains("/told") {
            assert!(line.contains(&format!("{endpoint}/")), "{endpoint}: {line}");
            return;
        }
    }
    panic!("the template's output was not printed");
}

#[test]
fn doctor_repeats_the_flags_it_was_given() {
    let dir = tempfile::tempdir().unwrap();
    let port = {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        free.local_addr().unwrap().port()
    };
    let listen = format!("127.0.0.1:{port}");
    let (_, out, _) = run(dir.path(), &["doctor", "--listen", &listen]);
    let fix = out
        .lines()
        .skip_while(|l| !l.contains("no doze-cloud is running"))
        .nth(1)
        .unwrap();
    assert!(
        fix.trim_end().ends_with(&format!("aws --listen {listen}")),
        "{out}"
    );
}
