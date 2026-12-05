//! The App Store Connect JWT cache for the App Store Server API.
//!
//! [`crate::apple::api::app_store_jwt`] already signs the ES256 token Apple accepts; signing it
//! once per call is wasteful when one request reads several pages, and App Store Connect rate-limits
//! token minting. [`AppleTokenSource`] signs on a miss and keeps the compact JWT for nineteen
//! minutes (the token lives twenty; the last minute is never used). The cache is keyed by the key
//! id, issuer, bundle id and a digest of the `.p8`, so rotating a key under the same key id never
//! serves an old token.
//!
//! A native server shares the cache behind a `Mutex`; a Worker uses a `RefCell`. Nothing holds the
//! lock across a signature.

use base64::Engine as _;
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

use crate::apple::api::{
    AppleApiError, AppleCredentials, Es256Signer, P256Signer, TOKEN_LIFETIME_SECONDS, app_store_jwt,
};
use crate::http::cache::ExpiringCache;

/// The token is not served during its last minute.
pub const APPLE_TOKEN_REFRESH_MARGIN_SECONDS: i64 = 60;

/// The compact App Store Connect JWTs, keyed by the credentials that signed them.
///
/// Clone it to share the cache; [`crate::apple::api::AppStoreServerApi::with_token_cache`] keeps
/// one inside the client.
#[derive(Clone, Default)]
pub struct AppleTokenCache {
    cache: ExpiringCache<String>,
}

impl AppleTokenCache {
    pub fn new() -> Self {
        Self {
            cache: ExpiringCache::new(),
        }
    }

    /// The cached JWT for `credentials`, when it is still usable at `now`.
    pub fn get(&self, credentials: &AppleCredentials, now: DateTime<Utc>) -> Option<String> {
        self.cache.get(&fingerprint(credentials), now.timestamp())
    }

    /// Keeps `token` until one minute before its twenty-minute lifetime ends.
    pub fn insert(
        &self,
        credentials: &AppleCredentials,
        token: impl Into<String>,
        now: DateTime<Utc>,
    ) {
        let expires_at =
            now.timestamp() + TOKEN_LIFETIME_SECONDS - APPLE_TOKEN_REFRESH_MARGIN_SECONDS;
        self.cache
            .insert(fingerprint(credentials), token.into(), expires_at);
    }

    /// Drops a token Apple answered 401 with.
    pub fn remove(&self, credentials: &AppleCredentials) {
        self.cache.remove(&fingerprint(credentials));
    }
}

/// The ES256 signer plus its token cache: what an adapter uses to get a Server API JWT.
pub struct AppleTokenSource<S = P256Signer> {
    signer: S,
    cache: AppleTokenCache,
}

impl<S> AppleTokenSource<S> {
    pub fn new(signer: S) -> Self {
        Self {
            signer,
            cache: AppleTokenCache::new(),
        }
    }

    pub fn cache(&self) -> &AppleTokenCache {
        &self.cache
    }
}

impl<S: Es256Signer> AppleTokenSource<S> {
    /// A cached JWT, or a freshly signed one.
    pub fn token(
        &self,
        credentials: &AppleCredentials,
        now: DateTime<Utc>,
    ) -> Result<String, AppleApiError> {
        if let Some(token) = self.cache.get(credentials, now) {
            return Ok(token);
        }
        let token = app_store_jwt(credentials, now, &self.signer)?;
        self.cache.insert(credentials, token.clone(), now);
        Ok(token)
    }

    /// Forgets the cached JWT after Apple rejected it.
    pub fn invalidate(&self, credentials: &AppleCredentials) {
        self.cache.remove(credentials);
    }
}

fn fingerprint(credentials: &AppleCredentials) -> String {
    let mut hasher = Sha256::new();
    hasher.update(credentials.key_id.as_bytes());
    hasher.update([0]);
    hasher.update(credentials.issuer_id.as_bytes());
    hasher.update([0]);
    hasher.update(credentials.bundle_id.as_bytes());
    hasher.update([0]);
    hasher.update(credentials.private_key.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hasher.finalize())
}
