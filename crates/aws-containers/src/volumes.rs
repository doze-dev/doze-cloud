//! The volumes this server makes on an engine (what an ECS task's containers mount). One lives as long as what it was made for
//! says: a task's own goes with the task, and carries this run's label so that one a killed run left goes in the sweep after a
//! start (`sweep.rs`); one that is kept (a shared volume, a file system) carries no run and is never removed here.

use crate::api::{Engine, Error};
use crate::lazy::{Containers, RUN_LABEL};
use crate::networks::Taken;

impl Containers {
    /// Makes sure the volume `name` is on `engine`, with this server's labels and `extra`; `keep`: past this run.
    ///
    /// # Errors
    /// The engine could not make it.
    pub async fn volume_ready(
        &self,
        engine: &dyn Engine,
        name: &str,
        keep: bool,
        extra: &[(&str, &str)],
    ) -> Result<(), Error> {
        let mut labels = if keep {
            self.owner_labels()
        } else {
            self.labels()
        };
        labels.extend(
            extra
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
        );
        engine.volume_create(name, &labels).await
    }

    /// Removes the volumes of tasks an earlier run left. Their containers are gone by then; one a container still holds stays,
    /// as the engine refuses it.
    pub(crate) async fn sweep_volumes(&self, engine: &dyn Engine) -> Result<Taken, Error> {
        let mut taken = Taken::default();
        for v in engine.volumes(&self.owner_label()).await? {
            let earlier = v.labels.get(RUN_LABEL).is_some_and(|r| *r != self.run);
            if !earlier || !self.in_scope(&v.labels) {
                continue;
            }
            match engine.volume_remove(&v.name).await {
                Ok(()) => taken.removed += 1,
                Err(e) => {
                    tracing::warn!("containers: the volume {} was not removed: {e}", v.name);
                    taken.left += 1;
                }
            }
        }
        Ok(taken)
    }
}
