//! A fake registry of this server's own (ECR's place, an [`Images`]): it holds images by reference and writes each as the archive
//! `docker save` writes (`manifest.json` and the image's config), which the fake engine loads.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::json;

use super::FakeImage;
use crate::{Archived, Images};

/// The fake registry. It owns every reference under its `host` prefix (`123456789012.dkr.ecr.us-east-1.amazonaws.com/`).
#[derive(Debug, Default)]
pub struct FakeRegistry {
    host: String,
    held: Mutex<BTreeMap<String, FakeImage>>,
    /// Each archive asked for, as `reference platform`.
    asked: Mutex<Vec<String>>,
}

impl FakeRegistry {
    /// A registry owning the references under `host`.
    #[must_use]
    pub fn new(host: &str) -> Arc<Self> {
        Arc::new(Self {
            host: host.to_owned(),
            ..Self::default()
        })
    }

    /// Holds `image` under `reference`, as a push would.
    pub fn push(&self, reference: &str, image: FakeImage) {
        lock(&self.held).insert(reference.to_owned(), image);
    }

    /// Each archive asked for, as `reference platform`.
    #[must_use]
    pub fn asked(&self) -> Vec<String> {
        lock(&self.asked).clone()
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Images for FakeRegistry {
    fn owns(&self, reference: &str) -> bool {
        reference.starts_with(&self.host)
    }

    fn archive<'a>(&'a self, reference: &'a str, platform: &'a str, out: &'a Path) -> Archived<'a> {
        Box::pin(async move {
            lock(&self.asked).push(format!("{reference} {platform}"));
            let Some(image) = lock(&self.held).get(reference).cloned() else {
                return Ok(None);
            };
            let config = json!({"architecture": image.arch, "os": "linux",
                "config": {"Entrypoint": image.entrypoint}});
            let manifest =
                json!([{"Config": "config.json", "RepoTags": [reference], "Layers": []}]);
            let mut tar = Vec::new();
            entry(&mut tar, "manifest.json", manifest.to_string().as_bytes());
            entry(&mut tar, "config.json", config.to_string().as_bytes());
            tar.resize(tar.len() + 1024, 0);
            tokio::fs::write(out, tar)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Some(reference.to_owned()))
        })
    }
}

/// One ustar entry: the name and size the fake engine's reader looks at, then the body padded to 512 bytes.
fn entry(tar: &mut Vec<u8>, name: &str, body: &[u8]) {
    let mut header = [0_u8; 512];
    for (at, b) in name.bytes().take(100).enumerate() {
        if let Some(slot) = header.get_mut(at) {
            *slot = b;
        }
    }
    let size = format!("{:011o}\0", body.len());
    for (at, b) in size.bytes().enumerate() {
        if let Some(slot) = header.get_mut(124 + at) {
            *slot = b;
        }
    }
    tar.extend_from_slice(&header);
    tar.extend_from_slice(body);
    tar.resize(tar.len().div_ceil(512) * 512, 0);
}
