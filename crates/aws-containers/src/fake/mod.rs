//! A fake Docker Engine API on a Unix socket, for tests: images are names in a table, and a container is a host process run with
//! the container's entry point, command and environment (`host.docker.internal` and `host.containers.internal` in it read as
//! `127.0.0.1`, as the engine's VM would carry them to this machine). Its output is served as framed logs. Every request is
//! recorded, so a test can say what was asked of the engine.

mod registry;
mod run;
mod volumes;

pub use self::registry::FakeRegistry;

use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::io::Read;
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
    volumes: std::collections::BTreeMap<String, Value>,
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
        (Method::POST, ["images", "load"]) => load(state, &raw),
        (Method::POST, ["containers", "create"]) => create(state, body, &q),
        (Method::GET, ["containers", "json"]) => list(state, &q),
        (m, ["containers", id, rest @ ..]) => run::container(state, m, id, rest).await,
        (Method::GET, ["networks"]) => network_list(state, &q),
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
            if key.as_ref().is_some_and(|k| s.has_active(k)) {
                return reply(
                    StatusCode::FORBIDDEN,
                    json!({"message": format!("error while removing network: network {id} has active endpoints")}),
                );
            }
            let gone = key.and_then(|k| s.networks.remove(&k));
            drop(s);
            gone.map_or_else(
                || missing("network"),
                |_| reply(StatusCode::NO_CONTENT, Value::Null),
            )
        }
        (Method::GET, ["volumes"]) => volumes::list(state, &q),
        (Method::POST, ["volumes", "create"]) => volumes::create(state, &body),
        (Method::DELETE, ["volumes", name]) => volumes::remove(state, name),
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

/// The labels a listing's `filters` ask for.
fn wanted_labels(q: &HashMap<String, String>) -> Vec<(String, String)> {
    let filters: Value = q
        .get("filters")
        .and_then(|f| serde_json::from_str(f).ok())
        .unwrap_or(Value::Null);
    filters
        .get("label")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|l| {
            let (k, v) = l.as_str()?.split_once('=')?;
            Some((k.to_owned(), v.to_owned()))
        })
        .collect()
}

fn list(state: &Arc<Mutex<State>>, q: &HashMap<String, String>) -> Response<Body> {
    let wanted = wanted_labels(q);
    let s = state.lock().unwrap_or_else(PoisonError::into_inner);
    let ids: Vec<Value> = s
        .containers
        .iter()
        .filter(|(_, c)| wanted.iter().all(|(k, v)| c.label(k) == Some(v.as_str())))
        .map(|(id, c)| {
            let mode = c.create.pointer("/HostConfig/NetworkMode");
            let on: serde_json::Map<String, Value> = s
                .networks
                .iter()
                .filter(|(_, n)| connected(n, id))
                .map(|(k, n)| (name_of(n), json!({"NetworkID": k})))
                .collect();
            json!({"Id": id, "HostConfig": {"NetworkMode": mode}, "NetworkSettings": {"Networks": on}})
        })
        .collect();
    reply(StatusCode::OK, Value::Array(ids))
}

fn name_of(network: &Value) -> String {
    network
        .pointer("/Create/Name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// Whether `container` was connected to `network`.
fn connected(network: &Value, container: &str) -> bool {
    network
        .get("Connected")
        .and_then(Value::as_array)
        .is_some_and(|l| {
            l.iter()
                .any(|c| c.get("Container").and_then(Value::as_str) == Some(container))
        })
}

impl State {
    /// Whether a running container is on the network `id` (Docker Engine refuses to remove it then, and only then).
    fn has_active(&self, id: &str) -> bool {
        self.networks.get(id).is_some_and(|n| {
            self.containers
                .iter()
                .any(|(c, b)| b.is_running() && connected(n, c))
        })
    }
}

fn network_list(state: &Arc<Mutex<State>>, q: &HashMap<String, String>) -> Response<Body> {
    let wanted = wanted_labels(q);
    let s = state.lock().unwrap_or_else(PoisonError::into_inner);
    let found = s
        .networks
        .iter()
        .map(|(id, n)| json!({"Id": id, "Name": name_of(n), "Labels": n.pointer("/Create/Labels")}))
        .filter(|n| {
            wanted.iter().all(|(k, v)| {
                let label = n.get("Labels").and_then(|l| l.get(k));
                label.and_then(Value::as_str) == Some(v)
            })
        })
        .collect();
    reply(StatusCode::OK, Value::Array(found))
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

    /// The names of the networks there are.
    #[must_use]
    pub fn networks(&self) -> Vec<String> {
        let mut names: Vec<String> = self.with(|s| s.networks.values().map(name_of).collect());
        names.sort();
        names
    }

    /// What a network was created with and the containers connected to it (with their aliases).
    #[must_use]
    pub fn network(&self, id: &str) -> Option<Value> {
        self.with(|s| s.networks.get(id).cloned())
    }
}

/// `POST /images/load`: the archive's `manifest.json` names the images; each runs what its config's entry point (else command)
/// says.
fn load(state: &Arc<Mutex<State>>, archive: &Bytes) -> http::Response<Body> {
    let files = untar(archive);
    let get = |name: &str| {
        files
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, b)| b.as_slice())
    };
    let Some(manifest) = get("manifest.json").and_then(|m| serde_json::from_slice::<Value>(m).ok())
    else {
        return reply(
            StatusCode::BAD_REQUEST,
            json!({"message": "no manifest.json in the archive"}),
        );
    };
    let mut loaded = Vec::new();
    for image in manifest.as_array().into_iter().flatten() {
        let config: Value = image
            .get("Config")
            .and_then(Value::as_str)
            .and_then(get)
            .and_then(|c| serde_json::from_slice(c).ok())
            .unwrap_or(Value::Null);
        let strings = |k: &str| -> Vec<String> {
            config
                .pointer(&format!("/config/{k}"))
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut entrypoint = strings("Entrypoint");
        entrypoint.extend(strings("Cmd"));
        let arch = config
            .get("architecture")
            .and_then(Value::as_str)
            .unwrap_or("amd64")
            .to_owned();
        for tag in image
            .get("RepoTags")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let mut s = state.lock().unwrap_or_else(PoisonError::into_inner);
            s.images.insert(
                tag.to_owned(),
                FakeImage {
                    arch: arch.clone(),
                    entrypoint: entrypoint.clone(),
                },
            );
            loaded.push(tag.to_owned());
        }
    }
    let lines: String = loaded
        .iter()
        .map(|t| format!("{}\n", json!({"stream": format!("Loaded image: {t}\n")})))
        .collect();
    let mut r = http::Response::new(http_body_util::BodyExt::boxed(http_body_util::Full::new(
        Bytes::from(lines),
    )));
    *r.status_mut() = StatusCode::OK;
    r
}

/// The files of a ustar archive, by name.
fn untar(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(header) = bytes.get(at..at + 512) {
        if header.iter().all(|b| *b == 0) {
            break;
        }
        let name = String::from_utf8_lossy(header.get(..100).unwrap_or_default())
            .trim_end_matches('\0')
            .to_owned();
        let size_text = String::from_utf8_lossy(header.get(124..136).unwrap_or_default())
            .trim_matches(|c: char| c == '\0' || c == ' ')
            .to_owned();
        let size = usize::from_str_radix(&size_text, 8).unwrap_or(0);
        let mut body = Vec::new();
        drop(
            bytes
                .get(at + 512..at + 512 + size)
                .unwrap_or_default()
                .read_to_end(&mut body),
        );
        out.push((name, body));
        at += 512 + size.div_ceil(512) * 512;
    }
    out
}

/// What an inspect says of a created container's networks and ports: `HostPort` as asked, else the container port (a fake
/// container is a host process, listening on its own port); an address on its network.
fn network_settings(create: &Value, n: u64) -> Value {
    let mut ports = serde_json::Map::new();
    if let Some(b) = create
        .pointer("/HostConfig/PortBindings")
        .and_then(Value::as_object)
    {
        for (key, list) in b {
            let container = key.split('/').next().unwrap_or_default().to_owned();
            let bound: Vec<Value> = list
                .as_array()
                .into_iter()
                .flatten()
                .map(|x| {
                    let host = x
                        .get("HostPort")
                        .and_then(Value::as_str)
                        .filter(|h| !h.is_empty())
                        .unwrap_or(&container);
                    json!({"HostIp": "127.0.0.1", "HostPort": host})
                })
                .collect();
            ports.insert(key.clone(), Value::Array(bound));
        }
    }
    let mode = create
        .pointer("/HostConfig/NetworkMode")
        .and_then(Value::as_str)
        .unwrap_or("bridge");
    let networks = if mode.starts_with("container:") || mode == "none" {
        json!({})
    } else {
        json!({ mode: {"IPAddress": format!("10.89.{}.{}", n / 250, 2 + n % 250)} })
    };
    json!({"Ports": ports, "Networks": networks})
}

/// A health check's verdict, by running its command on this machine (`CMD-SHELL` under `/bin/sh -c`, `CMD` as a program).
async fn health(create: &Value) -> Option<&'static str> {
    let test: Vec<String> = create
        .pointer("/Healthcheck/Test")?
        .as_array()?
        .iter()
        .filter_map(|s| s.as_str().map(str::to_owned))
        .collect();
    let (kind, rest) = test.split_first()?;
    let mut cmd = match kind.as_str() {
        "CMD-SHELL" => {
            let mut c = tokio::process::Command::new("/bin/sh");
            c.arg("-c").arg(rest.join(" "));
            c
        }
        "CMD" => {
            let (program, args) = rest.split_first()?;
            let mut c = tokio::process::Command::new(program);
            c.args(args);
            c
        }
        _ => return None,
    };
    let ok = cmd
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .is_ok_and(|s| s.success());
    Some(if ok { "healthy" } else { "unhealthy" })
}
