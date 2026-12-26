//! ECS through its model: requests are decoded against the model as the gateway would and answered by the service (actor,
//! records on disk), on a manual clock.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::too_many_lines
)]

use std::sync::Arc;

#[cfg(unix)]
use aws_containers::fake::FakeEngine;
use aws_containers::{Containers, Settings};
use aws_testkit::{Harness, TempDir};
use aws_wire::service::Service;
use doze_runtime::{Ctx, ManualClock, Tasks};
use serde_json::{Value, json};

use crate::Ecs;

mod capacity;
mod clusters;
#[cfg(unix)]
mod lifecycle;
mod scheduler;
#[cfg(unix)]
mod services;
mod settled;
mod stored_status;
mod takeover;
mod task_sets;
mod taskdefs;
// The fake engine runs containers as host processes over a unix socket.
#[cfg(unix)]
mod tasks;

/// 2026-01-01 00:00:00 UTC.
pub(crate) const START: i64 = 1_767_225_600_000;

fn ctx(dir: &std::path::Path, clock: Arc<ManualClock>) -> Arc<Ctx> {
    Arc::new(Ctx {
        dir: dir.to_path_buf(),
        idle: std::time::Duration::from_secs(300),
        tasks: Tasks::new(),
        clock,
        ext: None,
    })
}

/// ECS on a temporary directory and a manual clock.
pub(crate) struct World {
    pub(crate) ecs: Ecs,
    pub(crate) clock: Arc<ManualClock>,
    h: Harness<Ecs>,
    pub(crate) dir: TempDir,
    #[cfg(unix)]
    fake: Option<FakeEngine>,
}

#[cfg(unix)]
/// The server's marker sits beside ECS's directory, in the data directory, as doze-cloud's wiring puts it.
fn engine_settings(fake: &FakeEngine, dir: &std::path::Path) -> Settings {
    Settings {
        marker: Some(dir.join("containers-used")),
        socket: fake.socket().display().to_string(),
        instance: "test".into(),
        scope: "0123456789abcdef".into(),
        ..Settings::default()
    }
}

impl World {
    pub(crate) fn new() -> Self {
        let dir = TempDir::new("ecs");
        let clock = Arc::new(ManualClock::at(START));
        let ecs = Ecs::new(ctx(&dir.path().join("ecs"), clock.clone()), Arc::default());
        let h = Harness::new(Ecs::new(
            ctx(&dir.path().join("unused"), clock.clone()),
            Arc::default(),
        ));
        Self {
            ecs,
            clock,
            h,
            dir,
            #[cfg(unix)]
            fake: None,
        }
    }

    #[cfg(unix)]
    /// ECS whose tasks run on a fake engine (each container a host process), on the real clock: a task's life takes real time.
    pub(crate) async fn with_engine() -> Self {
        Self::advertising("").await
    }

    #[cfg(unix)]
    /// The same, with the gateway advertised to clients at `advertised` (`--advertise`; empty: nothing is).
    pub(crate) async fn advertising(advertised: &str) -> Self {
        let dir = TempDir::new("ecs");
        let fake = FakeEngine::start(dir.path()).unwrap();
        let clock = Arc::new(ManualClock::at(START));
        let ecs = Ecs::new(
            ctx(&dir.path().join("ecs"), clock.clone()),
            Arc::new(Containers::new(Settings {
                advertised: advertised.to_owned(),
                ..engine_settings(&fake, dir.path())
            })),
        );
        let h = Harness::new(Ecs::new(
            ctx(&dir.path().join("unused"), clock.clone()),
            Arc::default(),
        ));
        Self {
            ecs,
            clock,
            h,
            dir,
            fake: Some(fake),
        }
    }

    #[cfg(unix)]
    pub(crate) fn fake(&self) -> &FakeEngine {
        self.fake.as_ref().unwrap()
    }

    /// The same data directory, opened again (a restart).
    pub(crate) fn reopen(&self) -> Ecs {
        #[cfg(unix)]
        let settings = self
            .fake
            .as_ref()
            .map_or_else(Settings::default, |f| engine_settings(f, self.dir.path()));
        #[cfg(not(unix))]
        let settings = Settings::default();
        Ecs::new(
            ctx(&self.dir.path().join("ecs"), self.clock.clone()),
            Arc::new(Containers::new(settings)),
        )
    }

    pub(crate) async fn run_on(
        &self,
        ecs: &Ecs,
        op: &str,
        request: &Value,
    ) -> Result<Value, aws_wire::ApiError> {
        let ix = self.h.op(op);
        let call = self.h.call(ix, request)?;
        let out = ecs.call(call).await?;
        Ok(self.h.json(ix, &out))
    }

    pub(crate) async fn ok(&self, op: &str, request: Value) -> Value {
        self.run_on(&self.ecs, op, &request)
            .await
            .unwrap_or_else(|e| panic!("{op}: {} {}", e.code, e.message))
    }

    /// The error code and message.
    pub(crate) async fn err(&self, op: &str, request: Value) -> (String, String) {
        let e = self
            .run_on(&self.ecs, op, &request)
            .await
            .err()
            .unwrap_or_else(|| panic!("{op} answered"));
        (e.code.to_string(), e.message)
    }

    pub(crate) fn serves(&self, op: &str) -> bool {
        self.h.serves(op)
    }

    /// A one-container definition of `family` running `image`.
    pub(crate) async fn register(&self, family: &str, image: &str) -> Value {
        self.ok(
            "RegisterTaskDefinition",
            json!({"family": family, "containerDefinitions": [{"name": "app", "image": image, "memory": 128}]}),
        )
        .await
    }
}
