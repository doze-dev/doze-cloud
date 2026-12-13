//! ECS: clusters, task definitions and tasks as a state machine behind a lazy actor per region, and a runner that runs each
//! task's containers on a container engine (`run/`).
//!
//! Nothing runs, and no file is opened, until the first request; no engine is looked for until the first task. Operations not
//! built are held (accepted and stored) or refused by name by the gateway (`docs/aws/ecs.md`, `docs/aws/COMPATIBILITY.md`).

mod authz;
mod changes;
mod clusters;
mod core;
mod defcheck;
mod model;
mod reconcile;
mod req;
mod run;
mod services;
mod storage;
mod svcmodel;
mod tags;
mod taskdefs;
mod taskmodel;
mod tasks;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use aws_containers::{Containers, Images, Settings};
use aws_model_ecs::Operation;
use aws_model_ecs::meta::META;
use aws_model_ecs::tables::TABLES;
use aws_schema::meta::ServiceMeta;
use aws_schema::patterns::Patterns;
use aws_schema::tables::Tables;
use aws_wire::ApiError;
use aws_wire::handler::reply_json;
use aws_wire::service::{BoxFuture, Call, Reply, Service};
use doze_runtime::{Ctx, Keyed, Lazy};
use serde_json::Value;

use crate::core::{Answer, Core, Effect, Request};
use crate::run::Runner;
use crate::taskmodel::Change;

/// The region whose files are kept in the service's directory itself.
const HOME_REGION: &str = "us-east-1";

/// The ECS service.
#[derive(Debug)]
pub struct Ecs {
    inner: Arc<Inner>,
    patterns: Patterns,
}

/// What a task's supervisor reaches back to.
#[derive(Debug)]
pub(crate) struct Inner {
    actors: Keyed<Core>,
    pub(crate) runner: Runner,
    /// Each region's resume, run once a process before any other request reaches its actor.
    resumed: Mutex<HashMap<String, Arc<tokio::sync::OnceCell<()>>>>,
}

impl Ecs {
    /// Registers ECS. `ctx` says where its files live and how it reads the time; `containers` where its tasks' engine is found
    /// (its scope is kept apart from Lambda's, so neither's sweep takes the other's containers).
    #[must_use]
    pub fn new(ctx: Arc<Ctx>, mut containers: Settings) -> Self {
        containers.scope = format!("{}-ecs", containers.scope);
        let peers = core::peers_of(&ctx);
        let runner = Runner::new(
            Containers::new(containers),
            peers,
            ctx.tasks.clone(),
            ctx.dir.clone(),
            Arc::clone(&ctx.clock),
        );
        Self {
            inner: Arc::new(Inner {
                actors: Keyed::new("ecs", ctx, HOME_REGION),
                runner,
                resumed: Mutex::new(HashMap::new()),
            }),
            patterns: Patterns::new(&TABLES),
        }
    }

    /// Where images of this server's registry come from: they are handed to the engine as archives.
    pub fn set_images(&self, images: Arc<dyn Images>) {
        drop(self.inner.runner.images.set(images));
    }

    /// The gateway's address once it listens (`http://127.0.0.1:4566`): a task's containers reach it at its port.
    pub fn set_endpoint(&self, endpoint: &str) {
        let port = endpoint
            .rsplit(':')
            .next()
            .unwrap_or_default()
            .trim_end_matches('/')
            .to_owned();
        drop(self.inner.runner.endpoint.set((endpoint.to_owned(), port)));
    }

    /// After a start: the tasks an earlier run left running are stopped (their containers went with it) and the containers it
    /// left are removed. Nothing is opened unless a task ever used an engine here. A region not resumed here is resumed by its
    /// first request; a region resumed once is not again.
    pub async fn resume(&self) {
        if !self.inner.runner.dir.join(run::MARKER).exists() {
            return;
        }
        for region in self.regions() {
            if let Err(e) = self.inner.resumed(&region).await {
                tracing::warn!("ecs: tasks of an earlier run in {region}: {}", e.message);
            }
        }
        run::sweep(&self.inner.runner).await;
    }

    /// For `RunTask` and `StartTask` with no engine to run on: the answer, a failure saying what was tried and how to get one
    /// (as AWS answers when no capacity can take a task), before any task is made.
    async fn no_engine(&self, op: u32) -> Option<Value> {
        let runs = matches!(
            Operation::from_index(op),
            Some(Operation::RunTask | Operation::StartTask)
        );
        if !runs {
            return None;
        }
        let why = self.inner.runner.containers.engine().await.err()?;
        Some(serde_json::json!({
            "tasks": [],
            "failures": [{"reason": "RESOURCE:ENGINE", "detail": format!("no container engine to run the task on: {why}")}],
        }))
    }

    pub(crate) fn regions(&self) -> Vec<String> {
        self.inner.actors.keys_on_disk()
    }

    pub(crate) async fn ask(&self, region: &str, req: Request) -> Result<Value, ApiError> {
        self.inner.ask(region, req).await
    }
}

impl Inner {
    /// Asks the region's actor, waits until what it changed is on disk, then carries out its effects. The region's resume comes
    /// first, once a process: no request reaches its actor before it.
    pub(crate) async fn ask(
        self: &Arc<Self>,
        region: &str,
        req: Request,
    ) -> Result<Value, ApiError> {
        self.resumed(region).await?;
        let answer = self.answer(region, req).await?;
        for effect in answer.effects {
            self.carry_out(effect).await;
        }
        answer.reply
    }

    /// The region's actor's answer, once what it changed is on disk.
    async fn answer(&self, region: &str, req: Request) -> Result<Answer, ApiError> {
        let actor: Arc<Lazy<Core>> = self
            .actors
            .actor(region)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let answer = actor
            .call(req)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        if let Some(saved) = answer.durable
            && let Err(e) = saved.await
        {
            return Err(ApiError::internal(format!("could not save: {e}")));
        }
        Ok(Answer {
            durable: None,
            ..answer
        })
    }

    /// Runs the region's resume if this process has not: the tasks an earlier run left are marked stopped, and its services
    /// reconciled. Every other request waits for it, so a task this run starts can never be taken for an earlier run's: the
    /// record and the runner's live supervisors agree. Its effects run once it is done (one of them may ask the actor again).
    async fn resumed(self: &Arc<Self>, region: &str) -> Result<(), ApiError> {
        let once = Arc::clone(
            self.resumed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(region.to_owned())
                .or_default(),
        );
        let mut effects = Vec::new();
        once.get_or_try_init(|| async {
            let answer = self
                .answer(region, Request::Resume(region.to_owned()))
                .await?;
            effects = answer.effects;
            if let Ok(stopped) = &answer.reply
                && stopped.as_u64().is_some_and(|n| n > 0)
            {
                tracing::info!("ecs: {stopped} tasks of an earlier run in {region} stopped");
            }
            Ok::<(), ApiError>(())
        })
        .await?;
        for effect in effects {
            self.carry_out(effect).await;
        }
        Ok(())
    }

    /// Asks for a service to be looked at again. Boxed as `Send`: the call can lead to another wait (an actor's effects run here).
    fn reconcile_later(
        self: Arc<Self>,
        region: String,
        key: String,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, ApiError>> + Send>> {
        Box::pin(async move {
            let req = Request::Reconcile(region.clone(), key);
            self.ask(&region, req).await
        })
    }

    /// A supervisor's report.
    pub(crate) async fn update(
        self: &Arc<Self>,
        region: &str,
        key: &str,
        change: Change,
    ) -> Result<Value, ApiError> {
        self.ask(
            region,
            Request::Update(region.to_owned(), key.to_owned(), Box::new(change)),
        )
        .await
    }

    async fn carry_out(self: &Arc<Self>, effect: Effect) {
        match effect {
            Effect::Launch(l) => self.runner.launch(self, *l),
            Effect::Stop { region, key } => {
                if !self.runner.stop(&key) {
                    let change = Change::Stopped {
                        code: "UserInitiated".into(),
                        reason: "Task stopped by user".into(),
                    };
                    Box::pin(self.update(&region, &key, change)).await.ok();
                }
            }
            Effect::Later { region, key, at_ms } => {
                let me = Arc::downgrade(self);
                let wait = at_ms.saturating_sub(self.runner.clock.now_ms()).max(0);
                self.runner.tasks.spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        u64::try_from(wait).unwrap_or(0),
                    ))
                    .await;
                    if let Some(me) = me.upgrade() {
                        drop(me.reconcile_later(region, key).await);
                    }
                });
            }
            Effect::ClusterGone(cluster) => run::drop_network(&self.runner, &cluster).await,
            Effect::Forget { tasks, clusters } => {
                self.runner.stop_and_wait(&tasks).await;
                for cluster in clusters {
                    run::drop_network(&self.runner, &cluster).await;
                }
            }
            Effect::Event {
                region,
                account,
                key_id,
                resource,
                detail,
            } => {
                let caller = aws_wire::service::Caller {
                    access_key_id: key_id,
                    account_id: account,
                    region,
                    endpoint: String::new(),
                    service: Some("ecs".to_owned()),
                    session_token: None,
                };
                run::event(self.runner.peers.clone(), &caller, &resource, &detail).await;
            }
        }
    }
}

impl Service for Ecs {
    fn storage(&self) -> Option<&dyn aws_wire::storage::Storage> {
        Some(self)
    }

    fn meta(&self) -> &'static ServiceMeta {
        &META
    }

    fn tables(&self) -> &'static Tables {
        &TABLES
    }

    fn serves(&self, op: u32) -> bool {
        Operation::from_index(op).is_some_and(core::built)
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async move {
            let (op, region) = (call.op, call.caller.region.clone());
            if let Some(failed) = self.no_engine(op).await {
                return reply_json(&TABLES, &self.patterns, op, &failed);
            }
            let value = self.ask(&region, Request::Call(Box::new(call))).await?;
            reply_json(&TABLES, &self.patterns, op, &value)
        })
    }
}
