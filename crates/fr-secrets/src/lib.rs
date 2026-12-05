//! Sealed secrets for store credentials, integration credentials and data exports: AES-256-GCM,
//! byte-compatible with `apps/server/src/services/secrets.ts` (WebCrypto on Node and Cloudflare
//! Workers).
//!
//! # Stored format
//!
//! ```text
//! v1:<key id>:<base64 nonce>:<base64 ciphertext>
//! plain:<base64 JSON>
//! ```
//!
//! * `v1` is the only sealed version. `plain:` is written only when the server has no key at all,
//!   and is what a server without a key can open.
//! * `<key id>` is the first 8 lowercase hex characters of SHA-256 over the raw 32-byte AES key.
//! * The nonce is 12 random bytes; AES-256-GCM appends its 16-byte tag to the ciphertext, as
//!   WebCrypto does. There is no associated data.
//! * The plaintext of a sealed map is compact JSON (`JSON.stringify` of the object), so it is
//!   `{"key":"value",…}`. `serde_json` writes object keys in sorted order; WebCrypto does not care,
//!   and neither parser does.
//!
//! # Key sourcing
//!
//! [`secret_key_from`] mirrors `secretKeyFrom`:
//!
//! 1. `FULLREVENUE_ENCRYPTION_KEY`, when set: base64 of 32 random bytes, or `"new,old,…"` during a
//!    rotation. The first key seals; every key opens; the tick's backfill re-seals with the first.
//! 2. Otherwise a key derived from `FULLREVENUE_SIGNING_KEY` (HKDF-SHA256, salt `revenuedot`, info
//!    `integration secrets v1`), so FullRevenue Cloud encrypts with no extra setup.
//! 3. Otherwise `None`: values are stored as `plain:` and are still never returned by the API.
//!
//! When both are set, the key derived from the signing key stays in the ring as an older key, so a
//! server that adds a dedicated key keeps reading what it sealed before.
//!
//! # Purity
//!
//! No I/O, clock or global state. The only entropy is the 12-byte nonce that [`seal`] draws from
//! the platform RNG; [`seal_with_nonce`] takes it as an argument for reproducible vectors and tests.
//!
//! # Scope
//!
//! This crate is the format and the key ring, not the database: reading `apps.secrets`,
//! `integrations.secrets`, `users.totp_secret` and friends, and deciding when to re-seal, stays in
//! `fr-db` / the API adapters (see [`is_current`] for the backfill's staleness rule).

#![forbid(unsafe_code)]

mod b64;
mod error;
mod hint;
mod key;
mod merge;
mod seal;
mod store;

pub use error::SecretError;
pub use hint::{hint_of, last_four};
pub use key::{SecretKey, secret_key_from};
pub use merge::{MergedSecrets, SecretUpdate, merge_secrets};
pub use seal::{
    NONCE_LEN, PLAIN_PREFIX, SEALED_PREFIX, TAG_LEN, is_current, open, open_bytes, seal,
    seal_secrets, seal_with_nonce, unseal,
};
pub use store::{
    PaddleEnvironment, PaddleKeyHint, STORE_SECRET_FIELDS, StripeKeyHint, StripeKeyKind,
    StripeMode, paddle_key_hint_of, secret_text, store_secret_fields, store_secret_hint,
    stripe_key_hint_of,
};

use std::collections::BTreeMap;

/// A set of named secrets, as stored in a sealed column (`api_key`, `webhook_secret`, …).
pub type SecretMap = BTreeMap<String, String>;
