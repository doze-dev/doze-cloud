//! What an invocation holds while it runs: a place in its function's count of invocations in flight (reserved concurrency), and the
//! process it claimed. Both are given back however the invocation ends: [`Hold::settle`] when it finishes (a caller that hangs up
//! does not end it: it runs to its end on the service's task, as in AWS), and its `Drop` when the task running it is dropped first
//! (the service stops). A process left mid-invocation then is ended, as a timeout ends one: it is not given another invocation
//! while it may still be busy.
//!
//! | State | Event | Next |
//! |---|---|---|
//! | none | [`Hold::take`]: the count is under the reserve | counted |
//! | none | [`Hold::take`]: the reserve is used up | none (throttled) |
//! | counted | [`Hold::claim`]: a process is claimed | counted, claimed |
//! | counted (and claimed) | [`Hold::settle`] | none: the process given back or ended by the caller, the count down |
//! | counted (and claimed) | dropped (the service stops) | none: the process ended, the count down |

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use super::worker::Worker;

/// Invocations in flight, by function (`region/name`).
pub(crate) type Counts = Arc<Mutex<HashMap<String, usize>>>;

/// A place in a function's count, and the process claimed for the invocation.
#[derive(Debug)]
pub(crate) struct Hold {
    counts: Counts,
    function: String,
    worker: Option<Arc<Worker>>,
}

impl Hold {
    /// A place in `function`'s count; `None` when its reserved concurrency is used up.
    pub(crate) fn take(counts: &Counts, function: &str, reserved: Option<i64>) -> Option<Self> {
        let mut m = counts.lock().unwrap_or_else(PoisonError::into_inner);
        let n = m.entry(function.to_owned()).or_insert(0);
        if reserved.is_some_and(|r| i64::try_from(*n).unwrap_or(i64::MAX) >= r) {
            return None;
        }
        *n += 1;
        drop(m);
        Some(Self {
            counts: Arc::clone(counts),
            function: function.to_owned(),
            worker: None,
        })
    }

    /// The process claimed for the invocation: ended if the hold is dropped before it is settled.
    pub(crate) fn claim(&mut self, worker: &Arc<Worker>) {
        self.worker = Some(Arc::clone(worker));
    }

    /// The invocation ended and its caller deals with the process: the hold lets it go, and the count goes down.
    pub(crate) fn settle(mut self) {
        self.worker = None;
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if let Some(w) = self.worker.take() {
            w.kill();
        }
        let mut m = self.counts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = m.get_mut(&self.function) {
            *n = n.saturating_sub(1);
        }
    }
}
