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
        ..Settings::default()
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
        handed: "",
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
            name: Some("doze-cloud-echo".into()),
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
    assert_eq!(c.sweep(e.as_ref()).await.unwrap().removed, 1);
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

fn handed(socket: &std::path::Path) -> crate::Handed {
    crate::Handed {
        socket: socket.display().to_string(),
        owner: "aws/aws.shop".into(),
        host_name: "aws.shop.doze".into(),
    }
}

#[tokio::test]
async fn inside_doze_the_handed_engine_is_used_and_its_owner_labels_the_containers() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    let c = Containers::new(Settings {
        instance: "aws".into(),
        scope: "abc123".into(),
        handed: Some(handed(fake.socket())),
        ..Settings::default()
    });
    assert!(c.uses_handed());
    let status = c.status();
    assert_eq!(status["handed"], true);
    assert_eq!(status["socket"], fake.socket().display().to_string());
    let e = c.engine().await.unwrap();
    assert_eq!(e.about().socket, fake.socket());
    assert_eq!(
        c.owner(),
        "aws/aws.shop",
        "doze's owner, not aws/<instance>"
    );
    assert_eq!(c.labels()[OWNER_LABEL], "aws/aws.shop");
    assert_eq!(c.labels()[SCOPE_LABEL], "abc123");
    // A sweep finds an earlier run's container by doze's owner, and leaves one labelled the standalone way.
    let mut earlier = c.owner_labels();
    earlier.insert(crate::RUN_LABEL.to_owned(), "1-1".to_owned());
    let left_by_crash = fake.add_stopped(&earlier);
    let old_style = fake.add_stopped(&BTreeMap::from([
        (OWNER_LABEL.to_owned(), "aws/aws".to_owned()),
        (SCOPE_LABEL.to_owned(), "abc123".to_owned()),
    ]));
    assert_eq!(c.sweep(e.as_ref()).await.unwrap().removed, 1);
    assert!(!fake.containers().contains_key(&left_by_crash));
    assert!(fake.containers().contains_key(&old_style));
    // The name does not resolve here, so containers reach the gateway by the engine's name for this machine.
    assert_eq!(c.gateway_for(e.about()).await, None);
}

#[tokio::test]
async fn a_socket_the_user_named_wins_over_the_handed_engine() {
    let dir = tempfile::tempdir().unwrap();
    let (u, d) = (dir.path().join("users"), dir.path().join("dozes"));
    std::fs::create_dir_all(&u).unwrap();
    std::fs::create_dir_all(&d).unwrap();
    let users = FakeEngine::start(&u).unwrap();
    let dozes = FakeEngine::start(&d).unwrap();
    let c = Containers::new(Settings {
        socket: users.socket().display().to_string(),
        instance: "aws".into(),
        handed: Some(handed(dozes.socket())),
        advertised: "http://aws.shop.doze:4566".into(),
        ..Settings::default()
    });
    assert!(!c.uses_handed());
    assert_eq!(c.status()["handed"], false);
    let e = c.engine().await.unwrap();
    assert_eq!(e.about().socket, users.socket());
    assert!(
        dozes.requests().is_empty(),
        "doze's engine is not contacted"
    );
    assert_eq!(
        c.owner(),
        "aws/aws.shop",
        "the owner is the same on any engine"
    );
    assert_eq!(
        c.gateway_for(e.about()).await,
        None,
        "another engine does not carry .doze names"
    );
}

#[tokio::test]
async fn with_nothing_handed_the_engine_is_found_as_standalone() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    let c = Containers::new(Settings {
        handed: None,
        ..settings(fake.socket())
    });
    assert!(!c.uses_handed());
    assert_eq!(c.owner(), "aws/local");
    assert_eq!(c.status()["handed"], false);
    assert!(c.engine().await.is_ok());
    // An owner with no socket (doze handed a TCP address): the engine is found as standalone, the owner is doze's.
    let c = Containers::new(Settings {
        handed: Some(crate::Handed {
            socket: String::new(),
            ..handed(fake.socket())
        }),
        ..settings(fake.socket())
    });
    assert!(!c.uses_handed());
    assert_eq!(c.owner(), "aws/aws.shop");
}

#[tokio::test]
async fn a_handed_engine_that_does_not_answer_is_said_and_nothing_else_is_tried() {
    let c = Containers::new(Settings {
        handed: Some(handed(std::path::Path::new(
            "/nonexistent/doze-test/run/docker.sock",
        ))),
        ..Settings::default()
    });
    let e = c.engine().await.unwrap_err();
    let NoEngine::Tried(tried) = &e else {
        panic!("{e:?}")
    };
    assert_eq!(tried.len(), 1);
    let text = e.to_string();
    assert!(text.contains("doze's built-in engine"), "{text}");
    assert!(text.contains("doze containers status"), "{text}");
}

#[tokio::test]
async fn a_container_on_a_network_has_its_ports_health_and_address_and_an_archive_loads() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::start(dir.path()).unwrap();
    fake.add_image("local/svc:1", sh_image("sleep 5"));
    let e = connect_at(fake.socket()).await.unwrap();
    e.network_create("cluster", &BTreeMap::new()).await.unwrap();
    let again = e
        .network_create("cluster", &BTreeMap::new())
        .await
        .unwrap_err();
    assert_eq!(again.status, 409);
    let id = e
        .create(&Create {
            image: "local/svc:1".into(),
            network: Some("cluster".into()),
            aliases: vec!["api".into()],
            ports: vec![crate::PortMap {
                container: 8080,
                host: None,
                protocol: "tcp".into(),
            }],
            health: Some(crate::Health {
                test: vec!["CMD-SHELL".into(), "true".into()],
                interval_secs: 1,
                timeout_secs: 1,
                retries: 1,
                start_period_secs: 0,
            }),
            ..Create::default()
        })
        .await
        .unwrap();
    let body = fake.containers()[&id].clone();
    assert_eq!(body["HostConfig"]["NetworkMode"], "cluster");
    assert_eq!(
        body["HostConfig"]["PortBindings"]["8080/tcp"][0]["HostIp"],
        "127.0.0.1"
    );
    assert_eq!(body["Healthcheck"]["Interval"], 1_000_000_000_i64);
    let seen = fake.network_named("cluster").unwrap();
    assert_eq!(
        seen["Connected"][0]["EndpointConfig"]["Aliases"],
        serde_json::json!(["api"])
    );
    e.start(&id).await.unwrap();
    let i = e.inspect(&id).await.unwrap().unwrap();
    assert_eq!(i.ports, vec![(8080, 8080, "tcp".to_owned())]);
    assert_eq!(i.health.as_deref(), Some("healthy"));
    assert!(i.address.is_some());
    e.remove(&id).await.unwrap();

    // An archive as `docker save` writes it: manifest.json names the image and its config.
    let config = br#"{"architecture":"arm64","os":"linux","config":{"Entrypoint":["/bin/true"]}}"#;
    let manifest = br#"[{"Config":"blobs/sha256/c","RepoTags":["loaded/app:v1"],"Layers":[]}]"#;
    let mut tar = Vec::new();
    for (name, bytes) in [
        ("blobs/sha256/c", &config[..]),
        ("manifest.json", &manifest[..]),
    ] {
        let mut h = [0_u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        let size = format!("{:011o}\0", bytes.len());
        h[124..136].copy_from_slice(size.as_bytes());
        tar.extend_from_slice(&h);
        tar.extend_from_slice(bytes);
        tar.resize(tar.len().div_ceil(512) * 512, 0);
    }
    tar.extend_from_slice(&[0; 1024]);
    let file = dir.path().join("image.tar");
    std::fs::write(&file, &tar).unwrap();
    e.load(&file).await.unwrap();
    assert!(fake.has_image("loaded/app:v1"));
}

#[test]
fn only_dozes_own_engine_in_a_vm_is_given_a_doze_name() {
    use crate::handed::Names;
    let about = |kind: Kind, route: HostRoute| crate::About {
        kind,
        version: String::new(),
        api_version: String::new(),
        os: String::new(),
        arch: String::new(),
        socket: PathBuf::new(),
        route,
    };
    let vm = || HostRoute::Name("host.docker.internal".into());
    let found = Containers::new(Settings::default());
    assert_eq!(
        found.names(&about(Kind::DozeContainers, vm())),
        Names::Found
    );
    for other in [
        Kind::Colima,
        Kind::DockerDesktop,
        Kind::OrbStack,
        Kind::Podman,
        Kind::Docker,
    ] {
        assert_eq!(found.names(&about(other, vm())), Names::Not, "{other:?}");
    }
    assert_eq!(
        found.names(&about(Kind::DozeContainers, HostRoute::HostNetwork)),
        Names::Not
    );
    let inside = Containers::new(Settings {
        handed: Some(handed(std::path::Path::new("/run/docker.sock"))),
        ..Settings::default()
    });
    assert_eq!(
        inside.names(&about(Kind::DozeContainers, vm())),
        Names::Handed("aws.shop.doze")
    );
}
