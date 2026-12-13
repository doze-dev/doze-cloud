//! A function that runs in a container: the same worker as a process's, with the container in place of the process. Its Runtime
//! API listens on this machine's `127.0.0.1`, which the container reaches by the engine's name for this machine
//! (`host.docker.internal`) or, on Linux, by sharing this machine's network; its output comes from the engine's log stream; its
//! supervisor waits on the engine for the container to end, and removes it however it ends (idle, killed, at shutdown).

use std::sync::Arc;
use std::time::Duration;

use aws_containers::{Containers, Engine};
use tokio::net::TcpListener;

use super::{LaunchError, Start, Watch, Worker, serve};
use crate::rt::image::{self, Prepared};
use crate::rt::pump::pump_logs;
use crate::rt::spec::Spec;

/// How long the output of a container is waited on to go quiet once its answer is in (its lines travel through the engine, and
/// may arrive after the answer did).
const QUIET: Duration = Duration::from_millis(25);
/// The longest that wait.
const QUIET_MAX: Duration = Duration::from_millis(250);

impl Worker {
    /// Starts the container for `spec` on the engine `p` found.
    ///
    /// # Errors
    /// The engine refused to create or start it.
    pub(crate) async fn start_boxed(
        spec: Spec,
        s: Start<'_>,
        p: Prepared,
        containers: &Containers,
    ) -> Result<Arc<Self>, LaunchError> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| LaunchError(e.to_string()))?;
        let port = listener
            .local_addr()
            .map_err(|e| LaunchError(e.to_string()))?
            .port();
        let create =
            image::create(&spec, &p, port, containers).map_err(|e| LaunchError(e.to_string()))?;
        let engine = Arc::clone(&p.engine);
        let id = engine
            .create(&create)
            .await
            .map_err(|e| LaunchError(format!("{} could not create the container: {e}", p.name)))?;
        // From here the container is this worker's to remove, however the start goes.
        let logs = match begin(engine.as_ref(), &id).await {
            Ok(logs) => logs,
            Err(e) => {
                if let Err(gone) = engine.remove(&id).await {
                    tracing::warn!("the container {id} could not be removed: {gone}");
                }
                return Err(LaunchError(format!(
                    "{} could not start the container: {e}",
                    p.name
                )));
            }
        };
        tracing::debug!(function = %spec.name, "container {id} started on {}", p.name);
        let worker = Self::made(spec, s.clock, super::Pipes::default(), true);
        let (w, clock) = (Arc::clone(&worker), Arc::clone(s.clock));
        let ended = worker.kill.clone().cancelled_owned();
        s.tasks.spawn(pump_logs(logs, ended, move |line| {
            w.push(clock.now_ms(), line)
        }));
        s.tasks.spawn(serve(
            listener,
            Arc::clone(&worker.shared),
            worker.kill.clone(),
            s.tasks.clone(),
        ));
        let tasks = s.tasks.clone();
        tasks.spawn(supervise(engine, id, Watch::of(&worker, s)));
        Ok(worker)
    }

    /// Waits until the container's output has gone quiet: no new line for [`QUIET`], for at most [`QUIET_MAX`].
    pub(super) async fn settle_boxed(&self) {
        let deadline = tokio::time::Instant::now() + QUIET_MAX;
        loop {
            let before = self.seen.load(std::sync::atomic::Ordering::Acquire);
            tokio::time::sleep(QUIET).await;
            let after = self.seen.load(std::sync::atomic::Ordering::Acquire);
            if after == before || tokio::time::Instant::now() >= deadline {
                return;
            }
        }
    }
}

/// Starts the container and follows its output from the start.
async fn begin(
    engine: &dyn Engine,
    id: &str,
) -> Result<aws_containers::LogStream, aws_containers::Error> {
    engine.start(id).await?;
    engine.logs(id).await
}

/// Waits for the container to end, or ends it (as a process's supervisor does), then removes it.
async fn supervise(engine: Arc<dyn Engine>, id: String, w: Watch) {
    let exited = async {
        Some(match engine.wait(&id).await {
            Ok(code) => format!("exit status: {code}"),
            Err(e) => format!("the engine stopped answering: {e}"),
        })
    };
    w.until_end(exited).await;
    if let Err(e) = engine.remove(&id).await {
        tracing::warn!(
            "the container {id} could not be removed: {e} (it carries this server's labels and is removed at its next start)"
        );
    }
    w.finish();
}
