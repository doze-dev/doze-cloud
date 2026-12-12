//! The engine, found the first time a container feature is used and kept while it answers. Nothing here touches a socket, starts
//! a task or allocates beyond the settings until then.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use tokio::sync::Mutex;

use crate::api::{Engine, Error};
use crate::find::{Lookup, NoEngine, Tried, candidates};

/// The label every container doze-cloud starts carries: `aws/<instance>`.
pub const OWNER_LABEL: &str = "dev.doze.owner";
/// A second label: which data directory's server started it, so two servers with the same instance name never remove each
/// other's containers.
pub const SCOPE_LABEL: &str = "dev.doze.aws.scope";
/// A third: which run of that server started it, so a sweep at start never takes a container this run has just started.
pub const RUN_LABEL: &str = "dev.doze.aws.run";

/// What the engine is found with.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    /// `--containers-socket`, or doze.hcl's `aws { containers { socket } }`; empty when not set.
    pub socket: String,
    /// The instance, for the owner label (`aws/<instance>`).
    pub instance: String,
    /// The scope label's value (from the data directory).
    pub scope: String,
}

/// The engine, once found.
#[derive(Debug)]
pub struct Containers {
    settings: Settings,
    run: String,
    found: Mutex<Option<Arc<dyn Engine>>>,
    /// Why the last look for an engine found none.
    failed: std::sync::Mutex<Option<String>>,
}

impl Containers {
    /// Holds the settings; contacts nothing.
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        Self {
            settings,
            run: format!("{}-{nanos}", std::process::id()),
            found: Mutex::new(None),
            failed: std::sync::Mutex::new(None),
        }
    }

    /// The labels each container this server starts carries.
    #[must_use]
    pub fn labels(&self) -> BTreeMap<String, String> {
        let mut l = self.owner_labels();
        l.insert(RUN_LABEL.to_owned(), self.run.clone());
        l
    }

    /// The labels every container of this server carries, whichever run started it.
    #[must_use]
    pub fn owner_labels(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            (
                OWNER_LABEL.to_owned(),
                format!("aws/{}", self.settings.instance),
            ),
            (SCOPE_LABEL.to_owned(), self.settings.scope.clone()),
        ])
    }

    /// The owner label's value (`aws/<instance>`).
    #[must_use]
    pub fn owner(&self) -> String {
        format!("aws/{}", self.settings.instance)
    }

    /// The engine found already, without looking for one.
    pub fn known(&self) -> Option<Arc<dyn Engine>> {
        self.found.try_lock().ok().and_then(|f| f.clone())
    }

    /// The engine: the one found before, else the first socket that answers (see `find.rs` for the order). A failure is not
    /// kept: an engine started later is found by the next call.
    ///
    /// # Errors
    /// No engine answered; what was tried and how to get one.
    pub async fn engine(&self) -> Result<Arc<dyn Engine>, NoEngine> {
        let mut found = self.found.lock().await;
        if let Some(e) = found.as_ref() {
            return Ok(Arc::clone(e));
        }
        let env = |k: &str| std::env::var(k).ok();
        let engine = find_engine(&Lookup {
            configured: &self.settings.socket,
            env: &env,
        })
        .await
        .inspect_err(|e| self.note_failure(Some(e.to_string())))?;
        self.note_failure(None);
        tracing::info!("containers: using {}", engine.about().describe());
        *found = Some(Arc::clone(&engine));
        Ok(engine)
    }

    fn note_failure(&self, why: Option<String>) {
        *self
            .failed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = why;
    }

    /// What is known without looking: the engine in use, the socket configured, and why the last look found none. Nothing is
    /// contacted.
    #[must_use]
    pub fn status(&self) -> serde_json::Value {
        let known = self.known();
        let about = known.as_ref().map(|e| e.about());
        let failed = self
            .failed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        serde_json::json!({
            "engine": about.map(|a| a.kind.name()),
            "version": about.map(|a| a.version.clone()),
            "socket": about.map_or_else(|| self.settings.socket.clone(), |a| a.socket.display().to_string()),
            "configured": !self.settings.socket.trim().is_empty(),
            "failure": failed,
        })
    }

    /// Forgets the engine (it stopped answering), so the next call looks again.
    pub async fn forget(&self) {
        self.found.lock().await.take();
    }

    /// Removes every container carrying this server's owner and scope labels that an earlier run started (what a server that
    /// did not stop cleanly left); how many.
    ///
    /// # Errors
    /// The engine could not list them.
    pub async fn sweep(&self, engine: &dyn Engine) -> Result<usize, Error> {
        let mut removed = 0;
        for id in engine.list(&self.owner_labels()).await? {
            let ours_now = engine
                .inspect(&id)
                .await?
                .is_some_and(|c| c.labels.get(RUN_LABEL) == Some(&self.run));
            if ours_now {
                continue;
            }
            match engine.remove(&id).await {
                Ok(()) => removed += 1,
                Err(e) => tracing::warn!(
                    "containers: a leftover container {id} could not be removed: {e}"
                ),
            }
        }
        Ok(removed)
    }
}

/// The first engine that answers on the sockets of `l`.
///
/// # Errors
/// See [`NoEngine`].
pub async fn find_engine(l: &Lookup<'_>) -> Result<Arc<dyn Engine>, NoEngine> {
    if cfg!(windows) {
        return Err(NoEngine::Windows);
    }
    let list = candidates(l).map_err(NoEngine::Unusable)?;
    let mut tried = Vec::new();
    for candidate in list {
        if !candidate.path.exists() {
            tried.push(Tried {
                candidate,
                why: "not there".to_owned(),
            });
            continue;
        }
        match connect_at(&candidate.path).await {
            Ok(engine) => return Ok(engine),
            Err(e) => tried.push(Tried {
                candidate,
                why: e.to_string(),
            }),
        }
    }
    Err(NoEngine::Tried(tried))
}

/// The engine on exactly this socket.
///
/// # Errors
/// Nothing answers there as a Docker Engine API.
#[cfg(unix)]
pub async fn connect_at(socket: &Path) -> Result<Arc<dyn Engine>, Error> {
    Ok(Arc::new(crate::docker::Docker::connect(socket).await?))
}

/// Windows: not built yet.
///
/// # Errors
/// Always.
#[cfg(not(unix))]
pub async fn connect_at(_socket: &Path) -> Result<Arc<dyn Engine>, Error> {
    Err(Error::transport(NoEngine::Windows.to_string()))
}
