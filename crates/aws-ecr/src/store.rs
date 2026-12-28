//! The content stores: one `doze_oci_registry::Registry` per region and account, under `registry/<region>/<account>` in ECR's
//! directory, opened on the first request that needs it (a `docker login` does not) and kept open. Every call into one runs on a
//! blocking thread, never on the runtime's.
//!
//! **Garbage collection.** The registry's collector keeps a manifest nothing tags only for its grace period; ECR keeps an untagged
//! image until it is deleted. So before each collection every manifest ECR still lists is asked after by digest (`HEAD`), which
//! the registry counts as use and keeps young; one that did not take (a full disk) ends the collection there; then whatever ECR deleted, and the layers only it used, go once their grace (an
//! hour, the longest a single push may take between its first layer and its manifest) has passed. A collection runs after a
//! delete, at most every five minutes, and on `doze-cloud aws data compact`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use doze_fs::fs::RealFs;
use doze_oci_registry::{Config, Method, Registry, Request};

use crate::core::Effect;

/// One content store.
pub(crate) type Reg = Registry<RealFs>;

/// How long the registry leaves alone what nothing refers to.
const GRACE_MS: i64 = 60 * 60 * 1000;
/// The least time between two collections of one region, unless asked for.
const COLLECT_EVERY_MS: i64 = 5 * 60 * 1000;

/// The registry's clock, read from the service's.
struct Clock(Arc<dyn doze_runtime::Clock>);

impl doze_oci_registry::Clock for Clock {
    fn now_ms(&self) -> i64 {
        self.0.now_ms()
    }
}

/// The content stores of every region and account.
pub(crate) struct Store {
    root: PathBuf,
    clock: Arc<dyn doze_runtime::Clock>,
    open: Mutex<HashMap<(String, String), Arc<Reg>>>,
    collected: Mutex<HashMap<String, i64>>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

/// A manifest a collection must keep: `(account, repository, digest)`.
pub(crate) type Live = Vec<(String, String, String)>;

impl Store {
    pub(crate) fn new(root: PathBuf, clock: Arc<dyn doze_runtime::Clock>) -> Self {
        Self {
            root,
            clock,
            open: Mutex::new(HashMap::new()),
            collected: Mutex::new(HashMap::new()),
        }
    }

    fn dir(&self, region: &str) -> PathBuf {
        self.root.join(region)
    }

    /// Whether `account` has a content store in `region` (nothing is made to find out).
    pub(crate) fn has(&self, region: &str, account: &str) -> bool {
        self.dir(region).join(account).is_dir()
    }

    /// The content store of `account` in `region`, opened (and made) if need be. Blocking.
    pub(crate) fn registry(&self, region: &str, account: &str) -> Result<Arc<Reg>, String> {
        let key = (region.to_owned(), account.to_owned());
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(reg) = open.get(&key) {
            return Ok(Arc::clone(reg));
        }
        let config = Config {
            create_on_push: false,
            gc_grace_ms: GRACE_MS,
            ..Config::default()
        };
        let dir = self.dir(region).join(account);
        let clock = Clock(Arc::clone(&self.clock));
        let reg = Arc::new(Registry::open(RealFs, &dir, config, clock).map_err(|e| e.to_string())?);
        open.insert(key, Arc::clone(&reg));
        Ok(reg)
    }

    /// Opens the content store on a blocking thread.
    pub(crate) async fn open(
        self: &Arc<Self>,
        region: &str,
        account: &str,
    ) -> Result<Arc<Reg>, String> {
        let (me, region, account) = (Arc::clone(self), region.to_owned(), account.to_owned());
        tokio::task::spawn_blocking(move || me.registry(&region, &account))
            .await
            .map_err(|e| e.to_string())?
    }

    /// Carries out what a call asked of the content store (not a push, which the service does itself). Blocking.
    pub(crate) fn apply(&self, region: &str, effects: &[Effect]) -> Result<bool, String> {
        let mut deleted = false;
        for effect in effects {
            match effect {
                Effect::Create { account, repo } => {
                    self.registry(region, account)?
                        .create_repository(repo)
                        .map_err(|e| e.to_string())?;
                }
                Effect::Delete {
                    account,
                    repo,
                    digest,
                } => {
                    send(
                        &*self.registry(region, account)?,
                        Method::Delete,
                        &format!("/v2/{repo}/manifests/{digest}"),
                    );
                    deleted = true;
                }
                Effect::Untag { account, repo, tag } => {
                    send(
                        &*self.registry(region, account)?,
                        Method::Delete,
                        &format!("/v2/{repo}/manifests/{tag}"),
                    );
                }
                Effect::Wipe => self.wipe(region)?,
                Effect::Push(_) | Effect::Immutable { .. } => {}
            }
        }
        Ok(deleted)
    }

    fn wipe(&self, region: &str) -> Result<(), String> {
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        open.retain(|(r, _), _| r != region);
        match std::fs::remove_dir_all(self.dir(region)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }

    /// Whether a collection of `region` is due (and, if so, marks it done now).
    pub(crate) fn due(&self, region: &str, forced: bool) -> bool {
        let now = self.clock.now_ms();
        let mut last = self
            .collected
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let due = forced
            || last
                .get(region)
                .is_none_or(|t| now.saturating_sub(*t) >= COLLECT_EVERY_MS);
        if due {
            last.insert(region.to_owned(), now);
        }
        due
    }

    /// Collects the garbage of every open store of `region`, keeping `live`; answers the bytes freed. Blocking.
    pub(crate) fn collect_blocking(&self, region: &str, live: &Live) -> u64 {
        let stores: Vec<(String, Arc<Reg>)> = {
            let open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
            open.iter()
                .filter(|((r, _), _)| r == region)
                .map(|((_, a), reg)| (a.clone(), Arc::clone(reg)))
                .collect()
        };
        let mut freed = 0;
        for (account, reg) in stores {
            let repos = self.dir(region).join(&account).join("repos");
            let mut listed = live.iter().filter(|(a, _, _)| *a == account);
            if let Some((_, repo, digest)) = listed.find(|(_, repo, digest)| {
                send(
                    &reg,
                    Method::Head,
                    &format!("/v2/{repo}/manifests/{digest}"),
                );
                !young(&repos, repo, digest, self.clock.now_ms())
            }) {
                tracing::warn!(
                    "ecr: the content store of {account} in {region} was not collected: the registry could not note that {repo}@{digest} is in use"
                );
                continue;
            }
            match reg.collect_garbage() {
                Ok(report) => freed += report.bytes_freed,
                Err(e) => tracing::warn!(
                    "ecr: the content store of {account} in {region} could not be collected: {e}"
                ),
            }
        }
        freed
    }
}

/// Whether a collection made now keeps the manifest: the registry's own file for it (`repos/<sha256 of the name>/manifests/`) says
/// it was asked after within the grace. The registry does not say when it could not write that, so it is read here; what cannot be
/// read is taken for old. A manifest the registry does not hold has nothing to keep.
fn young(repos: &Path, repo: &str, digest: &str, now_ms: i64) -> bool {
    let file = repos
        .join(doze_oci::Digest::of(repo.as_bytes()).hex())
        .join("manifests")
        .join(digest.replacen(':', ".", 1));
    let link = match std::fs::read(file) {
        Ok(link) => link,
        Err(e) => return e.kind() == std::io::ErrorKind::NotFound,
    };
    serde_json::from_slice::<serde_json::Value>(&link)
        .ok()
        .and_then(|l| l.get("pushedMs")?.as_i64())
        .is_some_and(|at| now_ms.saturating_sub(at) < GRACE_MS / 4 * 3)
}

/// A request with no body, answered and dropped.
fn send(reg: &Reg, method: Method, path: &str) {
    // WHY: the answer is a status the caller does not need; what matters is the store's state after it.
    drop(reg.handle(Request::new(method, path)));
}
