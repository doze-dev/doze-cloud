//! The id of a request: a random UUID, lower case, as `x-amzn-RequestId` carries it.

use std::fmt;

/// A request's id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestId(String);

impl RequestId {
    /// A fresh random id (UUID version 4).
    #[must_use]
    pub fn new() -> Self {
        Self(aws_seal::random::uuid_v4().unwrap_or_else(|_| sequential()))
    }

    /// The id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// WHY: a request id names a request in a log, a trace and an answer's header, and is never a stored key; with no randomness it is
/// the run's next number in a UUID's shape, unique within the run, so a request is not failed for want of one. An id that is
/// kept (a message's, an event's) comes from `aws_seal::random` and fails instead.
fn sequential() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("00000000-0000-4000-8000-{n:012x}")
}

impl Default for RequestId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for RequestId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_a_version_4_uuid_and_differs_each_time() {
        let a = RequestId::new();
        let s = a.as_str();
        assert_eq!(s.len(), 36);
        assert_eq!(s.as_bytes().get(14), Some(&b'4'));
        assert!(matches!(
            s.as_bytes().get(19),
            Some(b'8' | b'9' | b'a' | b'b')
        ));
        assert_ne!(a, RequestId::new());
    }
}
