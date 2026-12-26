//! Outbound web identity federation: IAM's `EnableOutboundWebIdentityFederation`, `DisableOutboundWebIdentityFederation` and
//! `GetOutboundWebIdentityFederationInfo`, and STS's `GetWebIdentityToken`, which signs a JSON Web Token that says who the caller
//! is, for a service outside AWS to verify.
//!
//! AWS gives each account a unique issuer URL "that hosts the OpenID Connect (OIDC) discovery endpoints at
//! /.well-known/openid-configuration and /.well-known/jwks.json" (IAM model). Here the issuer is on doze-cloud's own endpoint,
//! `<endpoint>/_doze/sts/issuer/<id>`, served without a signature or the local guard (a verifier fetches it as it would AWS's; see
//! `issuer`): so a token doze-cloud signs verifies against doze-cloud itself, by STS's `AssumeRoleWithWebIdentity` once an OpenID
//! Connect provider is registered for the issuer, by API Gateway's JWT authorizer, or by any OIDC library on the machine.
//!
//! The keys (one ES384 and one RS256, the two algorithms the STS model allows) are made when the feature is first enabled and kept
//! in IAM's file. AWS makes new keys when the feature is disabled and enabled again (user guide: "Disabling and re-enabling
//! federation gives new keys"); doze keeps them, so a token issued before stays verifiable.
//!
//! The claims follow the user guide's token-claims page: `iss`, `aud`, `sub` (the caller's ARN), `iat`, `exp`, `jti`, and AWS's own
//! under `https://sts.amazonaws.com/` (`aws_account`, `source_region`, `principal_id`, `request_tags`, and `original_session_exp` for
//! a session). The 20,000-byte payload limit is the guide's. The JWT header (`alg`, `kid`, `typ`) is not documented: (memory).

use aws_wire::ApiError;
use aws_wire::input::In;
use p384::ecdsa::signature::Signer;
use p384::ecdsa::{Signature, SigningKey, VerifyingKey};
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey};
use rsa::traits::PublicKeyParts;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::answer::secs;
use crate::core::Core;
use crate::held::Pref;
use crate::session::Session;

/// The preference the feature is kept under.
const PREF: &str = "outbound-federation";
/// Where an issuer lives on doze-cloud's endpoint.
pub(crate) const ISSUER_PATH: &str = "/_doze/sts/issuer/";
/// The user guide: "TIP and Scope claims count toward the 20,000-byte JWT payload limit."
const MAX_PAYLOAD: usize = 20_000;
/// The model: "If not specified, the default duration is 300 seconds".
const DEFAULT_SECS: i64 = 300;
const RSA_BITS: usize = 2048;

/// The account's outbound federation: its issuer id, whether tokens are given out, and the keys that sign them.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Outbound {
    pub(crate) id: String,
    pub(crate) enabled: bool,
    /// The P-384 private scalar.
    pub(crate) ec: Vec<u8>,
    /// The RSA key as a PKCS #8 document.
    pub(crate) rsa: Vec<u8>,
}

/// The issuer URL of issuer `id` on `endpoint`.
pub(crate) fn issuer(endpoint: &str, id: &str) -> String {
    format!("{}{ISSUER_PATH}{id}", endpoint.trim_end_matches('/'))
}

/// base64url without padding, as a token writes it.
pub(crate) fn b64url(bytes: &[u8]) -> String {
    aws_core::base64::encode(bytes)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_owned()
}

/// A key id: the first 16 hex digits of the SHA-256 of the public key's bytes.
fn kid(public: &[u8]) -> String {
    Sha256::digest(public)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Outbound {
    /// A new issuer with new keys.
    fn new() -> Option<Self> {
        let ec = (0..16).find_map(|_| {
            let bytes = aws_seal::random::bytes::<48>().ok()?;
            SigningKey::from_slice(&bytes).ok().map(|_| bytes.to_vec())
        })?;
        let rsa = rsa::PrivateKey::new(&mut aws_seal::random::SysRng, RSA_BITS).ok()?;
        Some(Self {
            id: aws_seal::random::uuid_v4().ok()?,
            enabled: true,
            ec,
            rsa: rsa.to_pkcs8_der().ok()?.as_bytes().to_vec(),
        })
    }

    fn ec_key(&self) -> Option<SigningKey> {
        SigningKey::from_slice(&self.ec).ok()
    }

    fn rsa_key(&self) -> Option<rsa::PrivateKey> {
        rsa::PrivateKey::from_pkcs8_der(&self.rsa).ok()
    }

    /// The public keys, as the issuer's `jwks.json` lists them.
    pub(crate) fn jwks(&self) -> Value {
        let mut keys = Vec::new();
        if let Some(k) = self.ec_key() {
            let point = VerifyingKey::from(&k).to_sec1_point(false);
            let raw = point.as_bytes();
            if let (Some(x), Some(y)) = (raw.get(1..49), raw.get(49..97)) {
                keys.push(json!({"kty": "EC", "use": "sig", "alg": "ES384", "crv": "P-384", "kid": kid(raw),
                    "x": b64url(x), "y": b64url(y)}));
            }
        }
        if let Some(k) = self.rsa_key() {
            let public = k.to_public_key();
            let n = public.n().to_be_bytes();
            let e = public.e().to_be_bytes();
            let trim = |b: &[u8]| {
                b.iter()
                    .skip_while(|x| **x == 0)
                    .copied()
                    .collect::<Vec<u8>>()
            };
            keys.push(
                json!({"kty": "RSA", "use": "sig", "alg": "RS256", "kid": kid(&n),
                "n": b64url(&trim(&n)), "e": b64url(&trim(&e))}),
            );
        }
        json!({ "keys": keys })
    }

    /// The token: `claims` signed with `alg` (`ES384` or `RS256`).
    fn sign(&self, alg: &str, claims: &Value) -> Option<String> {
        let keys = self.jwks();
        let kid = keys
            .get("keys")?
            .as_array()?
            .iter()
            .find(|k| k.get("alg").and_then(Value::as_str) == Some(alg))?
            .get("kid")?
            .clone();
        let header = json!({"alg": alg, "kid": kid, "typ": "JWT"});
        let signed = format!(
            "{}.{}",
            b64url(header.to_string().as_bytes()),
            b64url(claims.to_string().as_bytes())
        );
        let signature = if alg == "ES384" {
            let sig: Signature = self.ec_key()?.try_sign(signed.as_bytes()).ok()?;
            sig.to_bytes().to_vec()
        } else {
            self.rsa_key()?
                .pkcs1v15_sign::<rsa::sha2::Sha256>(signed.as_bytes())
                .ok()?
        };
        Some(format!("{signed}.{}", b64url(&signature)))
    }
}

fn disabled() -> ApiError {
    ApiError::modeled(
        "FeatureDisabledException",
        "Outbound identity federation is already disabled for this account.",
    )
}

impl Core {
    fn outbound(&self) -> Option<&Outbound> {
        match self.held.prefs.get(PREF) {
            Some(Pref::Outbound(o)) => Some(o),
            _ => None,
        }
    }

    fn keep_outbound(&mut self, o: Outbound) {
        self.held.prefs.insert(PREF.to_owned(), Pref::Outbound(o));
    }

    /// `EnableOutboundWebIdentityFederation`: the issuer, made the first time.
    pub(crate) fn enable_outbound(&mut self, r: &In<'_>) -> Result<Value, ApiError> {
        let o = match self.outbound().cloned() {
            Some(o) if o.enabled => {
                return Err(ApiError::modeled(
                    "FeatureEnabledException",
                    "Outbound identity federation is already enabled for this account.",
                ));
            }
            Some(mut o) => {
                o.enabled = true;
                o
            }
            None => Outbound::new()
                .ok_or_else(|| ApiError::internal("could not make the issuer's signing keys"))?,
        };
        let out = json!({"IssuerIdentifier": issuer(&r.caller().endpoint, &o.id)});
        self.keep_outbound(o);
        Ok(out)
    }

    /// `DisableOutboundWebIdentityFederation`: no more tokens; the issuer's keys stay published for the tokens already given.
    pub(crate) fn disable_outbound(&mut self) -> Result<Value, ApiError> {
        let mut o = self
            .outbound()
            .filter(|o| o.enabled)
            .cloned()
            .ok_or_else(disabled)?;
        o.enabled = false;
        self.keep_outbound(o);
        Ok(Value::Null)
    }

    /// `GetOutboundWebIdentityFederationInfo`. (memory) An account that never enabled the feature is answered the model's
    /// `FeatureDisabled`; one that enabled and disabled it is told its issuer and `false`.
    pub(crate) fn outbound_info(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let o = self.outbound().ok_or_else(|| {
            ApiError::modeled(
                "FeatureDisabledException",
                "Outbound identity federation is not enabled for this account.",
            )
        })?;
        Ok(json!({
            "IssuerIdentifier": issuer(&r.caller().endpoint, &o.id),
            "JwtVendingEnabled": o.enabled,
        }))
    }

    /// The public keys of issuer `id`, if it is this account's.
    pub(crate) fn issuer_keys(&self, id: &str) -> Option<Value> {
        self.outbound().filter(|o| o.id == id).map(Outbound::jwks)
    }

    /// STS `GetWebIdentityToken`.
    pub(crate) fn web_identity_token(&self, r: &In<'_>) -> Result<Value, ApiError> {
        let o = self.outbound().filter(|o| o.enabled).ok_or_else(|| {
            ApiError::modeled(
                "OutboundWebIdentityFederationDisabledException",
                "The outbound web identity federation feature is not enabled for this account. Enable it with EnableOutboundWebIdentityFederation.",
            )
        })?;
        let alg = r.s("SigningAlgorithm");
        if alg != "ES384" && alg != "RS256" {
            return Err(ApiError::new(
                400,
                "ValidationError",
                format!(
                    "1 validation error detected: Value '{alg}' at 'signingAlgorithm' failed to satisfy constraint: Member must satisfy enum value set: [RS256, ES384]"
                ),
            ));
        }
        let now = self.now_ms();
        let expires = now + r.int("DurationSeconds").unwrap_or(DEFAULT_SECS) * 1000;
        let session = r
            .caller()
            .session_token
            .as_deref()
            .and_then(|t| Session::verify(t, &self.account().signing_key, now).ok());
        if let Some(s) = &session
            && s.expires_ms < expires
        {
            return Err(ApiError::modeled(
                "SessionDurationEscalationException",
                "The requested token duration would extend the session beyond its original expiration time.",
            ));
        }
        let claims = self.token_claims(r, session.as_ref(), now, expires, &o.id)?;
        if claims.to_string().len() > MAX_PAYLOAD {
            return Err(ApiError::modeled(
                "JWTPayloadSizeExceededException",
                "The requested token payload size exceeds the maximum allowed size of 20000 bytes.",
            ));
        }
        let token = o
            .sign(alg, &claims)
            .ok_or_else(|| ApiError::internal("could not sign the token"))?;
        Ok(json!({"WebIdentityToken": token, "Expiration": secs(expires)}))
    }

    fn token_claims(
        &self,
        r: &In<'_>,
        session: Option<&Session>,
        now: i64,
        expires: i64,
        id: &str,
    ) -> Result<Value, ApiError> {
        let who = self.identify(r);
        let audiences = r.strings("Audience");
        let aud = match audiences.as_slice() {
            [one] => json!(one),
            _ => json!(audiences),
        };
        let mut aws = Map::new();
        aws.insert("aws_account".into(), json!(who.account));
        aws.insert("source_region".into(), json!(r.region()));
        let principal = session
            .filter(|s| s.kind == crate::session::SessionKind::Role)
            .map_or_else(|| who.arn.clone(), |s| s.subject.clone());
        aws.insert("principal_id".into(), json!(principal));
        if let Some(s) = session {
            aws.insert("original_session_exp".into(), json!(s.expires_ms / 1000));
        }
        let tags = r.key_values("Tags", "Key", "Value");
        if !tags.is_empty() {
            let tags: Map<String, Value> = tags.into_iter().map(|(k, v)| (k, json!(v))).collect();
            aws.insert("request_tags".into(), Value::Object(tags));
        }
        Ok(json!({
            "iss": issuer(&r.caller().endpoint, id),
            "aud": aud,
            "sub": who.arn,
            "iat": now / 1000,
            "exp": expires / 1000,
            "jti": aws_seal::random::uuid_v4()?,
            "https://sts.amazonaws.com/": aws,
        }))
    }
}
