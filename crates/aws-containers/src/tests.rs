//! The Docker Engine API client against the fake engine: no real engine is needed.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::fake::{FakeEngine, FakeImage};
use crate::{
    Containers, Create, HostRoute, Kind, Lookup, NoEngine, OWNER_LABEL, Output, SCOPE_LABEL,
    Settings, connect_at, find_engine,
};

fn sh_image(script: &str) -> FakeImage {
    FakeImage {
        arch: if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "amd64"
        }
        .into(),
        entrypoint: vec!["/bin/sh".into(), "-c".into(), script.into()],
    }
}

fn settings(socket: &std::path::Path) -> Settings {
    Settings {
        socket: socket.display().to_string(),
        instance: "local".into(),
        scope: "abc123".into(),
    }
}

#[tokio::test]
async fn the_engine_is_found_on_the_named_socket_and_described() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    let c = Containers::new(settings(fake.socket()));
    assert!(
        c.known().is_none(),
        "nothing is contacted before it is asked for"
    );
    assert!(fake.requests().is_empty());
    let e = c.engine().await.unwrap();
    assert_eq!(e.about().kind, Kind::Docker);
    assert_eq!(e.about().api_version, "1.54");
    let expected = if cfg!(target_os = "linux") {
        HostRoute::HostNetwork
    } else {
        HostRoute::Name("host.docker.internal".into())
    };
    assert_eq!(e.about().route, expected);
    assert_eq!(fake.requests(), ["GET /_ping", "GET /version", "GET /info"]);
    // Kept: the second ask contacts nothing.
    let again = c.engine().await.unwrap();
    assert_eq!(again.about().socket, fake.socket());
    assert_eq!(fake.requests().len(), 3);
}

#[tokio::test]
async fn a_socket_that_is_not_there_is_said_with_how_to_get_an_engine() {
    let gone = PathBuf::from("/nonexistent/doze-test/docker.sock");
    let env = |_: &str| None;
    let e = find_engine(&Lookup {
        configured: &gone.display().to_string(),
        env: &env,
    })
    .await
    .unwrap_err();
    let NoEngine::Tried(tried) = &e else {
        panic!("{e:?}")
    };
    assert_eq!(tried.len(), 1, "a named socket is the only one tried");
    let text = e.to_string();
    assert!(
        text.contains("/nonexistent/doze-test/docker.sock (--containers-socket): not there"),
        "{text}"
    );
    assert!(text.contains("doze containers install"), "{text}");
}

#[tokio::test]
async fn a_container_runs_its_output_is_followed_and_it_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    fake.add_image(
        "local/echo:1",
        sh_image("echo out:$GREETING; echo err >&2; exit 3"),
    );
    let e = connect_at(fake.socket()).await.unwrap();
    assert!(e.image("local/echo:1").await.unwrap().is_some());
    assert!(e.image("local/nothing:1").await.unwrap().is_none());
    let labels = BTreeMap::from([(OWNER_LABEL.to_owned(), "aws/local".to_owned())]);
    let id = e
        .create(&Create {
            name: Some("doze-aws-echo".into()),
            image: "local/echo:1".into(),
            env: vec!["GREETING=hi".into()],
            labels: labels.clone(),
            memory_bytes: Some(128 << 20),
            ..Create::default()
        })
        .await
        .unwrap();
    let body = fake.containers()[&id].clone();
    assert_eq!(body["HostConfig"]["Memory"], 128 << 20);
    assert_eq!(body["HostConfig"]["MemorySwap"], 128 << 20);
    e.start(&id).await.unwrap();
    let mut logs = e.logs(&id).await.unwrap();
    let mut got = Vec::new();
    while let Some(piece) = logs.next().await {
        got.push(piece);
    }
    assert!(
        got.contains(&(Output::Stdout, bytes::Bytes::from_static(b"out:hi\n"))),
        "{got:?}"
    );
    assert!(
        got.contains(&(Output::Stderr, bytes::Bytes::from_static(b"err\n"))),
        "{got:?}"
    );
    assert_eq!(e.wait(&id).await.unwrap(), 3);
    let seen = e.inspect(&id).await.unwrap().unwrap();
    assert_eq!((seen.running, seen.exit_code), (false, Some(3)));
    assert_eq!(e.list(&labels).await.unwrap(), vec![id.clone()]);
    e.remove(&id).await.unwrap();
    assert!(e.inspect(&id).await.unwrap().is_none());
    e.remove(&id).await.unwrap();
}

#[tokio::test]
async fn a_pull_brings_the_image_and_a_failed_pull_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    fake.add_pullable("public.ecr.aws/lambda/provided:al2023", sh_image("true"));
    let e = connect_at(fake.socket()).await.unwrap();
    e.pull(
        "public.ecr.aws/lambda/provided:al2023",
        Some("linux/arm64"),
        None,
    )
    .await
    .unwrap();
    assert!(fake.has_image("public.ecr.aws/lambda/provided:al2023"));
    assert!(fake.requests().iter().any(|r| r.contains(
        "fromImage=public.ecr.aws%2Flambda%2Fprovided&tag=al2023&platform=linux%2Farm64"
    )));
    let err = e.pull("nobody/nothing", None, None).await.unwrap_err();
    assert!(err.message.contains("pull access denied"), "{err}");
    assert!(
        fake.requests()
            .iter()
            .any(|r| r.contains("fromImage=nobody%2Fnothing&tag=latest"))
    );
}

#[tokio::test]
async fn a_sweep_removes_only_this_servers_containers() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    let c = Containers::new(settings(fake.socket()));
    let mut earlier = c.owner_labels();
    earlier.insert(crate::RUN_LABEL.to_owned(), "1-1".to_owned());
    let ours = fake.add_stopped(&earlier);
    let this_run = fake.add_stopped(&c.labels());
    let same_name_other_dir = fake.add_stopped(&BTreeMap::from([
        (OWNER_LABEL.to_owned(), "aws/local".to_owned()),
        (SCOPE_LABEL.to_owned(), "elsewhere".to_owned()),
    ]));
    let someone_elses = fake.add_stopped(&BTreeMap::new());
    let e = c.engine().await.unwrap();
    assert_eq!(c.sweep(e.as_ref()).await.unwrap(), 1);
    let left = fake.containers();
    assert!(!left.contains_key(&ours));
    assert!(
        left.contains_key(&this_run),
        "a container of this run is never swept"
    );
    assert!(left.contains_key(&same_name_other_dir));
    assert!(left.contains_key(&someone_elses));
}

#[tokio::test]
async fn a_network_takes_containers_under_their_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    fake.add_image("local/svc:1", sh_image("sleep 5"));
    let e = connect_at(fake.socket()).await.unwrap();
    let net = e.network_create("shop", &BTreeMap::new()).await.unwrap();
    let id = e
        .create(&Create {
            image: "local/svc:1".into(),
            ..Create::default()
        })
        .await
        .unwrap();
    e.network_connect(&net, &id, &["orders.local".into()])
        .await
        .unwrap();
    let seen = fake.network(&net).unwrap();
    assert_eq!(
        seen["Connected"][0]["EndpointConfig"]["Aliases"][0],
        "orders.local"
    );
    e.network_remove(&net).await.unwrap();
    assert!(fake.network(&net).is_none());
    e.remove(&id).await.unwrap();
}
