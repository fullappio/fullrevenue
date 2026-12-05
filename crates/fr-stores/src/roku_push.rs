//! Roku Pay push notifications (`apps/server/src/stores/roku/push.ts`): a POST whose body is a
//! compact JWS (RS256) signed by Roku with one of its published keys. Pushes from the test endpoint
//! of Roku's dashboard are signed with the test key set (kids `ROKU-PARTNER-SERVICE-TEST-…`). The
//! message is base64 UTF-8 JSON in the `x-Roku-message` claim.
//!
//! The key-set fetch belongs to the caller (the outbound transport); this module takes the keys, so
//! it stays pure, has no clock of its own and compiles for wasm32.

use base64::Engine;
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::signature::Verifier;
use serde_json::Value;
use sha2::Sha256;

use crate::google_oidc::{Jwks, public_key};

/// Roku's production key set.
pub const ROKU_JWKS: &str = "https://assets.cs.roku.com/keys/partner-jwks.json";
/// The key set of the dashboard's test pushes.
pub const ROKU_TEST_JWKS: &str = "https://assets.cs.roku.com/keys/partner-jwks-test.json";
pub const ROKU_ISSUER: &str = "Roku, Inc. urn:roku:apps:partner-service.roku.com";
pub const ROKU_MESSAGE_TYPE: &str = "roku.rpay.push";
/// `clockTolerance: 300`.
const CLOCK_TOLERANCE_SECONDS: i64 = 300;

/// Why a body is not a push Roku signed (`RokuPushError`); the message is the TypeScript's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RokuPushError {
    pub message: String,
    /// The key set has no key with the header's `kid` (the caller refetches once).
    pub unknown_key: bool,
}

impl RokuPushError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            unknown_key: false,
        }
    }
}

/// What the protected header says before any key is fetched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushHeader {
    pub kid: String,
    /// Signed with a test key: a sandbox push.
    pub test: bool,
}

impl PushHeader {
    /// The key set that holds the header's key.
    pub fn jwks_url(&self) -> &'static str {
        if self.test { ROKU_TEST_JWKS } else { ROKU_JWKS }
    }
}

/// `RokuPushMessage`: the fields of `x-Roku-message` this server reads.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RokuPushMessage {
    pub transaction_type: String,
    pub transaction_id: String,
    pub channel_id: Option<String>,
    pub event_date: Option<String>,
    pub response_key: Option<String>,
}

/// `VerifiedPush`.
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedPush {
    pub message: RokuPushMessage,
    pub message_key: String,
    pub test: bool,
    pub kid: String,
}

fn b64url(input: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(input.trim_end_matches('='))
        .ok()
}

/// `decodeB64`: base64 or base64url, padded or not.
fn decode_b64(input: &str) -> Option<String> {
    let normal: String = input
        .chars()
        .map(|c| match c {
            '-' => '+',
            '_' => '/',
            other => other,
        })
        .filter(|c| *c != '=')
        .collect();
    let bytes = base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(normal)
        .ok()?;
    String::from_utf8(bytes).ok()
}

/// `/^[\w-]+\.[\w-]+\.[\w-]+$/`.
fn is_compact_jws(token: &str) -> bool {
    let parts: Vec<&str> = token.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
}

/// The header checks of `verifyRokuPush`: a compact JWS, RS256, a Roku key id.
pub fn read_push_header(token: &str) -> Result<PushHeader, RokuPushError> {
    let jws = token.trim();
    if !is_compact_jws(jws) {
        return Err(RokuPushError::new(
            "The body is not a signed Roku notification (a JWT).",
        ));
    }
    let header: Value = b64url(jws.split('.').next().unwrap_or_default())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(Value::is_object)
        .ok_or_else(|| RokuPushError::new("The notification's JWT header cannot be read."))?;
    let alg = header.get("alg");
    if alg.and_then(Value::as_str) != Some("RS256") {
        let shown = match alg {
            None => "undefined".to_owned(),
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
        };
        return Err(RokuPushError::new(format!(
            "Roku signs with RS256, not {shown}."
        )));
    }
    let kid = header
        .get("kid")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if !kid.starts_with("ROKU-PARTNER-SERVICE-") {
        return Err(RokuPushError::new(
            "The notification is not signed with a Roku key.",
        ));
    }
    let test = kid.starts_with("ROKU-PARTNER-SERVICE-TEST-");
    Ok(PushHeader { kid, test })
}

/// `verifyRokuPush` once the key set is in hand: signature, issuer, dates (5-minute tolerance), the
/// message type and the base64 message. `now` is epoch seconds.
pub fn verify_roku_push(token: &str, jwks: &Jwks, now: i64) -> Result<VerifiedPush, RokuPushError> {
    let header = read_push_header(token)?;
    let jws = token.trim();
    let jwk = jwks
        .keys
        .iter()
        .find(|key| key.kid.as_deref() == Some(header.kid.as_str()))
        .ok_or_else(|| RokuPushError {
            message: format!("Roku's key set has no key {}.", header.kid),
            unknown_key: true,
        })?;
    let key = public_key(jwk)
        .map_err(|_| RokuPushError::new(format!("Roku's key {} cannot be read.", header.kid)))?;
    let mut parts = jws.split('.');
    let (header_b64, payload_b64, signature_b64) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    let fail = |reason: &str| {
        RokuPushError::new(format!(
            "The notification's signature or dates do not check out: {reason}"
        ))
    };
    let signature = b64url(signature_b64)
        .and_then(|bytes| Signature::try_from(bytes.as_slice()).ok())
        .ok_or_else(|| fail("signature verification failed"))?;
    VerifyingKey::<Sha256>::new(key)
        .verify(format!("{header_b64}.{payload_b64}").as_bytes(), &signature)
        .map_err(|_| fail("signature verification failed"))?;
    let payload: Value = b64url(payload_b64)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(Value::is_object)
        .ok_or_else(|| fail("JWT Claims Set must be a top-level JSON object"))?;
    if payload.get("iss").and_then(Value::as_str) != Some(ROKU_ISSUER) {
        return Err(fail("unexpected \"iss\" claim value"));
    }
    if let Some(exp) = payload.get("exp").and_then(Value::as_i64)
        && exp <= now - CLOCK_TOLERANCE_SECONDS
    {
        return Err(fail("\"exp\" claim timestamp check failed"));
    }
    if let Some(nbf) = payload.get("nbf").and_then(Value::as_i64)
        && nbf > now + CLOCK_TOLERANCE_SECONDS
    {
        return Err(fail("\"nbf\" claim timestamp check failed"));
    }
    let message_type = payload.get("x-Roku-message-type");
    if message_type.and_then(Value::as_str) != Some(ROKU_MESSAGE_TYPE) {
        let shown = match message_type {
            None => "undefined".to_owned(),
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
        };
        return Err(RokuPushError::new(format!(
            "Not a Roku Pay push (x-Roku-message-type {shown})."
        )));
    }
    let Some(raw) = payload.get("x-Roku-message").and_then(Value::as_str) else {
        return Err(RokuPushError::new(
            "The notification carries no x-Roku-message.",
        ));
    };
    let message: Value = decode_b64(raw)
        .and_then(|text| serde_json::from_str(&text).ok())
        .ok_or_else(|| RokuPushError::new("x-Roku-message is not base64 JSON."))?;
    let text = |key: &str| message.get(key).and_then(Value::as_str).map(str::to_owned);
    let (Some(transaction_type), Some(transaction_id)) =
        (text("transactionType"), text("transactionId"))
    else {
        return Err(RokuPushError::new(
            "The Roku message has no transactionType or transactionId.",
        ));
    };
    if transaction_id.is_empty() {
        return Err(RokuPushError::new(
            "The Roku message has no transactionType or transactionId.",
        ));
    }
    let channel_id = match message.get("channelId") {
        Some(Value::Number(number)) => Some(number.to_string()),
        Some(Value::String(text)) => Some(text.trim().to_owned()),
        _ => None,
    }
    .filter(|channel| !channel.is_empty());
    let event_date = text("eventDate");
    let message_key = payload
        .get("x-Roku-message-key")
        .and_then(Value::as_str)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            format!(
                "{transaction_type}:{transaction_id}:{}",
                event_date.as_deref().unwrap_or_default()
            )
        });
    Ok(VerifiedPush {
        message: RokuPushMessage {
            transaction_type,
            transaction_id,
            channel_id,
            event_date,
            response_key: text("responseKey"),
        },
        message_key,
        test: header.test,
        kid: header.kid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::google_oidc::RsaJwk;
    use rsa::pkcs1v15::SigningKey;
    use rsa::signature::{SignatureEncoding, Signer};
    use rsa::traits::PublicKeyParts;
    use rsa::{RsaPrivateKey, RsaPublicKey};
    use serde_json::json;

    const NOW: i64 = 1_788_264_000;

    fn enc(bytes: &[u8]) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    }

    fn keys(kid: &str) -> (RsaPrivateKey, Jwks) {
        let private = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).expect("key");
        let public = RsaPublicKey::from(&private);
        let jwks = Jwks {
            keys: vec![RsaJwk {
                kty: "RSA".into(),
                kid: Some(kid.into()),
                alg: None,
                n: enc(&public.n().to_bytes_be()),
                e: enc(&public.e().to_bytes_be()),
            }],
        };
        (private, jwks)
    }

    fn sign(private: &RsaPrivateKey, header: Value, claims: Value) -> String {
        let input = format!(
            "{}.{}",
            enc(header.to_string().as_bytes()),
            enc(claims.to_string().as_bytes())
        );
        let signature = SigningKey::<Sha256>::new(private.clone()).sign(input.as_bytes());
        format!("{input}.{}", enc(&signature.to_bytes()))
    }

    fn claims(message: Value) -> Value {
        json!({
            "iss": ROKU_ISSUER, "exp": NOW + 600, "iat": NOW,
            "x-Roku-message-type": ROKU_MESSAGE_TYPE,
            "x-Roku-message": base64::engine::general_purpose::STANDARD
                .encode(message.to_string()),
        })
    }

    #[test]
    fn a_push_signed_with_a_roku_key_is_read() {
        let kid = "ROKU-PARTNER-SERVICE-TEST-1";
        let (private, jwks) = keys(kid);
        let token = sign(
            &private,
            json!({"alg": "RS256", "kid": kid}),
            claims(json!({
                "transactionType": "Sale", "transactionId": "tx-1", "channelId": 1234,
                "eventDate": "2026-09-01T12:00:00Z", "responseKey": "rk-1",
            })),
        );
        let push = verify_roku_push(&token, &jwks, NOW).expect("verified");
        assert!(push.test);
        assert_eq!(push.message.transaction_id, "tx-1");
        assert_eq!(push.message.channel_id.as_deref(), Some("1234"));
        assert_eq!(push.message.response_key.as_deref(), Some("rk-1"));
        assert_eq!(push.message_key, "Sale:tx-1:2026-09-01T12:00:00Z");
    }

    #[test]
    fn anything_not_signed_by_roku_is_refused() {
        let kid = "ROKU-PARTNER-SERVICE-1";
        let (private, jwks) = keys(kid);
        let message = json!({"transactionType": "Sale", "transactionId": "tx-1"});
        assert_eq!(
            read_push_header("not a jwt").unwrap_err().message,
            "The body is not a signed Roku notification (a JWT)."
        );
        let hs = sign(
            &private,
            json!({"alg": "HS256", "kid": kid}),
            claims(message.clone()),
        );
        assert_eq!(
            verify_roku_push(&hs, &jwks, NOW).unwrap_err().message,
            "Roku signs with RS256, not HS256."
        );
        let foreign = sign(
            &private,
            json!({"alg": "RS256", "kid": "other"}),
            claims(message.clone()),
        );
        assert_eq!(
            verify_roku_push(&foreign, &jwks, NOW).unwrap_err().message,
            "The notification is not signed with a Roku key."
        );
        let unknown = sign(
            &private,
            json!({"alg": "RS256", "kid": "ROKU-PARTNER-SERVICE-2"}),
            claims(message.clone()),
        );
        assert!(
            verify_roku_push(&unknown, &jwks, NOW)
                .unwrap_err()
                .unknown_key
        );
        // Another key under Roku's kid: the signature fails.
        let (other, _) = keys(kid);
        let forged = sign(
            &other,
            json!({"alg": "RS256", "kid": kid}),
            claims(message.clone()),
        );
        assert!(
            verify_roku_push(&forged, &jwks, NOW)
                .unwrap_err()
                .message
                .starts_with("The notification's signature or dates do not check out")
        );
        let mut expired = claims(message.clone());
        expired["exp"] = json!(NOW - 301);
        let expired = sign(&private, json!({"alg": "RS256", "kid": kid}), expired);
        assert!(verify_roku_push(&expired, &jwks, NOW).is_err());
        let mut late = claims(message.clone());
        late["exp"] = json!(NOW - 200);
        let late = sign(&private, json!({"alg": "RS256", "kid": kid}), late);
        assert!(verify_roku_push(&late, &jwks, NOW).is_ok());
        let mut wrong_type = claims(message);
        wrong_type["x-Roku-message-type"] = json!("other");
        let wrong_type = sign(&private, json!({"alg": "RS256", "kid": kid}), wrong_type);
        assert_eq!(
            verify_roku_push(&wrong_type, &jwks, NOW)
                .unwrap_err()
                .message,
            "Not a Roku Pay push (x-Roku-message-type other)."
        );
    }
}
