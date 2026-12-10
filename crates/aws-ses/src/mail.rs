//! Sent mail: every accepted message, its metadata in memory and its bytes on disk, bounded to the newest `max_messages` and
//! `max_bytes` (the oldest go first), read back by the test endpoint and the console.

use crate::core::Core;
use crate::model::Mail;

/// What a list of sent mail is narrowed to. Every given test must hold.
#[derive(Clone, Debug, Default)]
pub(crate) struct Filter {
    /// An address among To, Cc and Bcc (any case; `*` globs).
    pub(crate) to: Option<String>,
    /// The sender (`Source` or From; any case; `*` globs).
    pub(crate) from: Option<String>,
    /// Text the subject contains (any case).
    pub(crate) subject: Option<String>,
    /// Sent at or after this time (ms).
    pub(crate) since_ms: Option<i64>,
    /// Only this region.
    pub(crate) region: Option<String>,
    /// At most this many, newest first.
    pub(crate) limit: Option<usize>,
}

/// Whether `pattern` (an address or a glob) names `address`.
fn names(pattern: &str, address: &str) -> bool {
    if pattern.contains('*') || pattern.contains('?') {
        crate::address::glob(pattern, address)
    } else {
        crate::address::bare(address).eq_ignore_ascii_case(pattern.trim())
    }
}

impl Filter {
    pub(crate) fn holds(&self, m: &Mail) -> bool {
        let to = self
            .to
            .as_ref()
            .is_none_or(|p| m.destinations().iter().any(|a| names(p, a)));
        let from = self
            .from
            .as_ref()
            .is_none_or(|p| names(p, &m.source) || m.from.iter().any(|a| names(p, a)));
        let subject = self
            .subject
            .as_ref()
            .is_none_or(|s| m.subject.to_lowercase().contains(&s.to_lowercase()));
        let since = self.since_ms.is_none_or(|t| m.at_ms >= t);
        let region = self.region.as_ref().is_none_or(|r| *r == m.region);
        to && from && subject && since && region
    }
}

impl Core {
    /// Keeps a sent message and its bytes, then drops the oldest past the bounds.
    pub(crate) fn keep(&mut self, mail: Mail, raw: Vec<u8>) {
        self.mail_bytes += mail.size;
        self.raw.put(mail.id.clone(), raw);
        self.mail.insert(mail.id.clone(), mail);
        self.bound();
    }

    /// Drops the oldest messages until no more than the bounds are kept. The newest message is always kept, whatever its size.
    fn bound(&mut self) {
        let (most, bytes) = (self.settings.max_messages.max(1), self.settings.max_bytes);
        while self.mail.len() > most || (self.mail_bytes > bytes && self.mail.len() > 1) {
            let Some(oldest) = self.mail.iter().next().map(|(k, _)| k.to_owned()) else {
                return;
            };
            self.forget_one(&oldest);
        }
    }

    pub(crate) fn forget_one(&mut self, id: &str) {
        if let Some(m) = self.mail.remove(id) {
            self.mail_bytes = self.mail_bytes.saturating_sub(m.size);
            self.raw.delete(id);
        }
    }

    /// The kept messages `filter` lets through, newest first.
    pub(crate) fn sent(&self, filter: &Filter) -> Vec<&Mail> {
        let limit = filter.limit.unwrap_or(usize::MAX);
        let all: Vec<&Mail> = self.mail.iter().map(|(_, m)| m).collect();
        all.into_iter()
            .rev()
            .filter(|m| filter.holds(m))
            .take(limit)
            .collect()
    }

    /// A kept message's bytes.
    pub(crate) fn sent_raw(&self, id: &str) -> Option<Vec<u8>> {
        self.raw.get(self.db.as_ref(), id).ok().flatten()
    }

    /// Removes the messages `filter` lets through; answers how many.
    pub(crate) fn forget_sent(&mut self, filter: &Filter) -> usize {
        let ids: Vec<String> = self.sent(filter).iter().map(|m| m.id.clone()).collect();
        for id in &ids {
            self.forget_one(id);
        }
        ids.len()
    }
}
