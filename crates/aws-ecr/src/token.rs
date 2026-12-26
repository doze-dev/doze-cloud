//! Login tokens: what `GetAuthorizationToken` hands out and the registry checks. The token is `AWS:<password>` in base64, as
//! ECR's is; the password names the account, when it expires (12 hours on, as ECR's) and a random nonce (no two tokens are the
//! same, as no two of ECR's are), with an HMAC-SHA256 over them under a
//! key of 32 random bytes kept in the data directory (`token.key`, made on the first login), so a `docker login` outlives a
//! restart of doze-cloud and a password cannot be made up. The key is read once and kept.

use std::path::PathBuf;
use std::sync::Mutex;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// How long a token is good for: ECR's 12 hours (the model: "The authorization token is valid for 12 hours").
pub(crate) const LIFETIME_MS: i64 = 12 * 60 * 60 * 1000;

const PREFIX: &str = "dz1";

/// Why a request's credentials are refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Denied {
    /// No `Authorization: Basic` at all.
    Missing,
    /// Not a password this registry issued.
    Invalid,
    /// Issued, and out of time.
    Expired,
}

/// The token key and where it lives.
#[derive(Debug)]
pub(crate) struct Tokens {
    path: PathBuf,
    key: Mutex<Option<[u8; 32]>>,
}

impl Tokens {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            key: Mutex::new(None),
        }
    }

    /// The key, read from its file or, with `make`, made and written. `None` when there is none and none may be made.
    fn key(&self, make: bool) -> Result<Option<[u8; 32]>, String> {
        let mut slot = self
            .key
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(key) = *slot {
            return Ok(Some(key));
        }
        if let Ok(bytes) = std::fs::read(&self.path)
            && let Ok(key) = <[u8; 32]>::try_from(bytes.as_slice())
        {
            *slot = Some(key);
            return Ok(Some(key));
        }
        if !make {
            return Ok(None);
        }
        let key = aws_seal::random::bytes::<32>()
            .map_err(|e| format!("no randomness for the token key: {e}"))?;
        let key = write_key(&self.path, &key)
            .map_err(|e| format!("the token key could not be written: {e}"))?;
        *slot = Some(key);
        Ok(Some(key))
    }

    /// A token for `account`, good until the time answered (ms).
    ///
    /// # Errors
    /// The key could not be made.
    pub(crate) fn mint(&self, account: &str, now_ms: i64) -> Result<(String, i64), String> {
        let key = self.key(true)?.ok_or("no token key")?;
        let expires = now_ms.saturating_add(LIFETIME_MS);
        let nonce = aws_seal::random::bytes::<8>()
            .map_err(|e| format!("no randomness for the token: {e}"))?;
        let nonce = aws_core::hex::encode(&nonce);
        let body = format!("{PREFIX}.{account}.{expires}.{nonce}");
        let password = format!("{body}.{}", sign(&key, &body));
        let token = aws_core::base64::encode(format!("AWS:{password}").as_bytes());
        Ok((token, expires))
    }

    /// The account an `Authorization` header's token was issued for.
    pub(crate) fn check(&self, authorization: Option<&str>, now_ms: i64) -> Result<String, Denied> {
        let encoded = authorization
            .and_then(|a| {
                a.trim()
                    .strip_prefix("Basic ")
                    .or_else(|| a.trim().strip_prefix("basic "))
            })
            .ok_or(Denied::Missing)?;
        let decoded = aws_core::base64::decode(encoded.trim())
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or(Denied::Invalid)?;
        let password = decoded.strip_prefix("AWS:").ok_or(Denied::Invalid)?;
        let (body, mac) = password.rsplit_once('.').ok_or(Denied::Invalid)?;
        let mut parts = body.split('.');
        // A token issued before there was a nonce has none, and is good until it expires.
        let (Some(PREFIX), Some(account), Some(expires), _nonce, None) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            return Err(Denied::Invalid);
        };
        let expires: i64 = expires.parse().map_err(|_| Denied::Invalid)?;
        let key = self.key(false).ok().flatten().ok_or(Denied::Invalid)?;
        if !verify(&key, body, mac) {
            return Err(Denied::Invalid);
        }
        if now_ms >= expires {
            return Err(Denied::Expired);
        }
        Ok(account.to_owned())
    }
}

fn mac_of(key: &[u8; 32], body: &str) -> Option<Hmac<Sha256>> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).ok()?;
    mac.update(body.as_bytes());
    Some(mac)
}

fn sign(key: &[u8; 32], body: &str) -> String {
    mac_of(key, body).map_or_else(String::new, |m| {
        aws_core::hex::encode(&m.finalize().into_bytes())
    })
}

fn verify(key: &[u8; 32], body: &str, hex: &str) -> bool {
    match (mac_of(key, body), aws_core::hex::decode(hex)) {
        (Some(mac), Some(given)) => mac.verify_slice(&given).is_ok(),
        _ => false,
    }
}

/// Writes the key whole, readable by its owner only, unless one is there already: a file of its own linked into place, so two
/// regions making the first token at once agree on one key. Answers the key that is in place.
fn write_key(path: &std::path::Path, key: &[u8; 32]) -> std::io::Result<[u8; 32]> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!(
        "{}.{}",
        std::process::id(),
        aws_core::hex::encode(key.get(..4).unwrap_or_default())
    ));
    std::fs::write(&tmp, key)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    let linked = std::fs::hard_link(&tmp, path);
    drop(std::fs::remove_file(&tmp));
    match linked {
        Ok(()) => Ok(*key),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let bytes = std::fs::read(path)?;
            <[u8; 32]>::try_from(bytes.as_slice())
                .map_err(|_| std::io::Error::other("the token key file is not 32 bytes"))
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(token: &str) -> String {
        format!("Basic {token}")
    }

    #[test]
    fn a_token_is_good_for_its_account_until_it_expires() {
        let dir = aws_testkit::TempDir::new("ecr-token");
        let tokens = Tokens::new(dir.path().join("token.key"));
        let (token, expires) = tokens.mint("123456789012", 1_000).unwrap();
        assert_eq!(expires, 1_000 + LIFETIME_MS);
        let text = String::from_utf8(aws_core::base64::decode(&token).unwrap()).unwrap();
        assert!(text.starts_with("AWS:"), "{text}");
        assert_ne!(tokens.mint("123456789012", 1_000).unwrap().0, token);
        assert_eq!(
            tokens.check(Some(&header(&token)), 2_000),
            Ok("123456789012".into())
        );
        assert_eq!(
            tokens.check(Some(&header(&token)), expires),
            Err(Denied::Expired)
        );
        // A second process on the same directory reads the same key.
        let again = Tokens::new(dir.path().join("token.key"));
        assert_eq!(
            again.check(Some(&header(&token)), 2_000),
            Ok("123456789012".into())
        );
    }

    #[test]
    fn a_password_that_was_not_issued_is_refused() {
        let dir = aws_testkit::TempDir::new("ecr-token-bad");
        let tokens = Tokens::new(dir.path().join("token.key"));
        assert_eq!(tokens.check(None, 0), Err(Denied::Missing));
        let forged = aws_core::base64::encode(b"AWS:dz1.123456789012.99999999999999.00");
        assert_eq!(
            tokens.check(Some(&header(&forged)), 0),
            Err(Denied::Invalid)
        );
        let (token, _) = tokens.mint("123456789012", 0).unwrap();
        let text = String::from_utf8(aws_core::base64::decode(&token).unwrap()).unwrap();
        let other = text.replace("123456789012", "210987654321");
        let other = aws_core::base64::encode(other.as_bytes());
        assert_eq!(tokens.check(Some(&header(&other)), 0), Err(Denied::Invalid));
        assert_eq!(tokens.check(Some("Bearer x"), 0), Err(Denied::Missing));
    }
}
