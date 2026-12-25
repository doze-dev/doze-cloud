//! The networks this server makes on an engine (one a cluster of ECS), and who removes them. A network lives while something of
//! this run uses it: whoever needs one counts itself in ([`Containers::network_use`]), and the last one out removes it
//! ([`Containers::network_done`]), when the engine is awake anyway. What a run that ended without that left goes with its
//! containers, in the sweep after a start (`sweep.rs`).
//!
//! Both removals follow one rule: only a network with this server's labels, and only one that no container is on, running or
//! stopped. Counting in waits for a removal under way, so a network is never taken from under a task about to join it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::api::{About, Engine, Error};
use crate::lazy::Containers;

/// Who uses which network: the engine's socket and the network's name, and how many.
pub(crate) type InUse = tokio::sync::Mutex<BTreeMap<(PathBuf, String), usize>>;

/// One use of a network, given back with [`Containers::network_done`].
#[derive(Debug)]
#[must_use = "a use that is not given back keeps the network until the next start"]
pub struct NetworkUse {
    socket: PathBuf,
    name: String,
}

/// What a removal of networks did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Taken {
    /// Removed.
    pub(crate) removed: usize,
    /// Ours and still there: a container is on it, or the engine refused.
    pub(crate) left: usize,
}

impl Containers {
    /// Counts one more user of the network `name` on `about`'s engine: from here until the use is given back, nothing of this
    /// server removes it. Contacts nothing.
    pub async fn network_use(&self, about: &About, name: &str) -> NetworkUse {
        let used = NetworkUse {
            socket: about.socket.clone(),
            name: name.to_owned(),
        };
        let mut all = self.networks.lock().await;
        *all.entry((used.socket.clone(), used.name.clone()))
            .or_default() += 1;
        used
    }

    /// Makes sure the network of `used` is on `engine`, with this server's labels and `extra`.
    ///
    /// # Errors
    /// The engine could not make it.
    pub async fn network_ready(
        &self,
        engine: &dyn Engine,
        used: &NetworkUse,
        extra: &[(&str, &str)],
    ) -> Result<(), Error> {
        let mut labels = self.owner_labels();
        labels.extend(
            extra
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
        );
        match engine.network_create(&used.name, &labels).await {
            Err(e) if e.status != 409 && !e.message.contains("already exists") => Err(e),
            _ => Ok(()),
        }
    }

    /// Gives a use back; the last one out removes the network, when nothing is on it.
    pub async fn network_done(&self, engine: &dyn Engine, used: NetworkUse) {
        let NetworkUse { socket, name } = used;
        let key = (socket, name);
        let mut all = self.networks.lock().await;
        if let Some(n) = all.get_mut(&key)
            && *n > 1
        {
            *n -= 1;
            return;
        }
        all.remove(&key);
        // Held while the engine is asked: whoever counts in next makes the network again.
        if let Err(e) = self.take_networks(engine, |name| name == key.1).await {
            tracing::warn!("containers: the network {} was not removed: {e}", key.1);
        }
    }

    /// Removes this server's networks on `engine` that nothing of this run uses.
    pub(crate) async fn sweep_networks(&self, engine: &dyn Engine) -> Result<Taken, Error> {
        let all = self.networks.lock().await;
        let socket = &engine.about().socket;
        self.take_networks(engine, |name| {
            !all.keys().any(|(s, n)| s == socket && n == name)
        })
        .await
    }

    /// Removes the networks on `engine` that carry this server's labels, that `which` picks, and that no container is on.
    async fn take_networks(
        &self,
        engine: &dyn Engine,
        which: impl Fn(&str) -> bool,
    ) -> Result<Taken, Error> {
        let mut ours = engine.networks(&self.owner_label()).await?;
        ours.retain(|n| self.in_scope(&n.labels) && which(&n.name));
        let mut taken = Taken::default();
        if ours.is_empty() {
            return Ok(taken);
        }
        let joined = engine.networks_joined().await?;
        for n in ours {
            if joined.contains(&n.id) || joined.contains(&n.name) {
                tracing::debug!("containers: the network {} has containers on it", n.name);
                taken.left += 1;
                continue;
            }
            match engine.network_remove(&n.id).await {
                Ok(()) => taken.removed += 1,
                Err(e) => {
                    tracing::warn!("containers: the network {} was not removed: {e}", n.name);
                    taken.left += 1;
                }
            }
        }
        Ok(taken)
    }
}
