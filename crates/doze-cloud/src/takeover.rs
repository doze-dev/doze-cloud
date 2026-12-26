//! Capacity providers and task sets an older doze-cloud kept in the gateway's held book, handed to ECS, which keeps them itself
//! now. Once, at a start: ECS has them on disk before they leave the book, so a stop between the two does them again, to no effect.

use std::collections::BTreeMap;
use std::sync::Arc;

use aws_ecs::Ecs;
use aws_gateway::held::{Held, Older};

/// The API's name in the held book.
const API: &str = "ECS";

/// The held book and the service that takes from it.
pub(crate) struct Takeover {
    held: Arc<Held>,
    ecs: Arc<Ecs>,
}

impl Takeover {
    pub(crate) fn new(held: &Arc<Held>, ecs: &Arc<Ecs>) -> Self {
        Self {
            held: Arc::clone(held),
            ecs: Arc::clone(ecs),
        }
    }

    /// Hands over what there is. Nothing here stops the server: what cannot be read or written is said in the log and stays in the
    /// book for the next start. ECS is opened only when the book holds something of its.
    pub(crate) async fn run(&self) {
        let older = match self.held.older(API, &aws_ecs::TAKEN_OVER).await {
            Ok(older) => older,
            Err(e) => {
                tracing::warn!(
                    "ecs: what an earlier doze-cloud stored for capacity providers and task sets could not be read: {e}"
                );
                return;
            }
        };
        let mut regions: BTreeMap<String, Vec<Older>> = BTreeMap::new();
        for r in older {
            regions.entry(r.region.clone()).or_default().push(r);
        }
        for (region, found) in regions {
            let given = found
                .iter()
                .map(|r| aws_ecs::Older {
                    account: r.account.clone(),
                    family: r.family.clone(),
                    fields: r.fields.clone(),
                    tags: r.tags.clone(),
                    created_ms: r.created_ms,
                    updated_ms: r.updated_ms,
                })
                .collect();
            let taken = match self.ecs.take_over(&region, given).await {
                Ok(taken) => taken,
                Err(e) => {
                    tracing::warn!(region, "ecs: not taken over yet: {}", e.message);
                    continue;
                }
            };
            let done: Vec<Older> = found
                .into_iter()
                .zip(taken)
                .filter_map(|(r, taken)| taken.then_some(r))
                .collect();
            if let Err(e) = self.held.handed_over(API, &done).await {
                tracing::warn!(region, "ecs: taken over, but still in the held store: {e}");
            }
        }
    }
}
