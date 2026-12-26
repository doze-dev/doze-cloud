//! ECR's registry on the real binary, over HTTP as a client speaks it: make a repository with a signed call, log in with the token
//! `GetAuthorizationToken` gives, push a layer larger than the gateway's body limit for API calls (it streams through), a config
//! and a manifest, then pull them back by the path-style address `repositoryUri` names.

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

use sha2::Digest as _;

const BIN: &str = env!("CARGO_BIN_EXE_doze-cloud");
const TARGET: &str = "AmazonEC2ContainerRegistry_V20150921";

fn start(dir: &Path) -> (Child, String) {
    std::fs::write(
        dir.join("doze-cloud-aws.toml"),
        "listen = \"127.0.0.1:0\"\ndata-dir = \"data\"\n",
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
    let mut endpoint = None;
    for line in lines.by_ref() {
        let line = line.unwrap();
        if let Some(e) = line.trim().strip_prefix("endpoint") {
            endpoint = Some(e.trim().trim_start_matches("http://").to_owned());
        }
        if line.contains("when something looks wrong") {
            break;
        }
    }
    std::thread::spawn(move || lines.for_each(drop));
    (child, endpoint.expect("an endpoint in the ready block"))
}

struct Got {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Got {
    fn header(&self, name: &str) -> Option<String> {
        self.head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_owned())
        })
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

/// One request on its own connection; a chunked answer is put together.
fn send(host: &str, head: &str, body: &[u8]) -> Got {
    send_to(host, host, head, body)
}

/// [`send`] to the server at `at`, asking for `host`: what a client does when a resolver points the name there.
fn send_to(at: &str, host: &str, head: &str, body: &[u8]) -> Got {
    let mut s = TcpStream::connect(at).unwrap();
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
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut body = raw[split + 4..].to_vec();
    let status = head[9..12].parse().unwrap();
    let chunked = head
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked");
    if chunked {
        let mut out = Vec::new();
        let mut at = 0;
        loop {
            let end = at + body[at..].windows(2).position(|w| w == b"\r\n").unwrap();
            let size =
                usize::from_str_radix(std::str::from_utf8(&body[at..end]).unwrap().trim(), 16)
                    .unwrap();
            if size == 0 {
                break;
            }
            out.extend_from_slice(&body[end + 2..end + 2 + size]);
            at = end + 2 + size + 2;
        }
        body = out;
    }
    Got { status, head, body }
}

/// A signed ECR call under `--auth trust`.
fn ecr(host: &str, op: &str, body: &serde_json::Value) -> Got {
    ecr_to(host, host, op, body)
}

fn ecr_to(at: &str, host: &str, op: &str, body: &serde_json::Value) -> Got {
    let head = format!(
        "POST / HTTP/1.1\r\nX-Amz-Target: {TARGET}.{op}\r\nContent-Type: application/x-amz-json-1.1\r\n\
         X-Amz-Date: 20261212T000000Z\r\nAuthorization: AWS4-HMAC-SHA256 Credential=test/20261212/us-east-1/ecr/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=00\r\n"
    );
    send_to(at, host, &head, body.to_string().as_bytes())
}

fn digest(bytes: &[u8]) -> String {
    format!(
        "sha256:{}",
        aws_core::hex::encode(&sha2::Sha256::digest(bytes))
    )
}

/// The server, stopped when the test ends, also when an assertion fails.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.0.kill());
        drop(self.0.wait());
    }
}

#[test]
fn a_large_image_is_pushed_and_pulled_through_the_gateway() {
    let dir = tempfile::tempdir().unwrap();
    let (child, host) = start(dir.path());
    let _server = Server(child);

    let made = ecr(
        &host,
        "CreateRepository",
        &serde_json::json!({"repositoryName": "team/app"}),
    );
    assert_eq!(made.status, 200, "{}", String::from_utf8_lossy(&made.body));
    let uri = made.json()["repository"]["repositoryUri"]
        .as_str()
        .unwrap()
        .to_owned();
    // A loopback endpoint is named `localhost`, which a container engine trusts over plain HTTP.
    let port = host.rsplit_once(':').unwrap().1;
    assert_eq!(
        uri,
        format!("localhost:{port}/000000000000/us-east-1/team/app")
    );
    let path = uri
        .trim_start_matches(&format!("localhost:{port}"))
        .to_owned();

    let anonymous = send(&host, "GET /v2/ HTTP/1.1\r\n", b"");
    assert_eq!(anonymous.status, 401);
    assert!(
        anonymous
            .header("www-authenticate")
            .unwrap()
            .starts_with("Basic ")
    );
    let token = ecr(&host, "GetAuthorizationToken", &serde_json::json!({}));
    let token = token.json()["authorizationData"][0]["authorizationToken"]
        .as_str()
        .unwrap()
        .to_owned();
    let auth = format!("Authorization: Basic {token}\r\n");
    assert_eq!(
        send(&host, &format!("GET /v2/ HTTP/1.1\r\n{auth}"), b"").status,
        200
    );

    // 20 MiB: past the 16 MiB a buffered request may hold.
    let layer: Vec<u8> = (0..20 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    let config = br#"{"architecture":"arm64","os":"linux"}"#.to_vec();
    for blob in [&layer, &config] {
        let d = digest(blob);
        let got = send(
            &host,
            &format!("POST /v2{path}/blobs/uploads/?digest={d} HTTP/1.1\r\n{auth}"),
            blob,
        );
        assert_eq!(got.status, 201, "{}", String::from_utf8_lossy(&got.body));
        let location = got.header("location").unwrap();
        assert!(
            location.starts_with(&format!("/v2{path}/blobs/")),
            "{location}"
        );
    }
    let manifest = serde_json::json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": {"mediaType": "application/vnd.oci.image.config.v1+json", "digest": digest(&config), "size": config.len()},
        "layers": [{"mediaType": "application/vnd.oci.image.layer.v1.tar", "digest": digest(&layer), "size": layer.len()}],
    })
    .to_string();
    let head = format!(
        "PUT /v2{path}/manifests/v1 HTTP/1.1\r\n{auth}Content-Type: application/vnd.oci.image.manifest.v1+json\r\n"
    );
    assert_eq!(send(&host, &head, manifest.as_bytes()).status, 201);

    let pulled = send(
        &host,
        &format!("GET /v2{path}/manifests/v1 HTTP/1.1\r\n{auth}"),
        b"",
    );
    assert_eq!(pulled.body, manifest.as_bytes());
    let blob = send(
        &host,
        &format!("GET /v2{path}/blobs/{} HTTP/1.1\r\n{auth}", digest(&layer)),
        b"",
    );
    assert_eq!(blob.status, 200);
    assert_eq!(blob.body.len(), layer.len());
    assert!(blob.body == layer, "the layer comes back as it went");

    let images = ecr(
        &host,
        "DescribeImages",
        &serde_json::json!({"repositoryName": "team/app"}),
    );
    let image = &images.json()["imageDetails"][0];
    assert_eq!(image["imageTags"], serde_json::json!(["v1"]));
    assert_eq!(image["imageSizeInBytes"], layer.len() + config.len());
}

/// A client that believes `proxyEndpoint` and the challenge's realm, as a registry client is told to: with a name for an address
/// (what doze gives an instance) both say `http://`, which is what the port speaks, and the login, a push and a pull go through.
#[test]
fn the_address_a_login_is_given_works_as_it_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let (child, at) = start(dir.path());
    let _server = Server(child);
    let port = at.rsplit_once(':').unwrap().1;
    let named = format!("aws.shop.doze:{port}");

    let token = ecr_to(&at, &named, "GetAuthorizationToken", &serde_json::json!({})).json();
    let data = &token["authorizationData"][0];
    let proxy = data["proxyEndpoint"].as_str().unwrap();
    let registry = format!("000000000000.dkr.ecr.us-east-1.{named}");
    assert_eq!(proxy, format!("http://{registry}"));

    let challenge = send_to(&at, &registry, "GET /v2/ HTTP/1.1\r\n", b"");
    assert_eq!(challenge.status, 401);
    assert_eq!(
        challenge.header("www-authenticate").unwrap(),
        format!("Basic realm=\"{proxy}/\",service=\"ecr.amazonaws.com\"")
    );
    let auth = format!(
        "Authorization: Basic {}\r\n",
        data["authorizationToken"].as_str().unwrap()
    );
    let base = send_to(&at, &registry, &format!("GET /v2/ HTTP/1.1\r\n{auth}"), b"");
    assert_eq!(base.status, 200);

    let made = ecr_to(
        &at,
        &named,
        "CreateRepository",
        &serde_json::json!({"repositoryName": "app"}),
    );
    assert_eq!(
        made.json()["repository"]["repositoryUri"],
        format!("{registry}/app")
    );
    let (blob, d) = (b"a layer", digest(b"a layer"));
    let pushed = send_to(
        &at,
        &registry,
        &format!("POST /v2/app/blobs/uploads/?digest={d} HTTP/1.1\r\n{auth}"),
        blob,
    );
    assert_eq!(pushed.status, 201);
    let pulled = send_to(
        &at,
        &registry,
        &format!("GET /v2/app/blobs/{d} HTTP/1.1\r\n{auth}"),
        b"",
    );
    assert_eq!(pulled.body, blob);

    // An engine that was not told the registry is plain HTTP tries TLS first: it is answered in HTTP, which is what lets it say
    // so ("server gave HTTP response to HTTPS client") and not hang.
    let mut s = TcpStream::connect(&at).unwrap();
    s.write_all(&[0x16, 0x03, 0x01, 0x00, 0x05, 0x01, 0x00, 0x00, 0x01, 0x03])
        .unwrap();
    let mut said = Vec::new();
    s.read_to_end(&mut said).unwrap();
    assert!(
        said.starts_with(b"HTTP/1."),
        "{}",
        String::from_utf8_lossy(&said)
    );
}
