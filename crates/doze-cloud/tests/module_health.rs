//! The server's health report, read as the core reads it (doze-module-test's reader on the plan's `notify` channel): a booted
//! server says nothing while it is well, and nothing before it calls out; a server that cannot trust any certificate (the trust
//! store it reads is empty) says one `outbound_tls_unavailable` condition at its first call out over https, an SNS https
//! subscription's confirmation; a second such call changes nothing.
//!
//! Linux only: the trust store is emptied through `SSL_CERT_FILE` and `SSL_CERT_DIR`, which the Linux store honours; macOS reads
//! its keychains at fixed paths. The test runs itself again as a child with those set, so that the booted server inherits them and
//! nothing in this process has to change its own environment.
#![cfg(all(feature = "module", target_os = "linux"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod module_support;

use std::time::Duration;

use doze_module_proto::msg::health::{Condition, Fix, Level};
use module_support::{converge, harness};

const WAIT: Duration = Duration::from_secs(30);
/// Set in the child, which does the work.
const CHILD: &str = "DOZE_CLOUD_AWS_HEALTH_CHILD";
const NAME: &str =
    "a_server_that_cannot_trust_any_certificate_says_so_once_at_its_first_https_call";

fn outbound(c: &[Condition]) -> Vec<&Condition> {
    c.iter()
        .filter(|c| c.id == "outbound_tls_unavailable")
        .collect()
}

/// A block with one topic per endpoint, each with an https subscription to it.
fn topics(endpoints: &[String]) -> String {
    let mut hcl = String::from("aws \"local\" {\n");
    for (i, at) in endpoints.iter().enumerate() {
        hcl.push_str(&format!(
            "  topic \"hooks{i}\" {{\n    subscribe {{ http = \"{at}\" }}\n  }}\n"
        ));
    }
    hcl.push_str("}\n");
    hcl
}

/// An address that takes connections and says nothing: the call gets as far as TLS.
fn listening() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for s in listener.incoming().flatten() {
            held.push(s);
        }
    });
    format!("https://127.0.0.1:{port}/hook")
}

#[test]
fn a_server_that_cannot_trust_any_certificate_says_so_once_at_its_first_https_call() {
    if std::env::var_os(CHILD).is_some() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(in_the_child());
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().join("none.pem");
    std::fs::write(&empty, "").unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([NAME, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .env("SSL_CERT_FILE", &empty)
        .env("SSL_CERT_DIR", dir.path())
        .output()
        .unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{said}");
    assert!(said.contains("1 passed"), "the child ran nothing: {said}");
}

async fn in_the_child() {
    let b = harness().boot("aws \"local\" {}\n").await.unwrap();
    // Well, and nothing has called out: the channel is there and nothing is said.
    assert!(b.health().now().is_empty());
    let first = listening();
    converge(&b, &topics(std::slice::from_ref(&first)))
        .await
        .unwrap();
    let now = b
        .health()
        .wait(|c| !outbound(c).is_empty(), WAIT)
        .await
        .unwrap();
    assert_eq!(now.len(), 1, "{now:?}");
    let c = outbound(&now)[0];
    assert_eq!(c.level, Some(Level::Bad));
    assert_eq!(c.title, "Calls out over https fail");
    assert!(
        c.detail
            .contains("The cause: the OS trust store could not be read"),
        "{}",
        c.detail
    );
    assert_eq!(c.fix, Some(Fix::Restart));
    // A second call out fails the same way, and changes nothing.
    converge(&b, &topics(&[first, listening()])).await.unwrap();
    tokio::time::sleep(doze_module::health::SETTLE * 4).await;
    assert_eq!(b.health().now(), now);
    b.stop(Duration::from_secs(20)).await;
}
