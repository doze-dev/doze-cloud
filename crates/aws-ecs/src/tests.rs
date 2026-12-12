//! ECS through its model: requests are decoded against the model as the gateway would and answered by the service (actor,
//! records on disk), on a manual clock.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::too_many_lines
)]

use std::sync::Arc;

use aws_testkit::{Harness, TempDir};
use aws_wire::service::Service;
use doze_runtime::{Ctx, ManualClock, Tasks};
use serde_json::{Value, json};

use crate::Ecs;

mod clusters;
mod taskdefs;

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
}

impl World {
    pub(crate) fn new() -> Self {
        let dir = TempDir::new("ecs");
        let clock = Arc::new(ManualClock::at(START));
        let ecs = Ecs::new(ctx(&dir.path().join("ecs"), clock.clone()));
        let h = Harness::new(Ecs::new(ctx(&dir.path().join("unused"), clock.clone())));
        Self { ecs, clock, h, dir }
    }

    /// The same data directory, opened again (a restart).
    pub(crate) fn reopen(&self) -> Ecs {
        Ecs::new(ctx(&self.dir.path().join("ecs"), self.clock.clone()))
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
