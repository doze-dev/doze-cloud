//! The ids SES makes: message ids, feedback ids, verification and DKIM tokens, and ARNs.

/// A random UUID (version 4), lower case.
pub(crate) fn uuid() -> Result<String, aws_seal::random::NoRandomness> {
    aws_seal::random::uuid_v4()
}

/// A message id in SES's form: `0100` and the time in milliseconds as twelve hex digits, a UUID, and `-000000`
/// (`0100018c3a2e1f3b-6e5b6b4a-....-000000`). The time first makes ids sort in the order they were sent.
pub(crate) fn message_id(now_ms: i64) -> Result<String, aws_seal::random::NoRandomness> {
    Ok(format!("0100{:012x}-{}-000000", now_ms.max(0), uuid()?))
}

/// A feedback id, as a bounce or complaint carries it: the same form as a message id. A report's id, never a key, so it is
/// made as a request id is (which never fails: see [`aws_wire::RequestId`]).
pub(crate) fn feedback_id(now_ms: i64) -> String {
    format!(
        "0100{:012x}-{}-000000",
        now_ms.max(0),
        aws_wire::RequestId::new()
    )
}

/// Random lower-case letters and digits, `n` of them (a DKIM token is 32, a verification token 44 in base64).
pub(crate) fn token(n: usize) -> Result<String, aws_seal::random::NoRandomness> {
    aws_seal::random::text(b"abcdefghijklmnopqrstuvwxyz234567", n)
}

/// The ARN of an identity.
pub(crate) fn identity_arn(region: &str, account: &str, name: &str) -> String {
    format!("arn:aws:ses:{region}:{account}:identity/{name}")
}

/// The key of a record: its region, then its name (names are case-sensitive for templates and sets; callers lower-case an address
/// or domain first).
pub(crate) fn key(region: &str, name: &str) -> String {
    format!("{region}/{name}")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_message_id_has_ses_shape_and_sorts_by_time() {
        let a = message_id(1_700_000_000_000).unwrap();
        let b = message_id(1_700_000_000_001).unwrap();
        assert_eq!(a.len(), 60);
        assert!(a.starts_with("0100018bcfe56800-"));
        assert!(a.ends_with("-000000"));
        assert!(a < b);
    }

    #[test]
    fn a_token_has_the_length_asked_from_its_alphabet() {
        let t = token(32).unwrap();
        assert_eq!(t.len(), 32);
        assert!(
            t.bytes()
                .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
        );
    }
}
