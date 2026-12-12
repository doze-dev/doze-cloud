//! A task's images, made ready on the engine before any of its containers is created:
//!
//! - one the engine has under the exact reference is used as it is (a locally built image wins, as for Lambda);
//! - one pushed to doze-cloud's own ECR (an ECR reference in any form, `aws_ecr::uri::parse`) is handed to the engine as an
//!   archive (`POST /images/load`), never over the network, which an engine in a VM could not reach without a trust step;
//! - any other is pulled (Docker Hub, `public.ecr.aws`, ...).

use std::path::Path;
use std::sync::Arc;

use aws_containers::{Engine, Images};

/// What a reference is run as once ready: the reference itself, or the name an archive gave it (an image named by digest).
pub(crate) async fn ready(
    engine: &dyn Engine,
    images: Option<&Arc<dyn Images>>,
    reference: &str,
    platform: &str,
    scratch: &Path,
) -> Result<String, String> {
    let name = engine.about().kind.name();
    match engine.image(reference).await {
        Ok(Some(_)) => return Ok(reference.to_owned()),
        Ok(None) => {}
        Err(e) => return Err(format!("{name} did not answer: {e}")),
    }
    if let Some(images) = images {
        let file = scratch.join(format!("{}.tar", crate::tasks::new_id()));
        if let Err(e) = tokio::fs::create_dir_all(scratch).await {
            return Err(format!("{}: {e}", scratch.display()));
        }
        let held = images.archive(reference, platform, &file).await;
        let loaded = match held {
            Ok(Some(run_as)) => engine
                .load(&file)
                .await
                .map(|()| Some(run_as))
                .map_err(|e| e.to_string()),
            Ok(None) => Ok(None),
            Err(e) => Err(e),
        };
        drop(tokio::fs::remove_file(&file).await);
        match loaded {
            Ok(Some(run_as)) => {
                tracing::info!("ecs: {reference} loaded into {name} from doze-cloud's ECR");
                return Ok(run_as);
            }
            Ok(None) if images.owns(reference) => {
                return Err(format!(
                    "{reference} is not in doze-cloud's ECR (push it there first, or build it locally under that name) and {name} does not have it"
                ));
            }
            Ok(None) => {}
            Err(e) => {
                return Err(format!(
                    "loading {reference} from doze-cloud's ECR into {name} failed: {e}"
                ));
            }
        }
    }
    tracing::info!("ecs: pulling {reference} into {name}");
    engine
        .pull(reference, Some(platform), None)
        .await
        .map(|()| reference.to_owned())
        .map_err(|e| format!("pull image manifest has been retried 1 time(s): {reference}: {e}"))
}
