//! One rule for what follows a service actor's answer, for every service that saves or acts.
//!
//! An actor changes its records in memory and answers at once; the change goes to the writer, and an [`Ack`] says when it is
//! on disk. What the answer asks to be done next (start a task's containers, retire a function's processes, wake a stream's
//! readers: its effects) is done only once the change is on disk, and is done whether or not the caller still waits. So:
//!
//! - [`Owner::settle`] waits for the save and then runs the effects on a task of the service's own task set. A caller that goes
//!   away (a client that closed its connection, a peer that timed out) drops only its wait for the reply.
//! - [`Owner::saved`], for an answer with nothing to do after it but reply, waits in the caller (no task in the common case); a
//!   caller that goes away mid-wait hands the wait to a task, so a save that failed is still acted on.
//! - A save that failed is never acted on: the effects are dropped, the caller is told "could not save", and the actor is told
//!   to rest, so its next call opens it from what is on disk. A failed write fails the database until it is opened again
//!   (`doze-store`): every change queued behind it fails the same way, so memory and disk disagree for no longer than the
//!   actor's queue.
//! - Code already on a task of the service (a timer, a poller) waits with [`Owner::after`]; a deadline's settle, which is not
//!   told its region, with [`Owner::after_tick`]; an actor that waited for its own save, with [`Owner::reopen_soon`].
//!
//! | State | Event | Next |
//! |---|---|---|
//! | answered, nothing to save | - | effects run, the reply given |
//! | answered, nothing to save | an earlier change, the call's or another caller's, is still being saved | the reply given from memory, which holds that change: if its save then fails, the change is gone, and this reply showed what the disk never held (a read does not wait for earlier saves: every read after a write would then wait for its flush) |
//! | answered, saving | the save is on disk | effects run, the reply given (to whoever still waits) |
//! | answered, saving | the save failed | effects dropped, "could not save" given once the actor has rested (its next call reopens it from disk) |
//! | answered, saving | the caller goes away | the wait, and the effects after it, go on on the service's task |
//! | rested after a failure | a change queued behind the failed one fails too | rested again: already resting, nothing more happens |
//! | a deadline's save failed | (its region is not known) | every running actor of the service rests: each reopens from disk |
//! | inside the actor, its own save failed | - | it rests once it has answered (`Reopen`); the next call reopens it from disk |
//! | the server is stopping | a settle the task set no longer runs | "doze-cloud is stopping" given |

mod data;
mod driver;
mod forgotten;
mod in_hand;
pub mod store;

pub use data::{DataAsk, DataCall, DataReply};
pub use driver::{Answered, Driver, SendData};
pub use forgotten::Forgotten;
pub use in_hand::{InHand, Resuming};

use std::future::Future;
use std::path::Path;

use doze_runtime::Tasks;
use doze_store::Ack;
use tokio::sync::oneshot;

/// A service's actors, by the name their `Keyed` or `Lazy` was made with, and the task set they run on.
#[derive(Clone, Debug)]
pub struct Owner {
    tasks: Tasks,
    name: &'static str,
}

/// Why a settle gave no output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsettled {
    /// The save failed (the reason): nothing was acted on, and the actor was rested so it reopens from disk.
    NotSaved(String),
    /// The server is stopping: the task set ran nothing more.
    Stopping,
}

impl std::fmt::Display for Unsettled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotSaved(why) => write!(f, "could not save: {why}"),
            Self::Stopping => f.write_str("doze-cloud is stopping"),
        }
    }
}

impl std::error::Error for Unsettled {}

/// The key a `Keyed` actor opened on `dir` was made with: the region named by `<home dir>/regions/<key>`, else `home`.
#[must_use]
pub fn key_of(dir: &Path, home: &str) -> String {
    let parent = dir.parent().and_then(Path::file_name);
    match (parent, dir.file_name()) {
        (Some(p), Some(k)) if p == "regions" => k.to_string_lossy().into_owned(),
        _ => home.to_owned(),
    }
}

impl Owner {
    /// The actors named `name` (`"ecs"`), on `tasks`: those of the service's `Ctx`.
    #[must_use]
    pub fn new(tasks: Tasks, name: &'static str) -> Self {
        Self { tasks, name }
    }

    /// Settles an answer of the actor of `key` (its region; empty for an actor that has none) on a task of the service: waits
    /// for every save in `saved`, then runs `then` (the answer's effects) and gives what it returns. A save that failed runs
    /// nothing and rests the actor. The caller may stop waiting at any point; the settle goes on.
    ///
    /// # Errors
    /// See [`Unsettled`].
    pub async fn settle<S, T, F>(&self, key: &str, saved: S, then: F) -> Result<T, Unsettled>
    where
        S: IntoIterator<Item = Ack>,
        S::IntoIter: Send + 'static,
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let (me, key, saved) = (self.clone(), key.to_owned(), saved.into_iter());
        self.tasks.spawn(async move {
            let out = match me.after(&key, saved).await {
                Ok(()) => Ok(then.await),
                Err(e) => Err(e),
            };
            // WHY: the caller may have stopped waiting; what was settled was settled all the same.
            drop(tx.send(out));
        });
        rx.await.unwrap_or(Err(Unsettled::Stopping))
    }

    /// Waits for every save in `saved` (an answer with nothing to do after it but reply), in the caller; a caller that goes away
    /// first hands the rest of the wait to a task. A save that failed rests the actor of `key`.
    ///
    /// # Errors
    /// See [`Unsettled`].
    pub async fn saved<S>(&self, key: &str, saved: S) -> Result<(), Unsettled>
    where
        S: IntoIterator<Item = Ack>,
        S::IntoIter: Send + 'static,
    {
        let mut wait = Waiting {
            owner: self,
            key,
            now: None,
            rest: Some(saved.into_iter()),
        };
        loop {
            let Some(ack) = wait.rest.as_mut().and_then(Iterator::next) else {
                wait.rest = None;
                return Ok(());
            };
            let done = wait.now.insert(ack).await;
            wait.now = None;
            if let Err(e) = done {
                wait.rest = None;
                return Err(self.failed(key, &e.to_string()).await);
            }
        }
    }

    /// [`Owner::saved`] for code already on a task of the service (a timer's, a poller's): waits, and rests the actor of `key` if
    /// a save failed.
    ///
    /// # Errors
    /// See [`Unsettled`].
    pub async fn after<S: IntoIterator<Item = Ack>>(
        &self,
        key: &str,
        saved: S,
    ) -> Result<(), Unsettled> {
        for ack in saved {
            if let Err(e) = ack.await {
                return Err(self.failed(key, &e.to_string()).await);
            }
        }
        Ok(())
    }

    /// For a deadline's settle, which is not told its region: waits, and if a save failed rests every running actor of the
    /// service (each reopens from disk; what they hold is on disk but for the failed change). Whether all was saved.
    pub async fn after_tick<S: IntoIterator<Item = Ack>>(&self, saved: S) -> bool {
        for ack in saved {
            if let Err(e) = ack.await {
                tracing::warn!(
                    "{}: a timer's change could not be saved ({e}); what is on disk is read again",
                    self.name
                );
                let rests = self.tasks.rests();
                for seen in rests.seen() {
                    if seen.name == self.name && seen.live {
                        rests.rest(self.name, &seen.key).await;
                    }
                }
                return false;
            }
        }
        true
    }

    /// From inside the actor of `key`, which waited for its own save and saw it fail: it is told to rest once it has answered
    /// (it cannot wait for its own rest), so its next call opens it from disk.
    pub fn reopen_soon(&self, key: &str, why: &str) {
        tracing::warn!(
            "{} {key}: a change could not be saved ({why}); what is on disk is read again",
            self.name
        );
        let (tasks, name, key) = (self.tasks.clone(), self.name, key.to_owned());
        self.tasks.spawn(async move {
            tasks.rests().rest(name, &key).await;
        });
    }

    /// A save of the actor of `key` failed: it is rested (on a task, so a caller that goes away does not stop it), and what to
    /// tell the caller, once it has rested.
    async fn failed(&self, key: &str, why: &str) -> Unsettled {
        tracing::warn!(
            "{} {key}: a change could not be saved ({why}); what is on disk is read again",
            self.name
        );
        let (tx, rx) = oneshot::channel();
        let (tasks, name, k) = (self.tasks.clone(), self.name, key.to_owned());
        self.tasks.spawn(async move {
            tasks.rests().rest(name, &k).await;
            tx.send(()).ok();
        });
        // WHY: the reply waits for the rest, so the caller's next call finds the actor reopened from disk; a stop ends it too.
        drop(rx.await);
        Unsettled::NotSaved(why.to_owned())
    }
}

/// An actor's handle on its own rest, for a save it waits for inside itself (where waiting for its rest would never end).
#[derive(Clone, Debug)]
pub struct Reopen {
    owner: Owner,
    key: String,
}

impl Reopen {
    /// The actor of the service `name` opened in `ctx` (its key from `ctx.dir`; `home` is the region kept in the service's own
    /// directory).
    #[must_use]
    pub fn new(ctx: &doze_runtime::Ctx, name: &'static str, home: &str) -> Self {
        Self {
            owner: Owner::new(ctx.tasks.clone(), name),
            key: key_of(&ctx.dir, home),
        }
    }

    /// A save it waited for failed: it rests once it has answered, and its next call opens it from disk.
    pub fn soon(&self, why: &str) {
        self.owner.reopen_soon(&self.key, why);
    }

    /// Waits for what the actor flushed (`flushed`) to be on disk; if the flush or the save failed, the actor reopens soon (when
    /// `reopen` is given). The reason, if it failed.
    pub async fn saved<E: std::fmt::Display>(
        reopen: Option<&Self>,
        flushed: Result<Option<Ack>, E>,
    ) -> Result<(), String> {
        let out = match flushed {
            Ok(Some(ack)) => ack.await.map_err(|e| e.to_string()),
            Ok(None) => Ok(()),
            Err(e) => Err(e.to_string()),
        };
        if let (Err(why), Some(me)) = (&out, reopen) {
            me.soon(why);
        }
        out
    }
}

/// Saves waited for in the caller's future: dropped before they resolved, the wait moves to a task of the service.
struct Waiting<'a, I: Iterator<Item = Ack> + Send + 'static> {
    owner: &'a Owner,
    key: &'a str,
    /// The save being waited for.
    now: Option<Ack>,
    /// The saves not yet waited for; `None` once the wait ended.
    rest: Option<I>,
}

impl<I: Iterator<Item = Ack> + Send + 'static> Drop for Waiting<'_, I> {
    fn drop(&mut self) {
        let Some(rest) = self.rest.take() else {
            return;
        };
        let saved: Vec<Ack> = self.now.take().into_iter().chain(rest).collect();
        if saved.is_empty() {
            return;
        }
        let (owner, key) = (self.owner.clone(), self.key.to_owned());
        self.owner.tasks.spawn(async move {
            // WHY: nobody waits for the reply; a save that failed has rested the actor all the same.
            drop(owner.after(&key, saved).await);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::key_of;
    use std::path::Path;

    #[test]
    fn a_keyed_actors_key_is_its_region_directory_or_the_home_region() {
        assert_eq!(key_of(Path::new("/d/sqs"), "us-east-1"), "us-east-1");
        assert_eq!(
            key_of(Path::new("/d/sqs/regions/eu-west-1"), "us-east-1"),
            "eu-west-1"
        );
    }
}
