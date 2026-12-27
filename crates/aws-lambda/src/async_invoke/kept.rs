//! Accepted asynchronous events on disk: a row in the region's file from before the `202` until the event is over, with the attempts
//! that failed. What a stop or a kill leaves is run after the next start ([`Inner::resume_events`]), so an event may run twice
//! (killed between its end and the removal of its row) and is never lost.

use std::sync::Arc;

use aws_wire::ApiError;
use aws_wire::service::Caller;
use bytes::Bytes;
use serde::{Deserialize, Serialize};

use super::Event;
use crate::Inner;
use crate::core::{Answer, Ask, Core, Out};

/// The table; added after the first ones, so a file made before opens without it.
pub(crate) const TABLE: &str = "async-events";
pub(crate) const WHAT: &str = "asynchronous event";

/// An event as its row holds it. Keyed by the time it was accepted (hex, so the oldest is first) and an id.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Row {
    name: String,
    qualifier: Option<String>,
    /// Whom it runs for: the parts of the [`Caller`] who invoked it.
    access_key_id: String,
    account_id: String,
    endpoint: String,
    service: Option<String>,
    session_token: Option<String>,
    payload: Vec<u8>,
    context: Option<String>,
    accepted_ms: i64,
    /// The attempts that failed so far.
    attempts: i64,
}

/// What the actor is asked about the events.
#[derive(Debug)]
pub(crate) enum EventAsk {
    Keep(String, Box<Row>),
    /// So many attempts failed.
    Failed(String, i64),
    /// It is over.
    Over(String),
    /// Every one there is (at a start).
    All,
}

impl Core {
    pub(crate) fn event_asked(&mut self, ask: EventAsk) -> Answer {
        match ask {
            EventAsk::Keep(key, row) => self.events.insert(key, *row),
            EventAsk::Failed(key, attempts) => {
                if let Some(row) = self.events.get_mut(&key) {
                    row.attempts = attempts;
                }
            }
            EventAsk::Over(key) => {
                self.events.remove(&key);
            }
            EventAsk::All => {
                let all = self.events.iter();
                return Answer::Events(all.map(|(k, r)| (k.to_owned(), r.clone())).collect());
            }
        }
        let (reply, durable) = match self.flush() {
            Ok(ack) => (Ok(Out::default()), ack),
            Err(e) => (
                Err(ApiError::internal(format!("could not save: {e}"))),
                None,
            ),
        };
        Answer::Reply {
            reply,
            durable,
            retire: Vec::new(),
            wake: crate::durable::Wake::default(),
        }
    }
}

impl Event {
    fn row(&self) -> Row {
        let c = self.caller.clone();
        Row {
            name: self.name.clone(),
            qualifier: self.qualifier.clone(),
            access_key_id: c.access_key_id,
            account_id: c.account_id,
            endpoint: c.endpoint,
            service: c.service,
            session_token: c.session_token,
            payload: self.payload.to_vec(),
            context: self.context.clone(),
            accepted_ms: self.accepted_ms,
            attempts: self.attempts,
        }
    }

    fn of(region: &str, key: String, row: Row) -> Self {
        Self {
            key,
            name: row.name,
            qualifier: row.qualifier,
            region: region.to_owned(),
            caller: Caller {
                access_key_id: row.access_key_id,
                account_id: row.account_id,
                region: region.to_owned(),
                endpoint: row.endpoint,
                service: row.service,
                session_token: row.session_token,
            },
            payload: Bytes::from(row.payload),
            context: row.context,
            accepted_ms: row.accepted_ms,
            attempts: row.attempts,
        }
    }
}

impl Inner {
    /// Puts the event on disk.
    ///
    /// # Errors
    /// It could not be saved: the invoke is to be refused, not accepted.
    pub(super) async fn keep(&self, e: &Event) -> Result<(), ApiError> {
        // In hand before its row is there: a start that is reading the rows leaves it alone.
        let _ = self.in_hand.take(&e.key);
        self.event_ask(&e.region, EventAsk::Keep(e.key.clone(), Box::new(e.row())))
            .await
            .inspect_err(|_| self.in_hand.over(&e.key))
    }

    /// Notes how many attempts of the event failed (it runs again after a wait).
    pub(super) async fn note_failed(&self, e: &Event, attempts: i64) {
        let _ = self
            .note(e, EventAsk::Failed(e.key.clone(), attempts))
            .await;
    }

    /// The event is over: its row goes.
    pub(super) async fn note_over(&self, e: &Event) {
        if self.note(e, EventAsk::Over(e.key.clone())).await {
            self.in_hand.over(&e.key);
        }
    }

    /// `false` when it could not be saved.
    async fn note(&self, e: &Event, ask: EventAsk) -> bool {
        let noted = self.event_ask(&e.region, ask).await;
        if let Err(why) = &noted {
            // The row stays as it was: the event runs again after the next start.
            tracing::warn!(function = %e.name, "how an asynchronous invocation went could not be noted: {}", why.message);
        }
        noted.is_ok()
    }

    async fn event_ask(&self, region: &str, ask: EventAsk) -> Result<(), ApiError> {
        match self.ask(region, Ask::Event(ask)).await? {
            Answer::Reply { reply, durable, .. } => {
                self.driver.saved(region, durable).await?;
                reply.map(|_| ())
            }
            _ => Err(ApiError::internal("Lambda answered with something else")),
        }
    }

    /// Queues what an earlier run accepted and did not finish, the oldest first; not what this one accepted meanwhile.
    pub(crate) async fn resume_events(self: &Arc<Self>) {
        let start = self.in_hand.resuming();
        for region in self.driver.regions() {
            match self.ask(&region, Ask::Event(EventAsk::All)).await {
                Ok(Answer::Events(all)) => {
                    for (key, row) in all.into_iter().filter(|(key, _)| start.take(key)) {
                        self.enqueue_kept(Event::of(&region, key, row));
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(
                        region,
                        "asynchronous invocations left by an earlier run could not be read: {}",
                        e.message
                    );
                }
            }
        }
    }
}
