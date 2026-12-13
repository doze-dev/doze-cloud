//! The engine, found the first time a container feature is used and kept while it answers. Nothing here touches a socket, starts
//! a task or allocates beyond the settings until then.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::Mutex;

use crate::api::{About, HostRoute, Kind};
use crate::api::{Engine, Error};
use crate::find::{Lookup, NoEngine, Tried, candidates};
use crate::handed::{Handed, Names, authority, gateway_url};

/// The label every container doze-cloud starts carries: the owner doze handed (`aws/aws.shop`), else `aws/<instance>`.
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
    /// The engine doze handed the instance; `None` standalone, from an older doze, or when doze has no engine to give.
    pub handed: Option<Handed>,
    /// The gateway's address as clients are told it (`--advertise`; under doze, `http://aws.shop.doze:4566`); empty standalone.
    pub advertised: String,
    /// The file that notes the engines this server started containers on (`<data>/containers-used`); `None`: nothing is noted, and
    /// [`Containers::sweep_leftovers`] looks nowhere.
    pub marker: Option<PathBuf>,
}

/// The engine, once found: one for the server, shared by every service that runs containers (Lambda's image functions, ECS's
/// tasks), with one run label, one marker and one sweep.
#[derive(Debug)]
pub struct Containers {
    settings: Settings,
    run: String,
    found: Mutex<Option<Arc<dyn Engine>>>,
    /// What the advertised gateway's host resolves to on this machine, once looked up.
    named: tokio::sync::OnceCell<Vec<std::net::IpAddr>>,
    /// Why the last look for an engine found none.
    failed: std::sync::Mutex<Option<String>>,
    /// What the marker lists, and what this run started since the sweep began (`marker.rs`).
    marked: std::sync::Mutex<crate::marker::Marked>,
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
            named: tokio::sync::OnceCell::new(),
            failed: std::sync::Mutex::new(None),
            marked: std::sync::Mutex::new(crate::marker::Marked::default()),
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
            (OWNER_LABEL.to_owned(), self.owner()),
            (SCOPE_LABEL.to_owned(), self.settings.scope.clone()),
        ])
    }

    /// The owner label's value: the one doze handed (`aws/aws.shop`, unique on the machine, and what doze stops and removes by),
    /// else `aws/<instance>`.
    #[must_use]
    pub fn owner(&self) -> String {
        match self
            .settings
            .handed
            .as_ref()
            .filter(|h| !h.owner.trim().is_empty())
        {
            Some(h) => h.owner.trim().to_owned(),
            None => format!("aws/{}", self.settings.instance),
        }
    }

    /// The socket of the engine doze handed, when it is the one used: doze handed one and the user named none.
    fn handed_socket(&self) -> &str {
        if !self.settings.socket.trim().is_empty() {
            return "";
        }
        self.settings
            .handed
            .as_ref()
            .map_or("", |h| h.socket.trim())
    }

    /// Whether the engine used is the one doze handed (doze stops and removes its containers there).
    #[must_use]
    pub fn uses_handed(&self) -> bool {
        !self.handed_socket().is_empty()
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
            handed: self.handed_socket(),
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
            "socket": about.map_or_else(|| self.unfound_socket(), |a| a.socket.display().to_string()),
            "configured": !self.settings.socket.trim().is_empty(),
            "handed": self.uses_handed(),
            "failure": failed,
        })
    }

    /// Forgets `engine`, which stopped answering, so the next call looks again; an engine found since (another service found it
    /// lost first) is kept.
    pub async fn lost(&self, engine: &Arc<dyn Engine>) {
        let mut found = self.found.lock().await;
        if found.as_ref().is_some_and(|f| Arc::ptr_eq(f, engine)) {
            found.take();
        }
    }

    /// Folds a marker an earlier version kept in a service's own directory (`lambda/containers-used`, `ecs/containers-used`: one
    /// engine each) into this one, and removes it.
    pub fn adopt_marker(&self, older: &Path) {
        if let Some(file) = &self.settings.marker {
            self.marked().adopt(file, older);
        }
    }

    /// Notes, before a container is created on `about`'s engine, that this server starts containers there: a start after a crash
    /// looks for what it left on that engine.
    pub fn starting(&self, about: &About) {
        if let Some(file) = &self.settings.marker {
            self.marked().starting(file, &about.socket);
        }
    }

    /// Whether this server noted it started containers (on any engine) and has not swept since: what an earlier run may have left
    /// running. Reads one file; contacts nothing.
    #[must_use]
    pub fn ever_started(&self) -> bool {
        self.settings
            .marker
            .as_ref()
            .is_some_and(|f| !crate::marker::read(f).is_empty())
    }

    fn marked(&self) -> std::sync::MutexGuard<'_, crate::marker::Marked> {
        self.marked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Removes what earlier runs left on each engine the marker lists, once after a start; how many. An engine that does not
    /// answer stays listed for the next start; one swept leaves the list unless this run started a container on it. No
    /// marker: nothing is contacted.
    pub async fn sweep_leftovers(&self) -> usize {
        let Some(file) = &self.settings.marker else {
            return 0;
        };
        let engines = self.marked().sweep_begins(file);
        let mut swept = BTreeSet::new();
        let mut removed = 0;
        for socket in engines {
            match connect_at(&socket).await {
                Ok(engine) => match self.sweep(engine.as_ref()).await {
                    Ok(n) => {
                        removed += n;
                        swept.insert(socket);
                    }
                    Err(e) => tracing::warn!(
                        "containers: leftovers on {} could not be listed: {e}",
                        socket.display()
                    ),
                },
                Err(e) => tracing::debug!(
                    "containers: leftovers not looked for, {} did not answer: {e}",
                    socket.display()
                ),
            }
        }
        self.marked().sweep_ended(file, &swept);
        if removed > 0 {
            tracing::info!("containers: removed {removed} left by an earlier run");
        }
        removed
    }

    /// The socket that will be tried before one is found: the user's, else the one doze handed (empty when neither).
    fn unfound_socket(&self) -> String {
        if self.settings.socket.trim().is_empty() {
            self.handed_socket().to_owned()
        } else {
            self.settings.socket.clone()
        }
    }

    /// The gateway's address for a container on `about`'s engine (`handed.rs` says which and why): by the instance's own
    /// `.doze` name on doze's engine, at the advertised port when that is on this machine's loopback, else `None`: by
    /// `about`'s route to this machine at the port the gateway listens on. The advertised host is looked up once.
    pub async fn gateway_for(&self, about: &About) -> Option<String> {
        let names = self.names(about);
        let host = about.host().ok()?;
        let advertised = &self.settings.advertised;
        let addrs = self
            .named
            .get_or_init(|| async {
                let Some((host, port)) = authority(advertised) else {
                    return Vec::new();
                };
                match tokio::net::lookup_host((host.as_str(), port)).await {
                    Ok(found) => found.map(|a| a.ip()).collect(),
                    Err(e) => {
                        tracing::debug!("containers: {host} does not resolve here ({e})");
                        Vec::new()
                    }
                }
            })
            .await;
        let url = gateway_url(advertised, names, host, addrs);
        match &url {
            Some(u) => tracing::debug!("containers: functions reach the gateway at {u}"),
            None => tracing::debug!(
                "containers: functions reach the gateway by {host} at the port it listens on"
            ),
        }
        url
    }

    /// Whether a container on `about`'s engine reaches a `.doze` name: the engine doze handed reaches the one it handed, and
    /// doze's engine found without being handed (an older doze) any; both only from a VM, whose engine carries it to this Mac.
    pub(crate) fn names(&self, about: &About) -> Names<'_> {
        match &about.route {
            HostRoute::Name(_) if self.uses_handed() => self
                .settings
                .handed
                .as_ref()
                .map_or(Names::Not, |h| Names::Handed(&h.host_name)),
            HostRoute::Name(_) if about.kind == Kind::DozeContainers => Names::Found,
            _ => Names::Not,
        }
    }

    /// Removes every container of this server (its owner label, and its scope, or the scope an earlier version gave ECS's tasks:
    /// `<scope>-ecs`) that an earlier run started (what a server that did not stop cleanly left); how many.
    ///
    /// # Errors
    /// The engine could not list them.
    pub async fn sweep(&self, engine: &dyn Engine) -> Result<usize, Error> {
        let mut removed = 0;
        let owner = BTreeMap::from([(OWNER_LABEL.to_owned(), self.owner())]);
        let scope = &self.settings.scope;
        let older = format!("{scope}-ecs");
        for id in engine.list(&owner).await? {
            let Some(c) = engine.inspect(&id).await? else {
                continue;
            };
            let ours = c
                .labels
                .get(SCOPE_LABEL)
                .is_some_and(|s| s == scope || *s == older);
            if !ours || c.labels.get(RUN_LABEL) == Some(&self.run) {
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

impl Default for Containers {
    /// No socket named, nothing handed, nothing noted: an engine is looked for where one usually is.
    fn default() -> Self {
        Self::new(Settings::default())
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
