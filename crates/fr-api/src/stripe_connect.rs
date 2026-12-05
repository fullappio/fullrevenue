//! "Connect with Stripe" for a Stripe app (`prd/web-billing/PRD.md` §8): the platform's OAuth
//! connection and Account Links onboarding.
//!
//! Sources, ported literally:
//! - `apps/server/src/services/stripe-connect.ts` (`connectAvailability`, `connectShape`,
//!   `startConnect`, `finishConnect`, `disconnectConnect`, the sealing of `acct_…`);
//! - `apps/server/src/services/stripe-connect-config.ts` (`connectMissing`, `connectModes`,
//!   `platformKeyFor`, `oauthKey`);
//! - `apps/server/src/routes/v2/stripe-connect.ts` (the four routes, `Start`/`Finish`, `fail`);
//! - `apps/server/src/services/store-secrets.ts` (`sealStoreSecrets`, `withStoreSecrets`).
//!
//! Wire rules kept exactly:
//! - `GET …/apps/{app_id}/stripe_connect` answers availability, modes, status, method, mode, the
//!   account hint (`acct_…abcd`), onboarding flags and the webhook URL;
//! - `actions/start` answers Stripe's authorize URL (or the Account Link) plus the state and the
//!   browser nonce, stored hashed for ten minutes;
//! - `actions/finish` consumes the state atomically (single use), checks the nonce and the ten
//!   minutes, then exchanges the code for `acct_…` (OAuth) or re-reads the account (Account Links);
//! - `actions/disconnect` deauthorizes at Stripe when it can, still disconnects when Stripe is down
//!   (`deauthorized: false` and a warning), and clears the sealed account and the mode;
//! - 409 when an app is already connected and another account is asked for; 422 for a non-Stripe
//!   app and for an invalid/expired state; 400 for a mode this server has no key for.
//!
//! Known gaps versus the TypeScript (recorded in the block report): `POST …/actions/start` in
//! `account_link` mode creates and seals the account, but the account id is only sealed — the same
//! as the TypeScript — and the platform `stripe-connect` webhook endpoint is the notification
//! module's (already ported).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Utc};
use fr_db::catalog_v2::AppCatalogRow;
use fr_stores::stripe::{
    StripeApiError, StripeApiError as ApiError, StripeErrorKind, StripeRequest, StripeResponse,
    account_request, classify_error, connect_authorize_url, connect_deauthorize_request,
    connect_token_request, create_account_link_request, create_account_request,
};
use serde_json::{Value, json};

use crate::state::StripeConnectConfig;
use crate::store_secrets::{seal_store_secrets, with_store_secrets};
use crate::v2::{self, V2Error, authorize, authorize_principal, database, not_found, read_json};
use fr_secrets::SecretUpdate;

/// `CONNECT_HOST` (`https://connect.stripe.com`), already in `fr-stores`.
const STATE_TTL_MS: i64 = 10 * 60_000;

/// The routes this module owns (merged by `crate::router_with_state`).
pub(crate) fn routes() -> axum::Router<AppState> {
    let base = "/v2/projects/{project_id}/apps/{app_id}/stripe_connect";
    axum::Router::new()
        .route(base, get(shape))
        .route(&format!("{base}/actions/start"), post(start))
        .route(&format!("{base}/actions/finish"), post(finish))
        .route(&format!("{base}/actions/disconnect"), post(disconnect))
}

use crate::AppState;
use fr_db::Executor;

/// A Connect failure with the status and code the route maps (`ConnectError`).
#[derive(Debug, Clone)]
pub(crate) struct ConnectError {
    pub(crate) message: String,
    pub(crate) code: &'static str,
    pub(crate) status: u16,
}

impl From<fr_db::models::QueryError> for ConnectError {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::stripe(error.to_string())
    }
}

impl ConnectError {
    fn new(message: impl Into<String>, code: &'static str, status: u16) -> Self {
        Self {
            message: message.into(),
            code,
            status,
        }
    }

    fn unavailable(message: impl Into<String>) -> Self {
        Self::new(message, "unavailable", 422)
    }

    fn state(message: impl Into<String>) -> Self {
        Self::new(message, "state", 400)
    }

    fn invalid(message: impl Into<String>, status: u16) -> Self {
        Self::new(message, "invalid", status)
    }

    fn stripe(message: impl Into<String>) -> Self {
        Self::new(message, "stripe", 422)
    }

    fn not_connected(message: impl Into<String>) -> Self {
        Self::new(message, "not_connected", 422)
    }
}

/// `fail(e)` in `routes/v2/stripe-connect.ts`: 409 becomes `resource_already_exists`, a 503 becomes
/// a retryable 422, and the other codes keep their 400/422 status.
fn fail(error: ConnectError) -> V2Error {
    let status = if error.status == 503 {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::from_u16(error.status).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY)
    };
    let kind = if error.status == 409 {
        "resource_already_exists"
    } else {
        match error.code {
            "state" | "invalid" => "parameter_error",
            "stripe" => "store_error",
            _ => "unprocessable_entity_error",
        }
    };
    V2Error {
        status,
        kind,
        message: error.message,
        param: None,
        retryable: error.status == 503,
    }
}

/// `isTest` in `stripe-connect-config.ts`.
fn is_test(key: &str) -> bool {
    key.starts_with("sk_test_")
}

/// `connectModes`.
fn connect_modes(config: Option<&StripeConnectConfig>) -> Vec<&'static str> {
    ["live", "test"]
        .into_iter()
        .filter(|mode| platform_key(config, mode).is_some())
        .collect()
}

/// `platformKeyFor`.
fn platform_key<'a>(config: Option<&'a StripeConnectConfig>, mode: &str) -> Option<&'a str> {
    let config = config?;
    if mode == "test" {
        config
            .test_secret_key
            .as_deref()
            .or_else(|| config.secret_key.as_deref().filter(|key| is_test(key)))
    } else {
        config.secret_key.as_deref().filter(|key| !is_test(key))
    }
}

/// `connectMissing`.
fn connect_missing(config: Option<&StripeConnectConfig>) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if config
        .and_then(|config| config.client_id.as_ref())
        .is_none()
    {
        missing.push("FULLREVENUE_STRIPE_CONNECT_CLIENT_ID");
    }
    if config
        .map(|config| config.secret_key.is_none() && config.test_secret_key.is_none())
        .unwrap_or(true)
    {
        missing.push("FULLREVENUE_STRIPE_CONNECT_SECRET_KEY");
    }
    if config
        .map(|config| config.webhook_secrets.is_empty())
        .unwrap_or(true)
    {
        missing.push("FULLREVENUE_STRIPE_CONNECT_WEBHOOK_SECRET");
    }
    missing
}

/// `connectAvailability`: whether Connect can be used and the sentence the dashboard shows.
pub(crate) struct Availability {
    pub(crate) available: bool,
    pub(crate) reason: Option<String>,
    pub(crate) modes: Vec<&'static str>,
}

pub(crate) fn connect_availability(state: &AppState) -> Availability {
    let config = state.stripe_connect();
    let missing = connect_missing(config);
    let modes = connect_modes(config);
    let available = missing.is_empty() && !modes.is_empty();
    let reason = if available {
        None
    } else if state.edition() == crate::state::Edition::Cloud {
        Some(
            "Connect with Stripe is not available on FullRevenue Cloud yet. Use a restricted key \
             from your Stripe account instead, and add the Stripe webhook endpoint with its \
             signing secret."
                .to_owned(),
        )
    } else {
        Some(format!(
            "Connect with Stripe is not set up on this server. Its operator needs a Stripe Connect \
             platform and {}. Use a restricted key from your Stripe account instead, and add the \
             Stripe webhook endpoint with its signing secret.",
            missing.join(", ")
        ))
    };
    Availability {
        available,
        reason,
        modes,
    }
}

/// Whether a Connect row's `stripe_connected` app is still connected (`stripeConnected`).
fn stripe_connected(app: &AppCatalogRow) -> bool {
    crate::web::stripe_connected(app)
}

/// `sha256Hex`.
fn sha256(value: &str) -> String {
    fr_db::models::sha256_hex(value)
}

/// `crypto.randomUUID().replace(/-/g, "")`.
fn random() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn timestamp_ms(value: Option<DateTime<Utc>>) -> Value {
    value.map_or(Value::Null, |value| json!(value.timestamp_millis()))
}

/// `connectShape`: what the dashboard shows about an app's connection.
pub(crate) async fn connect_shape(
    state: &AppState,
    client: &fr_db::Client,
    app: &AppCatalogRow,
    origin: &str,
) -> Result<Value, V2Error> {
    let row = fr_db::stripe_connect::connection_of(client, &app.id).await?;
    let availability = connect_availability(state);
    let connected = stripe_connected(app);
    let status = if connected {
        "connected"
    } else if row.as_ref().map(|row| row.status.as_str()) == Some("disconnected") {
        "disconnected"
    } else {
        "not_connected"
    };
    let method = if connected {
        row.as_ref().and_then(|row| row.method.clone())
    } else {
        None
    };
    let mode = if connected {
        Some(
            if app
                .credentials
                .get("stripe_connect_mode")
                .and_then(Value::as_str)
                == Some("test")
            {
                "test"
            } else {
                "live"
            },
        )
    } else {
        None
    };
    let account = if connected {
        crate::web::secret_hint_of(app, "stripe_connect_account_id")
    } else {
        None
    };
    Ok(json!({
        "object": "stripe_connect",
        "app_id": app.id,
        "available": availability.available,
        "unavailable_reason": availability.reason,
        "modes": availability.modes,
        "status": status,
        "method": method,
        "mode": mode,
        "account": account,
        "charges_enabled": if connected { row.as_ref().and_then(|row| row.charges_enabled) } else { None },
        "details_submitted": if connected { row.as_ref().and_then(|row| row.details_submitted) } else { None },
        "connected_at": if connected { timestamp_ms(row.as_ref().and_then(|row| row.connected_at)) } else { Value::Null },
        "disconnected_at": if !connected { timestamp_ms(row.as_ref().and_then(|row| row.disconnected_at)) } else { Value::Null },
        "disconnect_reason": if !connected { row.as_ref().and_then(|row| row.disconnect_reason.clone()) } else { None },
        "restricted_key_configured": crate::web::secret_set(app, "stripe_secret_key"),
        "webhook_url": format!("{origin}/v1/notifications/stripe-connect"),
        "application_fee": Value::Null,
    }))
}

/// One Stripe call through the deployment's gateway, answered as JSON.
async fn send(state: &AppState, request: StripeRequest) -> Result<(u16, Value), StripeApiError> {
    let gateway = state
        .stripe_gateway()
        .ok_or_else(|| StripeApiError::transient("Stripe could not be reached"))?;
    let response: StripeResponse = gateway.send(request).await.map_err(|message| {
        StripeApiError::transient(if message.trim().is_empty() {
            "Stripe could not be reached".to_owned()
        } else {
            format!("Stripe could not be reached: {message}")
        })
    })?;
    let body = response.json_value().unwrap_or_else(|| json!({}));
    Ok((response.status, body))
}

/// `connectPost`: a form POST to `connect.stripe.com` with the platform's secret key. Errors use
/// `error_description` or a string `error`, unlike the API's `error.message`.
async fn connect_post(state: &AppState, request: StripeRequest) -> Result<Value, StripeApiError> {
    let (status, body) = send(state, request).await?;
    if (200..300).contains(&status) && (body.is_object() || !body.is_null()) {
        return Ok(body);
    }
    let message = body
        .get("error_description")
        .and_then(Value::as_str)
        .or_else(|| {
            body.get("error")
                .and_then(|error| error.get("message"))
                .and_then(Value::as_str)
        })
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Stripe answered {status}"));
    let code = body
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| {
            body.get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    let kind = if status >= 500 {
        StripeErrorKind::Transient
    } else if status == 401 {
        StripeErrorKind::Credentials
    } else {
        StripeErrorKind::Invalid
    };
    Err(ApiError {
        kind,
        message,
        status,
        code,
    })
}

/// `requireAvailable`: the config and the platform key of a mode.
fn require_available(
    state: &AppState,
    mode: &str,
) -> Result<(StripeConnectConfig, String), ConnectError> {
    let availability = connect_availability(state);
    if !availability.available {
        return Err(ConnectError::unavailable(
            availability.reason.unwrap_or_default(),
        ));
    }
    let config = state.stripe_connect().cloned().ok_or_else(|| {
        ConnectError::unavailable("Connect with Stripe is not set up on this server.")
    })?;
    let key = platform_key(Some(&config), mode)
        .map(str::to_owned)
        .ok_or_else(|| {
            ConnectError::invalid(
                format!(
                    "This server cannot connect in {mode} mode. Choose {} mode.",
                    availability.modes.join(" or ")
                ),
                400,
            )
        })?;
    Ok((config, key))
}

/// `oauthKey`: the key the OAuth client id belongs to.
fn oauth_key(config: &StripeConnectConfig) -> Option<&str> {
    config
        .secret_key
        .as_deref()
        .or(config.test_secret_key.as_deref())
}

/// `platformApp`: the platform acting for itself (no `Stripe-Account` header).
fn platform_auth(key: &str) -> fr_stores::stripe::StripeAuth<'_> {
    fr_stores::stripe::StripeAuth::new(key)
}

/// `accountStatus`: the connected account's onboarding flags, `None` when Stripe cannot be read.
async fn account_status(
    state: &AppState,
    key: &str,
    account: &str,
) -> (Option<bool>, Option<bool>) {
    match send(state, account_request(platform_auth(key), account)).await {
        Ok((status, body)) if (200..300).contains(&status) => (
            body.get("charges_enabled").and_then(Value::as_bool),
            body.get("details_submitted").and_then(Value::as_bool),
        ),
        Ok((status, body)) => {
            let error = classify_error(status, &body);
            eprintln!("Stripe Connect: reading account status failed: {error}");
            (None, None)
        }
        Err(error) => {
            eprintln!("Stripe Connect: reading account status failed: {error}");
            (None, None)
        }
    }
}

/// `sealStoreSecrets` for one update map.
fn seal(
    state: &AppState,
    app: &AppCatalogRow,
    update: &[(&str, Option<&str>)],
) -> Result<crate::store_secrets::SealedStoreSecrets, V2Error> {
    let mut map = std::collections::BTreeMap::new();
    for (field, value) in update {
        map.insert(
            (*field).to_owned(),
            match value {
                Some(value) => SecretUpdate::Set((*value).to_owned()),
                None => SecretUpdate::Clear,
            },
        );
    }
    let key = state.store_secret_key().map_err(|error| {
        V2Error::internal(format!("the store secrets key is not valid: {error}"))
    })?;
    seal_store_secrets(
        &app.app_type,
        &app.credentials,
        app.secrets.as_deref(),
        &app.secret_hints,
        &map,
        key.as_ref(),
    )
}

/// Seals the connected account id into the app and records the connection (`saveConnection`).
#[allow(clippy::too_many_arguments)]
async fn save_connection(
    state: &AppState,
    client: &fr_db::Client,
    app: &AppCatalogRow,
    account: &str,
    mode: &str,
    method: &str,
    user_id: Option<&str>,
    charges_enabled: Option<bool>,
    details_submitted: Option<bool>,
    now: DateTime<Utc>,
) -> Result<(), V2Error> {
    let sealed = seal(
        state,
        app,
        &[
            ("stripe_connect_account_id", Some(account)),
            ("stripe_secret_key", None),
            ("stripe_webhook_secret", None),
        ],
    )?;
    let mut credentials = sealed.credentials.as_object().cloned().unwrap_or_default();
    credentials.insert("stripe_connect_mode".to_owned(), json!(mode));
    let credentials = Value::Object(credentials);
    fr_db::stripe_connect::save_app_secrets(
        client,
        &app.id,
        sealed.secrets.as_deref(),
        &sealed.secret_hints,
        &credentials,
        now,
    )
    .await?;
    let account_hash = sha256(account);
    let set = fr_db::stripe_connect::ConnectionSet {
        status: Some("connected"),
        method: Some(method),
        mode: Some(mode),
        account_hash: Some(&account_hash),
        charges_enabled: Some(charges_enabled),
        details_submitted: Some(details_submitted),
        connected_at: Some(now),
        connected_by: user_id,
        clear_pending: true,
        ..Default::default()
    };
    fr_db::stripe_connect::upsert(client, &app.id, &app.project_id, &set, now).await?;
    // `disconnect_reason: null` and `disconnected_at: null` in the TypeScript's set.
    client
        .execute(
            "update stripe_connections set disconnect_reason = null, disconnected_at = null \
             where app_id = $1",
            &[&app.id],
        )
        .await
        .map_err(|error| V2Error::internal(error.to_string()))?;
    Ok(())
}

/// The sealed account of a connected app, through `withStoreSecrets`.
fn opened_account(state: &AppState, app: &AppCatalogRow) -> Option<String> {
    let opened = with_store_secrets(state, app.clone()).ok()?;
    opened
        .credentials
        .get("stripe_account_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// `startConnect`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn start_connect(
    state: &AppState,
    client: &fr_db::Client,
    app: &AppCatalogRow,
    method: &str,
    mode: &str,
    redirect_uri: &str,
    email: Option<&str>,
    user_id: Option<&str>,
) -> Result<(String, String, String), ConnectError> {
    if app.app_type != "stripe" {
        return Err(ConnectError::invalid(
            "Only Stripe apps can connect with Stripe.",
            400,
        ));
    }
    let (config, key) = require_available(state, mode)?;
    let now = state.now();
    let random_state = random();
    let state_value = format!("{}.{}.{}", app.project_id, app.id, random_state);
    let nonce = format!("{}{}", random(), random());
    let pending = fr_db::stripe_connect::ConnectionSet {
        pending_state_hash: Some(&sha256(&state_value)),
        pending_nonce_hash: Some(&sha256(&nonce)),
        pending_until: Some(now + chrono::Duration::milliseconds(STATE_TTL_MS)),
        pending_mode: Some(mode),
        redirect_uri: Some(redirect_uri),
        ..Default::default()
    };
    if method == "oauth" {
        if stripe_connected(app) {
            return Err(ConnectError::invalid(
                "This app is already connected. Disconnect it first to connect another Stripe \
                 account.",
                409,
            ));
        }
        let set = fr_db::stripe_connect::ConnectionSet {
            method: Some("oauth"),
            ..pending
        };
        fr_db::stripe_connect::upsert(client, &app.id, &app.project_id, &set, now)
            .await
            .map_err(|error| ConnectError::stripe(error.to_string()))?;
        let client_id = config.client_id.as_deref().unwrap_or_default();
        let url = connect_authorize_url(client_id, &state_value, redirect_uri);
        return Ok((url, nonce, state_value));
    }
    // Account Links: an account created through the platform, onboarded on Stripe's pages.
    let row = fr_db::stripe_connect::connection_of(client, &app.id)
        .await
        .map_err(|error| ConnectError::stripe(error.to_string()))?;
    let mut account: Option<String> = None;
    if stripe_connected(app) {
        if row.as_ref().and_then(|row| row.method.as_deref()) != Some("account_link") {
            return Err(ConnectError::invalid(
                "This app is already connected. Disconnect it first to create a new Stripe \
                 account.",
                409,
            ));
        }
        account = opened_account(state, app);
    }
    let account = match account {
        Some(account) => account,
        None => {
            let email = email.filter(|email| valid_email(email));
            let params = json!({
                "type": "standard",
                "email": email,
                "metadata": {
                    "fullrevenue_project": app.project_id,
                    "fullrevenue_app": app.id,
                },
            });
            let request = create_account_request(
                platform_auth(&key),
                &params,
                Some(&format!("fr-connect-account-{}", sha256(&state_value))),
            );
            let (status, body) = send(state, request).await.map_err(|error| {
                ConnectError::new(
                    format!("Stripe refused to create the account: {}", error.message),
                    "stripe",
                    if error.kind == StripeErrorKind::Transient {
                        503
                    } else {
                        422
                    },
                )
            })?;
            if !(200..300).contains(&status) {
                let error = classify_error(status, &body);
                return Err(ConnectError {
                    message: format!("Stripe refused to create the account: {}", error.message),
                    code: "stripe",
                    status: if error.kind == StripeErrorKind::Transient {
                        503
                    } else {
                        422
                    },
                });
            }
            let account = body
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            save_connection(
                state,
                client,
                app,
                &account,
                mode,
                "account_link",
                user_id,
                Some(false),
                Some(false),
                now,
            )
            .await
            .map_err(|error| ConnectError::stripe(error.message))?;
            account
        }
    };
    let mut back = url::Url::parse(redirect_uri)
        .map_err(|_| ConnectError::invalid("The return URL is not valid.", 400))?;
    back.query_pairs_mut().append_pair("state", &state_value);
    let mut refresh = back.clone();
    refresh.query_pairs_mut().append_pair("refresh", "1");
    let request = create_account_link_request(
        platform_auth(&key),
        &account,
        back.as_str(),
        refresh.as_str(),
    );
    let (status, body) = match send(state, request).await {
        Ok(answer) => answer,
        Err(error) => {
            return Err(ConnectError::new(
                format!("Stripe refused to create the account: {}", error.message),
                "stripe",
                if error.kind == StripeErrorKind::Transient {
                    503
                } else {
                    422
                },
            ));
        }
    };
    if !(200..300).contains(&status) {
        let error = classify_error(status, &body);
        return Err(ConnectError {
            message: format!("Stripe refused to create the account: {}", error.message),
            code: "stripe",
            status: if error.kind == StripeErrorKind::Transient {
                503
            } else {
                422
            },
        });
    }
    let url = body
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    fr_db::stripe_connect::upsert(client, &app.id, &app.project_id, &pending, now)
        .await
        .map_err(|error| ConnectError::stripe(error.to_string()))?;
    Ok((url, nonce, state_value))
}

/// `^[^@\s]+@[^@\s]+\.[^@\s]+$`.
fn valid_email(email: &str) -> bool {
    let mut parts = email.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !local.chars().any(char::is_whitespace)
        && !domain.chars().any(char::is_whitespace)
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

/// `finishConnect`: single-use state, browser nonce, ten minutes, then the account.
pub(crate) async fn finish_connect(
    state: &AppState,
    client: &fr_db::Client,
    app: &AppCatalogRow,
    state_value: &str,
    nonce: &str,
    code: Option<&str>,
    user_id: Option<&str>,
) -> Result<(), ConnectError> {
    let invalid = || {
        ConnectError::state(
            "This Stripe sign-in link is not valid. Start again from the app's page.",
        )
    };
    let (project_id, app_id) = state_value.split_once('.').ok_or_else(invalid)?;
    let (app_id, _) = app_id.split_once('.').ok_or_else(invalid)?;
    if project_id != app.project_id || app_id != app.id {
        return Err(invalid());
    }
    let row = fr_db::stripe_connect::connection_of(client, &app.id)
        .await
        .map_err(|error| ConnectError::stripe(error.to_string()))?
        .ok_or_else(invalid)?;
    let state_hash = sha256(state_value);
    if row.pending_state_hash.as_deref() != Some(&state_hash) {
        return Err(invalid());
    }
    let now = state.now();
    if !fr_db::stripe_connect::consume_pending(client, &app.id, &state_hash, now)
        .await
        .map_err(|error| ConnectError::stripe(error.to_string()))?
    {
        return Err(invalid());
    }
    if row.pending_nonce_hash.as_deref() != Some(&sha256(nonce)) {
        return Err(ConnectError::state(
            "This Stripe sign-in was started in another browser. Start again from the app's page.",
        ));
    }
    if row.pending_until.map(|until| until < now).unwrap_or(true) {
        return Err(ConnectError::state(
            "Connecting took longer than 10 minutes. Start again from the app's page.",
        ));
    }
    let mode = if row.pending_mode.as_deref() == Some("test") {
        "test"
    } else {
        "live"
    };
    let (config, key) = require_available(state, mode)?;

    if row.method.as_deref() == Some("account_link") {
        let Some(account) = opened_account(state, app) else {
            return Err(ConnectError::not_connected(
                "The Stripe account was disconnected. Start again from the app's page.",
            ));
        };
        let (charges_enabled, details_submitted) =
            account_status(state, &key, account.as_str()).await;
        let set = fr_db::stripe_connect::ConnectionSet {
            charges_enabled: Some(charges_enabled),
            details_submitted: Some(details_submitted),
            ..Default::default()
        };
        fr_db::stripe_connect::upsert(client, &app.id, &app.project_id, &set, now)
            .await
            .map_err(|error| ConnectError::stripe(error.to_string()))?;
        return Ok(());
    }
    let code = code.ok_or_else(invalid)?;
    if stripe_connected(app) {
        return Err(ConnectError::invalid("This app is already connected.", 409));
    }
    let key = oauth_key(&config)
        .ok_or_else(|| ConnectError::stripe("This server has no Stripe Connect platform key."))?;
    let token = connect_post(state, connect_token_request(key, code))
        .await
        .map_err(|error| {
            if error.kind == StripeErrorKind::Transient {
                ConnectError::new(
                    "Stripe could not be reached. Try connecting again in a minute.",
                    "stripe",
                    503,
                )
            } else {
                ConnectError::stripe(format!(
                    "Stripe did not accept the sign-in: {}",
                    error.message
                ))
            }
        })?;
    let account = token
        .get("stripe_user_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let valid = account
        .strip_prefix("acct_")
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric()));
    if !valid {
        return Err(ConnectError::stripe("Stripe returned no account id."));
    }
    let (charges_enabled, details_submitted) = account_status(state, key, account.as_str()).await;
    save_connection(
        state,
        client,
        app,
        &account,
        mode,
        "oauth",
        user_id,
        charges_enabled,
        details_submitted,
        now,
    )
    .await
    .map_err(|error| ConnectError::stripe(error.message))?;
    Ok(())
}

/// `dropConnection`: the sealed account goes, the row says why, the per-app status clears.
async fn drop_connection(
    state: &AppState,
    client: &fr_db::Client,
    app: &AppCatalogRow,
    reason: &str,
) -> Result<(), ConnectError> {
    let sealed = seal(state, app, &[("stripe_connect_account_id", None)])
        .map_err(|error| ConnectError::stripe(error.message))?;
    let mut credentials = sealed.credentials.as_object().cloned().unwrap_or_default();
    credentials.remove("stripe_connect_mode");
    fr_db::stripe_connect::clear_app_connection(
        client,
        &app.id,
        sealed.secrets.as_deref(),
        &sealed.secret_hints,
        &Value::Object(credentials),
    )
    .await
    .map_err(|error| ConnectError::stripe(error.to_string()))?;
    fr_db::stripe_connect::drop_connection(client, &app.id, reason, state.now())
        .await
        .map_err(|error| ConnectError::stripe(error.to_string()))?;
    Ok(())
}

/// `disconnectConnect`: deauthorize at Stripe, then forget the account.
pub(crate) async fn disconnect_connect(
    state: &AppState,
    client: &fr_db::Client,
    app: &AppCatalogRow,
    account: Option<&str>,
) -> Result<(bool, Option<String>), ConnectError> {
    if !stripe_connected(app) {
        return Err(ConnectError::new(
            "This app is not connected with Stripe Connect.",
            "not_connected",
            409,
        ));
    }
    let mut deauthorized = false;
    let mut warning: Option<String> = None;
    let config = state.stripe_connect();
    if let (Some(account), Some(config)) = (account, config) {
        if config.client_id.is_some() && oauth_key(config).is_some() {
            match connect_post(
                state,
                connect_deauthorize_request(
                    oauth_key(config).unwrap_or_default(),
                    config.client_id.as_deref().unwrap_or_default(),
                    account,
                ),
            )
            .await
            {
                Ok(_) => deauthorized = true,
                Err(error) if error.kind == StripeErrorKind::Invalid => deauthorized = true,
                Err(_) => {
                    warning = Some(
                        "Stripe could not be reached, so FullRevenue may still appear under \
                         Connected apps in your Stripe account. Remove it there."
                            .to_owned(),
                    )
                }
            }
        } else {
            warning = Some(
                "This server has no Stripe Connect platform keys, so FullRevenue may still appear \
                 under Connected apps in your Stripe account. Remove it there."
                    .to_owned(),
            );
        }
    } else {
        warning = Some(
            "This server has no Stripe Connect platform keys, so FullRevenue may still appear \
             under Connected apps in your Stripe account. Remove it there."
                .to_owned(),
        );
    }
    drop_connection(state, client, app, "Disconnected in FullRevenue").await?;
    Ok((deauthorized, warning))
}

// ---- Routes ---------------------------------------------------------------------------------

fn origin(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    state
        .api_url()
        .map(|url| url.trim_end_matches('/').to_owned())
        .unwrap_or_else(|| crate::offerings::request_origin(headers, uri))
}

/// The public dashboard origin the redirect URI points at (`deps.publicUrl ?? publicOrigin`).
fn dashboard_origin(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    state
        .public_url()
        .map(str::to_owned)
        .unwrap_or_else(|| crate::offerings::request_origin(headers, uri))
}

fn user_id(principal: &crate::v2::Principal) -> Option<String> {
    match principal {
        crate::v2::Principal::User { user_id, .. } => Some(user_id.clone()),
        crate::v2::Principal::Key { .. } => None,
    }
}

async fn find_app(
    client: &fr_db::Client,
    project_id: &str,
    app_id: &str,
) -> Result<AppCatalogRow, V2Error> {
    let app = fr_db::catalog_v2::app(client, project_id, app_id)
        .await?
        .ok_or_else(|| not_found("App"))?;
    if app.app_type != "stripe" {
        return Err(V2Error {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            kind: "unprocessable_entity_error",
            message: "Only Stripe apps can connect with Stripe.".to_owned(),
            param: Some("app_id".to_owned()),
            retryable: false,
        });
    }
    Ok(app)
}

async fn shape(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match shape_answer(&state, &project_id, &app_id, &headers, &uri).await {
        Ok(body) => Json(body).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn shape_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read",
    )
    .await?;
    let app = find_app(&client, project_id, app_id).await?;
    connect_shape(state, &client, &app, &origin(state, headers, uri)).await
}

/// `Start` (`z.object(...).strict()`).
struct Start {
    method: String,
    mode: String,
    email: Option<String>,
}

fn parse_start(body: &[u8]) -> Result<Start, V2Error> {
    let value = read_json(body)?;
    let Some(object) = value.as_object() else {
        return Err(v2::zod_issue(
            "body",
            format!("Expected object, received {}", v2::zod_type(&value)),
        ));
    };
    for key in object.keys() {
        if !["method", "mode", "email"].contains(&key.as_str()) {
            return Err(v2::zod_issue(
                "",
                format!("Unrecognized key(s) in object: '{key}'"),
            ));
        }
    }
    let method = match object.get("method") {
        None => "oauth".to_owned(),
        Some(Value::String(method)) if method == "oauth" || method == "account_link" => {
            method.clone()
        }
        Some(other) => {
            return Err(v2::zod_issue(
                "method",
                format!(
                    "Invalid enum value. Expected 'oauth' | 'account_link', received {}",
                    v2::zod_type(other)
                ),
            ));
        }
    };
    let mode = match object.get("mode") {
        None => "live".to_owned(),
        Some(Value::String(mode)) if mode == "live" || mode == "test" => mode.clone(),
        Some(other) => {
            return Err(v2::zod_issue(
                "mode",
                format!(
                    "Invalid enum value. Expected 'live' | 'test', received {}",
                    v2::zod_type(other)
                ),
            ));
        }
    };
    let email = match object.get("email") {
        None | Some(Value::Null) => None,
        Some(Value::String(email)) => {
            let email = email.trim().to_owned();
            if email.chars().count() > 254 {
                return Err(v2::zod_issue(
                    "email",
                    "String must contain at most 254 character(s)",
                ));
            }
            Some(email)
        }
        Some(other) => {
            return Err(v2::zod_issue(
                "email",
                format!("Expected string, received {}", v2::zod_type(other)),
            ));
        }
    };
    Ok(Start {
        method,
        mode,
        email,
    })
}

async fn start(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match start_answer(&state, &project_id, &app_id, &headers, &uri, &body).await {
        Ok(body) => Json(body).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn start_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read_write",
    )
    .await?;
    let app = find_app(&client, project_id, app_id).await?;
    let start = parse_start(body)?;
    let redirect_uri = format!("{}/connect/stripe", dashboard_origin(state, headers, uri));
    let (url, nonce, state_value) = start_connect(
        state,
        &client,
        &app,
        &start.method,
        &start.mode,
        &redirect_uri,
        start.email.as_deref(),
        user_id(&principal).as_deref(),
    )
    .await
    .map_err(fail)?;
    Ok(json!({
        "object": "stripe_connect_start",
        "url": url,
        "state": state_value,
        "nonce": nonce,
        "redirect_uri": redirect_uri,
        "expires_in": 600,
    }))
}

struct Finish {
    state: String,
    nonce: String,
    code: Option<String>,
}

fn parse_finish(body: &[u8]) -> Result<Finish, V2Error> {
    let value = read_json(body)?;
    let Some(object) = value.as_object() else {
        return Err(v2::zod_issue(
            "body",
            format!("Expected object, received {}", v2::zod_type(&value)),
        ));
    };
    for key in object.keys() {
        if !["state", "nonce", "code"].contains(&key.as_str()) {
            return Err(v2::zod_issue(
                "",
                format!("Unrecognized key(s) in object: '{key}'"),
            ));
        }
    }
    let string = |name: &str, min: usize, max: usize| -> Result<String, V2Error> {
        match object.get(name) {
            Some(Value::String(value)) => {
                let length = value.chars().count();
                if length < min {
                    return Err(v2::zod_issue(
                        name,
                        format!("String must contain at least {min} character(s)"),
                    ));
                }
                if length > max {
                    return Err(v2::zod_issue(
                        name,
                        format!("String must contain at most {max} character(s)"),
                    ));
                }
                Ok(value.clone())
            }
            Some(other) => Err(v2::zod_issue(
                name,
                format!("Expected string, received {}", v2::zod_type(other)),
            )),
            None => Err(v2::zod_issue(
                name,
                format!("Required, received {}", v2::zod_type(&Value::Null)),
            )),
        }
    };
    let code = match object.get("code") {
        None | Some(Value::Null) => None,
        Some(Value::String(code)) => {
            if code.chars().count() > 500 {
                return Err(v2::zod_issue(
                    "code",
                    "String must contain at most 500 character(s)",
                ));
            }
            Some(code.clone())
        }
        Some(other) => {
            return Err(v2::zod_issue(
                "code",
                format!("Expected string, received {}", v2::zod_type(other)),
            ));
        }
    };
    Ok(Finish {
        state: string("state", 10, 300)?,
        nonce: string("nonce", 16, 200)?,
        code,
    })
}

async fn finish(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match finish_answer(&state, &project_id, &app_id, &headers, &uri, &body).await {
        Ok(body) => Json(body).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn finish_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read_write",
    )
    .await?;
    let app = find_app(&client, project_id, app_id).await?;
    let finish = parse_finish(body)?;
    finish_connect(
        state,
        &client,
        &app,
        &finish.state,
        &finish.nonce,
        finish.code.as_deref(),
        user_id(&principal).as_deref(),
    )
    .await
    .map_err(fail)?;
    let fresh = fr_db::catalog_v2::app(&client, project_id, app_id)
        .await?
        .ok_or_else(|| not_found("App"))?;
    connect_shape(state, &client, &fresh, &origin(state, headers, uri)).await
}

async fn disconnect(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match disconnect_answer(&state, &project_id, &app_id, &headers, &uri).await {
        Ok(body) => Json(body).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn disconnect_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read_write",
    )
    .await?;
    let app = find_app(&client, project_id, app_id).await?;
    let opened = with_store_secrets(state, app.clone()).ok();
    let account = opened
        .as_ref()
        .and_then(|opened| opened.credentials.get("stripe_account_id"))
        .and_then(Value::as_str);
    let (deauthorized, warning) = disconnect_connect(state, &client, &app, account)
        .await
        .map_err(fail)?;
    let fresh = fr_db::catalog_v2::app(&client, project_id, app_id)
        .await?
        .ok_or_else(|| not_found("App"))?;
    let mut shape = connect_shape(state, &client, &fresh, &origin(state, headers, uri)).await?;
    shape["deauthorized"] = json!(deauthorized);
    shape["warning"] = json!(warning);
    Ok(shape)
}
