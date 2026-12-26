//! What the last release, whose program was `doze-aws`, leaves in a folder is used by this one where it is: its data, its settings
//! file, and a variable of its name, each with one line that says the new name.
//!
//! `data_0_3_15/` is a part of the `doze-aws-data` that doze-cloud 0.3.15 made (the published module, run by hand): the bucket
//! `photos` with the object `note.txt`, and the SecureString `/kept`, which its KMS sealed; both say `kept from 0.3.15`.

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
const KEPT: &str = "kept from 0.3.15";

/// A `doze-cloud aws` in `dir`, killed when dropped.
struct Server {
    child: Child,
    host: String,
    block: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

fn start(dir: &Path) -> Server {
    let said = std::fs::File::create(dir.join("stderr")).unwrap();
    let mut child = Command::new(BIN)
        .arg("aws")
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env("DOZE_AWS_ACCOUNT", "000000000000")
        .stdout(Stdio::piped())
        .stderr(said)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut block = String::new();
    for line in lines.by_ref() {
        let line = line.unwrap();
        block.push_str(&line);
        block.push('\n');
        if line.contains("when something looks wrong") {
            break;
        }
    }
    std::thread::spawn(move || lines.for_each(drop));
    let host = block
        .lines()
        .find_map(|l| l.trim().strip_prefix("endpoint"))
        .unwrap_or_else(|| panic!("no endpoint in {block}"))
        .trim()
        .trim_start_matches("http://")
        .to_owned();
    Server { child, host, block }
}

fn exchange(host: &str, head: &str, body: &str) -> String {
    let mut s = TcpStream::connect(host).unwrap();
    write!(
        s,
        "{head}\r\nHost: {host}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    out
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let into = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &into);
        } else {
            std::fs::write(&into, std::fs::read(entry.path()).unwrap()).unwrap();
        }
    }
}

#[test]
fn the_data_settings_and_variables_of_the_last_release_are_used_and_their_new_names_said() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("doze-aws-data");
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data_0_3_15");
    copy(Path::new(fixture), &data);
    std::fs::write(
        dir.path().join("doze-aws.toml"),
        "listen = \"127.0.0.1:0\"\nconsole = \"off\"\n",
    )
    .unwrap();

    let server = start(dir.path());
    assert!(server.block.contains("./doze-aws-data"), "{}", server.block);
    let object = exchange(&server.host, "GET /photos/note.txt HTTP/1.1", "");
    assert!(object.ends_with(KEPT), "{object}");
    let parameter = exchange(
        &server.host,
        "POST / HTTP/1.1\r\nX-Amz-Target: AmazonSSM.GetParameter\r\nContent-Type: application/x-amz-json-1.1\r\n\
         X-Amz-Date: 20261226T000000Z\r\nAuthorization: AWS4-HMAC-SHA256 Credential=test/20261226/us-east-1/ssm/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=00",
        "{\"Name\":\"/kept\",\"WithDecryption\":true}",
    );
    assert!(parameter.contains(KEPT), "{parameter}");

    let said = std::fs::read_to_string(dir.path().join("stderr")).unwrap();
    for (before, now) in [
        ("DOZE_AWS_ACCOUNT", "DOZE_CLOUD_AWS_ACCOUNT"),
        ("./doze-aws.toml", "doze-cloud-aws.toml"),
        ("./doze-aws-data", "doze-cloud-aws-data"),
    ] {
        let lines: Vec<&str> = said.lines().filter(|l| l.contains(before)).collect();
        assert_eq!(lines.len(), 1, "one line about {before} in\n{said}");
        assert!(lines[0].contains(now), "{}", lines[0]);
    }
    drop(server);
    assert!(data.join("s3/s3.redb").is_file(), "the data stays there");
    assert!(!dir.path().join("doze-cloud-aws-data").exists());
}
