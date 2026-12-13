//! A fake Docker Engine API on a Unix socket, for tests: images are names in a table, and a container is a host process run with
//! the container's entry point, command and environment (`host.docker.internal` and `host.containers.internal` in it read as
//! `127.0.0.1`, as the engine's VM would carry them to this machine). Its output is served as framed logs. Every request is
//! recorded, so a test can say what was asked of the engine.

mod more;
mod registry;
mod run;

pub use self::registry::FakeRegistry;

use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::UnixListener;

use self::run::Boxed;

type Body = BoxBody<Bytes, Infallible>;

/// An image the fake has, or will have once pulled.
#[derive(Clone, Debug)]
pub struct FakeImage {
    /// Its architecture (`arm64`, `amd64`).
    pub arch: String,
    /// Its entry point: the host program (and arguments) its containers run.
    pub entrypoint: Vec<String>,
}

#[derive(Debug, Default)]
struct State {
    images: HashMap<String, FakeImage>,
    pullable: HashMap<String, FakeImage>,
    containers: HashMap<String, Arc<Boxed>>,
    networks: HashMap<String, Value>,
    requests: Vec<String>,
    next: u64,
}

/// The fake engine, serving until dropped.
#[derive(Debug)]
pub struct FakeEngine {
    socket: PathBuf,
    state: Arc<Mutex<State>>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for FakeEngine {
    fn drop(&mut self) {
        self.server.abort();
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        for c in state.containers.values() {
            c.kill();
        }
    }
}

impl FakeEngine {
    /// Serves on `dir/docker.sock`.
    ///
    /// # Errors
    /// The socket cannot be bound.
    pub fn start(dir: &Path) -> std::io::Result<Self> {
        let socket = dir.join("docker.sock");
        let listener = UnixListener::bind(&socket)?;
        let state = Arc::new(Mutex::new(State::default()));
        let shared = Arc::clone(&state);
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let state = Arc::clone(&shared);
                tokio::spawn(async move {
                    let service = hyper::service::service_fn(move |req| {
                        let state = Arc::clone(&state);
                        async move { Ok::<_, Infallible>(route(&state, req).await) }
                    });
                    drop(
                        hyper::server::conn::http1::Builder::new()
                            .serve_connection(TokioIo::new(stream), service)
                            .await,
                    );
                });
            }
        });
        Ok(Self {
            socket,
            state,
            server,
        })
    }

    /// The socket it serves on.
    #[must_use]
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Adds an image as if it had been built here.
    pub fn add_image(&self, reference: &str, image: FakeImage) {
        self.with(|s| s.images.insert(reference.to_owned(), image));
    }

    /// Makes an image pullable under `reference` (`repo:tag`).
    pub fn add_pullable(&self, reference: &str, image: FakeImage) {
        self.with(|s| s.pullable.insert(reference.to_owned(), image));
    }

    /// Whether the engine has the image now.
    #[must_use]
    pub fn has_image(&self, reference: &str) -> bool {
        self.with(|s| s.images.contains_key(reference))
    }

    /// Every request so far, as `METHOD /path?query`.
    #[must_use]
    pub fn requests(&self) -> Vec<String> {
        self.with(|s| s.requests.clone())
    }

    /// The containers there are, with their create body.
    #[must_use]
    pub fn containers(&self) -> BTreeMap<String, Value> {
        self.with(|s| {
            s.containers
                .iter()
                .map(|(id, c)| (id.clone(), c.create.clone()))
                .collect()
        })
    }

    /// The ids of the containers whose process runs.
    #[must_use]
    pub fn running(&self) -> Vec<String> {
        self.with(|s| {
            s.containers
                .iter()
                .filter(|(_, c)| c.is_running())
                .map(|(id, _)| id.clone())
                .collect()
        })
    }

    /// Adds a container that is not running, as one left by an earlier server would be.
    pub fn add_stopped(&self, labels: &BTreeMap<String, String>) -> String {
        self.with(|s| {
            s.next += 1;
            let id = format!("{:064x}", s.next);
            let create = json!({"Image": "left", "Labels": labels});
            s.containers
                .insert(id.clone(), Arc::new(Boxed::stopped(create)));
            id
        })
    }
}

fn reply(status: StatusCode, body: Value) -> Response<Body> {
    let mut r = Response::new(Full::new(Bytes::from(body.to_string())).boxed());
    *r.status_mut() = status;
    r
}

fn missing(what: &str) -> Response<Body> {
    reply(
        StatusCode::NOT_FOUND,
        json!({"message": format!("No such {what}")}),
    )
}

fn query(req: &Request<Incoming>) -> HashMap<String, String> {
    req.uri()
        .query()
        .unwrap_or_default()
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| {
            let v = aws_core::uri::decode_str(v)
                .map(|c| c.into_owned())
                .unwrap_or_default();
            (k.to_owned(), v)
        })
        .collect()
}

async fn route(state: &Arc<Mutex<State>>, req: Request<Incoming>) -> Response<Body> {
    let path = req.uri().path().to_owned();
    let line = format!("{} {}", req.method(), req.uri());
    state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .requests
        .push(line);
    let q = query(&req);
    let method = req.method().clone();
    let raw = req
        .into_body()
        .collect()
        .await
        .map(http_body_util::Collected::to_bytes)
        .unwrap_or_default();
    let body: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method, parts.as_slice()) {
        (Method::GET, ["_ping"]) => Response::new(Full::new(Bytes::from_static(b"OK")).boxed()),
        (Method::GET, ["version"]) => reply(StatusCode::OK, version()),
        (Method::GET, ["info"]) => reply(
            StatusCode::OK,
            json!({"OperatingSystem": "fake", "SecurityOptions": []}),
        ),
        (Method::GET, ["images", .., "json"]) => image(state, &path),
        (Method::POST, ["images", "create"]) => pull(state, &q),
        (Method::POST, ["images", "load"]) => more::load(state, &raw),
        (Method::POST, ["containers", "create"]) => create(state, body, &q),
        (Method::GET, ["containers", "json"]) => list(state, &q),
        (m, ["containers", id, rest @ ..]) => run::container(state, m, id, rest).await,
        (Method::POST, ["networks", "create"]) => network_create(state, body),
        (Method::POST, ["networks", id, "connect"]) => network_connect(state, id, body),
        (Method::DELETE, ["networks", id]) => {
            // By id or by name, as Docker Engine takes either.
            let mut s = state.lock().unwrap_or_else(PoisonError::into_inner);
            let key = s
                .networks
                .iter()
                .find(|(k, n)| {
                    k.as_str() == *id
                        || n.pointer("/Create/Name").and_then(Value::as_str) == Some(*id)
                })
                .map(|(k, _)| k.clone());
            let gone = key.and_then(|k| s.networks.remove(&k));
            drop(s);
            gone.map_or_else(
                || missing("network"),
                |_| reply(StatusCode::NO_CONTENT, Value::Null),
            )
        }
        _ => missing("route"),
    }
}

fn version() -> Value {
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "amd64"
    };
    json!({"Version": "fake", "ApiVersion": "1.54", "Os": "linux", "Arch": arch,
        "Platform": {"Name": "fake engine"}, "Components": [{"Name": "Engine"}]})
}

fn image(state: &Arc<Mutex<State>>, path: &str) -> Response<Body> {
    let name = path
        .trim_start_matches("/images/")
        .trim_end_matches("/json");
    let s = state.lock().unwrap_or_else(PoisonError::into_inner);
    match s.images.get(name) {
        Some(i) => reply(
            StatusCode::OK,
            json!({"Id": format!("sha256:{name}"), "Os": "linux", "Architecture": i.arch}),
        ),
        None => missing(&format!("image: {name}")),
    }
}

fn pull(state: &Arc<Mutex<State>>, q: &HashMap<String, String>) -> Response<Body> {
    let from = q.get("fromImage").cloned().unwrap_or_default();
    let tag = q.get("tag").cloned().unwrap_or_default();
    let reference = if tag.starts_with("sha256:") {
        format!("{from}@{tag}")
    } else {
        format!("{from}:{tag}")
    };
    let mut s = state.lock().unwrap_or_else(PoisonError::into_inner);
    match s.pullable.get(&reference).cloned() {
        Some(i) => {
            s.images.insert(reference.clone(), i);
            let lines = format!(
                "{}\n{}\n",
                json!({"status": "Pulling from fake"}),
                json!({"status": format!("Downloaded newer image for {reference}")})
            );
            Response::new(Full::new(Bytes::from(lines)).boxed())
        }
        None => reply(
            StatusCode::NOT_FOUND,
            json!({"message": format!("pull access denied for {from}, repository does not exist")}),
        ),
    }
}

fn create(state: &Arc<Mutex<State>>, body: Value, q: &HashMap<String, String>) -> Response<Body> {
    let image = body
        .get("Image")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut s = state.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(found) = s.images.get(&image).cloned() else {
        return missing(&format!("image: {image}"));
    };
    if let Some(p) = q.get("platform")
        && !p.ends_with(&found.arch)
    {
        return reply(
            StatusCode::NOT_FOUND,
            json!({"message": format!("image with reference {image} was found but does not match the specified platform: wanted {p}")}),
        );
    }
    s.next += 1;
    let id = format!("{:064x}", s.next);
    connect_at_create(&mut s, &id, &body);
    let n = s.next;
    s.containers
        .insert(id.clone(), Arc::new(Boxed::new(body, found, n)));
    reply(StatusCode::CREATED, json!({"Id": id, "Warnings": []}))
}

fn list(state: &Arc<Mutex<State>>, q: &HashMap<String, String>) -> Response<Body> {
    let filters: Value = q
        .get("filters")
        .and_then(|f| serde_json::from_str(f).ok())
        .unwrap_or(Value::Null);
    let wanted: Vec<(String, String)> = filters
        .get("label")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|l| {
                    l.as_str()?
                        .split_once('=')
                        .map(|(k, v)| (k.to_owned(), v.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();
    let s = state.lock().unwrap_or_else(PoisonError::into_inner);
    let ids: Vec<Value> = s
        .containers
        .iter()
        .filter(|(_, c)| wanted.iter().all(|(k, v)| c.label(k) == Some(v.as_str())))
        .map(|(id, _)| json!({"Id": id}))
        .collect();
    reply(StatusCode::OK, Value::Array(ids))
}

fn network_create(state: &Arc<Mutex<State>>, body: Value) -> Response<Body> {
    let mut s = state.lock().unwrap_or_else(PoisonError::into_inner);
    let name = body.get("Name").cloned().unwrap_or(Value::Null);
    if s.networks
        .values()
        .any(|n| n.pointer("/Create/Name") == Some(&name))
    {
        return reply(
            StatusCode::CONFLICT,
            json!({"message": format!("network with name {name} already exists")}),
        );
    }
    s.next += 1;
    let id = format!("net{}", s.next);
    s.networks
        .insert(id.clone(), json!({"Create": body, "Connected": []}));
    reply(StatusCode::CREATED, json!({"Id": id}))
}

fn network_connect(state: &Arc<Mutex<State>>, id: &str, body: Value) -> Response<Body> {
    let mut s = state.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(net) = s.networks.get_mut(id) else {
        return missing("network");
    };
    if let Some(list) = net.get_mut("Connected").and_then(Value::as_array_mut) {
        list.push(body);
    }
    reply(StatusCode::OK, Value::Null)
}

/// A container created on a network (`HostConfig.NetworkMode`, its name or id) is connected to it under its aliases.
fn connect_at_create(s: &mut State, id: &str, body: &Value) {
    let Some(mode) = body
        .pointer("/HostConfig/NetworkMode")
        .and_then(Value::as_str)
    else {
        return;
    };
    let aliases = body
        .pointer(&format!("/NetworkingConfig/EndpointsConfig/{mode}/Aliases"))
        .cloned()
        .unwrap_or_else(|| json!([]));
    let net = s.networks.iter_mut().find(|(k, n)| {
        k.as_str() == mode || n.pointer("/Create/Name").and_then(Value::as_str) == Some(mode)
    });
    if let Some(list) = net
        .and_then(|(_, n)| n.get_mut("Connected"))
        .and_then(Value::as_array_mut)
    {
        list.push(json!({"Container": id, "EndpointConfig": {"Aliases": aliases}}));
    }
}

impl FakeEngine {
    /// The network named `name` (as created), with the containers connected to it.
    #[must_use]
    pub fn network_named(&self, name: &str) -> Option<Value> {
        self.with(|s| {
            s.networks
                .values()
                .find(|n| n.pointer("/Create/Name").and_then(Value::as_str) == Some(name))
                .cloned()
        })
    }

    /// What a network was created with and the containers connected to it (with their aliases).
    #[must_use]
    pub fn network(&self, id: &str) -> Option<Value> {
        self.with(|s| s.networks.get(id).cloned())
    }
}
