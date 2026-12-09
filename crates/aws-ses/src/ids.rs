//! The ids SES makes: message ids, feedback ids, verification and DKIM tokens, and ARNs.

/// A random UUID (version 4), lower case.
pub(crate) fn uuid() -> String {
    aws_wire::RequestId::new().to_string()
}

/// A message id in SES's form: `0100` and the time in milliseconds as twelve hex digits, a UUID, and `-000000`
/// (`0100018c3a2e1f3b-6e5b6b4a-....-000000`). The time first makes ids sort in the order they were sent.
pub(crate) fn message_id(now_ms: i64) -> String {
    format!("0100{:012x}-{}-000000", now_ms.max(0), uuid())
}

/// A feedback id, as a bounce or complaint carries it: the same form as a message id.
pub(crate) fn feedback_id(now_ms: i64) -> String {
    message_id(now_ms)
}

/// Random lower-case letters and digits, `n` of them (a DKIM token is 32, a verification token 44 in base64).
pub(crate) fn token(n: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut bytes = vec![0u8; n];
    // WHY: without randomness the token is all `a`s: a local token proves nothing anyway.
    if getrandom_fill(&mut bytes).is_err() {
        bytes.fill(0);
    }
    bytes
        .iter()
        .map(|b| {
            let i = usize::from(*b) % ALPHABET.len();
            char::from(ALPHABET.get(i).copied().unwrap_or(b'a'))
        })
        .collect()
}

fn getrandom_fill(bytes: &mut [u8]) -> Result<(), ()> {
    // A UUID's hex digits are random: they feed the token without a second source of randomness in the crate.
    let mut filled = 0;
    while filled < bytes.len() {
        let id = uuid().replace('-', "");
        for pair in id.as_bytes().chunks(2) {
            let Some(slot) = bytes.get_mut(filled) else {
                return Ok(());
            };
            let text = std::str::from_utf8(pair).map_err(|_| ())?;
            *slot = u8::from_str_radix(text, 16).map_err(|_| ())?;
            filled += 1;
        }
    }
    Ok(())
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
        let a = message_id(1_700_000_000_000);
        let b = message_id(1_700_000_000_001);
        assert_eq!(a.len(), 60);
        assert!(a.starts_with("0100018bcfe56800-"));
        assert!(a.ends_with("-000000"));
        assert!(a < b);
    }

    #[test]
    fn a_token_has_the_length_asked_from_its_alphabet() {
        let t = token(32);
        assert_eq!(t.len(), 32);
        assert!(
            t.bytes()
                .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
        );
    }
}
