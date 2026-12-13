//! Lambda: functions run as supervised host processes that speak the Lambda Runtime API (an image function in a container), with versions,
//! aliases, layers, function URLs, resource policies, reserved concurrency, event source mappings for SQS, Kinesis and DynamoDB
//! streams, asynchronous invocation with destinations, response streaming, and logs written to CloudWatch Logs in the shape AWS
//! writes them. A function runs as its execution role: its process holds an STS session that IAM resolves.
//!
//! Management operations run in a state machine behind a lazy actor per region (`core`); running a function does not (it takes
//! seconds) and happens beside the actor (`invoke`, `rt`). Event source pollers wait for the source to say it has something
//! (`poll`) and cost nothing when no mapping is enabled. Durable functions (`durable`) checkpoint through the API and are invoked
//! again when a wait, a retry, a callback or a chained invoke comes due.
//!
//! **Stored and flagged, not acted on:** provisioned concurrency, code signing, runtime management, recursion detection, SnapStart,
//! VPC, file systems, tracing, KMS keys (a durable execution's `KMSKeyArn` too). **Refused by name:** capacity providers, function scaling,
//! `InvokeAsync`.
//! A container-image function runs in a container on a Docker-compatible engine (`aws-containers`), found at its first invoke.

mod aliases;
mod answer;
mod arn;
mod async_invoke;
mod authz;
mod code;
mod config;
mod core;
mod data;
mod dispatch;
mod durable;
mod errors;
mod eventstream;
mod forced;
mod functions;
mod invoke;
mod layers;
mod livelog;
mod mappings;
mod metrics;
mod model;
mod perms;
mod poll;
mod req;
mod resolve;
mod role;
mod rt;
mod settings;
mod signing;
mod storage;
mod stream;
mod updates;
mod url_event;
mod urls;
mod usage;
mod util;
mod web;
mod zipread;

pub(crate) use util::{int, region_of, set};

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use aws_model_lambda::Operation;
use aws_model_lambda::meta::META;
use aws_model_lambda::tables::TABLES;
use aws_peers::Peers;
use aws_schema::json::Violation;
use aws_schema::patterns::Patterns;
use aws_wire::ApiError;
use aws_wire::handler::reply_json;
use aws_wire::rest::{RestReply, RestService, Upload};
use aws_wire::service::{BoxFuture, Call, Reply, Service, Web};
use doze_runtime::{Clock, Ctx, Keyed, Tasks};

use crate::core::{Answer, Ask, Core};
use crate::req::Req;
use crate::rt::Runtime;

pub use crate::rt::RuntimeConfig;
pub use crate::rt::spec::Interpreters;

/// The region whose files are kept in the service's directory itself.
const HOME_REGION: &str = "us-east-1";

/// Where functions reach the gateway before it is told ([`Lambda::set_endpoint`]): its default address.
const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:4566";

/// Where the gateway listens, and the address clients are told (`--advertise`; empty when nothing is).
#[derive(Debug)]
struct Gateway {
    bound: String,
    advertised: String,
}

/// What Lambda is set up with.
#[derive(Clone, Debug, Default)]
pub struct Config {
    /// How the processes of functions are run.
    pub runtime: RuntimeConfig,
    /// Keeps what functions print out of doze-aws's own log (it is always in CloudWatch Logs).
    pub quiet: bool,
    /// What every durable execution wait and step retry delay is multiplied by (`None` is 1, AWS; `0.01` makes an hour 36 seconds).
    /// Not AWS behaviour: for local runs that should not wait in real time.
    pub durable_wait_scale: Option<f64>,
    /// The engine container-image functions run on: the server's one, shared with ECS (one run label, one marker, one sweep).
    pub containers: Arc<aws_containers::Containers>,
    /// The account the server serves (`--account`): a function URL's request carries none, and is for it.
    pub account: String,
}

/// The streams and queues that tell a poller they have something.
///
/// WHY these services are handed in rather than called over the bus (`aws_peers`): a poller waits on a wake-up the queue or
/// stream gives when a record arrives (`aws_sqs::Watch`, `watch_stream`), and the bus carries a request and its JSON answer,
/// not a wake-up. Over the bus each mapping would wake on a timer to find nothing, which is the idle cost doze-cloud avoids.
#[derive(Debug, Clone)]
pub struct Sources {
    /// SQS.
    pub sqs: Arc<aws_sqs::Sqs>,
    /// Kinesis: [`aws_kinesis::Kinesis::watch_stream`] says the stream got records.
    pub kinesis: Arc<aws_kinesis::Kinesis>,
    /// DynamoDB: [`aws_dynamodb::Dynamodb::watch_stream`] says the stream got records.
    pub dynamodb: Arc<aws_dynamodb::Dynamodb>,
}

/// The Lambda service. Nothing runs until the first request, except that a region left with enabled mappings is resumed by
/// [`Lambda::resume`].
#[derive(Debug, Clone)]
pub struct Lambda {
    inner: Arc<Inner>,
}

#[derive(Debug)]
pub(crate) struct Inner {
    actors: Keyed<Core>,
    dir: PathBuf,
    pub(crate) tasks: Tasks,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) peers: Option<Arc<Peers>>,
    /// `AWS/Lambda` counts, held until CloudWatch reads them (`metrics`).
    pub(crate) meter: Arc<metrics::Meter>,
    pub(crate) rt: Runtime,
    pub(crate) logger: rt::logger::Logger,
    /// Asynchronous invocations waiting for their function (`async_invoke.rs`).
    pub(crate) queued: async_invoke::Queue<async_invoke::Event>,
    pub(crate) roles: aws_peers::role_sessions::RoleSessions,
    pub(crate) config: Config,
    pub(crate) sources: OnceLock<Sources>,
    /// Where the gateway is, told once it listens ([`Lambda::set_endpoint`]); the default address before.
    gateway: OnceLock<Gateway>,
    /// What code run in place looked like when last looked at, and when: it is looked at again after a second.
    pub(crate) pollers: poll::Pollers,
    patterns: Patterns,
    /// How long code just unpacked is left alone by `doze-aws data`'s `unused` (milliseconds).
    pub(crate) code_grace_ms: std::sync::atomic::AtomicU64,
    /// One timer per region for durable executions, asleep until the soonest wait, retry or timeout, and none while nothing is due.
    pub(crate) timers: Arc<doze_runtime::Deadlines<Core>>,
    /// Who waits for a durable execution to end.
    pub(crate) waiters: durable::run::Waiters,
}

impl Lambda {
    /// Registers Lambda. `ctx` says where its files live and how it reads the time.
    #[must_use]
    pub fn new(ctx: Arc<Ctx>) -> Self {
        Self::with_config(ctx, Config::default())
    }

    /// Registers Lambda with settings.
    #[must_use]
    pub fn with_config(ctx: Arc<Ctx>, config: Config) -> Self {
        let peers = ctx
            .ext
            .as_ref()
            .and_then(|e| Arc::clone(e).downcast::<Peers>().ok());
        let inner = Arc::new_cyclic(|me| Inner {
            timers: durable::run::timers(Arc::clone(&ctx), me.clone()),
            waiters: durable::run::Waiters::default(),
            actors: Keyed::new("lambda", Arc::clone(&ctx), HOME_REGION),
            dir: ctx.dir.clone(),
            tasks: ctx.tasks.clone(),
            clock: Arc::clone(&ctx.clock),
            meter: metrics::Meter::install(peers.as_ref()),
            peers,
            rt: Runtime::new(
                ctx.tasks.clone(),
                Arc::clone(&ctx.clock),
                config.runtime.clone(),
                ctx.dir.clone(),
                Arc::clone(&config.containers),
            ),
            logger: rt::logger::Logger::default(),
            queued: async_invoke::Queue::default(),
            roles: aws_peers::role_sessions::RoleSessions::default(),
            config,
            sources: OnceLock::new(),
            gateway: OnceLock::new(),
            pollers: poll::Pollers::default(),
            patterns: Patterns::new(&TABLES),
            code_grace_ms: std::sync::atomic::AtomicU64::new(storage::GRACE_MS),
        });
        Self { inner }
    }

    /// Hands Lambda the services that wake its pollers. Without them event source mappings are stored and nothing polls.
    pub fn connect(&self, sources: Sources) {
        // WHY: set once at startup; a second call changes nothing, which is what a caller that calls twice means.
        drop(self.inner.sources.set(sources));
    }

    /// Tells functions where the other services are, for `AWS_ENDPOINT_URL`: `bound` is where the gateway listens
    /// (`http://127.0.0.1:52144`), `advertised` what clients are told (`--advertise`, empty when nothing is). An advertised
    /// address is the one functions get, whoever called: under doze it is the instance's name, which works wherever the name
    /// does and stays the same when doze-cloud restarts on another private port, as the URLs services hand back then do too.
    pub fn set_endpoint(&self, bound: &str, advertised: &str) {
        // WHY: told once, when the gateway listens; a second call changes nothing.
        drop(self.inner.gateway.set(Gateway {
            bound: bound.to_owned(),
            advertised: advertised.to_owned(),
        }));
    }

    /// Starts the pollers of the mappings that were enabled when the process last stopped.
    pub async fn resume(&self) {
        poll::resume(&self.inner).await;
        self.inner.resume_durable().await;
    }
}

impl Inner {
    /// Asks the actor of `region`.
    pub(crate) async fn ask(&self, region: &str, ask: Ask) -> Result<Answer, ApiError> {
        let actor = self
            .actors
            .actor(region)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        actor
            .call(ask)
            .await
            .map_err(|e| ApiError::internal(e.to_string()))
    }

    /// The address a function process reaches the gateway at (`AWS_ENDPOINT_URL`): the advertised one when there is one, else
    /// the one it is bound to. Whoever called, by whatever address: it is the server's, not learnt from traffic. A container
    /// reaches the gateway by its engine's rule from these (`rt::image`, `aws_containers::Containers::gateway_for`).
    pub(crate) fn endpoint(&self) -> String {
        match self.gateway.get() {
            Some(g) if !g.advertised.is_empty() => g.advertised.clone(),
            Some(g) => g.bound.clone(),
            None => DEFAULT_ENDPOINT.to_owned(),
        }
    }

    /// The address the gateway is bound to.
    pub(crate) fn bound(&self) -> String {
        self.gateway
            .get()
            .map_or_else(|| DEFAULT_ENDPOINT.to_owned(), |g| g.bound.clone())
    }

    /// The directory the files of `region` are in.
    pub(crate) fn region_dir(&self, region: &str) -> PathBuf {
        if region == HOME_REGION {
            self.dir.clone()
        } else {
            self.dir.join("regions").join(region)
        }
    }

    /// The account the server serves: a function URL's request carries none.
    pub(crate) fn account(&self) -> &str {
        if self.config.account.is_empty() {
            "000000000000"
        } else {
            &self.config.account
        }
    }

    /// Runs a call: the operations that run a function are done beside the actor, the others in it, with the code or the role they
    /// need looked at first.
    pub(crate) async fn run(self: &Arc<Self>, call: Call) -> Result<RestReply, ApiError> {
        match Operation::from_index(call.op) {
            Some(Operation::Invoke) => self.invoke(call).await,
            Some(Operation::InvokeWithResponseStream) => self.invoke_stream(call).await,
            Some(op) => self.manage(op, call).await,
            None => Err(errors::refused("This operation")),
        }
    }

    async fn manage(self: &Arc<Self>, op: Operation, call: Call) -> Result<RestReply, ApiError> {
        let region = call.caller.region.clone();
        let r = Req::new(&call);
        let staged = self.stage(op, &r).await?;
        let checked = rt::check::checked(op, &call.caller, r.opt("FunctionName"));
        let answer = self
            .ask(
                &region,
                Ask::Call {
                    call: Box::new(call),
                    staged,
                },
            )
            .await?;
        let Answer::Reply {
            reply,
            durable,
            retire,
            wake,
        } = answer
        else {
            return Err(ApiError::internal(
                "Lambda answered a call with something else",
            ));
        };
        // What the call leaves runs once it is on disk, on a task the caller cannot stop; not after a failed save (`aws-actor`).
        let (me, at) = (Arc::clone(self), region.clone());
        aws_actor::Owner::new(self.tasks.clone(), "lambda")
            .settle(&region, durable, async move {
                if !wake.is_empty() {
                    me.after(&at, wake);
                }
                for name in retire {
                    me.rt.retire(&format!("{at}/{name}"));
                }
                if matches!(
                    op,
                    Operation::CreateEventSourceMapping
                        | Operation::UpdateEventSourceMapping
                        | Operation::DeleteEventSourceMapping
                ) {
                    poll::sync(&me, &at).await;
                }
            })
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        let out = reply?;
        if let Some(checked) = checked {
            self.warn_if_unlaunchable(checked).await;
        }
        Ok(RestReply {
            json: out.json,
            status: out.status,
            body: None,
        })
    }
}

impl Service for Lambda {
    fn meta(&self) -> &'static aws_schema::meta::ServiceMeta {
        &META
    }

    fn tables(&self) -> &'static aws_schema::tables::Tables {
        &TABLES
    }

    fn serves(&self, op: u32) -> bool {
        Operation::from_index(op).is_some_and(core::built)
    }

    /// An invoke's payload reaches the function as the bytes the gateway read, never as base64 in the call's JSON (`Req::payload`).
    fn payload_aside(&self, op: u32) -> bool {
        matches!(
            Operation::from_index(op),
            Some(Operation::Invoke | Operation::InvokeWithResponseStream)
        )
    }

    /// A call from a peer (S3, SNS, EventBridge, CloudWatch invoking a function; Step Functions): the same operations, answered as
    /// the model's output.
    fn call(&self, call: Call) -> BoxFuture<'_, Reply> {
        Box::pin(async move {
            let op = call.op;
            let reply = self.inner.run(call).await?.payload_in_json(&TABLES, op);
            reply_json(&TABLES, &self.inner.patterns, op, &reply.json)
        })
    }

    fn rest(&self) -> Option<&dyn RestService> {
        Some(self)
    }

    fn web(&self) -> Option<&dyn Web> {
        Some(self)
    }

    fn storage(&self) -> Option<&dyn aws_wire::storage::Storage> {
        Some(self)
    }

    /// The console's Lab makes a function's next invocation a cold one (`forced`).
    fn forced(&self) -> Option<&dyn aws_wire::forced::Forced> {
        Some(self)
    }

    /// Lambda's front end words a request that breaks the model's rules as a `ValidationException`; a runtime that is not in the
    /// model's list also says it may be an ARN (recorded 2026-11-09).
    fn invalid(&self, violation: &Violation) -> ApiError {
        let mut e = aws_wire::service::default_invalid(&TABLES, violation);
        if let Violation::Enum { member, value } = violation
            && TABLES.member(*member).is_some_and(|m| m.name == "Runtime")
        {
            e.message = format!(
                "1 validation error detected: Value '{}' at 'runtime' failed to satisfy constraint: Member must satisfy enum value set: [{}] or be a valid ARN",
                value.as_deref().unwrap_or("null"),
                config::RUNTIMES
            );
        }
        if matches!(violation, Violation::Syntax { .. } | Violation::TooDeep) {
            return errors::invalid_content("Could not parse request body into json.");
        }
        e
    }
}

impl RestService for Lambda {
    fn call_rest(
        &self,
        call: Call,
        _upload: Option<Box<dyn Upload>>,
    ) -> BoxFuture<'_, Result<RestReply, ApiError>> {
        Box::pin(async move { self.inner.run(call).await })
    }
}

impl Web for Lambda {
    fn owns(&self, host: &str, path: &str) -> bool {
        web::owns(host, path)
    }

    fn signing_name(&self, host: &str, path: &str) -> Option<&'static str> {
        web::is_url(host, path).then_some("lambda")
    }

    fn serve(
        &self,
        request: aws_wire::service::WebRequest,
    ) -> BoxFuture<'_, aws_wire::service::WebReply> {
        Box::pin(web::serve(Arc::clone(&self.inner), request))
    }
}

#[cfg(test)]
mod tests;
