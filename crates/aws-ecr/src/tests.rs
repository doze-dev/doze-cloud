//! ECR through its model and its registry: requests are decoded against the model as the gateway would and answered by the
//! service (actor, records on disk, content store); the registry is driven with `/v2/...` requests as a client sends them, on a
//! manual clock so token expiry and lifecycle ages can be reached.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::too_many_lines,
    clippy::too_many_arguments
)]

use std::sync::Arc;

use aws_testkit::{Harness, TempDir};
use aws_wire::service::{Service, Web, WebReply, WebRequest, WebSignature};
use doze_runtime::{Ctx, ManualClock, Tasks};
use serde_json::{Value, json};

use crate::Ecr;

mod collect;
mod control;
mod held_settings;
mod lifecycle;
mod put_image;
mod refusals;
mod registry;
mod reopen;
mod settings;

/// 2026-01-01 00:00:00 UTC.
pub(crate) const START: i64 = 1_767_225_600_000;
pub(crate) const ACCOUNT: &str = "000000000000";
pub(crate) const HOST: &str = "localhost:4566";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn ctx(dir: &std::path::Path, clock: Arc<ManualClock>) -> Arc<Ctx> {
    Arc::new(Ctx {
        dir: dir.to_path_buf(),
        idle: std::time::Duration::from_secs(300),
        tasks: Tasks::new(),
        clock,
        ext: None,
    })
}

/// ECR on a temporary directory and a manual clock.
pub(crate) struct World {
    pub(crate) ecr: Ecr,
    pub(crate) clock: Arc<ManualClock>,
    h: Harness<Ecr>,
    pub(crate) dir: TempDir,
}

/// A registry answer: status, headers (names lower-cased), body.
pub(crate) struct Got {
    pub(crate) status: u16,
    headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl Got {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// The registry error code, when it is a refusal.
    pub(crate) fn code(&self) -> String {
        self.json()
            .pointer("/errors/0/code")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }
}

impl World {
    pub(crate) fn new() -> Self {
        let dir = TempDir::new("ecr");
        let clock = Arc::new(ManualClock::at(START));
        let ecr = Ecr::new(ctx(&dir.path().join("ecr"), clock.clone()));
        let h = Harness::new(Ecr::new(ctx(&dir.path().join("unused"), clock.clone())));
        Self { ecr, clock, h, dir }
    }

    pub(crate) fn days(&self, n: i64) {
        self.clock.advance(n * DAY_MS);
    }

    pub(crate) async fn run(&self, op: &str, request: &Value) -> Result<Value, aws_wire::ApiError> {
        let ix = self.h.op(op);
        let call = self.h.call(ix, request)?;
        let out = self.ecr.call(call).await?;
        Ok(self.h.json(ix, &out))
    }

    pub(crate) async fn ok(&self, op: &str, request: Value) -> Value {
        self.run(op, &request)
            .await
            .unwrap_or_else(|e| panic!("{op}: {} {}", e.code, e.message))
    }

    pub(crate) async fn err(&self, op: &str, request: Value) -> String {
        let e = self
            .run(op, &request)
            .await
            .err()
            .unwrap_or_else(|| panic!("{op} answered"));
        e.code.to_string()
    }

    pub(crate) fn serves(&self, op: &str) -> bool {
        self.h.serves(op)
    }

    pub(crate) async fn create(&self, name: &str) -> Value {
        self.ok("CreateRepository", json!({"repositoryName": name}))
            .await
    }

    /// `Authorization` for a fresh login token.
    pub(crate) async fn login(&self) -> String {
        let got = self.ok("GetAuthorizationToken", json!({})).await;
        format!(
            "Basic {}",
            got["authorizationData"][0]["authorizationToken"]
                .as_str()
                .unwrap()
        )
    }

    /// A registry request at `host`.
    pub(crate) async fn at(
        &self,
        host: &str,
        method: &str,
        target: &str,
        auth: Option<&str>,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Got {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let mut all: Vec<(String, String)> = headers
            .iter()
            .map(|(k, v)| ((*k).to_lowercase(), (*v).to_owned()))
            .collect();
        if let Some(auth) = auth {
            all.push(("authorization".into(), auth.to_owned()));
        }
        assert!(
            self.ecr.owns(host, path),
            "{host}{path} is not the registry's"
        );
        let request = WebRequest {
            method: method.to_owned(),
            host: host.to_owned(),
            path: path.to_owned(),
            query: query.to_owned(),
            headers: all,
            body: bytes::Bytes::copy_from_slice(body),
            endpoint: format!("http://{host}"),
            signature: WebSignature::default(),
        };
        let WebReply {
            status,
            headers,
            body,
        } = self.ecr.serve(request).await;
        Got {
            status,
            headers,
            body: body.to_vec(),
        }
    }

    /// A registry request by path, to this account's registry in `us-east-1`.
    pub(crate) async fn v2(
        &self,
        method: &str,
        rest: &str,
        auth: Option<&str>,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Got {
        self.at(
            HOST,
            method,
            &format!("/v2/{ACCOUNT}/us-east-1/{rest}"),
            auth,
            headers,
            body,
        )
        .await
    }

    /// Pushes a blob whole; answers its digest.
    pub(crate) async fn blob(&self, auth: &str, repo: &str, bytes: &[u8]) -> String {
        let digest = doze_oci::Digest::of(bytes).to_string();
        let got = self
            .v2(
                "POST",
                &format!("{repo}/blobs/uploads/?digest={digest}"),
                Some(auth),
                &[],
                bytes,
            )
            .await;
        assert_eq!(
            got.status,
            201,
            "blob: {}",
            String::from_utf8_lossy(&got.body)
        );
        digest
    }

    /// An image manifest naming a config unique to `seed` and one layer.
    pub(crate) async fn manifest(&self, auth: &str, repo: &str, seed: &str) -> Vec<u8> {
        let config = json!({"architecture": "arm64", "os": "linux", "seed": seed})
            .to_string()
            .into_bytes();
        let layer = format!("layer of {seed}").into_bytes();
        let (c, l) = (
            self.blob(auth, repo, &config).await,
            self.blob(auth, repo, &layer).await,
        );
        json!({
            "schemaVersion": 2,
            "mediaType": doze_oci::OCI_MANIFEST,
            "config": {"mediaType": "application/vnd.oci.image.config.v1+json", "digest": c, "size": config.len()},
            "layers": [{"mediaType": "application/vnd.oci.image.layer.v1.tar+gzip", "digest": l, "size": layer.len()}],
        })
        .to_string()
        .into_bytes()
    }

    /// Pushes an image as `docker push` does (blobs, then the manifest under `reference`); answers the registry's answer.
    pub(crate) async fn push(
        &self,
        auth: &str,
        repo: &str,
        reference: &str,
        seed: &str,
    ) -> (Got, String) {
        let manifest = self.manifest(auth, repo, seed).await;
        let digest = doze_oci::Digest::of(&manifest).to_string();
        let got = self
            .v2(
                "PUT",
                &format!("{repo}/manifests/{reference}"),
                Some(auth),
                &[("Content-Type", doze_oci::OCI_MANIFEST)],
                &manifest,
            )
            .await;
        (got, digest)
    }
}
