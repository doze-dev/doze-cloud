//! Values a held answer needs and its input did not give: ids and ARNs in AWS's shapes, names, enum values, numbers. Each is made
//! from the record's key and the member's name, so the same record answers the same id every time it is read, and each is held to
//! the member's constraints (length, pattern, enum) as far as a candidate can meet them.

use aws_schema::patterns::Patterns;
use aws_schema::tables::{MemberRef, RangeRef, Tables};

/// What a value is made from.
#[derive(Debug)]
pub(super) struct Ctx<'a> {
    pub(super) tables: &'static Tables,
    pub(super) patterns: Patterns,
    pub(super) account: &'a str,
    pub(super) region: &'a str,
    /// The signing name (`ssm`), for ARNs.
    pub(super) service: &'a str,
    /// The record's key: every id is made from it.
    pub(super) seed: &'a str,
    /// When the record was made and last changed, in seconds.
    pub(super) created: f64,
    pub(super) updated: f64,
}

/// Status words an answer is given when its enum has one: a held resource is there and ready.
const READY: &[&str] = &[
    "ACTIVE",
    "Active",
    "active",
    "ENABLED",
    "Enabled",
    "AVAILABLE",
    "Available",
    "SUCCESS",
    "Success",
    "SUCCEEDED",
    "Succeeded",
    "COMPLETED",
    "Completed",
    "CREATED",
    "Created",
    "READY",
    "Ready",
    "OK",
];

/// FNV-1a over the parts, with a seed so two hashes of the same parts differ.
fn hash(seed: u64, parts: &[&str]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64 ^ seed;
    for p in parts {
        for b in p.bytes().chain([0xff]) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// 32 hex digits from the parts.
pub(super) fn hex32(parts: &[&str]) -> String {
    format!("{:016x}{:016x}", hash(1, parts), hash(2, parts))
}

/// A UUID-shaped id from the parts.
pub(super) fn uuid(parts: &[&str]) -> String {
    let h = hex32(parts);
    let at = |a: usize, b: usize| h.get(a..b).unwrap_or("0");
    format!(
        "{}-{}-4{}-a{}-{}",
        at(0, 8),
        at(8, 12),
        at(13, 16),
        at(17, 20),
        at(20, 32)
    )
}

/// A fresh key for a record whose input names nothing: unique per call.
pub(super) fn fresh(now_ms: i64) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    uuid(&[
        &now_ms.to_string(),
        &n.to_string(),
        &std::process::id().to_string(),
    ])
}

/// The literal a pattern starts with (`mw-` of `^mw-[0-9a-f]{17}$`).
fn literal_prefix(pattern: &str) -> String {
    let body = pattern.strip_prefix('^').unwrap_or(pattern);
    let mut out: String = body
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == ':')
        .collect();
    let next = body.chars().nth(out.chars().count());
    if matches!(next, Some('{' | '*' | '+' | '?')) {
        out.pop();
    }
    out
}

/// `camelCase` or `PascalCase` as `kebab-case`.
pub(super) fn kebab(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push('-');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

impl Ctx<'_> {
    /// Whether `s` meets the constraints of member `m`.
    pub(super) fn fits(&self, m: &MemberRef<'_>, s: &str) -> bool {
        let Some(c) = self.tables.cons(m.cons).filter(|_| m.cons != 0) else {
            return true;
        };
        let n = s.chars().count() as u64;
        if c.len_min.is_some_and(|a| n < a) || c.len_max.is_some_and(|b| n > b) {
            return false;
        }
        if c.enum_set != 0 && !self.tables.enum_has(c.enum_set, s) {
            return false;
        }
        c.pattern
            .is_none_or(|p| self.patterns.matches(m.cons, p, s))
    }

    /// The first candidate that fits the member; else a string made from its pattern; else the first candidate.
    fn pick(&self, m: &MemberRef<'_>, candidates: Vec<String>) -> String {
        if let Some(c) = candidates.iter().find(|c| self.fits(m, c)) {
            return c.clone();
        }
        let pattern = self
            .tables
            .cons(m.cons)
            .filter(|_| m.cons != 0)
            .and_then(|c| c.pattern);
        let seed = hash(3, &[self.seed, m.name]);
        let least = self
            .tables
            .cons(m.cons)
            .and_then(|c| c.len_min)
            .unwrap_or(0);
        let stretch = u32::try_from(least).unwrap_or(0);
        pattern
            .and_then(|p| {
                (0..24)
                    .filter_map(|v| {
                        super::regex::make(p, seed, v % 12, if v < 12 { 0 } else { stretch })
                    })
                    .find(|s| self.fits(m, s))
            })
            .or_else(|| candidates.into_iter().next())
            .unwrap_or_default()
    }

    fn enum_value(&self, set: u32) -> Option<String> {
        let values = self.tables.enum_values(set);
        READY
            .iter()
            .find(|r| values.contains(r))
            .copied()
            .or_else(|| values.first().copied())
            .map(str::to_owned)
    }

    /// An id for member `m` of this record.
    pub(super) fn id(&self, m: &MemberRef<'_>) -> String {
        let parts = [self.seed, m.name];
        let h = hex32(&parts);
        let pattern = self
            .tables
            .cons(m.cons)
            .and_then(|c| c.pattern)
            .unwrap_or("");
        let prefix = literal_prefix(pattern);
        let cut = |n: usize| h.get(..n).unwrap_or(&h).to_owned();
        self.pick(
            m,
            vec![
                format!("{prefix}{}", cut(17)),
                uuid(&parts),
                cut(32),
                cut(10),
                h.chars()
                    .filter(char::is_ascii_digit)
                    .chain("000000000000".chars())
                    .take(12)
                    .collect(),
                format!("{prefix}{}", cut(8)),
            ],
        )
    }

    /// An ARN for member `m` of this record.
    pub(super) fn arn(&self, m: &MemberRef<'_>, family: &str) -> String {
        let stem = ["Arn", "ARN", "arn"]
            .iter()
            .find_map(|s| m.name.strip_suffix(s))
            .unwrap_or("");
        let what = if stem.is_empty() {
            kebab(family)
        } else {
            kebab(stem)
        };
        let base = format!("arn:aws:{}:{}:{}", self.service, self.region, self.account);
        self.pick(
            m,
            vec![
                format!("{base}:{what}/{}", self.seed),
                format!("{base}:{what}:{}", self.seed),
                format!("{base}:{what}/{}", uuid(&[self.seed])),
                format!("{base}:{what}:{}", uuid(&[self.seed])),
            ],
        )
    }

    /// A string for member `m` that the record does not hold.
    pub(super) fn string(&self, m: &MemberRef<'_>, family: &str) -> String {
        let set = self.tables.cons(m.cons).map_or(0, |c| c.enum_set);
        if m.cons != 0 && set != 0 {
            return self.enum_value(set).unwrap_or_default();
        }
        let n = m.name;
        let lower = n.to_ascii_lowercase();
        if lower.ends_with("arn") {
            return self.arn(m, family);
        }
        if lower == "accountid" || lower.starts_with("owner") {
            return self.pick(m, vec![self.account.to_owned(), self.id(m)]);
        }
        if lower == "region" {
            return self.region.to_owned();
        }
        if lower.ends_with("id") {
            return self.id(m);
        }
        if lower.ends_with("status") {
            // A status the model leaves open: what a client waiting for the resource reads as ready.
            return self.pick(m, vec!["ACTIVE".to_owned(), "Active".to_owned()]);
        }
        if lower.ends_with("state") {
            // A state the model leaves open is most often switched on or off (an insight rule's `RuleState`).
            return self.pick(m, vec!["ENABLED".to_owned(), "ACTIVE".to_owned()]);
        }
        let seed = self.seed.to_owned();
        self.pick(
            m,
            vec![
                seed,
                "doze".to_owned(),
                "1".to_owned(),
                "a".to_owned(),
                self.id(m),
            ],
        )
    }

    /// An integer within member `m`'s range.
    pub(super) fn int(&self, m: &MemberRef<'_>) -> i64 {
        match self
            .tables
            .cons(m.cons)
            .filter(|_| m.cons != 0)
            .and_then(|c| c.range)
        {
            Some(RangeRef::Int(min, _)) => min.unwrap_or(0).max(0),
            Some(RangeRef::Float(min, _)) => min.unwrap_or(0.0).max(0.0) as i64,
            None => 0,
        }
    }

    /// A time for member `m`: when the record changed for a name that says so, else when it was made.
    pub(super) fn time(&self, m: &MemberRef<'_>) -> f64 {
        let lower = m.name.to_ascii_lowercase();
        if ["modif", "updat", "last", "changed"]
            .iter()
            .any(|w| lower.contains(w))
        {
            self.updated
        } else {
            self.created
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_stable_and_shaped() {
        assert_eq!(hex32(&["a", "b"]), hex32(&["a", "b"]));
        assert_ne!(hex32(&["a", "b"]), hex32(&["ab"]));
        assert_eq!(uuid(&["x"]).len(), 36);
        assert_eq!(literal_prefix("^mw-[0-9a-f]{17}$"), "mw-");
        assert_eq!(literal_prefix("^ab{2}$"), "a");
        assert_eq!(kebab("anomalyDetector"), "anomaly-detector");
        assert_ne!(fresh(1), fresh(1));
    }
}
