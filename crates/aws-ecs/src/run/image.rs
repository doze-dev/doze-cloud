//! A task's images, made ready on the engine before any of its containers is created, as `aws_containers::ready` makes every
//! image ready (the engine's own, then doze-cloud's ECR as an archive, then a pull), in ECS's words.

use std::path::Path;
use std::sync::Arc;

use aws_containers::{Engine, Images, Ready, Unready};

/// What a reference is run as once ready: the reference itself, or the name an archive gave it (an image named by digest).
pub(crate) async fn ready(
    engine: &dyn Engine,
    images: Option<&Arc<dyn Images>>,
    reference: &str,
    platform: &str,
    scratch: &Path,
) -> Result<String, String> {
    let name = engine.about().kind.name();
    let archive = scratch.join(format!(
        "{}.tar",
        crate::tasks::new_id().map_err(|e| e.to_string())?
    ));
    match aws_containers::ready(engine, images, reference, Some(platform), &archive).await {
        Ok(ready) => {
            match &ready {
                Ready::Loaded(_) => {
                    tracing::info!("ecs: {reference} loaded into {name} from doze-cloud's ECR");
                }
                Ready::Pulled => tracing::info!("ecs: pulled {reference} into {name}"),
                Ready::Had(_) => {}
            }
            Ok(ready.run_as(reference))
        }
        Err(Unready::Engine(e)) => Err(format!("{name} did not answer: {e}")),
        Err(Unready::NotPushed) => Err(format!(
            "{reference} is not in doze-cloud's ECR (push it there first, or build it locally under that name) and {name} does not have it"
        )),
        Err(Unready::Load(e)) => Err(format!(
            "loading {reference} from doze-cloud's ECR into {name} failed: {e}"
        )),
        Err(Unready::Pull(e)) => Err(format!(
            "pull image manifest has been retried 1 time(s): {reference}: {e}"
        )),
    }
}
