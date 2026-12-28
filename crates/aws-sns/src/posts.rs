//! The POSTs to `http` endpoints a region still owes: each is a row from the call that made it (saved before that call answers) until
//! it was delivered, dead-lettered or given up. A stop or a kill leaves the row, and the next start sends it ([`crate::Sns::resume`]) with
//! the attempts it had left. An endpoint may get a message twice (its `MessageId` is the same), never not at all.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use aws_wire::service::Reply;
use doze_runtime::Tasks;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::core::{Ask, Core};
use crate::dead_letter::DeadLetter;

/// One POST to make, and again under a delivery policy.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Post {
    pub(crate) url: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: String,
    /// The waits between attempts: one per retry.
    pub(crate) retries: Vec<u64>,
    pub(crate) what: String,
    /// Where the message goes when delivery finally fails (the subscription's `RedrivePolicy`).
    pub(crate) dead: Option<DeadLetter>,
    /// When it was made; once an attempt failed, when the first one was made.
    pub(crate) made_ms: i64,
    /// The attempts that failed so far.
    pub(crate) attempts: u32,
}

/// The bytes of the bodies of the POSTs waiting or under way (in the whole process).
static BYTES: AtomicUsize = AtomicUsize::new(0);

/// A POST's place among those waiting or under way, given back when it is dropped.
#[derive(Debug)]
pub(crate) struct Place {
    under_way: Arc<AtomicUsize>,
    bytes: usize,
}

impl Place {
    pub(crate) fn take(under_way: &Arc<AtomicUsize>, bytes: usize) -> Self {
        under_way.fetch_add(1, Ordering::AcqRel);
        BYTES.fetch_add(bytes, Ordering::AcqRel);
        Self {
            under_way: Arc::clone(under_way),
            bytes,
        }
    }

    /// How many bytes are taken.
    pub(crate) fn bytes() -> usize {
        BYTES.load(Ordering::Acquire)
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.under_way.fetch_sub(1, Ordering::AcqRel);
        BYTES.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

/// A POST with its row's key and its place.
#[derive(Debug)]
pub(crate) struct Due {
    pub(crate) key: String,
    pub(crate) post: Post,
    pub(crate) place: Place,
}

impl Core {
    /// Takes the POSTs the call made: a row each, for the write under way, and to be sent once that is on disk.
    pub(crate) fn take_due(&mut self) {
        let made = std::mem::take(
            self.outbox
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        for due in made {
            self.posts.insert(due.key.clone(), due.post.clone());
            self.due.push(due);
        }
    }

    /// Every POST there is a row of: what an earlier run left, and what this one accepted before it asked.
    pub(crate) fn left(&self) -> Vec<Due> {
        self.posts
            .iter()
            .map(|(key, post)| Due {
                key: key.to_owned(),
                post: post.clone(),
                place: Place::take(&self.webhooks, post.body.len()),
            })
            .collect()
    }

    /// Notes that so many attempts of a POST failed since the first, or (`None`) that it is over.
    pub(crate) fn note_post(&mut self, key: &str, tried: Option<(u32, i64)>) {
        match tried {
            None => {
                self.posts.remove(key);
            }
            Some((attempts, since_ms)) => {
                if let Some(post) = self.posts.get_mut(key) {
                    post.attempts = attempts;
                    post.made_ms = since_ms;
                }
            }
        }
    }
}

/// What a POST on its way needs of the service.
#[derive(Clone, Debug)]
pub(crate) struct Way {
    pub(crate) driver: Arc<aws_actor::Driver<Core>>,
    pub(crate) region: String,
    pub(crate) peers: Option<Arc<aws_peers::Peers>>,
    pub(crate) clock: Arc<dyn doze_runtime::Clock>,
    pub(crate) stop: CancellationToken,
    /// The POSTs this process makes, by their rows' keys.
    pub(crate) in_hand: Arc<aws_actor::InHand>,
}

impl Way {
    /// Makes a call of the actor, waits for its save, and sends the POSTs it made.
    pub(crate) async fn call(self, tasks: &Tasks, ask: Ask) -> Reply {
        let (_, mut answer) = self.driver.ask(&self.region, ask).await?;
        self.driver
            .saved(&self.region, answer.durable.take())
            .await?;
        answer.due.retain(|d| self.in_hand.take(&d.key));
        self.send(tasks, answer.due);
        answer.reply
    }

    /// Sends each on a task of its own.
    pub(crate) fn send(&self, tasks: &Tasks, due: Vec<Due>) {
        for d in due {
            tasks.spawn(crate::webhook::send(self.clone(), d));
        }
    }

    /// [`Core::note_post`], waited for.
    pub(crate) async fn note(&self, key: &str, tried: Option<(u32, i64)>) {
        let ask = Ask::Posted {
            key: key.to_owned(),
            tried,
        };
        match self.driver.reply(&self.region, ask).await {
            Ok(_) if tried.is_none() => self.in_hand.over(key),
            Ok(_) => {}
            // The row stays as it was: the POST is made again after the next start.
            Err(e) => tracing::warn!(
                "SNS could not note how an http delivery went: {}",
                e.message
            ),
        }
    }
}
