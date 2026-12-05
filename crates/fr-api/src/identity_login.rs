//! App sign-in: `POST /v1/auth/login` of the SDK's token login.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/identity.ts` (`login`, `appOf`, `bodyOf`, `str`, `guarded`, `json`, the
//!   `OPTIONS /auth/*` preflight, `appOnly`);
//! - `apps/server/src/services/identity/sessions.ts` (`signIn`, `METHODS`, `kindsFor`, `issue`);
//! - `apps/server/src/services/identity/verify.ts` (`verifyIdToken`, reused through
//!   [`crate::project_auth::verify_id_token`]);
//! - `apps/server/src/repo/customers.ts` (`getOrCreateCustomer`, `identify`, reused through
//!   [`crate::sdk::identify_customer`]).
//!
//! Wire rules kept exactly:
//! - the caller is the app's public SDK key as `Authorization: Bearer`; anything else is a 401
//!   `7225`;
//! - the body is `{ method, id_token?, link_to_id?, scope? }`; a missing `method` is a 400 `7226`;
//! - Auth off, anonymous off, an unknown method and a missing provider kind are 403 `7224`;
//! - a Firebase or OIDC ID token is verified against the enabled providers of that kind, chosen by
//!   its `iss` (the first provider when no issuer matches), and the identity link is created or its
//!   `logins`/`last_login_at` advanced; `link_to_id` runs the SDK's `logIn` merge first;
//! - an anonymous sign-in mints `$RCAnonymousID:` + 32 hex characters and creates its customer;
//! - the session row keeps only the refresh token's hash (30 days), and stale sessions go a day
//!   after they expire;
//! - the answer is the same token document as `POST /auth/token`, with `X-RevenueCat-Request-Time`,
//!   `cache-control: no-store` and the SDK's CORS headers.
//!
//! Known gaps versus the TypeScript (recorded in the block report): `POST /auth/login` without an
//! `Authorization` header is still the dashboard's sign-in (the Rust dashboard handler owns that
//! path). A `link_to_id` merge records SUBSCRIBER_ALIAS (`X-Is-Sandbox: true` tags it sandbox).

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodFilter, on};
use chrono::Duration;
use serde_json::Value;

use crate::AppState;
use crate::identity::{
    IdentityError, app_of, body_of, error_response, identity_json, issuer_of, str_of,
};
use crate::v2::{database, utf16_len};

/// `METHODS` in `sessions.ts`.
const METHODS: [&str; 6] = [
    "anonymous",
    "firebase",
    "oidc",
    "google",
    "apple",
    "facebook",
];

/// The routes this module owns (merged by [`crate::identity::routes`]).
pub(crate) fn routes() -> axum::Router<AppState> {
    axum::Router::new()
        .route(
            "/v1/auth/login",
            on(MethodFilter::POST, login).fallback(not_found),
        )
        // `r.options("/auth/*", preflight)`: the SDK's login preflight (the token/revoke routes
        // answer theirs in `identity.rs`). No fallback here: the dashboard's `POST /auth/login`
        // owns the path's fallback, and axum refuses to merge two fallbacks.
        .route(
            "/auth/login",
            on(MethodFilter::OPTIONS, crate::identity::preflight),
        )
}

async fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "404 Not Found").into_response()
}

/// `POST /v1/auth/login`, and `/auth/login` when the request carries an `Authorization` header
/// (`appOnly(login)` in `identity.ts`).
pub(crate) async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match login_answer(&state, &headers, &uri, &body).await {
        Ok(tokens) => identity_json(&state, tokens, StatusCode::OK),
        Err(error) => error_response(&state, error),
    }
}

async fn login_answer(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, IdentityError> {
    let mut client = database(state)
        .await
        .map_err(|error| IdentityError::internal(error.message))?;
    let app = app_of(state, &client, headers).await?;
    let params = body_of(body)?;
    let Some(method) = str_of(&params, "method", 40) else {
        return Err(IdentityError::bad_request(
            "method is required: firebase, oidc or anonymous.",
        ));
    };
    let now = state.now();
    let settings = fr_db::identity::auth_settings(&client, &app.project_id)
        .await
        .map_err(|error| IdentityError::internal(error.to_string()))?;
    if settings.get("enabled").and_then(Value::as_bool) != Some(true) {
        return Err(IdentityError::refused(
            "Auth is turned off for this project. Turn it on in the dashboard under Auth.",
        ));
    }
    if !METHODS.contains(&method.as_str()) {
        return Err(IdentityError::refused(format!(
            "Sign-in method {} is not supported.",
            serde_json::to_string(&method).unwrap_or_default()
        )));
    }

    let mut provider_id: Option<String> = None;
    let mut subject: Option<String> = None;
    let app_user_id = if method == "anonymous" {
        if settings.get("allow_anonymous").and_then(Value::as_bool) != Some(true) {
            return Err(IdentityError::refused(
                "Anonymous sign-in is turned off for this project.",
            ));
        }
        let app_user_id = format!("{}{}", fr_core::ids::ANON_PREFIX, random_hex(16));
        fr_db::models::get_or_create_customer(&client, &app.project_id, &app_user_id, now)
            .await
            .map_err(database_error)?;
        app_user_id
    } else {
        let Some(id_token) = str_of(&params, "id_token", 16_384).filter(|token| !token.is_empty())
        else {
            return Err(IdentityError::invalid_token("id_token is required."));
        };
        // Methods each provider kind answers: Firebase tokens for "firebase", any OIDC provider for
        // the rest (`kindsFor`).
        let kind = if method == "firebase" {
            "firebase"
        } else {
            "oidc"
        };
        let providers: Vec<_> = fr_db::project_auth::providers(&client, &app.project_id)
            .await
            .map_err(database_error)?
            .into_iter()
            .filter(|provider| provider.enabled && provider.kind == kind)
            .collect();
        let Some(first) = providers.first() else {
            return Err(IdentityError::refused(format!(
                "No enabled {} provider is set up for this project.",
                if method == "firebase" {
                    "Firebase"
                } else {
                    "OpenID Connect"
                }
            )));
        };
        // A token is tried against the provider whose issuer it names (an OIDC project may have
        // several); `verifyIdToken` reports a malformed token's issuer like the TypeScript.
        let issuer = token_issuer(&id_token);
        let provider = providers
            .iter()
            .find(|provider| Some(provider.issuer.as_str()) == issuer.as_deref())
            .unwrap_or(first);
        let verified = crate::project_auth::verify_id_token(state, provider, &id_token)
            .await
            .map_err(|error| {
                if error.is_unavailable() {
                    IdentityError::unavailable(format!(
                        "{} Try again in a minute.",
                        error.message()
                    ))
                } else {
                    IdentityError::invalid_token(error.message())
                }
            })?;
        let link = fr_db::project_auth::link_for_subject(&client, &provider.id, &verified.subject)
            .await
            .map_err(database_error)?;
        let app_user_id = link.as_ref().map_or_else(
            || verified.app_user_id.clone(),
            |link| link.app_user_id.clone(),
        );
        // logIn semantics: an anonymous id the app was using merges into the signed-in user.
        let link_to = str_of(&params, "link_to_id", 200)
            .filter(|id| !id.is_empty() && utf16_len(id) <= 100 && fr_core::ids::is_anonymous(id));
        if let Some(link_to) = link_to {
            // The same path as `POST /v1/subscribers/identify`: the alias row is inserted (or the
            // anonymous customer merged) before this sign-in's identity link is written.
            let (customer, _created, aliased) = crate::sdk::identify_customer(
                &mut client,
                &app.project_id,
                &link_to,
                &app_user_id,
                now,
            )
            .await
            .map_err(|error| IdentityError::internal(error.to_string()))?;
            if aliased {
                let sandbox = headers
                    .get("x-is-sandbox")
                    .and_then(|value| value.to_str().ok())
                    == Some("true");
                crate::subscriber_alias::record_subscriber_alias(
                    &client,
                    &app.project_id,
                    Some(app.id.as_str()),
                    &customer.id,
                    &app_user_id,
                    sandbox,
                    now,
                )
                .await
                .map_err(database_error)?;
            }
        } else {
            fr_db::models::get_or_create_customer(&client, &app.project_id, &app_user_id, now)
                .await
                .map_err(database_error)?;
        }
        if link.is_some() {
            fr_db::project_auth::touch_link_login(&client, &provider.id, &verified.subject, now)
                .await
                .map_err(database_error)?;
        } else {
            fr_db::project_auth::insert_link(
                &client,
                &app.project_id,
                &provider.id,
                &verified.subject,
                &app_user_id,
                now,
            )
            .await
            .map_err(database_error)?;
        }
        provider_id = Some(provider.id.clone());
        subject = Some(verified.subject);
        app_user_id
    };

    let refresh = random_refresh();
    let session_id = fr_db::purchases::new_id(&client, "ses_", 16)
        .await
        .map_err(database_error)?;
    fr_db::identity::insert_session(
        &client,
        &fr_db::identity::NewSession {
            id: &session_id,
            project_id: &app.project_id,
            app_id: &app.id,
            app_user_id: &app_user_id,
            provider_id: provider_id.as_deref(),
            subject: subject.as_deref(),
            method: &method,
            refresh_hash: &fr_db::models::sha256_hex(&refresh),
            expires_at: now + Duration::seconds(crate::identity::REFRESH_TTL_SECONDS),
            last_used_at: now,
            created_at: now,
        },
    )
    .await
    .map_err(database_error)?;
    // Ended sessions are kept a day for "revoked" answers, then dropped with their tokens.
    fr_db::identity::delete_stale_sessions(&client, &app.project_id, now - Duration::days(1))
        .await
        .map_err(database_error)?;

    let scope = str_of(&params, "scope", 200)
        .filter(|scope| !scope.is_empty())
        .unwrap_or_else(|| "openid offline_access".to_owned());
    crate::identity::issue(
        state,
        &client,
        &app,
        &app_user_id,
        &method,
        provider_id.as_deref(),
        &session_id,
        &refresh,
        &issuer_of(state, headers, uri),
        &scope,
    )
    .await
}

/// `decodeJwt(token).payload.iss`, `None` when the token is not a JWT.
fn token_issuer(token: &str) -> Option<String> {
    use base64::Engine as _;
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    value.get("iss").and_then(Value::as_str).map(str::to_owned)
}

/// `randomHex(n)`: `n` bytes, lower-case hex.
fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    let mut buffer = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buffer);
    buffer.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `REFRESH_PREFIX` + `randomHex(32)`.
fn random_refresh() -> String {
    format!("frrf_{}", random_hex(32))
}

fn database_error(error: fr_db::models::QueryError) -> IdentityError {
    IdentityError::internal(error.to_string())
}
