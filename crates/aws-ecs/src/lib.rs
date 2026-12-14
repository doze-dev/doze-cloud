//! ECS: clusters, task definitions and tasks as a state machine behind a lazy actor per region, and a runner that runs each
//! task's containers on a container engine (`run/`).
//!
//! Nothing runs, and no file is opened, until the first request; no engine is looked for until the first task. Operations not
//! built are held (accepted and stored) or refused by name by the gateway (`docs/aws/ecs.md`, `docs/aws/COMPATIBILITY.md`).

mod answer;
mod authz;
mod changes;
mod cluster_status;
mod clusters;
mod core;
mod defcheck;
mod deployment_status;
mod errors;
mod health_status;
mod model;
mod reconcile;
mod rollout_state;
mod run;
mod service_status;
mod services;
mod stop_code;
mod storage;
mod svcmodel;
mod tags;
mod task_def_status;
mod task_status;
mod taskdefs;
mod taskmodel;
mod tasks;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use aws_containers::{Containers, Images};
use aws_model_ecs::Operation;
use aws_model_ecs::meta::META;
use aws_model_ecs::tables::TABLES;
use aws_schema::meta::ServiceMeta;
use aws_schema::patterns::Patterns;
use aws_schema::tables::Tables;
use aws_wire::ApiError;
use aws_wire::handler::reply_json;
use aws_wire::service::{BoxFuture, Call, Reply, Service};
use doze_runtime::Ctx;
use serde_json::Value;

use crate::core::{Answer, Core, Effect, Request};
use crate::run::Runner;
use crate::stop_code::StopCode;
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
    /// One actor per region, and what follows their answers.
    driver: aws_actor::Driver<Core>,
    pub(crate) runner: Runner,
    /// Each region's resume, run once a process before any other request reaches its actor.
    resumed: Mutex<HashMap<String, Arc<tokio::sync::OnceCell<()>>>>,
}

impl Ecs {
    /// Registers ECS. `ctx` says where its files live and how it reads the time; `containers` is the server's one engine handle,
    /// shared with Lambda's image functions (one run label, one marker, one sweep).
    #[must_use]
    pub fn new(ctx: Arc<Ctx>, containers: Arc<Containers>) -> Self {
        let peers = core::peers_of(&ctx);
        let runner = Runner::new(
            containers,
            peers,
            ctx.tasks.clone(),
            ctx.dir.clone(),
            Arc::clone(&ctx.clock),
        );
        Self {
            inner: Arc::new_cyclic(|me: &std::sync::Weak<Inner>| {
                let me = me.clone();
                // A data question goes as a call goes: after the region's resume, its effects carried out once it is on disk.
                let driver = aws_actor::Driver::keyed("ecs", ctx, HOME_REGION).send_data(Box::new(
                    move |region, req| {
                        let me = me.upgrade();
                        Box::pin(async move {
                            match me {
                                Some(me) => me.ask(&region, req).await.is_ok(),
                                None => false,
                            }
                        })
                    },
                ));
                Inner {
                    driver,
                    runner,
                    resumed: Mutex::new(HashMap::new()),
                }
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

    /// After a start: the tasks an earlier run left running are stopped (their containers went with it), and the networks of
    /// clusters with nothing running are removed; the containers it left are removed by the server's one sweep, after this
    /// (`Containers::sweep_leftovers`). Nothing is opened unless the server ever started a container. A region not resumed here is resumed by its
    /// first request; a region resumed once is not again.
    pub async fn resume(&self) {
        if !self.inner.runner.containers.ever_started() {
            return;
        }
        for region in self.regions() {
            if let Err(e) = self.inner.resumed(&region).await {
                tracing::warn!("ecs: tasks of an earlier run in {region}: {}", e.message);
            }
        }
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
        self.inner.driver.regions()
    }

    pub(crate) async fn ask(&self, region: &str, req: Request) -> Result<Value, ApiError> {
        self.inner.ask(region, req).await
    }
}

impl Inner {
    /// Asks the region's actor; once what it changed is on disk, carries out its effects on a task of the service's (a caller that
    /// goes away does not stop a task it ran), and none after a save that failed. The region's resume comes first, once a process:
    /// no request reaches its actor before it.
    pub(crate) async fn ask(
        self: &Arc<Self>,
        region: &str,
        req: Request,
    ) -> Result<Value, ApiError> {
        self.resumed(region).await?;
        let mut answer = self.answer(region, req).await?;
        let (saved, effects) = (answer.durable.take(), std::mem::take(&mut answer.effects));
        let then = if effects.is_empty() {
            None
        } else {
            Some(Arc::clone(self).carry_out_all(effects))
        };
        self.driver.settle(region, saved, then).await?;
        answer.reply
    }

    /// The region's actor's answer, not yet waited for.
    async fn answer(&self, region: &str, req: Request) -> Result<Answer, ApiError> {
        Ok(self.driver.ask(region, req).await?.1)
    }

    /// Runs the region's resume if this process has not: the tasks an earlier run left are marked stopped, and its services
    /// reconciled. Every other request waits for it, so a task this run starts can never be taken for an earlier run's: the
    /// record and the runner's live supervisors agree. Its effects run once it is on disk, on a task of the service's that the
    /// resume does not wait inside (one of them may ask the actor again, which waits for the resume); the caller waits for them.
    async fn resumed(self: &Arc<Self>, region: &str) -> Result<(), ApiError> {
        let once = Arc::clone(
            self.resumed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(region.to_owned())
                .or_default(),
        );
        let mut done = None;
        once.get_or_try_init(|| async {
            let mut answer = self
                .answer(region, Request::Resume(region.to_owned()))
                .await?;
            self.driver.saved(region, answer.durable.take()).await?;
            if let Ok(stopped) = &answer.reply
                && stopped.as_u64().is_some_and(|n| n > 0)
            {
                tracing::info!("ecs: {stopped} tasks of an earlier run in {region} stopped");
            }
            let (tx, rx) = tokio::sync::oneshot::channel();
            let (me, effects) = (Arc::clone(self), answer.effects);
            self.runner.tasks.spawn(async move {
                me.carry_out_all(effects).await;
                tx.send(()).ok();
            });
            done = Some(rx);
            Ok::<(), ApiError>(())
        })
        .await?;
        if let Some(rx) = done {
            // WHY: a stop ends the task without an answer, and the request it held is answered by the stop.
            drop(rx.await);
        }
        Ok(())
    }

    /// Carries out an answer's effects in order. Boxed as `Send`: an effect can ask the actor again, whose effects run here.
    fn carry_out_all(
        self: Arc<Self>,
        effects: Vec<Effect>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        Box::pin(async move {
            for effect in effects {
                self.carry_out(effect).await;
            }
        })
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
                        code: StopCode::UserInitiated,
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
