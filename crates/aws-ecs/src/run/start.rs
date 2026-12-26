//! A task's supervisor, up to the point its containers run: the engine, the images, the network, what the containers are given,
//! and each container created and started after what it depends on.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak};
use std::time::Duration;

use aws_containers::{Engine, Inspect};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::network::Joined;
use super::plan::{Given, Planned, plan};
use super::{peer, tell, volumes};
use crate::Inner;
use crate::core::Launch;
use crate::stop_code::StopCode;
use crate::task_status::TaskStatus;
use crate::taskmodel::{Change, CtrChange};

/// Labels a task's containers carry besides the server's.
pub(crate) const TASK_LABEL: &str = "dev.doze.aws.ecs.task";
pub(crate) const CLUSTER_LABEL: &str = "dev.doze.aws.ecs.cluster";

/// How long a dependency's condition is waited for before the task fails.
const DEPENDS_WAIT: Duration = Duration::from_secs(300);

/// A container that was started: its name and engine id.
#[derive(Debug, Clone)]
pub(crate) struct Started {
    pub(crate) name: String,
    pub(crate) id: String,
    pub(crate) essential: bool,
    pub(crate) has_health: bool,
    pub(crate) stop_secs: u32,
}

/// Why a task did not start: ECS's stop code is `TaskFailedToStart`, the reason is this.
pub(crate) struct Failed(pub(crate) String);

/// Runs a task from its start to its end.
pub(crate) async fn supervise(inner: Weak<Inner>, launch: Launch, stop: CancellationToken) {
    let Launch { region, key, .. } = &launch;
    let (region, key) = (region.clone(), key.clone());
    let (mut started, mut joined) = (Vec::new(), None);
    let outcome = tokio::select! {
        r = bring_up(&inner, &launch, &mut started, &mut joined) => r.map(Some),
        () = stop.cancelled() => Ok(None),
    };
    // No container is made before the network is joined.
    if let (Ok(None) | Err(_), Some(j)) = (&outcome, &joined) {
        super::watch::take_down(j.engine.as_ref(), &started).await;
    }
    match outcome {
        Ok(Some(engine)) => super::watch::watch(&inner, &launch, engine, started, stop).await,
        Ok(None) => {
            tell(
                &inner,
                &region,
                &key,
                Change::Stopped {
                    code: StopCode::UserInitiated,
                    reason: "Task stopped by user".into(),
                },
            )
            .await;
        }
        Err(Failed(why)) => {
            tell(
                &inner,
                &region,
                &key,
                Change::Stopped {
                    code: StopCode::TaskFailedToStart,
                    reason: why,
                },
            )
            .await;
        }
    }
    // Before the task is said to be done: a reset waits for that, and leaves no network.
    if let Some(j) = joined {
        j.leave().await;
    }
    if let Some(i) = inner.upgrade() {
        i.runner.done(&key);
    }
}

/// The engine, images, network, then the containers in order; the engine once all run.
async fn bring_up(
    inner: &Weak<Inner>,
    launch: &Launch,
    started: &mut Vec<Started>,
    joined: &mut Option<Joined>,
) -> Result<Arc<dyn Engine>, Failed> {
    let runner_of = || {
        inner
            .upgrade()
            .ok_or_else(|| Failed("doze-cloud is stopping".into()))
    };
    let engine = {
        let i = runner_of()?;
        i.runner.containers.engine().await.map_err(|e| {
            Failed(format!(
                "ResourceInitializationError: no container engine answers: {e}"
            ))
        })?
    };
    runner_of()?.runner.containers.starting(engine.about());
    tell(inner, &launch.region, &launch.key, Change::Pulling).await;
    let run_as = images(inner, &engine, launch).await?;
    tell(inner, &launch.region, &launch.key, Change::Pulled).await;
    let given = given(inner, &engine, launch, joined).await?;
    let mut planned = plan(
        &launch.def,
        &serde_json::from_str(&launch.task.overrides).unwrap_or(Value::Null),
        &given,
    );
    for p in &mut planned {
        if let Some(r) = run_as.get(&p.create.image) {
            p.create.image.clone_from(r);
        }
    }
    let mut owner: Option<String> = None;
    for p in planned {
        let at = start_one(inner, &engine, launch, p, started, owner.as_deref()).await?;
        if let Some((id, true)) = at {
            owner = Some(id);
        }
    }
    tell(inner, &launch.region, &launch.key, Change::Running).await;
    Ok(engine)
}

/// Each distinct image made ready; what each reference runs as.
async fn images(
    inner: &Weak<Inner>,
    engine: &Arc<dyn Engine>,
    launch: &Launch,
) -> Result<HashMap<String, String>, Failed> {
    let i = inner
        .upgrade()
        .ok_or_else(|| Failed("doze-cloud is stopping".into()))?;
    let platform = platform(&launch.def, &engine.about().arch);
    let scratch = i.runner.dir.join("load");
    let mut out = HashMap::new();
    for c in &launch.task.containers {
        if out.contains_key(&c.image) {
            continue;
        }
        let ready = super::image::ready(
            engine.as_ref(),
            i.runner.images.get(),
            &c.image,
            &platform,
            &scratch,
        )
        .await
        .map_err(|e| Failed(format!("CannotPullContainerError: {e}")))?;
        out.insert(c.image.clone(), ready);
    }
    Ok(out)
}

/// `linux/<arch>`: the definition's `runtimePlatform`, else the engine's.
fn platform(def: &serde_json::Map<String, Value>, engine_arch: &str) -> String {
    let asked = def
        .get("runtimePlatform")
        .and_then(|p| p.get("cpuArchitecture"))
        .and_then(Value::as_str)
        .map(|a| if a == "ARM64" { "arm64" } else { "amd64" });
    asked.map_or_else(
        || aws_containers::engine_platform(engine_arch),
        |arch| format!("linux/{arch}"),
    )
}

/// What the definition does not say: the network, labels, environment, secrets.
async fn given(
    inner: &Weak<Inner>,
    engine: &Arc<dyn Engine>,
    launch: &Launch,
    joined: &mut Option<Joined>,
) -> Result<Given, Failed> {
    let i = inner
        .upgrade()
        .ok_or_else(|| Failed("doze-cloud is stopping".into()))?;
    let r = &i.runner;
    let mut labels = r.containers.labels();
    labels.insert(TASK_LABEL.into(), launch.task.id.clone());
    labels.insert(CLUSTER_LABEL.into(), launch.task.cluster.clone());
    let cluster = &launch.task.cluster;
    let joined = joined.insert(Joined::new(engine, &r.containers, cluster).await);
    let network = joined.ready(cluster).await.map_err(|e| {
        Failed(format!(
            "ResourceInitializationError: the cluster's network: {e}"
        ))
    })?;
    let prefix = format!(
        "doze-ecs-{}",
        launch.task.id.get(..12).unwrap_or(&launch.task.id)
    );
    let server = super::network::server_name(&r.containers);
    let volumes = volumes::of(&launch.def, &prefix, &network, &server);
    joined
        .volumes(cluster, volumes.values())
        .await
        .map_err(|e| Failed(format!("ResourceInitializationError: the volume {e}")))?;
    let peers = r.peers.as_deref();
    let secrets = prepare(peers, launch).await?;
    let role = launch.def.get("taskRoleArn").and_then(Value::as_str);
    let (key, secret, token) =
        peer::credentials(peers, &launch.caller, role, &launch.task.id).await;
    let (endpoint, host) = super::watch::endpoint(r, engine.as_ref()).await;
    let mut base_env = vec![
        ("AWS_REGION".to_owned(), launch.region.clone()),
        ("AWS_DEFAULT_REGION".to_owned(), launch.region.clone()),
        ("AWS_ACCESS_KEY_ID".to_owned(), key),
        ("AWS_SECRET_ACCESS_KEY".to_owned(), secret),
    ];
    base_env.retain(|(_, v)| !v.is_empty());
    if !token.is_empty() {
        base_env.push(("AWS_SESSION_TOKEN".into(), token));
    }
    if let Some(url) = endpoint {
        base_env.push(("AWS_ENDPOINT_URL".into(), url));
    }
    Ok(Given {
        network,
        service: launch.task.service.clone(),
        labels,
        base_env,
        secrets,
        extra_hosts: host.into_iter().collect(),
        prefix,
        volumes,
        platform: None,
    })
}

/// Each container's secrets, read; its `awslogs` group made sure of; `environmentFiles` refused.
async fn prepare(
    peers: Option<&aws_peers::Peers>,
    launch: &Launch,
) -> Result<BTreeMap<String, Vec<(String, String)>>, Failed> {
    let mut secrets = BTreeMap::new();
    for c in launch
        .def
        .get("containerDefinitions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = c
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let list = c
            .get("secrets")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let got = peer::secrets(peers, &launch.caller, list)
            .await
            .map_err(|e| Failed(format!("ResourceInitializationError: {e}")))?;
        secrets.insert(name, got);
        if c.get("environmentFiles")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
        {
            return Err(Failed("ResourceInitializationError: environmentFiles are not read by doze-cloud yet; put the variables in environment".into()));
        }
        if let Some(opts) = c
            .pointer("/logConfiguration/options")
            .and_then(Value::as_object)
            && c.pointer("/logConfiguration/logDriver")
                .and_then(Value::as_str)
                == Some("awslogs")
        {
            let opts: BTreeMap<String, String> = opts
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect();
            peer::log_group(peers, &launch.caller, &opts)
                .await
                .map_err(|e| Failed(format!("ResourceInitializationError: {e}")))?;
        }
    }
    Ok(secrets)
}

/// Waits for what `p` depends on, then creates and starts it; its id and whether it owns the task's network namespace.
async fn start_one(
    inner: &Weak<Inner>,
    engine: &Arc<dyn Engine>,
    launch: &Launch,
    mut p: Planned,
    started: &mut Vec<Started>,
    owner: Option<&str>,
) -> Result<Option<(String, bool)>, Failed> {
    for (dep, condition) in &p.depends {
        let Some(s) = started.iter().find(|s| &s.name == dep) else {
            continue;
        };
        tokio::time::timeout(
            DEPENDS_WAIT,
            condition_met(engine.as_ref(), &s.id, condition),
        )
        .await
        .map_err(|_| {
            Failed(format!(
                "dependency {dep} did not reach {condition} in 5 minutes"
            ))
        })?
        .map_err(Failed)?;
    }
    if p.joins {
        let Some(owner) = owner else {
            return Err(Failed(
                "the task's first essential container did not start".into(),
            ));
        };
        p.create.network_mode = Some(format!("container:{owner}"));
        p.create.hostname = None;
    }
    let what = format!("CannotStartContainerError: {}", p.name);
    let id = engine
        .create(&p.create)
        .await
        .map_err(|e| Failed(format!("{what}: {e}")))?;
    started.push(Started {
        name: p.name.clone(),
        id: id.clone(),
        essential: p.essential,
        has_health: p.has_health,
        stop_secs: p.stop_secs,
    });
    engine
        .start(&id)
        .await
        .map_err(|e| Failed(format!("{what}: {e}")))?;
    follow_logs(inner, engine, launch, &p, &id).await?;
    let seen = engine.inspect(&id).await.ok().flatten().unwrap_or_default();
    let change = CtrChange {
        name: p.name.clone(),
        runtime_id: Some(id.clone()),
        last_status: Some(TaskStatus::Running),
        bindings: Some(seen.ports.clone()),
        address: seen.address.clone(),
        ..CtrChange::default()
    };
    tell(
        inner,
        &launch.region,
        &launch.key,
        Change::Container(Box::new(change)),
    )
    .await;
    Ok(Some((id, p.owner)))
}

/// Waits until container `id` meets `condition` (`START`, `COMPLETE`, `SUCCESS`, `HEALTHY`).
async fn condition_met(engine: &dyn Engine, id: &str, condition: &str) -> Result<(), String> {
    match condition {
        "COMPLETE" => engine.wait(id).await.map(drop).map_err(|e| e.to_string()),
        "SUCCESS" => match engine.wait(id).await {
            Ok(0) => Ok(()),
            Ok(code) => Err(format!(
                "a container this one needs to succeed exited with {code}"
            )),
            Err(e) => Err(e.to_string()),
        },
        "HEALTHY" => loop {
            let seen: Option<Inspect> = engine.inspect(id).await.map_err(|e| e.to_string())?;
            match seen.as_ref().and_then(|s| s.health.as_deref()) {
                Some("healthy") => return Ok(()),
                _ if seen.as_ref().is_none_or(|s| !s.running) => {
                    return Err("a container this one needs healthy ended".into());
                }
                _ => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        },
        _ => Ok(()),
    }
}

/// Sends a container's output to CloudWatch Logs when it uses `awslogs`. Followed once it runs (an engine ends a follow of a
/// container that has not started); its output from the start is sent.
async fn follow_logs(
    inner: &Weak<Inner>,
    engine: &Arc<dyn Engine>,
    launch: &Launch,
    p: &Planned,
    id: &str,
) -> Result<(), Failed> {
    let i = inner
        .upgrade()
        .ok_or_else(|| Failed("doze-cloud is stopping".into()))?;
    if let Some(options) = &p.awslogs
        && let Some(peers) = i.runner.peers.clone()
        && let Ok(stream) = engine.logs(id).await
    {
        let target =
            super::logs::Target::of(options, &launch.caller, (&p.name, &launch.task.id, id));
        i.runner.tasks.spawn(super::logs::follow(
            stream,
            peers,
            target,
            Arc::clone(&i.runner.clock),
        ));
    }
    Ok(())
}
