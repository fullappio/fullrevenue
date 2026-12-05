//! Response signing that the RevenueCat SDKs verify ("Trusted Entitlements").
//!
//! Source of truth: `apps/server/src/services/signing.ts`. The wire format comes from
//! purchases-ios `Sources/Security/Signing.swift` and purchases-android
//! `.../common/verification/SigningManager.kt` (MIT).
//!
//! The SDKs read the `X-Signature` response header: base64 of 180 bytes laid out as
//! ```text
//! [0..32)    intermediate Ed25519 public key (raw)
//! [32..36)   intermediate key expiration, little-endian uint32, days since 1970-01-01
//! [36..100)  root key signature over (expiration ‖ intermediate public key)
//! [100..116) random salt
//! [116..180) intermediate key signature over the payload message
//! ```
//! The payload message is
//! `salt ‖ api key ‖ nonce ‖ request path ‖ X-Post-Params-Hash ‖ X-Headers-Hash ‖
//! X-RevenueCat-Request-Time ‖ X-RevenueCat-ETag ‖ response body`, UTF-8 for the strings and raw
//! bytes for the nonce and the body.
//!
//! The root key is `FULLREVENUE_SIGNING_KEY` (base64 of a 32-byte Ed25519 seed); apps pin its public
//! key. The process mints one intermediate key, certifies it with the root key and renews it when
//! fewer than seven days remain, exactly like `ResponseSigner` in the TypeScript.
//!
//! Differences from the TypeScript, all deliberate:
//! - signing and verification are native and synchronous, so there is no `Promise` cache: one
//!   [`Mutex`] holds the intermediate key and the first caller mints it;
//! - the clock is a [`Clock`] (an `Arc` of a function) instead of a Hono context, because Workers
//!   has no `SystemTime` and tests pin it;
//! - an absent `X-Nonce` is still signed, with an empty nonce, exactly like `fromBase64("")` in the
//!   TypeScript (its test "offerings without nonce or ETag" relies on it); only a nonce that does
//!   not decode leaves the response unsigned, like the TypeScript's `catch { return; }`.

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{DateTime, Utc};
use ed25519_dalek::Signer as _;
use rand::RngCore;
use rand::rngs::OsRng;
use serde_json::json;

use crate::AppState;

/// The response header the SDKs read.
pub const SIGNATURE_HEADER: &str = "X-Signature";
/// The response header the SDKs fold into the signed message.
pub const REQUEST_TIME_HEADER: &str = "X-RevenueCat-Request-Time";
/// `GET` path that publishes the root public key.
pub const SIGNING_KEY_PATH: &str = "/.well-known/fullrevenue-signing-key";
/// The SDKs reject any other length before parsing the bytes.
pub const SIGNATURE_SIZE: usize = 180;

/// `SIGNING_KEY_ENV` in `apps/server/src/services/signing.ts`.
pub const SIGNING_KEY_ENV: &str = "FULLREVENUE_SIGNING_KEY";

const DAY_MS: i64 = 86_400_000;
const HEADER_SIZE: usize = 100;
const KEY_SIZE: usize = 32;
const EXPIRATION_SIZE: usize = 4;
const SALT_SIZE: usize = 16;
/// 101, 204, 205 and 304 cannot carry a body; Hono rebuilds those answers with `null`.
const NULL_BODY_STATUSES: [u16; 4] = [101, 204, 205, 304];

/// The injected clock: Workers pass `worker::Date`, tests a fixed instant.
pub type Clock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

/// The environment lookup response signing needs, so no module reads the process environment
/// itself: natively `std::env::var`, in a Worker `env.var`.
pub type EnvLookup<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Everything the SDK folds into the signed payload besides the salt.
#[derive(Debug, Clone, Copy)]
pub struct SignatureParts<'a> {
    /// Bearer token from the request's Authorization header; empty when there is none.
    pub api_key: &'a str,
    /// Raw nonce bytes (base64-decoded `X-Nonce`); empty when absent.
    pub nonce: &'a [u8],
    /// Raw, still percent-encoded URL path without the query string.
    pub path: &'a str,
    pub post_params_hash: &'a str,
    pub headers_hash: &'a str,
    pub request_time: &'a str,
    pub etag: &'a str,
    pub body: &'a [u8],
}

/// `salt ‖ api key ‖ nonce ‖ path ‖ X-Post-Params-Hash ‖ X-Headers-Hash ‖ request time ‖ etag ‖ body`.
pub fn signed_message(salt: &[u8], parts: &SignatureParts<'_>) -> Vec<u8> {
    let size = salt.len()
        + parts.api_key.len()
        + parts.nonce.len()
        + parts.path.len()
        + parts.post_params_hash.len()
        + parts.headers_hash.len()
        + parts.request_time.len()
        + parts.etag.len()
        + parts.body.len();
    let mut message = Vec::with_capacity(size);
    message.extend_from_slice(salt);
    message.extend_from_slice(parts.api_key.as_bytes());
    message.extend_from_slice(parts.nonce);
    message.extend_from_slice(parts.path.as_bytes());
    message.extend_from_slice(parts.post_params_hash.as_bytes());
    message.extend_from_slice(parts.headers_hash.as_bytes());
    message.extend_from_slice(parts.request_time.as_bytes());
    message.extend_from_slice(parts.etag.as_bytes());
    message.extend_from_slice(parts.body);
    message
}

/// A `FULLREVENUE_SIGNING_KEY` that is not the base64 of a 32-byte Ed25519 seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeedError;

impl SeedError {
    /// The same sentence `parseSeed` throws in `apps/server/src/services/signing.ts`, including how
    /// to make a key.
    pub const MESSAGE: &'static str = "FULLREVENUE_SIGNING_KEY must be the base64 of a 32-byte \
        Ed25519 private key seed. Generate one with `pnpm tsx scripts/signing-keygen.ts`.";
}

impl std::fmt::Display for SeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(Self::MESSAGE)
    }
}

impl std::error::Error for SeedError {}

/// Decodes and checks a base64 Ed25519 seed, like `parseSeed`: surrounding whitespace is ignored,
/// URL-safe spellings and missing padding are accepted, and any other length is an error.
pub fn parse_seed(seed_b64: &str) -> Result<[u8; KEY_SIZE], SeedError> {
    match decode_base64(seed_b64.trim()) {
        Some(seed) => seed.try_into().map_err(|_| SeedError),
        None => Err(SeedError),
    }
}

/// `fromBase64` in `apps/server/src/services/signing.ts`: whitespace ignored, `-`/`_` accepted,
/// padding restored, `None` for anything `atob` would refuse.
fn decode_base64(value: &str) -> Option<Vec<u8>> {
    let mut clean = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_whitespace() {
            continue;
        }
        clean.push(match character {
            '-' => '+',
            '_' => '/',
            other => other,
        });
    }
    let trimmed = clean.trim_end_matches('=');
    let mut padded = String::with_capacity(trimmed.len() + 3);
    padded.push_str(trimmed);
    while !padded.len().is_multiple_of(4) {
        padded.push('=');
    }
    STANDARD.decode(padded).ok()
}

/// How long an intermediate key lives and how early it is replaced; the TypeScript defaults are
/// 30 and 7 days (`SignerOptions`).
#[derive(Debug, Clone, Copy)]
pub struct SignerOptions {
    pub intermediate_lifetime_days: u32,
    pub renew_within_days: u32,
}

impl Default for SignerOptions {
    fn default() -> Self {
        Self {
            intermediate_lifetime_days: 30,
            renew_within_days: 7,
        }
    }
}

/// Signs responses with an in-memory intermediate key that the root key certifies.
#[derive(Clone)]
pub struct Signer {
    inner: Arc<SignerInner>,
}

impl std::fmt::Debug for Signer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print the root key or a seed; the public key is the only safe half.
        f.debug_struct("Signer")
            .field("public_key", &self.inner.root_public)
            .finish_non_exhaustive()
    }
}

struct SignerInner {
    root: ed25519_dalek::SigningKey,
    root_public: String,
    now: Clock,
    lifetime_days: u32,
    renew_ms: i64,
    current: Mutex<Option<Intermediate>>,
}

#[derive(Clone)]
struct Intermediate {
    key: ed25519_dalek::SigningKey,
    /// Public key ‖ expiration ‖ root signature: the first 100 bytes of every signature.
    header: [u8; HEADER_SIZE],
    expires_at_ms: i64,
}

impl Signer {
    /// Parses the root seed and keeps the clock and the 30-day/7-day defaults.
    pub fn new(seed_b64: &str, now: Clock) -> Result<Self, SeedError> {
        Self::with_options(seed_b64, now, SignerOptions::default())
    }

    /// [`Signer::new`] with explicit intermediate-key lifetimes (tests, and projects that rotate
    /// faster).
    pub fn with_options(
        seed_b64: &str,
        now: Clock,
        options: SignerOptions,
    ) -> Result<Self, SeedError> {
        let seed = parse_seed(seed_b64)?;
        let root = ed25519_dalek::SigningKey::from_bytes(&seed);
        let root_public = STANDARD.encode(root.verifying_key().to_bytes());
        Ok(Self {
            inner: Arc::new(SignerInner {
                root,
                root_public,
                now,
                lifetime_days: options.intermediate_lifetime_days,
                renew_ms: i64::from(options.renew_within_days) * DAY_MS,
                current: Mutex::new(None),
            }),
        })
    }

    /// Base64 raw root public key, the value apps pin (`publicKey()` in the TypeScript).
    pub fn public_key(&self) -> String {
        self.inner.root_public.clone()
    }

    /// The base64 `X-Signature` value for a response.
    pub fn sign_message(&self, parts: &SignatureParts<'_>) -> String {
        let now_ms = (self.inner.now)().timestamp_millis();
        let intermediate = self.intermediate(now_ms);
        let mut salt = [0u8; SALT_SIZE];
        OsRng.fill_bytes(&mut salt);
        let signature = intermediate.key.sign(&signed_message(&salt, parts));
        let mut output = [0u8; SIGNATURE_SIZE];
        output[..HEADER_SIZE].copy_from_slice(&intermediate.header);
        output[HEADER_SIZE..HEADER_SIZE + SALT_SIZE].copy_from_slice(&salt);
        output[HEADER_SIZE + SALT_SIZE..].copy_from_slice(&signature.to_bytes());
        STANDARD.encode(output)
    }

    /// The current intermediate key, minting a fresh one when fewer than `renew_ms` remain.
    fn intermediate(&self, now_ms: i64) -> Intermediate {
        let mut current = self
            .inner
            .current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(intermediate) = current.as_ref()
            && intermediate.expires_at_ms - now_ms >= self.inner.renew_ms
        {
            return intermediate.clone();
        }
        let minted = self.mint(now_ms);
        *current = Some(minted.clone());
        minted
    }

    fn mint(&self, now_ms: i64) -> Intermediate {
        let key = ed25519_dalek::SigningKey::generate(&mut OsRng);
        let public = key.verifying_key().to_bytes();
        // `Math.floor(nowMs / DAY_MS) + lifetimeDays`, then `setUint32(…, true)`: the cast keeps the
        // low 32 bits the same way for dates after 1970.
        let days = (now_ms.div_euclid(DAY_MS) + i64::from(self.inner.lifetime_days)) as u32;
        let expiration = days.to_le_bytes();
        let mut root_message = [0u8; EXPIRATION_SIZE + KEY_SIZE];
        root_message[..EXPIRATION_SIZE].copy_from_slice(&expiration);
        root_message[EXPIRATION_SIZE..].copy_from_slice(&public);
        let root_signature = self.inner.root.sign(&root_message).to_bytes();
        let mut header = [0u8; HEADER_SIZE];
        header[..KEY_SIZE].copy_from_slice(&public);
        header[KEY_SIZE..KEY_SIZE + EXPIRATION_SIZE].copy_from_slice(&expiration);
        header[KEY_SIZE + EXPIRATION_SIZE..].copy_from_slice(&root_signature);
        Intermediate {
            key,
            header,
            expires_at_ms: i64::from(days) * DAY_MS,
        }
    }
}

/// The signer from the environment, `None` when `FULLREVENUE_SIGNING_KEY` is unset or blank, and an
/// error when it is set but is not a 32-byte seed (`resolveSigner` in the TypeScript).
pub fn resolve_signer(env: EnvLookup<'_>, now: Clock) -> Result<Option<Signer>, SeedError> {
    match env(SIGNING_KEY_ENV) {
        Some(key) if !key.trim().is_empty() => Signer::new(&key, now).map(Some),
        _ => Ok(None),
    }
}

/// `/v1/*` and `/rcbilling/*`, the two mounts of `responseSigning` in `apps/server/src/app.ts`.
fn is_sdk_path(path: &str) -> bool {
    path == "/v1"
        || path.starts_with("/v1/")
        || path == "/rcbilling"
        || path.starts_with("/rcbilling/")
}

/// Signs 2xx/3xx responses after the route runs (`responseSigning`). Without a signer it passes
/// straight through; OPTIONS, HEAD, non-SDK paths and a nonce that does not decode are untouched.
pub(crate) async fn response_signing(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path().to_owned();
    let Some(signer) = state.signer().filter(|_| is_sdk_path(&path)) else {
        return next.run(request).await;
    };
    let method = request.method().clone();
    let request_headers = request.headers().clone();
    let response = next.run(request).await;
    let status = response.status().as_u16();
    if !(200..400).contains(&status) || method == Method::OPTIONS || method == Method::HEAD {
        return response;
    }
    // `c.req.header("x-nonce") ?? ""` then `fromBase64`: absent signs an empty nonce; a value that
    // does not decode leaves the response unsigned (`catch { return; }`).
    let Some(nonce) = decode_nonce(request_headers.get("x-nonce")) else {
        return response;
    };

    let (mut parts, body) = response.into_parts();
    let body = match to_bytes(body, usize::MAX).await {
        Ok(body) => body,
        // The TypeScript's `await res.arrayBuffer()` would throw into Hono's 500 handler here.
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let request_time = match parts
        .headers
        .get(REQUEST_TIME_HEADER)
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty())
    {
        Some(value) => value.to_owned(),
        None => {
            let value = state.now().timestamp_millis().to_string();
            if let Ok(header) = HeaderValue::from_str(&value) {
                parts.headers.insert(REQUEST_TIME_HEADER, header);
            }
            value
        }
    };
    let api_key = bearer_key(&request_headers);
    let post_params_hash = header_str(&request_headers, "x-post-params-hash").to_owned();
    let headers_hash = header_str(&request_headers, "x-headers-hash").to_owned();
    let etag = header_str(&parts.headers, "x-revenuecat-etag").to_owned();
    let signature = signer.sign_message(&SignatureParts {
        api_key: &api_key,
        nonce: &nonce,
        path: &path,
        post_params_hash: &post_params_hash,
        headers_hash: &headers_hash,
        request_time: &request_time,
        etag: &etag,
        body: &body,
    });
    if let Ok(value) = HeaderValue::from_str(&signature) {
        parts.headers.insert(SIGNATURE_HEADER, value);
    }
    let body = if NULL_BODY_STATUSES.contains(&status) {
        Body::empty()
    } else {
        Body::from(body)
    };
    Response::from_parts(parts, body)
}

/// `GET /.well-known/fullrevenue-signing-key`: the public key apps pin, or the 404 that says signing
/// is off.
pub(crate) async fn signing_key(State(state): State<AppState>) -> Response {
    match state.signer() {
        Some(signer) => Json(json!({
            "algorithm": "Ed25519",
            "public_key": signer.public_key(),
            "encoding": "base64",
            "header": SIGNATURE_HEADER,
            "docs": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs.md",
        }))
        .into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(json!({
                "code": 7259,
                "message": "Response signing is not configured on this server. Set FULLREVENUE_SIGNING_KEY.",
            })),
        )
            .into_response(),
    }
}

/// `/^Bearer (.*)$/i`: a matching prefix yields everything after the single space, else `""`.
fn bearer_key(headers: &HeaderMap) -> String {
    let Some(raw) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return String::new();
    };
    match raw.get(..7) {
        Some(prefix) if prefix.eq_ignore_ascii_case("Bearer ") => raw[7..].to_owned(),
        _ => String::new(),
    }
}

/// One header as text; absent, empty and non-ASCII values read as `""`, like `header() ?? ""`.
fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

fn decode_nonce(value: Option<&HeaderValue>) -> Option<Vec<u8>> {
    match value {
        None => Some(Vec::new()),
        Some(value) => decode_base64(value.to_str().ok()?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::body::to_bytes;
    use axum::http::Request;
    use axum::routing::{any, get};
    use ed25519_dalek::{Signature, Verifier as _, VerifyingKey};
    use tower::ServiceExt;

    /// Bytes 0..=31, base64 (a valid Ed25519 seed).
    const SEED: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
    const SEED_BYTES: [u8; 32] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
        25, 26, 27, 28, 29, 30, 31,
    ];
    /// `MTIzNDU2Nzg5MGFi`: "1234567890ab", the nonce RevenueCat's own tests use.
    const NONCE: &str = "MTIzNDU2Nzg5MGFi";

    /// 2026-11-30T12:34:56.789Z, the day floor is 20787.
    fn fixed_now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-30T12:34:56.789Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn clock() -> Clock {
        Arc::new(fixed_now)
    }

    fn state_with_seed() -> AppState {
        AppState::new(None, fixed_now)
            .with_signing_key(SEED)
            .unwrap()
    }

    /// The independent verifier: splits the 180 bytes and checks both signatures with
    /// `ed25519-dalek` directly. It never calls [`Signer`] or [`signed_message`].
    fn verify_signature(
        signature: &str,
        root_public_key: &str,
        parts: &SignatureParts<'_>,
    ) -> Result<(), String> {
        let bytes = STANDARD
            .decode(signature)
            .map_err(|error| format!("signature is not base64: {error}"))?;
        if bytes.len() != SIGNATURE_SIZE {
            return Err(format!("signature is {} bytes, not 180", bytes.len()));
        }
        let public: [u8; 32] = bytes[..32].try_into().unwrap();
        let expiration: [u8; 4] = bytes[32..36].try_into().unwrap();
        let root_signature: [u8; 64] = bytes[36..100].try_into().unwrap();
        let salt = &bytes[100..116];
        let payload_signature: [u8; 64] = bytes[116..180].try_into().unwrap();

        let root: [u8; 32] = STANDARD
            .decode(root_public_key)
            .map_err(|error| format!("root public key is not base64: {error}"))?
            .try_into()
            .map_err(|_| "root public key is not 32 bytes".to_owned())?;
        let root = VerifyingKey::from_bytes(&root).map_err(|error| error.to_string())?;
        let mut root_message = Vec::with_capacity(36);
        root_message.extend_from_slice(&expiration);
        root_message.extend_from_slice(&public);
        root.verify(&root_message, &Signature::from_bytes(&root_signature))
            .map_err(|error| format!("root signature: {error}"))?;

        let intermediate = VerifyingKey::from_bytes(&public).map_err(|error| error.to_string())?;
        let mut message = Vec::new();
        message.extend_from_slice(salt);
        message.extend_from_slice(parts.api_key.as_bytes());
        message.extend_from_slice(parts.nonce);
        message.extend_from_slice(parts.path.as_bytes());
        message.extend_from_slice(parts.post_params_hash.as_bytes());
        message.extend_from_slice(parts.headers_hash.as_bytes());
        message.extend_from_slice(parts.request_time.as_bytes());
        message.extend_from_slice(parts.etag.as_bytes());
        message.extend_from_slice(parts.body);
        intermediate
            .verify(&message, &Signature::from_bytes(&payload_signature))
            .map_err(|error| format!("payload signature: {error}"))
    }

    fn signature_bytes(signature: &str) -> Vec<u8> {
        STANDARD.decode(signature).unwrap()
    }

    fn expiration_days(signature: &str) -> u32 {
        let bytes = signature_bytes(signature);
        u32::from_le_bytes(bytes[32..36].try_into().unwrap())
    }

    fn intermediate_public(signature: &str) -> Vec<u8> {
        signature_bytes(signature)[..32].to_vec()
    }

    fn parts<'a>(body: &'a [u8]) -> SignatureParts<'a> {
        SignatureParts {
            api_key: "appl_test",
            nonce: b"1234567890ab",
            path: "/v1/subscribers/$RCAnonymousID%3Aabc",
            post_params_hash: "app_user_id:sha256:abc",
            headers_hash: "X-Is-Sandbox:sha256:def",
            request_time: "1796042096789",
            etag: "bc03094946db5488",
            body,
        }
    }

    // ---- The seed ---------------------------------------------------------------------------

    #[test]
    fn parses_a_seed_the_way_the_typescript_does() {
        assert_eq!(parse_seed(SEED).unwrap(), SEED_BYTES);
        // `parseSeed` trims, and `fromBase64` accepts URL-safe and unpadded spellings.
        assert_eq!(parse_seed(&format!("  {SEED}\n")).unwrap(), SEED_BYTES);
        let url_safe = STANDARD
            .encode(SEED_BYTES)
            .replace('+', "-")
            .replace('/', "_");
        assert_eq!(
            parse_seed(url_safe.trim_end_matches('=')).unwrap(),
            SEED_BYTES
        );
    }

    #[test]
    fn rejects_seeds_that_are_not_32_bytes_with_the_typescript_message() {
        let short = STANDARD.encode(&SEED_BYTES[..31]);
        let long = STANDARD.encode([SEED_BYTES.as_slice(), b"x"].concat());
        for seed in [short.as_str(), long.as_str(), "", "   ", "not base64!"] {
            let error = parse_seed(seed).unwrap_err();
            assert_eq!(error.to_string(), SeedError::MESSAGE);
            assert_eq!(error, SeedError);
        }
        assert!(SeedError::MESSAGE.contains("32-byte Ed25519 private key seed"));
        assert!(SeedError::MESSAGE.contains("signing-keygen.ts"));
    }

    // ---- The wire format --------------------------------------------------------------------

    /// The same seed in WebCrypto (`publicKeyFromSeed`, PKCS#8 `302e…0420` + seed) derives the same
    /// raw public key, so a key generated for the TypeScript keeps working here.
    #[test]
    fn the_root_public_key_matches_webcrypto() {
        let signer = Signer::new(SEED, clock()).unwrap();
        assert_eq!(
            signer.public_key(),
            "A6EHv/POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg="
        );
    }

    #[test]
    fn signature_layout_is_the_sdk_wire_format() {
        let signer = Signer::new(SEED, clock()).unwrap();
        let body = br#"{"status":"ok"}"#;
        let signature = signer.sign_message(&parts(body));
        let bytes = signature_bytes(&signature);
        assert_eq!(bytes.len(), SIGNATURE_SIZE);

        // The header's public key is the one that signed the payload: the independent verifier
        // parses it out of the 180 bytes and uses it, never the signer's own key.
        verify_signature(&signature, &signer.public_key(), &parts(body)).unwrap();

        let expected_days = (fixed_now().timestamp_millis().div_euclid(DAY_MS) as u32) + 30;
        assert_eq!(expiration_days(&signature), expected_days);
        assert_eq!(expected_days, 20_787 + 30);
        // The header is 100 bytes: public key, expiration, root signature.
        assert_eq!(bytes[100..116].len(), 16);
        assert_eq!(bytes[116..180].len(), 64);
    }

    #[test]
    fn every_signature_gets_a_fresh_salt_and_all_of_them_verify() {
        let signer = Signer::new(SEED, clock()).unwrap();
        let body = br#"{"status":"ok"}"#;
        let first = signer.sign_message(&parts(body));
        let second = signer.sign_message(&parts(body));
        assert_ne!(first, second, "the salt must be fresh per response");
        assert_eq!(
            intermediate_public(&first),
            intermediate_public(&second),
            "one intermediate key per process"
        );
        verify_signature(&first, &signer.public_key(), &parts(body)).unwrap();
        verify_signature(&second, &signer.public_key(), &parts(body)).unwrap();
    }

    #[test]
    fn the_intermediate_key_expires_thirty_days_out_and_rotates_within_seven() {
        let clock = Arc::new(Mutex::new(fixed_now()));
        let now = {
            let clock = Arc::clone(&clock);
            Arc::new(move || *clock.lock().unwrap()) as Clock
        };
        let signer = Signer::new(SEED, now).unwrap();
        let body = b"";
        let first = signer.sign_message(&parts(body));
        assert_eq!(
            expiration_days(&first),
            fixed_now().timestamp_millis().div_euclid(DAY_MS) as u32 + 30
        );

        // 22 days later 8 days remain: still the same key.
        *clock.lock().unwrap() = fixed_now() + chrono::Duration::days(22);
        let second = signer.sign_message(&parts(body));
        assert_eq!(intermediate_public(&second), intermediate_public(&first));

        // 24 days later 6 remain: less than the 7-day renewal window, so a new key is minted.
        *clock.lock().unwrap() = fixed_now() + chrono::Duration::days(24);
        let third = signer.sign_message(&parts(body));
        assert_ne!(intermediate_public(&third), intermediate_public(&first));
        assert_eq!(
            expiration_days(&third),
            (fixed_now() + chrono::Duration::days(24))
                .timestamp_millis()
                .div_euclid(DAY_MS) as u32
                + 30
        );
        verify_signature(&third, &signer.public_key(), &parts(body)).unwrap();
    }

    /// RevenueCat's own production signatures (from purchases-ios
    /// `Tests/UnitTests/Security/SigningTests.swift`, MIT): our message layout must reproduce the
    /// bytes they signed, with the intermediate key published in their header.
    #[test]
    fn the_message_layout_matches_revenuecats_production_signatures() {
        const ROOT: &str = "UC1upXWg5QVmyOSwozp755xLqquBKjjU+di6U8QhMlM=";
        const KEY: &str = "appl_fFVBVAoYujMZJnepIziGKVjnZBz";

        // Customer info with nonce and ETag.
        let customer_info = concat!(
            r#"{"request_date":"2023-06-30T22:58:52Z","request_date_ms":1688165932212,"subscriber":{"entitlements":{},"first_seen":"2023-06-30T22:04:54Z","last_seen":"2023-06-30T22:04:54Z","management_url":null,"non_subscriptions":{},"original_app_user_id":"login","original_application_version":null,"original_purchase_date":null,"other_purchases":{},"subscriptions":{}}}"#,
            "\n"
        );
        let customer_info_signature = "XX8Mh8DTcqPC5A48nncRU3hDkL/v3baxxqLIWnWJzg1tTAAA7ok0iXupT2bjju/BSHVmgxc0XiwTZXBmsGuWEXa9lsyoFi9HMF4aAIOs4Y+lYE2i4USJCP7ev07QZk7D2b6ZBU2RTz0mVMohVliMOU7TKpW6/g3g1TUCJaTVYGBI0TZU1LSvtbrnTV9WZLOFva5A0w/PaaEi5Kd7F3Pc3Ytd/JWU2W+GzCbr7fcEYaHCMz0A";
        let parts = SignatureParts {
            api_key: KEY,
            nonce: b"1234567890ab",
            path: "/v1/subscribers/login",
            post_params_hash: "",
            headers_hash: "",
            request_time: "1688165932214",
            etag: "bc03094946db5488",
            body: customer_info.as_bytes(),
        };
        let bytes = signature_bytes(customer_info_signature);
        let salt = &bytes[100..116];
        let root =
            VerifyingKey::from_bytes(&STANDARD.decode(ROOT).unwrap().try_into().unwrap()).unwrap();
        let public: [u8; 32] = bytes[..32].try_into().unwrap();
        let mut root_message = Vec::new();
        root_message.extend_from_slice(&bytes[32..36]);
        root_message.extend_from_slice(&public);
        root.verify(
            &root_message,
            &Signature::from_bytes(&bytes[36..100].try_into().unwrap()),
        )
        .unwrap();
        let intermediate = VerifyingKey::from_bytes(&public).unwrap();
        intermediate
            .verify(
                &signed_message(salt, &parts),
                &Signature::from_bytes(&bytes[116..180].try_into().unwrap()),
            )
            .unwrap();

        // POST identify with both X-Post-Params-Hash and X-Headers-Hash.
        let identify_body = concat!(
            r#"{"request_date":"2023-12-08T19:18:10Z","request_date_ms":1702063090636,"subscriber":{"entitlements":{},"first_seen":"2023-07-07T17:34:01Z","last_seen":"2023-07-07T17:34:01Z","management_url":null,"non_subscriptions":{},"original_app_user_id":"F72BF276-CD70-4C27-BCD2-FC1EFD988FA3","original_application_version":null,"original_purchase_date":null,"other_purchases":{},"subscriptions":{}}}"#,
            "\n"
        );
        let identify_signature = "x2qnlHOl5WuzGi4TbSUVHxzlKELRCfrRYG9XAiso7ucZTQAAYEZqbguA3X0YfCJqCKh2hnTLSdEr4R+t23xBlTxceWZu2TJjK3461UJKpUnrwXDv+tYo2K54IoS3/tsEr3VmB+i9GyA6+bZcCIQxv54gcEO0K/tx7ai2lgy2faTaWCfgm5K4KTVDA952V45fI6g5oalGXyiUVh4xUgNMECnyI5REy0xZK62ekFRsksayX30O";
        let parts = SignatureParts {
            api_key: KEY,
            nonce: b"1234567890ab",
            path: "/v1/subscribers/identify",
            post_params_hash: "app_user_id,new_app_user_id:sha256:6fa58b9e3bdb1ca187ac082d128c19f04da8711fe6b17873a48bc7ca37bbf95a",
            headers_hash: "X-Is-Sandbox:sha256:b5bea41b6c623f7c09f1bf24dcae58ebab3c0cdd90ad966bc43a45b44867e12b",
            request_time: "1702063090637",
            etag: "",
            body: identify_body.as_bytes(),
        };
        let bytes = signature_bytes(identify_signature);
        let salt = &bytes[100..116];
        let public: [u8; 32] = bytes[..32].try_into().unwrap();
        let intermediate = VerifyingKey::from_bytes(&public).unwrap();
        intermediate
            .verify(
                &signed_message(salt, &parts),
                &Signature::from_bytes(&bytes[116..180].try_into().unwrap()),
            )
            .unwrap();
        // And any changed hash field no longer verifies, so the positions are really covered.
        let tampered = SignatureParts {
            headers_hash: "",
            ..parts
        };
        assert!(
            intermediate
                .verify(
                    &signed_message(salt, &tampered),
                    &Signature::from_bytes(&bytes[116..180].try_into().unwrap()),
                )
                .is_err()
        );
    }

    // ---- The middleware ---------------------------------------------------------------------

    async fn ok() -> &'static str {
        "ok"
    }

    async fn boom() -> (StatusCode, &'static str) {
        (StatusCode::INTERNAL_SERVER_ERROR, "boom")
    }

    async fn etagged() -> Response {
        let mut response = "etagged".into_response();
        response
            .headers_mut()
            .insert("x-revenuecat-etag", HeaderValue::from_static("abc123"));
        response
    }

    async fn binary() -> Response {
        vec![0u8, 255, 1, 128, 7].into_response()
    }

    async fn no_content() -> StatusCode {
        StatusCode::NO_CONTENT
    }

    async fn not_modified() -> StatusCode {
        StatusCode::NOT_MODIFIED
    }

    fn signable_router(state: AppState) -> Router {
        Router::new()
            .route("/v1/ok", any(ok))
            .route("/v1/boom", any(boom))
            .route("/v1/etag", any(etagged))
            .route("/v1/binary", any(binary))
            .route("/v1/no-content", any(no_content))
            .route("/v1/not-modified", any(not_modified))
            .route("/v1/subscribers/{id}", any(ok))
            .route("/healthz", get(ok))
            .route_layer(axum::middleware::from_fn_with_state(
                state,
                response_signing,
            ))
    }

    async fn call(
        router: Router,
        method: Method,
        path: &str,
        authorization: Option<&str>,
        nonce: Option<&str>,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(value) = authorization {
            request = request.header(header::AUTHORIZATION, value);
        }
        if let Some(value) = nonce {
            request = request.header("x-nonce", value);
        }
        let response = router
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, headers, body.to_vec())
    }

    fn signature_of(headers: &HeaderMap) -> String {
        headers
            .get(SIGNATURE_HEADER)
            .expect("the response must be signed")
            .to_str()
            .unwrap()
            .to_owned()
    }

    #[tokio::test]
    async fn signs_a_200_and_sets_the_request_time() {
        let state = state_with_seed();
        let root = state.signer().unwrap().public_key();
        let (status, headers, body) = call(
            signable_router(state),
            Method::GET,
            "/v1/ok",
            Some("Bearer appl_test"),
            Some(NONCE),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, b"ok");
        assert_eq!(
            headers.get(REQUEST_TIME_HEADER).unwrap(),
            fixed_now().timestamp_millis().to_string().as_str()
        );
        let request_time = headers
            .get(REQUEST_TIME_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let parts = SignatureParts {
            api_key: "appl_test",
            nonce: b"1234567890ab",
            path: "/v1/ok",
            post_params_hash: "",
            headers_hash: "",
            request_time: &request_time,
            etag: "",
            body: &body,
        };
        verify_signature(&signature_of(&headers), &root, &parts).unwrap();
    }

    #[tokio::test]
    async fn signs_an_absent_nonce_as_an_empty_one_like_the_typescript() {
        let state = state_with_seed();
        let root = state.signer().unwrap().public_key();
        let (status, headers, body) = call(
            signable_router(state),
            Method::GET,
            "/v1/ok",
            Some("Bearer appl_key"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let request_time = headers
            .get(REQUEST_TIME_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let parts = SignatureParts {
            api_key: "appl_key",
            nonce: b"",
            path: "/v1/ok",
            post_params_hash: "",
            headers_hash: "",
            request_time: &request_time,
            etag: "",
            body: &body,
        };
        verify_signature(&signature_of(&headers), &root, &parts).unwrap();
    }

    #[tokio::test]
    async fn does_not_sign_errors_options_head_or_a_nonce_that_does_not_decode() {
        let state = state_with_seed();
        for (method, path, nonce, expected) in [
            (
                Method::GET,
                "/v1/boom",
                Some(NONCE),
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
            (Method::GET, "/v1/nope", Some(NONCE), StatusCode::NOT_FOUND),
            (Method::OPTIONS, "/v1/ok", Some(NONCE), StatusCode::OK),
            (Method::HEAD, "/v1/ok", Some(NONCE), StatusCode::OK),
            (Method::GET, "/v1/ok", Some("not base64!"), StatusCode::OK),
            (Method::GET, "/v1/ok", Some("abcde"), StatusCode::OK),
            // Not an SDK path: the middleware never touches it.
            (Method::GET, "/healthz", Some(NONCE), StatusCode::OK),
        ] {
            let (status, headers, _) = call(
                signable_router(state.clone()),
                method.clone(),
                path,
                None,
                nonce,
            )
            .await;
            assert_eq!(status, expected, "{method} {path}");
            assert!(
                headers.get(SIGNATURE_HEADER).is_none(),
                "{method} {path} must not be signed"
            );
        }
    }

    #[tokio::test]
    async fn keeps_an_existing_etag_in_the_signed_message() {
        let state = state_with_seed();
        let root = state.signer().unwrap().public_key();
        let (status, headers, body) = call(
            signable_router(state),
            Method::GET,
            "/v1/etag",
            Some("Bearer appl_key"),
            Some(NONCE),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("x-revenuecat-etag").unwrap(), "abc123");
        let request_time = headers
            .get(REQUEST_TIME_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let parts = SignatureParts {
            api_key: "appl_key",
            nonce: b"1234567890ab",
            path: "/v1/etag",
            post_params_hash: "",
            headers_hash: "",
            request_time: &request_time,
            etag: "abc123",
            body: &body,
        };
        verify_signature(&signature_of(&headers), &root, &parts).unwrap();
        // Without the ETag the same bytes do not verify, so it really is covered.
        let without_etag = SignatureParts { etag: "", ..parts };
        assert!(verify_signature(&signature_of(&headers), &root, &without_etag).is_err());
    }

    #[tokio::test]
    async fn preserves_the_body_byte_for_byte_and_signs_the_raw_path() {
        let state = state_with_seed();
        let root = state.signer().unwrap().public_key();
        let (status, headers, body) = call(
            signable_router(state.clone()),
            Method::GET,
            "/v1/binary",
            Some("Bearer appl_key"),
            Some(NONCE),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, vec![0u8, 255, 1, 128, 7]);
        let request_time = headers
            .get(REQUEST_TIME_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let parts = SignatureParts {
            api_key: "appl_key",
            nonce: b"1234567890ab",
            path: "/v1/binary",
            post_params_hash: "",
            headers_hash: "",
            request_time: &request_time,
            etag: "",
            body: &body,
        };
        verify_signature(&signature_of(&headers), &root, &parts).unwrap();

        // The percent-encoded path is what gets signed, not the decoded route parameter.
        let (_, headers, body) = call(
            signable_router(state.clone()),
            Method::GET,
            "/v1/subscribers/%24RCAnonymousID%3Aabc",
            Some("Bearer appl_key"),
            Some(NONCE),
        )
        .await;
        let request_time = headers
            .get(REQUEST_TIME_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let parts = SignatureParts {
            api_key: "appl_key",
            nonce: b"1234567890ab",
            path: "/v1/subscribers/%24RCAnonymousID%3Aabc",
            post_params_hash: "",
            headers_hash: "",
            request_time: &request_time,
            etag: "",
            body: &body,
        };
        verify_signature(&signature_of(&headers), &root, &parts).unwrap();
    }

    #[tokio::test]
    async fn signs_204_and_304_with_an_empty_body_and_returns_no_body() {
        let state = state_with_seed();
        let root = state.signer().unwrap().public_key();
        for (path, expected) in [
            ("/v1/no-content", StatusCode::NO_CONTENT),
            ("/v1/not-modified", StatusCode::NOT_MODIFIED),
        ] {
            let (status, headers, body) = call(
                signable_router(state.clone()),
                Method::GET,
                path,
                None,
                Some(NONCE),
            )
            .await;
            assert_eq!(status, expected, "{path}");
            assert!(body.is_empty(), "{path} must not carry a body");
            let request_time = headers
                .get(REQUEST_TIME_HEADER)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            let parts = SignatureParts {
                api_key: "",
                nonce: b"1234567890ab",
                path,
                post_params_hash: "",
                headers_hash: "",
                request_time: &request_time,
                etag: "",
                body: &[],
            };
            verify_signature(&signature_of(&headers), &root, &parts).unwrap();
        }
    }

    // ---- Through the real router ------------------------------------------------------------

    #[tokio::test]
    async fn health_through_the_real_router_is_verifiable() {
        let state = state_with_seed();
        let root = state.signer().unwrap().public_key();
        let response = crate::router_with_state(state)
            .oneshot(
                Request::builder()
                    .uri("/v1/health")
                    .header(header::AUTHORIZATION, "Bearer appl_test")
                    .header("x-nonce", NONCE)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(body.as_ref(), br#"{"status":"ok"}"#);
        let request_time = headers
            .get(REQUEST_TIME_HEADER)
            .expect("health sets the request time")
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(request_time, fixed_now().timestamp_millis().to_string());
        let parts = SignatureParts {
            api_key: "appl_test",
            nonce: b"1234567890ab",
            path: "/v1/health",
            post_params_hash: "",
            headers_hash: "",
            request_time: &request_time,
            etag: "",
            body: &body,
        };
        verify_signature(&signature_of(&headers), &root, &parts).unwrap();
    }

    #[tokio::test]
    async fn without_a_key_nothing_is_signed_and_the_well_known_is_the_typed_404() {
        let state = AppState::new(None, fixed_now);
        let response = crate::router_with_state(state.clone())
            .oneshot(
                Request::builder()
                    .uri("/v1/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().get(SIGNATURE_HEADER).is_none());

        let response = crate::router_with_state(state)
            .oneshot(
                Request::builder()
                    .uri(SIGNING_KEY_PATH)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            json!({
                "code": 7259,
                "message": "Response signing is not configured on this server. Set FULLREVENUE_SIGNING_KEY.",
            })
        );
    }

    #[tokio::test]
    async fn the_well_known_publishes_the_root_public_key() {
        let state = state_with_seed();
        let root = state.signer().unwrap().public_key();
        let response = crate::router_with_state(state)
            .oneshot(
                Request::builder()
                    .uri(SIGNING_KEY_PATH)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["algorithm"], "Ed25519");
        assert_eq!(value["public_key"], root);
        assert_eq!(value["encoding"], "base64");
        assert_eq!(value["header"], SIGNATURE_HEADER);
        assert_eq!(
            value["docs"],
            "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs.md"
        );
    }

    #[test]
    fn resolves_the_key_from_the_environment_like_the_typescript() {
        let env = |name: &str| (name == SIGNING_KEY_ENV).then(|| format!(" {SEED} "));
        assert!(resolve_signer(&env, clock()).unwrap().is_some());
        let empty = |_: &str| Some(String::new());
        assert!(resolve_signer(&empty, clock()).unwrap().is_none());
        let missing = |_: &str| None;
        assert!(resolve_signer(&missing, clock()).unwrap().is_none());
        let invalid = |_: &str| Some("not a key".to_owned());
        assert_eq!(resolve_signer(&invalid, clock()).unwrap_err(), SeedError);
    }
}
