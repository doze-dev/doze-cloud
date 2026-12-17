//! The state an ECS region owns, and the dispatch from an operation to the code that does it.

use std::path::Path;
use std::sync::Arc;

use aws_model_ecs::Operation;
use aws_peers::{Mode, Peers};
use aws_wire::ApiError;
use aws_wire::input::In;
use aws_wire::service::{Call, Caller};
use doze_runtime::{Clock, Ctx};
use doze_store::records::Records;
use doze_store::{Ack, Db, StoreError};
use serde_json::{Map, Value};

use crate::errors::not_built;
use crate::model::{Cluster, Family, TaskDef};
use crate::taskmodel::{Change, Task};

pub(crate) const FILE: &str = "ecs.redb";
const CLUSTERS: &str = "clusters";
const DEFS: &str = "task_definitions";
const FAMILIES: &str = "families";
const TASKS: &str = "tasks";
const SERVICES: &str = "services";
const PROVIDERS: &str = "capacity_providers";
const TASK_SETS: &str = "task_sets";
/// The version of every record here. A change of a record's shape is a new version with a branch that reads the old one.
const VERSION: u8 = 1;

/// What the actor is asked.
#[derive(Debug)]
pub(crate) enum Request {
    /// A call from the wire (or the peer bus).
    Call(Box<Call>),
    /// From `doze-aws data`.
    Data(Box<aws_actor::DataCall>),
    /// A task's supervisor reporting: region, task key, what changed.
    Update(String, String, Box<Change>),
    /// After a start: the tasks an earlier run left are stopped, and services start theirs again (a region). Always the first
    /// request a region's actor serves in a process (`Inner::resumed`), so every task not stopped then is an earlier run's.
    Resume(String),
    /// A service is looked at again (a region, its key): a wait before its next start has passed.
    Reconcile(String, String),
    /// After a start: what an older build held for this service, to be kept here.
    TakeOver(Vec<crate::takeover::Older>),
    /// For tests: runs on the actor, against its state (fail its next write, hold its writer).
    #[cfg(test)]
    Test(TestHook),
}

/// What a test runs on the actor.
#[cfg(test)]
pub(crate) struct TestHook(pub(crate) Box<dyn FnOnce(&Core) + Send>);

#[cfg(test)]
impl std::fmt::Debug for TestHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TestHook")
    }
}

/// What the actor asks to be done once what it changed is on disk.
#[derive(Debug)]
pub(crate) enum Effect {
    /// Run a new task.
    Launch(Box<Launch>),
    /// Stop a task.
    Stop { region: String, key: String },
    /// Reconcile a service again at a time (ms).
    Later {
        region: String,
        key: String,
        at_ms: i64,
    },
    /// A cluster was deleted: its network goes.
    ClusterGone(String),
    /// A reset: the supervisors of these tasks are stopped and waited for (their containers removed), then the networks of these
    /// clusters go.
    Forget {
        tasks: Vec<String>,
        clusters: Vec<String>,
    },
    /// Put an `ECS Task State Change` event on the default bus.
    Event {
        region: String,
        account: String,
        key_id: String,
        resource: String,
        detail: Value,
    },
}

/// A task to run.
#[derive(Debug)]
pub(crate) struct Launch {
    pub(crate) region: String,
    pub(crate) key: String,
    pub(crate) task: Task,
    /// The task definition's body.
    pub(crate) def: Map<String, Value>,
    pub(crate) caller: Caller,
}

/// What the actor answers.
#[derive(Debug)]
pub(crate) struct Answer {
    /// The operation's output as JSON (`null` for none).
    pub(crate) reply: Result<Value, ApiError>,
    pub(crate) durable: Option<Ack>,
    pub(crate) effects: Vec<Effect>,
}

/// All of ECS in one region.
#[derive(Debug)]
pub(crate) struct Core {
    pub(crate) clusters: Records<Cluster>,
    pub(crate) defs: Records<TaskDef>,
    pub(crate) families: Records<Family>,
    pub(crate) tasks: Records<Task>,
    pub(crate) services: Records<crate::svcmodel::Service>,
    pub(crate) providers: Records<crate::capacity::CapacityProvider>,
    pub(crate) task_sets: Records<crate::tasksets::TaskSet>,
    pub(crate) effects: Vec<Effect>,
    pub(crate) db: Option<Db>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) peers: Option<Arc<Peers>>,
}

/// The operations this service runs. Every other is held (accepted and stored) or refused by name before its request is read.
pub(crate) fn built(op: Operation) -> bool {
    use Operation as O;
    matches!(
        op,
        O::CreateCluster
            | O::DescribeClusters
            | O::ListClusters
            | O::DeleteCluster
            | O::UpdateCluster
            | O::UpdateClusterSettings
            | O::PutClusterCapacityProviders
            | O::RegisterTaskDefinition
            | O::DescribeTaskDefinition
            | O::ListTaskDefinitions
            | O::ListTaskDefinitionFamilies
            | O::DeregisterTaskDefinition
            | O::DeleteTaskDefinitions
            | O::TagResource
            | O::UntagResource
            | O::ListTagsForResource
            | O::RunTask
            | O::StartTask
            | O::StopTask
            | O::DescribeTasks
            | O::ListTasks
            | O::ExecuteCommand
            | O::CreateService
            | O::UpdateService
            | O::DescribeServices
            | O::ListServices
            | O::DeleteService
            | O::CreateCapacityProvider
            | O::DescribeCapacityProviders
            | O::UpdateCapacityProvider
            | O::DeleteCapacityProvider
            | O::CreateTaskSet
            | O::DescribeTaskSets
            | O::UpdateTaskSet
            | O::UpdateServicePrimaryTaskSet
            | O::DeleteTaskSet
            | O::ListContainerInstances
            | O::DescribeContainerInstances
            | O::ListServiceDeployments
            | O::DescribeServiceDeployments
    )
}

impl doze_runtime::Service for Core {
    type Request = Request;
    type Response = Answer;
    type Error = StoreError;

    async fn open(ctx: &Ctx, _name: &'static str) -> Result<Self, StoreError> {
        Self::open_in(&ctx.dir, Arc::clone(&ctx.clock), peers_of(ctx))
    }

    async fn handle(&mut self, req: Request) -> Answer {
        let mut reply = match req {
            Request::Call(call) => self.serve(&call).await,
            Request::Data(asked) => {
                let aws_actor::DataCall { region, ask, reply } = *asked;
                if reply.send(self.data(&region, ask).await).is_err() {
                    // WHY: the person stopped waiting; what was asked was done all the same.
                }
                Ok(Value::Null)
            }
            Request::Update(region, key, change) => {
                self.update(&region, &key, *change);
                Ok(Value::Null)
            }
            Request::Resume(region) => {
                let stopped = self.stop_all_at_start();
                self.reconcile_all(&region);
                self.forget_idle_networks();
                Ok(Value::from(stopped))
            }
            Request::Reconcile(region, key) => {
                self.reconcile(&region, &key);
                Ok(Value::Null)
            }
            Request::TakeOver(older) => Ok(self.take_over(&older)),
            #[cfg(test)]
            Request::Test(TestHook(hook)) => {
                hook(self);
                Ok(Value::Null)
            }
        };
        let durable = match self.flush() {
            Ok(ack) => ack,
            Err(e) => {
                reply = Err(ApiError::internal(format!("could not save: {e}")));
                None
            }
        };
        let effects = std::mem::take(&mut self.effects);
        Answer {
            reply,
            durable,
            effects,
        }
    }

    async fn close(self) {
        if let Some(db) = self.db {
            db.close();
        }
    }
}

impl Core {
    pub(crate) fn open_in(
        dir: &Path,
        clock: Arc<dyn Clock>,
        peers: Option<Arc<Peers>>,
    ) -> Result<Self, StoreError> {
        let tables = [
            CLUSTERS, DEFS, FAMILIES, TASKS, SERVICES, PROVIDERS, TASK_SETS,
        ];
        let db = Db::open(dir, FILE, &tables)?;
        let read = db.read()?;
        let clusters = Records::load(CLUSTERS, "cluster", VERSION, &read)?;
        let defs = Records::load(DEFS, "task definition", VERSION, &read)?;
        let families = Records::load(FAMILIES, "family", VERSION, &read)?;
        // Tables later parts added: a file an earlier build wrote has none, and starts them empty.
        let tasks = Records::load_or_new(TASKS, "task", VERSION, &read)?;
        let services = Records::load_or_new(SERVICES, "service", VERSION, &read)?;
        let providers = Records::load_or_new(PROVIDERS, "capacity provider", VERSION, &read)?;
        let task_sets = Records::load_or_new(TASK_SETS, "task set", VERSION, &read)?;
        drop(read);
        Ok(Self {
            clusters,
            defs,
            families,
            tasks,
            services,
            providers,
            task_sets,
            effects: Vec::new(),
            db: Some(db),
            clock,
            peers,
        })
    }

    pub(crate) fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    /// Asks the authorizer, then runs the call.
    async fn serve(&mut self, call: &Call) -> Result<Value, ApiError> {
        if let Some(peers) = self.peers.clone()
            && peers.mode() != Mode::Off
            && let Err(refusal) = peers.authorize(&call.caller, self.needs(call)).await
        {
            return Err(refusal);
        }
        let Some(op) = Operation::from_index(call.op).filter(|op| built(*op)) else {
            return Err(not_built());
        };
        self.run(op, &In::of(&aws_model_ecs::tables::TABLES, call))
    }

    /// Sends what the last call changed to the writer; the [`Ack`] resolves when it is on disk.
    pub(crate) fn flush(&mut self) -> Result<Option<Ack>, StoreError> {
        let changes = vec![
            self.clusters.stage()?,
            self.defs.stage()?,
            self.families.stage()?,
            self.tasks.stage()?,
            self.services.stage()?,
            self.providers.stage()?,
            self.task_sets.stage()?,
        ];
        Ok(self.db.as_ref().and_then(|db| db.submit(changes)))
    }

    fn run(&mut self, op: Operation, r: &In<'_>) -> Result<Value, ApiError> {
        use Operation as O;
        match op {
            O::CreateCluster => self.create_cluster(r),
            O::DescribeClusters => Ok(self.describe_clusters(r)),
            O::ListClusters => self.list_clusters(r),
            O::DeleteCluster => self.delete_cluster(r),
            O::UpdateCluster => self.update_cluster(r),
            O::UpdateClusterSettings => self.update_cluster_settings(r),
            O::PutClusterCapacityProviders => self.put_capacity_providers(r),
            O::RegisterTaskDefinition => self.register(r),
            O::DescribeTaskDefinition => self.describe_def(r),
            O::ListTaskDefinitions => self.list_defs(r),
            O::ListTaskDefinitionFamilies => self.list_families(r),
            O::DeregisterTaskDefinition => self.deregister(r),
            O::DeleteTaskDefinitions => Ok(self.delete_defs(r)),
            O::TagResource => self.tag_resource(r),
            O::UntagResource => self.untag_resource(r),
            O::ListTagsForResource => self.list_tags(r),
            O::RunTask => self.run_task(r, 1),
            O::StartTask => {
                let instances = r.list("containerInstances").len();
                self.run_task(r, instances.max(1))
            }
            O::StopTask => self.stop_task(r),
            O::DescribeTasks => self.describe_tasks(r),
            O::ListTasks => self.list_tasks(r),
            O::ExecuteCommand => self.execute_command(r),
            O::CreateService => self.create_service(r),
            O::UpdateService => self.update_service(r),
            O::DescribeServices => self.describe_services(r),
            O::ListServices => self.list_services(r),
            O::DeleteService => self.delete_service(r),
            O::CreateCapacityProvider => self.create_provider(r),
            O::DescribeCapacityProviders => self.describe_providers(r),
            O::UpdateCapacityProvider => self.update_provider(r),
            O::DeleteCapacityProvider => self.delete_provider(r),
            O::CreateTaskSet => self.create_task_set(r),
            O::DescribeTaskSets => self.describe_task_sets(r),
            O::UpdateTaskSet => self.update_task_set(r),
            O::UpdateServicePrimaryTaskSet => self.update_primary_task_set(r),
            O::DeleteTaskSet => self.delete_task_set(r),
            O::ListContainerInstances => self.list_container_instances(r),
            O::DescribeContainerInstances => self.describe_container_instances(r),
            O::ListServiceDeployments => self.list_service_deployments(r),
            O::DescribeServiceDeployments => self.describe_service_deployments(r),
            _ => Err(not_built()),
        }
    }
}

/// The bus the host handed this service, if it did.
pub(crate) fn peers_of(ctx: &Ctx) -> Option<Arc<Peers>> {
    ctx.ext
        .as_ref()
        .and_then(|e| Arc::clone(e).downcast::<Peers>().ok())
}
