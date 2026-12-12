//! The fake's images loaded from an archive (`POST /images/load`), its named networks, and what an inspect says of a container's
//! ports, address and health.

use std::io::Read;
use std::sync::{Arc, Mutex, PoisonError};

use bytes::Bytes;
use http::StatusCode;
use serde_json::{Value, json};

use super::{Body, FakeImage, State, reply};

/// `POST /images/load`: the archive's `manifest.json` names the images; each runs what its config's entry point (else command)
/// says.
pub(super) fn load(state: &Arc<Mutex<State>>, archive: &Bytes) -> http::Response<Body> {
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
pub(super) fn network_settings(create: &Value, n: u64) -> Value {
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
pub(super) async fn health(create: &Value) -> Option<&'static str> {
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
