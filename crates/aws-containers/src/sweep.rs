//! The sweep after a start: what a run that did not stop cleanly left on the engines the marker lists (`marker.rs`), its
//! containers first and then their networks and volumes, which nothing holds once the containers are gone. Only what carries this server's owner
//! label and its scope is ever removed.

use std::collections::BTreeSet;

use crate::api::{Engine, Error};
use crate::lazy::{Containers, RUN_LABEL, connect_at};
use crate::networks::Taken;

impl Containers {
    /// Removes what earlier runs left on each engine the marker lists, once after a start; how many containers, networks and volumes. An
    /// engine that does not answer, or that keeps something of theirs, stays listed for the next start; one swept leaves the list
    /// unless this run started a container on it. No marker: nothing is contacted.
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
                    Ok(t) => {
                        removed += t.removed;
                        if t.left == 0 {
                            swept.insert(socket);
                        }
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
            tracing::info!(
                "containers: removed {removed} containers, networks and volumes left by an earlier run"
            );
        }
        removed
    }

    /// Removes every container of this server that an earlier run started, then every network of it that nothing uses and the
    /// volumes those containers had.
    ///
    /// # Errors
    /// The engine could not list them.
    pub(crate) async fn sweep(&self, engine: &dyn Engine) -> Result<Taken, Error> {
        let mut taken = Taken::default();
        for id in engine.list(&self.owner_label()).await? {
            let Some(c) = engine.inspect(&id).await? else {
                continue;
            };
            if !self.in_scope(&c.labels) || c.labels.get(RUN_LABEL) == Some(&self.run) {
                continue;
            }
            match engine.remove(&id).await {
                Ok(()) => taken.removed += 1,
                Err(e) => {
                    tracing::warn!(
                        "containers: a leftover container {id} could not be removed: {e}"
                    );
                    taken.left += 1;
                }
            }
        }
        for more in [
            self.sweep_networks(engine).await?,
            self.sweep_volumes(engine).await?,
        ] {
            taken.removed += more.removed;
            taken.left += more.left;
        }
        Ok(taken)
    }
}
