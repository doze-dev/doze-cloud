//! The services that run containers (ECS, Lambda's image functions) and keep their images (ECR): where they find their engine,
//! and what labels their containers carry.

use std::sync::Arc;

use aws_wire::service::Service;
use doze_runtime::Ctx;

use crate::config::Config;

/// Services by the name the gateway knows them by.
type Containerised = [(&'static str, Arc<dyn Service>); 2];

/// The services that run containers or keep their images: ECR and ECS (ECS, and Lambda's image functions, hand their engine the
/// images pushed to ECR), and ECS again, to be woken after a start.
pub(super) fn containerised(
    ctx: &impl Fn(&str) -> Arc<Ctx>,
    engine: &Arc<aws_containers::Containers>,
    lambda: &aws_lambda::Lambda,
) -> (Containerised, Arc<aws_ecs::Ecs>) {
    let ecr = Arc::new(aws_ecr::Ecr::new(ctx("ecr")));
    let ecs = Arc::new(aws_ecs::Ecs::new(ctx("ecs"), Arc::clone(engine)));
    ecs.set_images(ecr.clone());
    lambda.set_images(ecr.clone());
    (
        [("ecr", ecr), ("ecs", ecs.clone() as Arc<dyn Service>)],
        ecs,
    )
}

/// The server's one container engine handle, for Lambda's image functions and ECS's tasks (nothing is contacted until one runs):
/// one run label, one marker (`<data>/containers-used`, which takes in the ones Lambda and ECS kept apart before), one sweep.
pub(super) fn engine(cfg: &Config) -> Arc<aws_containers::Containers> {
    let data = cfg.data_dir();
    let engine = aws_containers::Containers::new(settings(cfg, &data));
    for older in ["lambda", "ecs"] {
        engine.adopt_marker(&data.join(older).join(MARKER));
    }
    Arc::new(engine)
}

/// The marker's name, in the data directory (and, before, in Lambda's and ECS's).
const MARKER: &str = "containers-used";

/// Where the engine is found, and the containers' labels: the instance doze names (`standalone` otherwise), and a scope made
/// from the data directory, so two servers never remove each other's containers.
fn settings(cfg: &Config, data: &std::path::Path) -> aws_containers::Settings {
    let instance = cfg.text("containers-instance");
    let canonical = std::fs::canonicalize(data).unwrap_or_else(|_| data.to_path_buf());
    // FNV-1a: a stable name for the directory, not a secret.
    let scope = canonical
        .to_string_lossy()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
    aws_containers::Settings {
        socket: cfg.text("containers-socket"),
        instance: if instance.trim().is_empty() {
            "standalone".to_owned()
        } else {
            instance.trim().to_owned()
        },
        scope: format!("{scope:016x}"),
        handed: handed_of(cfg),
        advertised: cfg.text("advertise"),
        marker: Some(data.join(MARKER)),
    }
}

/// The engine doze handed the instance (`--containers-engine`, `--containers-owner`, `--containers-host-name`); `None` standalone and
/// from an older doze.
fn handed_of(cfg: &Config) -> Option<aws_containers::Handed> {
    let handed = aws_containers::Handed {
        socket: cfg.text("containers-engine").trim().to_owned(),
        owner: cfg.text("containers-owner").trim().to_owned(),
        host_name: cfg.text("containers-host-name").trim().to_owned(),
    };
    (handed != aws_containers::Handed::default()).then_some(handed)
}
