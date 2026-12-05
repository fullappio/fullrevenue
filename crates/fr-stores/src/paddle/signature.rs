//! Paddle Billing webhook signatures
//! (<https://developer.paddle.com/webhooks/signature-verification>).
//!
//! `Paddle-Signature: ts=<unix seconds>;h1=<hex HMAC-SHA256(secret, "<ts>:<raw body>")>[;h1=…]`
//!
//! Any `h1` may match (several appear while a secret key is being rotated), the comparison is
//! constant-time, and the timestamp must be within five minutes of the server's clock — Paddle's own
//! SDKs are stricter (five seconds), but deliveries can queue, so the tolerance here is Stripe's.
//!
//! Ported from `apps/server/src/stores/paddle/signature.ts`.

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

/// Paddle's replay window in the TypeScript (`PADDLE_TOLERANCE_SECONDS`).
pub const PADDLE_TOLERANCE_SECONDS: i64 = 300;

/// Why a `Paddle-Signature` header does not prove the body.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PaddleSignatureError {
    #[error("The Paddle-Signature header is missing.")]
    Missing,
    #[error("The Paddle-Signature header has no ts or no h1 signature.")]
    NoTimestampOrSignature,
    #[error(
        "No signature in Paddle-Signature matches the payload. Check the notification destination's secret key."
    )]
    NoMatch,
    #[error("The Paddle-Signature timestamp is outside the 5-minute tolerance.")]
    OutsideTolerance,
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// `hex(HMAC-SHA256(secret, "<timestamp>:<payload>"))`.
pub fn paddle_signature(secret: &str, timestamp: i64, payload: &str) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(format!("{timestamp}:{payload}").as_bytes());
    hex(&mac.finalize().into_bytes())
}

/// Builds a header the way Paddle does (`signPaddlePayload`: tests and fakes use it).
pub fn sign_paddle_payload(secret: &str, payload: &str, timestamp: i64) -> String {
    format!(
        "ts={timestamp};h1={}",
        paddle_signature(secret, timestamp, payload)
    )
}

/// Fails unless `header` signs `payload` with `secret` within `tolerance` seconds of `now`.
pub fn verify_paddle_signature(
    payload: &str,
    header: Option<&str>,
    secret: &str,
    now: DateTime<Utc>,
    tolerance: i64,
) -> Result<(), PaddleSignatureError> {
    let header = header.ok_or(PaddleSignatureError::Missing)?;
    let mut timestamp: Option<i64> = None;
    let mut signatures: Vec<String> = Vec::new();
    for part in header.split(';') {
        let Some(at) = part.find('=') else { continue };
        let key = part[..at].trim();
        let value = part[at + 1..].trim();
        if key == "ts" && !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
            timestamp = value.parse().ok();
        } else if key == "h1" {
            signatures.push(value.to_ascii_lowercase());
        }
    }
    let timestamp = timestamp.ok_or(PaddleSignatureError::NoTimestampOrSignature)?;
    if signatures.is_empty() {
        return Err(PaddleSignatureError::NoTimestampOrSignature);
    }
    let expected = paddle_signature(secret, timestamp, payload);
    let matched = signatures
        .iter()
        .any(|candidate| constant_time_eq(candidate, &expected));
    if !matched {
        return Err(PaddleSignatureError::NoMatch);
    }
    if (now.timestamp() - timestamp).abs() > tolerance {
        return Err(PaddleSignatureError::OutsideTolerance);
    }
    Ok(())
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "pdl_ntfset_testonlysecret000000000000";
    const PAYLOAD: &str = r#"{"event_id":"evt_1","event_type":"subscription.created"}"#;
    /// 2026-09-01T12:00:00Z.
    const TS: i64 = 1_788_264_000;

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(TS, 0).expect("a valid timestamp")
    }

    /// The known vector: `HMAC-SHA256("pdl_ntfset_testonlysecret000000000000",
    /// "1788264000:{"event_id":"evt_1","event_type":"subscription.created"}")`, computed with
    /// Python's `hmac` module. Pinning it proves the string Paddle signs is `"{ts}:{payload}"`.
    const VECTOR: &str = "0d2e05b78dff6bfaf338dcc0c186c8df21b0201e19d1f370f96b0dfe5c2fa430";

    #[test]
    fn the_signature_is_hmac_sha256_of_ts_colon_body() {
        assert_eq!(paddle_signature(SECRET, TS, PAYLOAD), VECTOR);
        assert_eq!(
            sign_paddle_payload(SECRET, PAYLOAD, TS),
            format!("ts={TS};h1={VECTOR}")
        );
        assert!(
            verify_paddle_signature(
                PAYLOAD,
                Some(&sign_paddle_payload(SECRET, PAYLOAD, TS)),
                SECRET,
                now(),
                PADDLE_TOLERANCE_SECONDS
            )
            .is_ok()
        );
    }

    #[test]
    fn any_h1_may_match_and_the_case_is_ignored() {
        let good = paddle_signature(SECRET, TS, PAYLOAD);
        let header = format!("ts={TS};h1={};h1={}", "0".repeat(64), good.to_uppercase());
        assert_eq!(
            verify_paddle_signature(PAYLOAD, Some(&header), SECRET, now(), 300),
            Ok(())
        );
    }

    #[test]
    fn a_wrong_secret_a_tampered_body_and_a_bad_header_are_refused() {
        let header = sign_paddle_payload(SECRET, PAYLOAD, TS);
        assert_eq!(
            verify_paddle_signature(PAYLOAD, Some(&header), "other-secret", now(), 300),
            Err(PaddleSignatureError::NoMatch)
        );
        assert_eq!(
            verify_paddle_signature("{}", Some(&header), SECRET, now(), 300),
            Err(PaddleSignatureError::NoMatch)
        );
        assert_eq!(
            verify_paddle_signature(PAYLOAD, None, SECRET, now(), 300),
            Err(PaddleSignatureError::Missing)
        );
        assert_eq!(
            verify_paddle_signature(PAYLOAD, Some("h1=abc"), SECRET, now(), 300),
            Err(PaddleSignatureError::NoTimestampOrSignature)
        );
        assert_eq!(
            verify_paddle_signature(
                PAYLOAD,
                Some(&format!(
                    "ts=soon;h1={}",
                    paddle_signature(SECRET, TS, PAYLOAD)
                )),
                SECRET,
                now(),
                300
            ),
            Err(PaddleSignatureError::NoTimestampOrSignature)
        );
    }

    #[test]
    fn the_timestamp_must_be_within_five_minutes_either_way() {
        let early = now() - chrono::Duration::seconds(PADDLE_TOLERANCE_SECONDS + 1);
        let header = sign_paddle_payload(SECRET, PAYLOAD, early.timestamp());
        assert_eq!(
            verify_paddle_signature(
                PAYLOAD,
                Some(&header),
                SECRET,
                now(),
                PADDLE_TOLERANCE_SECONDS
            ),
            Err(PaddleSignatureError::OutsideTolerance)
        );
        let late = now() + chrono::Duration::seconds(PADDLE_TOLERANCE_SECONDS + 1);
        let header = sign_paddle_payload(SECRET, PAYLOAD, late.timestamp());
        assert_eq!(
            verify_paddle_signature(
                PAYLOAD,
                Some(&header),
                SECRET,
                now(),
                PADDLE_TOLERANCE_SECONDS
            ),
            Err(PaddleSignatureError::OutsideTolerance)
        );
        // Exactly at the edge is accepted.
        let edge = now() - chrono::Duration::seconds(PADDLE_TOLERANCE_SECONDS);
        let header = sign_paddle_payload(SECRET, PAYLOAD, edge.timestamp());
        assert_eq!(
            verify_paddle_signature(
                PAYLOAD,
                Some(&header),
                SECRET,
                now(),
                PADDLE_TOLERANCE_SECONDS
            ),
            Ok(())
        );
    }
}
