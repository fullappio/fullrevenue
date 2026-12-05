//! Account and authentication endpoints of `apps/server/src/routes/auth.ts`,
//! `routes/account.ts` and the account side of `routes/oauth.ts`.
//!
//! Ported handlers: sign-up, the second sign-in step, password reset/change, email verification and
//! change, invites (lookup, accept and the dashboard create), two-factor setup/enable/disable and
//! recovery codes, sessions, OAuth token listing/revocation, account projects, account deletion,
//! notification preferences and the one-click unsubscribe/feedback links, Stripe accounts and the
//! display exchange rate.
//!
//! Wire contract: every body and status is the TypeScript's. The session cookie is read and written
//! by the existing [`crate::auth`] helpers; passwords use its PBKDF2; the two-factor check uses the
//! same `users.totp_last_step` guard and `two_factor_recovery_codes` rows.
//!
//! Not ported here (recorded as a gap): `/oauth/authorize`, `/oauth/token`, `/oauth/register` and the
//! discovery document (the MCP authorization server), and the enterprise `beforeAccountDelete` and
//! `passwordPolicy` extension hooks (single sign-on's `password_refusal` is used for the latter).

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, on};
use axum::{Json, Router};
use chrono::{DateTime, Duration, Utc};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::auth::{
    AuthError, cleared_cookie_header, client_ip, connect, hash_password, json_answer,
    new_session_id, new_token, not_signed_in, request_object, session_cookie,
    session_cookie_header, user_agent, verify_password, zod_email_valid,
};
use crate::state::Edition;
use fr_db::Executor;
use fr_db::account as db;

const MINUTE: i64 = 60_000;

/// Password reset: requests per IP per 15 minutes, emails per address per hour.
const RESET_LIMITS: (i64, i64, i64, i64) = (5, 15 * MINUTE, 3, 60 * MINUTE);
/// Verification resends per user per hour.
const RESEND_LIMIT: (i64, i64) = (5, 60 * MINUTE);
/// Code attempts per user (sign-in and settings together).
const CODES_PER_USER: (i64, i64) = (10, 15 * MINUTE);
/// Attempts per sign-in challenge.
const PER_CHALLENGE: (i64, i64) = (5, 10 * MINUTE);
/// Current-password checks per user.
const PASSWORD_CHECKS: (i64, i64) = (10, 15 * MINUTE);
/// Email change requests per user.
const EMAIL_CHANGES: (i64, i64) = (5, 60 * MINUTE);

const FORGOT_ANSWER: &str = "If an account uses this email, we sent it a link to reset the password. The link expires in 1 hour.";
const TOKEN_INVALID: &str = "This link is not valid. Ask for a new one.";
const TOKEN_EXPIRED: &str = "This link has expired. Ask for a new one.";
const TOKEN_USED: &str = "This link was already used. Ask for a new one if you still need it.";
const LINK_INVALID: &str = "This link is not valid. Ask for a new one from Account settings.";
const LINK_EXPIRED: &str = "This link has expired. Change your email again from Account settings.";
const LINK_USED: &str = "This link was already used.";

/// `CURRENCIES` in `routes/v2/charts.ts`.
const DISPLAY_CURRENCIES: &[&str] = &[
    "USD", "EUR", "GBP", "AUD", "CAD", "JPY", "BRL", "KRW", "CNY", "MXN", "SEK", "PLN", "NZD",
    "CHF",
];

const UNSUBSCRIBE_COLUMNS: &[(&str, &str)] = &[
    ("weekly_summary", "weekly_summary"),
    ("experiment_enough_data", "experiment_results"),
    ("experiment_ended", "experiment_results"),
    ("revenue_anomaly", "anomaly_alerts"),
];

/// The new account routes. `/auth/me` POST lives on the existing `/auth/me` route in [`crate::auth`].
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/auth/signup",
            on(MethodFilter::POST, signup).fallback(not_found),
        )
        .route(
            "/auth/login/2fa",
            on(MethodFilter::POST, login_two_factor).fallback(not_found),
        )
        .route(
            "/auth/password/forgot",
            on(MethodFilter::POST, password_forgot).fallback(not_found),
        )
        .route(
            "/auth/password/check",
            on(MethodFilter::POST, password_check).fallback(not_found),
        )
        .route(
            "/auth/password/reset",
            on(MethodFilter::POST, password_reset).fallback(not_found),
        )
        .route(
            "/auth/password/change",
            on(MethodFilter::POST, password_change).fallback(not_found),
        )
        .route(
            "/auth/email/verify",
            on(MethodFilter::POST, email_verify).fallback(not_found),
        )
        .route(
            "/auth/email/verify/resend",
            on(MethodFilter::POST, email_verify_resend).fallback(not_found),
        )
        .route(
            "/auth/email/change",
            on(MethodFilter::POST, email_change_request)
                .delete(email_change_cancel)
                .fallback(not_found),
        )
        .route(
            "/auth/email/change/confirm",
            on(MethodFilter::POST, email_change_confirm).fallback(not_found),
        )
        .route(
            "/auth/invites/{token}",
            on(MethodFilter::GET, invite_show).fallback(not_found),
        )
        .route(
            "/auth/invites/{token}/accept",
            on(MethodFilter::POST, invite_accept).fallback(not_found),
        )
        .route(
            "/auth/sessions",
            on(MethodFilter::GET, sessions_list).fallback(not_found),
        )
        .route(
            "/auth/sessions/revoke_others",
            on(MethodFilter::POST, sessions_revoke_others).fallback(not_found),
        )
        .route(
            "/auth/sessions/{id}",
            on(MethodFilter::DELETE, session_revoke).fallback(not_found),
        )
        .route(
            "/auth/2fa/setup",
            on(MethodFilter::POST, two_factor_setup).fallback(not_found),
        )
        .route(
            "/auth/2fa/enable",
            on(MethodFilter::POST, two_factor_enable).fallback(not_found),
        )
        .route(
            "/auth/2fa/disable",
            on(MethodFilter::POST, two_factor_disable).fallback(not_found),
        )
        .route(
            "/auth/2fa/recovery_codes",
            on(MethodFilter::POST, two_factor_recovery_codes).fallback(not_found),
        )
        .route(
            "/auth/oauth_tokens",
            on(MethodFilter::GET, oauth_tokens).fallback(not_found),
        )
        .route(
            "/auth/oauth_tokens/{id}",
            on(MethodFilter::DELETE, oauth_token_revoke).fallback(not_found),
        )
        .route(
            "/auth/account/projects",
            on(MethodFilter::GET, account_projects).fallback(not_found),
        )
        .route(
            "/auth/account/delete",
            on(MethodFilter::GET, account_delete_preview)
                .post(account_delete)
                .fallback(not_found),
        )
        .route(
            "/auth/notifications",
            on(MethodFilter::GET, notifications).fallback(not_found),
        )
        .route(
            "/auth/notifications/unsubscribe/{token}",
            on(MethodFilter::GET, notification_unsubscribe_show)
                .post(notification_unsubscribe)
                .fallback(not_found),
        )
        .route(
            "/auth/notifications/{project_id}",
            on(MethodFilter::PUT, notifications_update).fallback(not_found),
        )
        .route(
            "/auth/journeys/unsubscribe/{token}",
            on(MethodFilter::GET, journey_unsubscribe_show)
                .post(journey_unsubscribe)
                .fallback(not_found),
        )
        .route(
            "/auth/journeys/path/{token}",
            on(MethodFilter::GET, journey_path_show)
                .post(journey_path)
                .fallback(not_found),
        )
        .route(
            "/auth/journeys/feedback/{token}",
            on(MethodFilter::GET, journey_feedback_show)
                .post(journey_feedback)
                .fallback(not_found),
        )
        .route(
            "/auth/stripe_accounts",
            on(MethodFilter::GET, stripe_accounts).fallback(not_found),
        )
        .route("/auth/fx", on(MethodFilter::GET, fx).fallback(not_found))
}

// ---- Errors ----------------------------------------------------------------------------------

/// The account handlers' error body: `{type, message, ...extra}` (the v2 routes use `V2Error`).
#[derive(Debug)]
enum ApiError {
    Response { status: StatusCode, body: Value },
    Internal,
}

impl ApiError {
    fn new(status: StatusCode, kind: &str, message: impl Into<String>) -> Self {
        Self::Response {
            status,
            body: json!({ "type": kind, "message": message.into() }),
        }
    }

    fn with(status: StatusCode, kind: &str, message: impl Into<String>, extra: Value) -> Self {
        let mut body = json!({ "type": kind, "message": message.into() });
        if let (Value::Object(body), Value::Object(extra)) = (&mut body, extra) {
            for (key, value) in extra {
                body.insert(key, value);
            }
        }
        Self::Response { status, body }
    }

    fn internal(cause: impl std::fmt::Display) -> Self {
        eprintln!("account error: {cause}");
        Self::Internal
    }

    fn body_value(&self) -> Value {
        match self {
            Self::Response { body, .. } => body.clone(),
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

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status(), Json(self.body_value())).into_response()
    }
}

impl From<fr_db::DbError> for ApiError {
    fn from(error: fr_db::DbError) -> Self {
        Self::internal(error)
    }
}

impl From<fr_db::models::QueryError> for ApiError {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::internal(error)
    }
}

impl From<fr_db::ConnectError> for ApiError {
    fn from(error: fr_db::ConnectError) -> Self {
        Self::internal(error)
    }
}

impl From<AuthError> for ApiError {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::Response {
                status,
                kind,
                message,
            } => Self::new(status, kind, message),
            AuthError::Internal => Self::Internal,
        }
    }
}

impl From<crate::v2::V2Error> for ApiError {
    fn from(error: crate::v2::V2Error) -> Self {
        Self::Response {
            status: error.status,
            body: error.body(),
        }
    }
}

impl From<fr_secrets::SecretError> for ApiError {
    fn from(error: fr_secrets::SecretError) -> Self {
        Self::internal(error)
    }
}

impl From<crate::auth::RandomError> for ApiError {
    fn from(error: crate::auth::RandomError) -> Self {
        Self::internal(error)
    }
}

fn bad(message: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "invalid_request", message)
}

fn sso_required(refusal: &crate::sso::PasswordRefusal) -> ApiError {
    ApiError::with(
        StatusCode::FORBIDDEN,
        "sso_required",
        &refusal.message,
        json!({ "sso_url": refusal.sso_url }),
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

type Answer = (StatusCode, Value, Option<String>);

fn finish(result: Result<Answer, ApiError>) -> Response {
    match result {
        Ok((status, body, cookie)) => json_answer(status, body, cookie),
        Err(error) => error.into_response(),
    }
}

fn ok(body: Value) -> Answer {
    (StatusCode::OK, body, None)
}

// ---- Request helpers -------------------------------------------------------------------------

/// `await c.req.json().catch(() => ({}))` as a JSON object.
fn object(body: &[u8]) -> Map<String, Value> {
    request_object(body)
}

/// `z.string().trim().toLowerCase()`.
fn norm_email(value: &str) -> String {
    value.trim().to_lowercase()
}

/// The first Zod message of the fields this slice validates.
fn email_field(map: &Map<String, Value>) -> Result<String, String> {
    let Some(value) = map.get("email") else {
        return Err("Required".to_owned());
    };
    let Some(value) = value.as_str() else {
        return Err("Expected string, received number".to_owned());
    };
    let email = norm_email(value);
    if !zod_email_valid(&email) {
        return Err("Enter a valid email address.".to_owned());
    }
    Ok(email)
}

fn password_value(value: Option<&Value>) -> Result<String, String> {
    let Some(value) = value.and_then(Value::as_str) else {
        return Err("Required".to_owned());
    };
    if value.chars().count() < 8 {
        return Err("Use at least 8 characters for your password.".to_owned());
    }
    if value.chars().count() > 200 {
        return Err("Use at most 200 characters for your password.".to_owned());
    }
    Ok(value.to_owned())
}

/// `requestOrigin(c.req.url, header)`: X-Forwarded-Host / -Proto first, else the request's origin.
fn request_origin(uri: &Uri, headers: &HeaderMap) -> String {
    let forwarded_host = headers
        .get("x-forwarded-host")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(host) = forwarded_host else {
        return origin_of(uri);
    };
    let forwarded_proto = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .map(str::to_lowercase)
        .filter(|value| !value.is_empty());
    let hostname = host.split(':').next().unwrap_or(host);
    let loopback =
        hostname == "localhost" || hostname.ends_with(".localhost") || hostname.starts_with("127.");
    let scheme = match forwarded_proto.as_deref() {
        Some("http") => "http",
        Some(_) => "https",
        None if uri.scheme_str() == Some("http") && loopback => "http",
        None => "https",
    };
    format!("{scheme}://{host}")
}

fn origin_of(uri: &Uri) -> String {
    let scheme = uri.scheme_str().unwrap_or("http");
    let host = uri
        .authority()
        .map(|authority| authority.as_str())
        .unwrap_or("localhost");
    format!("{scheme}://{host}")
}

/// `linkBase(deps, origin)`: `FULLREVENUE_PUBLIC_URL`, else the request origin, no trailing slash.
fn link_base(state: &AppState, origin: &str) -> String {
    state
        .public_url()
        .map(str::to_owned)
        .unwrap_or_else(|| origin.to_owned())
        .trim_end_matches('/')
        .to_owned()
}

fn has_dashboard_origin(headers: &HeaderMap) -> bool {
    !matches!(
        headers
            .get("sec-fetch-site")
            .and_then(|value| value.to_str().ok()),
        Some("cross-site" | "same-site")
    )
}

/// The signed-in user of the request's session cookie, or the 401 (`sessionUser`).
async fn current_user(
    _state: &AppState,
    client: &fr_db::Client,
    headers: &HeaderMap,
    now: DateTime<Utc>,
) -> Result<fr_db::auth::UserRow, ApiError> {
    let session = session_cookie(headers).ok_or_else(|| ApiError::from(not_signed_in()))?;
    let user = fr_db::auth::session_user(client, &session, now)
        .await?
        .ok_or_else(|| ApiError::from(not_signed_in()))?;
    fr_db::auth::touch_session(client, &session, now).await?;
    Ok(user)
}

/// The session id, or the 401.
fn session_id(headers: &HeaderMap) -> Result<String, ApiError> {
    session_cookie(headers).ok_or_else(|| ApiError::from(not_signed_in()))
}

/// `publicSessionId`: SHA-256 of `session:<id>`, the first 12 bytes in hex.
fn public_session_id(session_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("session:{session_id}").as_bytes());
    digest[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The 12-byte session hash without allocating per byte twice.
fn public_session_id_of(id: &str) -> String {
    public_session_id(id)
}

fn is_unique(error: &fr_db::models::QueryError) -> bool {
    fr_db::models::is_unique_violation(error)
}

/// `describeAgent`: "Chrome on macOS" from a user agent.
fn describe_agent(value: Option<&str>) -> (String, String) {
    let text = value.unwrap_or("");
    let browser = if text.contains("Edg/") {
        "Edge"
    } else if text.contains("OPR/") || text.contains("Opera") {
        "Opera"
    } else if text.contains("Firefox/") {
        "Firefox"
    } else if text.contains("Chrome/") || text.contains("CriOS/") {
        "Chrome"
    } else if text.contains("Safari/") && text.contains("Version/") {
        "Safari"
    } else if text.starts_with("curl/") {
        "curl"
    } else if text.to_lowercase().contains("node") || text.to_lowercase().contains("undici") {
        "Script"
    } else if text.is_empty() {
        "Unknown"
    } else {
        "Browser"
    };
    let os = if text.contains("iPad") {
        "iPadOS"
    } else if text.contains("iPhone") || text.contains("iPod") {
        "iOS"
    } else if text.contains("Android") {
        "Android"
    } else if text.contains("CrOS") {
        "ChromeOS"
    } else if text.contains("Mac OS X") || text.contains("Macintosh") {
        "macOS"
    } else if text.contains("Windows") {
        "Windows"
    } else if text.contains("Linux") {
        "Linux"
    } else {
        ""
    };
    (browser.to_owned(), os.to_owned())
}

// ---- Mail -----------------------------------------------------------------------------------

/// A rendered email, in the shape the deployment's mailer takes.
fn rendered(subject: &str, text: String) -> crate::state::OutgoingMail {
    let html = format!(
        "<!doctype html><html lang=\"en\"><body><pre style=\"font:15px/24px Manrope,sans-serif;white-space:pre-wrap\">{}</pre></body></html>",
        html_escape(&text)
    );
    crate::state::OutgoingMail {
        to: String::new(),
        subject: subject.to_owned(),
        text,
        html,
        reply_to: None,
        headers: Vec::new(),
        from_name: None,
        from: None,
    }
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// `trySend`: `false` when this deployment has no mailer or the provider refused it.
async fn try_send(state: &AppState, to: &str, mut mail: crate::state::OutgoingMail) -> bool {
    let Some(mailer) = state.mailer() else {
        return false;
    };
    mail.to = to.to_owned();
    matches!(mailer.send(mail).await, Ok(true))
}

fn password_reset_mail(base: &str, url: &str) -> crate::state::OutgoingMail {
    rendered(
        "Reset your FullRevenue password",
        format!(
            "Reset your password\n\nSomeone asked to reset the password of your FullRevenue account. Choose a new one with the link below.\n\n{url}\n\nThe link works once and expires in 1 hour. Setting a new password signs you out on every other device.\n\nIf you did not ask for this, ignore this email: your password stays the same.\n\nNotification settings: {base}/account/notifications"
        ),
    )
}

fn verify_mail(base: &str, url: &str) -> crate::state::OutgoingMail {
    rendered(
        "Confirm your email for FullRevenue",
        format!(
            "Confirm your email address\n\nThanks for creating a FullRevenue account. Confirm that this address is yours, so you can create secret API keys, invite your team and get alerts when something breaks.\n\n{url}\n\nThe link expires in 24 hours. If you did not create an account, ignore this email.\n\nNotification settings: {base}/account/notifications"
        ),
    )
}

fn email_change_confirm_mail(
    base: &str,
    url: &str,
    old: &str,
    new: &str,
) -> crate::state::OutgoingMail {
    rendered(
        "Confirm your new email for FullRevenue",
        format!(
            "Confirm your new email address\n\nSomeone signed in to the FullRevenue account {old} asked to change its email to {new}. Confirm that this address is yours and the account moves to it.\n\n{url}\n\nThe link works once and expires in 24 hours. Until you confirm, the account keeps its old address.\n\nIf you did not ask for this, ignore this email: nothing changes.\n\nNotification settings: {base}/account/notifications"
        ),
    )
}

fn email_change_notice_mail(
    base: &str,
    old: &str,
    new: &str,
    requested: bool,
) -> crate::state::OutgoingMail {
    let (subject, text) = if requested {
        (
            "Your FullRevenue email is about to change",
            format!(
                "Someone asked to change your email\n\nSomeone signed in to your FullRevenue account asked to change its email from {old} to {new}. The change happens only when the link we sent to {new} is used.\n\nIf this was not you, change your password now and sign out every other session in Account settings → Security.\n\n{base}/account/security"
            ),
        )
    } else {
        (
            "Your FullRevenue email was changed",
            format!(
                "Your email was changed\n\nYour FullRevenue account now uses {new}. Sign in with that address from now on; this address gets no more email about the account.\n\nIf this was not you, reply to this email at once so we can lock the account.\n\n{base}"
            ),
        )
    };
    rendered(subject, text)
}

fn password_changed_mail(base: &str, email: &str) -> crate::state::OutgoingMail {
    rendered(
        "Your FullRevenue password was changed",
        format!(
            "Your password was changed\n\nThe password of the FullRevenue account {email} was just changed, and every other signed-in browser was signed out.\n\nIf this was not you, reset your password now with \"Forgot password?\" on the sign-in page.\n\n{base}/account/security"
        ),
    )
}

fn two_factor_mail(
    base: &str,
    email: &str,
    kind: &str,
    remaining: i64,
) -> crate::state::OutgoingMail {
    let (subject, text) = match kind {
        "enabled" => (
            "Two-factor authentication is on",
            format!(
                "Two-factor authentication is on\n\nSigning in to {email} now also needs a code from your authenticator app.\n\nKeep your recovery codes somewhere safe: each one signs you in once if you lose your phone.\n\n{base}/account/security"
            ),
        ),
        "disabled" => (
            "Two-factor authentication is off",
            format!(
                "Two-factor authentication was turned off\n\nSigning in to {email} needs only the password again.\n\nIf this was not you, change your password now and turn two-factor authentication back on.\n\n{base}/account/security"
            ),
        ),
        "recovery_used" => (
            "A recovery code was used to sign in",
            format!(
                "A recovery code was used\n\nSomeone signed in to {email} with a recovery code instead of the authenticator app. {remaining} recovery code{} left.\n\nIf you lost your phone, set up the authenticator app again and make new recovery codes. If this was not you, change your password now.\n\n{base}/account/security",
                if remaining == 1 { " is" } else { "s are" }
            ),
        ),
        _ => (
            "New two-factor recovery codes",
            format!(
                "You have new recovery codes\n\nNew recovery codes were made for {email}. The old ones no longer work.\n\n{base}/account/security"
            ),
        ),
    };
    rendered(subject, text)
}

fn account_deleted_mail(
    base: &str,
    email: &str,
    projects: &[String],
) -> crate::state::OutgoingMail {
    let projects = if projects.is_empty() {
        "No project was deleted: every project you were in has other members.".to_owned()
    } else {
        format!("Projects deleted with it: {}.", projects.join(", "))
    };
    rendered(
        "Your FullRevenue account was deleted",
        format!(
            "Your account was deleted\n\nThe FullRevenue account {email} was deleted, with its sessions, keys and settings.\n\n{projects}\n\nIf you want to come back, sign up again any time.\n\n{base}"
        ),
    )
}

// ---- Tokens and links -----------------------------------------------------------------------

fn token_reason(problem: db::TokenProblem) -> &'static str {
    match problem {
        db::TokenProblem::Invalid => "invalid",
        db::TokenProblem::Expired => "expired",
        db::TokenProblem::Used => "used",
    }
}

fn token_message(problem: db::TokenProblem) -> &'static str {
    match problem {
        db::TokenProblem::Invalid => TOKEN_INVALID,
        db::TokenProblem::Expired => TOKEN_EXPIRED,
        db::TokenProblem::Used => TOKEN_USED,
    }
}

fn link_message(problem: db::TokenProblem) -> &'static str {
    match problem {
        db::TokenProblem::Invalid => LINK_INVALID,
        db::TokenProblem::Expired => LINK_EXPIRED,
        db::TokenProblem::Used => LINK_USED,
    }
}

fn invite_problem(problem: db::InviteProblem) -> (&'static str, &'static str) {
    match problem {
        db::InviteProblem::Invalid => ("invalid", "This invite is no longer valid."),
        db::InviteProblem::Expired => (
            "expired",
            "This invite has expired. Ask the person who invited you for a new one.",
        ),
        db::InviteProblem::Accepted => ("accepted", "This invite was already accepted."),
        db::InviteProblem::Revoked => ("revoked", "This invite is no longer valid."),
    }
}

/// `issueToken` + row write; returns the browser's token.
async fn issue_token(
    client: &fr_db::Client,
    kind: &str,
    user: &fr_db::auth::UserRow,
    now: DateTime<Utc>,
    new_email: Option<&str>,
) -> Result<String, ApiError> {
    let token = new_token()?;
    let hash = fr_db::models::sha256_hex(&token);
    let ttl = match kind {
        "password_reset" => Duration::hours(1),
        "email_verify" | "email_change" => Duration::hours(24),
        _ => Duration::minutes(10),
    };
    db::insert_token(
        client,
        &hash,
        kind,
        &user.id,
        &user.email,
        new_email,
        now + ttl,
        now,
    )
    .await?;
    Ok(token)
}

/// `sendVerification`: retire earlier links, issue one, send it.
async fn send_verification(
    state: &AppState,
    client: &fr_db::Client,
    user: &fr_db::auth::UserRow,
    base: &str,
    now: DateTime<Utc>,
) -> Result<bool, ApiError> {
    db::retire_tokens(client, "email_verify", &user.id, now).await?;
    let token = issue_token(client, "email_verify", user, now, None).await?;
    let url = format!("{base}/verify-email?token={}", encode_uri_component(&token));
    Ok(try_send(state, &user.email, verify_mail(base, &url)).await)
}

/// `sendPasswordReset`.
async fn send_password_reset(
    state: &AppState,
    client: &fr_db::Client,
    user: &fr_db::auth::UserRow,
    base: &str,
    now: DateTime<Utc>,
) -> Result<bool, ApiError> {
    let token = issue_token(client, "password_reset", user, now, None).await?;
    let url = format!(
        "{base}/reset-password?token={}",
        encode_uri_component(&token)
    );
    Ok(try_send(state, &user.email, password_reset_mail(base, &url)).await)
}

/// JavaScript's `encodeURIComponent`.
fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `hit` with the handlers' limits.
async fn hit(
    client: &fr_db::Client,
    key: &str,
    limit: i64,
    window_ms: i64,
    now: DateTime<Utc>,
) -> Result<bool, ApiError> {
    Ok(fr_db::rate_limit::hit(client, key, limit, window_ms, now).await?)
}

async fn count_code_attempt(
    client: &fr_db::Client,
    user_id: &str,
    now: DateTime<Utc>,
) -> Result<bool, ApiError> {
    hit(
        client,
        &format!("2fa:user:{user_id}"),
        CODES_PER_USER.0,
        CODES_PER_USER.1,
        now,
    )
    .await
}

/// `rate_limits.count` after a forgiven attempt. The TypeScript's Postgres spells the clamp at zero
/// `greatest`; SQLite uses its two-argument scalar `max` (with one argument it is the aggregate).
const FORGIVE_CODE_SQL: &str = "update rate_limits set count = max(count - 1, 0) where key = $1";

async fn forgive_code_attempt(client: &fr_db::Client, user_id: &str) -> Result<(), ApiError> {
    client
        .execute(FORGIVE_CODE_SQL, &[&format!("2fa:user:{user_id}")])
        .await?;
    Ok(())
}

/// `checkPassword`: the account's current password, rate-limited per user.
async fn check_password(
    client: &fr_db::Client,
    user: &fr_db::auth::UserRow,
    password: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Result<(), ApiError>, ApiError> {
    if user.password_hash.is_none() {
        return Ok(Ok(()));
    }
    if !hit(
        client,
        &format!("pwcheck:user:{}", user.id),
        PASSWORD_CHECKS.0,
        PASSWORD_CHECKS.1,
        now,
    )
    .await?
    {
        return Ok(Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "Too many attempts. Try again in 15 minutes.",
        )));
    }
    let valid = password
        .zip(user.password_hash.as_deref())
        .is_some_and(|(password, stored)| verify_password(password, stored));
    if !valid {
        return Ok(Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_password",
            "Your current password is not right.",
        )));
    }
    Ok(Ok(()))
}

/// The result of `checkSecondFactor`.
struct SecondFactor {
    method: &'static str,
    remaining: i64,
}

/// `checkSecondFactor`: a recovery code first (when shaped like one), else TOTP with the same
/// replay guard; `secret_override` is the pending setup secret.
async fn check_second_factor(
    state: &AppState,
    client: &fr_db::Client,
    user: &fr_db::auth::UserRow,
    code: Option<&str>,
    recovery_code: Option<&str>,
    now: DateTime<Utc>,
    secret_override: Option<&str>,
) -> Result<Result<SecondFactor, &'static str>, ApiError> {
    let code = code.unwrap_or("").trim();
    let recovery = recovery_code.unwrap_or("").trim();
    if code.is_empty() && recovery.is_empty() {
        return Ok(Err("missing"));
    }
    let digits: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let shaped_recovery = looks_like_recovery_code(&digits);
    if !recovery.is_empty()
        || (!(digits.len() == 6 && digits.chars().all(|c| c.is_ascii_digit())) && shaped_recovery)
    {
        let normalized = normalize_recovery_code(if !recovery.is_empty() {
            recovery
        } else {
            &digits
        });
        let hash = fr_db::models::sha256_hex(&normalized);
        if !db::use_recovery_code(client, &user.id, &hash, now).await? {
            return Ok(Err("invalid"));
        }
        let remaining = fr_db::auth::recovery_codes_left(client, &user.id).await?;
        return Ok(Ok(SecondFactor {
            method: "recovery_code",
            remaining,
        }));
    }
    let secret = match secret_override {
        Some(secret) => Some(secret.to_owned()),
        None => unseal_totp(state, user.totp_secret.as_deref()).await?,
    };
    let Some(secret) = secret else {
        return Ok(Err("invalid"));
    };
    let Some(step) = verify_totp(
        &secret,
        &digits,
        now.timestamp_millis(),
        user.totp_last_step,
    ) else {
        return Ok(Err("invalid"));
    };
    if !db::set_totp_step(client, &user.id, step).await? {
        return Ok(Err("invalid"));
    }
    Ok(Ok(SecondFactor {
        method: "totp",
        remaining: 0,
    }))
}

/// `checkCode`: with two-factor on, a code (or recovery code) too, counted with sign-in's attempts.
async fn check_code(
    state: &AppState,
    client: &fr_db::Client,
    user: &fr_db::auth::UserRow,
    code: Option<&str>,
    recovery_code: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Result<Option<&'static str>, ApiError>, ApiError> {
    if !two_factor_on(user) {
        return Ok(Ok(None));
    }
    if !count_code_attempt(client, &user.id, now).await? {
        return Ok(Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "Too many code attempts. Try again in 15 minutes.",
        )));
    }
    let factor = check_second_factor(state, client, user, code, recovery_code, now, None).await?;
    match factor {
        Ok(factor) => {
            forgive_code_attempt(client, &user.id).await?;
            Ok(Ok(Some(factor.method)))
        }
        Err("missing") => Ok(Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_code",
            "Enter the code from your authenticator app.",
        ))),
        Err(_) => Ok(Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_code",
            "That code is not right. Check your authenticator app, or use a recovery code.",
        ))),
    }
}

fn two_factor_on(user: &fr_db::auth::UserRow) -> bool {
    user.totp_enabled_at.is_some() && user.totp_secret.is_some()
}

/// The two-factor challenge body of `routes/auth.ts`.
async fn challenge_body(
    client: &fr_db::Client,
    user: &fr_db::auth::UserRow,
    now: DateTime<Utc>,
) -> Result<Value, ApiError> {
    let token = issue_token(client, "two_factor", user, now, None).await?;
    Ok(json!({
        "ok": false,
        "two_factor_required": true,
        "challenge": token,
        "methods": ["totp", "recovery_code"],
        "message": "Enter the 6-digit code from your authenticator app, or a recovery code.",
    }))
}

/// Starts a session and returns the `Set-Cookie` value.
async fn start_session(
    client: &fr_db::Client,
    headers: &HeaderMap,
    uri: &Uri,
    user_id: &str,
    method: &str,
    now: DateTime<Utc>,
) -> Result<String, ApiError> {
    let session_id = new_session_id()?;
    fr_db::auth::create_session(
        client,
        fr_db::auth::NewSession {
            id: &session_id,
            user_id,
            now,
            expires_at: now + Duration::days(30),
            user_agent: user_agent(headers).as_deref(),
            ip: client_ip(headers).as_deref(),
            method,
        },
    )
    .await?;
    Ok(session_cookie_header(
        &session_id,
        uri.scheme_str() == Some("https"),
    ))
}

/// `passwordRefusal`: the enterprise single sign-on guard, when an extension refuses passwords.
async fn password_refusal(
    client: &fr_db::Client,
    state: &AppState,
    email: &str,
) -> Result<Option<crate::sso::PasswordRefusal>, ApiError> {
    crate::sso::password_refusal(client, state, &norm_email(email))
        .await
        .map_err(|error| ApiError::internal(error.message))
}

// ---- TOTP -----------------------------------------------------------------------------------

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn base32_encode(bytes: &[u8]) -> String {
    let mut bits = 0u32;
    let mut value = 0u32;
    let mut out = String::new();
    for byte in bytes {
        value = (value << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            out.push(B32[((value >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(B32[((value << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn base32_decode(value: &str) -> Option<Vec<u8>> {
    let clean: Vec<u8> = value
        .to_uppercase()
        .bytes()
        .filter(|byte| !matches!(byte, b' ' | b'=' | b'-'))
        .collect();
    let mut bits = 0u32;
    let mut acc = 0u32;
    let mut out = Vec::new();
    for byte in clean {
        let index = B32.iter().position(|candidate| *candidate == byte)? as u32;
        acc = (acc << 5) | index;
        bits += 5;
        if bits >= 8 {
            out.push(((acc >> (bits - 8)) & 0xff) as u8);
            bits -= 8;
        }
    }
    Some(out)
}

fn hotp(secret: &[u8], counter: u64) -> Option<String> {
    use hmac::{Hmac, Mac};
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(secret).ok()?;
    mac.update(&counter.to_be_bytes());
    let mac = mac.finalize().into_bytes();
    let offset = (mac[mac.len() - 1] & 0x0f) as usize;
    let binary = (u32::from(mac[offset] & 0x7f) << 24)
        | (u32::from(mac[offset + 1]) << 16)
        | (u32::from(mac[offset + 2]) << 8)
        | u32::from(mac[offset + 3]);
    Some(format!("{:06}", binary % 1_000_000))
}

fn totp_step(time_ms: i64) -> i64 {
    time_ms / 1000 / 30
}

/// `verifyTotp`: ±1 step, a used step never matches, every candidate computed.
fn verify_totp(secret_b32: &str, code: &str, now_ms: i64, last_step: Option<i64>) -> Option<i64> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let secret = base32_decode(secret_b32)?;
    let now = totp_step(now_ms);
    let mut found = None;
    for step in (now - 1)..=(now + 1) {
        let candidate = hotp(&secret, step as u64)?;
        let same = candidate.len() == code.len()
            && candidate
                .bytes()
                .zip(code.bytes())
                .fold(0u8, |diff, (a, b)| diff | (a ^ b))
                == 0;
        if same && last_step.is_none_or(|last| step > last) && found.is_none() {
            found = Some(step);
        }
    }
    found
}

fn new_totp_secret() -> Result<String, ApiError> {
    let mut bytes = [0u8; 20];
    getrandom::getrandom(&mut bytes).map_err(ApiError::internal)?;
    Ok(base32_encode(&bytes))
}

fn otpauth_url(secret: &str, account: &str, issuer: &str) -> String {
    format!(
        "otpauth://totp/{}:{}?secret={secret}&issuer={}&algorithm=SHA1&digits=6&period=30",
        encode_uri_component(issuer),
        encode_uri_component(account),
        encode_uri_component(issuer)
    )
}

const RECOVERY_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";

fn new_recovery_codes() -> Vec<String> {
    let mut codes: Vec<String> = Vec::new();
    while codes.len() < 10 {
        let mut bytes = [0u8; 10];
        let _ = getrandom::getrandom(&mut bytes);
        let code: String = bytes
            .iter()
            .map(|byte| RECOVERY_ALPHABET[usize::from(*byte) % RECOVERY_ALPHABET.len()] as char)
            .collect();
        let code = format!("{}-{}", &code[..5], &code[5..]);
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    codes
}

fn normalize_recovery_code(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect()
}

fn looks_like_recovery_code(value: &str) -> bool {
    let normalized = normalize_recovery_code(value);
    normalized.len() == 10
        && normalized
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// `sealTotp`: AES-256-GCM when the server has a sealing key, `plain:` otherwise.
async fn seal_totp(state: &AppState, secret: &str) -> Result<String, ApiError> {
    let key = state.store_secret_key()?;
    let mut map = fr_secrets::SecretMap::new();
    map.insert("totp".to_owned(), secret.to_owned());
    let sealed = fr_secrets::seal_secrets(&map, key.as_ref())?;
    Ok(sealed.unwrap_or_default())
}

async fn unseal_totp(state: &AppState, stored: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(stored) = stored.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let key = state.store_secret_key()?;
    let map = fr_secrets::unseal(Some(stored), key.as_ref())?;
    Ok(map.get("totp").cloned())
}

// ---- Re-exports used by the routes in later sections ----------------------------------------
// (kept here so the handler bodies below stay close to the TypeScript's order)

fn json_object(body: &[u8]) -> Map<String, Value> {
    object(body)
}

fn user_out_value(user: &fr_db::auth::UserRow, recovery_codes_left: i64) -> Value {
    json!({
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
            "enabled": two_factor_on(user),
            "enabled_at": user.totp_enabled_at.map(|at| at.timestamp_millis()),
            "recovery_codes_left": recovery_codes_left,
        },
        "password_changed_at": user.password_changed_at.map(|at| at.timestamp_millis()),
        "created_at": user.created_at.timestamp_millis(),
    })
}

// =============================================================================================
// Handlers
// =============================================================================================

/// `POST /auth/signup`.
async fn signup(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    finish(signup_result(&state, &headers, &uri, &body).await)
}

async fn signup_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Answer, ApiError> {
    let map = json_object(body);
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;

    // An invite lets its address create an account even where sign-up is closed.
    let mut parsed = parse_signup(&map);
    let mut invite: Option<db::InviteLookup> = None;
    if let Ok(signup) = &parsed
        && let Some(token) = &signup.invite_token
    {
        let hash = fr_db::models::sha256_hex(token);
        match db::invite_by_token(&client, &hash, now).await? {
            Ok(found) => {
                if found.invite.email != norm_email(&signup.email) {
                    return Err(ApiError::new(
                        StatusCode::BAD_REQUEST,
                        "invite_email_mismatch",
                        format!(
                            "This invite is for {}. Sign up with that address.",
                            found.invite.email
                        ),
                    ));
                }
                invite = Some(found);
            }
            Err(problem) => {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "invite_invalid",
                    if problem == db::InviteProblem::Expired {
                        "This invite has expired. Ask for a new one."
                    } else {
                        "This invite is no longer valid. Ask for a new one."
                    },
                ));
            }
        }
    }

    let open = state.edition() == Edition::Cloud
        || state.signup() == crate::state::SignupMode::Open
        || fr_db::auth::users_count(&client).await? == 0;
    if invite.is_none() && !open {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "signup_closed",
            "Sign-up is closed on this server: it has an owner account already. The owner can open it by setting FULLREVENUE_ALLOW_SIGNUP=true, or invite you to a project.",
        ));
    }
    let signup = match &mut parsed {
        Ok(signup) => signup.clone(),
        Err(message) => return Err(bad(message.clone())),
    };

    if let Some(refusal) = password_refusal(&client, state, &signup.email).await? {
        return Err(sso_required(&refusal));
    }

    let user_id = fr_core::ids::new_id("usr_", 16, &random_bytes()?);
    let password_hash = hash_password(&signup.password).map_err(ApiError::internal)?;
    let project = match &invite {
        Some(_) => None,
        None => Some(db::NewProject {
            id: &fr_core::ids::new_id("proj", 8, &random_bytes()?),
            name: signup
                .project_name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or("My project"),
        }),
    };
    let created = db::signup(
        &client,
        &user_id,
        &signup.email,
        &password_hash,
        signup.name.as_deref(),
        invite.as_ref().map(|_| now),
        signup.time_zone.as_deref(),
        signup.referred_by.as_deref(),
        project,
    )
    .await;
    let created = match created {
        Ok(created) => created,
        Err(error) if is_unique(&error) => false,
        Err(error) => return Err(error.into()),
    };
    if !created {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "conflict",
            if invite.is_some() {
                "An account with this email already exists. Sign in to accept the invite."
            } else {
                "An account with this email already exists."
            },
        ));
    }

    let mut project_id = None;
    if let Some(found) = &invite {
        db::accept_invite(&client, &found.invite, &user_id, now).await?;
        project_id = Some(found.invite.project_id.clone());
    } else if state.edition() == Edition::Cloud {
        let base = link_base(state, &request_origin(uri, headers));
        if let Some(user) = fr_db::auth::user_by_email(&client, &signup.email).await? {
            let _ = send_verification(state, &client, &user, &base, now).await;
        }
    }
    let cookie = start_session(
        &client,
        headers,
        uri,
        &user_id,
        if invite.is_some() { "invite" } else { "signup" },
        now,
    )
    .await?;
    let mut answer = json!({ "ok": true });
    if let Some(project_id) = project_id {
        answer["project_id"] = json!(project_id);
    }
    Ok((StatusCode::CREATED, answer, Some(cookie)))
}

#[derive(Clone, Debug)]
struct SignupBody {
    email: String,
    password: String,
    name: Option<String>,
    project_name: Option<String>,
    invite_token: Option<String>,
    time_zone: Option<String>,
    referred_by: Option<String>,
}

/// The `Signup` Zod object, in field order.
fn parse_signup(map: &Map<String, Value>) -> Result<SignupBody, String> {
    let email = email_field(map)?;
    let password = password_value(map.get("password"))?;
    let name = optional_string(map, "name", 100)?;
    let project_name = optional_string(map, "project_name", 100)?;
    let invite_token = optional_string(map, "invite_token", 200)?;
    let time_zone =
        optional_string(map, "time_zone", 64)?.and_then(|value| valid_time_zone(&value));
    let referred_by = optional_string(map, "ref", 40)?.and_then(|value| {
        if value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        {
            Some(value.to_lowercase()).filter(|value| !value.is_empty())
        } else {
            None
        }
    });
    Ok(SignupBody {
        email,
        password,
        name,
        project_name,
        invite_token,
        time_zone,
        referred_by,
    })
}

fn optional_string(
    map: &Map<String, Value>,
    field: &str,
    max: usize,
) -> Result<Option<String>, String> {
    match map.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if value.chars().count() <= max => Ok(Some(value.clone())),
        Some(Value::String(_)) => Err(format!("String must contain at most {max} character(s)")),
        Some(_) => Err("Expected string".to_owned()),
    }
}

/// `Intl.DateTimeFormat("en-US", { timeZone })` accepts IANA names; anything else is dropped.
fn valid_time_zone(value: &str) -> Option<String> {
    let valid = !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'_' | b'-' | b'+'))
        && (value == "UTC" || value.contains('/'));
    valid.then(|| value.to_owned())
}

fn random_bytes() -> Result<[u8; 32], ApiError> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(ApiError::internal)?;
    Ok(bytes)
}

/// `POST /auth/login/2fa`: the challenge from step 1 with a TOTP code or a recovery code.
async fn login_two_factor(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    finish(login_two_factor_result(&state, &headers, &uri, &body).await)
}

async fn login_two_factor_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Answer, ApiError> {
    let map = json_object(body);
    let Some(challenge) = optional_string(&map, "challenge", 200)
        .ok()
        .flatten()
        .filter(|value| !value.is_empty())
    else {
        return Err(bad("Send the challenge and a code."));
    };
    let code = optional_string(&map, "code", 40).ok().flatten();
    let recovery_code = optional_string(&map, "recovery_code", 40).ok().flatten();
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let hash = fr_db::models::sha256_hex(&challenge);
    let checked = match db::check_token(&client, "two_factor", &hash, now).await? {
        Ok(checked) => checked,
        Err(problem) => {
            return Err(ApiError::with(
                StatusCode::BAD_REQUEST,
                "challenge_invalid",
                if problem == db::TokenProblem::Expired {
                    "This sign-in took too long. Enter your password again."
                } else {
                    "This sign-in is no longer valid. Enter your password again."
                },
                json!({ "reason": token_reason(problem) }),
            ));
        }
    };
    let challenge_key = format!("2fa:challenge:{}", checked.row.hash);
    if !hit(
        &client,
        &challenge_key,
        PER_CHALLENGE.0,
        PER_CHALLENGE.1,
        now,
    )
    .await?
    {
        db::retire_tokens(&client, "two_factor", &checked.user.id, now).await?;
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "Too many wrong codes. Enter your password again.",
        ));
    }
    if !count_code_attempt(&client, &checked.user.id, now).await? {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "Too many code attempts. Try again in 15 minutes.",
        ));
    }
    if !two_factor_on(&checked.user) {
        return Err(ApiError::with(
            StatusCode::BAD_REQUEST,
            "challenge_invalid",
            "Two-factor authentication is off for this account. Sign in again.",
            json!({ "reason": "invalid" }),
        ));
    }
    let factor = check_second_factor(
        state,
        &client,
        &checked.user,
        code.as_deref(),
        recovery_code.as_deref(),
        now,
        None,
    )
    .await?;
    let factor = match factor {
        Ok(factor) => factor,
        Err(reason) => {
            return Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "authentication_error",
                if reason == "missing" {
                    "Enter a code."
                } else {
                    "That code is not right. Check your authenticator app, or use a recovery code."
                },
            ));
        }
    };
    forgive_code_attempt(&client, &checked.user.id).await?;
    match db::consume_token(&client, "two_factor", &hash, now).await? {
        Ok(_) => {}
        Err(problem) => {
            return Err(ApiError::with(
                StatusCode::BAD_REQUEST,
                "challenge_invalid",
                "This sign-in is no longer valid. Enter your password again.",
                json!({ "reason": token_reason(problem) }),
            ));
        }
    }
    if factor.method == "recovery_code" {
        let base = link_base(state, &request_origin(uri, headers));
        let _ = try_send(
            state,
            &checked.user.email,
            two_factor_mail(
                &base,
                &checked.user.email,
                "recovery_used",
                factor.remaining,
            ),
        )
        .await;
    }
    let cookie = start_session(&client, headers, uri, &checked.user.id, "two_factor", now).await?;
    let mut answer = json!({ "ok": true });
    if factor.method == "recovery_code" {
        answer["recovery_codes_left"] = json!(factor.remaining);
    }
    Ok((StatusCode::OK, answer, Some(cookie)))
}
// ---- Password reset and change --------------------------------------------------------------

/// `POST /auth/password/forgot`.
async fn password_forgot(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    finish(password_forgot_result(&state, &headers, &uri, &body).await)
}

async fn password_forgot_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Answer, ApiError> {
    let map = json_object(body);
    let email = match map.get("email").and_then(Value::as_str) {
        Some(value) if value.chars().count() <= 320 => norm_email(value),
        _ => String::new(),
    };
    if email.is_empty() || !zod_email_valid(&email) {
        return Err(bad("Enter a valid email address."));
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let ip = client_ip(headers).unwrap_or_default();
    if !hit(
        &client,
        &format!("pwreset:ip:{ip}"),
        RESET_LIMITS.0,
        RESET_LIMITS.1,
        now,
    )
    .await?
    {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "Too many password reset requests. Try again in 15 minutes.",
        ));
    }
    let base = link_base(state, &request_origin(uri, headers));
    // The lookup and the email happen after the answer in the TypeScript; awaiting them keeps the
    // same answer and avoids a detached task on Workers.
    if hit(
        &client,
        &format!("pwreset:email:{email}"),
        RESET_LIMITS.2,
        RESET_LIMITS.3,
        now,
    )
    .await?
        && password_refusal(&client, state, &email).await?.is_none()
        && let Some(user) = fr_db::auth::user_by_email(&client, &email).await?
    {
        let _ = send_password_reset(state, &client, &user, &base, now).await;
    }
    Ok(ok(json!({ "ok": true, "message": FORGOT_ANSWER })))
}

/// `POST /auth/password/check`: whether a reset link still works.
async fn password_check(State(state): State<AppState>, body: Bytes) -> Response {
    finish(password_check_result(&state, &body).await)
}

async fn password_check_result(state: &AppState, body: &[u8]) -> Result<Answer, ApiError> {
    let map = json_object(body);
    let Some(token) = map
        .get("token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.chars().count() <= 200)
    else {
        return Err(bad(TOKEN_INVALID));
    };
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let hash = fr_db::models::sha256_hex(token);
    match db::check_token(&client, "password_reset", &hash, now).await? {
        Ok(checked) => Ok(ok(json!({ "valid": true, "email": checked.user.email }))),
        Err(problem) => Ok(ok(json!({
            "valid": false,
            "reason": token_reason(problem),
            "message": token_message(problem),
        }))),
    }
}

/// `POST /auth/password/reset`.
async fn password_reset(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    finish(password_reset_result(&state, &headers, &uri, &body).await)
}

async fn password_reset_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Answer, ApiError> {
    let map = json_object(body);
    let Some(token) = map
        .get("token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.chars().count() <= 200)
    else {
        return Err(bad(TOKEN_INVALID));
    };
    let password = match password_value(map.get("password")) {
        Ok(password) => password,
        Err(message) => return Err(bad(message)),
    };
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let hash = fr_db::models::sha256_hex(token);
    let checked = match db::consume_token(&client, "password_reset", &hash, now).await? {
        Ok(checked) => checked,
        Err(problem) => {
            return Err(ApiError::with(
                StatusCode::BAD_REQUEST,
                "token_invalid",
                token_message(problem),
                json!({ "reason": token_reason(problem) }),
            ));
        }
    };
    if let Some(refusal) = password_refusal(&client, state, &checked.user.email).await? {
        return Err(sso_required(&refusal));
    }
    let password_hash = hash_password(&password).map_err(ApiError::internal)?;
    db::update_user_fields(
        &client,
        &checked.user.id,
        &[
            ("password_hash", db::UserField::Text(Some(password_hash))),
            (
                "email_verified_at",
                db::UserField::Timestamp(Some(checked.user.email_verified_at.unwrap_or(now))),
            ),
            ("password_changed_at", db::UserField::Timestamp(Some(now))),
        ],
    )
    .await?;
    fr_db::auth::delete_sessions_for_user(&client, &checked.user.id).await?;
    db::retire_tokens(&client, "password_reset", &checked.user.id, now).await?;
    db::retire_tokens(&client, "two_factor", &checked.user.id, now).await?;
    if two_factor_on(&checked.user) {
        let mut challenge = challenge_body(&client, &checked.user, now).await?;
        challenge["password_reset"] = json!(true);
        return Ok((StatusCode::OK, challenge, None));
    }
    let cookie = start_session(&client, headers, uri, &checked.user.id, "reset", now).await?;
    Ok((StatusCode::OK, json!({ "ok": true }), Some(cookie)))
}

/// `POST /auth/password/change`.
async fn password_change(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    finish(password_change_result(&state, &headers, &uri, &body).await)
}

async fn password_change_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Answer, ApiError> {
    if !has_dashboard_origin(headers) {
        return Err(dashboard_only());
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let map = json_object(body);
    let Some(current_password) = map.get("current_password").and_then(Value::as_str) else {
        return Err(bad("Required"));
    };
    if current_password.chars().count() > 200 {
        return Err(bad("String must contain at most 200 character(s)"));
    }
    let new_password = match password_value(map.get("new_password")) {
        Ok(password) => password,
        Err(message) => return Err(bad(message)),
    };
    if let Some(refusal) = password_refusal(&client, state, &user.email).await? {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "sso_required",
            refusal.message,
        ));
    }
    if user.password_hash.is_none() {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "no_password",
            "This account signs in with single sign-on and has no password. Use \"Forgot password?\" on the sign-in page to set one.",
        ));
    }
    match check_password(&client, &user, Some(current_password), now).await? {
        Ok(()) => {}
        Err(error) => return Err(error),
    }
    if new_password == current_password {
        return Err(bad("The new password is the same as the current one."));
    }
    let password_hash = hash_password(&new_password).map_err(ApiError::internal)?;
    db::update_user_fields(
        &client,
        &user.id,
        &[
            ("password_hash", db::UserField::Text(Some(password_hash))),
            ("password_changed_at", db::UserField::Timestamp(Some(now))),
        ],
    )
    .await?;
    let session = session_id(headers)?;
    let revoked = db::delete_other_sessions(&client, &user.id, &session).await?;
    db::retire_tokens(&client, "password_reset", &user.id, now).await?;
    db::retire_tokens(&client, "two_factor", &user.id, now).await?;
    let base = link_base(state, &request_origin(uri, headers));
    let _ = try_send(
        state,
        &user.email,
        password_changed_mail(&base, &user.email),
    )
    .await;
    Ok(ok(json!({ "ok": true, "sessions_revoked": revoked })))
}

fn dashboard_only() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "authorization_error",
        "Dashboard requests must come from the dashboard.",
    )
}

// ---- Email verification and change ---------------------------------------------------------

/// `POST /auth/email/verify`.
async fn email_verify(State(state): State<AppState>, body: Bytes) -> Response {
    finish(email_verify_result(&state, &body).await)
}

async fn email_verify_result(state: &AppState, body: &[u8]) -> Result<Answer, ApiError> {
    let map = json_object(body);
    let Some(token) = map
        .get("token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.chars().count() <= 200)
    else {
        return Err(bad(TOKEN_INVALID));
    };
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let hash = fr_db::models::sha256_hex(token);
    let checked = match db::consume_token(&client, "email_verify", &hash, now).await? {
        Ok(checked) => checked,
        Err(problem) => {
            return Err(ApiError::with(
                StatusCode::BAD_REQUEST,
                "token_invalid",
                token_message(problem),
                json!({ "reason": token_reason(problem) }),
            ));
        }
    };
    db::update_user_fields(
        &client,
        &checked.user.id,
        &[(
            "email_verified_at",
            db::UserField::Timestamp(Some(checked.user.email_verified_at.unwrap_or(now))),
        )],
    )
    .await?;
    Ok(ok(json!({ "ok": true, "email": checked.user.email })))
}

/// `POST /auth/email/verify/resend`.
async fn email_verify_resend(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    finish(email_verify_resend_result(&state, &headers, &uri).await)
}

async fn email_verify_resend_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Answer, ApiError> {
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    if user.email_verified_at.is_some() {
        return Ok(ok(json!({ "ok": true, "already_verified": true })));
    }
    if !hit(
        &client,
        &format!("verify:user:{}", user.id),
        RESEND_LIMIT.0,
        RESEND_LIMIT.1,
        now,
    )
    .await?
    {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "Too many emails sent. Try again in an hour.",
        ));
    }
    let base = link_base(state, &request_origin(uri, headers));
    let sent = send_verification(state, &client, &user, &base, now).await?;
    if !sent {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "server_error",
            "The email could not be sent. Try again in a few minutes.",
        ));
    }
    Ok(ok(json!({ "ok": true, "email": user.email })))
}

/// `POST /auth/email/change`.
async fn email_change_request(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    finish(email_change_request_result(&state, &headers, &uri, &body).await)
}

async fn email_change_request_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Answer, ApiError> {
    if !has_dashboard_origin(headers) {
        return Err(dashboard_only());
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let map = json_object(body);
    let Some(new_email) = map.get("new_email").and_then(Value::as_str) else {
        return Err(bad("Required"));
    };
    if new_email.chars().count() > 320 {
        return Err(bad("String must contain at most 320 character(s)"));
    }
    let to = norm_email(new_email);
    if !zod_email_valid(&to) {
        return Err(bad("Enter a valid email address."));
    }
    let password = map.get("password").and_then(Value::as_str);
    let code = map.get("code").and_then(Value::as_str);
    if !hit(
        &client,
        &format!("emailchange:user:{}", user.id),
        EMAIL_CHANGES.0,
        EMAIL_CHANGES.1,
        now,
    )
    .await?
    {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "Too many email changes. Try again in an hour.",
        ));
    }
    if to == user.email {
        return Err(bad("That is already your email address."));
    }
    if password_refusal(&client, state, &user.email)
        .await?
        .is_some()
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "sso_required",
            "Your organization manages this account's email through single sign-on.",
        ));
    }
    if password_refusal(&client, state, &to).await?.is_some() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "sso_required",
            format!(
                "Addresses at {} sign in with single sign-on. Ask your organization's admin to add you.",
                to.split('@').nth(1).unwrap_or("")
            ),
        ));
    }
    match check_password(&client, &user, password, now).await? {
        Ok(()) => {}
        Err(error) => return Err(error),
    }
    match check_code(state, &client, &user, code, None, now).await? {
        Ok(_) => {}
        Err(error) => return Err(error),
    }
    let taken = fr_db::auth::user_by_email(&client, &to).await?;
    if taken.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "email_taken",
            "Another FullRevenue account uses that address.",
        ));
    }
    db::retire_tokens(&client, "email_change", &user.id, now).await?;
    let token = issue_token(&client, "email_change", &user, now, Some(&to)).await?;
    let base = link_base(state, &request_origin(uri, headers));
    let url = format!(
        "{base}/confirm-email?token={}",
        encode_uri_component(&token)
    );
    let sent_new = try_send(
        state,
        &to,
        email_change_confirm_mail(&base, &url, &user.email, &to),
    )
    .await;
    let sent_old = try_send(
        state,
        &user.email,
        email_change_notice_mail(&base, &user.email, &to, true),
    )
    .await;
    if !sent_new {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "server_error",
            "The email could not be sent. Try again in a few minutes.",
        ));
    }
    Ok(ok(json!({
        "ok": true,
        "pending_email": { "email": to, "expires_at": (now + Duration::hours(24)).timestamp_millis() },
        "notice_sent": sent_old,
    })))
}

/// `DELETE /auth/email/change`.
async fn email_change_cancel(State(state): State<AppState>, headers: HeaderMap) -> Response {
    finish(email_change_cancel_result(&state, &headers).await)
}

async fn email_change_cancel_result(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Answer, ApiError> {
    if !has_dashboard_origin(headers) {
        return Err(dashboard_only());
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    db::retire_tokens(&client, "email_change", &user.id, now).await?;
    Ok(ok(json!({ "ok": true, "pending_email": null })))
}

/// `POST /auth/email/change/confirm` (no session needed).
async fn email_change_confirm(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    finish(email_change_confirm_result(&state, &headers, &uri, &body).await)
}

async fn email_change_confirm_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Answer, ApiError> {
    let map = json_object(body);
    let token = map.get("token").and_then(Value::as_str).unwrap_or("");
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let hash = fr_db::models::sha256_hex(token);
    let checked = match db::consume_token(&client, "email_change", &hash, now).await? {
        Ok(checked) => checked,
        Err(problem) => {
            return Err(ApiError::with(
                StatusCode::BAD_REQUEST,
                "token_invalid",
                link_message(problem),
                json!({ "reason": token_reason(problem) }),
            ));
        }
    };
    let to = checked.row.new_email.clone().unwrap_or_default();
    let old = checked.user.email.clone();
    let updated = db::update_user_fields(
        &client,
        &checked.user.id,
        &[
            ("email", db::UserField::Text(Some(to.clone()))),
            ("email_verified_at", db::UserField::Timestamp(Some(now))),
        ],
    )
    .await;
    if let Err(error) = updated {
        if is_unique(&error) {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "email_taken",
                "Another FullRevenue account started using that address. Pick another one.",
            ));
        }
        return Err(error.into());
    }
    for kind in [
        "password_reset",
        "email_verify",
        "email_change",
        "two_factor",
    ] {
        db::retire_tokens(&client, kind, &checked.user.id, now).await?;
    }
    let base = link_base(state, &request_origin(uri, headers));
    let _ = try_send(
        state,
        &old,
        email_change_notice_mail(&base, &old, &to, false),
    )
    .await;
    Ok(ok(json!({ "ok": true, "email": to })))
}

// ---- Invites --------------------------------------------------------------------------------

/// `GET /auth/invites/:token` (no session needed).
async fn invite_show(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    finish(invite_show_result(&state, &token).await)
}

async fn invite_show_result(state: &AppState, token: &str) -> Result<Answer, ApiError> {
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let hash = fr_db::models::sha256_hex(token);
    let found = match db::invite_by_token(&client, &hash, now).await? {
        Ok(found) => found,
        Err(problem) => {
            let (_, message) = invite_problem(problem);
            return Err(ApiError::with(
                StatusCode::NOT_FOUND,
                "invite_invalid",
                message,
                json!({ "reason": token_reason_invite(problem) }),
            ));
        }
    };
    let existing = fr_db::auth::user_by_email(&client, &found.invite.email).await?;
    Ok(ok(json!({
        "object": "invite",
        "email": found.invite.email,
        "role": found.invite.role,
        "project": { "id": found.project_id, "name": found.project_name },
        "invited_by": match (found.inviter_name, found.inviter_email) {
            (Some(name), Some(email)) => json!({ "name": name, "email": email }),
            (None, Some(email)) => json!({ "name": null, "email": email }),
            _ => Value::Null,
        },
        "expires_at": found.invite.expires_at.timestamp_millis(),
        "account_exists": existing.is_some(),
    })))
}

fn token_reason_invite(problem: db::InviteProblem) -> &'static str {
    match problem {
        db::InviteProblem::Invalid => "invalid",
        db::InviteProblem::Expired => "expired",
        db::InviteProblem::Accepted => "accepted",
        db::InviteProblem::Revoked => "revoked",
    }
}

/// `POST /auth/invites/:token/accept`: an existing user accepts while signed in with the invited
/// address.
async fn invite_accept(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(token): Path<String>,
) -> Response {
    finish(invite_accept_result(&state, &headers, &token).await)
}

async fn invite_accept_result(
    state: &AppState,
    headers: &HeaderMap,
    token: &str,
) -> Result<Answer, ApiError> {
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let hash = fr_db::models::sha256_hex(token);
    let found = match db::invite_by_token(&client, &hash, now).await? {
        Ok(found) => found,
        Err(problem) => {
            return Err(ApiError::with(
                StatusCode::NOT_FOUND,
                "invite_invalid",
                "This invite is no longer valid.",
                json!({ "reason": token_reason_invite(problem) }),
            ));
        }
    };
    if found.invite.email != user.email {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "invite_email_mismatch",
            format!(
                "This invite is for {}, and you are signed in as {}. Sign in with the invited address.",
                found.invite.email, user.email
            ),
        ));
    }
    if !db::accept_invite(&client, &found.invite, &user.id, now).await? {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "invite_invalid",
            "This invite is no longer valid.",
        ));
    }
    if user.email_verified_at.is_none() {
        db::update_user_fields(
            &client,
            &user.id,
            &[("email_verified_at", db::UserField::Timestamp(Some(now)))],
        )
        .await?;
    }
    Ok(ok(
        json!({ "ok": true, "project_id": found.invite.project_id }),
    ))
}

// ---- Sessions -------------------------------------------------------------------------------

/// `GET /auth/sessions`.
async fn sessions_list(State(state): State<AppState>, headers: HeaderMap) -> Response {
    finish(sessions_list_result(&state, &headers).await)
}

async fn sessions_list_result(state: &AppState, headers: &HeaderMap) -> Result<Answer, ApiError> {
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let mine = session_cookie(headers);
    let rows = db::sessions_for_user(&client, &user.id, now).await?;
    let mut items: Vec<Value> = rows
        .iter()
        .map(|session| {
            let (browser, os) = describe_agent(session.user_agent.as_deref());
            json!({
                "object": "session",
                "id": public_session_id_of(&session.id),
                "current": mine.as_deref() == Some(session.id.as_str()),
                "method": session.method,
                "browser": browser,
                "os": os,
                "user_agent": session.user_agent,
                "ip": session.ip,
                "created_at": session.created_at.timestamp_millis(),
                "last_seen_at": session.last_seen_at.unwrap_or(session.created_at).timestamp_millis(),
                "expires_at": session.expires_at.timestamp_millis(),
            })
        })
        .collect();
    items.sort_by(|a, b| {
        let current = |value: &Value| i64::from(value["current"].as_bool().unwrap_or(false));
        current(b).cmp(&current(a)).then_with(|| {
            b["last_seen_at"]
                .as_i64()
                .unwrap_or(0)
                .cmp(&a["last_seen_at"].as_i64().unwrap_or(0))
        })
    });
    Ok(ok(json!({ "object": "list", "items": items })))
}

/// `DELETE /auth/sessions/:id`.
async fn session_revoke(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(public_id): Path<String>,
) -> Response {
    finish(session_revoke_result(&state, &headers, &public_id).await)
}

async fn session_revoke_result(
    state: &AppState,
    headers: &HeaderMap,
    public_id: &str,
) -> Result<Answer, ApiError> {
    if !has_dashboard_origin(headers) {
        return Err(dashboard_only());
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let mine = session_cookie(headers);
    // The TypeScript lists every row of the user, expired ones included: revoking an old session
    // still answers 200.
    let rows = client
        .query("select id from sessions where user_id = $1", &[&user.id])
        .await?;
    for row in rows {
        let id: String = row.get("id");
        if public_session_id_of(&id) != public_id {
            continue;
        }
        db::delete_session_of_user(&client, &user.id, &id).await?;
        let current = mine.as_deref() == Some(id.as_str());
        return Ok((
            StatusCode::OK,
            json!({ "ok": true, "id": public_id, "current": current }),
            current.then(cleared_cookie_header),
        ));
    }
    Err(ApiError::new(
        StatusCode::NOT_FOUND,
        "resource_missing",
        "That session has already ended.",
    ))
}

/// `POST /auth/sessions/revoke_others`.
async fn sessions_revoke_others(State(state): State<AppState>, headers: HeaderMap) -> Response {
    finish(sessions_revoke_others_result(&state, &headers).await)
}

async fn sessions_revoke_others_result(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Answer, ApiError> {
    if !has_dashboard_origin(headers) {
        return Err(dashboard_only());
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let mine = session_id(headers)?;
    let revoked = db::delete_other_sessions(&client, &user.id, &mine).await?;
    Ok(ok(json!({ "ok": true, "sessions_revoked": revoked })))
}

// ---- Two-factor -----------------------------------------------------------------------------

/// `POST /auth/2fa/setup`.
async fn two_factor_setup(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    finish(two_factor_setup_result(&state, &headers, &body).await)
}

async fn two_factor_setup_result(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Answer, ApiError> {
    if !has_dashboard_origin(headers) {
        return Err(dashboard_only());
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    if two_factor_on(&user) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_enabled",
            "Two-factor authentication is already on. Turn it off first to set up another device.",
        ));
    }
    let map = json_object(body);
    match check_password(
        &client,
        &user,
        map.get("password").and_then(Value::as_str),
        now,
    )
    .await?
    {
        Ok(()) => {}
        Err(error) => return Err(error),
    }
    let secret = new_totp_secret()?;
    let sealed = seal_totp(state, &secret).await?;
    db::set_pending_totp(&client, &user.id, &sealed).await?;
    Ok(ok(json!({
        "object": "two_factor_setup",
        "secret": secret,
        "otpauth_url": otpauth_url(&secret, &user.email, "FullRevenue"),
        "issuer": "FullRevenue",
        "account": user.email,
        "digits": 6,
        "period": 30,
        "algorithm": "SHA1",
    })))
}

/// `POST /auth/2fa/enable` (only a fresh authenticator code, never a recovery code).
async fn two_factor_enable(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    finish(two_factor_enable_result(&state, &headers, &uri, &body).await)
}

async fn two_factor_enable_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Answer, ApiError> {
    if !has_dashboard_origin(headers) {
        return Err(dashboard_only());
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    if two_factor_on(&user) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "already_enabled",
            "Two-factor authentication is already on.",
        ));
    }
    let map = json_object(body);
    let code = map.get("code").and_then(Value::as_str);
    if !count_code_attempt(&client, &user.id, now).await? {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limit_error",
            "Too many code attempts. Try again in 15 minutes.",
        ));
    }
    let secret = unseal_totp(state, user.totp_secret.as_deref()).await?;
    let Some(secret) = secret else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "setup_required",
            "Start the setup again: there is no pending authenticator.",
        ));
    };
    let factor = check_second_factor(state, &client, &user, code, None, now, Some(&secret)).await?;
    let valid = matches!(&factor, Ok(factor) if factor.method == "totp");
    if !valid {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "invalid_code",
            "That code is not right. Check that the time on your phone is set automatically, and try the newest code.",
        ));
    }
    forgive_code_attempt(&client, &user.id).await?;
    db::enable_totp(&client, &user.id, now).await?;
    let codes = new_recovery_codes();
    let hashes = codes
        .iter()
        .map(|code| fr_db::models::sha256_hex(&normalize_recovery_code(code)))
        .collect::<Vec<_>>();
    db::replace_recovery_codes(&client, &user.id, &hashes, now).await?;
    let base = link_base(state, &request_origin(uri, headers));
    let _ = try_send(
        state,
        &user.email,
        two_factor_mail(&base, &user.email, "enabled", 0),
    )
    .await;
    Ok(ok(
        json!({ "ok": true, "enabled": true, "recovery_codes": codes }),
    ))
}

/// `POST /auth/2fa/disable`.
async fn two_factor_disable(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    finish(two_factor_disable_result(&state, &headers, &uri, &body).await)
}

async fn two_factor_disable_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Answer, ApiError> {
    if !has_dashboard_origin(headers) {
        return Err(dashboard_only());
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    if !two_factor_on(&user) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_enabled",
            "Two-factor authentication is off.",
        ));
    }
    let map = json_object(body);
    match check_code(
        state,
        &client,
        &user,
        map.get("code").and_then(Value::as_str),
        map.get("recovery_code").and_then(Value::as_str),
        now,
    )
    .await?
    {
        Ok(_) => {}
        Err(error) => return Err(error),
    }
    db::clear_totp(&client, &user.id).await?;
    db::delete_recovery_codes(&client, &user.id).await?;
    let base = link_base(state, &request_origin(uri, headers));
    let _ = try_send(
        state,
        &user.email,
        two_factor_mail(&base, &user.email, "disabled", 0),
    )
    .await;
    Ok(ok(json!({ "ok": true, "enabled": false })))
}

/// `POST /auth/2fa/recovery_codes`.
async fn two_factor_recovery_codes(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    finish(two_factor_recovery_codes_result(&state, &headers, &uri, &body).await)
}

async fn two_factor_recovery_codes_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Answer, ApiError> {
    if !has_dashboard_origin(headers) {
        return Err(dashboard_only());
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    if !two_factor_on(&user) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_enabled",
            "Two-factor authentication is off.",
        ));
    }
    let map = json_object(body);
    match check_code(
        state,
        &client,
        &user,
        map.get("code").and_then(Value::as_str),
        map.get("recovery_code").and_then(Value::as_str),
        now,
    )
    .await?
    {
        Ok(_) => {}
        Err(error) => return Err(error),
    }
    let codes = new_recovery_codes();
    let hashes = codes
        .iter()
        .map(|code| fr_db::models::sha256_hex(&normalize_recovery_code(code)))
        .collect::<Vec<_>>();
    db::replace_recovery_codes(&client, &user.id, &hashes, now).await?;
    let base = link_base(state, &request_origin(uri, headers));
    let _ = try_send(
        state,
        &user.email,
        two_factor_mail(&base, &user.email, "codes_regenerated", 0),
    )
    .await;
    Ok(ok(json!({ "ok": true, "recovery_codes": codes })))
}

// ---- OAuth tokens ---------------------------------------------------------------------------

fn oauth_access(permissions: &[String]) -> &'static str {
    let write = permissions
        .iter()
        .any(|permission| permission.ends_with(":read_write"));
    let money = permissions.iter().any(|permission| {
        permission == "customer_information:subscriptions:read_write"
            || permission == "customer_information:purchases:read_write"
    });
    if money {
        "read_write_support"
    } else if write {
        "read_write"
    } else {
        "read"
    }
}

fn oauth_client_url(id: Option<&str>, uris: Option<&[String]>) -> Option<String> {
    if let Some(id) = id
        && id.starts_with("https://")
    {
        return Some(id.to_owned());
    }
    let first = uris?.first()?;
    let url = url::Url::parse(first).ok()?;
    Some(match url.host_str() {
        Some(host) => match url.port() {
            Some(port) => format!("{}//{host}:{port}", url.scheme()),
            None => format!("{}//{host}", url.scheme()),
        },
        None => format!("{}//", url.scheme()),
    })
}

/// `GET /auth/oauth_tokens`.
async fn oauth_tokens(State(state): State<AppState>, headers: HeaderMap) -> Response {
    finish(oauth_tokens_result(&state, &headers).await)
}

async fn oauth_tokens_result(state: &AppState, headers: &HeaderMap) -> Result<Answer, ApiError> {
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let rows = db::oauth_tokens_for_user(&client, &user.id).await?;
    let items: Vec<Value> = rows
        .iter()
        .map(|row| {
            let name = row
                .client_name
                .clone()
                .unwrap_or_else(|| row.name.trim_start_matches("OAuth: ").to_owned());
            json!({
                "object": "oauth_token",
                "id": row.id,
                "client": {
                    "id": row.oauth_client_id,
                    "name": name,
                    "url": oauth_client_url(row.oauth_client_id.as_deref(), row.redirect_uris.as_deref()),
                },
                "project": { "id": row.project_id, "name": row.project_name },
                "access": oauth_access(&row.permissions),
                "key_prefix": row.prefix,
                "created_at": row.created_at.timestamp_millis(),
                "last_used_at": row.last_used_at.map(|at| at.timestamp_millis()),
            })
        })
        .collect();
    Ok(ok(json!({ "object": "list", "items": items })))
}

/// `DELETE /auth/oauth_tokens/:id`.
async fn oauth_token_revoke(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key_id): Path<String>,
) -> Response {
    finish(oauth_token_revoke_result(&state, &headers, &key_id).await)
}

async fn oauth_token_revoke_result(
    state: &AppState,
    headers: &HeaderMap,
    key_id: &str,
) -> Result<Answer, ApiError> {
    if !has_dashboard_origin(headers) {
        return Err(dashboard_only());
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let Some((id, project_id, name)) = db::delete_oauth_token(&client, &user.id, key_id).await?
    else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            "That token was already revoked.",
        ));
    };
    db::audit_api_key_deleted(
        &client,
        &fr_core::ids::new_id("log", 12, &random_bytes()?),
        &project_id,
        &id,
        &name,
        &user.id,
        now,
    )
    .await?;
    Ok(ok(json!({ "ok": true, "id": id })))
}

// ---- Account projects and deletion ----------------------------------------------------------

/// `GET /auth/account/projects`.
async fn account_projects(State(state): State<AppState>, headers: HeaderMap) -> Response {
    finish(account_projects_result(&state, &headers).await)
}

async fn account_projects_result(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Answer, ApiError> {
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let projects = db::account_projects(&client, &user.id).await?;
    let cloud = state.edition() == Edition::Cloud;
    let plan_name = |plan: Option<&str>| -> Value {
        if !cloud {
            return json!({ "id": "self_hosted", "name": "Self-hosted" });
        }
        match plan {
            Some(plan) if matches!(account_plan_of(plan), "pro" | "enterprise") => {
                let id = account_plan_of(plan);
                json!({
                    "id": id,
                    "name": if id == "pro" { "Pro" } else { "Enterprise" },
                })
            }
            _ => json!({ "id": "none", "name": "No plan" }),
        }
    };
    let mut items: Vec<Value> = projects
        .iter()
        .map(|project| {
            json!({
                "object": "account_project",
                "id": project.id,
                "name": project.name,
                "role": project.role,
                "is_owner": project.owner_user_id.as_deref() == Some(user.id.as_str()),
                "members": project.members,
                "owner": match (&project.owner_user_id, &project.owner_name, &project.owner_email) {
                    (Some(id), name, Some(email)) => json!({ "id": id, "name": name, "email": email }),
                    _ => Value::Null,
                },
                "plan": plan_name(project.plan.as_deref()),
                "created_at": project.created_at.timestamp_millis(),
            })
        })
        .collect();
    items.sort_by(|a, b| {
        let owner = |value: &Value| i64::from(value["is_owner"].as_bool().unwrap_or(false));
        owner(b).cmp(&owner(a)).then_with(|| {
            a["name"]
                .as_str()
                .unwrap_or("")
                .cmp(b["name"].as_str().unwrap_or(""))
        })
    });
    Ok(ok(json!({
        "object": "list",
        "edition": if cloud { "cloud" } else { "self-hosted" },
        "items": items,
    })))
}

fn account_plan_of(plan: &str) -> &'static str {
    match plan {
        "pro" | "standard" => "pro",
        "enterprise" => "enterprise",
        _ => "none",
    }
}

/// Why the account cannot be deleted yet, as the TypeScript's `deletionBlockers` response maker.
async fn deletion_blockers(
    state: &AppState,
    client: &fr_db::Client,
    user: &fr_db::auth::UserRow,
) -> Result<Option<(ApiError, Value)>, ApiError> {
    let projects = db::memberships_with_people(client, &user.id).await?;
    let mut blocking: Vec<Value> = Vec::new();
    for project in &projects {
        let others: Vec<&(String, String)> = project
            .members
            .iter()
            .filter(|(member, _)| member != &user.id)
            .collect();
        if others.is_empty() {
            continue;
        }
        let reason = if project.owner_user_id.as_deref() == Some(user.id.as_str()) {
            Some("owner")
        } else if project.role == "admin" && !others.iter().any(|(_, role)| role == "admin") {
            Some("last_admin")
        } else {
            None
        };
        if let Some(reason) = reason {
            blocking.push(json!({
                "id": project.id,
                "name": project.name,
                "reason": reason,
                "members": project.members.len(),
            }));
        }
    }
    if !blocking.is_empty() {
        let some = |n: usize| {
            if n == 1 {
                "a project".to_owned()
            } else {
                format!("{n} projects")
            }
        };
        let names = |reason: &str| {
            blocking
                .iter()
                .filter(|project| project["reason"] == reason)
                .filter_map(|project| project["name"].as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        let owned = blocking
            .iter()
            .filter(|project| project["reason"] == "owner")
            .count();
        let admin = blocking.len() - owned;
        let mut parts = Vec::new();
        if owned > 0 {
            parts.push(format!(
                "Transfer ownership first: you own {} that other people use ({}). Transfer it in Project settings → General, or remove the other members.",
                some(owned),
                names("owner")
            ));
        }
        if admin > 0 {
            parts.push(format!(
                "Make someone else an admin first: you are the only admin of {} that other people use ({}). Change their role in Project settings → Collaborators.",
                some(admin),
                names("last_admin")
            ));
        }
        return Ok(Some((
            ApiError::with(
                StatusCode::CONFLICT,
                "ownership_transfer_required",
                parts.join(" "),
                json!({ "projects": blocking }),
            ),
            json!({ "projects": blocking }),
        )));
    }
    if state.edition() == Edition::Cloud
        && let Some(account) = db::billing_row(client, &user.id).await?
        && account_plan_of(&account.plan) == "pro"
        && ["active", "past_due"].contains(&account.status.as_str())
        && account.cancel_at.is_none()
    {
        return Ok(Some((
            ApiError::new(
                StatusCode::CONFLICT,
                "billing_active",
                "Cancel your Pro plan on the Billing page first, so you are not charged for a deleted account.",
            ),
            json!({}),
        )));
    }
    Ok(None)
}

/// The projects solo memberships delete, and the others the person leaves.
async fn solo_and_left(
    client: &fr_db::Client,
    user: &fr_db::auth::UserRow,
) -> Result<(Vec<(String, String)>, Vec<(String, String)>), ApiError> {
    let projects = db::memberships_with_people(client, &user.id).await?;
    let mut solo = Vec::new();
    let mut left = Vec::new();
    for project in projects {
        if project.members.len() <= 1 {
            solo.push((project.id, project.name));
        } else {
            left.push((project.id, project.name));
        }
    }
    Ok((solo, left))
}

/// `GET /auth/account/delete`: what the dialog needs before asking for confirmation.
async fn account_delete_preview(State(state): State<AppState>, headers: HeaderMap) -> Response {
    finish(account_delete_preview_result(&state, &headers).await)
}

async fn account_delete_preview_result(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Answer, ApiError> {
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    if let Some((error, _)) = deletion_blockers(state, &client, &user).await? {
        let body = error.body_value();
        let mut object = json!({ "object": "account_deletion", "allowed": false });
        if let (Value::Object(object), Value::Object(body)) = (&mut object, body) {
            for (key, value) in body {
                object.insert(key, value);
            }
        }
        return Ok(ok(object));
    }
    let (solo, left) = solo_and_left(&client, &user).await?;
    Ok(ok(json!({
        "object": "account_deletion",
        "allowed": true,
        "projects_deleted": solo.iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>(),
        "projects_left": left.iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>(),
    })))
}

/// `POST /auth/account/delete`.
async fn account_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    finish(account_delete_result(&state, &headers, &uri, &body).await)
}

async fn account_delete_result(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Answer, ApiError> {
    if !has_dashboard_origin(headers) {
        return Err(dashboard_only());
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let map = json_object(body);
    let Some(email) = map.get("email").and_then(Value::as_str) else {
        return Err(bad("Required"));
    };
    if email.chars().count() > 320 {
        return Err(bad("String must contain at most 320 character(s)"));
    }
    if norm_email(email) != user.email {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "confirmation_mismatch",
            format!("Type your email address, {}, to confirm.", user.email),
        ));
    }
    if let Some((error, _)) = deletion_blockers(state, &client, &user).await? {
        return Err(error);
    }
    match check_password(
        &client,
        &user,
        map.get("password").and_then(Value::as_str),
        now,
    )
    .await?
    {
        Ok(()) => {}
        Err(error) => return Err(error),
    }
    match check_code(
        state,
        &client,
        &user,
        map.get("code").and_then(Value::as_str),
        map.get("recovery_code").and_then(Value::as_str),
        now,
    )
    .await?
    {
        Ok(_) => {}
        Err(error) => return Err(error),
    }
    let (solo, left) = solo_and_left(&client, &user).await?;
    let mut log_ids: Vec<String> = Vec::with_capacity(left.len());
    for _ in 0..left.len() {
        log_ids.push(fr_core::ids::new_id("log", 12, &random_bytes()?));
    }
    let solo_ids: Vec<String> = solo.iter().map(|(id, _)| id.clone()).collect();
    let left_ids: Vec<String> = left.iter().map(|(id, _)| id.clone()).collect();
    db::delete_account(
        &client,
        &user.id,
        &user.email,
        user.name.as_deref(),
        &solo_ids,
        &left_ids,
        &log_ids,
        now,
    )
    .await?;
    let base = link_base(state, &request_origin(uri, headers));
    let project_names: Vec<String> = solo.iter().map(|(_, name)| name.clone()).collect();
    let _ = try_send(
        state,
        &user.email,
        account_deleted_mail(&base, &user.email, &project_names),
    )
    .await;
    Ok((
        StatusCode::OK,
        json!({
            "ok": true,
            "deleted": true,
            "projects_deleted": solo_ids,
        }),
        Some(cleared_cookie_header()),
    ))
}

// ---- Notifications --------------------------------------------------------------------------

/// `GET /auth/notifications`.
async fn notifications(State(state): State<AppState>, headers: HeaderMap) -> Response {
    finish(notifications_result(&state, &headers).await)
}

async fn notifications_result(state: &AppState, headers: &HeaderMap) -> Result<Answer, ApiError> {
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let mut rows = db::notification_projects(&client, &user.id).await?;
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    let projects: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "project": { "id": row.id, "name": row.name, "role": row.role },
                "weekly_summary": row.weekly_summary.unwrap_or(false),
                "experiment_results": row.experiment_results.unwrap_or(false),
                "anomaly_alerts": row.anomaly_alerts.unwrap_or(false),
                "anomaly_sensitivity": row.anomaly_sensitivity.clone().unwrap_or_else(|| "medium".to_owned()),
            })
        })
        .collect();
    Ok(ok(json!({
        "object": "notification_settings",
        "alert_emails": user.alert_emails,
        "integration_alert_emails": user.integration_alert_emails,
        "projects": projects,
    })))
}

/// `PUT /auth/notifications/:project_id`.
async fn notifications_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(project_id): Path<String>,
    body: Bytes,
) -> Response {
    finish(notifications_update_result(&state, &headers, &project_id, &body).await)
}

async fn notifications_update_result(
    state: &AppState,
    headers: &HeaderMap,
    project_id: &str,
    body: &[u8],
) -> Result<Answer, ApiError> {
    if !has_dashboard_origin(headers) {
        return Err(dashboard_only());
    }
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let map = json_object(body);
    for field in ["weekly_summary", "experiment_results", "anomaly_alerts"] {
        if let Some(value) = map.get(field)
            && !value.is_boolean()
        {
            return Err(bad("Expected boolean"));
        }
    }
    if let Some(value) = map.get("anomaly_sensitivity") {
        match value.as_str() {
            Some("low" | "medium" | "high") => {}
            _ => {
                return Err(bad(
                    "Invalid enum value. Expected 'low' | 'medium' | 'high'",
                ));
            }
        }
    }
    let member = client
        .query_opt(
            "select 1 from memberships where user_id = $1 and project_id = $2 limit 1",
            &[&user.id, &project_id],
        )
        .await?;
    if member.is_none() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            "Project not found.",
        ));
    }
    let existing = db::notification_pref(&client, &user.id, project_id).await?;
    let pref = db::NotificationPref {
        weekly_summary: map
            .get("weekly_summary")
            .and_then(Value::as_bool)
            .unwrap_or(existing.weekly_summary),
        experiment_results: map
            .get("experiment_results")
            .and_then(Value::as_bool)
            .unwrap_or(existing.experiment_results),
        anomaly_alerts: map
            .get("anomaly_alerts")
            .and_then(Value::as_bool)
            .unwrap_or(existing.anomaly_alerts),
        anomaly_sensitivity: map
            .get("anomaly_sensitivity")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or(existing.anomaly_sensitivity),
    };
    let saved = db::save_notification_pref(&client, &user.id, project_id, &pref, now).await?;
    Ok(ok(json!({
        "object": "project_notifications",
        "project_id": project_id,
        "weekly_summary": saved.weekly_summary,
        "experiment_results": saved.experiment_results,
        "anomaly_alerts": saved.anomaly_alerts,
        "anomaly_sensitivity": saved.anomaly_sensitivity,
    })))
}

fn notification_kind_label(kind: &str) -> &'static str {
    match kind {
        "weekly_summary" => "weekly summaries",
        "experiment_enough_data" | "experiment_ended" => "experiment results",
        "revenue_anomaly" => "revenue anomaly alerts",
        _ => "emails",
    }
}

fn unsubscribe_column(kind: &str) -> Option<&'static str> {
    UNSUBSCRIBE_COLUMNS
        .iter()
        .find(|(name, _)| *name == kind)
        .map(|(_, column)| *column)
}

fn token_shaped(token: &str) -> bool {
    let len = token.len();
    (20..=200).contains(&len)
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

/// `page(title, body, form?)` of `routes/lifecycle-public.ts`, content preserved.
fn page(title: &str, body: &str, form: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex\"><title>{}</title><style>body{{margin:0;background:#fff;color:#0A0A0A;font:15px/24px -apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif}}main{{max-width:480px;margin:15vh auto;padding:0 16px}}h1{{font-size:22px;line-height:30px;font-weight:600;letter-spacing:-.02em;margin:0 0 12px}}p{{color:#525252;margin:0 0 20px}}button{{height:36px;padding:0 16px;border:0;background:#0A0A0A;color:#fff;font:600 12px/1 inherit;letter-spacing:.05em;text-transform:uppercase;cursor:pointer}}@media (prefers-color-scheme:dark){{body{{background:#0A0A0A;color:#FAFAFA}}p{{color:#A3A3A3}}button{{background:#FAFAFA;color:#0A0A0A}}}}</style></head><body><main><h1>{}</h1><p>{}</p>{form}</main></body></html>",
        html_escape(title),
        html_escape(title),
        html_escape(body),
    )
}

fn html_answer(status: StatusCode, html: String) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        html,
    )
        .into_response()
}

/// `GET /auth/notifications/unsubscribe/:token`: a button, never an unsubscribe (mail scanners
/// open links).
async fn notification_unsubscribe_show(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Response {
    match notification_unsubscribe_target(&state, &token).await {
        Ok(None) => html_answer(
            StatusCode::NOT_FOUND,
            page(
                "Link not found",
                "This unsubscribe link is not valid. Choose your emails in Account settings → Notifications.",
                "",
            ),
        ),
        Ok(Some(send)) => html_answer(
            StatusCode::OK,
            page(
                "Unsubscribe?",
                &format!(
                    "Stop {} for {} to {}.",
                    notification_kind_label(&send.kind),
                    send.project_name,
                    send.email
                ),
                "<form method=\"post\"><button type=\"submit\">Unsubscribe</button></form>",
            ),
        ),
        Err(error) => error.into_response(),
    }
}

async fn notification_unsubscribe_target(
    state: &AppState,
    token: &str,
) -> Result<Option<db::NotificationSend>, ApiError> {
    if !token_shaped(token) {
        return Ok(None);
    }
    let client = connect(state).await?;
    let hash = fr_db::models::sha256_hex(token);
    let Some(send) = db::notification_send_by_token(&client, &hash).await? else {
        return Ok(None);
    };
    Ok(unsubscribe_column(&send.kind).map(|_| send))
}

/// `POST /auth/notifications/unsubscribe/:token` (also RFC 8058 one-click).
async fn notification_unsubscribe(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Response {
    match notification_unsubscribe_target(&state, &token).await {
        Ok(None) => html_answer(
            StatusCode::NOT_FOUND,
            page(
                "Link not found",
                "This unsubscribe link is not valid. Choose your emails in Account settings → Notifications.",
                "",
            ),
        ),
        Ok(Some(send)) => {
            let Some(column) = unsubscribe_column(&send.kind) else {
                return html_answer(
                    StatusCode::NOT_FOUND,
                    page(
                        "Link not found",
                        "This unsubscribe link is not valid. Choose your emails in Account settings → Notifications.",
                        "",
                    ),
                );
            };
            let now = crate::v2::request_now(&state);
            match connect(&state).await {
                Ok(client) => {
                    if let Err(error) = db::unsubscribe_notification(
                        &client,
                        &send.user_id,
                        &send.project_id,
                        column,
                        now,
                    )
                    .await
                    {
                        return ApiError::from(error).into_response();
                    }
                }
                Err(error) => return error.into_response(),
            }
            html_answer(
                StatusCode::OK,
                page(
                    "You are unsubscribed",
                    &format!(
                        "{} gets no more {} for {}. Turn them back on in Account settings → Notifications.",
                        send.email,
                        notification_kind_label(&send.kind),
                        send.project_name
                    ),
                    "",
                ),
            )
        }
        Err(error) => error.into_response(),
    }
}

// ---- Onboarding and growth emails -----------------------------------------------------------

async fn journey_target(
    state: &AppState,
    token: &str,
) -> Result<Option<db::JourneySend>, ApiError> {
    if !token_shaped(token) {
        return Ok(None);
    }
    let client = connect(state).await?;
    let hash = fr_db::models::sha256_hex(token);
    db::journey_send_by_token(&client, &hash)
        .await
        .map_err(Into::into)
}

const JOURNEY_NOT_FOUND: &str =
    "This link is not valid. Choose your emails in Account settings → Notifications.";

async fn journey_unsubscribe_show(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Response {
    match journey_target(&state, &token).await {
        Ok(None) => html_answer(
            StatusCode::NOT_FOUND,
            page("Link not found", JOURNEY_NOT_FOUND, ""),
        ),
        Ok(Some(user)) => html_answer(
            StatusCode::OK,
            page(
                "Unsubscribe?",
                &format!(
                    "Stop setup help, tips and product news to {}. Security, billing and alert emails still arrive.",
                    user.email
                ),
                "<form method=\"post\"><button type=\"submit\">Unsubscribe</button></form>",
            ),
        ),
        Err(error) => error.into_response(),
    }
}

async fn journey_unsubscribe(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    match journey_target(&state, &token).await {
        Ok(None) => html_answer(
            StatusCode::NOT_FOUND,
            page("Link not found", JOURNEY_NOT_FOUND, ""),
        ),
        Ok(Some(user)) => {
            let Some(client) = connect(&state).await.ok() else {
                return ApiError::Internal.into_response();
            };
            if let Err(error) = db::update_user_fields(
                &client,
                &user.user_id,
                &[("product_emails", db::UserField::Boolean(false))],
            )
            .await
            {
                return ApiError::from(error).into_response();
            }
            html_answer(
                StatusCode::OK,
                page(
                    "You are unsubscribed",
                    &format!(
                        "{} gets no more setup help, tips or product news. Turn them back on in Account settings → Notifications.",
                        user.email
                    ),
                    "",
                ),
            )
        }
        Err(error) => error.into_response(),
    }
}

fn journey_utm(path: &str) -> String {
    format!(
        "utm_source=fullrevenue&utm_medium=email&utm_campaign=journeys&utm_content=welcome_{path}"
    )
}

async fn journey_path_show(
    State(state): State<AppState>,
    Path(token): Path<String>,
    uri: Uri,
) -> Response {
    let query = uri.query().unwrap_or("");
    let path = query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == "path").then_some(value)
    });
    if path != Some("revenuecat") {
        return axum::response::Redirect::to(&format!(
            "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/getting-started/quickstart.md?{}",
            journey_utm("new")
        ))
        .into_response();
    }
    match journey_target(&state, &token).await {
        Ok(None) => html_answer(
            StatusCode::NOT_FOUND,
            page("Link not found", JOURNEY_NOT_FOUND, ""),
        ),
        Ok(Some(user)) => html_answer(
            StatusCode::OK,
            page(
                "Switching from RevenueCat?",
                &format!(
                    "We'll send {} the switching steps instead of the new-app ones: import, a side-by-side run, then turning RevenueCat off.",
                    user.email
                ),
                "<form method=\"post\"><input type=\"hidden\" name=\"path\" value=\"revenuecat\"><button type=\"submit\">Yes, show me how to switch</button></form>",
            ),
        ),
        Err(error) => error.into_response(),
    }
}

async fn journey_path(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    match journey_target(&state, &token).await {
        Ok(None) => html_answer(
            StatusCode::NOT_FOUND,
            page("Link not found", JOURNEY_NOT_FOUND, ""),
        ),
        Ok(Some(user)) => {
            let Some(client) = connect(&state).await.ok() else {
                return ApiError::Internal.into_response();
            };
            if let Err(error) = db::update_user_fields(
                &client,
                &user.user_id,
                &[(
                    "journey_path",
                    db::UserField::Text(Some("revenuecat".to_owned())),
                )],
            )
            .await
            {
                return ApiError::from(error).into_response();
            }
            axum::response::Redirect::to(&format!(
                "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/migrate.md?{}",
                journey_utm("revenuecat")
            ))
            .into_response()
        }
        Err(error) => error.into_response(),
    }
}

fn feedback_value(kind: &str, value: &str) -> bool {
    match kind {
        "nps" => (value.len() == 1 && value.chars().all(|c| c.is_ascii_digit())) || value == "10",
        "cancel" => !value.is_empty() && value.chars().count() <= 80,
        _ => false,
    }
}

fn feedback_title_show(kind: &str, value: &str) -> Option<(&'static str, String)> {
    match kind {
        "nps" => Some((
            "How likely are you to recommend FullRevenue?",
            format!("Your answer: {value} out of 10."),
        )),
        "cancel" => Some(("Why did you leave Pro?", format!("Your answer: {value}."))),
        _ => None,
    }
}

async fn journey_feedback_show(
    State(state): State<AppState>,
    Path(token): Path<String>,
    uri: Uri,
) -> Response {
    let query = uri.query().unwrap_or("");
    let params: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
        .into_owned()
        .collect();
    let kind = params.get("kind").map(String::as_str).unwrap_or("");
    let value = params.get("value").map(|value| value.trim()).unwrap_or("");
    let Some((title, shown)) = feedback_title_show(kind, value) else {
        return html_answer(
            StatusCode::NOT_FOUND,
            page("Link not found", JOURNEY_NOT_FOUND, ""),
        );
    };
    if !feedback_value(kind, value) {
        return html_answer(
            StatusCode::NOT_FOUND,
            page("Link not found", JOURNEY_NOT_FOUND, ""),
        );
    }
    match journey_target(&state, &token).await {
        Ok(None) => html_answer(
            StatusCode::NOT_FOUND,
            page("Link not found", JOURNEY_NOT_FOUND, ""),
        ),
        Ok(Some(_)) => {
            let n = if kind == "nps" {
                value.parse::<i64>().unwrap_or(-1)
            } else {
                -1
            };
            let ask = if n >= 9 {
                "Thank you. Could we quote you on our site? Write a sentence or two, and we'll ask before we use it."
            } else if (0..=6).contains(&n) {
                "Thank you for being honest. What should we fix first?"
            } else {
                "Anything you'd like to add? (optional)"
            };
            let form = format!(
                "<form method=\"post\"><input type=\"hidden\" name=\"kind\" value=\"{}\"><input type=\"hidden\" name=\"value\" value=\"{}\"><p><textarea name=\"comment\" rows=\"4\" maxlength=\"2000\" placeholder=\"{}\" style=\"width:100%;font:inherit;padding:10px;border:1px solid #E5E5E5;box-sizing:border-box\"></textarea></p><button type=\"submit\">Send</button></form>",
                html_escape(kind),
                html_escape(value),
                html_escape(ask),
            );
            html_answer(StatusCode::OK, page(title, &shown, &form))
        }
        Err(error) => error.into_response(),
    }
}

async fn journey_feedback(
    State(state): State<AppState>,
    Path(token): Path<String>,
    body: Bytes,
) -> Response {
    let form = url::form_urlencoded::parse(&body)
        .into_owned()
        .collect::<HashMap<String, String>>();
    let kind = form.get("kind").map(String::as_str).unwrap_or("");
    let value = form.get("value").map(|value| value.trim()).unwrap_or("");
    let comment = form
        .get("comment")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(2000).collect::<String>());
    if !feedback_value(kind, value) {
        return html_answer(
            StatusCode::NOT_FOUND,
            page("Link not found", JOURNEY_NOT_FOUND, ""),
        );
    }
    let Some(target) = (match journey_target(&state, &token).await {
        Ok(target) => target,
        Err(error) => return error.into_response(),
    }) else {
        return html_answer(
            StatusCode::NOT_FOUND,
            page("Link not found", JOURNEY_NOT_FOUND, ""),
        );
    };
    let now = crate::v2::request_now(&state);
    let Ok(client) = connect(&state).await else {
        return ApiError::Internal.into_response();
    };
    if let Err(error) = db::save_journey_feedback(
        &client,
        &target.user_id,
        kind,
        value,
        comment.as_deref(),
        now,
    )
    .await
    {
        return ApiError::from(error).into_response();
    }
    html_answer(
        StatusCode::OK,
        page(
            "Thank you",
            "Your answer reached the people who build FullRevenue. If you'd like to say more, reply to our email.",
            "",
        ),
    )
}

// ---- Stripe accounts and exchange rate -----------------------------------------------------

fn secret_set(credentials: &Value, hints: &Value, field: &str) -> bool {
    hints
        .get(field)
        .and_then(Value::as_str)
        .is_some_and(|value| !value.is_empty())
        || credentials
            .get(field)
            .and_then(|value| match value {
                Value::String(text) => Some(!text.trim().is_empty()),
                Value::Null => Some(false),
                _ => None,
            })
            .unwrap_or(false)
}

fn secret_hint(credentials: &Value, hints: &Value, field: &str) -> Option<String> {
    if let Some(hint) = hints
        .get(field)
        .and_then(Value::as_str)
        .filter(|hint| !hint.is_empty())
    {
        return Some(hint.to_owned());
    }
    credentials
        .get(field)
        .and_then(Value::as_str)
        .map(|value| fr_secrets::store_secret_hint(field, value))
}

fn connect_availability(state: &AppState) -> (bool, Option<String>) {
    let config = state.stripe_connect();
    let mut missing = Vec::new();
    if config
        .and_then(|config| config.client_id.as_ref())
        .is_none()
    {
        missing.push("FULLREVENUE_STRIPE_CONNECT_CLIENT_ID");
    }
    let has_key = config
        .is_some_and(|config| config.secret_key.is_some() || config.test_secret_key.is_some());
    if !has_key {
        missing.push("FULLREVENUE_STRIPE_CONNECT_SECRET_KEY");
    }
    let has_webhook = config.is_some_and(|config| !config.webhook_secrets.is_empty());
    if !has_webhook {
        missing.push("FULLREVENUE_STRIPE_CONNECT_WEBHOOK_SECRET");
    }
    // `connectModes`: a live mode needs a live key; test takes a test key or a test primary.
    let has_live_key = config
        .and_then(|config| config.secret_key.as_deref())
        .is_some_and(|key| !key.starts_with("sk_test_"));
    let has_test_key = config.is_some_and(|config| {
        config.test_secret_key.is_some()
            || config
                .secret_key
                .as_deref()
                .is_some_and(|key| key.starts_with("sk_test_"))
    });
    let available = missing.is_empty() && (has_live_key || has_test_key);
    let reason = if available {
        None
    } else if state.edition() == Edition::Cloud {
        Some("Connect with Stripe is not available on FullRevenue Cloud yet. Use a restricted key from your Stripe account instead, and add the Stripe webhook endpoint with its signing secret.".to_owned())
    } else {
        Some(format!(
            "Connect with Stripe is not set up on this server. Its operator needs a Stripe Connect platform and {}. Use a restricted key from your Stripe account instead, and add the Stripe webhook endpoint with its signing secret.",
            missing.join(", ")
        ))
    };
    (available, reason)
}

/// `GET /auth/stripe_accounts`.
async fn stripe_accounts(State(state): State<AppState>, headers: HeaderMap) -> Response {
    finish(stripe_accounts_result(&state, &headers).await)
}

async fn stripe_accounts_result(state: &AppState, headers: &HeaderMap) -> Result<Answer, ApiError> {
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let rows = db::stripe_account_rows(&client, &user.id).await?;
    let (available, reason) = connect_availability(state);
    let mut items: Vec<Value> = rows
        .iter()
        .filter(|row| secret_set(&row.credentials, &row.secret_hints, "stripe_connect_account_id"))
        .map(|row| {
            json!({
                "object": "stripe_account",
                "app": { "id": row.app_id, "name": row.app_name },
                "project": { "id": row.project_id, "name": row.project_name },
                "role": row.role,
                "account": secret_hint(&row.credentials, &row.secret_hints, "stripe_connect_account_id"),
                "mode": if row.credentials.get("stripe_connect_mode").and_then(Value::as_str) == Some("test") { "test" } else { "live" },
                "method": row.method,
                "charges_enabled": row.charges_enabled,
                "details_submitted": row.details_submitted,
                "connected_at": row.connected_at.map(|at| at.timestamp_millis()),
            })
        })
        .collect();
    items.sort_by(|a, b| {
        a["project"]["name"]
            .as_str()
            .unwrap_or("")
            .cmp(b["project"]["name"].as_str().unwrap_or(""))
            .then_with(|| {
                a["app"]["name"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["app"]["name"].as_str().unwrap_or(""))
            })
    });
    let connectable: Vec<Value> = rows
        .iter()
        .filter(|row| {
            !secret_set(
                &row.credentials,
                &row.secret_hints,
                "stripe_connect_account_id",
            ) && (row.role == "admin" || row.role == "developer")
        })
        .map(|row| {
            json!({
                "app": { "id": row.app_id, "name": row.app_name },
                "project": { "id": row.project_id, "name": row.project_name },
            })
        })
        .collect();
    Ok(ok(json!({
        "object": "list",
        "available": available,
        "unavailable_reason": reason,
        "items": items,
        "connectable_apps": connectable,
    })))
}

/// One cached FX day.
struct RateDay {
    source: &'static str,
    date: String,
    rates: HashMap<String, f64>,
}

/// `ratesOn` without the network: the cache on or before the day, then the nearest cached day,
/// then the bundled table, exactly the fallback order.
fn choose_rate(days: &[RateDay], source: &str, day: &str) -> (HashMap<String, f64>, String) {
    let table: Vec<&RateDay> = days.iter().filter(|row| row.source == source).collect();
    if let Some(hit) = table.iter().rfind(|row| row.date.as_str() <= day)
        && date_gap(&hit.date, day) <= 4
    {
        return (hit.rates.clone(), hit.date.clone());
    }
    let mut candidates: Vec<&RateDay> = table
        .iter()
        .copied()
        .filter(|row| row.date.as_str() <= day)
        .collect();
    candidates.extend(table.iter().copied().filter(|row| row.date.as_str() > day));
    if let Some(nearest) = candidates
        .into_iter()
        .min_by_key(|row| date_gap(&row.date, day))
    {
        return (nearest.rates.clone(), nearest.date.clone());
    }
    let (bundled_date, bundled) = if source == "ecb" {
        (fr_db::fx::BUNDLED_ECB_DATE, fr_db::fx::BUNDLED_ECB)
    } else {
        (fr_db::fx::BUNDLED_USD_DATE, fr_db::fx::BUNDLED_USD)
    };
    let map: HashMap<String, f64> = bundled
        .iter()
        .map(|(code, rate)| ((*code).to_owned(), *rate))
        .collect();
    (map, bundled_date.to_owned())
}

fn date_gap(from: &str, to: &str) -> i64 {
    let from = chrono::NaiveDate::parse_from_str(from, "%Y-%m-%d").ok();
    let to = chrono::NaiveDate::parse_from_str(to, "%Y-%m-%d").ok();
    match (from, to) {
        (Some(from), Some(to)) => (to - from).num_days().abs(),
        _ => i64::MAX,
    }
}

/// `GET /auth/fx?currency=EUR`.
async fn fx(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    finish(fx_result(&state, &headers, &uri).await)
}

async fn fx_result(state: &AppState, headers: &HeaderMap, uri: &Uri) -> Result<Answer, ApiError> {
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let query = uri.query().unwrap_or("");
    let requested = query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == "currency").then_some(value)
    });
    let currency = requested
        .map(str::to_uppercase)
        .unwrap_or_else(|| user.display_currency.to_uppercase());
    if !DISPLAY_CURRENCIES.contains(&currency.as_str()) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "parameter_error",
            format!("currency must be one of {}.", DISPLAY_CURRENCIES.join(", ")),
        ));
    }
    let today = now.format("%Y-%m-%d").to_string();
    if currency == "USD" {
        return Ok(ok(json!({
            "object": "fx_rate",
            "base": "USD",
            "currency": "USD",
            "rate": 1,
            "date": today,
            "source": "identity",
        })));
    }
    let rows = client
        .query(
            "select source, date, rates from fx_rates order by date asc",
            &[],
        )
        .await?;
    let days: Vec<RateDay> = rows
        .iter()
        .filter_map(|row| {
            let source: String = row.get("source");
            let source = match source.as_str() {
                "ecb" => "ecb",
                "usd" => "usd",
                _ => return None,
            };
            let rates = row
                .get::<_, Value>("rates")
                .as_object()
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|(key, value)| value.as_f64().map(|value| (key.clone(), value)))
                        .collect()
                })
                .unwrap_or_default();
            Some(RateDay {
                source,
                date: row.get("date"),
                rates,
            })
        })
        .collect();
    let day = if today.as_str() > chrono::Utc::now().format("%Y-%m-%d").to_string().as_str() {
        chrono::Utc::now().format("%Y-%m-%d").to_string()
    } else {
        today.clone()
    };
    let (ecb_rates, ecb_date) = choose_rate(&days, "ecb", &day);
    let mut source = "ecb";
    let mut date = ecb_date;
    let mut rate = match (ecb_rates.get(&currency), ecb_rates.get("USD")) {
        (Some(rate), Some(usd)) => Some(rate / usd),
        _ => None,
    };
    if rate.is_none() {
        let (usd_rates, usd_date) = choose_rate(&days, "usd", &day);
        rate = usd_rates.get(&currency).copied();
        date = usd_date;
        source = "currency-api";
    }
    let Some(rate) = rate else {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "server_error",
            "No exchange rate is available for that currency right now.",
        ));
    };
    let rounded = (rate * 1_000_000.0).round() / 1_000_000.0;
    Ok(ok(json!({
        "object": "fx_rate",
        "base": "USD",
        "currency": currency,
        "rate": rounded,
        "date": date,
        "source": source,
    })))
}

// ---- POST /auth/me --------------------------------------------------------------------------

/// `POST /auth/me`: display name, alert emails and the Interface/Date and region preferences.
pub(crate) async fn update_me(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match update_me_result(&state, &headers, &body).await {
        Ok((status, body, cookie)) => json_answer(status, body, cookie),
        Err(error) => error.into_response(),
    }
}

async fn update_me_result(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Answer, ApiError> {
    let now = crate::v2::request_now(state);
    let client = connect(state).await?;
    let user = current_user(state, &client, headers, now).await?;
    let map = json_object(body);

    let mut fields: Vec<(&str, db::UserField)> = Vec::new();
    if let Some(value) = map.get("name") {
        match value {
            Value::Null => fields.push(("name", db::UserField::Text(None))),
            Value::String(name) => {
                let trimmed = name.trim();
                if trimmed.chars().count() > 100 {
                    return Err(bad("String must contain at most 100 character(s)"));
                }
                fields.push((
                    "name",
                    db::UserField::Text(Some(trimmed).filter(|v| !v.is_empty()).map(str::to_owned)),
                ));
            }
            _ => return Err(bad("Expected string, received number")),
        }
    }
    for (field, column) in [
        ("alert_emails", "alert_emails"),
        ("integration_alert_emails", "integration_alert_emails"),
        ("insights_emails", "insights_emails"),
        ("product_emails", "product_emails"),
    ] {
        if let Some(value) = map.get(field) {
            let Some(value) = value.as_bool() else {
                return Err(bad("Expected boolean"));
            };
            fields.push((column, db::UserField::Boolean(value)));
        }
    }
    // `preferencesPatch`: theme, tint, week_start, display_currency.
    if let Some(value) = map.get("theme") {
        let theme = value.as_str().unwrap_or("");
        if !["system", "light", "dark"].contains(&theme) {
            return Err(bad("theme must be system, light or dark."));
        }
        fields.push(("theme", db::UserField::Text(Some(theme.to_owned()))));
    }
    if let Some(value) = map.get("tint") {
        match value {
            Value::Null => fields.push(("tint", db::UserField::Text(None))),
            Value::String(tint)
                if tint.len() == 7
                    && tint.starts_with('#')
                    && tint[1..].chars().all(|c| c.is_ascii_hexdigit()) =>
            {
                fields.push(("tint", db::UserField::Text(Some(tint.to_uppercase()))));
            }
            _ => {
                return Err(bad(
                    "tint must be a colour such as #2A78D6, or null for the default.",
                ));
            }
        }
    }
    if let Some(value) = map.get("week_start") {
        let Some(week_start) = value.as_i64().filter(|value| (0..=6).contains(value)) else {
            return Err(bad("week_start must be 0 (Sunday) to 6 (Saturday)."));
        };
        fields.push((
            "week_start",
            db::UserField::Integer(i32::try_from(week_start).unwrap_or(0)),
        ));
    }
    if let Some(value) = map.get("display_currency") {
        let currency = value.as_str().map(str::to_uppercase).unwrap_or_default();
        if !DISPLAY_CURRENCIES.contains(&currency.as_str()) {
            return Err(bad(format!(
                "display_currency must be one of {}.",
                DISPLAY_CURRENCIES.join(", ")
            )));
        }
        fields.push(("display_currency", db::UserField::Text(Some(currency))));
    }
    if let Some(value) = map.get("time_zone") {
        match value {
            Value::Null => {}
            Value::String(zone) => {
                if zone.chars().count() > 64 {
                    return Err(bad("String must contain at most 64 character(s)"));
                }
                if let Some(zone) = valid_time_zone(zone) {
                    fields.push(("time_zone", db::UserField::Text(Some(zone))));
                }
            }
            _ => return Err(bad("Expected string")),
        }
    }
    if let Some(value) = map.get("journey_path") {
        match value.as_str() {
            Some(path @ ("new" | "revenuecat")) => {
                fields.push(("journey_path", db::UserField::Text(Some(path.to_owned()))));
            }
            _ => {
                return Err(bad("Invalid enum value. Expected 'new' | 'revenuecat'"));
            }
        }
    }
    let row = if fields.is_empty() {
        Some(user.clone())
    } else {
        db::update_user_fields(&client, &user.id, &fields).await?
    };
    let Some(row) = row else {
        return Err(ApiError::from(not_signed_in()));
    };
    let recovery = if two_factor_on(&row) {
        fr_db::auth::recovery_codes_left(&client, &row.id).await?
    } else {
        0
    };
    let mut out = user_out_value(&row, recovery);
    out["pending_email"] =
        match fr_db::auth::pending_email_change(&client, &row.id, &row.email, now).await? {
            Some((email, expires_at)) => json!({
                "email": email,
                "expires_at": expires_at.timestamp_millis(),
            }),
            None => Value::Null,
        };
    Ok(ok(json!({ "user": out })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base32_round_trips() {
        let bytes = b"12345678901234567890";
        let encoded = base32_encode(bytes);
        assert_eq!(encoded, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(base32_decode(&encoded).unwrap(), bytes.to_vec());
        assert_eq!(
            base32_decode("gezd gnbv gy3t qojq gezd gnbv gy3t qojq").unwrap(),
            bytes.to_vec()
        );
        assert!(base32_decode("not-base32!").is_none());
    }

    #[test]
    fn totp_matches_rfc_6238() {
        // RFC 6238's SHA-1 secret ("12345678901234567890") at T=59: 94287082 (8 digits), so
        // 287082 with the six digits authenticator apps use.
        assert_eq!(hotp(b"12345678901234567890", 1).unwrap(), "287082");
        let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
        assert_eq!(verify_totp(secret, "287082", 59_000, None), Some(1));
        assert_eq!(verify_totp(secret, "28 70 82", 59_000, None), Some(1));
        // A step already accepted never matches again.
        assert_eq!(verify_totp(secret, "287082", 59_000, Some(1)), None);
        assert_eq!(verify_totp(secret, "287082", 59_000, Some(0)), Some(1));
        // ±1 step of drift.
        assert_eq!(verify_totp(secret, "287082", 89_000, None), Some(1));
        assert_eq!(verify_totp(secret, "287082", 149_000, None), None);
        assert_eq!(verify_totp(secret, "287082", 29_000, None), Some(1));
        assert_eq!(verify_totp(secret, "287082", 90_000, None), None);
        for wrong in ["", "28708", "2870821", "abcdef", "000000"] {
            assert_eq!(verify_totp(secret, wrong, 59_000, None), None, "{wrong}");
        }
    }

    #[test]
    fn recovery_codes_are_the_typescript_shape() {
        let codes = new_recovery_codes();
        assert_eq!(codes.len(), 10);
        for code in &codes {
            assert_eq!(code.len(), 11, "{code}");
            assert_eq!(code.as_bytes()[5], b'-');
            assert!(looks_like_recovery_code(code), "{code}");
            assert_eq!(normalize_recovery_code(code).len(), 10);
        }
        assert!(looks_like_recovery_code("ABCDE FGHIJ"));
        assert!(!looks_like_recovery_code("ABCDE-FGH!"));
    }

    #[test]
    fn otpauth_url_encodes_like_encode_uri_component() {
        assert_eq!(
            otpauth_url("ABC234", "e2e@fullrevenue.test", "FullRevenue"),
            "otpauth://totp/FullRevenue:e2e%40fullrevenue.test?secret=ABC234&issuer=FullRevenue&algorithm=SHA1&digits=6&period=30"
        );
        assert_eq!(encode_uri_component("a b/c?d=e&f"), "a%20b%2Fc%3Fd%3De%26f");
        assert_eq!(encode_uri_component("A-Z_a.z!~*'()"), "A-Z_a.z!~*'()");
    }

    #[test]
    fn public_session_ids_are_the_typescript_hash() {
        assert_eq!(public_session_id("abc123"), "7588c9a4ab88513147ccc048");
    }

    #[test]
    fn request_origin_honours_the_proxy_headers() {
        let uri: Uri = "http://localhost:8787/auth/me".parse().unwrap();
        let mut headers = HeaderMap::new();
        assert_eq!(request_origin(&uri, &headers), "http://localhost:8787");
        headers.insert("x-forwarded-host", "up.vocostar.com".parse().unwrap());
        headers.insert("x-forwarded-proto", "http".parse().unwrap());
        assert_eq!(request_origin(&uri, &headers), "http://up.vocostar.com");
        headers.remove("x-forwarded-proto");
        assert_eq!(request_origin(&uri, &headers), "https://up.vocostar.com");
        let plain: Uri = "http://127.0.0.1:8787/auth/me".parse().unwrap();
        let mut loopback = HeaderMap::new();
        loopback.insert("x-forwarded-host", "localhost:8787".parse().unwrap());
        assert_eq!(request_origin(&plain, &loopback), "http://localhost:8787");
    }

    #[test]
    fn signup_body_follows_the_zod_object() {
        let map = object(
            br#"{"email":"  E2E@FullRevenue.Test ","password":"e2e-password-1","name":" Demo ","project_name":"My project","time_zone":"Europe/Berlin","ref":"PaRtNer"}"#,
        );
        let parsed = parse_signup(&map).unwrap();
        assert_eq!(parsed.email, "e2e@fullrevenue.test");
        assert_eq!(parsed.name.as_deref(), Some(" Demo "));
        assert_eq!(parsed.project_name.as_deref(), Some("My project"));
        assert_eq!(parsed.time_zone.as_deref(), Some("Europe/Berlin"));
        assert_eq!(parsed.referred_by.as_deref(), Some("partner"));

        for (body, message) in [
            (
                r#"{"email":"e2e","password":"e2e-password-1"}"#,
                "Enter a valid email address.",
            ),
            (
                r#"{"email":"e2e@fullrevenue.test","password":"short"}"#,
                "Use at least 8 characters for your password.",
            ),
            (r#"{"email":"e2e@fullrevenue.test"}"#, "Required"),
        ] {
            assert_eq!(parse_signup(&object(body.as_bytes())).unwrap_err(), message);
        }
        let tz = object(
            br#"{"email":"e2e@fullrevenue.test","password":"e2e-password-1","time_zone":"Not/AZone!"}"#,
        );
        assert!(parse_signup(&tz).unwrap().time_zone.is_none());
    }

    #[test]
    fn invite_errors_match_the_typescript() {
        assert_eq!(
            invite_problem(db::InviteProblem::Expired),
            (
                "expired",
                "This invite has expired. Ask the person who invited you for a new one."
            )
        );
        assert_eq!(
            invite_problem(db::InviteProblem::Accepted).1,
            "This invite was already accepted."
        );
        assert_eq!(
            invite_problem(db::InviteProblem::Revoked).1,
            "This invite is no longer valid."
        );
    }

    #[test]
    fn rate_limits_are_the_typescript_constants() {
        assert_eq!(RESET_LIMITS, (5, 15 * 60_000, 3, 60 * 60_000));
        assert_eq!(RESEND_LIMIT, (5, 60 * 60_000));
        assert_eq!(CODES_PER_USER, (10, 15 * 60_000));
        assert_eq!(PER_CHALLENGE, (5, 10 * 60_000));
        assert_eq!(PASSWORD_CHECKS, (10, 15 * 60_000));
        assert_eq!(EMAIL_CHANGES, (5, 60 * 60_000));
    }

    #[test]
    fn description_agent_matches_the_typescript() {
        assert_eq!(
            describe_agent(Some(
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/126.0 Safari/537.36"
            )),
            ("Chrome".to_owned(), "macOS".to_owned())
        );
        assert_eq!(describe_agent(None), ("Unknown".to_owned(), String::new()));
    }
}

#[cfg(test)]
mod database_tests {
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::body::Body;
    use axum::http::{HeaderMap, Method, Request, StatusCode, header};
    use chrono::{DateTime, Utc};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::*;
    use crate::state::{MailFuture, Mailer, OutgoingMail};
    use fr_test_support::{TestDb, connect_ready};

    const TS_HASH: &str =
        "pbkdf2$100000$AAECAwQFBgcICQoLDA0ODw==$YZD1aGdRMKf5iQwEyzhKA5xkk0zoj8dwvWiSScbdJas=";
    const TS_PASSWORD: &str = "e2e-password-1";

    #[derive(Default)]
    struct SessionStart {
        inner: Mutex<Vec<OutgoingMail>>,
    }

    impl Mailer for SessionStart {
        fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
            self.inner.lock().unwrap().push(mail);
            Box::pin(async { Ok(true) })
        }
    }

    impl SessionStart {
        fn token_for(&self, path: &str) -> String {
            let mails = self.inner.lock().unwrap();
            for mail in mails.iter().rev() {
                let Some(start) = mail.text.find(path) else {
                    continue;
                };
                let rest = &mail.text[start + path.len()..];
                let token = rest
                    .split(|c: char| c == '&' || c.is_whitespace() || c == ')')
                    .next()
                    .unwrap();
                if !token.is_empty() {
                    return token.to_owned();
                }
            }
            panic!("no {path} link in {} mails", mails.len());
        }
    }

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    }

    async fn call(
        router: &Router,
        method: Method,
        uri: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> (StatusCode, HeaderMap, Value) {
        let mut request = Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let request = request
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_owned())))
            .unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        (status, headers, body)
    }

    fn cookie_of(headers: &HeaderMap) -> String {
        headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find(|value| value.starts_with("fr_session="))
            .expect("a session cookie")
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    }

    async fn login(router: &Router, email: &str, password: &str) -> (StatusCode, HeaderMap, Value) {
        let body = json!({ "email": email, "password": password }).to_string();
        call(router, Method::POST, "/auth/login", &[], Some(&body)).await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn account_endpoints_match_the_typescript() {
        let database = TestDb::start("").await;
        let url = database.url();
        let db = connect_ready(&url).await;

        let now = at("2026-09-01T12:00:00Z");
        db.execute(
            "insert into users (id, email, name, password_hash, created_at) values \
             ('usr_e2e', 'e2e@fullrevenue.test', 'Demo owner', $1, $2)",
            &[&TS_HASH, &now],
        )
        .await
        .unwrap();
        db.execute(
            "insert into projects (id, name, owner_user_id, created_at) values \
             ('proj_scanner', 'Scanner', 'usr_e2e', $1)",
            &[&now],
        )
        .await
        .unwrap();
        db.execute(
            "insert into memberships (user_id, project_id, role) values ('usr_e2e', 'proj_scanner', 'admin')",
            &[],
        )
        .await
        .unwrap();

        let mail = Arc::new(SessionStart::default());
        let state = AppState::with_clock(url.clone(), now)
            .with_public_url(Some("https://app.fullrevenue.test".to_owned()))
            .with_mailer(mail.clone());
        let router = crate::auth::routes().with_state(state);

        // Sign-in and `GET /auth/sessions`: one current session, method password.
        let (status, headers, body) = login(&router, "e2e@fullrevenue.test", TS_PASSWORD).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let cookie = cookie_of(&headers);
        let (status, _, body) = call(
            &router,
            Method::GET,
            "/auth/sessions",
            &[("cookie", &cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["object"], "list");
        assert_eq!(body["items"][0]["current"], true);
        assert_eq!(body["items"][0]["method"], "password");
        assert_eq!(body["items"][0]["id"].as_str().unwrap().len(), 24);
        assert!(body["items"][0].get("browser").is_some());
        let (status, _, body) = call(
            &router,
            Method::DELETE,
            "/auth/sessions/000000000000000000000000",
            &[("cookie", &cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["type"], "resource_missing");

        // 401 without a session, 403 for a cross-site write.
        for (method, uri) in [
            (Method::GET, "/auth/sessions"),
            (Method::GET, "/auth/notifications"),
            (Method::GET, "/auth/account/projects"),
            (Method::GET, "/auth/stripe_accounts"),
            (Method::GET, "/auth/fx"),
        ] {
            let (status, _, _) = call(&router, method, uri, &[], None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        }
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/sessions/revoke_others",
            &[("cookie", &cookie), ("sec-fetch-site", "cross-site")],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["type"], "authorization_error");

        // POST /auth/me updates the profile and the Interface/Date preferences.
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/me",
            &[("cookie", &cookie)],
            Some(
                r##"{"name":"  Renamed  ","theme":"dark","tint":"#2a78d6","week_start":1,"display_currency":"eur","journey_path":"revenuecat","product_emails":false}"##,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["user"]["name"], "Renamed");
        assert_eq!(body["user"]["preferences"]["theme"], "dark");
        assert_eq!(body["user"]["preferences"]["tint"], "#2A78D6");
        assert_eq!(body["user"]["preferences"]["display_currency"], "EUR");
        assert_eq!(body["user"]["journey_path"], "revenuecat");
        assert_eq!(body["user"]["product_emails"], false);
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/me",
            &[("cookie", &cookie)],
            Some(r#"{"theme":"neon"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["message"], "theme must be system, light or dark.");
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/me",
            &[("cookie", &cookie)],
            Some(r#"{"week_start":9}"#),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            body["message"],
            "week_start must be 0 (Sunday) to 6 (Saturday)."
        );

        // Account projects and notifications: the seeded project, plan self-hosted.
        let (status, _, body) = call(
            &router,
            Method::GET,
            "/auth/account/projects",
            &[("cookie", &cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["edition"], "self-hosted");
        assert_eq!(body["items"][0]["id"], "proj_scanner");
        assert_eq!(body["items"][0]["plan"]["id"], "self_hosted");
        assert_eq!(body["items"][0]["members"], 1);
        assert_eq!(body["items"][0]["is_owner"], true);

        let (status, _, body) = call(
            &router,
            Method::GET,
            "/auth/notifications",
            &[("cookie", &cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["projects"][0]["weekly_summary"], false);
        assert_eq!(body["projects"][0]["anomaly_sensitivity"], "medium");
        let (status, _, body) = call(
            &router,
            Method::PUT,
            "/auth/notifications/proj_scanner",
            &[("cookie", &cookie), ("content-type", "application/json")],
            Some(r#"{"weekly_summary":true,"anomaly_sensitivity":"high"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["weekly_summary"], true);
        assert_eq!(body["anomaly_sensitivity"], "high");
        let (status, _, body) = call(
            &router,
            Method::PUT,
            "/auth/notifications/proj_missing",
            &[("cookie", &cookie)],
            Some("{}"),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["type"], "resource_missing");

        // 2fa setup -> enable with the code from the pending secret.
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/2fa/setup",
            &[("cookie", &cookie), ("content-type", "application/json")],
            Some(&json!({ "password": TS_PASSWORD }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let secret = body["secret"].as_str().unwrap().to_owned();
        assert!(
            body["otpauth_url"]
                .as_str()
                .unwrap()
                .starts_with("otpauth://totp/")
        );
        let code = hotp(
            &base32_decode(&secret).unwrap(),
            totp_step(now.timestamp_millis()) as u64,
        )
        .unwrap();
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/2fa/enable",
            &[("cookie", &cookie), ("content-type", "application/json")],
            Some(&json!({ "code": code }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["enabled"], true);
        let recovery_codes: Vec<String> = body["recovery_codes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|code| code.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(recovery_codes.len(), 10);
        let recovery = recovery_codes[0].clone();

        // Sign-in now needs the second step; a wrong code is 401, a recovery code works.
        let (status, _, body) = login(&router, "e2e@fullrevenue.test", TS_PASSWORD).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["two_factor_required"], true);
        let challenge = body["challenge"].as_str().unwrap().to_owned();
        let (status, _, _) = call(
            &router,
            Method::POST,
            "/auth/login/2fa",
            &[],
            Some(&json!({ "challenge": challenge, "code": "000000" }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        // The challenge is single use: reusing it after a failure is still the same row.
        let (status, headers, body) = call(
            &router,
            Method::POST,
            "/auth/login/2fa",
            &[],
            Some(&json!({ "challenge": challenge, "recovery_code": recovery }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["recovery_codes_left"], 9);
        let two_factor_cookie = cookie_of(&headers);

        // A recovery code cannot be used twice.
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/2fa/disable",
            &[("cookie", &two_factor_cookie)],
            Some(&json!({ "recovery_code": recovery }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["type"], "invalid_code");
        // A fresh recovery code turns two-factor off.
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/2fa/disable",
            &[("cookie", &two_factor_cookie)],
            Some(&json!({ "recovery_code": recovery_codes[1] }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["enabled"], false);
        let (status, _, body) = call(
            &router,
            Method::GET,
            "/auth/me",
            &[("cookie", &two_factor_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["user"]["two_factor"]["enabled"], false);
        assert_eq!(body["user"]["two_factor"]["recovery_codes_left"], 0);
        // Turning it off twice is the 409.
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/2fa/disable",
            &[("cookie", &two_factor_cookie)],
            Some("{}"),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["type"], "not_enabled");

        // Password change: wrong password is 400 invalid_password, the right one revokes the
        // other session.
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/password/change",
            &[("cookie", &two_factor_cookie)],
            Some(r#"{"current_password":"wrong","new_password":"new-password-2"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["type"], "invalid_password");
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/password/change",
            &[("cookie", &two_factor_cookie)],
            Some(
                &json!({ "current_password": TS_PASSWORD, "new_password": "new-password-2" })
                    .to_string(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["sessions_revoked"], 1);
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/password/change",
            &[("cookie", &two_factor_cookie)],
            Some(
                &json!({ "current_password": "new-password-2", "new_password": "new-password-2" })
                    .to_string(),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            body["message"],
            "The new password is the same as the current one."
        );

        // Password reset: the mail carries the token; check, then reset (2fa off signs in here).
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/password/forgot",
            &[
                ("content-type", "application/json"),
                ("x-forwarded-for", "203.0.113.9"),
            ],
            Some(r#"{"email":"e2e@fullrevenue.test"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["ok"], true);
        assert_eq!(
            body["message"],
            "If an account uses this email, we sent it a link to reset the password. The link expires in 1 hour."
        );
        let reset_token = mail.token_for("reset-password?token=");
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/password/check",
            &[],
            Some(&json!({ "token": reset_token }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["valid"], true);
        assert_eq!(body["email"], "e2e@fullrevenue.test");
        let (status, headers, body) = call(
            &router,
            Method::POST,
            "/auth/password/reset",
            &[],
            Some(&json!({ "token": reset_token, "password": "reset-password-3" }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["ok"], true);
        let reset_cookie = cookie_of(&headers);
        // A reset link works once.
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/password/reset",
            &[],
            Some(&json!({ "token": reset_token, "password": "reset-password-4" }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["type"], "token_invalid");
        assert_eq!(body["reason"], "used");

        // Email change: the new address gets the link and the old one a notice.
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/email/change",
            &[
                ("cookie", &reset_cookie),
                ("content-type", "application/json"),
            ],
            Some(r#"{"new_email":"moved@fullrevenue.test","password":"reset-password-3"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["pending_email"]["email"], "moved@fullrevenue.test");
        assert_eq!(body["notice_sent"], true);
        let (_status, _, body) = call(
            &router,
            Method::GET,
            "/auth/me",
            &[("cookie", &reset_cookie)],
            None,
        )
        .await;
        assert_eq!(
            body["user"]["pending_email"]["email"],
            "moved@fullrevenue.test"
        );
        let confirm_token = mail.token_for("confirm-email?token=");
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/email/change/confirm",
            &[],
            Some(&json!({ "token": confirm_token }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["email"], "moved@fullrevenue.test");
        // The old address no longer signs in; the new one does.
        let (status, _, _) = login(&router, "e2e@fullrevenue.test", "reset-password-3").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, headers, body) =
            login(&router, "moved@fullrevenue.test", "reset-password-3").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let moved_cookie = cookie_of(&headers);

        // Sign up (self-hosted, open for this test state).
        let open = AppState::with_clock(url.clone(), now)
            .with_signup(crate::state::SignupMode::Open)
            .with_mailer(mail.clone());
        let router = crate::auth::routes().with_state(open);
        let (status, headers, body) = call(
            &router,
            Method::POST,
            "/auth/signup",
            &[("content-type", "application/json")],
            Some(r#"{"email":"New@Example.test","password":"new-password-1","project_name":"Fresh"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let new_cookie = cookie_of(&headers);
        let (status, _, body) = call(
            &router,
            Method::GET,
            "/auth/me",
            &[("cookie", &new_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["user"]["email"], "new@example.test");
        assert_eq!(body["projects"][0]["name"], "Fresh");
        // The same address again is 409.
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/signup",
            &[],
            Some(r#"{"email":"new@example.test","password":"new-password-1"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["type"], "conflict");

        // Email verification: resend writes the link, the link verifies once.
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/email/verify/resend",
            &[("cookie", &new_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["email"], "new@example.test");
        let verify_token = mail.token_for("verify-email?token=");
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/email/verify",
            &[],
            Some(&json!({ "token": verify_token }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["ok"], true);
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/email/verify",
            &[],
            Some(&json!({ "token": verify_token }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["reason"], "used");
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/email/verify/resend",
            &[("cookie", &new_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["already_verified"], true);

        // One-click unsubscribe links (no session) turn one kind off for one project.
        let unsub_token = "unsubscribe-token-abcdefghijklmnopqrstuvwxyz";
        db.execute(
            "insert into notification_sends (user_id, project_id, kind, key, token_hash, sent_at) \
             values ('usr_e2e', 'proj_scanner', 'weekly_summary', '2026-08-31', $1, $2)",
            &[&fr_db::models::sha256_hex(unsub_token), &now],
        )
        .await
        .unwrap();
        let (status, headers, _) = call(
            &router,
            Method::GET,
            &format!("/auth/notifications/unsubscribe/{unsub_token}"),
            &[],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            headers
                .get(header::CONTENT_TYPE)
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("text/html")
        );
        let (status, _, _) = call(
            &router,
            Method::POST,
            &format!("/auth/notifications/unsubscribe/{unsub_token}"),
            &[],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let weekly: bool = db
            .query_one(
                "select weekly_summary from notification_prefs \
                 where user_id = 'usr_e2e' and project_id = 'proj_scanner'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert!(!weekly);
        let (status, _, _) = call(
            &router,
            Method::GET,
            "/auth/notifications/unsubscribe/short",
            &[],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // The onboarding email's one-click unsubscribe turns product emails off.
        let journey_token = "journey-token-abcdefghijklmnopqrstuvwxyz";
        db.execute(
            "insert into journey_sends (user_id, step, token_hash, sent_at) \
             values ('usr_e2e', 'welcome', $1, $2)",
            &[&fr_db::models::sha256_hex(journey_token), &now],
        )
        .await
        .unwrap();
        let (status, _, _) = call(
            &router,
            Method::POST,
            &format!("/auth/journeys/unsubscribe/{journey_token}"),
            &[],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let product_emails: bool = db
            .query_one("select product_emails from users where id = 'usr_e2e'", &[])
            .await
            .unwrap()
            .get(0);
        assert!(!product_emails);

        // The address another account owns is the 409.
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/email/change",
            &[("cookie", &moved_cookie)],
            Some(r#"{"new_email":"new@example.test","password":"reset-password-3"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["type"], "email_taken");
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/email/change",
            &[("cookie", &moved_cookie)],
            Some(r#"{"new_email":"cancel@fullrevenue.test","password":"reset-password-3"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, _, body) = call(
            &router,
            Method::DELETE,
            "/auth/email/change",
            &[("cookie", &moved_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["pending_email"], Value::Null);

        // Invites: the dashboard creates them in the settings block; show and accept are here.
        let (_, _, me) = call(
            &router,
            Method::GET,
            "/auth/me",
            &[("cookie", &new_cookie)],
            None,
        )
        .await;
        let fresh_project = me["projects"][0]["id"].as_str().unwrap().to_owned();
        let invite_token = "invite-token-abcdefghijklmnopqrstuvwxyz";
        db.execute(
            "insert into invites (id, project_id, email, role, token_hash, invited_by, \
             expires_at, last_sent_at, created_at) values ('inv_test', $1, \
             'moved@fullrevenue.test', 'viewer', $2, 'usr_e2e', $3, $4, $4)",
            &[
                &fresh_project,
                &fr_db::models::sha256_hex(invite_token),
                &(now + chrono::Duration::days(7)),
                &now,
            ],
        )
        .await
        .unwrap();
        let (status, _, body) = call(
            &router,
            Method::GET,
            &format!("/auth/invites/{invite_token}"),
            &[],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["account_exists"], true);
        assert_eq!(body["project"]["id"], fresh_project);
        assert_eq!(body["email"], "moved@fullrevenue.test");
        assert_eq!(body["invited_by"]["name"], "Renamed");
        let (status, _, body) = call(
            &router,
            Method::POST,
            &format!("/auth/invites/{invite_token}/accept"),
            &[("cookie", &new_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["type"], "invite_email_mismatch");
        let (status, _, body) = call(
            &router,
            Method::POST,
            &format!("/auth/invites/{invite_token}/accept"),
            &[("cookie", &moved_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["project_id"], fresh_project);
        // It works once.
        let (status, _, body) = call(
            &router,
            Method::POST,
            &format!("/auth/invites/{invite_token}/accept"),
            &[("cookie", &moved_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["type"], "invite_invalid");

        // OAuth tokens: a key granted to an MCP client is listed and revoked with its audit entry.
        db.execute(
            "insert into oauth_clients (id, name, redirect_uris, created_at) values \
             ('https://client.example.test/meta', 'Claude', '[\"https://client.example.test/cb\"]', $1)",
            &[&now],
        )
        .await
        .unwrap();
        db.execute(
            "insert into api_keys (id, project_id, name, hash, prefix, permissions, \
             created_by_user_id, oauth_client_id, created_at) values ('key_oauth', $1, \
             'OAuth: Claude', 'hash_oauth', 'sk_oauth', $2, 'usr_e2e', \
             'https://client.example.test/meta', $3)",
            &[
                &fresh_project,
                &json!([
                    "project_configuration:apps:read_write",
                    "customer_information:subscriptions:read_write"
                ]),
                &now,
            ],
        )
        .await
        .unwrap();
        let (status, _, body) = call(
            &router,
            Method::GET,
            "/auth/oauth_tokens",
            &[("cookie", &moved_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["items"].as_array().unwrap().len(), 1);
        assert_eq!(body["items"][0]["client"]["name"], "Claude");
        assert_eq!(body["items"][0]["access"], "read_write_support");
        assert_eq!(body["items"][0]["key_prefix"], "sk_oauth");
        let (status, _, body) = call(
            &router,
            Method::DELETE,
            "/auth/oauth_tokens/key_oauth",
            &[("cookie", &moved_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, _, body) = call(
            &router,
            Method::DELETE,
            "/auth/oauth_tokens/key_oauth",
            &[("cookie", &moved_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["type"], "resource_missing");
        let audit: i64 = db
            .query_one(
                "select count(*)::bigint from audit_logs where action_type = 'api_key_deleted' \
                 and target_identifier = 'key_oauth'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(audit, 1);
        // fx: USD is the identity; an unknown currency is a 400.
        let (status, _, body) = call(
            &router,
            Method::GET,
            "/auth/fx?currency=USD",
            &[("cookie", &moved_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["rate"], 1);
        assert_eq!(body["source"], "identity");
        let (status, _, body) = call(
            &router,
            Method::GET,
            "/auth/fx?currency=XYZ",
            &[("cookie", &moved_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["type"], "parameter_error");

        // Stripe accounts: none, with the self-hosted explanation.
        let (status, _, body) = call(
            &router,
            Method::GET,
            "/auth/stripe_accounts",
            &[("cookie", &moved_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["available"], false);
        assert_eq!(body["items"].as_array().unwrap().len(), 0);

        // An owner who shares a project cannot delete the account yet (409 with the projects).
        db.execute(
            "insert into memberships (user_id, project_id, role) values \
             ('usr_e2e', 'proj_scanner', 'admin') on conflict do nothing",
            &[],
        )
        .await
        .unwrap();
        db.execute(
            "insert into memberships (user_id, project_id, role) values \
             ('usr_e2e', 'proj_scanner', 'admin') on conflict do nothing",
            &[],
        )
        .await
        .unwrap();
        // The new account joins Scanner as a viewer so the owner cannot delete it.
        db.execute(
            "insert into memberships (user_id, project_id, role) values \
             ((select id from users where email = 'new@example.test'), 'proj_scanner', 'viewer') \
             on conflict do nothing",
            &[],
        )
        .await
        .unwrap();
        let (status, _, body) = call(
            &router,
            Method::GET,
            "/auth/account/delete",
            &[("cookie", &moved_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["allowed"], false);
        assert_eq!(body["type"], "ownership_transfer_required");
        assert_eq!(body["projects"][0]["reason"], "owner");
        db.execute(
            "delete from memberships where project_id = 'proj_scanner' \
             and user_id = (select id from users where email = 'new@example.test')",
            &[],
        )
        .await
        .unwrap();
        // The invited owner leaves Fresh, so the new account owns only a solo project.
        db.execute(
            "delete from memberships where user_id = 'usr_e2e' \
             and project_id = (select id from projects where name = 'Fresh')",
            &[],
        )
        .await
        .unwrap();

        // Deletion preview and the 409 confirmation mismatch, then the deletion itself.
        let (status, _, body) = call(
            &router,
            Method::GET,
            "/auth/account/delete",
            &[("cookie", &new_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["allowed"], true);
        assert_eq!(body["projects_deleted"][0]["name"], "Fresh");
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/account/delete",
            &[("cookie", &new_cookie)],
            Some(r#"{"email":"wrong@example.test"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["type"], "confirmation_mismatch");
        let (status, _, body) = call(
            &router,
            Method::POST,
            "/auth/account/delete",
            &[("cookie", &new_cookie)],
            Some(r#"{"email":"new@example.test","password":"new-password-1"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["deleted"], true);
        assert_eq!(body["projects_deleted"].as_array().unwrap().len(), 1);

        // The session is gone with the account.
        let (status, _, _) = call(
            &router,
            Method::GET,
            "/auth/me",
            &[("cookie", &new_cookie)],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}
