//! Google-signed OIDC tokens for Pub/Sub push authentication.
//!
//! Ported from `apps/server/src/stores/google/notifications.ts` `verifyPushToken`: Google issues a
//! JWT signed RS256 with one of its JWKS keys. When `pubsub_audience` is configured the push must
//! carry a valid token for that audience; when `pubsub_service_account` is also configured, the token
//! must name that account with a verified email.
//!
//! The JWKS fetch belongs to the adapter; this module takes the key set so it stays pure, has no
//! clock of its own, and compiles for wasm32.

use base64::Engine;
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::signature::Verifier;
use rsa::{BigUint, RsaPublicKey};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum GoogleTokenError {
    #[error("the token is malformed")]
    Malformed,
    #[error("the token algorithm is not RS256")]
    WrongAlgorithm,
    #[error("no key in the Google JWKS matches the token")]
    UnknownKey,
    #[error("the token signature is invalid")]
    InvalidSignature,
    #[error("the token issuer is not Google")]
    WrongIssuer,
    #[error("the token audience is not the configured Pub/Sub audience")]
    WrongAudience,
    #[error("the token has expired or is not valid yet")]
    Expired,
    #[error("the token was issued for another service account")]
    WrongServiceAccount,
}

/// The claims Google puts in a Pub/Sub push OIDC token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PubSubClaims {
    pub iss: String,
    pub aud: Audience,
    pub exp: i64,
    #[serde(default)]
    pub iat: Option<i64>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub email_verified: Option<bool>,
    #[serde(default)]
    pub sub: Option<String>,
}

/// `aud` is a string or an array of strings in Google tokens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    pub fn matches(&self, expected: &str) -> bool {
        match self {
            Audience::One(a) => a == expected,
            Audience::Many(items) => items.iter().any(|a| a == expected),
        }
    }
}

impl PubSubClaims {
    /// The TypeScript check: `payload.email === email && payload.email_verified === true`.
    pub fn matches_service_account(&self, service_account: &str) -> bool {
        self.email.as_deref() == Some(service_account) && self.email_verified == Some(true)
    }
}

/// A JWK from Google's `https://www.googleapis.com/oauth2/v3/certs` set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RsaJwk {
    pub kty: String,
    #[serde(default)]
    pub kid: Option<String>,
    #[serde(default)]
    pub alg: Option<String>,
    pub n: String,
    pub e: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Jwks {
    #[serde(default)]
    pub keys: Vec<RsaJwk>,
}

#[derive(Debug, Deserialize)]
struct Header {
    alg: String,
    #[serde(default)]
    kid: Option<String>,
}

fn b64url(input: &str) -> Result<Vec<u8>, GoogleTokenError> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(input.trim_end_matches('='))
        .map_err(|_| GoogleTokenError::Malformed)
}

fn b64url_uint(input: &str) -> Result<BigUint, GoogleTokenError> {
    Ok(BigUint::from_bytes_be(&b64url(input)?))
}

pub(crate) fn public_key(jwk: &RsaJwk) -> Result<RsaPublicKey, GoogleTokenError> {
    if jwk.kty != "RSA" {
        return Err(GoogleTokenError::UnknownKey);
    }
    let n = b64url_uint(&jwk.n)?;
    let e = b64url_uint(&jwk.e)?;
    RsaPublicKey::new(n, e).map_err(|_| GoogleTokenError::UnknownKey)
}

/// Verifies a Google OIDC token against a fetched JWKS at the caller's clock (`now`, epoch seconds).
///
/// Signature, algorithm, issuer, audience, expiry and the service-account email are checked here;
/// the caller decides whether the service-account check is required (`authenticated` in the TS).
pub fn verify_pubsub_token(
    token: &str,
    jwks: &Jwks,
    audience: &str,
    now: i64,
) -> Result<PubSubClaims, GoogleTokenError> {
    let mut parts = token.split('.');
    let (Some(header_b64), Some(payload_b64), Some(signature_b64)) =
        (parts.next(), parts.next(), parts.next())
    else {
        return Err(GoogleTokenError::Malformed);
    };
    if parts.next().is_some() {
        return Err(GoogleTokenError::Malformed);
    }
    let header: Header =
        serde_json::from_slice(&b64url(header_b64)?).map_err(|_| GoogleTokenError::Malformed)?;
    if header.alg != "RS256" {
        return Err(GoogleTokenError::WrongAlgorithm);
    }
    let jwk = match header.kid.as_deref() {
        Some(kid) => jwks.keys.iter().find(|key| key.kid.as_deref() == Some(kid)),
        None => jwks.keys.first(),
    }
    .ok_or(GoogleTokenError::UnknownKey)?;
    let key = public_key(jwk)?;
    let signature = Signature::try_from(b64url(signature_b64)?.as_slice())
        .map_err(|_| GoogleTokenError::InvalidSignature)?;
    let signing_input = format!("{header_b64}.{payload_b64}");
    VerifyingKey::<Sha256>::new(key)
        .verify(signing_input.as_bytes(), &signature)
        .map_err(|_| GoogleTokenError::InvalidSignature)?;

    let claims: PubSubClaims =
        serde_json::from_slice(&b64url(payload_b64)?).map_err(|_| GoogleTokenError::Malformed)?;
    if claims.iss != "https://accounts.google.com" && claims.iss != "accounts.google.com" {
        return Err(GoogleTokenError::WrongIssuer);
    }
    if !claims.aud.matches(audience) {
        return Err(GoogleTokenError::WrongAudience);
    }
    if claims.exp <= now {
        return Err(GoogleTokenError::Expired);
    }
    if let Some(iat) = claims.iat
        && iat > now + 60
    {
        return Err(GoogleTokenError::Expired);
    }
    Ok(claims)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::pkcs1v15::SigningKey;
    use rsa::signature::{SignatureEncoding, Signer};
    use rsa::traits::PublicKeyParts;
    use rsa::{RsaPrivateKey, RsaPublicKey};

    fn keypair() -> (RsaPrivateKey, RsaPublicKey) {
        let mut rng = rand::thread_rng();
        let private = RsaPrivateKey::new(&mut rng, 2048).expect("key");
        let public = RsaPublicKey::from(&private);
        (private, public)
    }

    fn jwk(public: &RsaPublicKey, kid: &str) -> RsaJwk {
        let enc = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        RsaJwk {
            kty: "RSA".into(),
            kid: Some(kid.into()),
            alg: Some("RS256".into()),
            n: enc.encode(public.n().to_bytes_be()),
            e: enc.encode(public.e().to_bytes_be()),
        }
    }

    fn token(private: &RsaPrivateKey, kid: &str, claims: &PubSubClaims) -> String {
        let enc = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let header = serde_json::json!({"alg":"RS256","kid":kid,"typ":"JWT"});
        let h = enc.encode(serde_json::to_vec(&header).unwrap());
        let p = enc.encode(serde_json::to_vec(claims).unwrap());
        let signing = SigningKey::<Sha256>::new(private.clone());
        let sig = signing.sign(format!("{h}.{p}").as_bytes());
        format!("{h}.{p}.{}", enc.encode(sig.to_vec()))
    }

    fn claims(exp: i64) -> PubSubClaims {
        PubSubClaims {
            iss: "https://accounts.google.com".into(),
            aud: Audience::One("fr-pubsub".into()),
            exp,
            iat: Some(exp - 3600),
            email: Some("pubsub@project.iam.gserviceaccount.com".into()),
            email_verified: Some(true),
            sub: Some("123".into()),
        }
    }

    #[test]
    fn accepts_a_valid_google_token() {
        let (private, public) = keypair();
        let set = Jwks {
            keys: vec![jwk(&public, "k1")],
        };
        let claims = claims(2_000_000_000);
        let got = verify_pubsub_token(
            &token(&private, "k1", &claims),
            &set,
            "fr-pubsub",
            1_999_999_000,
        )
        .expect("valid");
        assert!(got.aud.matches("fr-pubsub"));
        assert!(got.matches_service_account("pubsub@project.iam.gserviceaccount.com"));
        assert!(!got.matches_service_account("other@project.iam.gserviceaccount.com"));
        assert!(!got.matches_service_account("PUBSUB@project.iam.gserviceaccount.com"));
    }

    #[test]
    fn accepts_an_audience_array() {
        let (private, public) = keypair();
        let set = Jwks {
            keys: vec![jwk(&public, "k1")],
        };
        let mut claims = claims(2_000_000_000);
        claims.aud = Audience::Many(vec!["other".into(), "fr-pubsub".into()]);
        assert!(
            verify_pubsub_token(
                &token(&private, "k1", &claims),
                &set,
                "fr-pubsub",
                1_999_999_000
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_wrong_audience_issuer_expiry_and_key() {
        let (private, public) = keypair();
        let set = Jwks {
            keys: vec![jwk(&public, "k1")],
        };
        let claims = claims(2_000_000_000);
        let tok = token(&private, "k1", &claims);
        assert_eq!(
            verify_pubsub_token(&tok, &set, "other", 1_999_999_000),
            Err(GoogleTokenError::WrongAudience)
        );
        let mut wrong_iss = claims.clone();
        wrong_iss.iss = "https://evil.example".into();
        assert_eq!(
            verify_pubsub_token(
                &token(&private, "k1", &wrong_iss),
                &set,
                "fr-pubsub",
                1_999_999_000
            ),
            Err(GoogleTokenError::WrongIssuer)
        );
        assert_eq!(
            verify_pubsub_token(&tok, &set, "fr-pubsub", 2_000_000_001),
            Err(GoogleTokenError::Expired)
        );
        let (other_private, other_public) = keypair();
        let other_set = Jwks {
            keys: vec![jwk(&other_public, "k1")],
        };
        assert_eq!(
            verify_pubsub_token(
                &token(&other_private, "k1", &claims),
                &set,
                "fr-pubsub",
                1_999_999_000
            ),
            Err(GoogleTokenError::InvalidSignature)
        );
        assert!(
            verify_pubsub_token(
                &token(&private, "k1", &claims),
                &other_set,
                "fr-pubsub",
                1_999_999_000
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_unknown_kid_algorithm_and_malformed_tokens() {
        let (private, public) = keypair();
        let empty = Jwks::default();
        let claims = claims(2_000_000_000);
        assert_eq!(
            verify_pubsub_token(
                &token(&private, "k1", &claims),
                &empty,
                "fr-pubsub",
                1_999_999_000
            ),
            Err(GoogleTokenError::UnknownKey)
        );
        assert_eq!(
            verify_pubsub_token(
                "a.b",
                &Jwks {
                    keys: vec![jwk(&public, "k1")]
                },
                "fr-pubsub",
                0
            ),
            Err(GoogleTokenError::Malformed)
        );
        let enc = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let header = enc.encode(br#"{"alg":"HS256","kid":"k1"}"#);
        let payload = enc.encode(serde_json::to_vec(&claims).unwrap());
        assert_eq!(
            verify_pubsub_token(
                &format!("{header}.{payload}.sig"),
                &Jwks {
                    keys: vec![jwk(&public, "k1")]
                },
                "fr-pubsub",
                0
            ),
            Err(GoogleTokenError::WrongAlgorithm)
        );
    }
}
