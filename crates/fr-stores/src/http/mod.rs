//! Real HTTP adapters for the store APIs, and the credential tokens they need.
//!
//! The clients in [`crate::apple::api`], [`crate::google::api`] and [`crate::stripe::api`] shape
//! every request (URL, headers, body) and leave the network to a transport trait. This module is
//! the other side of those seams:
//!
//! - [`AppleHttp`], [`PlayHttp`], [`StripeHttp`] and [`PaddleHttp`] implement
//!   [`crate::apple::api::AppleTransport`], [`crate::google::api::PlayTransport`],
//!   [`crate::stripe::api::StripeTransport`] and [`crate::paddle::api::PaddleTransport`]. Natively
//!   they use `reqwest` with rustls, a 15-second whole-request timeout and redirects disabled.
//!   On wasm32 (with the default `wasm` feature) they use `worker::Fetch` with the same semantics.
//!   The `Retry-After` header of an Apple 429 is preserved; Stripe's idempotency, account and
//!   version headers and Apple's/Google's bodies are sent exactly as the request builders shaped
//!   them.
//! - [`GoogleServiceAccount`] turns a Play service-account JSON key into the RS256 assertion Google
//!   accepts, exchanges it at the OAuth token endpoint and caches the access token until shortly
//!   before it expires. [`GoogleServiceAccount::play_access`] gives the
//!   [`PlayAuth`](crate::google::api::PlayAuth) the Play client takes, so the token source plugs
//!   straight into the transport.
//! - [`AppleTokenSource`] mints and caches the App Store Connect ES256 JWT. The cache is also what
//!   [`crate::apple::api::AppStoreServerApi::with_token_cache`] installs in the Server API client.
//!
//! Secrets never appear in an error: the adapters never format the `Authorization` header, the
//! `Stripe-Account` value or a body, and both [`crate::stripe::api::StripeRequest`] and the service
//! account type redact their keys. A service account's `token_uri` is ignored: the assertion is
//! always exchanged at [`OAUTH_TOKEN_URL`](crate::google::api::OAUTH_TOKEN_URL), so a key file
//! cannot point the server's own network at another host.
//!
//! Two deployment concerns deliberately stay outside this module: the outbound SSRF guard the
//! TypeScript applies to arbitrary URLs (`services/outbound.ts`) and sealed credentials
//! (`apps.secrets`, `services/store-secrets.ts`). Requests here are built from the stores' fixed
//! hosts; opening a sealed value is the database layer's job.

#[cfg(any(not(target_arch = "wasm32"), feature = "wasm"))]
use std::fmt;
use std::time::Duration;

pub mod apple;
mod cache;
mod oauth;

#[cfg(any(not(target_arch = "wasm32"), feature = "wasm"))]
mod adapters;
#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(all(target_arch = "wasm32", feature = "wasm"))]
mod worker;

#[cfg(any(not(target_arch = "wasm32"), feature = "wasm"))]
pub use adapters::{AppleHttp, PaddleHttp, PlayHttp, StripeHttp, TokenHttp};
pub use apple::{AppleTokenCache, AppleTokenSource};
pub use oauth::{
    BIGQUERY_SCOPE, GCS_SCOPE, GRANT_TYPE_JWT_BEARER, GoogleServiceAccount, GoogleTokenError,
    PlayAccess, TOKEN_LIFETIME_SECONDS, TOKEN_REFRESH_MARGIN_SECONDS, TokenRequest, TokenResponse,
    TokenTransport, service_account_from_json, token_assertion, token_assertion_for, token_request,
};

/// The whole-request timeout every adapter applies, as the TypeScript clients apply it (15 s).
pub const REQUEST_TIMEOUT_SECONDS: u64 = 15;
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(REQUEST_TIMEOUT_SECONDS);

/// The `User-Agent` every request carries.
pub const USER_AGENT: &str = concat!("fullrevenue-stores/", env!("CARGO_PKG_VERSION"));

#[cfg(any(not(target_arch = "wasm32"), feature = "wasm"))]
/// The largest response body an adapter reads. Stores answer JSON and the history pages are the
/// biggest; a larger answer means a wrong endpoint or a hostile one, and reading it would only
/// waste Worker memory.
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Why an adapter could not be built (a broken TLS backend, an unsupported platform).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("could not build the HTTP client: {0}")]
pub struct HttpError(pub String);

/// One fully shaped outbound call, as the store clients build it.
#[cfg(any(not(target_arch = "wasm32"), feature = "wasm"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HttpCall {
    /// `GET`, `POST`, `PUT`, `PATCH` or `DELETE`.
    pub method: &'static str,
    pub url: String,
    /// Header names are lower-case, values are already encoded (a bearer token, a form body's
    /// content type, Stripe's account and idempotency headers).
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// The answer an adapter reads: the status, the whole body as text, and Apple's `Retry-After`.
#[cfg(any(not(target_arch = "wasm32"), feature = "wasm"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HttpAnswer {
    pub status: u16,
    pub body: String,
    pub retry_after: Option<String>,
}

#[cfg(any(not(target_arch = "wasm32"), feature = "wasm"))]
impl fmt::Display for HttpCall {
    /// Never prints header values: they carry bearer tokens and Stripe keys.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} {}", self.method, self.url)
    }
}
