//! The invocations a region still owes: each is a row from the moment its schedule fires (in the write that plans the schedule's next
//! fire, or deletes it) until it was delivered, dead-lettered or given up. So a process that stops between the two, or while an
//! invocation waits for another try, makes it when it starts again ([`Core::owed_again`]; not one the new process fired itself, `aws_actor::InHand`). A target may then be called twice for one
//! fire, with the same execution id; never not at all.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::Shared;
use crate::core::{Core, Request};
use crate::fire::Invocation;

/// An invocation as its row holds it. Keyed by its execution id.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Owed {
    schedule_arn: String,
    account: String,
    region: String,
    /// The target as JSON.
    target: String,
    scheduled_ms: i64,
    /// The attempts that failed so far.
    tries: u32,
}

impl Core {
    /// Fires `inv`: it is owed, and handed out to be made.
    pub(crate) fn owe(&mut self, inv: Invocation) {
        let row = Owed {
            schedule_arn: inv.schedule_arn.clone(),
            account: inv.account.clone(),
            region: inv.region.clone(),
            target: inv.target.to_string(),
            scheduled_ms: inv.scheduled_ms,
            tries: inv.tries,
        };
        self.owed.insert(inv.execution_id.clone(), row);
        self.fired.push(inv);
    }

    /// At a start: hands out what an earlier run still owed.
    pub(crate) fn owed_again(&mut self) {
        let left = self.owed.iter().map(|(id, o)| Invocation {
            schedule_arn: o.schedule_arn.clone(),
            account: o.account.clone(),
            region: o.region.clone(),
            target: serde_json::from_str(&o.target).unwrap_or(serde_json::Value::Null),
            scheduled_ms: o.scheduled_ms,
            execution_id: id.to_owned(),
            tries: o.tries,
        });
        self.fired.extend(left);
    }

    /// Notes that the invocation `id` failed `tries` times, or (`None`) that it is over.
    pub(crate) fn note_owed(&mut self, id: &str, tries: Option<u32>) {
        match tries {
            None => {
                self.owed.remove(id);
            }
            Some(n) => {
                if let Some(o) = self.owed.get_mut(id) {
                    o.tries = n;
                }
            }
        }
    }
}

/// Tells the region's actor how far `inv` is ([`Core::note_owed`]), and waits until that is on disk.
pub(crate) async fn note(sh: &Arc<Shared>, inv: &Invocation, tries: Option<u32>) {
    let Some(driver) = &sh.driver else {
        return;
    };
    let ask = Request::Owed {
        id: inv.execution_id.clone(),
        tries,
    };
    let saved = match driver.ask(&inv.region, ask).await {
        Ok((_, mut answer)) => driver.saved(&inv.region, answer.durable.take()).await,
        Err(e) => Err(e),
    };
    match saved {
        Ok(()) if tries.is_none() => sh.in_hand.over(&inv.execution_id),
        Ok(()) => {}
        // The row stays as it was: the invocation is made again after the next start.
        Err(e) => {
            tracing::warn!(schedule = %inv.schedule_arn, "EventBridge Scheduler could not note how an invocation went: {}", e.message);
        }
    }
}
