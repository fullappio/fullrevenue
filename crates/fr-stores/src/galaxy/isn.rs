//! Samsung Instant Server Notifications (JWT payloads).
//!
//! Ported from `apps/server/src/stores/galaxy/isn.ts`
//! (<https://developer.samsung.com/iap/isn/jwt/payload.html>): the body is a compact RS256 JWT
//! signed with the seller's IAP key pair. Claims: `iss: "iap.samsungapps.com"`, `sub` the event,
//! `aud` the package names, `iat`, `nbf`, `version: "2.0"` and `data` with the event's fields.
//!
//! With the app's IAP public key saved, the signature must verify. Without one (RevenueCat asks for
//! no such key) the notification is only a trigger: nothing in it is trusted, the purchase it names
//! is re-read from Samsung.
//!
//! `authenticated` mirrors the TypeScript: true when the signature verified (so the notification is
//! Samsung's and only its content is wrong), or when the saved key itself cannot be read (the app's
//! setup is broken: a real failure, not a rejection).

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use rsa::RsaPublicKey;
use rsa::pkcs1::DecodeRsaPublicKey;
use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::pkcs8::DecodePublicKey;
use rsa::signature::Verifier;
use serde_json::Value;
use sha2::Sha256;

/// The only issuer Samsung uses.
pub const SAMSUNG_ISSUER: &str = "iap.samsungapps.com";
/// `jwtVerify`'s clock tolerance for `exp`/`nbf`, in seconds.
pub const CLOCK_TOLERANCE_SECONDS: i64 = 300;

/// A rejected or unreadable Galaxy notification. `authenticated` says whether the app's key proved
/// the sender: the caller answers differently (a rejection never changes the app's notification
/// status).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct GalaxyNotificationError {
    pub message: String,
    pub authenticated: bool,
}

impl GalaxyNotificationError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            authenticated: false,
        }
    }

    fn authenticated(message: impl Into<String>, authenticated: bool) -> Self {
        Self {
            message: message.into(),
            authenticated,
        }
    }
}

/// One Samsung server notification: the event, its data, the issued-at claim and whether the
/// signature verified.
#[derive(Debug, Clone, PartialEq)]
pub struct GalaxyNotification {
    pub event: String,
    pub data: Value,
    pub iat: Option<i64>,
    pub verified: bool,
}

/// Reads (and, with `public_key`, verifies) a Samsung server notification.
pub fn read_galaxy_notification(
    body: &str,
    package_name: Option<&str>,
    public_key: Option<&str>,
    now: DateTime<Utc>,
) -> Result<GalaxyNotification, GalaxyNotificationError> {
    let token = body.trim().trim_matches('"');
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|part| part.is_empty() || !part.bytes().all(is_base64url_byte))
    {
        return Err(GalaxyNotificationError::new(
            "The body is not a Samsung server notification (a JWT).",
        ));
    }

    let header: Value = decode_json(parts[0]).ok_or_else(|| {
        GalaxyNotificationError::new("The notification's JWT header cannot be read.")
    })?;
    let algorithm = header.get("alg").and_then(Value::as_str);
    if algorithm != Some("RS256") {
        return Err(GalaxyNotificationError::new(format!(
            "Samsung signs with RS256, not {}.",
            algorithm.unwrap_or("undefined")
        )));
    }

    let mut verified = false;
    let claims: Value = if let Some(public_key) = public_key {
        let key = import_iap_public_key(public_key)?;
        let signature = URL_SAFE_NO_PAD.decode(parts[2]).map_err(|_| {
            GalaxyNotificationError::new(
                "The notification's signature does not match the IAP public key: Bad signature",
            )
        })?;
        let signature = Signature::try_from(signature.as_slice()).map_err(|_| {
            GalaxyNotificationError::new(
                "The notification's signature does not match the IAP public key: Bad signature",
            )
        })?;
        let signed = format!("{}.{}", parts[0], parts[1]);
        if VerifyingKey::<Sha256>::new(key)
            .verify(signed.as_bytes(), &signature)
            .is_err()
        {
            return Err(GalaxyNotificationError::new(
                "The notification's signature does not match the IAP public key: invalid signature",
            ));
        }
        let claims = decode_json(parts[1]).ok_or_else(|| {
            GalaxyNotificationError::new(
                "The notification's signature does not match the IAP public key: invalid payload",
            )
        })?;
        verified = true;
        claims
    } else {
        decode_json(parts[1])
            .ok_or_else(|| GalaxyNotificationError::new("The notification's JWT cannot be read."))?
    };

    if let Some(exp) = claims.get("exp").and_then(Value::as_i64)
        && now.timestamp() > exp + CLOCK_TOLERANCE_SECONDS
    {
        return Err(GalaxyNotificationError::authenticated(
            "The notification's JWT has expired.",
            verified,
        ));
    }
    if let Some(nbf) = claims.get("nbf").and_then(Value::as_i64)
        && now.timestamp() + CLOCK_TOLERANCE_SECONDS < nbf
    {
        return Err(GalaxyNotificationError::authenticated(
            "The notification's JWT is not valid yet.",
            verified,
        ));
    }

    if claims.get("iss").and_then(Value::as_str) != Some(SAMSUNG_ISSUER) {
        return Err(GalaxyNotificationError::authenticated(
            format!(
                "The notification is not from Samsung (iss {}).",
                claims
                    .get("iss")
                    .map(display_claim)
                    .unwrap_or_else(|| "undefined".to_owned())
            ),
            verified,
        ));
    }
    let audience: Vec<&str> = match claims.get("aud") {
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| value.as_str().unwrap_or(""))
            .filter(|value| !value.is_empty())
            .collect(),
        Some(Value::String(value)) => vec![value.as_str()],
        _ => Vec::new(),
    };
    if let Some(package_name) = package_name.filter(|package| !package.is_empty())
        && !audience.contains(&package_name)
    {
        return Err(GalaxyNotificationError::authenticated(
            format!(
                "The notification is for {}, not {package_name}.",
                if audience.is_empty() {
                    "no package".to_owned()
                } else {
                    audience.join(", ")
                }
            ),
            verified,
        ));
    }
    let Some(event) = claims
        .get("sub")
        .and_then(Value::as_str)
        .filter(|event| !event.is_empty())
    else {
        return Err(GalaxyNotificationError::authenticated(
            "The notification names no event (sub).",
            verified,
        ));
    };
    let data = claims
        .get("data")
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| Value::Object(Default::default()));
    Ok(GalaxyNotification {
        event: event.to_owned(),
        data,
        iat: claims.get("iat").and_then(Value::as_i64),
        verified,
    })
}

/// `importIapPublicKey`: a PEM SPKI key, or its bare base64 body.
fn import_iap_public_key(text: &str) -> Result<RsaPublicKey, GalaxyNotificationError> {
    let text = text.trim();
    if text.contains("-----BEGIN PUBLIC KEY-----") {
        return RsaPublicKey::from_public_key_pem(text).map_err(broken_key);
    }
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if !compact.is_empty() && compact.bytes().all(is_base64_byte) {
        let der = base64::engine::general_purpose::STANDARD
            .decode(compact.trim_end_matches('='))
            .map_err(broken_key)?;
        return RsaPublicKey::from_public_key_der(&der)
            .or_else(|_| RsaPublicKey::from_pkcs1_der(&der))
            .map_err(broken_key);
    }
    Err(broken_key("not a base64 key"))
}

/// The TypeScript message: `The saved IAP public key cannot be read: {detail}`. Marked
/// `authenticated`: a key the app itself saved cannot be parsed, so every notification fails for
/// real until it is fixed.
fn broken_key(error: impl std::fmt::Display) -> GalaxyNotificationError {
    GalaxyNotificationError::authenticated(
        format!("The saved IAP public key cannot be read: {error}"),
        true,
    )
}

fn display_claim(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

fn decode_json(part: &str) -> Option<Value> {
    let bytes = URL_SAFE_NO_PAD.decode(part).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn is_base64url_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
}

fn is_base64_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=')
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::RsaPrivateKey;
    use rsa::pkcs1v15::SigningKey;
    use rsa::pkcs8::EncodePublicKey;
    use rsa::signature::{SignatureEncoding, Signer};
    use serde_json::json;

    fn utc(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn private() -> RsaPrivateKey {
        RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap()
    }

    fn pem(key: &RsaPrivateKey) -> String {
        key.to_public_key()
            .to_public_key_pem(rsa::pkcs8::LineEnding::LF)
            .unwrap()
    }

    fn jwt(private: &RsaPrivateKey, header: Value, claims: Value) -> String {
        let header = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).unwrap());
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap());
        let signed = format!("{header}.{payload}");
        let signature = SigningKey::<Sha256>::new(private.clone()).sign(signed.as_bytes());
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature.to_vec()))
    }

    fn claims() -> Value {
        json!({
            "iss": "iap.samsungapps.com",
            "sub": "ITEM_PURCHASED",
            "aud": ["com.example.scanner"],
            "iat": 1_788_264_000i64,
            "nbf": 1_788_264_000i64,
            "exp": 4_000_000_000i64,
            "version": "2.0",
            "data": { "purchaseId": "p-1", "testPayYn": "N" },
        })
    }

    fn rs256() -> Value {
        json!({ "alg": "RS256", "typ": "JWT" })
    }

    #[test]
    fn a_signed_notification_verifies_and_its_claims_are_read() {
        let key = private();
        let token = jwt(&key, rs256(), claims());
        let notification = read_galaxy_notification(
            &token,
            Some("com.example.scanner"),
            Some(&pem(&key)),
            utc("2026-09-01T12:00:00Z"),
        )
        .unwrap();
        assert!(notification.verified);
        assert_eq!(notification.event, "ITEM_PURCHASED");
        assert_eq!(notification.data["purchaseId"], "p-1");
        assert_eq!(notification.iat, Some(1_788_264_000));
    }

    #[test]
    fn a_tampered_payload_does_not_verify() {
        let key = private();
        let token = jwt(&key, rs256(), claims());
        let parts: Vec<&str> = token.split('.').collect();
        let tampered = URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&json!({"iss":"iap.samsungapps.com","sub":"ITEM_REFUNDED","aud":["com.example.scanner"]})).unwrap());
        let tampered = format!("{}.{tampered}.{}", parts[0], parts[2]);
        let error = read_galaxy_notification(
            &tampered,
            None,
            Some(&pem(&key)),
            utc("2026-09-01T12:00:00Z"),
        )
        .unwrap_err();
        assert!(!error.authenticated);
        assert!(error.message.contains("does not match the IAP public key"));
    }

    #[test]
    fn another_key_does_not_verify_and_a_wrong_package_does() {
        let key = private();
        let token = jwt(&key, rs256(), claims());
        let now = utc("2026-09-01T12:00:00Z");
        assert!(read_galaxy_notification(&token, None, Some(&pem(&private())), now).is_err());
        let error = read_galaxy_notification(&token, Some("com.other.app"), Some(&pem(&key)), now)
            .unwrap_err();
        assert!(error.authenticated);
        assert_eq!(
            error.message,
            "The notification is for com.example.scanner, not com.other.app."
        );
    }

    #[test]
    fn without_the_key_the_body_is_only_a_trigger() {
        let key = private();
        let token = jwt(&key, rs256(), claims());
        let notification = read_galaxy_notification(
            &token,
            Some("com.example.scanner"),
            None,
            utc("2026-09-01T12:00:00Z"),
        )
        .unwrap();
        assert!(!notification.verified);
        assert_eq!(notification.event, "ITEM_PURCHASED");
    }

    #[test]
    fn a_broken_saved_key_is_an_authenticated_failure() {
        let token = jwt(&private(), rs256(), claims());
        let error =
            read_galaxy_notification(&token, None, Some("not a key"), utc("2026-09-01T12:00:00Z"))
                .unwrap_err();
        assert!(error.authenticated);
        assert!(
            error
                .message
                .starts_with("The saved IAP public key cannot be read:")
        );
    }

    #[test]
    fn the_issuer_algorithm_and_shape_are_checked() {
        let key = private();
        let now = utc("2026-09-01T12:00:00Z");
        let mut wrong = claims();
        wrong["iss"] = json!("someone.else");
        let error =
            read_galaxy_notification(&jwt(&key, rs256(), wrong), None, Some(&pem(&key)), now)
                .unwrap_err();
        assert!(error.authenticated, "signed, wrong issuer");

        let error = read_galaxy_notification("not-a-jwt", None, None, now).unwrap_err();
        assert!(!error.authenticated);
        assert_eq!(
            error.message,
            "The body is not a Samsung server notification (a JWT)."
        );

        let error = read_galaxy_notification(
            &jwt(&key, json!({"alg":"HS256"}), claims()),
            None,
            Some(&pem(&key)),
            now,
        )
        .unwrap_err();
        assert_eq!(error.message, "Samsung signs with RS256, not HS256.");
    }

    #[test]
    fn an_expired_or_not_yet_valid_token_fails_with_the_tolerance() {
        let key = private();
        let mut expired = claims();
        expired["exp"] = json!(1_700_000_000i64);
        let error = read_galaxy_notification(
            &jwt(&key, rs256(), expired),
            None,
            Some(&pem(&key)),
            utc("2026-09-01T12:00:00Z"),
        )
        .unwrap_err();
        assert!(error.authenticated);
        // Inside the 5-minute tolerance the token still verifies.
        let mut near = claims();
        near["exp"] = json!(1_788_264_000i64 + 60);
        read_galaxy_notification(
            &jwt(&key, rs256(), near),
            None,
            Some(&pem(&key)),
            utc("2026-09-01T12:00:00Z"),
        )
        .unwrap();
    }
}
