//! The module face of doze-cloud, driven as doze drives it: the binary started as `aws-plugin` by the host, over module
//! protocol 2, and the core's boot sequence from `doze-module-test`; then the real aws CLI against the instance.
//!
//! - the published example boots, converges, and what it declares is there as the CLI sees it;
//! - on the running instance: a changed argument is updated in place; a removed block keeps its resource; an unchanged block changes nothing; a converge the stack refuses
//!   says what failed.
//!
//! Needs the `aws` CLI (GitHub's runners have it); without it the CLI checks are skipped unless `DOZE_ACCEPTANCE` is set.
#![cfg(feature = "module")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod module_support;

use std::time::Duration;

use module_support::{aws, console_addr, converge, endpoint, get, harness, have_cli, queue_urls};

#[tokio::test(flavor = "current_thread")]
async fn the_published_example_boots_and_the_aws_cli_sees_what_it_declares() {
    let h = harness();
    // As a person writes it in doze.hcl; the harness takes the block without its `module`.
    let example = h.module().await.unwrap().manifest.example;
    let b = h
        .boot(example.strip_prefix("module ").unwrap())
        .await
        .unwrap();
    assert!(b.fresh);
    assert_ne!(
        b.module.manifest.caps & doze_module_proto::msg::hello::caps::CONTAINERS,
        0,
        "it asks doze for a container engine"
    );
    if have_cli() {
        assert_eq!(
            queue_urls(&b),
            ["emails", "emails-dlq", "orders.fifo"],
            "the auto dead-letter queue is made beside its queue"
        );
        let v = aws(
            &b,
            &["s3api", "get-bucket-versioning", "--bucket", "uploads"],
        );
        assert_eq!(v["Status"], "Enabled");
        let p = aws(
            &b,
            &["ssm", "get-parameter", "--name", "/app/feature/banner"],
        );
        assert_eq!(p["Parameter"]["Value"], "hello");
        let s = aws(
            &b,
            &[
                "secretsmanager",
                "get-secret-value",
                "--secret-id",
                "db_password",
            ],
        );
        assert_eq!(s["SecretString"], "s3cr3t");
        let t = aws(
            &b,
            &["dynamodb", "describe-table", "--table-name", "sessions"],
        );
        assert_eq!(t["Table"]["KeySchema"][0]["AttributeName"], "session_id");
    }
    b.stop(Duration::from_secs(20)).await;
}

const SMALL: &str = r#"aws "local" {
  queue "jobs" {
    visibility = 30
  }
  queue "spare" {}
  parameter "/app/mode" { value = "one" }
}
"#;

#[tokio::test(flavor = "current_thread")]
async fn converge_updates_in_place_keeps_what_left_and_says_what_failed() {
    let b = harness().boot(SMALL).await.unwrap();
    if !have_cli() {
        b.stop(Duration::from_secs(20)).await;
        return;
    }
    let jobs = || {
        let url = aws(&b, &["sqs", "get-queue-url", "--queue-name", "jobs"])["QueueUrl"]
            .as_str()
            .unwrap()
            .to_owned();
        aws(
            &b,
            &[
                "sqs",
                "get-queue-attributes",
                "--queue-url",
                &url,
                "--attribute-names",
                "VisibilityTimeout",
            ],
        )["Attributes"]["VisibilityTimeout"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(jobs(), "30");
    // Changed in place, and `spare` taken out of the block.
    let changed = SMALL
        .replace("visibility = 30", "visibility = 45")
        .replace("  queue \"spare\" {}\n", "")
        .replace("\"one\"", "\"two\"");
    converge(&b, &changed).await.unwrap();
    assert_eq!(jobs(), "45");
    let p = aws(&b, &["ssm", "get-parameter", "--name", "/app/mode"]);
    assert_eq!(p["Parameter"]["Value"], "two");
    assert_eq!(
        queue_urls(&b),
        ["jobs", "spare"],
        "a removed block keeps its queue"
    );
    // The same again changes nothing and succeeds.
    converge(&b, &changed).await.unwrap();
    // A converge the stack cannot make fails, names what failed, and leaves the rest as it was.
    let bad = changed.replace(
        "parameter \"/app/mode\"",
        "state_machine \"broken\" {\n    definition = \"{}\"\n  }\n  parameter \"/app/mode\"",
    );
    let e = converge(&b, &bad).await.unwrap_err();
    assert!(e.message.contains("StateMachine"), "{e:?}");
    assert_eq!(jobs(), "45");
    b.stop(Duration::from_secs(20)).await;
}

/// One block of every kind a stack names, so that taking each out and putting it back is tried for all of them.
const EVERY_KIND: &str = r#"aws "local" {
  bucket "files" {}
  queue "jobs" {}
  queue "ordered" { fifo = true }
  topic "news" {}
  table "sessions" {
    key = "id:S"
  }
  secret "token" { value = "one" }
  parameter "/app/mode" { value = "one" }
  key "signing" {}
  rule "nightly" {
    pattern = "{\"source\":[\"app\"]}"
    bus = "audit"
  }
  state_machine "flow" {
    definition = "{\"StartAt\":\"A\",\"States\":{\"A\":{\"Type\":\"Pass\",\"End\":true}}}"
  }
}
"#;

#[tokio::test(flavor = "current_thread")]
async fn a_block_taken_out_and_put_back_is_taken_over_not_refused() {
    let b = harness().boot(EVERY_KIND).await.unwrap();
    // Every block but one leaves; what each made is kept where it is.
    let only = "aws \"local\" {\n  parameter \"/app/other\" { value = \"x\" }\n}\n";
    converge(&b, only).await.unwrap();
    // Put back, the stack takes over what is still there: no \"already exists\", now or on the converge after.
    converge(&b, EVERY_KIND).await.unwrap();
    converge(&b, EVERY_KIND).await.unwrap();
    // A changed argument of a block that came back is applied.
    let changed = EVERY_KIND.replace(
        "queue \"jobs\" {}",
        "queue \"jobs\" {\n    visibility = 45\n  }",
    );
    converge(&b, &changed).await.unwrap();
    if have_cli() {
        // A stack that is gone while what it made is still there, as after a create that a kill cut short and the next converge
        // cleared: a message sent before must still be in its queue once the stack is made again.
        let url = aws(&b, &["sqs", "get-queue-url", "--queue-name", "jobs"])["QueueUrl"]
            .as_str()
            .unwrap()
            .to_owned();
        aws(
            &b,
            &[
                "sqs",
                "send-message",
                "--queue-url",
                &url,
                "--message-body",
                "kept",
            ],
        );
        aws(
            &b,
            &["cloudformation", "delete-stack", "--stack-name", "doze"],
        );
        converge(&b, &changed).await.unwrap();
        let got = aws(&b, &["sqs", "receive-message", "--queue-url", &url]);
        assert_eq!(got["Messages"][0]["Body"], "kept");
        let stack = aws(
            &b,
            &["cloudformation", "describe-stacks", "--stack-name", "doze"],
        );
        assert_eq!(stack["Stacks"][0]["StackStatus"], "CREATE_COMPLETE");
    }
    b.stop(Duration::from_secs(20)).await;
}

/// `module.<name>.env` and `env_of`: an app given only the address could find a person's real keys in `~/.aws`.
#[tokio::test(flavor = "current_thread")]
async fn other_blocks_read_everything_a_client_needs() {
    use doze_module_proto::msg::value::Value;
    let block = "aws \"local\" {\n  region = \"eu-west-2\"\n}\n";
    let b = harness().boot(block).await.unwrap();
    let got = b.module.attributes(&b.instance).await.unwrap();
    let Some(Value::Map(env)) = got.get("env") else {
        panic!("no env in {got:?}");
    };
    let text = |k: &str| match env.get(k).map(|n| &n.value) {
        Some(Value::String(s)) => s.clone(),
        other => panic!("{k} is {other:?}"),
    };
    let conn = b.module.connection(&b.instance).await.unwrap();
    assert_eq!(text("AWS_ENDPOINT_URL"), conn.url);
    assert_eq!(text("AWS_REGION"), "eu-west-2");
    assert_eq!(text("AWS_DEFAULT_REGION"), "eu-west-2");
    assert_eq!(text("AWS_ACCESS_KEY_ID"), "test");
    assert_eq!(text("AWS_SECRET_ACCESS_KEY"), "test");
    assert_eq!(env.len(), 5);
    b.stop(Duration::from_secs(20)).await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_mistake_is_refused_before_boot_at_its_line() {
    let e = harness()
        .boot("aws \"local\" {\n  queue \"a\" {\n    dlq = \"nope\"\n  }\n}\n")
        .await
        .unwrap_err();
    assert!(e.contains("no queue \"nope\" is declared"), "{e}");
}

#[tokio::test(flavor = "current_thread")]
async fn a_bucket_name_s3_refuses_is_refused_before_boot_not_at_provision() {
    let e = harness()
        .boot("aws \"local\" {\n  bucket \"x\" {\n    versioning = true\n  }\n}\n")
        .await
        .unwrap_err();
    assert!(
        e.contains("\"x\" is not a bucket name S3 accepts") && e.contains("3 to 63 characters"),
        "{e}"
    );
    assert!(
        !e.contains("ROLLBACK"),
        "refused before anything was made: {e}"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn the_console_answers_on_the_listener_doze_granted_beside_the_gateway() {
    let b = harness().boot(SMALL).await.unwrap();
    let console = console_addr(&b);
    let gateway = endpoint(&b);
    assert_ne!(
        console,
        gateway.trim_start_matches("http://"),
        "its own listener"
    );
    // As the app opens it: at the instance's name, which doze granted the console to answer to.
    let name = b.instance.listeners["console"]
        .hosts
        .first()
        .cloned()
        .unwrap();
    for host in [name.as_str(), console.as_str()] {
        let (status, page) = get(&console, host, "/healthz");
        assert_eq!(status, 200, "{host}: {page}");
        let (status, page) = get(&console, host, "/");
        assert_eq!(status, 200, "{host}: {page}");
        assert!(
            page.to_lowercase().contains("<!doctype html>"),
            "the bundle: {page}"
        );
    }
    // A name doze did not grant is turned away (DNS rebinding), as it is when run by hand.
    assert_eq!(get(&console, "evil.example", "/").0, 403);
    // The gateway still answers AWS calls (the console is not where they go).
    let (status, answer) = get(
        gateway.trim_start_matches("http://"),
        "localhost",
        "/_doze/health",
    );
    assert_eq!(status, 200, "{answer}");
    if have_cli() {
        assert_eq!(queue_urls(&b), ["jobs", "spare"]);
    }
    b.stop(Duration::from_secs(20)).await;
}
