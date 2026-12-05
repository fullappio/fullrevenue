//! Dashboard sign-in: `GET /auth/config`, `POST /auth/login`, `POST /auth/logout`,
//! `POST /auth/logout/all` and `GET /auth/me`.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/auth.ts` (the five handlers, the error bodies and the session cookie);
//! - `apps/server/src/services/sessions.ts` (`hashPassword`/`verifyPassword`, `createSession`,
//!   `sessionUser`, `projectsForUser`, `SESSION_COOKIE`);
//! - `apps/server/src/services/account.ts` (`preferencesOf`, `twoFactorOn`, `pendingEmailChange`,
//!   `recoveryCodesLeft`);
//! - `apps/server/src/services/account-email.ts` (`issueToken` for the two-factor challenge);
//! - `apps/server/src/services/billing/plans.ts` (`accountPlanOf`).
//!
//! Wire contract:
//! - the session cookie is `fr_session`; its value is the random 32-byte id, base64 then stripped to
//!   `[A-Za-z0-9]` (at most 43 characters), stored in `sessions.id`. The TypeScript stores the raw id in the
//!   row (only `publicSessionId`, the display hash in Account → Security, is derived), so a cookie
//!   minted by either server is accepted by both. Attributes: `Max-Age=2592000; Path=/; HttpOnly;
//!   SameSite=Lax`, plus `Secure` when the request URL is https (Hono's `setCookie` order);
//! - password hashes are `pbkdf2$<iterations>$<base64 salt>$<base64 hash>` (PBKDF2-HMAC-SHA256,
//!   256-bit output, standard base64 with padding), exactly WebCrypto's `hashPassword`;
//! - errors are `{type, message}` with the TypeScript's statuses and messages; a wrong HTTP method on
//!   a known path is Hono's `404 Not Found` plain-text answer.
//!
//! Sign-up, password reset/change, email verification and change, `/auth/login/2fa`, invites,
//! `POST /auth/me`, sessions, two-factor, OAuth token listing, notifications, Stripe accounts and the
//! account sub-routes live in [`auth_account`].

mod auth_account;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, on};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chrono::Duration;
use serde_json::{Map, Value, json};
use subtle::ConstantTimeEq;

use crate::AppState;
use crate::state::{Edition, SignupMode};

/// The dashboard cookie (`SESSION_COOKIE` in `services/sessions.ts`).
pub(crate) const SESSION_COOKIE: &str = "fr_session";
/// `SESSION_DAYS = 30` in `services/sessions.ts`.
const SESSION_DAYS: i64 = 30;
/// WebCrypto on Workers caps PBKDF2 at 100,000 iterations, so both builds hash with that.
pub const PBKDF2_ITERATIONS: u32 = 100_000;
/// `randomToken`'s 32 bytes and `createSession`'s 32 bytes.
const RANDOM_BYTES: usize = 32;
/// A stored hash asking for more work than this is treated as invalid instead of tying up the request.
const MAX_ITERATIONS: u32 = 1_000_000;

/// The five dashboard routes. Each also carries Hono's answer for another method on the same path.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/auth/config",
            on(MethodFilter::GET, config).fallback(not_found),
        )
        .route(
            "/auth/login",
            on(MethodFilter::POST, login_dispatch).fallback(not_found),
        )
        .route(
            "/auth/logout",
            on(MethodFilter::POST, logout).fallback(not_found),
        )
        .route(
            "/auth/logout/all",
            on(MethodFilter::POST, logout_all).fallback(not_found),
        )
        .route(
            "/auth/me",
            on(MethodFilter::GET, me)
                .post(auth_account::update_me)
                .fallback(not_found),
        )
        .merge(auth_account::routes())
}

// ---- Password hashing -----------------------------------------------------------------------

/// `crypto.getRandomValues` failures (no entropy source): never a 500 with a stack, only this error.
#[derive(Debug)]
pub struct RandomError(getrandom::Error);

impl std::fmt::Display for RandomError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no randomness available: {}", self.0)
    }
}

impl From<getrandom::Error> for RandomError {
    fn from(error: getrandom::Error) -> Self {
        Self(error)
    }
}

/// `hashPassword(password, salt, iter)` in `services/sessions.ts`.
///
/// The salt comes from the caller so tests (and a future sign-up) can pin it; `hash_password` makes a
/// fresh 16-byte one. Format: `pbkdf2$<iter>$<b64 salt>$<b64 hash>`.
pub fn hash_password_with_salt(password: &str, salt: &[u8], iterations: u32) -> String {
    let mut output = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(password.as_bytes(), salt, iterations, &mut output);
    format!(
        "pbkdf2${iterations}${}${}",
        STANDARD.encode(salt),
        STANDARD.encode(output)
    )
}

/// `hashPassword(password)` with a fresh 16-byte salt.
pub fn hash_password(password: &str) -> Result<String, RandomError> {
    let mut salt = [0u8; 16];
    getrandom::getrandom(&mut salt)?;
    Ok(hash_password_with_salt(password, &salt, PBKDF2_ITERATIONS))
}

/// `verifyPassword(password, stored)` in `services/sessions.ts`.
///
/// The comparison is over the two base64 strings, byte for byte and in constant time, exactly like
/// the TypeScript's `diff |= a.charCodeAt(i) ^ b.charCodeAt(i)` loop. Malformed rows are a `false`,
/// never an error: no hash, iteration count or password reaches a log or an error body.
///
/// One deliberate difference: WebCrypto on Workers refuses more than 100,000 iterations, so the
/// TypeScript (on Cloud) cannot verify older self-host hashes made with 210,000. Native Rust has no
/// such cap; hashes up to [`MAX_ITERATIONS`] verify here, which keeps every existing row usable.
pub fn verify_password(password: &str, stored: &str) -> bool {
    let mut parts = stored.split('$');
    let (Some(algorithm), Some(iterations), Some(salt), Some(expected)) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if algorithm != "pbkdf2" || salt.is_empty() || expected.is_empty() {
        return false;
    }
    // `Number(iter)` on a value the TypeScript wrote; anything else cannot name a WebCrypto cost.
    let Ok(iterations) = iterations.parse::<u32>() else {
        return false;
    };
    if iterations == 0 || iterations > MAX_ITERATIONS {
        return false;
    }
    let Ok(salt) = STANDARD.decode(salt) else {
        return false;
    };
    let computed = hash_password_with_salt(password, &salt, iterations);
    let Some(computed_hash) = computed.split('$').nth(3) else {
        return false;
    };
    if computed_hash.len() != expected.len() {
        return false;
    }
    computed_hash.as_bytes().ct_eq(expected.as_bytes()).into()
}

// ---- Cookies ---------------------------------------------------------------------------------

/// `getCookie(c, "fr_session")`: the first cookie with that name, unquoted like Hono's parser.
pub(crate) fn session_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| {
            let (name, value) = pair.trim().split_once('=')?;
            (name == SESSION_COOKIE).then(|| value.trim_matches('"').to_owned())
        })
        .next()
}

/// `setCookie(c, SESSION_COOKIE, id, { httpOnly: true, sameSite: "Lax", secure, path: "/", maxAge })`,
/// in Hono's serialisation order.
pub(crate) fn session_cookie_header(value: &str, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!(
        "{SESSION_COOKIE}={value}; Max-Age={}; Path=/; HttpOnly{secure}; SameSite=Lax",
        SESSION_DAYS * 86_400
    )
}

/// `deleteCookie(c, SESSION_COOKIE, { path: "/" })`.
pub(crate) fn cleared_cookie_header() -> String {
    format!("{SESSION_COOKIE}=; Max-Age=0; Path=/")
}

/// `isHttps(c.req.url)`: the scheme the request itself reached us with.
///
/// Node's `@hono/node-server` builds `http://host/path` even behind a TLS proxy, so a self-hosted
/// TypeScript server behind nginx also sends no `Secure` attribute; an absolute `https://` URI (the
/// Workers adapter, and tests) gets it.
pub(crate) fn is_secure(uri: &Uri) -> bool {
    uri.scheme_str() == Some("https")
}

// ---- Errors ------------------------------------------------------------------------------------

/// `c.json({ type, message }, status)` from the TypeScript handlers.
#[derive(Debug)]
pub(crate) enum AuthError {
    Response {
        status: StatusCode,
        kind: &'static str,
        message: String,
    },
    /// The failure the TypeScript would let escape (a database or connection error): a generic body,
    /// logged without request data.
    Internal,
}

impl AuthError {
    pub(crate) fn new(status: StatusCode, kind: &'static str, message: impl Into<String>) -> Self {
        Self::Response {
            status,
            kind,
            message: message.into(),
        }
    }

    pub(crate) fn internal(cause: impl std::fmt::Display) -> Self {
        eprintln!("auth error: {cause}");
        Self::Internal
    }

    fn body(&self) -> Value {
        match self {
            Self::Response { kind, message, .. } => json!({ "type": kind, "message": message }),
            Self::Internal => json!({
                "type": "server_error",
                "message": "There was an internal server error.",
            }),
        }
    }

    fn status(&self) -> StatusCode {
        match self {
            Self::Response { status, .. } => *status,
            Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        (self.status(), Json(self.body())).into_response()
    }
}

impl From<fr_db::ConnectError> for AuthError {
    fn from(error: fr_db::ConnectError) -> Self {
        Self::internal(error)
    }
}

impl From<fr_db::models::QueryError> for AuthError {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::internal(error)
    }
}

impl From<RandomError> for AuthError {
    fn from(error: RandomError) -> Self {
        Self::internal(error)
    }
}

/// A failure the single sign-on module reports as a v2 error (a database or sealing problem on an
/// enforced-SSO check): never a body the person should see, so it becomes the generic 500.
impl From<crate::v2::V2Error> for AuthError {
    fn from(error: crate::v2::V2Error) -> Self {
        Self::internal(error.message)
    }
}

pub(crate) fn not_signed_in() -> AuthError {
    AuthError::new(
        StatusCode::UNAUTHORIZED,
        "authentication_error",
        "Not signed in.",
    )
}

fn invalid_credentials() -> AuthError {
    AuthError::new(
        StatusCode::UNAUTHORIZED,
        "authentication_error",
        "Email or password is incorrect.",
    )
}

/// Hono's default answer when a known path is asked for with another method.
async fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        [(header::CONTENT_TYPE, "text/plain; charset=UTF-8")],
        "404 Not Found",
    )
        .into_response()
}

// ---- Requests ----------------------------------------------------------------------------------

/// One connection for the request; `None` URL is the TypeScript's missing `db` failure.
pub(crate) async fn connect(state: &AppState) -> Result<fr_db::Client, AuthError> {
    let url = state
        .database_url()
        .ok_or_else(|| AuthError::internal("no database URL configured"))?;
    Ok(fr_db::connect(url).await?)
}

/// The body of a dashboard POST: `await c.req.json().catch(() => ({}))`, then Zod's object.
pub(crate) fn request_object(body: &[u8]) -> Map<String, Value> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

/// `z.object({ email: Email, password: z.string().min(1) })` from `routes/auth.ts`, where
/// `Email = z.string().trim().toLowerCase().email(...)`. The message is the handler's own, so only
/// the accept/refuse decision matters.
fn login_credentials(body: &[u8]) -> Option<(String, String)> {
    let map = request_object(body);
    let email = map.get("email")?.as_str()?.trim().to_lowercase();
    let password = map.get("password")?.as_str()?;
    if password.is_empty() || !zod_email_valid(&email) {
        return None;
    }
    Some((email, password.to_owned()))
}

/// Zod 3.25's `emailRegex` (`packages/dashboard/node_modules/zod/v3/types.js`), ASCII only:
/// `/^(?!\.)(?!.*\.\.)([A-Z0-9_'+\-\.]*)[A-Z0-9_+-]@([A-Z0-9][A-Z0-9\-]*\.)+[A-Z]{2,}$/i`.
pub(crate) fn zod_email_valid(value: &str) -> bool {
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    if domain.contains('@') {
        return false;
    }
    let local_ok = !local.is_empty()
        && !local.starts_with('.')
        && !local.contains("..")
        && local
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '\'' | '+' | '-' | '.'))
        && local
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'));
    if !local_ok {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let (last, rest) = labels.split_last().expect("at least two labels");
    if last.len() < 2 || !last.chars().all(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    rest.iter().all(|label| {
        !label.is_empty()
            && label
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric())
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// `clientIp(...)`: the edge header, then the first `X-Forwarded-For` value, then `X-Real-IP`; an
/// unknown or empty answer is stored as null, exactly like `sessions.ip`.
pub(crate) fn client_ip(headers: &HeaderMap) -> Option<String> {
    let value = if let Some(value) = headers.get("cf-connecting-ip") {
        Some(value.to_str().unwrap_or("").to_owned())
    } else if let Some(value) = headers.get("x-forwarded-for") {
        value
            .to_str()
            .ok()
            .map(|value| value.split(',').next().unwrap_or("").trim().to_owned())
    } else {
        headers
            .get("x-real-ip")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    value
        .filter(|value| !value.is_empty() && value != "unknown")
        .map(|value| value.chars().take(64).collect())
}

/// `meta.userAgent?.slice(0, 400) ?? null`.
pub(crate) fn user_agent(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.chars().take(400).collect())
}

/// A 32-byte random id, base64 (standard, padded) then stripped to `[A-Za-z0-9]`: the `sessions.id`
/// and cookie value of `createSession` (43 characters before `+` and `/` are removed, so 1 to 43).
pub(crate) fn new_session_id() -> Result<String, RandomError> {
    let mut bytes = [0u8; RANDOM_BYTES];
    getrandom::getrandom(&mut bytes)?;
    Ok(STANDARD
        .encode(bytes)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect())
}

/// `randomToken()` in `services/account-email.ts`: 32 bytes, base64url, no padding.
pub(crate) fn new_token() -> Result<String, RandomError> {
    let mut bytes = [0u8; RANDOM_BYTES];
    getrandom::getrandom(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

// ---- Handlers ----------------------------------------------------------------------------------

/// `GET /auth/config`: what the sign-in pages need before showing a form.
async fn config(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match config_body(&state, &headers).await {
        Ok(body) => Json(body).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn config_body(state: &AppState, headers: &HeaderMap) -> Result<Value, AuthError> {
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;

    let signed_in = match session_cookie(headers) {
        Some(session_id) => {
            let user = fr_db::auth::session_user(&client, &session_id, now).await?;
            if user.is_some() {
                fr_db::auth::touch_session(&client, &session_id, now).await?;
            }
            user.is_some()
        }
        None => false,
    };

    // Self-hosted servers default to one owner account; the cloud edition takes sign-ups from anyone.
    let signup = if state.edition() == Edition::Cloud || state.signup() == SignupMode::Open {
        true
    } else {
        fr_db::auth::users_count(&client).await? == 0
    };

    // An enterprise extension adds `sso` only when it offers single sign-on (`config()` in
    // `ee/server/index.ts`); the open-source build has none, and the dashboard treats `false` and
    // absent the same.
    let sso = state
        .enterprise()
        .is_some_and(|enterprise| enterprise.enabled() && enterprise.has_feature("sso"));
    Ok(json!({
        "edition": state.edition().as_str(),
        "signup": if signup { "open" } else { "closed" },
        "signed_in": signed_in,
        "sso": sso,
    }))
}

/// `POST /auth/login`: email and password, then a session cookie (or a two-factor challenge).
/// `appOnly(login)`: an app that sends its public SDK key signs in through the SDK's token login;
/// the dashboard's own form never sends `Authorization` and keeps the password handler.
async fn login_dispatch(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    if headers.contains_key(axum::http::header::AUTHORIZATION) {
        return crate::identity::identity_login::login(State(state), headers, uri, body).await;
    }
    login(State(state), headers, uri, body).await
}

async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match login_result(&state, &headers, &uri, &body).await {
        Ok((status, body, cookie)) => json_answer(status, body, cookie),
        Err(error) => error.into_response(),
    }
}

async fn login_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<(StatusCode, Value, Option<String>), AuthError> {
    let Some((email, password)) = login_credentials(body) else {
        return Ok((
            StatusCode::BAD_REQUEST,
            json!({ "type": "invalid_request", "message": "Enter your email and password." }),
            None,
        ));
    };

    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    // Enforced single sign-on: an address on a domain the organization verified (and whose plan
    // includes SSO, with an enabled connection) cannot sign in with a password, except that
    // organization's active owners (break-glass).
    if let Some(refusal) = crate::sso::password_refusal(&client, state, &email).await? {
        return Ok((
            StatusCode::FORBIDDEN,
            json!({
                "type": "sso_required",
                "message": refusal.message,
                "sso_url": refusal.sso_url,
            }),
            None,
        ));
    }
    let Some(user) = fr_db::auth::user_by_email(&client, &email).await? else {
        return Err(invalid_credentials());
    };
    let Some(stored) = user.password_hash.as_deref() else {
        // `if (!u?.passwordHash || !(await verifyPassword(...))) return null;`: no hash, no work.
        return Err(invalid_credentials());
    };
    if !verify_password(&password, stored) {
        return Err(invalid_credentials());
    }

    // Two-factor on: no session yet. The browser finishes with POST /auth/login/2fa and the challenge
    // (the check itself is the next block; the row and the shape are the TypeScript's).
    if user.totp_enabled_at.is_some() && user.totp_secret.is_some() {
        let challenge = new_token()?;
        let hash = fr_db::models::sha256_hex(&challenge);
        fr_db::auth::insert_auth_token(
            &client,
            &hash,
            "two_factor",
            &user.id,
            &user.email,
            now,
            now + Duration::minutes(10),
        )
        .await?;
        return Ok((
            StatusCode::OK,
            json!({
                "ok": false,
                "two_factor_required": true,
                "challenge": challenge,
                "methods": ["totp", "recovery_code"],
                "message": "Enter the 6-digit code from your authenticator app, or a recovery code.",
            }),
            None,
        ));
    }

    let session_id = new_session_id()?;
    fr_db::auth::create_session(
        &client,
        fr_db::auth::NewSession {
            id: &session_id,
            user_id: &user.id,
            now,
            expires_at: now + Duration::days(SESSION_DAYS),
            user_agent: user_agent(headers).as_deref(),
            ip: client_ip(headers).as_deref(),
            method: "password",
        },
    )
    .await?;

    Ok((
        StatusCode::OK,
        json!({ "ok": true }),
        Some(session_cookie_header(&session_id, is_secure(uri))),
    ))
}

/// `GET /auth/me`: the profile, the account flags and the projects, exactly as the dashboard decodes
/// them (`Me` in `apps/dashboard/src/components/Shell.tsx` and `apps/dashboard-rust/src/api.rs`).
async fn me(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match me_body(&state, &headers).await {
        Ok(body) => Json(body).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn me_body(state: &AppState, headers: &HeaderMap) -> Result<Value, AuthError> {
    // A signed-out browser gets its 401 without a database round trip, like `me(c)` returning null
    // before `sessionUser` is reached.
    let session_id = session_cookie(headers).ok_or_else(not_signed_in)?;
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = fr_db::auth::session_user(&client, &session_id, now)
        .await?
        .ok_or_else(not_signed_in)?;
    fr_db::auth::touch_session(&client, &session_id, now).await?;

    let projects = fr_db::auth::projects_for_user(&client, &user.id).await?;
    let pending_email =
        fr_db::auth::pending_email_change(&client, &user.id, &user.email, now).await?;
    let two_factor_on = user.totp_enabled_at.is_some() && user.totp_secret.is_some();
    let recovery_codes_left = if two_factor_on {
        fr_db::auth::recovery_codes_left(&client, &user.id).await?
    } else {
        0
    };

    let edition = state.edition();
    let plan = match edition {
        Edition::Cloud => account_plan_of(&user.plan).to_owned(),
        Edition::SelfHosted => user.plan.clone(),
    };
    let billing_status = match edition {
        Edition::Cloud => Some(
            fr_db::auth::billing_status(&client, &user.id)
                .await?
                .unwrap_or_else(|| "none".to_owned()),
        ),
        Edition::SelfHosted => None,
    };

    // The loaded enterprise extension adds `me`'s document (`enterpriseExtension(...).me` in
    // `ee/server/index.ts`): the licence (or the person's Cloud plan) and the organizations they
    // belong to. Absent when no extension is loaded, exactly like the TypeScript.
    let enterprise = match state.enterprise() {
        None => None,
        Some(ee) => {
            let mut status = crate::ee::status_json(&client, ee, &user.id).await?;
            let organizations = if ee.enabled() && ee.has_feature("organizations") {
                fr_db::ee::organizations_for_user(&client, &user.id)
                    .await?
                    .into_iter()
                    .map(|(org, role)| json!({ "id": org.id, "name": org.name, "role": role }))
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            if let Value::Object(object) = &mut status {
                // `statusFor` is nested without the `object` key `GET /v2/enterprise` adds.
                object.remove("object");
                object.insert("organizations".to_owned(), json!(organizations));
            }
            Some(status)
        }
    };

    let projects: Vec<Value> = projects
        .iter()
        .map(|project| {
            json!({
                "id": project.id,
                "name": project.name,
                "role": project.role,
                // Drizzle's key is `createdAt`; `c.json` serialises the Date with `toISOString()`.
                "createdAt": fr_core::dates::format_iso_ms(project.created_at),
            })
        })
        .collect();

    let mut body = json!({
        "user": {
            "id": user.id,
            "email": user.email,
            "name": user.name,
            "email_verified": user.email_verified_at.is_some(),
            "alert_emails": user.alert_emails,
            "integration_alert_emails": user.integration_alert_emails,
            "insights_emails": user.insights_emails,
            "product_emails": user.product_emails,
            "time_zone": user.time_zone,
            "journey_path": user.journey_path,
            "preferences": {
                "theme": user.theme,
                "tint": user.tint,
                "week_start": user.week_start,
                "display_currency": user.display_currency,
            },
            "has_password": user.password_hash.is_some(),
            "two_factor": {
                "enabled": two_factor_on,
                "enabled_at": user.totp_enabled_at.map(|at| at.timestamp_millis()),
                "recovery_codes_left": recovery_codes_left,
            },
            "pending_email": pending_email.map(|(email, expires_at)| json!({
                "email": email,
                "expires_at": expires_at.timestamp_millis(),
            })),
            "password_changed_at": user.password_changed_at.map(|at| at.timestamp_millis()),
            "created_at": user.created_at.timestamp_millis(),
        },
        "account": {
            "edition": edition.as_str(),
            "plan": plan,
            // Stripe billing and the go-live gate are not in the Rust server yet: self-hosted servers
            // have no plan and never gate, so these are the self-hosted answers on both editions
            // until billing lands (a recorded gap for Cloud).
            "billing_ready": false,
            "gate": { "stage": "off", "live_at": null, "grace_ends_at": null },
            "project_gates": {},
            "billing_status": billing_status,
            "email_verification_required": edition == Edition::Cloud
                && user.email_verified_at.is_none(),
            "features": {
                // `stripe_connect` is always true in `routes/auth.ts` (Account → General lists the
                // connected accounts from the database; it is not the Connect platform's key check).
                "stripe_connect": true,
                "benchmarks": state.benchmarks_enabled(),
                "insights_digest": state.insights_digest_enabled(),
            },
        },
        "projects": projects,
    });
    if let Some(enterprise) = enterprise {
        body["enterprise"] = enterprise;
    }
    Ok(body)
}

/// `accountPlanOf(plan)` in `services/billing/plans.ts`.
fn account_plan_of(plan: &str) -> &'static str {
    match plan {
        "pro" | "standard" => "pro",
        "enterprise" => "enterprise",
        _ => "none",
    }
}

/// `POST /auth/logout`: ends this browser's session if it has one, and always clears the cookie.
async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match logout_result(&state, &headers).await {
        Ok(cookie) => json_answer(StatusCode::OK, json!({ "ok": true }), Some(cookie)),
        Err(error) => error.into_response(),
    }
}

async fn logout_result(state: &AppState, headers: &HeaderMap) -> Result<String, AuthError> {
    if let Some(session_id) = session_cookie(headers) {
        let client = connect(state).await?;
        fr_db::auth::delete_session(&client, &session_id).await?;
    }
    Ok(cleared_cookie_header())
}

/// `POST /auth/logout/all`: every browser of this user, this one included.
async fn logout_all(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match logout_all_result(&state, &headers).await {
        Ok((revoked, cookie)) => json_answer(
            StatusCode::OK,
            json!({ "ok": true, "sessions_revoked": revoked }),
            Some(cookie),
        ),
        Err(error) => error.into_response(),
    }
}

async fn logout_all_result(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(u64, String), AuthError> {
    let site = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok());
    if matches!(site, Some("cross-site" | "same-site")) {
        return Err(AuthError::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Dashboard requests must come from the dashboard.",
        ));
    }

    let session_id = session_cookie(headers).ok_or_else(not_signed_in)?;
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = fr_db::auth::session_user(&client, &session_id, now)
        .await?
        .ok_or_else(not_signed_in)?;
    let revoked = fr_db::auth::delete_sessions_for_user(&client, &user.id).await?;
    Ok((revoked, cleared_cookie_header()))
}

/// A JSON body with an optional `Set-Cookie` header.
pub(crate) fn json_answer(status: StatusCode, body: Value, cookie: Option<String>) -> Response {
    let mut response = (status, Json(body)).into_response();
    if let Some(cookie) = cookie
        && let Ok(value) = HeaderValue::from_str(&cookie)
    {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Produced by the TypeScript `hashPassword("e2e-password-1", salt = 0x00..0x0f, 100_000)` with
    /// Node 24's WebCrypto: the format every existing `users.password_hash` row uses.
    const TS_VECTOR: &str =
        "pbkdf2$100000$AAECAwQFBgcICQoLDA0ODw==$YZD1aGdRMKf5iQwEyzhKA5xkk0zoj8dwvWiSScbdJas=";

    #[test]
    fn verifies_a_typescript_hash() {
        assert!(verify_password("e2e-password-1", TS_VECTOR));
        assert!(!verify_password("e2e-password-2", TS_VECTOR));
        assert!(!verify_password("", TS_VECTOR));
    }

    #[test]
    fn refuses_malformed_hashes_without_work() {
        for stored in [
            "",
            "pbkdf2",
            "pbkdf2$100000$c2FsdA==",
            "argon2$100000$c2FsdA==$aGFzaA==",
            "pbkdf2$abc$c2FsdA==$aGFzaA==",
            "pbkdf2$0$c2FsdA==$aGFzaA==",
            "pbkdf2$2000000$c2FsdA==$aGFzaA==",
            "pbkdf2$100000$$aGFzaA==",
            "pbkdf2$100000$c2FsdA==$",
            "pbkdf2$100000$not base64!$aGFzaA==",
        ] {
            assert!(!verify_password("anything", stored), "{stored:?}");
        }
    }

    #[test]
    fn hashes_round_trip_in_the_typescript_format() {
        let hash = hash_password_with_salt("correct horse", &[7u8; 16], PBKDF2_ITERATIONS);
        let parts: Vec<&str> = hash.split('$').collect();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0], "pbkdf2");
        assert_eq!(parts[1], "100000");
        assert_eq!(parts[2], STANDARD.encode([7u8; 16]));
        assert_eq!(STANDARD.decode(parts[3]).unwrap().len(), 32);
        assert!(verify_password("correct horse", &hash));
        assert!(!verify_password("correct hors", &hash));
    }

    #[test]
    fn accepts_the_zod_email_language() {
        for email in [
            "e2e@fullrevenue.test",
            "a.b+c@sub.example.co",
            "o'hara+tag@example.com",
            "A_B-c@example.io",
        ] {
            assert!(zod_email_valid(email), "{email}");
        }
        for email in [
            "",
            "e2e",
            "@example.com",
            ".dot@example.com",
            "two..dots@example.com",
            "dot.@example.com",
            "spaces in@example.com",
            "a@b",
            "a@-example.com",
            "a@example.c",
            "a@example.123",
            "a@@example.com",
        ] {
            assert!(!zod_email_valid(email), "{email}");
        }
    }

    #[test]
    fn session_ids_are_short_alphanumeric_strings() {
        // 32 bytes are 43 base64 characters plus padding; `replace(/[^a-zA-Z0-9]/g, "")` also drops
        // a `+` or `/` inside them, so the TypeScript id is 1..=43 characters, not always 43.
        for _ in 0..20 {
            let id = new_session_id().unwrap();
            assert!((1..=43).contains(&id.len()), "{id}");
            assert!(id.chars().all(|c| c.is_ascii_alphanumeric()), "{id}");
        }
        assert_ne!(new_session_id().unwrap(), new_session_id().unwrap());
    }

    #[test]
    fn cookie_attributes_match_hono() {
        assert_eq!(
            session_cookie_header("abc123", false),
            "fr_session=abc123; Max-Age=2592000; Path=/; HttpOnly; SameSite=Lax"
        );
        assert_eq!(
            session_cookie_header("abc123", true),
            "fr_session=abc123; Max-Age=2592000; Path=/; HttpOnly; Secure; SameSite=Lax"
        );
        assert_eq!(cleared_cookie_header(), "fr_session=; Max-Age=0; Path=/");
    }

    #[test]
    fn reads_the_first_session_cookie() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            "theme=dark; fr_session=abc123; other=1".parse().unwrap(),
        );
        assert_eq!(session_cookie(&headers).as_deref(), Some("abc123"));
        let mut quoted = HeaderMap::new();
        quoted.insert(header::COOKIE, "fr_session=\"abc123\"".parse().unwrap());
        assert_eq!(session_cookie(&quoted).as_deref(), Some("abc123"));
        let mut other = HeaderMap::new();
        other.insert(header::COOKIE, "theme=dark".parse().unwrap());
        assert_eq!(session_cookie(&other), None);
    }

    #[test]
    fn client_ip_matches_the_typescript_precedence() {
        let mut headers = HeaderMap::new();
        assert_eq!(client_ip(&headers), None);
        headers.insert("cf-connecting-ip", "203.0.113.4".parse().unwrap());
        headers.insert("x-forwarded-for", "198.51.100.1, 10.0.0.1".parse().unwrap());
        assert_eq!(client_ip(&headers).as_deref(), Some("203.0.113.4"));
        headers.remove("cf-connecting-ip");
        assert_eq!(client_ip(&headers).as_deref(), Some("198.51.100.1"));
        headers.insert("x-forwarded-for", "unknown".parse().unwrap());
        assert_eq!(client_ip(&headers), None);
    }

    #[test]
    fn secure_only_on_an_https_url() {
        assert!(is_secure(
            &"https://up.vocostar.com/auth/login".parse().unwrap()
        ));
        assert!(!is_secure(&"/auth/login".parse().unwrap()));
        assert!(!is_secure(
            &"http://localhost:8080/auth/login".parse().unwrap()
        ));
    }

    #[test]
    fn login_body_matches_the_zod_schema() {
        assert_eq!(
            login_credentials(
                br#"{"email":"  E2E@FullRevenue.Test ","password":"e2e-password-1"}"#
            ),
            Some((
                "e2e@fullrevenue.test".to_owned(),
                "e2e-password-1".to_owned()
            ))
        );
        for body in [
            b"".as_slice(),
            b"not json",
            b"null",
            b"[]",
            br#"{"email":"e2e@fullrevenue.test"}"#,
            br#"{"password":"x"}"#,
            br#"{"email":"e2e@fullrevenue.test","password":""}"#,
            br#"{"email":"e2e","password":"x"}"#,
            br#"{"email":1,"password":"x"}"#,
            br#"{"email":"e2e@fullrevenue.test","password":1}"#,
        ] {
            assert_eq!(login_credentials(body), None, "{body:?}");
        }
    }

    #[test]
    fn plan_names_follow_account_plan_of() {
        assert_eq!(account_plan_of("pro"), "pro");
        assert_eq!(account_plan_of("standard"), "pro");
        assert_eq!(account_plan_of("enterprise"), "enterprise");
        assert_eq!(account_plan_of("none"), "none");
        assert_eq!(account_plan_of("free"), "none");
    }
}
