//! The opt-in relay: when the person names an SMTP server, each sent message is also sent through it, to the recipients the
//! allowlist names and to no one else (the others are left out of `RCPT TO`; the mailbox simulator's addresses never go). Off by
//! default: with no server set, nothing here runs and no connection is made. What it did is kept on the message.

use std::sync::Arc;

use crate::core::{Ask, Core};
use crate::model::{Mail, Relayed};
use crate::settings::Relay;

/// One copy to send.
#[derive(Clone)]
pub(crate) struct Copy {
    pub(crate) relay: Relay,
    pub(crate) id: String,
    pub(crate) from: String,
    pub(crate) to: Vec<String>,
    pub(crate) raw: Vec<u8>,
}

impl std::fmt::Debug for Copy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Copy")
            .field("id", &self.id)
            .field("to", &self.to)
            .finish_non_exhaustive()
    }
}

/// Where a relay's outcome is told: the actor, which notes it on the message.
#[derive(Clone)]
pub(crate) struct Done(pub(crate) Option<Arc<doze_runtime::Lazy<Core>>>);

impl std::fmt::Debug for Done {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Done")
    }
}

impl Core {
    /// What the relay will do with `mail`: nothing when there is no relay; otherwise the allowlisted recipients get a copy (sent
    /// once the answer is on disk) and the rest are noted as skipped.
    pub(crate) fn relay_copy(&mut self, mail: &Mail, raw: &[u8]) -> Option<Relayed> {
        let relay = self.settings.relay.clone()?;
        let (to, skipped): (Vec<String>, Vec<String>) = mail
            .destinations()
            .iter()
            .map(|a| crate::address::bare(a))
            .partition(|a| {
                crate::address::simulated(a).is_none()
                    && relay.allow.iter().any(|p| crate::address::glob(p, a))
            });
        let state = if to.is_empty() { "skipped" } else { "sending" };
        if !to.is_empty() {
            self.outbound.push(crate::deliver::Outbound::Relay(Copy {
                relay,
                id: mail.id.clone(),
                from: crate::address::bare(&mail.source),
                to: to.clone(),
                raw: raw.to_vec(),
            }));
        }
        Some(Relayed {
            state: state.to_owned(),
            to,
            skipped,
            error: None,
            at_ms: self.now_ms(),
        })
    }

    /// Notes what the relay did on the message, when it is still kept.
    pub(crate) fn relayed(&mut self, id: &str, error: Option<String>) {
        let now = self.now_ms();
        if let Some(m) = self.mail.get_mut(id)
            && let Some(r) = &mut m.relay
        {
            r.state = if error.is_some() { "failed" } else { "sent" }.to_owned();
            r.error = error;
            r.at_ms = now;
        }
    }
}

/// Sends `copy` and tells the actor how it went.
pub(crate) async fn send(copy: Copy, done: Done) {
    let outcome = crate::smtp::send(&copy.relay, &copy.from, &copy.to, &copy.raw).await;
    match &outcome {
        Ok(()) => tracing::info!(
            "ses: relayed {} to {} through {}:{}",
            copy.id,
            copy.to.join(", "),
            copy.relay.host,
            copy.relay.port
        ),
        Err(e) => tracing::warn!("ses: the relay did not take {}: {e}", copy.id),
    }
    if let Some(actor) = done.0 {
        let ask = Ask::Local(Box::new(crate::local::LocalCall::Relayed {
            id: copy.id,
            error: outcome.err(),
        }));
        // WHY: the outcome is a note on the message; if the actor is gone, so is the note's reader.
        drop(actor.call(ask).await);
    }
}
