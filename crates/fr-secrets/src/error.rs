use thiserror::Error;

/// Why a key could not be resolved or a stored value could not be opened.
///
/// The four messages that reach a developer are copied from `services/secrets.ts`, so the
/// dashboard shows the same explanation on Rust and on the TypeScript server.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SecretError {
    /// `FULLREVENUE_ENCRYPTION_KEY` is set but is only commas and whitespace.
    #[error(
        "FULLREVENUE_ENCRYPTION_KEY has no key in it. Set it to the base64 of 32 random bytes (openssl rand -base64 32), or \"new,old\" during a rotation, or leave it unset."
    )]
    NoEncryptionKey,

    /// A part of `FULLREVENUE_ENCRYPTION_KEY` is not base64 of 32 bytes.
    #[error(
        "FULLREVENUE_ENCRYPTION_KEY must be the base64 of 32 random bytes (openssl rand -base64 32), or a comma-separated list of such keys during a rotation."
    )]
    BadEncryptionKey,

    /// `FULLREVENUE_SIGNING_KEY` is not base64 or is empty after decoding.
    #[error(
        "FULLREVENUE_SIGNING_KEY is not the base64 of the Ed25519 private key seed it holds: {0}"
    )]
    BadSigningKey(String),

    /// The platform RNG refused to produce a nonce.
    #[error("no system randomness: {0}")]
    Random(String),

    /// AES-256-GCM encryption failed (only possible for a message of 2^36 bytes or more).
    #[error("AES-256-GCM encryption failed")]
    Encrypt,

    /// The value does not start with `v1:` or `plain:` and is not shaped like either.
    #[error("The stored credentials are in an unknown format. Enter them again.")]
    Format,

    /// The value is sealed, but this server was given no key.
    #[error(
        "The credentials are encrypted, but this server has no FULLREVENUE_ENCRYPTION_KEY or FULLREVENUE_SIGNING_KEY to decrypt them."
    )]
    NoKey,

    /// The value names a key id that is not the primary key or one of its predecessors.
    #[error(
        "The credentials were encrypted with a different key (FULLREVENUE_ENCRYPTION_KEY or FULLREVENUE_SIGNING_KEY changed). Enter them again."
    )]
    WrongKey,

    /// The IV or ciphertext is damaged, or the GCM tag does not verify.
    #[error("The stored credentials could not be decrypted. Enter them again.")]
    Decrypt,

    /// A `plain:` value is not base64.
    #[error("The stored credentials are not valid base64: {0}")]
    Plain(String),

    /// A stored value is not a JSON object of strings.
    #[error("The stored credentials are not a JSON object of strings: {0}")]
    Json(String),

    /// A decrypted value is not UTF-8.
    #[error("The stored credentials are not UTF-8")]
    Utf8,
}
