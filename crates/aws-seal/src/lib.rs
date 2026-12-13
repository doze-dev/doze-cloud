//! How a service keeps a value it was told to keep secret (an SSM `SecureString`, a Secrets Manager secret): AES-256-GCM under a
//! key made once for the data directory, which the service stores beside the values.
//!
//! AWS encrypts with a KMS key. Here the key is the service's own: the value is unreadable on disk and in a plain read, and
//! readable when the caller asks for it open, which is the behaviour a caller can see.

pub mod random;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};

const NONCE: usize = 12;
/// The key's size in bytes.
pub const KEY: usize = 32;

/// A key, ready to seal and open.
#[derive(Debug)]
pub struct Sealer {
    cipher: Aes256Gcm,
}

impl Sealer {
    /// A sealer for `key`, which must be [`KEY`] bytes.
    #[must_use]
    pub fn new(key: &[u8]) -> Option<Self> {
        Aes256Gcm::new_from_slice(key)
            .ok()
            .map(|cipher| Self { cipher })
    }

    #[must_use]
    pub fn seal(&self, plain: &[u8]) -> Option<Vec<u8>> {
        let nonce = random::bytes::<NONCE>().ok()?;
        let sealed = self.cipher.encrypt(&Nonce::from(nonce), plain).ok()?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&sealed);
        Some(out)
    }

    #[must_use]
    pub fn open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        let (nonce, body) = sealed.split_at_checked(NONCE)?;
        let nonce: [u8; NONCE] = nonce.try_into().ok()?;
        self.cipher.decrypt(&Nonce::from(nonce), body).ok()
    }
}

/// A new random key.
#[must_use]
pub fn new_key() -> Option<Vec<u8>> {
    random::bytes::<KEY>().ok().map(|k| k.to_vec())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_sealed_value_opens_only_with_its_key() {
        let a = Sealer::new(&new_key().unwrap()).unwrap();
        let b = Sealer::new(&new_key().unwrap()).unwrap();
        let sealed = a.seal(b"hunter2").unwrap();
        assert_ne!(sealed, b"hunter2");
        assert_eq!(a.open(&sealed).as_deref(), Some(&b"hunter2"[..]));
        assert_eq!(b.open(&sealed), None);
        assert_eq!(a.open(b"short"), None);
    }
}
