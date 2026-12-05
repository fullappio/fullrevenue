//! Enterprise licence keys (`ee/server/license.ts`).
//!
//! Development mode (`FULLREVENUE_EE_DEV=true`) turns every feature on for self-hosted servers only; it
//! is refused on FullRevenue Cloud. A signed licence lists features, an optional organization cap and an
//! edition. After `expires_at` the features keep working for [`GRACE_DAYS`] with a warning.

use base64::Engine;
use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::{Deserialize, Serialize};

/// Every enterprise feature. A licence lists the ones it covers, or `"*"` for all.
pub const FEATURES: &[&str] = &[
    "organizations",
    "custom_roles",
    "sso",
    "scim",
    "data_location",
    "audit_retention",
    "compliance_exports",
];

/// Raw Ed25519 public keys (base64) that sign FullRevenue Enterprise licences. The private seed of
/// each lives outside every repository (`FULLREVENUE_LICENSE_SIGNING_KEY` in the maintainer's
/// `~/.config/fullrevenue/instances.env`); `cargo run -p fr-ee --bin fullrevenue-license` makes a
/// pair and issues licences.
pub const LICENSE_PUBLIC_KEYS: &[&str] = &[
    // FullRevenue licence signing key 1 (2026-12-04).
    "vRCG1YHDCQkNfYJMKjXEKp8yWFnFF+m7cVMfBMsgJb8=",
];

/// Days a licence keeps working after it expires, with a warning, so a late renewal never locks
/// anyone out.
pub const GRACE_DAYS: i64 = 14;

const PREFIX: &str = "frl1_";
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LicensePayload {
    pub v: i64,
    /// Licence id, for support.
    pub id: String,
    pub licensee: String,
    /// Feature names, or `["*"]`.
    pub features: Vec<String>,
    /// Organizations allowed on this server (`None`: any number).
    #[serde(default)]
    pub max_orgs: Option<i64>,
    /// Where the licence may run: `"self-hosted"`, `"cloud"` or `"any"`.
    #[serde(default)]
    pub edition: Option<String>,
    pub issued_at: i64,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LicenseMode {
    Licensed,
    Development,
    Invalid,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LicenseState {
    pub mode: LicenseMode,
    pub features: Vec<String>,
    pub licensee: Option<String>,
    pub expires_at: Option<i64>,
    pub max_orgs: Option<i64>,
    pub message: Option<String>,
}

impl LicenseState {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            mode: LicenseMode::Invalid,
            features: Vec::new(),
            licensee: None,
            expires_at: None,
            max_orgs: None,
            message: Some(message.into()),
        }
    }
}

fn b64_decode(value: &str) -> Option<Vec<u8>> {
    let normalized = value.replace('-', "+").replace('_', "/");
    base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(normalized.trim_end_matches('='))
        .ok()
}

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn verify_with(public_key_b64: &str, data: &[u8], signature: &[u8]) -> bool {
    let Some(key_bytes) = b64_decode(public_key_b64) else {
        return false;
    };
    let Ok(key_bytes): Result<[u8; 32], _> = key_bytes.try_into() else {
        return false;
    };
    let Ok(signature) = Signature::from_slice(signature) else {
        return false;
    };
    VerifyingKey::from_bytes(&key_bytes)
        .map(|key| key.verify(data, &signature).is_ok())
        .unwrap_or(false)
}

fn iso_day(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "1970-01-01".into())
}

/// Checks a licence key. `edition` is `"self-hosted"` or `"cloud"`; `public_keys` overrides the
/// built-in list (tests, and servers that pin their own key).
pub fn check_license(
    key: Option<&str>,
    dev: bool,
    edition: Option<&str>,
    now_ms: i64,
    public_keys: Option<&[String]>,
) -> LicenseState {
    let Some(key) = key.map(str::trim).filter(|k| !k.is_empty()) else {
        if dev && edition == Some("cloud") {
            return LicenseState::invalid(
                "Development mode is not available on FullRevenue Cloud. Set FULLREVENUE_LICENSE_KEY.",
            );
        }
        if dev {
            return LicenseState {
                mode: LicenseMode::Development,
                features: FEATURES.iter().map(|f| (*f).to_owned()).collect(),
                licensee: None,
                expires_at: None,
                max_orgs: None,
                message: Some(
                    "Development mode: for development and testing only, not for production (ee/LICENSE)."
                        .into(),
                ),
            };
        }
        return LicenseState::invalid("No licence key.");
    };
    let Some(rest) = key.strip_prefix(PREFIX) else {
        return LicenseState::invalid("The licence key is not in the expected format (frl1_…).");
    };
    let Some((payload_b64, signature_b64)) = rest.split_once('.') else {
        return LicenseState::invalid("The licence key is not in the expected format (frl1_…).");
    };
    let (Some(payload_bytes), Some(signature)) =
        (b64_decode(payload_b64), b64_decode(signature_b64))
    else {
        return LicenseState::invalid("The licence key could not be read.");
    };
    let Ok(payload) = serde_json::from_slice::<LicensePayload>(&payload_bytes) else {
        return LicenseState::invalid("The licence key could not be read.");
    };

    let keys: Vec<String> = match public_keys {
        Some(keys) => keys.to_vec(),
        None => LICENSE_PUBLIC_KEYS
            .iter()
            .map(|k| (*k).to_owned())
            .collect(),
    };
    if !keys
        .iter()
        .any(|key| verify_with(key, &payload_bytes, &signature))
    {
        return LicenseState::invalid("The licence key's signature is not valid.");
    }
    if payload.v != 1 {
        return LicenseState::invalid("The licence key is not a version this server understands.");
    }
    let licence_edition = payload.edition.as_deref().unwrap_or("any");
    if licence_edition != "any" && edition.is_some() && Some(licence_edition) != edition {
        return LicenseState::invalid(format!(
            "This licence is for {} only.",
            if licence_edition == "cloud" {
                "FullRevenue Cloud"
            } else {
                "self-hosted servers"
            }
        ));
    }
    // Every other feature lives in an organization, so any feature brings organizations with it.
    let listed: Vec<String> = if payload.features.iter().any(|f| f == "*") {
        FEATURES.iter().map(|f| (*f).to_owned()).collect()
    } else {
        FEATURES
            .iter()
            .filter(|f| payload.features.iter().any(|p| p == *f))
            .map(|f| (*f).to_owned())
            .collect()
    };
    let mut features = listed;
    if !features.is_empty() && !features.iter().any(|f| f == "organizations") {
        features.insert(0, "organizations".into());
    }
    let base = LicenseState {
        mode: LicenseMode::Licensed,
        features,
        licensee: Some(payload.licensee.clone()),
        expires_at: Some(payload.expires_at),
        max_orgs: payload.max_orgs,
        message: None,
    };
    if now_ms > payload.expires_at + GRACE_DAYS * DAY_MS {
        return LicenseState {
            mode: LicenseMode::Invalid,
            features: Vec::new(),
            licensee: base.licensee,
            expires_at: base.expires_at,
            max_orgs: None,
            message: Some(format!(
                "The licence expired on {}. Renew it to turn the enterprise features back on.",
                iso_day(payload.expires_at)
            )),
        };
    }
    let message = (now_ms > payload.expires_at).then(|| {
        format!(
            "The licence expired on {}; the features stop {GRACE_DAYS} days later. Renew it now.",
            iso_day(payload.expires_at)
        )
    });
    LicenseState { message, ..base }
}

/// Issues a licence key (tests and `ee/scripts/license-issue.ts`). `seed` is the raw 32-byte
/// Ed25519 private key seed.
pub fn issue_license(seed: &[u8; 32], payload: &LicensePayload) -> String {
    let key = SigningKey::from_bytes(seed);
    let bytes = serde_json::to_vec(payload).expect("licence payload serializes");
    let signature = key.sign(&bytes);
    format!(
        "{PREFIX}{}.{}",
        b64url(&bytes),
        b64url(&signature.to_bytes())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed() -> [u8; 32] {
        let mut seed = [0u8; 32];
        for (i, byte) in seed.iter_mut().enumerate() {
            *byte = i as u8;
        }
        seed
    }

    fn public_key() -> String {
        let key = SigningKey::from_bytes(&seed());
        base64::engine::general_purpose::STANDARD.encode(key.verifying_key().to_bytes())
    }

    fn payload(expires_at: i64) -> LicensePayload {
        LicensePayload {
            v: 1,
            id: "lic_1".into(),
            licensee: "Acme".into(),
            features: vec!["sso".into(), "scim".into()],
            max_orgs: Some(3),
            edition: Some("self-hosted".into()),
            issued_at: 1_700_000_000_000,
            expires_at,
        }
    }

    fn check(key: &str, now: i64) -> LicenseState {
        check_license(
            Some(key),
            false,
            Some("self-hosted"),
            now,
            Some(&[public_key()]),
        )
    }

    #[test]
    fn accepts_a_signed_licence_and_adds_organizations() {
        let state = check(
            &issue_license(&seed(), &payload(2_000_000_000_000)),
            1_800_000_000_000,
        );
        assert_eq!(state.mode, LicenseMode::Licensed);
        assert_eq!(state.licensee.as_deref(), Some("Acme"));
        assert_eq!(state.max_orgs, Some(3));
        assert_eq!(state.features, vec!["organizations", "sso", "scim"]);
        assert!(state.message.is_none());
    }

    #[test]
    fn star_grants_every_feature() {
        let mut p = payload(2_000_000_000_000);
        p.features = vec!["*".into()];
        let state = check(&issue_license(&seed(), &p), 1_800_000_000_000);
        assert_eq!(state.features.len(), FEATURES.len());
        assert!(state.features.iter().any(|f| f == "organizations"));
    }

    #[test]
    fn rejects_a_bad_signature_tampering_and_bad_versions() {
        let key = issue_license(&seed(), &payload(2_000_000_000_000));
        let mut tampered = key.clone();
        // Flip a character in the payload segment, keeping the signature.
        let dot = tampered.find('.').unwrap();
        let mut bytes: Vec<char> = tampered.chars().collect();
        bytes[PREFIX.len() + 1] = if bytes[PREFIX.len() + 1] == 'A' {
            'B'
        } else {
            'A'
        };
        tampered = bytes.into_iter().collect();
        assert_eq!(
            check(&tampered, 1_800_000_000_000).mode,
            LicenseMode::Invalid
        );
        let mut p = payload(2_000_000_000_000);
        p.v = 2;
        assert!(
            check(&issue_license(&seed(), &p), 1_800_000_000_000)
                .message
                .unwrap()
                .contains("version")
        );
        let _ = dot;
    }

    #[test]
    fn edition_must_match() {
        let key = issue_license(&seed(), &payload(2_000_000_000_000));
        let state = check_license(
            Some(&key),
            false,
            Some("cloud"),
            1_800_000_000_000,
            Some(&[public_key()]),
        );
        assert_eq!(state.mode, LicenseMode::Invalid);
        assert!(state.message.unwrap().contains("self-hosted"));
    }

    #[test]
    fn grace_then_expiry() {
        let key = issue_license(&seed(), &payload(1_700_000_000_000));
        let grace = check(&key, 1_700_000_000_000 + 10 * DAY_MS);
        assert_eq!(grace.mode, LicenseMode::Licensed);
        assert!(grace.message.unwrap().contains("Renew it now"));
        let expired = check(&key, 1_700_000_000_000 + 15 * DAY_MS);
        assert_eq!(expired.mode, LicenseMode::Invalid);
        assert!(expired.message.unwrap().contains("expired on 2023-11-14"));
        assert_eq!(expired.licensee.as_deref(), Some("Acme"));
    }

    #[test]
    fn development_mode_is_self_hosted_only() {
        let dev = check_license(None, true, Some("self-hosted"), 0, None);
        assert_eq!(dev.mode, LicenseMode::Development);
        assert_eq!(dev.features.len(), FEATURES.len());
        let cloud = check_license(None, true, Some("cloud"), 0, None);
        assert_eq!(cloud.mode, LicenseMode::Invalid);
        assert_eq!(
            check_license(None, false, None, 0, None).mode,
            LicenseMode::Invalid
        );
    }

    #[test]
    fn the_built_in_keys_are_valid_ed25519_keys_and_refuse_a_foreign_signature() {
        for key in LICENSE_PUBLIC_KEYS {
            let bytes = b64_decode(key).expect("base64");
            let bytes: [u8; 32] = bytes.try_into().expect("32 bytes");
            VerifyingKey::from_bytes(&bytes).expect("an Ed25519 point");
        }
        // A licence signed by a key that is not listed never verifies with the built-in list.
        let foreign = issue_license(&seed(), &payload(2_000_000_000_000));
        let state = check_license(
            Some(&foreign),
            false,
            Some("self-hosted"),
            1_800_000_000_000,
            None,
        );
        assert_eq!(state.mode, LicenseMode::Invalid);
        assert!(state.message.unwrap().contains("signature"));
    }

    #[test]
    fn rejects_wrong_shapes() {
        assert!(
            check_license(Some("nope"), false, None, 0, None)
                .message
                .unwrap()
                .contains("frl1_")
        );
        assert!(
            check_license(Some("frl1_aaaa"), false, None, 0, None)
                .message
                .unwrap()
                .contains("frl1_")
        );
        assert_eq!(
            check_license(Some("frl1_%%%%.%%%%"), false, None, 0, None).mode,
            LicenseMode::Invalid
        );
    }
}
