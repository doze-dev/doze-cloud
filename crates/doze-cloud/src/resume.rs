//! The services that carry on after a restart what was pending when the process stopped (a timer, a rotation, a poller), woken
//! beside the server once it listens.

use std::sync::Arc;

use doze_runtime::Tasks;

/// The services that need waking after a restart (what was pending when the process stopped carries on).
pub(crate) struct Resumable {
    pub(crate) cloudwatch: Option<Arc<aws_cloudwatch::Cloudwatch>>,
    pub(crate) eventbridge: Option<Arc<aws_eventbridge::Eventbridge>>,
    pub(crate) scheduler: Option<Arc<aws_scheduler::Scheduler>>,
    pub(crate) secrets: Option<Arc<aws_secrets::Secrets>>,
    pub(crate) dynamodb: Option<Arc<aws_dynamodb::Dynamodb>>,
    pub(crate) lambda: Option<Arc<aws_lambda::Lambda>>,
    pub(crate) states: Option<Arc<aws_sfn::Sfn>>,
    pub(crate) logs: Option<Arc<aws_logs::Logs>>,
    pub(crate) sns: Option<Arc<aws_sns::Sns>>,
    pub(crate) ecs: Option<Arc<aws_ecs::Ecs>>,
    /// What an older build held for a service that keeps it itself now, whether or not the service is served.
    pub(crate) takeover: crate::takeover::Takeover,
    /// The one container engine handle: what earlier runs left on the engines it noted is removed after the services resume
    /// (ECS first stops the tasks those containers were).
    pub(crate) engine: Arc<aws_containers::Containers>,
}

impl Resumable {
    /// Wakes what was pending, in the services that are served, on a task beside the server: each opens its databases (on blocking
    /// threads), the services at once, so neither the ready line nor the first calls wait for them. The bus is told where the gateway
    /// is first (`aws_peers::Peers::set_address`), before anything can invoke a function.
    pub(crate) fn resume(self, tasks: &Tasks) {
        tasks.spawn(async move {
            let Self {
                cloudwatch,
                eventbridge,
                scheduler,
                secrets,
                dynamodb,
                lambda,
                states,
                logs,
                sns,
                ecs,
                takeover: _,
                engine,
            } = self;
            tokio::join!(
                async {
                    if let Some(s) = cloudwatch {
                        s.resume().await;
                    }
                },
                async {
                    if let Some(s) = eventbridge {
                        s.resume().await;
                    }
                },
                async {
                    if let Some(s) = scheduler {
                        s.resume().await;
                    }
                },
                // Scheduled secret rotations: what came due while stopped starts now, and the next window is waited for.
                async {
                    if let Some(s) = secrets {
                        s.resume().await;
                    }
                },
                async {
                    if let Some(s) = dynamodb {
                        s.resume().await;
                    }
                },
                async {
                    if let Some(s) = lambda {
                        s.resume().await;
                    }
                },
                async {
                    if let Some(s) = states {
                        s.resume().await;
                    }
                },
                // Scheduled Logs Insights queries: the next run is waited for.
                async {
                    if let Some(s) = logs {
                        s.resume().await;
                    }
                },
                // Notifications to http endpoints that were not delivered yet.
                async {
                    if let Some(s) = sns {
                        s.resume().await;
                    }
                },
                // Tasks an earlier run left are stopped; their containers and networks go in the sweep below.
                async {
                    if let Some(s) = ecs {
                        s.resume().await;
                    }
                },
            );
            engine.sweep_leftovers().await;
        });
    }
}
