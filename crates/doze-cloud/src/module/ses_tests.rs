//! The aws block's `ses` block: decoded from doze.hcl, refused at its line where it would go wrong, and given to doze-cloud as its
//! own flags, with the password only ever a file's path.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::ses::{args, diagnostics};
use super::tests::decoded;

const RELAY: &str = r#"aws "local" {
  ses {
    relay {
      host          = "smtp.gmail.com"
      username      = "me@gmail.com"
      password_file = "secrets/smtp-password"
      allow         = ["me+*@gmail.com", "*@my-team.example"]
    }
  }
}"#;

#[test]
fn a_relay_in_doze_hcl_becomes_doze_cloud_s_flags_and_names_doze_hcl() {
    let s = decoded(RELAY);
    assert_eq!(
        args(&s, "/work/market"),
        [
            "--doze-hcl",
            "/work/market/doze.hcl",
            "--ses-relay-host",
            "smtp.gmail.com",
            "--ses-relay-port",
            "587",
            "--ses-relay-tls",
            "starttls",
            "--ses-relay-username",
            "me@gmail.com",
            "--ses-relay-password-file",
            "/work/market/secrets/smtp-password",
            "--ses-relay-allow",
            "me+*@gmail.com,*@my-team.example",
        ]
        .map(String::from)
    );
    // No ses block: the relay is off and only where the settings live is said.
    assert_eq!(
        args(&decoded("aws \"local\" {}"), "/work/market"),
        ["--doze-hcl", "/work/market/doze.hcl"]
    );
    let sandboxed = decoded("aws \"local\" {\n  ses { sandbox = true }\n}");
    assert!(args(&sandboxed, "").contains(&"--ses-sandbox".to_owned()));
}

#[test]
fn the_password_is_never_an_argument_of_the_block() {
    let schema = <super::AwsSpec as doze_module::spec::Spec>::schema();
    let ses = schema.blocks.iter().find(|b| b.name == "ses").unwrap();
    let relay = ses
        .schema
        .blocks
        .iter()
        .find(|b| b.name == "relay")
        .unwrap();
    let names: Vec<&str> = relay.schema.attrs.iter().map(|a| a.name.as_str()).collect();
    assert!(names.contains(&"password_file"));
    assert!(!names.contains(&"password"), "{names:?}");
}

#[test]
fn a_relay_that_would_go_wrong_is_refused_at_its_line() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().to_string_lossy().into_owned();
    // The password file is not there.
    let missing = diagnostics(&decoded(RELAY), &d);
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(
        missing[0]
            .message
            .contains("secrets/smtp-password is not a file")
    );
    std::fs::create_dir_all(dir.path().join("secrets")).unwrap();
    std::fs::write(dir.path().join("secrets/smtp-password"), "pw\n").unwrap();
    assert!(diagnostics(&decoded(RELAY), &d).is_empty());
    let bad = decoded(
        "aws \"local\" {\n  ses {\n    relay {\n      host = \"\"\n      tls = \"ssl\"\n      username = \"me\"\n    }\n  }\n}",
    );
    let found: Vec<String> = diagnostics(&bad, &d)
        .into_iter()
        .map(|x| x.message)
        .collect();
    assert_eq!(
        found,
        [
            "the relay needs a host",
            "\"ssl\" is not a TLS mode",
            "the relay has a username and no password_file"
        ]
    );
}
