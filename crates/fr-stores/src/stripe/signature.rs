//! Stripe webhook signatures (<https://docs.stripe.com/webhooks#verify-manually>).
//!
//! `Stripe-Signature: t=<unix seconds>,v1=<hex HMAC-SHA256(secret, "<t>.<raw body>")>[,v1=…][,v0=…]`
//!
//! Any `v1` may match (several appear while a secret is being rolled). The timestamp must be within
//! the tolerance of the server's clock, like the TypeScript implementation.

use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

/// Stripe's default replay window, in seconds.
pub const STRIPE_TOLERANCE_SECONDS: i64 = 300;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum StripeSignatureError {
    #[error("The Stripe-Signature header is missing.")]
    Missing,
    #[error("The Stripe-Signature header has no timestamp or no v1 signature.")]
    NoTimestampOrSignature,
    #[error(
        "No signature in Stripe-Signature matches the payload. Check the webhook signing secret."
    )]
    NoMatch,
    #[error("The Stripe-Signature timestamp is outside the 5-minute tolerance.")]
    OutsideTolerance,
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// `hex(HMAC-SHA256(secret, "<timestamp>.<payload>"))`.
pub fn stripe_signature(secret: &str, timestamp: i64, payload: &str) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(format!("{timestamp}.{payload}").as_bytes());
    hex(&mac.finalize().into_bytes())
}

/// Builds a header the way Stripe does (tests and the dashboard's "send a test event" use it).
pub fn sign_stripe_payload(secret: &str, payload: &str, timestamp: i64) -> String {
    format!(
        "t={timestamp},v1={}",
        stripe_signature(secret, timestamp, payload)
    )
}

/// Fails unless `header` signs `payload` with `secret` within `tolerance` seconds of `now_seconds`.
pub fn verify_stripe_signature(
    payload: &str,
    header: Option<&str>,
    secret: &str,
    now_seconds: i64,
    tolerance: i64,
) -> Result<(), StripeSignatureError> {
    let header = header.ok_or(StripeSignatureError::Missing)?;
    let mut timestamp: Option<i64> = None;
    let mut signatures: Vec<&str> = Vec::new();
    for part in header.split(',') {
        let Some(i) = part.find('=') else { continue };
        let key = part[..i].trim();
        let value = part[i + 1..].trim();
        if key == "t" && !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
            timestamp = value.parse().ok();
        } else if key == "v1" {
            signatures.push(value);
        }
    }
    let timestamp = timestamp.ok_or(StripeSignatureError::NoTimestampOrSignature)?;
    if signatures.is_empty() {
        return Err(StripeSignatureError::NoTimestampOrSignature);
    }
    let expected = stripe_signature(secret, timestamp, payload);
    let matched = signatures
        .iter()
        .any(|candidate| constant_time_eq(&candidate.to_ascii_lowercase(), &expected));
    if !matched {
        return Err(StripeSignatureError::NoMatch);
    }
    if (now_seconds - timestamp).abs() > tolerance {
        return Err(StripeSignatureError::OutsideTolerance);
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

    const SECRET: &str = "whsec_test_secret";
    const PAYLOAD: &str = r#"{"id":"evt_1","type":"checkout.session.completed"}"#;

    #[test]
    fn signature_is_lowercase_hex_hmac_sha256() {
        let sig = stripe_signature(SECRET, 1_700_000_000, PAYLOAD);
        assert_eq!(sig.len(), 64);
        assert!(
            sig.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        // Same value every time (deterministic, no clock inside).
        assert_eq!(sig, stripe_signature(SECRET, 1_700_000_000, PAYLOAD));
    }

    #[test]
    fn accepts_a_valid_header() {
        let header = sign_stripe_payload(SECRET, PAYLOAD, 1_700_000_000);
        assert_eq!(
            verify_stripe_signature(
                PAYLOAD,
                Some(&header),
                SECRET,
                1_700_000_000,
                STRIPE_TOLERANCE_SECONDS
            ),
            Ok(())
        );
    }

    #[test]
    fn accepts_any_matching_v1_while_a_secret_rolls() {
        let good = stripe_signature(SECRET, 1_700_000_000, PAYLOAD);
        let header = format!("t=1700000000,v0=deadbeef,v1=deadbeef,v1={good}");
        assert_eq!(
            verify_stripe_signature(
                PAYLOAD,
                Some(&header),
                SECRET,
                1_700_000_000,
                STRIPE_TOLERANCE_SECONDS
            ),
            Ok(())
        );
    }

    #[test]
    fn rejects_a_wrong_secret_payload_or_header() {
        let header = sign_stripe_payload(SECRET, PAYLOAD, 1_700_000_000);
        assert_eq!(
            verify_stripe_signature(
                PAYLOAD,
                Some(&header),
                "other",
                1_700_000_000,
                STRIPE_TOLERANCE_SECONDS
            ),
            Err(StripeSignatureError::NoMatch)
        );
        assert_eq!(
            verify_stripe_signature(
                "{}",
                Some(&header),
                SECRET,
                1_700_000_000,
                STRIPE_TOLERANCE_SECONDS
            ),
            Err(StripeSignatureError::NoMatch)
        );
        assert_eq!(
            verify_stripe_signature(
                PAYLOAD,
                None,
                SECRET,
                1_700_000_000,
                STRIPE_TOLERANCE_SECONDS
            ),
            Err(StripeSignatureError::Missing)
        );
        assert_eq!(
            verify_stripe_signature(
                PAYLOAD,
                Some("t=1700000000"),
                SECRET,
                1_700_000_000,
                STRIPE_TOLERANCE_SECONDS
            ),
            Err(StripeSignatureError::NoTimestampOrSignature)
        );
        assert_eq!(
            verify_stripe_signature(
                PAYLOAD,
                Some("v1=abc"),
                SECRET,
                1_700_000_000,
                STRIPE_TOLERANCE_SECONDS
            ),
            Err(StripeSignatureError::NoTimestampOrSignature)
        );
    }

    #[test]
    fn rejects_outside_the_tolerance_in_both_directions() {
        let header = sign_stripe_payload(SECRET, PAYLOAD, 1_700_000_000);
        // Exactly 300 s either way is still inside; 301 is not, like Math.abs(now - t) > tolerance.
        for now in [1_700_000_300, 1_699_999_700] {
            assert_eq!(
                verify_stripe_signature(
                    PAYLOAD,
                    Some(&header),
                    SECRET,
                    now,
                    STRIPE_TOLERANCE_SECONDS
                ),
                Ok(())
            );
        }
        for now in [1_700_000_301, 1_699_999_699] {
            assert_eq!(
                verify_stripe_signature(
                    PAYLOAD,
                    Some(&header),
                    SECRET,
                    now,
                    STRIPE_TOLERANCE_SECONDS
                ),
                Err(StripeSignatureError::OutsideTolerance)
            );
        }
    }

    #[test]
    fn verifies_an_uppercase_hex_signature() {
        let good = stripe_signature(SECRET, 1_700_000_000, PAYLOAD).to_uppercase();
        let header = format!("t=1700000000,v1={good}");
        assert_eq!(
            verify_stripe_signature(
                PAYLOAD,
                Some(&header),
                SECRET,
                1_700_000_000,
                STRIPE_TOLERANCE_SECONDS
            ),
            Ok(())
        );
    }
}
