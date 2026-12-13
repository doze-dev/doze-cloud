//! The one source of randomness the services draw on: ids (a version id, a receipt handle, an upload id, a UUID), tokens, keys and
//! nonces. Every draw is from the operating system and unbiased. When the system has no randomness to give, the draw fails and
//! the caller fails with it: an id is never made from zeros or the clock, where two could silently be the same.

use std::fmt;

/// The system's randomness as a generator, for a library that draws its own (an RSA key's primes); it fails as [`fill`] does.
pub use getrandom::SysRng;

/// The system gave no randomness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoRandomness;

impl fmt::Display for NoRandomness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the operating system gave no randomness")
    }
}

impl std::error::Error for NoRandomness {}

/// Fills `buf` with random bytes.
///
/// # Errors
/// [`NoRandomness`].
pub fn fill(buf: &mut [u8]) -> Result<(), NoRandomness> {
    getrandom::fill(buf).map_err(|_| NoRandomness)
}

/// `N` random bytes.
///
/// # Errors
/// [`NoRandomness`].
pub fn bytes<const N: usize>() -> Result<[u8; N], NoRandomness> {
    let mut out = [0_u8; N];
    fill(&mut out)?;
    Ok(out)
}

/// A random number below `n`, with no bias; 0 when `n` is 0.
///
/// # Errors
/// [`NoRandomness`].
pub fn below(n: usize) -> Result<usize, NoRandomness> {
    let Some(n) = u64::try_from(n).ok().filter(|n| *n > 0) else {
        return Ok(0);
    };
    // Reject the top of the range that would make some results likelier than others.
    let zone = u64::MAX - (u64::MAX % n);
    loop {
        let x = u64::from_le_bytes(bytes::<8>()?);
        if x < zone {
            return Ok(usize::try_from(x % n).unwrap_or_default());
        }
    }
}

/// `n` characters drawn evenly from `alphabet` (at most 256 of them; an empty alphabet gives an empty text).
///
/// # Errors
/// [`NoRandomness`].
pub fn text(alphabet: &[u8], n: usize) -> Result<String, NoRandomness> {
    let Ok(len) = u16::try_from(alphabet.len()) else {
        return Ok(String::new());
    };
    if len == 0 || len > 256 {
        return Ok(String::new());
    }
    // A byte at or past `zone` is drawn again, so each character is as likely as the next.
    let zone = 256 - (256 % len);
    let mut out = String::with_capacity(n);
    let mut pool = [0_u8; 64];
    while out.len() < n {
        fill(&mut pool)?;
        for b in pool {
            if out.len() == n {
                break;
            }
            if u16::from(b) < zone
                && let Some(c) = alphabet.get(usize::from(u16::from(b) % len))
            {
                out.push(char::from(*c));
            }
        }
    }
    Ok(out)
}

/// `n` random bytes as lower-case hex.
///
/// # Errors
/// [`NoRandomness`].
pub fn hex(n: usize) -> Result<String, NoRandomness> {
    let mut b = vec![0_u8; n];
    fill(&mut b)?;
    Ok(aws_core::hex::encode(&b))
}

/// A version 4 UUID, lower case.
///
/// # Errors
/// [`NoRandomness`].
pub fn uuid_v4() -> Result<String, NoRandomness> {
    let mut b = bytes::<16>()?;
    if let Some(x) = b.get_mut(6) {
        *x = (*x & 0x0f) | 0x40;
    }
    if let Some(x) = b.get_mut(8) {
        *x = (*x & 0x3f) | 0x80;
    }
    let h = aws_core::hex::encode(&b);
    let part = |r: std::ops::Range<usize>| h.get(r).unwrap_or_default();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        part(0..8),
        part(8..12),
        part(12..16),
        part(16..20),
        part(20..32)
    ))
}

/// `n` random letters and digits.
///
/// # Errors
/// [`NoRandomness`].
pub fn alphanumeric(n: usize) -> Result<String, NoRandomness> {
    text(
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
        n,
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn ids_have_their_shape_and_differ() {
        let u = uuid_v4().unwrap();
        assert_eq!(u.len(), 36);
        assert_eq!(u.as_bytes().get(14), Some(&b'4'));
        assert!(matches!(
            u.as_bytes().get(19),
            Some(b'8' | b'9' | b'a' | b'b')
        ));
        assert_ne!(u, uuid_v4().unwrap());
        assert_eq!(hex(6).unwrap().len(), 12);
        let t = text(b"abc", 500).unwrap();
        assert_eq!(t.len(), 500);
        assert!(t.chars().all(|c| "abc".contains(c)));
        assert!(text(b"", 5).unwrap().is_empty());
        assert_eq!(below(0).unwrap(), 0);
        assert!((0..1000).all(|_| below(7).is_ok_and(|x| x < 7)));
        assert_eq!(alphanumeric(6).map(|s| s.len()), Ok(6));
    }

    #[test]
    fn every_character_of_an_alphabet_is_drawn_about_as_often() {
        // 36 letters do not divide 256: a plain `% 36` would draw the first 4 about 1.14 times as often as the rest.
        let alphabet = b"abcdefghijklmnopqrstuvwxyz0123456789";
        let t = text(alphabet, 36 * 4000).unwrap();
        let count = |c: u8| t.bytes().filter(|b| *b == c).count();
        let (first, last) = (
            count(b'a') + count(b'b') + count(b'c') + count(b'd'),
            count(b'6') + count(b'7') + count(b'8') + count(b'9'),
        );
        let ratio = first as f64 / last as f64;
        assert!((0.9..1.1).contains(&ratio), "{ratio}");
    }
}
