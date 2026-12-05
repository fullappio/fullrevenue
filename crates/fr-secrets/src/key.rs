//! The sealing key and the key ring: `secretKeyFrom` in `services/secrets.ts`.

use hkdf::Hkdf;
use sha2::{Digest, Sha256};

use crate::b64;
use crate::error::SecretError;

/// HKDF salt for the key derived from `FULLREVENUE_SIGNING_KEY`.
const DERIVE_SALT: &[u8] = b"revenuedot";
/// HKDF info for the key derived from `FULLREVENUE_SIGNING_KEY`.
const DERIVE_INFO: &[u8] = b"integration secrets v1";

/// One AES-256-GCM key plus the older keys that may still open stored values.
///
/// The primary key seals; `previous` only opens. During a rotation
/// `FULLREVENUE_ENCRYPTION_KEY="new,old"` makes `new` primary and `old` a predecessor; the key
/// derived from `FULLREVENUE_SIGNING_KEY` joins the ring as well when both settings are present.
///
/// `Debug` prints the id and the number of predecessors, never the raw key.
#[derive(Clone)]
pub struct SecretKey {
    id: String,
    raw: [u8; 32],
    previous: Vec<SecretKey>,
}

impl SecretKey {
    /// A key from its raw 32 bytes. Its id is the one stored in `v1:<id>:…`.
    pub fn from_raw(raw: [u8; 32]) -> Self {
        Self {
            id: key_id(&raw),
            raw,
            previous: Vec::new(),
        }
    }

    /// The key from its base64 form: 32 random bytes, as `openssl rand -base64 32` prints them.
    pub fn from_base64(encoded: &str) -> Result<Self, SecretError> {
        let raw = b64::decode(encoded.trim()).map_err(|_| SecretError::BadEncryptionKey)?;
        let raw: [u8; 32] = raw.try_into().map_err(|_| SecretError::BadEncryptionKey)?;
        Ok(Self::from_raw(raw))
    }

    /// The 8 hexadecimal characters written after `v1:` in a sealed value.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Adds older keys that may still open stored values (the rest of a `"new,old"` list and the
    /// key derived from the signing key). They never seal.
    #[must_use]
    pub fn with_previous(mut self, previous: impl IntoIterator<Item = Self>) -> Self {
        self.previous = previous.into_iter().collect();
        self
    }

    /// The older keys, in the order they were given.
    pub fn previous(&self) -> &[Self] {
        &self.previous
    }

    pub(crate) fn raw(&self) -> &[u8; 32] {
        &self.raw
    }

    /// The key that matches a stored id: the primary first, then the predecessors.
    pub(crate) fn find(&self, id: &str) -> Option<&Self> {
        if self.id == id {
            return Some(self);
        }
        self.previous.iter().find(|key| key.id == id)
    }
}

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretKey")
            .field("id", &self.id)
            .field("previous", &self.previous.len())
            .finish()
    }
}

/// Resolves the sealing key ring: an explicit encryption key wins, else one derived from the
/// signing key, else `None` (values are stored as `plain:`).
///
/// Mirrors `secretKeyFrom(encryptionKey, signingKey)`:
/// * whitespace around either setting is ignored; an empty setting counts as unset;
/// * the encryption key is a comma-separated list, the first key sealing and the rest opening;
/// * every key must be base64 of exactly 32 bytes;
/// * when both settings are present, the signing-derived key is a predecessor.
pub fn secret_key_from(
    encryption_key: Option<&str>,
    signing_key: Option<&str>,
) -> Result<Option<SecretKey>, SecretError> {
    let encryption = encryption_key.map(str::trim).unwrap_or("");
    let signing = signing_key.map(str::trim).unwrap_or("");

    if !encryption.is_empty() {
        let parts: Vec<&str> = encryption
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.is_empty() {
            return Err(SecretError::NoEncryptionKey);
        }
        let mut keys = Vec::with_capacity(parts.len());
        for part in parts {
            keys.push(SecretKey::from_base64(part)?);
        }
        let mut primary = keys.remove(0);
        primary.previous = keys;
        if !signing.is_empty() {
            primary.previous.push(derived_from_signing_key(signing)?);
        }
        return Ok(Some(primary));
    }

    if !signing.is_empty() {
        return Ok(Some(derived_from_signing_key(signing)?));
    }

    Ok(None)
}

/// HKDF-SHA256(signing key seed, salt `revenuedot`, info `integration secrets v1`) → 32 bytes.
///
/// The signing key is the base64 of a 32-byte Ed25519 seed; HKDF accepts any non-empty IKM, and
/// so does this, exactly like the WebCrypto path.
fn derived_from_signing_key(signing_key: &str) -> Result<SecretKey, SecretError> {
    let ikm = b64::decode(signing_key).map_err(|e| SecretError::BadSigningKey(e.to_string()))?;
    if ikm.is_empty() {
        return Err(SecretError::BadSigningKey("it decodes to no bytes".into()));
    }
    let hkdf = Hkdf::<Sha256>::new(Some(DERIVE_SALT), &ikm);
    let mut raw = [0u8; 32];
    hkdf.expand(DERIVE_INFO, &mut raw)
        .map_err(|e| SecretError::BadSigningKey(e.to_string()))?;
    Ok(SecretKey::from_raw(raw))
}

/// First 8 lowercase hex characters of SHA-256 over the raw key.
fn key_id(raw: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(raw);
    let mut id = String::with_capacity(8);
    for byte in &digest[..4] {
        id.push(HEX[(byte >> 4) as usize] as char);
        id.push(HEX[(byte & 0x0f) as usize] as char);
    }
    id
}
