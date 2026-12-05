//! `seal`/`unseal` from `services/secrets.ts`: `v1:<key id>:<base64 nonce>:<base64 ct>` and
//! `plain:<base64 json>`.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::aes::cipher::consts::U12;
use aes_gcm::{Aes256Gcm, Nonce};

use crate::SecretMap;
use crate::b64;
use crate::error::SecretError;
use crate::key::SecretKey;

/// Version prefix of a sealed value.
pub const SEALED_PREFIX: &str = "v1:";
/// Prefix of a value stored without a key.
pub const PLAIN_PREFIX: &str = "plain:";
/// AES-GCM nonce length, in bytes (96 bits, the WebCrypto recommendation).
pub const NONCE_LEN: usize = 12;
/// AES-GCM tag length, in bytes. `aes-gcm` appends it to the ciphertext, as WebCrypto does.
pub const TAG_LEN: usize = 16;

/// Seals raw bytes with a fresh 12-byte nonce drawn from the platform RNG.
///
/// Returns `v1:<key id>:<base64 nonce>:<base64 ciphertext+tag>`. This is the only function in the
/// crate that uses randomness; everything else is deterministic for a given input.
pub fn seal(plaintext: &[u8], key: &SecretKey) -> Result<String, SecretError> {
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::getrandom(&mut nonce).map_err(|e| SecretError::Random(e.to_string()))?;
    seal_with_nonce(plaintext, key, nonce)
}

/// Seals raw bytes with the given nonce. The nonce must be unique per key and message; exposed for
/// the cross-language vectors and for reproducing a known ciphertext, not for callers that seal.
pub fn seal_with_nonce(
    plaintext: &[u8],
    key: &SecretKey,
    nonce: [u8; NONCE_LEN],
) -> Result<String, SecretError> {
    let cipher = Aes256Gcm::new_from_slice(key.raw()).map_err(|_| SecretError::Encrypt)?;
    let ciphertext = cipher
        .encrypt(&Nonce::<U12>::from(nonce), plaintext)
        .map_err(|_| SecretError::Encrypt)?;
    Ok(format!(
        "{SEALED_PREFIX}{}:{}:{}",
        key.id(),
        b64::encode(nonce),
        b64::encode(ciphertext)
    ))
}

/// Opens a `v1:` or `plain:` value and returns its raw bytes.
///
/// A `v1:` value is opened with the primary key or any predecessor that matches its id; `plain:`
/// needs no key. See [`unseal`] for the JSON map form.
pub fn open_bytes(sealed: &str, key: Option<&SecretKey>) -> Result<Vec<u8>, SecretError> {
    match decrypt(sealed, key)? {
        Opened::Plain(bytes) | Opened::Sealed(bytes) => Ok(bytes),
    }
}

/// Opens a `v1:` or `plain:` value as UTF-8 text. [`open_bytes`] is the form for arbitrary bytes.
pub fn open(sealed: &str, key: Option<&SecretKey>) -> Result<String, SecretError> {
    String::from_utf8(open_bytes(sealed, key)?).map_err(|_| SecretError::Utf8)
}

/// What `seal(secrets, key)` writes in TypeScript: the non-empty entries of the map as compact JSON,
/// sealed, or `plain:<base64 json>` when there is no key. An all-empty map is `None` (the column is
/// left null). Empty strings are dropped, exactly as the TypeScript `seal` filters them.
pub fn seal_secrets(
    secrets: &SecretMap,
    key: Option<&SecretKey>,
) -> Result<Option<String>, SecretError> {
    let clean: SecretMap = secrets
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    if clean.is_empty() {
        return Ok(None);
    }
    let json = serde_json::to_vec(&clean).map_err(|e| SecretError::Json(e.to_string()))?;
    match key {
        None => Ok(Some(format!("{PLAIN_PREFIX}{}", b64::encode(json)))),
        Some(key) => seal(&json, key).map(Some),
    }
}

/// `unseal(stored, key)`: a sealed or `plain:` JSON map back into memory.
///
/// `None` and `""` are an empty map. A `plain:` value needs no key; a `v1:` value needs one, and
/// must name the primary key or a predecessor. A sealed value that decrypts but is not a JSON
/// object of strings is reported as [`SecretError::Decrypt`], like the TypeScript implementation;
/// a malformed `plain:` value is reported as [`SecretError::Json`] / [`SecretError::Plain`].
pub fn unseal(stored: Option<&str>, key: Option<&SecretKey>) -> Result<SecretMap, SecretError> {
    let Some(stored) = stored.filter(|value| !value.is_empty()) else {
        return Ok(SecretMap::new());
    };
    match decrypt(stored, key)? {
        Opened::Plain(bytes) => {
            serde_json::from_slice(&bytes).map_err(|e| SecretError::Json(e.to_string()))
        }
        Opened::Sealed(bytes) => serde_json::from_slice(&bytes).map_err(|_| SecretError::Decrypt),
    }
}

/// Whether a stored value is already what this server would write: `plain:` when there is no key,
/// or `v1:` with the primary key's id. Values sealed with a predecessor are stale (they should be
/// re-sealed), and so is any `v1:` value when a key now exists. This is the rule the TypeScript
/// backfill uses (`isCurrent` in `services/seal-backfill.ts`).
pub fn is_current(stored: Option<&str>, key: Option<&SecretKey>) -> bool {
    let Some(stored) = stored.filter(|value| !value.is_empty()) else {
        return true;
    };
    match key {
        None => stored.starts_with(PLAIN_PREFIX) || stored.starts_with(SEALED_PREFIX),
        Some(key) => {
            let Some(rest) = stored.strip_prefix(SEALED_PREFIX) else {
                return false;
            };
            let Some(rest) = rest.strip_prefix(key.id()) else {
                return false;
            };
            rest.starts_with(':')
        }
    }
}

enum Opened {
    Plain(Vec<u8>),
    Sealed(Vec<u8>),
}

fn decrypt(stored: &str, key: Option<&SecretKey>) -> Result<Opened, SecretError> {
    if let Some(rest) = stored.strip_prefix(PLAIN_PREFIX) {
        return Ok(Opened::Plain(
            b64::decode(rest).map_err(|e| SecretError::Plain(e.to_string()))?,
        ));
    }

    // TypeScript destructures the first four colon-separated fields and ignores any later ones.
    let fields: Vec<&str> = stored.split(':').collect();
    let version = fields.first().copied().unwrap_or_default();
    let id = fields.get(1).copied().unwrap_or_default();
    let iv = fields.get(2).copied();
    let ciphertext = fields.get(3).copied();
    let (Some(iv), Some(ciphertext)) = (iv, ciphertext) else {
        return Err(SecretError::Format);
    };
    if version != "v1" || iv.is_empty() || ciphertext.is_empty() {
        return Err(SecretError::Format);
    }

    let Some(key) = key else {
        return Err(SecretError::NoKey);
    };
    let Some(key) = key.find(id) else {
        return Err(SecretError::WrongKey);
    };

    let iv = b64::decode(iv).map_err(|_| SecretError::Decrypt)?;
    let iv: [u8; NONCE_LEN] = iv.try_into().map_err(|_| SecretError::Decrypt)?;
    let ciphertext = b64::decode(ciphertext).map_err(|_| SecretError::Decrypt)?;
    if ciphertext.len() < TAG_LEN {
        return Err(SecretError::Decrypt);
    }

    let cipher = Aes256Gcm::new_from_slice(key.raw()).map_err(|_| SecretError::Decrypt)?;
    let plaintext = cipher
        .decrypt(&Nonce::<U12>::from(iv), ciphertext.as_slice())
        .map_err(|_| SecretError::Decrypt)?;
    Ok(Opened::Sealed(plaintext))
}
