//! Google service-account OAuth for the Play Developer API.
//!
//! Google's server-to-server flow is one RS256 assertion exchanged for an access token:
//!
//! 1. the service-account JSON key names `client_email` and a PKCS#8 RSA `private_key`;
//! 2. the assertion is a compact JWT with `iss` = `client_email`, `scope` =
//!    [`ANDROID_PUBLISHER_SCOPE`], `aud` = [`OAUTH_TOKEN_URL`], `iat` and `exp` (one hour);
//! 3. `POST https://oauth2.googleapis.com/token` with
//!    `grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer&assertion=…` answers
//!    `{ "access_token": …, "expires_in": 3599, "token_type": "Bearer" }`;
//! 4. the token is reused until a minute before `expires_in` runs out, then minted again.
//!
//! The key file's `token_uri` is deliberately ignored: the assertion is only ever sent to
//! [`OAUTH_TOKEN_URL`], so a key file cannot direct the server's network at another host.
//!
//! [`GoogleServiceAccount`] owns the cache. Native builds share it behind a `Mutex`; a Worker uses
//! a `RefCell` because it is single-threaded. Neither holds a lock across an `await`: concurrent
//! calls may exchange two assertions, and the last token written wins.

use std::future::Future;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::signature::{SignatureEncoding, Signer as _};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::google::api::{
    ANDROID_PUBLISHER_SCOPE, GoogleApiError, OAUTH_TOKEN_URL, PlayAuth, ServiceAccount,
    encode_uri_component, parse_service_account,
};
use crate::http::cache::ExpiringCache;

/// The BigQuery integration's scope (`BIGQUERY_SCOPE` in `packages/core/src/integrations/bigquery.ts`).
pub const BIGQUERY_SCOPE: &str = "https://www.googleapis.com/auth/bigquery";
/// Cloud Storage read/write, the scope the export runner mints for a service-account destination
/// (`GCS_SCOPE` in `apps/server/src/services/exports/storage.ts`).
pub const GCS_SCOPE: &str = "https://www.googleapis.com/auth/devstorage.read_write";
/// How long one assertion is valid. Google rejects anything above an hour.
pub const TOKEN_LIFETIME_SECONDS: i64 = 3600;
/// A token is refreshed this long before Google says it expires, so a request never starts with a
/// token that dies in flight.
pub const TOKEN_REFRESH_MARGIN_SECONDS: i64 = 60;
/// The `grant_type` of a service-account assertion exchange.
pub const GRANT_TYPE_JWT_BEARER: &str = "urn:ietf:params:oauth:grant-type:jwt-bearer";
/// The JSON key is a key-value body; this is what every token request sends.
const TOKEN_CONTENT_TYPE: &str = "application/x-www-form-urlencoded";

// ---- Errors ------------------------------------------------------------------------------------

/// Why Google did not issue a Play access token.
///
/// The variant decides the Play error the caller answers: a credentials problem is final until the
/// key is fixed (503 `7101` for the SDK), a transient one is worth retrying (also 503 `7101`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GoogleTokenError {
    /// The service-account JSON, its `private_key` or the assertion is unusable, or Google rejected
    /// it (`invalid_grant`, `invalid_client`, an unauthorised scope).
    #[error("{message}")]
    Credentials {
        status: u16,
        error: Option<String>,
        message: String,
    },
    /// Google is unreachable or rate limiting, or answered something unreadable: retry later.
    #[error("{message}")]
    Transient { status: u16, message: String },
}

impl GoogleTokenError {
    pub fn credentials(status: u16, error: Option<String>, message: impl Into<String>) -> Self {
        Self::Credentials {
            status,
            error,
            message: message.into(),
        }
    }

    pub fn transient(status: u16, message: impl Into<String>) -> Self {
        Self::Transient {
            status,
            message: message.into(),
        }
    }

    /// The HTTP status Google answered, or `0` when the exchange never completed.
    pub fn status(&self) -> u16 {
        match self {
            Self::Credentials { status, .. } | Self::Transient { status, .. } => *status,
        }
    }

    /// Google's `error` code (`invalid_grant`, …), when it named one.
    pub fn error_code(&self) -> Option<&str> {
        match self {
            Self::Credentials { error, .. } => error.as_deref(),
            Self::Transient { .. } => None,
        }
    }

    /// True when retrying the same call could succeed.
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Transient { .. })
    }

    /// The Play client's error (and through it, the SDK answer).
    pub fn to_api_error(&self) -> GoogleApiError {
        let mut error = if self.is_transient() {
            GoogleApiError::transient(self.to_string())
        } else {
            GoogleApiError::credentials(self.to_string())
        };
        error.status = self.status();
        error.reason = self.error_code().map(str::to_owned);
        error
    }
}

// ---- Assertion ---------------------------------------------------------------------------------

#[derive(Serialize)]
struct AssertionHeader<'a> {
    alg: &'static str,
    typ: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    kid: Option<&'a str>,
}

#[derive(Serialize)]
struct AssertionClaims<'a> {
    iss: &'a str,
    scope: &'a str,
    aud: &'static str,
    iat: i64,
    exp: i64,
}

/// The compact RS256 assertion Google exchanges for an access token.
///
/// `now` is a parameter so tests and replays are deterministic; the caller passes `Utc::now()` in
/// production. The assertion is valid for [`TOKEN_LIFETIME_SECONDS`] from `now`.
pub fn token_assertion(
    account: &ServiceAccount,
    now: DateTime<Utc>,
) -> Result<String, GoogleTokenError> {
    token_assertion_for(account, ANDROID_PUBLISHER_SCOPE, now)
}

/// The same assertion with an explicit scope: the BigQuery integration needs
/// [`BIGQUERY_SCOPE`], not the Play one, and a token is only valid for the scope it was minted.
pub fn token_assertion_for(
    account: &ServiceAccount,
    scope: &str,
    now: DateTime<Utc>,
) -> Result<String, GoogleTokenError> {
    if account.client_email.trim().is_empty() {
        return Err(GoogleTokenError::credentials(
            0,
            None,
            "the service account has no client_email.",
        ));
    }
    let issued_at = now.timestamp();
    let header = AssertionHeader {
        alg: "RS256",
        typ: "JWT",
        kid: account
            .private_key_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty()),
    };
    let claims = AssertionClaims {
        iss: &account.client_email,
        scope,
        aud: OAUTH_TOKEN_URL,
        iat: issued_at,
        exp: issued_at + TOKEN_LIFETIME_SECONDS,
    };
    let header = serde_json::to_vec(&header).map_err(|_| unreadable_key())?;
    let claims = serde_json::to_vec(&claims).map_err(|_| unreadable_key())?;
    let signing_input = format!("{}.{}", base64url(&header), base64url(&claims));
    let signature = sign_rs256(&account.private_key, signing_input.as_bytes())?;
    Ok(format!("{signing_input}.{}", base64url(&signature)))
}

/// Reads a service-account JSON key (the file's text) into its fields.
pub fn service_account_from_json(raw: &str) -> Result<ServiceAccount, GoogleTokenError> {
    let value: Value = serde_json::from_str(raw).map_err(|_| {
        GoogleTokenError::credentials(0, None, "the service account file is not valid JSON.")
    })?;
    parse_service_account(&value)
        .map_err(|error| GoogleTokenError::credentials(error.status, None, error.message))
}

fn unreadable_key() -> GoogleTokenError {
    GoogleTokenError::credentials(
        0,
        None,
        "the service account private_key is not a valid RSA PEM key.",
    )
}

fn sign_rs256(private_key: &str, message: &[u8]) -> Result<Vec<u8>, GoogleTokenError> {
    // A key stored sealed in a JSON column often carries literal `\n`; both forms are accepted.
    let pem = private_key.replace("\\n", "\n");
    let key = rsa::RsaPrivateKey::from_pkcs8_pem(&pem)
        .or_else(|_| rsa::RsaPrivateKey::from_pkcs1_pem(&pem))
        .map_err(|_| unreadable_key())?;
    let signing = SigningKey::<Sha256>::new(key);
    Ok(signing.sign(message).to_vec())
}

fn base64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

// ---- Token endpoint ----------------------------------------------------------------------------

/// The HTTP seam of the token exchange. The native and `worker::Fetch` adapters implement it; tests
/// use a fake, so the assertion and the cache are proved without a network.
pub trait TokenTransport {
    fn send(&self, request: TokenRequest) -> impl Future<Output = Result<TokenResponse, String>>;
}

/// One token exchange: the form body and the endpoint it goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenRequest {
    pub url: String,
    pub body: String,
}

impl TokenRequest {
    /// What a deployment sends.
    pub fn content_type(&self) -> &'static str {
        TOKEN_CONTENT_TYPE
    }
}

/// Google's answer, body as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenResponse {
    pub status: u16,
    pub body: String,
}

impl TokenResponse {
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self {
            status,
            body: body.into(),
        }
    }
}

/// The exchange request for one assertion. The endpoint is always [`OAUTH_TOKEN_URL`].
pub fn token_request(assertion: &str) -> TokenRequest {
    TokenRequest {
        url: OAUTH_TOKEN_URL.to_owned(),
        body: format!(
            "grant_type={}&assertion={}",
            encode_uri_component(GRANT_TYPE_JWT_BEARER),
            encode_uri_component(assertion)
        ),
    }
}

// ---- Token source ------------------------------------------------------------------------------

/// A service account and its access-token cache, over an injected token transport.
pub struct GoogleServiceAccount<T> {
    transport: T,
    cache: ExpiringCache<String>,
}

impl<T> GoogleServiceAccount<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            cache: ExpiringCache::new(),
        }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// The cached token for `account`, when one is still fresh at `now`.
    pub fn cached_token(&self, account: &ServiceAccount, now: DateTime<Utc>) -> Option<String> {
        self.cache.get(
            &cache_key(account, ANDROID_PUBLISHER_SCOPE),
            now.timestamp(),
        )
    }

    /// Drops the cached token, for example after Google answered 401 with it.
    pub fn invalidate(&self, account: &ServiceAccount) {
        self.cache
            .remove(&cache_key(account, ANDROID_PUBLISHER_SCOPE));
    }
}

impl<T: TokenTransport> GoogleServiceAccount<T> {
    /// A Play access token: from the cache, or a fresh assertion exchanged at Google's endpoint.
    pub async fn access_token(
        &self,
        account: &ServiceAccount,
        now: DateTime<Utc>,
    ) -> Result<String, GoogleTokenError> {
        self.access_token_for(account, ANDROID_PUBLISHER_SCOPE, now)
            .await
    }

    /// An access token for an arbitrary Google scope (`https://www.googleapis.com/auth/bigquery`
    /// for the BigQuery integration). Tokens are cached per (account, scope): a Play token cannot
    /// be used for BigQuery.
    pub async fn access_token_for(
        &self,
        account: &ServiceAccount,
        scope: &str,
        now: DateTime<Utc>,
    ) -> Result<String, GoogleTokenError> {
        let key = cache_key(account, scope);
        if let Some(token) = self.cache.get(&key, now.timestamp()) {
            return Ok(token);
        }
        let (token, cache_until) = self.fresh_token_for(account, scope, now).await?;
        if cache_until > now.timestamp() {
            self.cache.insert(key, token.clone(), cache_until);
        }
        Ok(token)
    }

    /// A new token for `scope`, never from this source's cache, with the time (Unix seconds) until
    /// which a caller may keep it: Google's `expires_in` less the refresh margin. For callers that
    /// keep their own cache across sources (the data export's Google Cloud Storage uploads).
    pub async fn fresh_token_for(
        &self,
        account: &ServiceAccount,
        scope: &str,
        now: DateTime<Utc>,
    ) -> Result<(String, i64), GoogleTokenError> {
        let assertion = token_assertion_for(account, scope, now)?;
        let response = self
            .transport
            .send(token_request(&assertion))
            .await
            .map_err(|reason| {
                GoogleTokenError::transient(
                    0,
                    format!("Google's OAuth token endpoint could not be reached ({reason})."),
                )
            })?;
        let (token, expires_in) = read_token_response(response)?;
        let cache_until = now.timestamp() + expires_in.max(0) - TOKEN_REFRESH_MARGIN_SECONDS;
        Ok((token, cache_until))
    }

    /// The package and token a Play call carries. Pair it with [`PlayAccess::auth`] and the client
    /// in [`crate::google::api`]:
    ///
    /// ```rust,ignore
    /// let access = oauth.play_access(&account, "com.example.app", now).await?;
    /// api.get_subscription_v2(access.auth(), purchase_token).await
    /// ```
    pub async fn play_access(
        &self,
        account: &ServiceAccount,
        package_name: &str,
        now: DateTime<Utc>,
    ) -> Result<PlayAccess, GoogleTokenError> {
        Ok(PlayAccess {
            package_name: package_name.to_owned(),
            access_token: self.access_token(account, now).await?,
        })
    }
}

/// The package and OAuth token of one authenticated Play call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayAccess {
    pub package_name: String,
    pub access_token: String,
}

impl PlayAccess {
    /// The borrowed pair the Play request builders take.
    pub fn auth(&self) -> PlayAuth<'_> {
        PlayAuth {
            package_name: &self.package_name,
            access_token: &self.access_token,
        }
    }
}

fn read_token_response(response: TokenResponse) -> Result<(String, i64), GoogleTokenError> {
    let value: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    if (200..300).contains(&response.status) {
        let token = value
            .get("access_token")
            .and_then(Value::as_str)
            .filter(|token| !token.trim().is_empty())
            .ok_or_else(|| {
                GoogleTokenError::transient(
                    response.status,
                    "Google's OAuth token endpoint answered without an access_token. Try again later.",
                )
            })?;
        let expires_in = expires_in_of(&value).unwrap_or(TOKEN_LIFETIME_SECONDS);
        return Ok((token.to_owned(), expires_in));
    }
    let error = value
        .get("error")
        .and_then(Value::as_str)
        .filter(|error| !error.is_empty())
        .map(str::to_owned);
    let description = value
        .get("error_description")
        .and_then(Value::as_str)
        .filter(|description| !description.is_empty());
    let message = match (error.as_deref(), description) {
        (Some(error), Some(description)) => format!(
            "Google rejected the service account assertion ({error}: {description}; HTTP {}).",
            response.status
        ),
        (Some(error), None) => format!(
            "Google rejected the service account assertion ({error}; HTTP {}).",
            response.status
        ),
        (None, _) => format!(
            "Google's OAuth token endpoint answered HTTP {}.",
            response.status
        ),
    };
    if response.status == 429 || response.status >= 500 {
        Err(GoogleTokenError::transient(response.status, message))
    } else {
        Err(GoogleTokenError::credentials(
            response.status,
            error,
            message,
        ))
    }
}

/// `expires_in` is a number in Google's answer; a string is accepted too.
fn expires_in_of(value: &Value) -> Option<i64> {
    match value.get("expires_in")? {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|seconds| seconds as i64)),
        Value::String(text) => text.trim().parse::<i64>().ok().or_else(|| {
            text.trim()
                .parse::<f64>()
                .ok()
                .map(|seconds| seconds as i64)
        }),
        _ => None,
    }
}

/// One cache entry per service account. The email alone is not enough: a rotated key can reuse it,
/// so the key material is hashed into the key.
fn cache_key(account: &ServiceAccount, scope: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(scope.as_bytes());
    hasher.update([0]);
    hasher.update(account.client_email.as_bytes());
    hasher.update([0]);
    hasher.update(
        account
            .private_key_id
            .as_deref()
            .unwrap_or_default()
            .as_bytes(),
    );
    hasher.update([0]);
    hasher.update(account.private_key.as_bytes());
    format!("{}:{}", account.client_email, base64url(&hasher.finalize()))
}
