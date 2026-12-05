//! Compliance exports (`ee/server/exports.ts`): CSV escaping, the export signing key derived from
//! the deployment's signing material, and Ed25519 signatures over the exact response bytes.
//!
//! The key is HKDF-SHA256 over `FULLREVENUE_SIGNING_KEY` (else `FULLREVENUE_ENCRYPTION_KEY`) with the
//! salt `revenuedot` and the info `compliance exports v1`, exactly the WebCrypto derivation the
//! TypeScript uses, so a file signed by either runtime verifies with the other's public key.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::Signer as _;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// A file an export can produce.
pub const EXPORT_KINDS: [&str; 2] = ["audit_logs", "access_review"];
/// Rows per export; narrow the dates for more.
pub const EXPORT_MAX_ROWS: usize = 200_000;
/// The signature header (`SIGNATURE_HEADER`).
pub const SIGNATURE_HEADER: &str = "X-FullRevenue-Signature";
/// The key id header (`KEY_ID_HEADER`).
pub const KEY_ID_HEADER: &str = "X-FullRevenue-Key-Id";
/// The content digest header (`DIGEST_HEADER`).
pub const DIGEST_HEADER: &str = "X-FullRevenue-Content-SHA256";

pub struct ExportKey {
    signing: ed25519_dalek::SigningKey,
    pub public_key: String,
    pub key_id: String,
}

impl std::fmt::Debug for ExportKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ExportKey")
            .field("public_key", &self.public_key)
            .field("key_id", &self.key_id)
            .finish()
    }
}

/// `exportKey`: the key derived from the signing material, or `None` when the server has none.
pub fn export_key(signing_key: Option<&str>, encryption_key: Option<&str>) -> Option<ExportKey> {
    let material = signing_key
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            encryption_key
                .map(str::trim)
                .filter(|value| !value.is_empty())
        })?;
    let ikm = STANDARD.decode(material).ok()?;
    let seed = hkdf_sha256(b"revenuedot", &ikm, b"compliance exports v1", 32);
    let mut bytes = [0u8; 32];
    bytes.copy_from_slice(&seed[..32]);
    let signing = ed25519_dalek::SigningKey::from_bytes(&bytes);
    let public_key = STANDARD.encode(signing.verifying_key().to_bytes());
    let key_id = sha256_hex(public_key.as_bytes())[..16].to_owned();
    Some(ExportKey {
        signing,
        public_key,
        key_id,
    })
}

impl ExportKey {
    /// The `ed25519=<base64>` header value over these bytes.
    pub fn signature(&self, bytes: &[u8]) -> String {
        format!(
            "ed25519={}",
            STANDARD.encode(self.signing.sign(bytes).to_bytes())
        )
    }
}

/// RFC 5869 HKDF-SHA256.
pub fn hkdf_sha256(salt: &[u8], ikm: &[u8], info: &[u8], length: usize) -> Vec<u8> {
    let prk = hmac_sha256(salt, ikm);
    let mut okm = Vec::with_capacity(length);
    let mut previous: Vec<u8> = Vec::new();
    let mut counter = 1u8;
    while okm.len() < length {
        let mut message = previous.clone();
        message.extend_from_slice(info);
        message.push(counter);
        previous = hmac_sha256(&prk, &message).to_vec();
        okm.extend_from_slice(&previous);
        counter = counter.wrapping_add(1);
    }
    okm.truncate(length);
    okm
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    for byte in &block {
        inner.update([byte ^ 0x36]);
    }
    inner.update(data);
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    for byte in &block {
        outer.update([byte ^ 0x5c]);
    }
    outer.update(inner);
    outer.finalize().into()
}

/// Lowercase hex SHA-256.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// RFC 4180 CSV. Cells a spreadsheet would run as a formula (`=`, `+`, `-`, `@`, tab, CR) get a
/// leading apostrophe, exactly like `toCsv` in the TypeScript.
pub fn to_csv(columns: &[&str], rows: &[Value]) -> String {
    fn cell(value: Option<&Value>) -> String {
        let mut text = match value {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
        };
        if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
            text = format!("'{text}");
        }
        if text.contains([',', '"', '\r', '\n']) {
            text = format!("\"{}\"", text.replace('"', "\"\""));
        }
        text
    }
    let mut out = columns.join(",");
    for row in rows {
        out.push_str("\r\n");
        let values: Vec<String> = columns
            .iter()
            .map(|column| cell(row.get(*column)))
            .collect();
        out.push_str(&values.join(","));
    }
    out.push_str("\r\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hkdf_matches_rfc_5869_test_case_one() {
        let ikm = [0x0bu8; 22];
        let salt: Vec<u8> = (0x00u8..=0x0c).collect();
        let info: Vec<u8> = (0xf0u8..=0xf9).collect();
        let okm = hkdf_sha256(&salt, &ikm, &info, 42);
        assert_eq!(
            okm.iter().map(|b| format!("{b:02x}")).collect::<String>(),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );
    }

    #[test]
    fn csv_quotes_and_neutralises_formulas() {
        let rows = vec![
            serde_json::json!({ "a": "=SUM(A1)", "b": "a,b", "c": 1 }),
            serde_json::json!({ "a": "plain", "b": "say \"hi\"", "c": null }),
        ];
        assert_eq!(
            to_csv(&["a", "b", "c"], &rows),
            "a,b,c\r\n'=SUM(A1),\"a,b\",1\r\nplain,\"say \"\"hi\"\"\",\r\n"
        );
    }

    #[test]
    fn the_export_key_is_derived_and_stable() {
        let material = STANDARD.encode([7u8; 32]);
        let first = export_key(Some(&material), None).expect("key");
        let second = export_key(None, Some(&material)).expect("fallback");
        assert_eq!(first.public_key, second.public_key);
        assert_eq!(first.key_id.len(), 16);
        assert!(export_key(None, None).is_none());
    }
}
