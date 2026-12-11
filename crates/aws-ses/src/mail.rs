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
    /// Text the subject, the sender or any recipient contains (any case): the console's one search box. Bodies are not read.
    pub(crate) q: Option<String>,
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
        to && from && subject && since && region && self.q.as_deref().is_none_or(|q| searched(q, m))
    }
}

/// Whether `q` is in the subject, the sender or a recipient of `m`, any case.
fn searched(q: &str, m: &Mail) -> bool {
    let q = q.trim().to_lowercase();
    let has = |t: &str| t.to_lowercase().contains(&q);
    has(&m.subject)
        || has(&m.source)
        || m.from.iter().any(|a| has(a))
        || m.destinations().iter().any(|a| has(a))
}

/// One address among the recipients of the kept mail: how many messages went to it, and when the newest did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Recipient {
    pub(crate) address: String,
    pub(crate) count: usize,
    pub(crate) latest_ms: i64,
}

/// Every recipient (To, Cc and Bcc, each address once a message, any case) of `mail`, the newest first.
pub(crate) fn recipients<'a>(mail: impl IntoIterator<Item = &'a Mail>) -> Vec<Recipient> {
    let mut by: std::collections::HashMap<String, Recipient> = std::collections::HashMap::new();
    for m in mail {
        let mut seen = std::collections::HashSet::new();
        for a in m.destinations() {
            let address = crate::address::bare(&a);
            let key = address.to_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            let r = by.entry(key).or_insert(Recipient {
                address,
                count: 0,
                latest_ms: i64::MIN,
            });
            r.count += 1;
            r.latest_ms = r.latest_ms.max(m.at_ms);
        }
    }
    let mut out: Vec<Recipient> = by.into_values().collect();
    out.sort_by(|a, b| {
        b.latest_ms
            .cmp(&a.latest_ms)
            .then_with(|| a.address.cmp(&b.address))
    });
    out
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

    /// The recipients of the kept messages `filter` lets through (its `limit` aside), and how many messages those are.
    pub(crate) fn sent_recipients(&self, filter: &Filter) -> (Vec<Recipient>, usize) {
        let all = Filter {
            limit: None,
            ..filter.clone()
        };
        let mail = self.sent(&all);
        (recipients(mail.iter().copied()), mail.len())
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
