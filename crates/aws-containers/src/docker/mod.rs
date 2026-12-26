//! The engine interface over the Docker Engine API, on a Unix socket. Paths are unversioned, so the engine answers in the newest
//! version it speaks; every engine listed in `find.rs` serves them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use bytes::Bytes;
use http::Method;
use serde_json::{Value, json};

use self::body::{
    create_body, found, inspect_of, joined_of, json_of, labels_filter, networks_of, pull_line,
    registry_auth, volumes_of,
};
use self::who::{about, text};
use crate::api::{
    About, Auth, Create, Engine, Error, Fut, ImageInfo, Inspect, LogStream, Network, Output,
    Source, Volume,
};
use crate::frames::Decoder;
use crate::http::{Client, Payload, Streamed, feed, q};

mod body;
mod who;

/// How long a pull may take before it is given up.
const PULL_TIMEOUT: Duration = Duration::from_secs(600);

/// An engine that speaks the Docker Engine API.
#[derive(Debug)]
pub struct Docker {
    client: Client,
    about: About,
}

impl Docker {
    /// Connects to the engine on `socket`: it is pinged and asked what it is.
    ///
    /// # Errors
    /// Nothing answers there, or what answers is not a Docker Engine API.
    pub async fn connect(socket: &Path) -> Result<Self, Error> {
        let client = Client::new(socket);
        let ping = client.call(Method::GET, "/_ping", None).await?;
        if ping.as_ref() != b"OK" {
            return Err(Error::transport(format!(
                "{} answered /_ping with {:?}, not OK: not a Docker Engine API",
                socket.display(),
                String::from_utf8_lossy(&ping)
            )));
        }
        let version = json_of(&client.call(Method::GET, "/version", None).await?);
        let info = json_of(&client.call(Method::GET, "/info", None).await?);
        let about = about(socket, &version, &info);
        Ok(Self { client, about })
    }

    async fn json(&self, method: Method, uri: &str, body: Option<&Value>) -> Result<Value, Error> {
        Ok(json_of(&self.client.call(method, uri, body).await?))
    }

    async fn pull_now(
        &self,
        reference: &str,
        platform: Option<&str>,
        auth: Option<&Auth>,
    ) -> Result<(), Error> {
        let (repo, tag) = crate::reference::pull_parts(reference);
        let mut uri = format!("/images/create?fromImage={}&tag={}", q(&repo), q(&tag));
        if let Some(p) = platform {
            uri.push_str(&format!("&platform={}", q(p)));
        }
        let headers: Vec<(&'static str, String)> = auth
            .map(|a| vec![("x-registry-auth", registry_auth(a))])
            .unwrap_or_default();
        let mut s = self
            .client
            .open(Method::POST, &uri, Payload::Json(None), &headers)
            .await?;
        // The answer is a line of JSON per step; a failure is a line with `error`, under a 200.
        let mut rest = Vec::new();
        while let Some(chunk) = s.chunk().await {
            rest.extend_from_slice(&chunk?);
            while let Some(at) = rest.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = rest.drain(..=at).collect();
                pull_line(&line)?;
            }
        }
        pull_line(&rest)
    }
}

impl Engine for Docker {
    fn about(&self) -> &About {
        &self.about
    }

    fn image(&self, reference: &str) -> Fut<'_, Option<ImageInfo>> {
        let uri = format!("/images/{reference}/json");
        Box::pin(async move {
            let v = found(self.json(Method::GET, &uri, None).await)?;
            Ok(v.map(|v| ImageInfo {
                id: text(&v, &["Id"]).to_owned(),
                os: text(&v, &["Os"]).to_owned(),
                arch: text(&v, &["Architecture"]).to_owned(),
            }))
        })
    }

    fn pull(&self, reference: &str, platform: Option<&str>, auth: Option<&Auth>) -> Fut<'_, ()> {
        let (reference, platform, auth) = (
            reference.to_owned(),
            platform.map(str::to_owned),
            auth.cloned(),
        );
        Box::pin(async move {
            tokio::time::timeout(
                PULL_TIMEOUT,
                self.pull_now(&reference, platform.as_deref(), auth.as_ref()),
            )
            .await
            .map_err(|_| {
                Error::transport(format!("pulling {reference} took more than 10 minutes"))
            })?
        })
    }

    fn create(&self, spec: &Create) -> Fut<'_, String> {
        let mut uri = "/containers/create".to_owned();
        let mut sep = '?';
        if let Some(n) = &spec.name {
            uri.push_str(&format!("{sep}name={}", q(n)));
            sep = '&';
        }
        if let Some(p) = &spec.platform {
            uri.push_str(&format!("{sep}platform={}", q(p)));
        }
        let body = create_body(spec);
        Box::pin(async move {
            let v = self.json(Method::POST, &uri, Some(&body)).await?;
            let id = text(&v, &["Id"]).to_owned();
            if id.is_empty() {
                return Err(Error::transport(
                    "the engine created a container and gave no id",
                ));
            }
            Ok(id)
        })
    }

    fn start(&self, id: &str) -> Fut<'_, ()> {
        let uri = format!("/containers/{id}/start");
        Box::pin(async move { self.client.call(Method::POST, &uri, None).await.map(drop) })
    }

    fn stop(&self, id: &str, grace_secs: u32) -> Fut<'_, ()> {
        let uri = format!("/containers/{id}/stop?t={grace_secs}");
        // The engine answers once the container has ended: the grace, then the kill, may take longer than an ordinary call.
        let limit = Duration::from_secs(u64::from(grace_secs) + 30);
        Box::pin(async move {
            let stopped = async {
                let mut s = self
                    .client
                    .open(Method::POST, &uri, Payload::Json(None), &[])
                    .await?;
                while let Some(c) = s.chunk().await {
                    c?;
                }
                Ok(())
            };
            match tokio::time::timeout(limit, stopped).await {
                Ok(r) => found(r).map(drop),
                Err(_) => Err(Error::transport(format!(
                    "{uri}: the engine did not answer in {} s",
                    limit.as_secs()
                ))),
            }
        })
    }

    fn remove(&self, id: &str) -> Fut<'_, ()> {
        let uri = format!("/containers/{id}?force=true&v=true");
        Box::pin(async move { found(self.client.call(Method::DELETE, &uri, None).await).map(drop) })
    }

    fn logs(&self, id: &str) -> Fut<'_, LogStream> {
        let uri = format!("/containers/{id}/logs?follow=true&stdout=true&stderr=true");
        Box::pin(async move {
            let s = self
                .client
                .open(Method::GET, &uri, Payload::Json(None), &[])
                .await?;
            Ok(LogStream(Box::new(Logs {
                body: s,
                decoder: Decoder::default(),
                ready: std::collections::VecDeque::new(),
            })))
        })
    }

    fn wait(&self, id: &str) -> Fut<'_, i64> {
        let uri = format!("/containers/{id}/wait");
        Box::pin(async move {
            let mut s = self
                .client
                .open(Method::POST, &uri, Payload::Json(None), &[])
                .await?;
            let mut all = Vec::new();
            while let Some(c) = s.chunk().await {
                all.extend_from_slice(&c?);
            }
            let v = json_of(&all);
            Ok(v.get("StatusCode").and_then(Value::as_i64).unwrap_or(-1))
        })
    }

    fn inspect(&self, id: &str) -> Fut<'_, Option<Inspect>> {
        let uri = format!("/containers/{id}/json");
        Box::pin(async move {
            Ok(found(self.json(Method::GET, &uri, None).await)?.map(|v| inspect_of(&v)))
        })
    }

    fn list(&self, labels: &BTreeMap<String, String>) -> Fut<'_, Vec<String>> {
        let uri = format!(
            "/containers/json?all=true&filters={}",
            labels_filter(labels)
        );
        Box::pin(async move {
            let v = self.json(Method::GET, &uri, None).await?;
            Ok(v.as_array()
                .map(|a| {
                    a.iter()
                        .map(|c| text(c, &["Id"]).to_owned())
                        .filter(|i| !i.is_empty())
                        .collect()
                })
                .unwrap_or_default())
        })
    }

    fn network_create(&self, name: &str, labels: &BTreeMap<String, String>) -> Fut<'_, String> {
        let body = json!({"Name": name, "Labels": labels, "CheckDuplicate": true});
        Box::pin(async move {
            let v = self
                .json(Method::POST, "/networks/create", Some(&body))
                .await?;
            Ok(text(&v, &["Id"]).to_owned())
        })
    }

    fn network_connect(&self, network: &str, id: &str, aliases: &[String]) -> Fut<'_, ()> {
        let uri = format!("/networks/{network}/connect");
        let body = json!({"Container": id, "EndpointConfig": {"Aliases": aliases}});
        Box::pin(async move {
            self.client
                .call(Method::POST, &uri, Some(&body))
                .await
                .map(drop)
        })
    }

    fn networks(&self, labels: &BTreeMap<String, String>) -> Fut<'_, Vec<Network>> {
        let uri = format!("/networks?filters={}", labels_filter(labels));
        Box::pin(async move { Ok(networks_of(&self.json(Method::GET, &uri, None).await?)) })
    }

    fn networks_joined(&self) -> Fut<'_, BTreeSet<String>> {
        Box::pin(async move {
            let v = self
                .json(Method::GET, "/containers/json?all=true", None)
                .await?;
            Ok(joined_of(&v))
        })
    }

    fn network_remove(&self, network: &str) -> Fut<'_, ()> {
        let uri = format!("/networks/{network}");
        Box::pin(async move { found(self.client.call(Method::DELETE, &uri, None).await).map(drop) })
    }

    fn volume_create(&self, name: &str, labels: &BTreeMap<String, String>) -> Fut<'_, ()> {
        let body = json!({"Name": name, "Labels": labels});
        Box::pin(async move {
            self.client
                .call(Method::POST, "/volumes/create", Some(&body))
                .await
                .map(drop)
        })
    }

    fn volumes(&self, labels: &BTreeMap<String, String>) -> Fut<'_, Vec<Volume>> {
        let uri = format!("/volumes?filters={}", labels_filter(labels));
        Box::pin(async move { Ok(volumes_of(&self.json(Method::GET, &uri, None).await?)) })
    }

    fn volume_remove(&self, name: &str) -> Fut<'_, ()> {
        let uri = format!("/volumes/{name}");
        Box::pin(async move { found(self.client.call(Method::DELETE, &uri, None).await).map(drop) })
    }

    fn load(&self, archive: &Path) -> Fut<'_, ()> {
        let archive = archive.to_path_buf();
        Box::pin(async move {
            let rx = feed(&archive)
                .map_err(|e| Error::transport(format!("{}: {e}", archive.display())))?;
            let mut s = self
                .client
                .open(Method::POST, "/images/load?quiet=1", Payload::Fed(rx), &[])
                .await?;
            // As a pull: a line of JSON per step, a failure a line with `error` under a 200.
            let mut rest = Vec::new();
            while let Some(chunk) = s.chunk().await {
                rest.extend_from_slice(&chunk?);
                while let Some(at) = rest.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = rest.drain(..=at).collect();
                    pull_line(&line)?;
                }
            }
            pull_line(&rest)
        })
    }
}

/// A container's followed logs, cut into frames.
struct Logs {
    body: Streamed,
    decoder: Decoder,
    ready: std::collections::VecDeque<(Output, Bytes)>,
}

impl Source for Logs {
    fn next(&mut self) -> crate::api::Next<'_> {
        Box::pin(async move {
            loop {
                if let Some(piece) = self.ready.pop_front() {
                    return Some(piece);
                }
                let chunk = self.body.chunk().await?.ok()?;
                self.ready.extend(self.decoder.push(&chunk));
            }
        })
    }
}
