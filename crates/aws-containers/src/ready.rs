//! An image made ready on the engine before a container is created from it, the same way for every service that runs one (an ECS
//! task's containers, a container-image Lambda function):
//!
//! - one the engine has under the exact reference is used as it is, so a locally built image wins;
//! - one of this server's own registry (ECR, an [`Images`]) is handed to the engine as an archive (`POST /images/load`), never
//!   over the network, which an engine in a VM could not reach without a trust step, and needs no login;
//! - any other is pulled (Docker Hub, `public.ecr.aws`, ...).
//!
//! Each service words the outcome in its own terms (ECS's `CannotPullContainerError`, Lambda's "cannot run").

use std::path::Path;
use std::sync::Arc;

use crate::{Engine, Error, ImageInfo, Images};

/// How the image came to be in the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ready {
    /// The engine had it under the reference.
    Had(ImageInfo),
    /// Loaded from this server's registry, under this name (the reference, or one the archive gave an image named by digest).
    Loaded(String),
    /// Pulled under the reference.
    Pulled,
}

impl Ready {
    /// The name a container is created from.
    #[must_use]
    pub fn run_as(&self, reference: &str) -> String {
        match self {
            Self::Loaded(name) => name.clone(),
            Self::Had(_) | Self::Pulled => reference.to_owned(),
        }
    }
}

/// Why the image could not be made ready.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unready {
    /// The engine did not answer when asked whether it had the image.
    Engine(Error),
    /// The reference is this server's registry's, which does not hold it, and the engine does not have it.
    NotPushed,
    /// The registry holds it, and writing or loading the archive failed.
    Load(String),
    /// Pulling failed.
    Pull(Error),
}

/// Makes `reference` ready on `engine`. `platform` (`linux/arm64`) is the one asked for, if any: an archive is written for it,
/// else for the engine's own architecture, and a pull asks for it. `archive` is a file the archive may be written to; it is
/// removed afterwards.
///
/// # Errors
/// [`Unready`]: what stopped it.
pub async fn ready(
    engine: &dyn Engine,
    images: Option<&Arc<dyn Images>>,
    reference: &str,
    platform: Option<&str>,
    archive: &Path,
) -> Result<Ready, Unready> {
    if let Some(have) = engine.image(reference).await.map_err(Unready::Engine)? {
        return Ok(Ready::Had(have));
    }
    if let Some(images) = images.filter(|i| i.owns(reference)) {
        let wanted = platform.map_or_else(|| engine_platform(&engine.about().arch), str::to_owned);
        if let Some(dir) = archive.parent() {
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|e| Unready::Load(format!("{}: {e}", dir.display())))?;
        }
        let loaded = match images.archive(reference, &wanted, archive).await {
            Ok(Some(name)) => engine
                .load(archive)
                .await
                .map(|()| Some(name))
                .map_err(|e| e.to_string()),
            Ok(None) => Ok(None),
            Err(e) => Err(e),
        };
        drop(tokio::fs::remove_file(archive).await);
        return match loaded {
            Ok(Some(name)) => Ok(Ready::Loaded(name)),
            Ok(None) => Err(Unready::NotPushed),
            Err(e) => Err(Unready::Load(e)),
        };
    }
    engine
        .pull(reference, platform, None)
        .await
        .map(|()| Ready::Pulled)
        .map_err(Unready::Pull)
}

/// `linux/arm64` or `linux/amd64` for an engine's architecture as it names it (`aarch64`, `x86_64`).
#[must_use]
pub fn engine_platform(arch: &str) -> String {
    let arch = match arch {
        "aarch64" | "arm64" => "arm64",
        _ => "amd64",
    };
    format!("linux/{arch}")
}
