//! Container-image functions against the fake engine (`aws-containers`, feature `fake`): its containers are host processes, so
//! the whole path runs here (the image, the container's settings, the Runtime API reached through the engine's name for this
//! machine, the logs, a warm container reused, a timeout, shutdown) with no real engine. A real engine is the end-to-end run's.

use std::sync::Arc;

use aws_containers::fake::{FakeEngine, FakeImage, FakeRegistry};
use serde_json::{Value, json};

use super::{ACCOUNT, World, have};
use crate::Config;

/// A Runtime API loop in sh, as `invoking.rs`'s, which also says where it was told to find the API and the other services.
const BOOTSTRAP: &str = r#"
echo "starting with $1"
while true; do
  H=$(mktemp)
  EVENT=$(curl -sS -D "$H" "http://$AWS_LAMBDA_RUNTIME_API/2018-06-01/runtime/invocation/next")
  ID=$(grep -i '^Lambda-Runtime-Aws-Request-Id' "$H" | cut -d: -f2 | tr -d ' \r\n')
  rm -f "$H"
  echo "handling $ID"
  case "$EVENT" in
    *fail*) curl -sS -X POST "http://$AWS_LAMBDA_RUNTIME_API/2018-06-01/runtime/invocation/$ID/error" -d '{"errorMessage":"asked to fail","errorType":"Custom"}' ;;
    *sleep*) sleep 30 ;;
    *) curl -sS -X POST "http://$AWS_LAMBDA_RUNTIME_API/2018-06-01/runtime/invocation/$ID/response" -d "{\"echo\":$EVENT,\"handler\":\"$1\",\"endpoint\":\"$AWS_ENDPOINT_URL\",\"name\":\"$AWS_LAMBDA_FUNCTION_NAME\",\"hello\":\"$HELLO\"}" ;;
  esac
done
"#;

fn arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "amd64"
    }
}

/// The fake engine, with `bootstrap.sh` beside its socket as what its images run.
struct Engine {
    fake: FakeEngine,
    dir: aws_testkit::TempDir,
}

impl Engine {
    fn start() -> Self {
        let dir = aws_testkit::TempDir::new("containers");
        std::fs::write(dir.path().join("bootstrap.sh"), BOOTSTRAP).unwrap();
        let fake = FakeEngine::start(dir.path()).unwrap();
        Self { fake, dir }
    }

    fn image(&self) -> FakeImage {
        let script = self.dir.path().join("bootstrap.sh").display().to_string();
        FakeImage {
            arch: arch().into(),
            entrypoint: vec!["/bin/sh".into(), script],
        }
    }

    fn world(&self) -> World {
        world_on(&self.fake.socket().display().to_string())
    }
}

fn world_on(socket: &str) -> World {
    World::with_config(Config {
        quiet: true,
        containers: Arc::new(aws_containers::Containers::new(aws_containers::Settings {
            socket: socket.to_owned(),
            instance: "local".into(),
            scope: "test".into(),
            ..aws_containers::Settings::default()
        })),
        ..Config::default()
    })
}

async fn create(w: &World, name: &str, uri: &str, extra: Value) -> Value {
    let mut body = json!({"FunctionName": name, "PackageType": "Image", "Role": format!("arn:aws:iam::{ACCOUNT}:role/r"),
        "Code": {"ImageUri": uri}, "Timeout": 10, "MemorySize": 256, "Environment": {"Variables": {"HELLO": "there"}}});
    if let (Some(b), Some(e)) = (body.as_object_mut(), extra.as_object()) {
        b.extend(e.clone());
    }
    w.ok("CreateFunction", body).await
}

#[tokio::test]
async fn a_locally_built_image_runs_in_a_container_and_a_warm_one_is_reused() {
    if !have("curl") || !have("sh") {
        return;
    }
    let e = Engine::start();
    e.fake.add_image("local/fn:1", e.image());
    let w = e.world();
    create(
        &w,
        "img",
        "local/fn:1",
        json!({"ImageConfig": {"Command": ["app.handler"]}}),
    )
    .await;
    let ok = w.invoke("img", &json!({"n": 1})).await;
    assert_eq!(ok["StatusCode"], 200, "{ok}");
    assert_eq!(ok["Payload"]["echo"], json!({"n": 1}));
    assert_eq!(
        ok["Payload"]["handler"], "app.handler",
        "ImageConfig's Command is the container's command"
    );
    assert_eq!(ok["Payload"]["hello"], "there");
    assert_eq!(ok["Payload"]["name"], "img");
    // The fake reads the engine's name for this machine as 127.0.0.1, as the engine's VM would carry it here.
    assert_eq!(ok["Payload"]["endpoint"], "http://127.0.0.1:4566");
    let host = if cfg!(target_os = "linux") {
        "127.0.0.1"
    } else {
        "host.docker.internal"
    };

    let made = e.fake.containers();
    assert_eq!(made.len(), 1);
    let body = made.values().next().unwrap();
    assert_eq!(body["Image"], "local/fn:1");
    assert_eq!(body["Cmd"], json!(["app.handler"]));
    assert_eq!(body["HostConfig"]["Memory"], 256 << 20);
    assert_eq!(
        body["HostConfig"]["NetworkMode"].as_str() == Some("host"),
        cfg!(target_os = "linux")
    );
    assert_eq!(body["Labels"]["dev.doze.owner"], "aws/local");
    assert_eq!(body["Labels"]["dev.doze.aws.scope"], "test");
    assert_eq!(
        body["Labels"]["dev.doze.aws.function"],
        "us-east-1/img:$LATEST"
    );
    let env: Vec<&str> = body["Env"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let api = env
        .iter()
        .find(|l| l.starts_with("AWS_LAMBDA_RUNTIME_API="))
        .unwrap();
    assert!(
        api.starts_with(&format!("AWS_LAMBDA_RUNTIME_API={host}:")),
        "{api}"
    );
    assert!(
        !env.iter().any(|l| l.starts_with("PATH=")),
        "this machine's environment stays out: {env:?}"
    );
    assert!(
        !e.fake
            .requests()
            .iter()
            .any(|r| r.contains("/images/create")),
        "a local image is not pulled"
    );

    let failed = w.invoke("img", &json!({"fail": true})).await;
    assert_eq!(failed["FunctionError"], "Unhandled");
    assert_eq!(failed["Payload"]["errorMessage"], "asked to fail");
    let warm = w.invoke("img", &json!({"n": 2})).await;
    assert_eq!(warm["Payload"]["echo"], json!({"n": 2}));
    assert_eq!(
        e.fake.containers().len(),
        1,
        "the warm container answered again"
    );

    w.ok(
        "UpdateFunctionConfiguration",
        json!({"FunctionName": "img", "Timeout": 1}),
    )
    .await;
    let slow = w.invoke("img", &json!({"sleep": true})).await;
    let msg = slow["Payload"]["errorMessage"].as_str().unwrap_or_default();
    assert!(msg.ends_with("Task timed out after 1.00 seconds"), "{slow}");
    w.eventually("the timed-out container is removed", || async {
        e.fake.running().is_empty()
    })
    .await;
    let after = w.invoke("img", &json!({"n": 3})).await;
    assert_eq!(after["Payload"]["echo"], json!({"n": 3}));
    w.stop().await;
    assert!(
        e.fake.containers().is_empty(),
        "shutdown removes every container it started"
    );
}

#[tokio::test]
async fn an_image_the_engine_lacks_is_pulled_once() {
    if !have("curl") || !have("sh") {
        return;
    }
    let e = Engine::start();
    e.fake
        .add_pullable("public.ecr.aws/lambda/provided:al2023", e.image());
    let w = e.world();
    let a = if arch() == "arm64" { "arm64" } else { "x86_64" };
    create(
        &w,
        "pulled",
        "public.ecr.aws/lambda/provided:al2023",
        json!({"Architectures": [a]}),
    )
    .await;
    assert_eq!(
        w.invoke("pulled", &json!({"n": 1})).await["StatusCode"],
        200
    );
    let pulls: Vec<String> = e
        .fake
        .requests()
        .into_iter()
        .filter(|r| r.contains("/images/create"))
        .collect();
    assert_eq!(pulls.len(), 1, "{pulls:?}");
    assert!(
        pulls[0].contains(&format!("platform=linux%2F{}", arch())),
        "{pulls:?}"
    );
    w.stop().await;
}

#[tokio::test]
async fn what_cannot_run_says_why() {
    let e = Engine::start();
    e.fake.add_image("local/fn:1", e.image());
    let w = e.world();
    w.lambda
        .set_images(FakeRegistry::new("123456789012.dkr.ecr."));
    let ecr = "123456789012.dkr.ecr.us-east-1.amazonaws.com/app:1";
    create(&w, "ecr", ecr, json!({})).await;
    let err = w.err("Invoke", json!({"FunctionName": "ecr"})).await;
    for says in [
        "is not in doze-cloud's ECR",
        &format!("docker push {ecr}"),
        &format!("docker build -t {ecr} ."),
    ] {
        assert!(err.message.contains(says), "{says}: {}", err.message);
    }
    let other = if arch() == "arm64" { "x86_64" } else { "arm64" };
    create(&w, "arch", "local/fn:1", json!({"Architectures": [other]})).await;
    let err = w.err("Invoke", json!({"FunctionName": "arch"})).await;
    assert!(err.message.contains("Architectures"), "{}", err.message);
    create(&w, "none", "nobody/nothing:1", json!({})).await;
    let err = w.err("Invoke", json!({"FunctionName": "none"})).await;
    assert!(
        err.message.contains("pull access denied"),
        "{}",
        err.message
    );
    assert!(e.fake.containers().is_empty());
    w.stop().await;

    let gone = world_on("/nonexistent/doze-test/docker.sock");
    create(&gone, "img", "local/fn:1", json!({})).await;
    let err = gone.err("Invoke", json!({"FunctionName": "img"})).await;
    assert_eq!(err.code, "InvalidRuntimeException");
    assert!(
        err.message
            .contains("/nonexistent/doze-test/docker.sock (--containers-socket): not there"),
        "{}",
        err.message
    );
    assert!(
        err.message.contains("doze containers install"),
        "{}",
        err.message
    );
    gone.stop().await;
}

#[tokio::test]
async fn inside_doze_the_handed_engine_runs_it_under_dozes_owner() {
    if !have("curl") || !have("sh") {
        return;
    }
    let e = Engine::start();
    e.fake.add_image("local/fn:1", e.image());
    let w = World::with_config(Config {
        quiet: true,
        containers: Arc::new(aws_containers::Containers::new(aws_containers::Settings {
            instance: "aws".into(),
            scope: "test".into(),
            handed: Some(aws_containers::Handed {
                socket: e.fake.socket().display().to_string(),
                owner: "aws/aws.shop".into(),
                host_name: "aws.shop.doze".into(),
            }),
            advertised: "http://aws.shop.doze:4566".into(),
            ..aws_containers::Settings::default()
        })),
        ..Config::default()
    });
    create(&w, "img", "local/fn:1", json!({})).await;
    let ok = w.invoke("img", &json!({"n": 1})).await;
    assert_eq!(ok["StatusCode"], 200, "{ok}");
    // aws.shop.doze has no address here, so the gateway is reached as standalone, by the engine's name for this machine.
    assert_eq!(ok["Payload"]["endpoint"], "http://127.0.0.1:4566");
    let made = e.fake.containers();
    let body = made.values().next().unwrap();
    assert_eq!(body["Labels"]["dev.doze.owner"], "aws/aws.shop");
    assert_eq!(body["Labels"]["dev.doze.aws.scope"], "test");
}

#[tokio::test]
async fn a_container_reaches_an_advertised_loopback_address_at_its_port_not_the_private_one() {
    if !have("curl") || !have("sh") {
        return;
    }
    let e = Engine::start();
    e.fake.add_image("local/fn:1", e.image());
    let w = World::with_config(Config {
        quiet: true,
        containers: Arc::new(aws_containers::Containers::new(aws_containers::Settings {
            socket: e.fake.socket().display().to_string(),
            instance: "local".into(),
            scope: "test".into(),
            advertised: "http://127.0.0.1:4599".into(),
            ..aws_containers::Settings::default()
        })),
        ..Config::default()
    });
    w.peers
        .set_address("http://127.0.0.1:52144", "http://127.0.0.1:4599");
    create(&w, "img", "local/fn:1", json!({})).await;
    let ok = w.invoke("img", &json!({"n": 1})).await;
    assert_eq!(ok["StatusCode"], 200, "{ok}");
    // Names off: doze's front at the advertised port, by the engine's name for this machine (which the fake reads as
    // 127.0.0.1), not the gateway's private port.
    assert_eq!(ok["Payload"]["endpoint"], "http://127.0.0.1:4599");
}

#[tokio::test]
async fn an_image_pushed_to_ecr_is_loaded_into_the_engine_and_runs() {
    if !have("curl") || !have("sh") {
        return;
    }
    let e = Engine::start();
    let w = e.world();
    let ecr = FakeRegistry::new("123456789012.dkr.ecr.");
    let uri = "123456789012.dkr.ecr.us-east-1.amazonaws.com/team/fn:1";
    ecr.push(uri, e.image());
    w.lambda.set_images(ecr.clone());
    create(
        &w,
        "pushed",
        uri,
        json!({"ImageConfig": {"Command": ["app.handler"]}}),
    )
    .await;
    let ok = w.invoke("pushed", &json!({"n": 7})).await;
    assert_eq!(ok["StatusCode"], 200, "{ok}");
    assert_eq!(ok["Payload"]["echo"], json!({"n": 7}));
    assert!(
        e.fake.has_image(uri),
        "loaded into the engine as an archive"
    );
    assert_eq!(
        ecr.asked(),
        vec![format!("{uri} linux/{}", arch())],
        "for the engine's platform"
    );
    assert!(
        !e.fake
            .requests()
            .iter()
            .any(|r| r.contains("/images/create")),
        "never pulled over the network: {:?}",
        e.fake.requests()
    );
    w.stop().await;
}

/// An engine that is not running, or an image not built yet, is Lambda's 502, not the function's failure: AWS puts the event back for up
/// to six hours. Before: it counted as an attempt, and with no retries the event was given up at once.
#[tokio::test]
async fn an_event_waits_for_an_image_that_cannot_be_had_yet() {
    if !have("curl") || !have("sh") {
        return;
    }
    let e = Engine::start();
    let w = e.world();
    create(&w, "late", "local/late:1", json!({})).await;
    let queue = w
        .peer("sqs", "CreateQueue", json!({"QueueName": "results"}))
        .await;
    let arn = format!("arn:aws:sqs:us-east-1:{ACCOUNT}:results");
    w.ok(
        "PutFunctionEventInvokeConfig",
        json!({"FunctionName": "late", "MaximumRetryAttempts": 0,
            "DestinationConfig": {"OnFailure": {"Destination": arn}, "OnSuccess": {"Destination": arn}}}),
    )
    .await;
    let payload = aws_core::base64::encode(b"{}");
    w.ok(
        "Invoke",
        json!({"FunctionName": "late", "InvocationType": "Event", "Payload": payload}),
    )
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    e.fake.add_image("local/late:1", e.image());
    let read = json!({"QueueUrl": queue["QueueUrl"], "WaitTimeSeconds": 15});
    let got = w.peer("sqs", "ReceiveMessage", read).await;
    let told: Value = serde_json::from_str(got["Messages"][0]["Body"].as_str().unwrap()).unwrap();
    assert_eq!(told["requestContext"]["condition"], "Success", "{told}");
    assert_eq!(told["requestContext"]["approximateInvokeCount"], 1);
    w.stop().await;
}

/// Before: each event that waited for the image held one of the function's eight places, so a new one waited behind them.
#[tokio::test]
async fn a_new_event_does_not_wait_behind_those_that_were_put_back() {
    if !have("curl") || !have("sh") {
        return;
    }
    let e = Engine::start();
    let w = e.world();
    create(&w, "late", "local/late:1", json!({})).await;
    let queue = w
        .peer("sqs", "CreateQueue", json!({"QueueName": "results"}))
        .await;
    let arn = format!("arn:aws:sqs:us-east-1:{ACCOUNT}:results");
    w.ok(
        "PutFunctionEventInvokeConfig",
        json!({"FunctionName": "late", "DestinationConfig": {"OnSuccess": {"Destination": arn}}}),
    )
    .await;
    let invoke = async |n: u32| {
        let payload = aws_core::base64::encode(json!({"n": n}).to_string().as_bytes());
        w.ok(
            "Invoke",
            json!({"FunctionName": "late", "InvocationType": "Event", "Payload": payload}),
        )
        .await
    };
    for n in 0..8 {
        invoke(n).await;
    }
    // Tried at once, after 1 second and after 2 more: the next try is 4 seconds later.
    tokio::time::sleep(std::time::Duration::from_millis(3700)).await;
    e.fake.add_image("local/late:1", e.image());
    invoke(8).await;
    let mut ran = Vec::new();
    while ran.len() < 9 {
        let read = json!({"QueueUrl": queue["QueueUrl"], "WaitTimeSeconds": 15});
        let got = w.peer("sqs", "ReceiveMessage", read).await;
        let told: Value =
            serde_json::from_str(got["Messages"][0]["Body"].as_str().expect("a result")).unwrap();
        ran.push(told["requestPayload"]["n"].as_u64().unwrap());
    }
    assert_eq!(ran[0], 8, "{ran:?}");
    ran.sort_unstable();
    assert_eq!(ran, [0, 1, 2, 3, 4, 5, 6, 7, 8]);
    w.stop().await;
}
