//! The block's functions and connections, end to end: a declared function runs the code beside doze.hcl, and under
//! `iam = "enforce"` everything the block connects works while the rest is refused.
#![cfg(feature = "module")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod module_support;

use std::path::Path;
use std::time::Duration;

use doze_module_test::Booted;
use module_support::{aws, converge, harness, have_cli};
use serde_json::Value;

/// Whether the aws CLI and Python are here to make and run a function.
fn able() -> bool {
    have_cli() && aws_testkit::have("python3")
}

fn queue_url(b: &Booted, name: &str) -> String {
    let got = aws(b, &["sqs", "get-queue-url", "--queue-name", name]);
    got["QueueUrl"].as_str().unwrap().to_owned()
}

/// The body of the next message in the queue, waiting up to `wait` seconds for one.
fn next(b: &Booted, queue: &str, wait: &str) -> Option<String> {
    let url = queue_url(b, queue);
    let got = aws(
        b,
        &[
            "sqs",
            "receive-message",
            "--queue-url",
            &url,
            "--wait-time-seconds",
            wait,
            "--visibility-timeout",
            "60",
        ],
    );
    got["Messages"][0]["Body"].as_str().map(str::to_owned)
}

/// What the function answers.
fn invoke(b: &Booted, name: &str, out: &Path) -> Value {
    let said = aws(
        b,
        &[
            "lambda",
            "invoke",
            "--function-name",
            name,
            "--payload",
            "{}",
            "--cli-binary-format",
            "raw-in-base64-out",
            out.to_str().unwrap(),
        ],
    );
    assert_eq!(said["StatusCode"], 200, "{said}");
    serde_json::from_slice(&std::fs::read(out).unwrap()).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn a_declared_function_runs_its_code_and_an_edit_is_deployed_by_the_next_converge() {
    if !able() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let code = dir.path().join("ship");
    std::fs::create_dir_all(code.join("lib")).unwrap();
    std::fs::write(code.join("lib/words.py"), "said = 'one'\n").unwrap();
    std::fs::write(
        code.join("app.py"),
        "import os\nfrom lib import words\ndef main(event, context):\n    return {'said': words.said, 'stage': os.environ['STAGE']}\n",
    )
    .unwrap();
    let hcl = format!(
        "aws \"local\" {{\n  function \"ship\" {{\n    runtime = \"python3.13\"\n    handler = \"app.main\"\n    code = {:?}\n    env = {{ STAGE = \"dev\" }}\n    timeout = 20\n  }}\n}}\n",
        code.to_str().unwrap()
    );
    let b = harness().boot(&hcl).await.unwrap();
    let out = dir.path().join("out.json");
    let first = invoke(&b, "ship", &out);
    assert_eq!(
        (&first["said"], &first["stage"]),
        (&"one".into(), &"dev".into())
    );

    let version = || {
        aws(
            &b,
            &[
                "lambda",
                "get-function-configuration",
                "--function-name",
                "ship",
            ],
        )["RevisionId"]
            .clone()
    };
    let before = version();
    converge(&b, &hcl).await.unwrap();
    assert_eq!(version(), before, "the same code is not deployed again");

    std::fs::write(code.join("lib/words.py"), "said = 'two'\n").unwrap();
    converge(&b, &hcl).await.unwrap();
    assert_eq!(invoke(&b, "ship", &out)["said"], "two");
    let kept = aws(
        &b,
        &["s3api", "list-objects-v2", "--bucket", "doze-function-code"],
    );
    assert_eq!(kept["KeyCount"].as_i64().unwrap_or(1), 1, "{kept}");
    assert_eq!(kept["Contents"].as_array().unwrap().len(), 1, "{kept}");
    b.stop(Duration::from_secs(20)).await;
}

/// Everything a block connects: a topic and a rule to a queue, a bucket to a queue, a queue to a function and its result to a topic.
fn connected(code: &str) -> String {
    format!(
        r#"aws "local" {{
  iam = "enforce"
  queue "inbox" {{}}
  queue "placed" {{}}
  queue "uploads" {{}}
  queue "work" {{}}
  queue "done" {{}}
  topic "news" {{
    subscribe {{
      queue = "inbox"
      raw   = true
    }}
    subscribe {{ lambda = "worker" }}
  }}
  rule "order" {{
    pattern = "{{\"source\":[\"shop\"]}}"
    targets = ["queue:placed"]
  }}
  bucket "files" {{
    notify {{ queue = "uploads" }}
  }}
  state_machine "flow" {{
    definition = "{{\"StartAt\":\"A\",\"States\":{{\"A\":{{\"Type\":\"Pass\",\"End\":true}}}}}}"
  }}
  function "worker" {{
    runtime = "python3.13"
    handler = "app.main"
    code    = "{code}"
    timeout = 20
    retries = 0
    trigger {{ queue = "work" }}
    on_success {{ queue = "done" }}
    on_failure {{ queue = "done" }}
  }}
}}
"#
    )
}

fn sends_arrive(b: &Booted, dir: &Path) {
    let news = "arn:aws:sns:us-east-1:000000000000:news";
    aws(
        b,
        &["sns", "publish", "--topic-arn", news, "--message", "hello"],
    );
    assert_eq!(next(b, "inbox", "5").as_deref(), Some("hello"));
    // The topic invokes the function, asynchronously, whose result goes to its destination.
    let done = next(b, "done", "15").expect("the function ran for the topic");
    assert!(done.contains("worked"), "{done}");

    let entries = r#"[{"Source":"shop","DetailType":"placed","Detail":"{}"}]"#;
    aws(b, &["events", "put-events", "--entries", entries]);
    assert!(next(b, "placed", "5").is_some_and(|m| m.contains("placed")));

    let body = dir.join("app.py");
    aws(
        b,
        &[
            "s3api",
            "put-object",
            "--bucket",
            "files",
            "--key",
            "a.txt",
            "--body",
            body.to_str().unwrap(),
        ],
    );
    // S3 sends a test message when the notification is made.
    let sent = [next(b, "uploads", "5"), next(b, "uploads", "5")];
    assert!(
        sent.iter().flatten().any(|m| m.contains("ObjectCreated")),
        "{sent:?}"
    );
}

async fn the_function_empties_its_queue(b: &Booted) {
    // The queue the function reads: the message is taken and deleted.
    let work = queue_url(b, "work");
    aws(
        b,
        &[
            "sqs",
            "send-message",
            "--queue-url",
            &work,
            "--message-body",
            "one",
        ],
    );
    let left = || {
        let names = [
            "ApproximateNumberOfMessages",
            "ApproximateNumberOfMessagesNotVisible",
        ];
        let got = aws(
            b,
            &[
                "sqs",
                "get-queue-attributes",
                "--queue-url",
                &work,
                "--attribute-names",
                names[0],
                names[1],
            ],
        );
        names.map(|n| got["Attributes"][n].as_str().unwrap().to_owned())
    };
    let until = std::time::Instant::now() + Duration::from_secs(20);
    while left() != ["0", "0"] {
        assert!(
            std::time::Instant::now() < until,
            "the message is still there"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn a_connection_made_by_hand_is_refused(b: &Booted) {
    // A connection made by hand has no policy, so what it sends does not arrive.
    let other = aws(b, &["sns", "create-topic", "--name", "other"])["TopicArn"].clone();
    let other = other.as_str().unwrap();
    let inbox = "arn:aws:sqs:us-east-1:000000000000:inbox";
    aws(
        b,
        &[
            "sns",
            "subscribe",
            "--topic-arn",
            other,
            "--protocol",
            "sqs",
            "--notification-endpoint",
            inbox,
        ],
    );
    aws(
        b,
        &["sns", "publish", "--topic-arn", other, "--message", "stray"],
    );
    assert_eq!(next(b, "inbox", "2"), None);
}

#[tokio::test(flavor = "current_thread")]
async fn under_enforce_what_the_block_connects_works_and_nothing_else_does() {
    if !able() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.py"),
        "def main(event, context):\n    print('ran', event)\n    return 'worked'\n",
    )
    .unwrap();
    let hcl = connected(dir.path().to_str().unwrap());
    let b = harness().boot(&hcl).await.unwrap();

    sends_arrive(&b, dir.path());
    the_function_empties_its_queue(&b).await;
    a_connection_made_by_hand_is_refused(&b);

    // A connection taken out of the block takes its policy with it.
    let without = hcl.replace("    subscribe { lambda = \"worker\" }\n", "");
    assert_ne!(without, hcl);
    converge(&b, &without).await.unwrap();
    let refused = module_support::aws_fails(
        &b,
        "us-east-1",
        &["lambda", "get-policy", "--function-name", "worker"],
    );
    assert!(refused.contains("ResourceNotFoundException"), "{refused}");
    b.stop(Duration::from_secs(20)).await;
}
