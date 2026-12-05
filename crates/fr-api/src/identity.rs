//! Auth sign-in for apps (`prd/auth`): the token-refresh and revoke endpoints of the SDK's token
//! login, and the public JWKS of FullRevenue's Ed25519 identity key.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/identity.ts` (`/auth/token`, `/auth/revoke`, their `/v1` twins,
//!   `/.well-known/jwks.json`, the CORS and no-store headers, `appOnly`);
//! - `apps/server/src/services/identity/sessions.ts` (`identitySigner`, `identityJwks`, `mint`,
//!   `refresh`, `revoke`, the refresh rotation and its replay rule, `endSession`);
//! - `apps/server/src/services/auth.ts` (`isSubscriberToken`, `SUBSCRIBER_TOKEN_TTL_MS`);
//! - `apps/server/src/errors.ts` (`Codes`, `errorResponse`).
//!
//! Wire rules kept exactly:
//! - the caller is the app's public SDK key as `Authorization: Bearer`; a subscriber token or an
//!   unknown key is a 401 `7225`;
//! - `grant_type` must be `refresh_token`; the refresh token rotates on every use and a rotated-away
//!   token that is presented again ends the session (reuse detection);
//! - the access token is an EdDSA JWT (`typ: at+jwt`, `rc.app_user_id`, one hour) stored only as its
//!   hash; the ID token is an EdDSA JWT (`typ: JWT`, `auth_time`, `idp`), and `/.well-known/jwks.json`
//!   publishes the key that verifies both;
//! - `/auth/revoke` ends a refresh token's session and its access tokens; an unknown token is not an
//!   error (RFC 7009), and a wrong `token_type_hint` only changes the search order.
//!
//! Known gaps versus the TypeScript (recorded in the block report): `POST /auth/login` (Firebase and
//! OIDC sign-in) is not ported here; this module serves the refresh/revoke half of the same service.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, on};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::Duration;
use ed25519_dalek::{Signer as _, SigningKey};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;

use crate::AppState;
use crate::v2::database;

type HmacSha256 = Hmac<Sha256>;

/// `SUBSCRIBER_TOKEN_TTL_MS`: one hour.
const SUBSCRIBER_TOKEN_TTL_SECONDS: i64 = 3_600;
/// `REFRESH_TTL_MS`: 30 days.
pub(crate) const REFRESH_TTL_SECONDS: i64 = 30 * 86_400;
const REFRESH_PREFIX: &str = "frrf_";

/// The routes this module owns (merged by `crate::router_with_state`).
pub(crate) fn routes() -> axum::Router<AppState> {
    axum::Router::new()
        .route(
            "/auth/token",
            on(MethodFilter::POST, token)
                .options(preflight)
                .fallback(not_found),
        )
        .route(
            "/auth/revoke",
            on(MethodFilter::POST, revoke)
                .options(preflight)
                .fallback(not_found),
        )
        .route(
            "/v1/auth/token",
            on(MethodFilter::POST, token_v1).fallback(not_found),
        )
        .route(
            "/v1/auth/revoke",
            on(MethodFilter::POST, revoke_v1).fallback(not_found),
        )
        .route(
            "/.well-known/jwks.json",
            on(MethodFilter::GET, jwks).fallback(not_found),
        )
        // `POST /v1/auth/login` (app sign-in) lives in its own file; the routes are one service.
        .merge(identity_login::routes())
}

// `identity_login.rs` is the app sign-in half of this service (`POST /v1/auth/login`). The path is
// spelled out so the module stays beside this file without a `lib.rs` line.
#[path = "identity_login.rs"]
pub(crate) mod identity_login;

async fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "404 Not Found").into_response()
}

/// `identityRoutes`'s CORS (the SDKs call from anywhere).
const CORS: [(&str, &str); 4] = [
    ("access-control-allow-origin", "*"),
    (
        "access-control-allow-headers",
        "authorization, content-type, x-platform, x-version, x-is-sandbox",
    ),
    ("access-control-allow-methods", "POST, OPTIONS"),
    ("access-control-max-age", "86400"),
];

pub(crate) fn with_cors(mut response: Response) -> Response {
    for (name, value) in CORS {
        response.headers_mut().insert(
            header::HeaderName::from_static(name),
            header::HeaderValue::from_static(value),
        );
    }
    response
}

/// `preflight`: an OPTIONS carrying `Access-Control-Request-Headers: authorization` answers 204.
pub(crate) async fn preflight(headers: HeaderMap) -> Response {
    if headers
        .get("access-control-request-headers")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("authorization"))
    {
        return with_cors(StatusCode::NO_CONTENT.into_response());
    }
    (StatusCode::NOT_FOUND, "404 Not Found").into_response()
}

/// `json(c, body)`: CORS, `cache-control: no-store`, `pragma: no-cache`, and the server time header.
pub(crate) fn identity_json(state: &AppState, body: Value, status: StatusCode) -> Response {
    let mut response = (status, axum::Json(body)).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
        .headers_mut()
        .insert(header::PRAGMA, header::HeaderValue::from_static("no-cache"));
    if let Ok(value) = header::HeaderValue::from_str(&state.now().timestamp_millis().to_string()) {
        response
            .headers_mut()
            .insert("x-revenuecat-request-time", value);
    }
    with_cors(response)
}

/// `Codes`.
const INVALID_API_KEY: u16 = 7225;
const INVALID_AUTH_TOKEN: u16 = 7224;
const INTERNAL: u16 = 7110;
const BAD_REQUEST_PARAMS: u16 = 7226;

/// `errorResponse` for an `RCError`.
pub(crate) fn rc_error(state: &AppState, status: StatusCode, code: u16, message: &str) -> Response {
    identity_json(state, json!({ "code": code, "message": message }), status)
}

/// `guarded`'s catch: an [`IdentityError`] answered with its status and code.
pub(crate) fn error_response(state: &AppState, error: IdentityError) -> Response {
    rc_error(state, error.status, error.code, &error.message)
}

/// A refresh/revoke failure, as `RCError` would carry it.
#[derive(Debug)]
pub(crate) struct IdentityError {
    status: StatusCode,
    code: u16,
    message: String,
}

impl IdentityError {
    pub(crate) fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            code: BAD_REQUEST_PARAMS,
            message: message.into(),
        }
    }

    pub(crate) fn invalid_token(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            code: INVALID_AUTH_TOKEN,
            message: message.into(),
        }
    }

    pub(crate) fn refused(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: INVALID_AUTH_TOKEN,
            message: message.into(),
        }
    }

    pub(crate) fn unavailable(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: INTERNAL,
            message: message.into(),
        }
    }

    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: INTERNAL,
            message: message.into(),
        }
    }
}

// `isSubscriberToken`: `frat_…` or a compact JWT (shared with the SDK middleware).
use crate::sdk::sdk_auth::is_subscriber_token;

/// The calling app, from its public SDK key (`appOf`).
pub(crate) async fn app_of(
    _state: &AppState,
    client: &fr_db::Client,
    headers: &HeaderMap,
) -> Result<fr_db::models::AppRow, IdentityError> {
    let key = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .map(|value| {
            value
                .strip_prefix("Bearer ")
                .or_else(|| value.strip_prefix("bearer "))
                .unwrap_or(value)
                .trim()
                .to_owned()
        })
        .unwrap_or_default();
    if key.is_empty() || is_subscriber_token(&key) {
        return Err(IdentityError {
            status: StatusCode::UNAUTHORIZED,
            code: INVALID_API_KEY,
            message: "Sign-in needs the app's public SDK key as the bearer token.".to_owned(),
        });
    }
    match fr_db::models::app_by_public_key(client, &key).await {
        Ok(Some(app)) => Ok(app),
        Ok(None) => Err(IdentityError {
            status: StatusCode::UNAUTHORIZED,
            code: INVALID_API_KEY,
            message: "Sign-in needs the app's public SDK key as the bearer token.".to_owned(),
        }),
        Err(error) => Err(IdentityError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: INTERNAL,
            message: error.to_string(),
        }),
    }
}

/// `bodyOf`: the body must be a JSON object.
pub(crate) fn body_of(body: &[u8]) -> Result<BTreeMap<String, String>, IdentityError> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|_| IdentityError::bad_request("The body must be a JSON object."))?;
    let Some(object) = value.as_object() else {
        return Err(IdentityError::bad_request(
            "The body must be a JSON object.",
        ));
    };
    Ok(object
        .iter()
        .filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_owned())))
        .collect())
}

/// `str(v, max)`: a string of at most `max` characters.
pub(crate) fn str_of(params: &BTreeMap<String, String>, name: &str, max: usize) -> Option<String> {
    params
        .get(name)
        .filter(|value| value.chars().count() <= max)
        .cloned()
}

// ---- The identity key -------------------------------------------------------------------------

/// `identitySigner`'s HKDF: the 32-byte Ed25519 seed derived from the signing (else encryption) key.
pub(crate) fn identity_seed(state: &AppState) -> Option<[u8; 32]> {
    let root = state.identity_key_material()?.trim();
    if root.is_empty() {
        return None;
    }
    let ikm = STANDARD.decode(root).ok()?;
    if ikm.is_empty() {
        return None;
    }
    // HKDF-SHA256(salt "revenuedot", info "identity tokens v1"), 32 bytes: one expand block.
    let mut extract = HmacSha256::new_from_slice(b"revenuedot").ok()?;
    extract.update(&ikm);
    let prk = extract.finalize().into_bytes();
    let mut expand = HmacSha256::new_from_slice(&prk).ok()?;
    expand.update(b"identity tokens v1");
    expand.update(&[0x01]);
    let okm = expand.finalize().into_bytes();
    let mut seed = [0u8; 32];
    seed.copy_from_slice(&okm[..32]);
    Some(seed)
}

fn identity_signing_key(state: &AppState) -> Option<SigningKey> {
    identity_seed(state).map(|seed| SigningKey::from_bytes(&seed))
}

fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// `b64urlJson`.
fn b64url_json(value: &Value) -> String {
    b64url(&serde_json::to_vec(value).unwrap_or_default())
}

/// `kid`: the first 16 hex characters of SHA-256 over the public key's base64url.
fn key_id(public_x: &str) -> String {
    fr_db::models::sha256_hex(public_x)
        .chars()
        .take(16)
        .collect()
}

/// `signEdDsa`: a compact JWS with an Ed25519 key.
fn sign_eddsa(header: Value, payload: Value, key: &SigningKey) -> String {
    let input = format!("{}.{}", b64url_json(&header), b64url_json(&payload));
    let signature = key.sign(input.as_bytes());
    format!("{input}.{}", b64url(&signature.to_bytes()))
}

/// `identitySigner`'s public half: `(x, kid)`.
fn identity_public(state: &AppState) -> Option<(String, String)> {
    let key = identity_signing_key(state)?;
    let x = b64url(key.verifying_key().as_bytes());
    let kid = key_id(&x);
    Some((x, kid))
}

// ---- Token minting ----------------------------------------------------------------------------

/// `mint`: the access and ID tokens and the access token's row.
struct Minted {
    access_token: String,
    id_token: String,
    hash: String,
}

#[allow(clippy::too_many_arguments)]
fn mint(
    state: &AppState,
    issuer: &str,
    app_id: &str,
    app_user_id: &str,
    method: &str,
    provider_id: Option<&str>,
    scope: &str,
) -> Result<Minted, IdentityError> {
    let Some(key) = identity_signing_key(state) else {
        return Err(IdentityError::unavailable(
            "Auth needs FULLREVENUE_SIGNING_KEY or FULLREVENUE_ENCRYPTION_KEY on this server to sign \
             tokens.",
        ));
    };
    let (_, kid) = identity_public(state)
        .ok_or_else(|| IdentityError::unavailable("Auth cannot sign tokens."))?;
    let now = state.now().timestamp();
    let exp = now + SUBSCRIBER_TOKEN_TTL_SECONDS;
    let claims = json!({
        "iss": issuer,
        "sub": app_user_id,
        "aud": app_id,
        "rc.app_user_id": app_user_id,
        "amr": [method],
        "iat": now,
        "exp": exp,
    });
    let jti: String = {
        use rand::RngCore;
        let mut bytes = [0u8; 24];
        rand::thread_rng().fill_bytes(&mut bytes);
        b64url(&bytes)
    };
    let mut access_claims = claims.clone();
    access_claims["client_id"] = json!(app_id);
    access_claims["scope"] = json!(scope);
    access_claims["jti"] = json!(jti);
    let access_token = sign_eddsa(
        json!({ "alg": "EdDSA", "typ": "at+jwt", "kid": kid }),
        access_claims,
        &key,
    );
    let mut id_claims = claims;
    id_claims["auth_time"] = json!(now);
    if let Some(provider_id) = provider_id {
        id_claims["idp"] = json!(provider_id);
    }
    let id_token = sign_eddsa(
        json!({ "alg": "EdDSA", "typ": "JWT", "kid": kid }),
        id_claims,
        &key,
    );
    let hash = fr_db::models::sha256_hex(&access_token);
    Ok(Minted {
        access_token,
        id_token,
        hash,
    })
}

/// `randomHex(32)` after the prefix.
fn random_refresh() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!(
        "{REFRESH_PREFIX}{}",
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

/// The `refresh` service: a new access and ID token, rotating the refresh token.
async fn refresh(
    state: &AppState,
    client: &fr_db::Client,
    app: &fr_db::models::AppRow,
    refresh_token: &str,
    issuer: &str,
    scope: Option<&str>,
) -> Result<Value, IdentityError> {
    let now = state.now();
    let hash = fr_db::models::sha256_hex(refresh_token);
    let session = fr_db::identity::session_by_refresh(client, &hash)
        .await
        .map_err(database_error)?;
    let Some(session) = session else {
        // Reuse detection (OAuth 2.0 Security BCP §4.14): a refresh token already rotated away is a
        // replay, by a thief or by the app after a thief. Either way the session ends.
        let replayed = fr_db::identity::session_by_previous_refresh(client, &hash)
            .await
            .map_err(database_error)?;
        let ended = replayed
            .as_ref()
            .is_some_and(|replayed| replayed.app_id == app.id);
        if ended && let Some(replayed) = replayed {
            fr_db::identity::end_session(client, &replayed.id, now)
                .await
                .map_err(database_error)?;
        }
        return Err(IdentityError::invalid_token(if ended {
            "The refresh token was already used. The session has ended; sign in again."
        } else {
            "The refresh token is not valid. Sign in again."
        }));
    };
    if session.app_id != app.id || session.revoked_at.is_some() || session.expires_at <= now {
        return Err(IdentityError::invalid_token(
            "The refresh token is not valid. Sign in again.",
        ));
    }
    // A session lives only while Auth, its sign-in method and its provider are still turned on.
    let settings = fr_db::identity::auth_settings(client, &session.project_id)
        .await
        .map_err(database_error)?;
    if settings.get("enabled").and_then(Value::as_bool) != Some(true) {
        return Err(IdentityError::refused(
            "Auth is turned off for this project.",
        ));
    }
    if session.method == "anonymous"
        && settings.get("allow_anonymous").and_then(Value::as_bool) != Some(true)
    {
        return Err(IdentityError::refused(
            "Anonymous sign-in is turned off for this project.",
        ));
    }
    if let Some(provider_id) = session.provider_id.as_deref()
        && fr_db::identity::provider_enabled(client, provider_id)
            .await
            .map_err(database_error)?
            != Some(true)
    {
        return Err(IdentityError::refused(
            "The identity provider of this session is turned off. Sign in again.",
        ));
    }
    let next = random_refresh();
    let scope = scope
        .filter(|scope| !scope.is_empty())
        .unwrap_or("openid offline_access");
    // The tokens are signed before anything changes, and the rotation and the new access token
    // commit together: a refresh that fails leaves the presented token current.
    let minted = mint(
        state,
        issuer,
        &app.id,
        &session.app_user_id,
        &session.method,
        session.provider_id.as_deref(),
        scope,
    )?;
    let next_hash = fr_db::models::sha256_hex(&next);
    let rotated = fr_db::identity::rotate_refresh(
        client,
        &session.id,
        &hash,
        &next_hash,
        now + Duration::seconds(REFRESH_TTL_SECONDS),
        now,
    )
    .await
    .map_err(database_error)?;
    if !rotated {
        return Err(IdentityError::invalid_token(
            "The refresh token was already used. Sign in again.",
        ));
    }
    fr_db::identity::insert_subscriber_token(
        client,
        &fr_db::identity::NewSubscriberToken {
            hash: &minted.hash,
            project_id: &app.project_id,
            app_id: &app.id,
            app_user_id: &session.app_user_id,
            session_id: &session.id,
            expires_at: now + Duration::seconds(SUBSCRIBER_TOKEN_TTL_SECONDS),
            created_at: now,
        },
    )
    .await
    .map_err(database_error)?;
    Ok(tokens_json(&minted, &next, scope))
}

/// The token document `POST /auth/token` and `POST /auth/login` both answer.
fn tokens_json(minted: &Minted, refresh: &str, scope: &str) -> Value {
    json!({
        "access_token": minted.access_token,
        "refresh_token": refresh,
        "id_token": minted.id_token,
        "scope": scope,
        "expires_in": SUBSCRIBER_TOKEN_TTL_SECONDS,
        "token_type": "Bearer",
    })
}

/// `signIn`'s `issue`: sign the tokens for a fresh session and store the access token beside it.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn issue(
    state: &AppState,
    client: &fr_db::Client,
    app: &fr_db::models::AppRow,
    app_user_id: &str,
    method: &str,
    provider_id: Option<&str>,
    session_id: &str,
    refresh: &str,
    issuer: &str,
    scope: &str,
) -> Result<Value, IdentityError> {
    let minted = mint(
        state,
        issuer,
        &app.id,
        app_user_id,
        method,
        provider_id,
        scope,
    )?;
    fr_db::identity::insert_subscriber_token(
        client,
        &fr_db::identity::NewSubscriberToken {
            hash: &minted.hash,
            project_id: &app.project_id,
            app_id: &app.id,
            app_user_id,
            session_id,
            expires_at: state.now() + Duration::seconds(SUBSCRIBER_TOKEN_TTL_SECONDS),
            created_at: state.now(),
        },
    )
    .await
    .map_err(database_error)?;
    Ok(tokens_json(&minted, refresh, scope))
}

fn database_error(error: fr_db::models::QueryError) -> IdentityError {
    IdentityError {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        code: INTERNAL,
        message: error.to_string(),
    }
}

/// `revoke`: an unknown token is not an error (RFC 7009).
async fn revoke_token(
    client: &fr_db::Client,
    app: &fr_db::models::AppRow,
    token: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), IdentityError> {
    let hash = fr_db::models::sha256_hex(token);
    if let Some(session) = fr_db::identity::session_by_refresh(client, &hash)
        .await
        .map_err(database_error)?
        && session.app_id == app.id
    {
        fr_db::identity::end_session(client, &session.id, now)
            .await
            .map_err(database_error)?;
        return Ok(());
    }
    fr_db::identity::delete_subscriber_token(client, &hash, &app.id)
        .await
        .map_err(database_error)?;
    Ok(())
}

// ---- Handlers ---------------------------------------------------------------------------------

pub(crate) fn issuer_of(state: &AppState, headers: &HeaderMap, uri: &axum::http::Uri) -> String {
    state
        .api_url()
        .map(|url| url.trim_end_matches('/').to_owned())
        .unwrap_or_else(|| crate::offerings::request_origin(headers, uri))
}

async fn token(
    axum::extract::State(state): axum::extract::State<AppState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Bytes,
) -> Response {
    token_answer(&state, &headers, &uri, &body, true).await
}

async fn token_v1(
    axum::extract::State(state): axum::extract::State<AppState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    body: Bytes,
) -> Response {
    token_answer(&state, &headers, &uri, &body, false).await
}

async fn token_answer(
    state: &AppState,
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    body: &[u8],
    app_only: bool,
) -> Response {
    // `appOnly`: a dashboard request (no Authorization header) falls through to the dashboard
    // routes, none of which is `/auth/token`, so Hono answers its plain 404.
    if app_only && !headers.contains_key(header::AUTHORIZATION) {
        return not_found().await;
    }
    let result = async {
        let client = database(state).await.map_err(|error| IdentityError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: INTERNAL,
            message: error.message,
        })?;
        let app = app_of(state, &client, headers).await?;
        let params = body_of(body)?;
        if params.get("grant_type").map(String::as_str) != Some("refresh_token") {
            return Err(IdentityError::bad_request(
                "grant_type must be refresh_token.",
            ));
        }
        let Some(refresh_token) = str_of(&params, "refresh_token", 200) else {
            return Err(IdentityError::bad_request("refresh_token is required."));
        };
        let scope = str_of(&params, "scope", 200);
        let issuer = issuer_of(state, headers, uri);
        let tokens = refresh(
            state,
            &client,
            &app,
            &refresh_token,
            &issuer,
            scope.as_deref(),
        )
        .await?;
        Ok::<Value, IdentityError>(tokens)
    }
    .await;
    match result {
        Ok(tokens) => identity_json(state, tokens, StatusCode::OK),
        Err(error) => rc_error(state, error.status, error.code, &error.message),
    }
}

async fn revoke(
    axum::extract::State(state): axum::extract::State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    revoke_answer(&state, &headers, &body, true).await
}

async fn revoke_v1(
    axum::extract::State(state): axum::extract::State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    revoke_answer(&state, &headers, &body, false).await
}

async fn revoke_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
    app_only: bool,
) -> Response {
    if app_only && !headers.contains_key(header::AUTHORIZATION) {
        return not_found().await;
    }
    let result = async {
        let client = database(state).await.map_err(|error| IdentityError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: INTERNAL,
            message: error.message,
        })?;
        let app = app_of(state, &client, headers).await?;
        let params = body_of(body)?;
        let Some(token) = str_of(&params, "token", 20_000) else {
            return Err(IdentityError::bad_request("token is required."));
        };
        revoke_token(&client, &app, &token, state.now()).await?;
        Ok::<Value, IdentityError>(json!({}))
    }
    .await;
    match result {
        Ok(body) => identity_json(state, body, StatusCode::OK),
        Err(error) => rc_error(state, error.status, error.code, &error.message),
    }
}

/// `GET /.well-known/jwks.json`.
async fn jwks(axum::extract::State(state): axum::extract::State<AppState>) -> Response {
    let body = match identity_public(&state) {
        Some((x, kid)) => json!({
            "keys": [{
                "kty": "OKP",
                "crv": "Ed25519",
                "x": x,
                "kid": kid,
                "alg": "EdDSA",
                "use": "sig",
            }],
        }),
        None => json!({ "keys": [] }),
    };
    let mut response = axum::Json(body).into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("public, max-age=3600"),
    );
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        header::HeaderValue::from_static("*"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(signing: Option<&str>) -> AppState {
        AppState::new(None, || {
            chrono::DateTime::from_timestamp_millis(1_788_264_000_000).unwrap()
        })
        .with_signing_key(signing.unwrap_or_default())
        .unwrap_or_else(|_| AppState::new(None, chrono::Utc::now))
    }

    #[test]
    fn the_identity_seed_is_deterministic_and_none_without_a_key() {
        let key = state(Some("BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc="));
        let seed = identity_seed(&key).expect("a key derives a seed");
        assert_eq!(seed, identity_seed(&key).unwrap());
        assert!(identity_seed(&AppState::new(None, chrono::Utc::now)).is_none());
        let (x, kid) = identity_public(&key).unwrap();
        assert_eq!(x.len(), 43, "32 bytes base64url without padding");
        assert_eq!(kid.len(), 16);
    }

    #[test]
    fn a_subscriber_token_is_never_used_as_an_app_key() {
        assert!(is_subscriber_token("frat_abc"));
        assert!(is_subscriber_token("eyJhbGci.eyJzdWIi.c2ln"));
        assert!(!is_subscriber_token("rc_public_key"));
        assert!(!is_subscriber_token("sk_secret"));
    }

    #[test]
    fn minted_tokens_are_three_part_jwts_with_the_eddsa_header() {
        let key = state(Some("BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc="));
        let minted = mint(
            &key,
            "https://up.vocostar.com",
            "app_1",
            "$RCAnonymousID:abc",
            "anonymous",
            None,
            "openid offline_access",
        )
        .expect("a key signs");
        let parts: Vec<&str> = minted.access_token.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header["alg"], "EdDSA");
        assert_eq!(header["typ"], "at+jwt");
        let payload: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(payload["rc.app_user_id"], "$RCAnonymousID:abc");
        assert_eq!(payload["iss"], "https://up.vocostar.com");
        let id_parts: Vec<&str> = minted.id_token.split('.').collect();
        let id_header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(id_parts[0]).unwrap()).unwrap();
        assert_eq!(id_header["typ"], "JWT");
        assert_eq!(minted.hash.len(), 64);
    }

    #[test]
    fn refresh_tokens_are_prefixed_random_hex() {
        let token = random_refresh();
        assert!(token.starts_with("frrf_"));
        assert_eq!(token.len(), REFRESH_PREFIX.len() + 64);
        assert_ne!(token, random_refresh());
    }
}
