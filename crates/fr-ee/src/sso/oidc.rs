//! OpenID Connect relying party (`ee/server/sso/oidc.ts`).
//!
//! Discovery, the authorization code flow with PKCE (S256), state and nonce, the token exchange and
//! `id_token` verification. Spec: `prd/enterprise/PRD.md` §5.
//!
//! Everything the network provides arrives through [`HttpTransport`], and the clock and random
//! bytes are parameters, so a fake identity provider can drive every branch in tests. This module
//! never stores the state row itself: [`start`] returns the values the adapter writes, and
//! [`callback_request`] decides what a callback means once the adapter has consumed the row.

use crate::sso::http::{HttpRequest, HttpTransport};
use crate::sso::outbound::outbound_url_problem;
use crate::sso::{FailCode, SsoIdentity, is_email};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD};
use ed25519_dalek::Verifier as _;
use rsa::BigUint;
use rsa::RsaPublicKey;
use rsa::pkcs1v15::{Signature as RsaSignature, VerifyingKey as RsaVerifyingKey};
use rsa::pss::{Signature as PssSignature, VerifyingKey as PssVerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256, Sha384, Sha512};
use std::collections::HashMap;
use std::fmt::Write as _;
use url::Url;

/// How long a sign-in may sit at the identity provider before its state is refused.
pub const STATE_TTL_MS: i64 = 10 * 60_000;
/// How long a discovery document or a JWKS is reused.
pub const CACHE_MS: i64 = 10 * 60_000;
/// Scopes asked for when a connection lists none; `openid` is always present.
pub const DEFAULT_SCOPES: [&str; 3] = ["openid", "email", "profile"];
/// A provider may rotate its signing keys; clock skew is tolerated the same way `jose` does.
pub const CLOCK_TOLERANCE_SECS: i64 = 60;
/// The algorithms the TypeScript asks `jose` to accept.
pub const ALLOWED_ALGORITHMS: [&str; 10] = [
    "RS256", "RS384", "RS512", "PS256", "PS384", "PS512", "ES256", "ES384", "ES512", "EdDSA",
];

const MAX_CACHE_ENTRIES: usize = 500;
const MAX_STATE_LENGTH: usize = 200;

/// An error whose message is safe for the organization's audit log: never a token or a secret.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OidcError {
    #[error("The identity provider URL {0}.")]
    UrlNotAllowed(&'static str),
    #[error("A discovery endpoint {0}.")]
    EndpointNotAllowed(&'static str),
    #[error("The identity provider could not be reached ({host}): {message}")]
    Unreachable { host: String, message: String },
    #[error("The identity provider answered with a redirect ({0}), which is not followed.")]
    Redirected(u16),
    #[error("Discovery answered {0}.")]
    DiscoveryStatus(u16),
    #[error(
        "Discovery did not return issuer, authorization_endpoint, token_endpoint and jwks_uri."
    )]
    DiscoveryIncomplete,
    #[error("Discovery issuer {0} is not the configured issuer.")]
    DiscoveryIssuerMismatch(String),
    #[error("The JWKS endpoint answered {0}.")]
    JwksStatus(u16),
    #[error("The JWKS endpoint did not return a key set.")]
    JwksShape,
    #[error("The token endpoint answered {status}{detail}.")]
    TokenStatus { status: u16, detail: String },
    #[error("The token endpoint returned no id_token.")]
    NoIdToken,
    #[error("id_token: the token is malformed.")]
    MalformedToken,
    #[error("id_token: the algorithm {0} is not accepted.")]
    UnsupportedAlgorithm(String),
    #[error("id_token: \"{0}\" claim is required.")]
    MissingClaim(&'static str),
    #[error("id_token: \"{0}\" claim has the wrong type.")]
    InvalidClaim(&'static str),
    #[error("id_token: no key in the JWKS matches the token.")]
    UnknownKey,
    #[error("id_token: the signature is invalid.")]
    InvalidSignature,
    #[error("id_token: the \"iss\" claim is not the configured issuer.")]
    WrongIssuer,
    #[error("id_token: the \"aud\" claim is not this client.")]
    WrongAudience,
    #[error("id_token: the \"azp\" claim is not this client.")]
    WrongAzp,
    #[error("id_token: the \"exp\" claim has expired.")]
    Expired,
    #[error("id_token: the \"nbf\" claim is in the future.")]
    NotYetValid,
    #[error("id_token nonce does not match the sign-in request.")]
    NonceMismatch,
    #[error("id_token has no email claim (add the email scope).")]
    MissingEmail,
    #[error("id_token says the email address is not verified.")]
    EmailNotVerified,
    #[error("The identity provider's authorization endpoint is not a valid URL.")]
    InvalidEndpoint,
}

/// A refused connection setting, shaped like the v2 API error (`paramError` in the TypeScript).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct ConfigError {
    pub field: String,
    pub message: String,
}

impl ConfigError {
    fn new(field: &str, message: impl Into<String>) -> Self {
        Self {
            field: field.to_owned(),
            message: message.into(),
        }
    }

    /// A refused setting for another module of the same routes (`saml.*`), shaped like
    /// `paramError(message, field)`.
    pub fn for_field(field: &str, message: impl Into<String>) -> Self {
        Self::new(field, message)
    }

    pub const fn status(&self) -> u16 {
        400
    }

    pub const fn code(&self) -> &'static str {
        "parameter_error"
    }
}

/// The stored `oidc` object of an `ee_sso_connections` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OidcConfig {
    pub issuer: String,
    pub client_id: String,
    #[serde(default)]
    pub scopes: Option<Vec<String>>,
    #[serde(default)]
    pub groups_claim: Option<String>,
}

/// What an admin sent for one or more `oidc` fields (`None` keeps the previous value).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OidcConfigPatch {
    pub issuer: Option<String>,
    pub client_id: Option<String>,
    pub scopes: Option<Vec<String>>,
    pub groups_claim: Option<Option<String>>,
}

fn valid_scope_token(scope: &str) -> bool {
    // `/^[\x21\x23-\x5b\x5d-\x7e]{1,100}$/`: no space, no quote, no backslash.
    !scope.is_empty()
        && scope.len() <= 100
        && scope
            .bytes()
            .all(|b| b == 0x21 || (0x23..=0x5b).contains(&b) || (0x5d..=0x7e).contains(&b))
}

/// `oidcConfigFrom`: merges a patch into the previous config, checks the issuer with the outbound
/// guard, and makes sure `openid` is asked for.
pub fn merge_oidc_config(
    previous: Option<&OidcConfig>,
    patch: &OidcConfigPatch,
    strict: bool,
) -> Result<OidcConfig, ConfigError> {
    let issuer = patch
        .issuer
        .as_deref()
        .or(previous.map(|config| config.issuer.as_str()))
        .unwrap_or("")
        .trim()
        .to_owned();
    if issuer.is_empty() {
        return Err(ConfigError::new("oidc.issuer", "oidc.issuer is required."));
    }
    if issuer.len() > 2048 {
        return Err(ConfigError::new(
            "oidc.issuer",
            "oidc.issuer must be at most 2048 characters.",
        ));
    }
    if let Some(problem) = outbound_url_problem(&issuer, strict) {
        return Err(ConfigError::new(
            "oidc.issuer",
            format!("oidc.issuer {problem}."),
        ));
    }
    let client_id = patch
        .client_id
        .as_deref()
        .or(previous.map(|config| config.client_id.as_str()))
        .unwrap_or("")
        .trim()
        .to_owned();
    if client_id.is_empty() {
        return Err(ConfigError::new(
            "oidc.client_id",
            "oidc.client_id is required.",
        ));
    }
    if client_id.len() > 512 {
        return Err(ConfigError::new(
            "oidc.client_id",
            "oidc.client_id must be at most 512 characters.",
        ));
    }
    let mut scopes: Vec<String> = match &patch.scopes {
        Some(scopes) => scopes.clone(),
        None => previous
            .and_then(|config| config.scopes.clone())
            .unwrap_or_else(|| {
                DEFAULT_SCOPES
                    .iter()
                    .map(|scope| (*scope).to_owned())
                    .collect()
            }),
    };
    if scopes.len() > 30 {
        return Err(ConfigError::new(
            "oidc.scopes",
            "oidc.scopes must have at most 30 scopes.",
        ));
    }
    for (index, scope) in scopes.iter_mut().enumerate() {
        *scope = scope.trim().to_owned();
        if !valid_scope_token(scope) {
            return Err(ConfigError::new(
                "oidc.scopes",
                format!("oidc.scopes[{index}] must be a scope name."),
            ));
        }
    }
    if !scopes.iter().any(|scope| scope == "openid") {
        scopes.insert(0, "openid".to_owned());
    }
    let groups_claim = match &patch.groups_claim {
        Some(None) => None,
        Some(Some(claim)) => {
            let claim = claim.trim();
            if claim.is_empty() {
                None
            } else if claim.len() > 256 {
                return Err(ConfigError::new(
                    "oidc.groups_claim",
                    "oidc.groups_claim must be at most 256 characters.",
                ));
            } else {
                Some(claim.to_owned())
            }
        }
        None => previous.and_then(|config| config.groups_claim.clone()),
    };
    Ok(OidcConfig {
        issuer,
        client_id,
        scopes: Some(scopes),
        groups_claim,
    })
}

/// The scopes a sign-in asks for: the configured list (or the default), with `openid` first.
pub fn effective_scopes(config: &OidcConfig) -> Vec<String> {
    let mut scopes = config
        .scopes
        .as_ref()
        .filter(|scopes| !scopes.is_empty())
        .cloned()
        .unwrap_or_else(|| {
            DEFAULT_SCOPES
                .iter()
                .map(|scope| (*scope).to_owned())
                .collect()
        });
    if !scopes.iter().any(|scope| scope == "openid") {
        scopes.insert(0, "openid".to_owned());
    }
    scopes
}

pub fn scope_string(config: &OidcConfig) -> String {
    effective_scopes(config).join(" ")
}

/// The redirect URI registered at the identity provider and the URL that starts a sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OidcUrls {
    pub redirect_uri: String,
    pub start_url: String,
}

pub fn oidc_urls(base: &str, id: &str) -> OidcUrls {
    OidcUrls {
        redirect_uri: format!("{base}/sso/oidc/{id}/callback"),
        start_url: format!("{base}/sso/connections/{id}/start"),
    }
}

/// The parts of OpenID Connect Discovery this relying party uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discovery {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub jwks_uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_endpoint_auth_methods_supported: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
struct Cached<T> {
    at: i64,
    value: T,
}

/// Discovery and JWKS documents, cached like the TypeScript's per-fetch `WeakMap` caches. The
/// adapter owns one of these; passing a fresh one in tests makes every fetch visible.
#[derive(Debug, Default)]
pub struct OidcCaches {
    discovery: HashMap<String, Cached<Discovery>>,
    jwks: HashMap<String, Cached<Jwks>>,
}

impl OidcCaches {
    pub fn new() -> Self {
        Self::default()
    }
}

fn trim_slash(value: &str) -> &str {
    value.trim_end_matches('/')
}

async fn idp_fetch<H: HttpTransport>(
    http: &H,
    url: &str,
    strict: bool,
    request: HttpRequest,
) -> Result<crate::sso::http::HttpResponse, OidcError> {
    if let Some(problem) = outbound_url_problem(url, strict) {
        return Err(OidcError::UrlNotAllowed(problem));
    }
    let host = Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_owned))
        .unwrap_or_default();
    let response = http
        .send(request)
        .await
        .map_err(|message| OidcError::Unreachable { host, message })?;
    if (300..400).contains(&response.status) {
        return Err(OidcError::Redirected(response.status));
    }
    Ok(response)
}

/// GET `{issuer}/.well-known/openid-configuration`, validates the document, and caches it for
/// [`CACHE_MS`]. The document's issuer must be the configured issuer (trailing slashes aside), and
/// every endpoint it names passes the outbound guard.
pub async fn discover<H: HttpTransport>(
    http: &H,
    caches: &mut OidcCaches,
    issuer: &str,
    strict: bool,
    now_ms: i64,
) -> Result<Discovery, OidcError> {
    if let Some(hit) = caches.discovery.get(issuer)
        && now_ms - hit.at < CACHE_MS
    {
        return Ok(hit.value.clone());
    }
    let url = format!("{}/.well-known/openid-configuration", trim_slash(issuer));
    let request = HttpRequest::get(&url).with_header("accept", "application/json");
    let response = idp_fetch(http, &url, strict, request).await?;
    if !(200..300).contains(&response.status) {
        return Err(OidcError::DiscoveryStatus(response.status));
    }
    let doc: Value =
        serde_json::from_slice(&response.body).map_err(|_| OidcError::DiscoveryIncomplete)?;
    let text = |name: &str| doc.get(name).and_then(Value::as_str).map(str::to_owned);
    let (Some(doc_issuer), Some(authorization_endpoint), Some(token_endpoint), Some(jwks_uri)) = (
        text("issuer"),
        text("authorization_endpoint"),
        text("token_endpoint"),
        text("jwks_uri"),
    ) else {
        return Err(OidcError::DiscoveryIncomplete);
    };
    if trim_slash(&doc_issuer) != trim_slash(issuer) {
        return Err(OidcError::DiscoveryIssuerMismatch(
            doc_issuer.chars().take(200).collect(),
        ));
    }
    for endpoint in [&authorization_endpoint, &token_endpoint, &jwks_uri] {
        if let Some(problem) = outbound_url_problem(endpoint, strict) {
            return Err(OidcError::EndpointNotAllowed(problem));
        }
    }
    let methods = doc
        .get("token_endpoint_auth_methods_supported")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        });
    let discovery = Discovery {
        issuer: doc_issuer,
        authorization_endpoint,
        token_endpoint,
        jwks_uri,
        token_endpoint_auth_methods_supported: methods,
    };
    if caches.discovery.len() > MAX_CACHE_ENTRIES {
        caches.discovery.clear();
    }
    caches.discovery.insert(
        issuer.to_owned(),
        Cached {
            at: now_ms,
            value: discovery.clone(),
        },
    );
    Ok(discovery)
}

#[derive(Debug, Deserialize)]
struct RawJwks {
    #[serde(default)]
    keys: Option<Vec<Jwk>>,
}

/// A JSON Web Key, as the small set of fields identity providers publish.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jwk {
    #[serde(default)]
    pub kty: Option<String>,
    #[serde(default)]
    pub kid: Option<String>,
    #[serde(default)]
    pub alg: Option<String>,
    #[serde(rename = "use", default)]
    pub use_: Option<String>,
    #[serde(default)]
    pub crv: Option<String>,
    #[serde(default)]
    pub n: Option<String>,
    #[serde(default)]
    pub e: Option<String>,
    #[serde(default)]
    pub x: Option<String>,
    #[serde(default)]
    pub y: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Jwks {
    #[serde(default)]
    pub keys: Vec<Jwk>,
}

/// GET a JWKS, caching it for [`CACHE_MS`]. `fresh` skips the cache read: a provider may have
/// rotated its keys since the set was cached, so the caller retries with `fresh = true` when no key
/// matches the token's `kid`.
pub async fn jwks<H: HttpTransport>(
    http: &H,
    caches: &mut OidcCaches,
    uri: &str,
    strict: bool,
    now_ms: i64,
    fresh: bool,
) -> Result<Jwks, OidcError> {
    if !fresh
        && let Some(hit) = caches.jwks.get(uri)
        && now_ms - hit.at < CACHE_MS
    {
        return Ok(hit.value.clone());
    }
    let request = HttpRequest::get(uri).with_header("accept", "application/json");
    let response = idp_fetch(http, uri, strict, request).await?;
    if !(200..300).contains(&response.status) {
        return Err(OidcError::JwksStatus(response.status));
    }
    let raw: RawJwks = serde_json::from_slice(&response.body).map_err(|_| OidcError::JwksShape)?;
    let keys = raw.keys.ok_or(OidcError::JwksShape)?;
    let set = Jwks { keys };
    if caches.jwks.len() > MAX_CACHE_ENTRIES {
        caches.jwks.clear();
    }
    caches.jwks.insert(
        uri.to_owned(),
        Cached {
            at: now_ms,
            value: set.clone(),
        },
    );
    Ok(set)
}

/// Random bytes for state, nonce and the PKCE verifier. Adapters wrap the platform's CSPRNG
/// (`crypto.getRandomValues` in a Worker, `OsRng` on a server); tests use a counter.
pub trait RandomSource {
    fn fill(&mut self, bytes: &mut [u8]);
}

impl<F: FnMut(&mut [u8])> RandomSource for F {
    fn fill(&mut self, bytes: &mut [u8]) {
        self(bytes);
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn random_hex<R: RandomSource>(random: &mut R, bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    random.fill(&mut buffer);
    hex_lower(&buffer)
}

fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn b64url_decode(value: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(value.trim_end_matches('=')).ok()
}

/// The PKCE pair: a 43-character verifier (32 random bytes, base64url) and its S256 challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

pub fn pkce_challenge(verifier: &str) -> String {
    b64url(&Sha256::digest(verifier.as_bytes()))
}

pub fn pkce_from_random<R: RandomSource>(random: &mut R) -> Pkce {
    let mut bytes = [0u8; 32];
    random.fill(&mut bytes);
    let verifier = b64url(&bytes);
    let challenge = pkce_challenge(&verifier);
    Pkce {
        verifier,
        challenge,
    }
}

/// What a started sign-in must persist, and where to send the browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartedSignIn {
    pub url: String,
    pub state: String,
    pub nonce: String,
    pub verifier: String,
    /// The validated `next` path, stored with the state row.
    pub return_to: String,
    pub expires_at_ms: i64,
}

/// The inputs of [`start`]; the adapter has already checked the connection and its feature.
#[derive(Debug, Clone)]
pub struct StartRequest<'a> {
    pub base: &'a str,
    pub connection_id: &'a str,
    pub config: &'a OidcConfig,
    pub next: &'a str,
    pub login_hint: Option<&'a str>,
    pub strict: bool,
    pub now_ms: i64,
}

/// Builds the identity provider's authorization URL and the values to store with it.
pub async fn start<H: HttpTransport, R: RandomSource>(
    http: &H,
    caches: &mut OidcCaches,
    request: StartRequest<'_>,
    random: &mut R,
) -> Result<StartedSignIn, OidcError> {
    let discovery = discover(
        http,
        caches,
        &request.config.issuer,
        request.strict,
        request.now_ms,
    )
    .await?;
    let state = format!("st_{}", random_hex(random, 24));
    let nonce = random_hex(random, 24);
    let pkce = pkce_from_random(random);
    let login_hint = request.login_hint.filter(|hint| !hint.is_empty());
    let url = authorization_url(AuthorizationRequest {
        discovery: &discovery,
        config: request.config,
        base: request.base,
        connection_id: request.connection_id,
        state: &state,
        nonce: &nonce,
        code_challenge: &pkce.challenge,
        login_hint,
    })?;
    Ok(StartedSignIn {
        url,
        state,
        nonce,
        verifier: pkce.verifier,
        return_to: request.next.to_owned(),
        expires_at_ms: request.now_ms + STATE_TTL_MS,
    })
}

/// The inputs of [`authorization_url`].
#[derive(Debug, Clone)]
pub struct AuthorizationRequest<'a> {
    pub discovery: &'a Discovery,
    pub config: &'a OidcConfig,
    pub base: &'a str,
    pub connection_id: &'a str,
    pub state: &'a str,
    pub nonce: &'a str,
    pub code_challenge: &'a str,
    pub login_hint: Option<&'a str>,
}

/// The authorization request parameters, in the TypeScript's order.
pub fn authorization_url(request: AuthorizationRequest<'_>) -> Result<String, OidcError> {
    let mut url = Url::parse(&request.discovery.authorization_endpoint)
        .map_err(|_| OidcError::InvalidEndpoint)?;
    let urls = oidc_urls(request.base, request.connection_id);
    let scopes = scope_string(request.config);
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("response_type", "code");
        query.append_pair("client_id", &request.config.client_id);
        query.append_pair("redirect_uri", &urls.redirect_uri);
        query.append_pair("scope", &scopes);
        query.append_pair("state", request.state);
        query.append_pair("nonce", request.nonce);
        query.append_pair("code_challenge", request.code_challenge);
        query.append_pair("code_challenge_method", "S256");
        if let Some(hint) = request.login_hint {
            query.append_pair("login_hint", hint);
        }
    }
    Ok(url.to_string())
}

/// `encodeURIComponent`, then `%20` as `+`, for the `client_secret_basic` credential.
fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric()
            || matches!(ch, '-' | '_' | '.' | '!' | '~' | '*' | '\'' | '(' | ')')
        {
            out.push(ch);
        } else if byte == b' ' {
            out.push('+');
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// The `Authorization` header value for `client_secret_basic`.
pub fn basic_credential(client_id: &str, client_secret: &str) -> String {
    let joined = format!(
        "{}:{}",
        encode_uri_component(client_id),
        encode_uri_component(client_secret)
    );
    format!("Basic {}", BASE64_STANDARD.encode(joined))
}

/// The token request, exactly as `exchange_code` sends it. Pure, so its header and body can be
/// asserted without a provider.
pub fn token_request(
    discovery: &Discovery,
    config: &OidcConfig,
    client_secret: Option<&str>,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
) -> HttpRequest {
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    form.append_pair("grant_type", "authorization_code");
    form.append_pair("code", code);
    form.append_pair("redirect_uri", redirect_uri);
    form.append_pair("code_verifier", verifier);
    // OpenID Connect Discovery: client_secret_basic is the default when the provider lists none.
    let methods = discovery
        .token_endpoint_auth_methods_supported
        .clone()
        .unwrap_or_else(|| vec!["client_secret_basic".to_owned()]);
    let mut request = HttpRequest::post(&discovery.token_endpoint, form.finish())
        .with_header("content-type", "application/x-www-form-urlencoded")
        .with_header("accept", "application/json");
    if let Some(secret) = client_secret
        && methods.iter().any(|method| method == "client_secret_basic")
    {
        request = request.with_header("authorization", basic_credential(&config.client_id, secret));
    } else {
        let mut form =
            url::form_urlencoded::Serializer::new(request.body.take().unwrap_or_default());
        form.append_pair("client_id", &config.client_id);
        if let Some(secret) = client_secret {
            form.append_pair("client_secret", secret);
        }
        request.body = Some(form.finish());
    }
    request
}

/// The inputs of [`exchange_code`].
#[derive(Debug, Clone)]
pub struct CodeExchange<'a> {
    pub discovery: &'a Discovery,
    pub config: &'a OidcConfig,
    pub client_secret: Option<&'a str>,
    pub code: &'a str,
    pub redirect_uri: &'a str,
    pub verifier: &'a str,
    pub strict: bool,
}

/// Exchanges the authorization code for tokens and returns the `id_token`. The token endpoint's
/// `error` is included in the audit-log message, never the code or the secret.
pub async fn exchange_code<H: HttpTransport>(
    http: &H,
    exchange: CodeExchange<'_>,
) -> Result<String, OidcError> {
    let request = token_request(
        exchange.discovery,
        exchange.config,
        exchange.client_secret,
        exchange.code,
        exchange.redirect_uri,
        exchange.verifier,
    );
    let response = idp_fetch(
        http,
        &exchange.discovery.token_endpoint,
        exchange.strict,
        request,
    )
    .await?;
    let token: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);
    if !(200..300).contains(&response.status) {
        let detail = token
            .get("error")
            .and_then(Value::as_str)
            .map(|error| format!(" ({})", error.chars().take(100).collect::<String>()))
            .unwrap_or_default();
        return Err(OidcError::TokenStatus {
            status: response.status,
            detail,
        });
    }
    token
        .get("id_token")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(OidcError::NoIdToken)
}

/// The protected header of an `id_token`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JwtHeader {
    pub alg: String,
    #[serde(default)]
    pub kid: Option<String>,
    #[serde(default)]
    pub typ: Option<String>,
}

/// `aud` is a string or an array of strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Audience {
    One(String),
    Many(Vec<String>),
}

impl Audience {
    pub fn matches(&self, audience: &str) -> bool {
        match self {
            Self::One(value) => value == audience,
            Self::Many(values) => values.iter().any(|value| value == audience),
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::One(_) => 1,
            Self::Many(values) => values.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The claims this module reads from a verified `id_token`. `all` keeps every claim, so a
/// configured `groups_claim` can name a standard claim as well as a custom one.
#[derive(Debug, Clone, PartialEq)]
pub struct IdTokenClaims {
    pub iss: String,
    pub sub: String,
    pub aud: Audience,
    pub azp: Option<String>,
    pub exp: i64,
    pub iat: i64,
    pub nbf: Option<i64>,
    pub nonce: Option<String>,
    pub email: Option<String>,
    pub email_verified: Option<Value>,
    pub name: Option<String>,
    pub given_name: Option<String>,
    pub family_name: Option<String>,
    pub all: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedIdToken {
    pub header: JwtHeader,
    pub claims: IdTokenClaims,
}

fn claim_seconds(object: &Map<String, Value>, claim: &'static str) -> Result<i64, OidcError> {
    let Some(value) = object.get(claim) else {
        return Err(OidcError::MissingClaim(claim));
    };
    let Value::Number(number) = value else {
        return Err(OidcError::InvalidClaim(claim));
    };
    number
        .as_i64()
        .or_else(|| number.as_f64().map(|seconds| seconds as i64))
        .ok_or(OidcError::InvalidClaim(claim))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyAttempt {
    NotApplicable,
    Invalid,
    Valid,
}

fn key_bytes(value: &str) -> Option<Vec<u8>> {
    b64url_decode(value)
}

fn rsa_key(jwk: &Jwk) -> Option<RsaPublicKey> {
    if jwk.kty.as_deref() != Some("RSA") {
        return None;
    }
    let n = key_bytes(jwk.n.as_deref()?)?;
    let e = key_bytes(jwk.e.as_deref()?)?;
    if n.is_empty() || e.is_empty() {
        return None;
    }
    RsaPublicKey::new(BigUint::from_bytes_be(&n), BigUint::from_bytes_be(&e)).ok()
}

fn ec_point(jwk: &Jwk, coordinate_length: usize) -> Option<Vec<u8>> {
    if jwk.kty.as_deref() != Some("EC") {
        return None;
    }
    let x = key_bytes(jwk.x.as_deref()?)?;
    let y = key_bytes(jwk.y.as_deref()?)?;
    if x.len() != coordinate_length || y.len() != coordinate_length {
        return None;
    }
    let mut point = Vec::with_capacity(1 + 2 * coordinate_length);
    point.push(4);
    point.extend_from_slice(&x);
    point.extend_from_slice(&y);
    Some(point)
}

fn eddsa_attempt(jwk: &Jwk, message: &[u8], signature: &[u8]) -> KeyAttempt {
    if jwk.kty.as_deref() != Some("OKP") || jwk.crv.as_deref() != Some("Ed25519") {
        return KeyAttempt::NotApplicable;
    }
    let Some(x) = jwk.x.as_deref().and_then(key_bytes) else {
        return KeyAttempt::NotApplicable;
    };
    let Ok(bytes) = <[u8; 32]>::try_from(x.as_slice()) else {
        return KeyAttempt::NotApplicable;
    };
    let Ok(key) = ed25519_dalek::VerifyingKey::from_bytes(&bytes) else {
        return KeyAttempt::NotApplicable;
    };
    let Ok(sig) = ed25519_dalek::Signature::from_slice(signature) else {
        return KeyAttempt::Invalid;
    };
    if key.verify(message, &sig).is_ok() {
        KeyAttempt::Valid
    } else {
        KeyAttempt::Invalid
    }
}

fn attempt_rsa<D>(jwk: &Jwk, message: &[u8], signature: &[u8]) -> KeyAttempt
where
    D: Digest + rsa::pkcs8::AssociatedOid,
{
    let Some(key) = rsa_key(jwk) else {
        return KeyAttempt::NotApplicable;
    };
    let Ok(sig) = RsaSignature::try_from(signature) else {
        return KeyAttempt::Invalid;
    };
    if RsaVerifyingKey::<D>::new(key).verify(message, &sig).is_ok() {
        KeyAttempt::Valid
    } else {
        KeyAttempt::Invalid
    }
}

fn attempt_pss<D>(jwk: &Jwk, message: &[u8], signature: &[u8]) -> KeyAttempt
where
    D: Digest + rsa::signature::digest::FixedOutputReset,
{
    let Some(key) = rsa_key(jwk) else {
        return KeyAttempt::NotApplicable;
    };
    let Ok(sig) = PssSignature::try_from(signature) else {
        return KeyAttempt::Invalid;
    };
    if PssVerifyingKey::<D>::new(key).verify(message, &sig).is_ok() {
        KeyAttempt::Valid
    } else {
        KeyAttempt::Invalid
    }
}

macro_rules! attempt_ec {
    ($curve:ident, $coordinate_length:expr, $name:literal, $jwk:ident, $message:ident, $signature:ident) => {{
        if $jwk.crv.as_deref() != Some($name) {
            KeyAttempt::NotApplicable
        } else if let Some(point) = ec_point($jwk, $coordinate_length) {
            match $curve::ecdsa::VerifyingKey::from_sec1_bytes(&point) {
                Ok(key) => match $curve::ecdsa::Signature::from_slice($signature) {
                    Ok(sig) => {
                        if key.verify($message, &sig).is_ok() {
                            KeyAttempt::Valid
                        } else {
                            KeyAttempt::Invalid
                        }
                    }
                    Err(_) => KeyAttempt::Invalid,
                },
                Err(_) => KeyAttempt::NotApplicable,
            }
        } else {
            KeyAttempt::NotApplicable
        }
    }};
}

fn key_attempt(alg: &str, jwk: &Jwk, message: &[u8], signature: &[u8]) -> KeyAttempt {
    match alg {
        "RS256" => attempt_rsa::<Sha256>(jwk, message, signature),
        "RS384" => attempt_rsa::<Sha384>(jwk, message, signature),
        "RS512" => attempt_rsa::<Sha512>(jwk, message, signature),
        "PS256" => attempt_pss::<Sha256>(jwk, message, signature),
        "PS384" => attempt_pss::<Sha384>(jwk, message, signature),
        "PS512" => attempt_pss::<Sha512>(jwk, message, signature),
        "ES256" => attempt_ec!(p256, 32, "P-256", jwk, message, signature),
        "ES384" => attempt_ec!(p384, 48, "P-384", jwk, message, signature),
        "ES512" => attempt_ec!(p521, 66, "P-521", jwk, message, signature),
        "EdDSA" => eddsa_attempt(jwk, message, signature),
        _ => KeyAttempt::NotApplicable,
    }
}

fn verify_signature(
    alg: &str,
    keys: &Jwks,
    kid: Option<&str>,
    message: &[u8],
    signature: &[u8],
) -> Result<(), OidcError> {
    let candidates: Vec<&Jwk> = match kid {
        Some(kid) => keys
            .keys
            .iter()
            .filter(|key| key.kid.as_deref() == Some(kid))
            .collect(),
        None => keys.keys.iter().collect(),
    };
    if candidates.is_empty() {
        return Err(OidcError::UnknownKey);
    }
    let mut applicable = false;
    for key in candidates {
        match key_attempt(alg, key, message, signature) {
            KeyAttempt::Valid => return Ok(()),
            KeyAttempt::Invalid => applicable = true,
            KeyAttempt::NotApplicable => {}
        }
    }
    if applicable {
        Err(OidcError::InvalidSignature)
    } else {
        Err(OidcError::UnknownKey)
    }
}

/// Verifies an `id_token`: signature (by `kid`), issuer, audience, expiry, not-before, and the
/// claims the rest of the flow needs. `now_secs` is epoch seconds. `azp` and the nonce are checked
/// by [`identity_from_claims`], exactly where the TypeScript checks them.
pub fn verify_id_token(
    token: &str,
    keys: &Jwks,
    issuer: &str,
    audience: &str,
    now_secs: i64,
) -> Result<VerifiedIdToken, OidcError> {
    let mut parts = token.split('.');
    let (Some(header_b64), Some(payload_b64), Some(signature_b64)) =
        (parts.next(), parts.next(), parts.next())
    else {
        return Err(OidcError::MalformedToken);
    };
    if parts.next().is_some() || header_b64.is_empty() || payload_b64.is_empty() {
        return Err(OidcError::MalformedToken);
    }
    let header: JwtHeader =
        serde_json::from_slice(&b64url_decode(header_b64).ok_or(OidcError::MalformedToken)?)
            .map_err(|_| OidcError::MalformedToken)?;
    if !ALLOWED_ALGORITHMS.contains(&header.alg.as_str()) {
        return Err(OidcError::UnsupportedAlgorithm(header.alg.clone()));
    }
    let signature = b64url_decode(signature_b64).ok_or(OidcError::MalformedToken)?;
    verify_signature(
        &header.alg,
        keys,
        header.kid.as_deref(),
        format!("{header_b64}.{payload_b64}").as_bytes(),
        &signature,
    )?;

    let payload: Value =
        serde_json::from_slice(&b64url_decode(payload_b64).ok_or(OidcError::MalformedToken)?)
            .map_err(|_| OidcError::MalformedToken)?;
    let Some(object) = payload.as_object() else {
        return Err(OidcError::MalformedToken);
    };
    let iss = object
        .get("iss")
        .and_then(Value::as_str)
        .ok_or(OidcError::WrongIssuer)?;
    if iss != issuer {
        return Err(OidcError::WrongIssuer);
    }
    let aud = match object.get("aud") {
        Some(Value::String(value)) => Audience::One(value.clone()),
        Some(Value::Array(values)) => {
            let mut audience_values = Vec::with_capacity(values.len());
            for value in values {
                let Some(value) = value.as_str() else {
                    return Err(OidcError::WrongAudience);
                };
                audience_values.push(value.to_owned());
            }
            Audience::Many(audience_values)
        }
        _ => return Err(OidcError::WrongAudience),
    };
    if !aud.matches(audience) {
        return Err(OidcError::WrongAudience);
    }
    let exp = claim_seconds(object, "exp")?;
    let iat = claim_seconds(object, "iat")?;
    let sub = object
        .get("sub")
        .ok_or(OidcError::MissingClaim("sub"))?
        .as_str()
        .ok_or(OidcError::InvalidClaim("sub"))?
        .to_owned();
    let nbf = match object.get("nbf") {
        Some(Value::Number(number)) => Some(
            number
                .as_i64()
                .or_else(|| number.as_f64().map(|v| v as i64))
                .ok_or(OidcError::InvalidClaim("nbf"))?,
        ),
        Some(_) => return Err(OidcError::InvalidClaim("nbf")),
        None => None,
    };
    if now_secs - CLOCK_TOLERANCE_SECS > exp {
        return Err(OidcError::Expired);
    }
    if nbf.is_some_and(|nbf| nbf > now_secs + CLOCK_TOLERANCE_SECS) {
        return Err(OidcError::NotYetValid);
    }
    let string = |name: &str| object.get(name).and_then(Value::as_str).map(str::to_owned);
    Ok(VerifiedIdToken {
        header,
        claims: IdTokenClaims {
            iss: iss.to_owned(),
            sub,
            aud,
            azp: string("azp"),
            exp,
            iat,
            nbf,
            nonce: string("nonce"),
            email: string("email"),
            email_verified: object.get("email_verified").cloned(),
            name: string("name"),
            given_name: string("given_name"),
            family_name: string("family_name"),
            all: object.clone(),
        },
    })
}

/// Nonce, `azp`, email, `email_verified`, the configured group claim and the display name.
pub fn identity_from_claims(
    claims: &IdTokenClaims,
    config: &OidcConfig,
    expected_nonce: &str,
) -> Result<SsoIdentity, OidcError> {
    if claims.nonce.as_deref() != Some(expected_nonce) {
        return Err(OidcError::NonceMismatch);
    }
    if (claims.aud.len() > 1 || claims.azp.is_some())
        && claims.azp.as_deref() != Some(config.client_id.as_str())
    {
        return Err(OidcError::WrongAzp);
    }
    let email = claims.email.as_deref().unwrap_or("").trim().to_lowercase();
    if !is_email(&email) {
        return Err(OidcError::MissingEmail);
    }
    if matches!(claims.email_verified, Some(Value::Bool(false)))
        || matches!(&claims.email_verified, Some(Value::String(value)) if value == "false")
    {
        return Err(OidcError::EmailNotVerified);
    }
    let groups = config
        .groups_claim
        .as_deref()
        .filter(|claim| !claim.is_empty())
        .and_then(|claim| claims.all.get(claim))
        .map(|value| match value {
            Value::Array(values) => values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            Value::String(value) => vec![value.clone()],
            _ => Vec::new(),
        })
        .unwrap_or_default();
    let name = claims
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let parts: Vec<&str> = [claims.given_name.as_deref(), claims.family_name.as_deref()]
                .into_iter()
                .flatten()
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .collect();
            (!parts.is_empty()).then(|| parts.join(" "))
        })
        .map(|name| name.chars().take(100).collect());
    Ok(SsoIdentity {
        email,
        name,
        groups,
    })
}

/// The inputs of [`finish`].
#[derive(Debug, Clone)]
pub struct FinishRequest<'a> {
    pub base: &'a str,
    pub connection_id: &'a str,
    pub config: &'a OidcConfig,
    pub client_secret: Option<&'a str>,
    pub code: &'a str,
    pub nonce: &'a str,
    pub verifier: &'a str,
    pub strict: bool,
    pub now_ms: i64,
}

/// Exchanges the code and verifies the `id_token`. A provider that rotated its keys since the JWKS
/// was cached gets one fresh fetch before the sign-in is refused.
pub async fn finish<H: HttpTransport>(
    http: &H,
    caches: &mut OidcCaches,
    request: FinishRequest<'_>,
) -> Result<SsoIdentity, OidcError> {
    let discovery = discover(
        http,
        caches,
        &request.config.issuer,
        request.strict,
        request.now_ms,
    )
    .await?;
    let redirect_uri = oidc_urls(request.base, request.connection_id).redirect_uri;
    let id_token = exchange_code(
        http,
        CodeExchange {
            discovery: &discovery,
            config: request.config,
            client_secret: request.client_secret,
            code: request.code,
            redirect_uri: &redirect_uri,
            verifier: request.verifier,
            strict: request.strict,
        },
    )
    .await?;
    let now_secs = request.now_ms.div_euclid(1000);
    let verify = |keys: &Jwks| {
        verify_id_token(
            &id_token,
            keys,
            &discovery.issuer,
            &request.config.client_id,
            now_secs,
        )
    };
    let keys = jwks(
        http,
        caches,
        &discovery.jwks_uri,
        request.strict,
        request.now_ms,
        false,
    )
    .await?;
    let token = match verify(&keys) {
        Ok(token) => token,
        Err(OidcError::UnknownKey) => {
            let fresh = jwks(
                http,
                caches,
                &discovery.jwks_uri,
                request.strict,
                request.now_ms,
                true,
            )
            .await?;
            verify(&fresh)?
        }
        Err(error) => return Err(error),
    };
    identity_from_claims(&token.claims, request.config, request.nonce)
}

/// The `{nonce, verifier}` JSON stored in `ee_sso_requests.value`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredState {
    pub nonce: String,
    pub verifier: String,
}

pub fn state_value(nonce: &str, verifier: &str) -> String {
    serde_json::to_string(&StoredState {
        nonce: nonce.to_owned(),
        verifier: verifier.to_owned(),
    })
    .expect("stored state serializes")
}

/// One `ee_sso_requests` row, by the time the adapter has deleted it for this state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SsoRequestRow {
    pub id: String,
    pub connection_id: String,
    pub value: String,
    pub return_to: Option<String>,
    pub expires_at_ms: i64,
}

/// What a consumed state row carries into the callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakenState {
    pub nonce: String,
    pub verifier: String,
    pub next: Option<String>,
}

/// A state query parameter the API may look up: non-empty and bounded (`takeState`'s check).
pub fn valid_state_param(state: &str) -> bool {
    !state.is_empty() && state.chars().count() <= MAX_STATE_LENGTH
}

/// `takeState` after the row was deleted: single use, this connection, not expired, well-formed.
pub fn take_state(
    row: Option<SsoRequestRow>,
    connection_id: &str,
    now_ms: i64,
) -> Option<TakenState> {
    let row = row?;
    if row.connection_id != connection_id || !valid_state_param(&row.id) {
        return None;
    }
    if row.expires_at_ms <= now_ms {
        return None;
    }
    let stored: StoredState = serde_json::from_str(&row.value).ok()?;
    Some(TakenState {
        nonce: stored.nonce,
        verifier: stored.verifier,
        next: row.return_to,
    })
}

/// The query parameters of the callback, as the route read them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallbackParams {
    pub state: Option<String>,
    pub code: Option<String>,
    pub error: Option<String>,
}

/// What a valid callback still needs to exchange the code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallbackRequest {
    pub code: String,
    pub nonce: String,
    pub verifier: String,
    pub next: Option<String>,
}

/// The callback checks that do not need the database beyond the already-consumed row. The order is
/// the route's: browser binding, then state, then the identity provider's `error`, then the code.
pub fn callback_request(
    params: &CallbackParams,
    bound_state: bool,
    row: Option<SsoRequestRow>,
    connection_id: &str,
    now_ms: i64,
) -> Result<CallbackRequest, FailCode> {
    if !bound_state {
        return Err(FailCode::OtherBrowser);
    }
    let Some(taken) = take_state(row, connection_id, now_ms) else {
        return Err(FailCode::Failed);
    };
    if params
        .error
        .as_deref()
        .is_some_and(|error| !error.is_empty())
    {
        return Err(FailCode::IdpError);
    }
    let Some(code) = params.code.as_deref().filter(|code| !code.is_empty()) else {
        return Err(FailCode::Failed);
    };
    Ok(CallbackRequest {
        code: code.to_owned(),
        nonce: taken.nonce,
        verifier: taken.verifier,
        next: taken.next,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> OidcConfig {
        OidcConfig {
            issuer: "https://login.idp.example.test".to_owned(),
            client_id: "fr-client".to_owned(),
            scopes: None,
            groups_claim: Some("groups".to_owned()),
        }
    }

    fn discovery() -> Discovery {
        Discovery {
            issuer: "https://login.idp.example.test".to_owned(),
            authorization_endpoint: "https://login.idp.example.test/authorize".to_owned(),
            token_endpoint: "https://login.idp.example.test/token".to_owned(),
            jwks_uri: "https://login.idp.example.test/jwks".to_owned(),
            token_endpoint_auth_methods_supported: None,
        }
    }

    fn row(expires_at_ms: i64) -> SsoRequestRow {
        SsoRequestRow {
            id: "st_abc".to_owned(),
            connection_id: "ssoc_1".to_owned(),
            value: state_value("nonce-1", "verifier-1"),
            return_to: Some("/projects".to_owned()),
            expires_at_ms,
        }
    }

    #[test]
    fn pkce_matches_the_rfc_vector() {
        // RFC 7636 appendix B.
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn start_url_has_every_parameter_in_order() {
        let url = authorization_url(AuthorizationRequest {
            discovery: &discovery(),
            config: &config(),
            base: "https://dash.example.com",
            connection_id: "ssoc_1",
            state: "st_abc",
            nonce: "nonce-1",
            code_challenge: "challenge",
            login_hint: Some("olivia@acme.test"),
        })
        .unwrap();
        assert_eq!(
            url,
            "https://login.idp.example.test/authorize?response_type=code&client_id=fr-client&redirect_uri=https%3A%2F%2Fdash.example.com%2Fsso%2Foidc%2Fssoc_1%2Fcallback&scope=openid+email+profile&state=st_abc&nonce=nonce-1&code_challenge=challenge&code_challenge_method=S256&login_hint=olivia%40acme.test"
        );
    }

    #[test]
    fn scopes_always_include_openid_first() {
        let mut cfg = config();
        cfg.scopes = Some(vec!["email".to_owned(), "groups".to_owned()]);
        assert_eq!(scope_string(&cfg), "openid email groups");
        cfg.scopes = Some(Vec::new());
        assert_eq!(scope_string(&cfg), "openid email profile");
        cfg.scopes = Some(vec!["openid".to_owned()]);
        assert_eq!(scope_string(&cfg), "openid");
    }

    #[test]
    fn config_merge_requires_issuer_and_client_id_and_adds_openid() {
        let patch = OidcConfigPatch {
            issuer: Some("https://login.idp.example.test/".to_owned()),
            client_id: Some("fr-client".to_owned()),
            scopes: Some(vec!["email".to_owned()]),
            groups_claim: Some(Some("groups".to_owned())),
        };
        let merged = merge_oidc_config(None, &patch, true).unwrap();
        assert_eq!(merged.issuer, "https://login.idp.example.test/");
        assert_eq!(
            merged.scopes,
            Some(vec!["openid".to_owned(), "email".to_owned()])
        );
        assert_eq!(merged.groups_claim.as_deref(), Some("groups"));

        let empty = merge_oidc_config(None, &OidcConfigPatch::default(), true).unwrap_err();
        assert_eq!(empty.field, "oidc.issuer");
        assert_eq!(empty.message, "oidc.issuer is required.");
        assert_eq!(empty.status(), 400);

        let http = merge_oidc_config(
            None,
            &OidcConfigPatch {
                issuer: Some("http://login.example.com".to_owned()),
                client_id: Some("c".to_owned()),
                ..OidcConfigPatch::default()
            },
            true,
        )
        .unwrap_err();
        assert_eq!(http.field, "oidc.issuer");
        assert_eq!(http.message, "oidc.issuer must be an https URL.");

        let no_client = merge_oidc_config(
            None,
            &OidcConfigPatch {
                issuer: Some("https://login.example.com".to_owned()),
                ..OidcConfigPatch::default()
            },
            true,
        )
        .unwrap_err();
        assert_eq!(no_client.message, "oidc.client_id is required.");
    }

    #[test]
    fn config_merge_keeps_previous_values_and_can_clear_groups() {
        let previous = config();
        let merged = merge_oidc_config(
            Some(&previous),
            &OidcConfigPatch {
                issuer: None,
                client_id: None,
                scopes: None,
                groups_claim: Some(None),
            },
            true,
        )
        .unwrap();
        assert_eq!(merged.issuer, previous.issuer);
        assert_eq!(merged.client_id, previous.client_id);
        assert_eq!(merged.groups_claim, None);
        // `oidcConfigFrom` fills the default scopes when neither side lists any.
        assert_eq!(
            merged.scopes,
            Some(
                DEFAULT_SCOPES
                    .iter()
                    .map(|scope| (*scope).to_owned())
                    .collect()
            )
        );
    }

    #[test]
    fn basic_credentials_escape_like_encode_uri_component() {
        // The TypeScript test's secret: space becomes '+', '/' and ':' are percent-encoded.
        assert_eq!(
            basic_credential("fr-client", "s3cr3t value/with:chars"),
            format!(
                "Basic {}",
                BASE64_STANDARD.encode("fr-client:s3cr3t+value%2Fwith%3Achars")
            )
        );
        assert_eq!(
            basic_credential("a(b)!*~'", "x"),
            format!("Basic {}", BASE64_STANDARD.encode("a(b)!*~':x"))
        );
        assert_eq!(
            basic_credential("é", "x"),
            format!("Basic {}", BASE64_STANDARD.encode("%C3%A9:x"))
        );
    }

    #[test]
    fn token_request_uses_basic_by_default_and_post_when_listed() {
        let request = token_request(
            &discovery(),
            &config(),
            Some("s3cr3t"),
            "code_1",
            "https://dash.example.com/sso/oidc/ssoc_1/callback",
            "verifier-1",
        );
        assert_eq!(request.url, "https://login.idp.example.test/token");
        assert_eq!(
            request.header("content-type"),
            Some("application/x-www-form-urlencoded")
        );
        assert_eq!(
            request.header("authorization"),
            Some(basic_credential("fr-client", "s3cr3t").as_str())
        );
        assert_eq!(
            request.body.as_deref(),
            Some(
                "grant_type=authorization_code&code=code_1&redirect_uri=https%3A%2F%2Fdash.example.com%2Fsso%2Foidc%2Fssoc_1%2Fcallback&code_verifier=verifier-1"
            )
        );

        let mut post = discovery();
        post.token_endpoint_auth_methods_supported = Some(vec!["client_secret_post".to_owned()]);
        let request = token_request(
            &post,
            &config(),
            Some("s3cr3t"),
            "code_1",
            "https://dash.example.com/sso/oidc/ssoc_1/callback",
            "verifier-1",
        );
        assert_eq!(request.header("authorization"), None);
        let body = request.body.unwrap();
        assert!(body.ends_with("&client_id=fr-client&client_secret=s3cr3t"));

        // A public client sends no secret and still identifies itself in the form.
        let request = token_request(
            &discovery(),
            &config(),
            None,
            "code_1",
            "https://dash.example.com/sso/oidc/ssoc_1/callback",
            "verifier-1",
        );
        assert_eq!(request.header("authorization"), None);
        let body = request.body.unwrap();
        assert!(body.ends_with("&client_id=fr-client"));
        assert!(!body.contains("client_secret"));
    }

    #[test]
    fn state_rows_are_single_use_and_expire() {
        assert_eq!(
            take_state(Some(row(2_000)), "ssoc_1", 1_000),
            Some(TakenState {
                nonce: "nonce-1".to_owned(),
                verifier: "verifier-1".to_owned(),
                next: Some("/projects".to_owned()),
            })
        );
        assert_eq!(take_state(Some(row(2_000)), "ssoc_2", 1_000), None);
        assert_eq!(take_state(Some(row(1_000)), "ssoc_1", 1_000), None);
        assert_eq!(take_state(None, "ssoc_1", 1_000), None);
        assert!(!valid_state_param(""));
        assert!(!valid_state_param(&"a".repeat(201)));
        assert!(valid_state_param("st_abc"));
    }

    #[test]
    fn callback_order_and_failures_match_the_routes() {
        let params = CallbackParams {
            state: Some("st_abc".to_owned()),
            code: Some("code_1".to_owned()),
            error: None,
        };
        assert_eq!(
            callback_request(&params, true, Some(row(2_000)), "ssoc_1", 1_000),
            Ok(CallbackRequest {
                code: "code_1".to_owned(),
                nonce: "nonce-1".to_owned(),
                verifier: "verifier-1".to_owned(),
                next: Some("/projects".to_owned()),
            })
        );
        assert_eq!(
            callback_request(&params, false, Some(row(2_000)), "ssoc_1", 1_000),
            Err(FailCode::OtherBrowser)
        );
        assert_eq!(
            callback_request(&params, true, None, "ssoc_1", 1_000),
            Err(FailCode::Failed)
        );
        let idp_error = CallbackParams {
            error: Some("access_denied".to_owned()),
            ..params.clone()
        };
        assert_eq!(
            callback_request(&idp_error, true, Some(row(2_000)), "ssoc_1", 1_000),
            Err(FailCode::IdpError)
        );
        let no_code = CallbackParams {
            code: None,
            ..params
        };
        assert_eq!(
            callback_request(&no_code, true, Some(row(2_000)), "ssoc_1", 1_000),
            Err(FailCode::Failed)
        );
    }

    #[test]
    fn urls_are_what_the_provider_registers() {
        let urls = oidc_urls("https://dash.example.com", "ssoc_1");
        assert_eq!(
            urls.redirect_uri,
            "https://dash.example.com/sso/oidc/ssoc_1/callback"
        );
        assert_eq!(
            urls.start_url,
            "https://dash.example.com/sso/connections/ssoc_1/start"
        );
    }
}
