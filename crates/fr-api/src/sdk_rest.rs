//! The rest of the SDK v1 surface: subscriber attributes, in-app currencies, Customer Center
//! tickets, promotional-offer signing, the `rcbilling` routes and the subscriber-token aliases.
//!
//! Sources: `apps/server/src/routes/sdk.ts` (the handlers this module owns), `rest-v1.ts`'s
//! customer-info answer, `services/customer-center.ts`, `services/support.ts`,
//! `services/virtual-currencies.ts`, `services/promo-offers.ts` and `services/test-store-prices.ts`.
//!
//! What stays on the wire exactly like the TypeScript:
//! - authentication runs first on every route (except the health bodies elsewhere), so an unknown
//!   key is 401 `7225` even where the answer itself is fixed;
//! - every answer carries `X-RevenueCat-Request-Time`, health included (`sdk::set_request_time`);
//! - `/v1/customer/*` and `/rcbilling/v1/customer/*` are the subscriber-token (`frat_` or Auth JWT)
//!   paths: each is served by the matching `/v1/subscribers/{app_user_id}` handler for the token's
//!   app user id; an app key gets the handler's own 401 `7224` "needs a subscriber access token",
//!   exactly like the TypeScript's `subscriberOf`. `POST /v1/customer/virtual_currencies/spend`
//!   spends as the subscriber;
//! - `POST /v1/offers` signs with the app's In-App Purchase key (ES256, Apple's U+2063-joined
//!   payload, DER signature, base64), and answers `7234` when the app has none;
//! - `GET /rcbilling/v1/subscribers/{id}/products` is the web-billing catalogue: Test Store prices
//!   chosen by `?currency=`, else the storefront's country currency, else the customer's last
//!   country, else the default, else USD 0;
//! - `POST /rcbilling/v1/purchase`, `checkout/prepare`, `checkout/start` answer the SDK's
//!   "web billing is not available" 400 `7000`, and the checkout-session routes `7877`.
//!
//! `POST /v1/events` stores the SDK's paywall, Customer Center and ad events in `sdk_events`
//! (`fr_db::rest_v1`), once per SDK event id, resolving the customer and falling back to the
//! request time for a bad timestamp.
//!
//! AdServices tokens are resolved with Apple after the answer (`crate::adservices`); Customer Center
//! tickets are stored, rate-limited and emailed to the support address in the app's layout, with the
//! customer as reply-to. Paywall events are forwarded to the webhooks and integrations that name
//! their type (`crate::paywall_events`).

// The handlers mirror the TypeScript's `const response = …; return response`, which the
// server-time header is attached to.
#![allow(clippy::let_and_return)]

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use fr_core::js::truncate_utf16;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::DecodePrivateKey;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::error::SdkError;
use crate::sdk::{self, KeyKind};
use fr_db::Executor;

const SEP: char = '\u{2063}';

/// The routes this module owns.
pub(crate) fn routes() -> Router<AppState> {
    let mut router = Router::new()
        // Subscriber attributes: the SDK's own read-back (secret key) and writes (any key).
        .route(
            "/v1/subscribers/{id}/attributes",
            get(attributes_get).post(attributes_post),
        )
        .route(
            "/v1/subscribers/{id}/virtual_currencies",
            get(virtual_currencies),
        )
        .route("/v1/customer/virtual_currencies/spend", post(spend))
        // Customer Center: the configuration and the ticket the SDK's "contact support" creates.
        .route("/v1/customercenter/{id}", get(customer_center))
        .route(
            "/v1/customercenter/support/create-ticket",
            post(create_ticket),
        )
        .route(
            "/v1/subscribers/{id}/intro_eligibility",
            post(intro_eligibility),
        )
        .route("/v1/offers", post(offers))
        .route("/v1/subscribers/{id}/attribution", post(attribution))
        .route(
            "/v1/subscribers/{id}/adservices_attribution",
            post(adservices_attribution),
        )
        .route(
            "/v1/subscribers/{id}/health_report_availability",
            get(health_report_availability),
        )
        .route("/v1/subscribers/{id}/health_report", get(health_report))
        .route(
            "/v1/subscribers/{id}/restore/eligibility",
            post(restore_eligibility),
        )
        .route("/v1/subscribers/{id}/workflows", get(workflows))
        .route(
            "/v1/subscribers/{id}/workflows/{workflow}",
            get(workflow_missing),
        )
        .route(
            "/v1/external_purchase_tokens",
            post(external_purchase_token),
        )
        // Events and diagnostics: accepted (a 404 would make the SDK resend forever).
        .route("/v1/events", post(events))
        .route("/v1/diagnostics", post(diagnostics))
        // rcbilling: the Test Store catalogue and the web-billing answers.
        .route(
            "/rcbilling/v1/subscribers/{id}/products",
            get(billing_products),
        )
        .route(
            "/rcbilling/v1/subscribers/{id}/offering_products",
            get(billing_offering_products),
        )
        .route("/rcbilling/v1/branding", get(branding))
        .route("/rcbilling/v1/purchase", post(no_checkout))
        .route("/rcbilling/v1/checkout/prepare", post(no_checkout))
        .route("/rcbilling/v1/checkout/start", post(no_checkout))
        .route(
            "/rcbilling/v1/checkout/{session}",
            get(no_session).patch(no_session),
        )
        .route(
            "/rcbilling/v1/checkout/{session}/complete",
            post(no_session),
        );

    // The subscriber-token paths (IAM mode): each is served by the matching
    // `/v1/subscribers/{app_user_id}` route for the token's app user id, and refuses an app key
    // exactly like `subscriberOf` does in `sdk.ts`, before it reads a body.
    for (method, path, target) in [
        ("GET", "/v1/customer", Iam::CustomerInfo),
        ("GET", "/v1/customer/offerings", Iam::Offerings),
        (
            "POST",
            "/v1/customer/intro_eligibility",
            Iam::IntroEligibility,
        ),
        ("POST", "/v1/customer/attribution", Iam::Attribution),
        ("POST", "/v1/customer/attributes", Iam::AttributesPost),
        ("GET", "/v1/customer/attributes", Iam::AttributesGet),
        (
            "POST",
            "/v1/customer/adservices_attribution",
            Iam::AdServices,
        ),
        ("GET", "/v1/customer/health_report", Iam::HealthReport),
        ("GET", "/v1/customer/customercenter", Iam::CustomerCenter),
        (
            "POST",
            "/v1/customer/customercenter/support/create-ticket",
            Iam::CreateTicket,
        ),
        (
            "GET",
            "/v1/customer/virtual_currencies",
            Iam::VirtualCurrencies,
        ),
        (
            "POST",
            "/v1/customer/restore/eligibility",
            Iam::RestoreEligibility,
        ),
        (
            "GET",
            "/rcbilling/v1/customer/offering_products",
            Iam::OfferingProducts,
        ),
        ("GET", "/rcbilling/v1/customer/products", Iam::Products),
    ] {
        let handler = move |state: State<AppState>, uri: Uri, headers: HeaderMap, body: Bytes| {
            iam(state, uri, headers, body, target, None)
        };
        router = match method {
            "GET" => router.route(path, get(handler)),
            _ => router.route(path, post(handler)),
        };
    }
    router = router.route(
        "/v1/customer/ads/reward_verifications/{client_transaction_id}",
        get(
            |state: State<AppState>,
             Path(transaction): Path<String>,
             uri: Uri,
             headers: HeaderMap| async move {
                iam(
                    state,
                    uri,
                    headers,
                    Bytes::new(),
                    Iam::RewardVerification,
                    Some(transaction),
                )
                .await
            },
        ),
    );
    router
}

// ---- Shared request plumbing -------------------------------------------------------------------

/// Opens one connection for the request and authenticates it, like the Hono middleware.
pub(crate) async fn connect_and_authorize(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(fr_db::Client, sdk::Auth), SdkError> {
    let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
    let client = fr_db::connect(database_url)
        .await
        .map_err(SdkError::Connect)?;
    let auth = sdk::authorize(&client, headers).await?;
    Ok((client, auth))
}

/// A fixed JSON answer with the SDK's server-time header.
pub(crate) fn answer(now: DateTime<Utc>, status: StatusCode, body: Value) -> Response {
    let mut response = (status, Json(body)).into_response();
    sdk::set_request_time(&mut response, now);
    response
}

pub(crate) fn sdk_error(now: DateTime<Utc>, error: SdkError) -> Response {
    let mut response = error.into_response();
    sdk::set_request_time(&mut response, now);
    response
}

/// `Authorization` as the request's raw body text: `c.req.json()` falls back to `{}`.
fn body_json(body: &[u8]) -> Value {
    sdk::parse_body(body)
}

// ---- Attributes --------------------------------------------------------------------------------

/// `GET /v1/subscribers/{id}/attributes`: the SDK attributes, read back by the app with a secret key
/// (or a subscriber token). A public key is refused: attributes can hold an
/// email address or a phone number.
async fn attributes_get(
    State(state): State<AppState>,
    Path(app_user_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = match attributes_get_answer(&state, &headers, &app_user_id).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn attributes_get_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_app_user_id: &str,
) -> Result<Value, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    if auth.kind != KeyKind::Secret && auth.subscriber.is_none() {
        return Err(SdkError::InvalidAuthToken(
            "Reading attributes needs a subscriber access token or a secret key.".to_owned(),
        ));
    }
    let app_user_id = sdk::path_app_user_id(raw_app_user_id)?;
    let customer = fr_db::models::find_customer(&client, &auth.project_id, &app_user_id).await?;
    let mut out = Map::new();
    if let Some(customer) = customer {
        for attribute in fr_db::models::attributes_for(&client, &customer.id).await? {
            out.insert(
                attribute.key,
                json!({ "value": attribute.value, "updated_at_ms": attribute.updated_at_ms }),
            );
        }
    }
    drop(client);
    Ok(json!({ "subscriber_attributes": out }))
}

/// `POST /v1/subscribers/{id}/attributes`: saves every attribute it can, then answers `7263` with
/// the refused keys (an invalid `$email`), like the TypeScript route.
async fn attributes_post(
    State(state): State<AppState>,
    Path(app_user_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let response = match attributes_post_answer(&state, &headers, &app_user_id, &body, now).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn attributes_post_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_app_user_id: &str,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    let app_user_id = sdk::path_app_user_id(raw_app_user_id)?;
    let body = body_json(body);
    let (customer, _created) =
        fr_db::models::get_or_create_customer(&client, &auth.project_id, &app_user_id, now).await?;

    let attributes = body.get("attributes").cloned().unwrap_or_else(|| json!({}));
    let attributes = resolve_device_attributes(&attributes, headers);

    let mut errors: Vec<(String, String)> = Vec::new();
    let mut writes: Vec<fr_db::sdk_surface::AttributeWrite> = Vec::new();
    for (key, raw) in attributes {
        let value = raw.get("value").cloned().unwrap_or(Value::Null);
        let value_text = match &value {
            Value::Null => None,
            other => Some(sdk::js_string(other)),
        };
        if key == "$email" && value_text.as_deref().is_some_and(|text| !is_email(text)) {
            errors.push((key, "Email address is not a valid email.".to_owned()));
            continue;
        }
        let stored = value_text.filter(|text| !text.is_empty());
        let updated_at_ms = attribute_timestamp(raw.get("updated_at_ms"), now)?;
        writes.push((key, stored, updated_at_ms));
    }
    // The valid keys are written before the error answer, like `setAttributes` before the throw.
    fr_db::sdk_surface::set_attributes(&client, &customer.id, &writes, true).await?;
    fr_db::customers::sync_attribution_after_write(
        &client,
        &customer.id,
        writes.iter().map(|(key, _, _)| key.as_str()),
        now,
    )
    .await?;
    drop(client);
    if errors.is_empty() {
        Ok(json!({}))
    } else {
        Err(SdkError::InvalidAttributes(errors))
    }
}

/// `resolveDeviceAttributes`: `$ip: "true"` becomes the caller's IP and `$deviceVersion: "true"`
/// the device and OS headers (`apps/server/src/services/attribution.ts`).
fn resolve_device_attributes(attributes: &Value, headers: &HeaderMap) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = Vec::new();
    if let Value::Object(map) = attributes {
        for (key, value) in map {
            out.push((key.clone(), value.clone()));
        }
    }
    let value_is_true = |attributes: &[(String, Value)], key: &str| {
        attributes
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, v)| v.get("value"))
            .is_some_and(|value| sdk::js_string(value) == "true")
    };
    let ip_wanted = value_is_true(&out, "$ip");
    let device_wanted = value_is_true(&out, "$deviceVersion");
    let mut set = |key: &str, value: Option<String>| {
        if let Some(entry) = out.iter_mut().find(|(k, _)| k == key) {
            match value {
                Some(value) => {
                    if let Value::Object(map) = &mut entry.1 {
                        map.insert("value".to_owned(), Value::String(value));
                    }
                }
                None => {
                    out.retain(|(k, _)| k != key);
                }
            }
        }
    };
    if ip_wanted {
        let ip = crate::rejected::client_ip(headers);
        set("$ip", (!ip.is_empty()).then_some(ip));
    }
    if device_wanted {
        let device = sdk::header_str(headers, "x-platform-device")
            .unwrap_or_default()
            .to_owned();
        let os = [
            sdk::header_str(headers, "x-platform").unwrap_or_default(),
            sdk::header_str(headers, "x-platform-version").unwrap_or_default(),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
        let value = [device.as_str(), os.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        if value.is_empty() {
            set("$deviceVersion", None);
        } else {
            set(
                "$deviceVersion",
                Some(truncate_utf16(&value, 500).to_owned()),
            );
        }
    }
    out
}

/// `Number(raw.updated_at_ms ?? now)`: a missing value is now; a value JavaScript would read as
/// `NaN` (an unparseable string) makes the TypeScript's insert fail, which is a 500 here too.
fn attribute_timestamp(raw: Option<&Value>, now: DateTime<Utc>) -> Result<i64, SdkError> {
    match raw {
        None | Some(Value::Null) => Ok(now.timestamp_millis()),
        Some(Value::Number(number)) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|value| value as i64))
            .ok_or_else(|| SdkError::Internal("updated_at_ms is not a number".to_owned())),
        Some(Value::Bool(value)) => Ok(if *value { 1 } else { 0 }),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(0),
        Some(Value::String(text)) => text
            .trim()
            .parse::<i64>()
            .map_err(|_| SdkError::Internal("updated_at_ms is not a number".to_owned())),
        Some(_) => Err(SdkError::Internal(
            "updated_at_ms is not a number".to_owned(),
        )),
    }
}

/// `isEmailAddress` from `apps/server/src/mail/index.ts`.
fn is_email(value: &str) -> bool {
    if value.len() > 254 {
        return false;
    }
    static EMAIL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    EMAIL
        .get_or_init(|| {
            regex::Regex::new(
                r"^[A-Za-z0-9.!#$%&'*+/=?^_`{|}~-]{1,64}@[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)+$",
            )
            .expect("the email regex compiles")
        })
        .is_match(value)
}

// ---- In-app currencies -------------------------------------------------------------------------

/// `GET /v1/subscribers/{id}/virtual_currencies`: every balance of the project's currencies, empty
/// ones included, for a customer that exists (a new app user id answers `{}`).
async fn virtual_currencies(
    State(state): State<AppState>,
    Path(app_user_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = match virtual_currencies_answer(&state, &headers, &app_user_id).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn virtual_currencies_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_app_user_id: &str,
) -> Result<Value, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    // Hono decodes the path once; this route calls `decodeURIComponent` itself, never `userId()`.
    let app_user_id = crate::offerings::decode_uri_component(raw_app_user_id)
        .unwrap_or_else(|_| raw_app_user_id.to_owned());
    let mut out = Map::new();
    if let Some(customer) =
        fr_db::models::find_customer(&client, &auth.project_id, &app_user_id).await?
    {
        for balance in
            fr_db::sdk_surface::currency_balances(&client, &auth.project_id, &customer.id, true)
                .await?
        {
            out.insert(
                balance.code.clone(),
                json!({
                    "balance": balance.balance,
                    "name": balance.name,
                    "code": balance.code,
                    "description": balance.description,
                }),
            );
        }
    }
    drop(client);
    Ok(json!({ "virtual_currencies": out }))
}

/// `POST /v1/customer/virtual_currencies/spend`: spend in-app currency as the subscriber, all
/// adjustments or none, never below zero, once per `Idempotency-Key`. Answers the balances.
async fn spend(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let now = state.now();
    let response = match spend_answer(&state, &headers, &body, now).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

/// The largest amount one adjustment may spend (`2_147_483_647`, a Postgres integer).
const MAX_SPEND: f64 = 2_147_483_647.0;

/// `adjustments` as `[(code, amount)]` sorted by code (JavaScript's UTF-16 order), or `None` when
/// it is not a non-empty object of positive whole amounts.
fn spend_amounts(body: &Value) -> Option<Vec<(String, i64)>> {
    let adjustments = body.get("adjustments")?.as_object()?;
    if adjustments.is_empty() {
        return None;
    }
    let mut amounts = adjustments
        .iter()
        .map(|(code, value)| {
            let amount = value.as_f64()?;
            (amount.fract() == 0.0 && amount > 0.0 && amount <= MAX_SPEND)
                .then(|| (code.clone(), amount as i64))
        })
        .collect::<Option<Vec<_>>>()?;
    amounts.sort_by(|(a, _), (b, _)| a.encode_utf16().cmp(b.encode_utf16()));
    Some(amounts)
}

async fn spend_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let (mut client, auth) = connect_and_authorize(state, headers).await?;
    let app_user_id = auth
        .subscriber
        .clone()
        .ok_or(SdkError::SubscriberRequired)?;
    let body = body_json(body);
    let amounts = spend_amounts(&body).ok_or_else(|| {
        SdkError::BadRequestParams(
            "adjustments must map currency codes to positive whole amounts to spend.".to_owned(),
        )
    })?;
    let (customer, _created) =
        fr_db::models::get_or_create_customer(&client, &auth.project_id, &app_user_id, now).await?;
    let source_key = sdk::header_str(headers, "idempotency-key")
        .map(|key| format!("sdk:{}", truncate_utf16(key, 200)));
    let reference = body
        .get("reference")
        .and_then(Value::as_str)
        .map(|reference| truncate_utf16(reference, 255).to_owned());
    let spent = fr_db::sdk_surface::spend_currencies(
        &mut client,
        &auth.project_id,
        &customer.id,
        &amounts,
        source_key.as_deref(),
        reference.as_deref(),
        now,
    )
    .await;
    match spent {
        Ok(()) => {}
        Err(fr_db::sdk_surface::SpendError::NoCurrency(code)) => {
            return Err(SdkError::BadRequestParams(format!(
                "There is no in-app currency with code {code}."
            )));
        }
        Err(fr_db::sdk_surface::SpendError::Insufficient { code, balance }) => {
            let amount = amounts
                .iter()
                .find(|(spent, _)| *spent == code)
                .map(|(_, amount)| *amount)
                .unwrap_or_default();
            return Err(SdkError::Unprocessable(format!(
                "Balance of {code} is {balance}; spending {amount} would take it below zero."
            )));
        }
        Err(fr_db::sdk_surface::SpendError::Query(error)) => return Err(error.into()),
        Err(fr_db::sdk_surface::SpendError::Database(error)) => {
            return Err(SdkError::Internal(error.to_string()));
        }
    }
    let mut out = Map::new();
    for balance in
        fr_db::sdk_surface::currency_balances(&client, &auth.project_id, &customer.id, true).await?
    {
        out.insert(
            balance.code.clone(),
            json!({
                "balance": balance.balance,
                "name": balance.name,
                "code": balance.code,
                "description": balance.description,
            }),
        );
    }
    drop(client);
    Ok(json!({ "virtual_currencies": out }))
}

// ---- Customer Center ---------------------------------------------------------------------------

/// `GET /v1/customercenter/{id}`: the project's Customer Center configuration in the customer's
/// language (`X-Preferred-Locales`), for any SDK key.
async fn customer_center(
    State(state): State<AppState>,
    Path(_app_user_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = match customer_center_answer(&state, &headers).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn customer_center_answer(state: &AppState, headers: &HeaderMap) -> Result<Value, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    let preferred_locales = sdk::header_str(headers, "x-preferred-locales").unwrap_or("");
    let center =
        fr_db::lifecycle::customer_center_for(&client, &auth.project_id, preferred_locales).await?;
    drop(client);
    Ok(json!({ "customer_center": center }))
}

/// `POST /v1/customercenter/support/create-ticket`: `{app_user_id, customer_email,
/// issue_description}`. The answer is `{sent:false}` for every refusal (bad address, creation
/// disabled, the customer type excluded, a rate limit), so the SDK falls back to its email link.
async fn create_ticket(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let now = state.now();
    let response = match create_ticket_answer(&state, &headers, &body, now).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

const TICKET_BODY_BYTES: usize = 32_000;
const TICKET_LIMITS_PER_CUSTOMER: i64 = 5;
const TICKET_LIMITS_PER_IP: i64 = 20;
const TICKET_LIMITS_PER_PROJECT: i64 = 100;

async fn create_ticket_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    // A ticket is a few kilobytes; a larger body is not read.
    let length = sdk::header_str(headers, "content-length")
        .and_then(|text| text.parse::<usize>().ok())
        .unwrap_or(body.len());
    let text = if length <= TICKET_BODY_BYTES && body.len() <= TICKET_BODY_BYTES {
        String::from_utf8_lossy(body).into_owned()
    } else {
        String::new()
    };
    let parsed: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({}));
    let mut map = if parsed.is_object() {
        parsed.as_object().cloned().unwrap_or_default()
    } else {
        Map::new()
    };
    // A subscriber token speaks for its own app user id only.
    if let Some(subscriber) = &auth.subscriber {
        map.insert("app_user_id".to_owned(), Value::String(subscriber.clone()));
    }
    let string = |key: &str| map.get(key).and_then(Value::as_str).unwrap_or("");

    let app_user_id = truncate_utf16(string("app_user_id").trim(), 512).to_owned();
    let email = string("customer_email").trim().to_owned();
    let description = truncate_utf16(string("issue_description").trim(), 5000).to_owned();
    if app_user_id.is_empty() || !is_email(&email) || description.is_empty() {
        return Ok(json!({ "sent": false }));
    }
    let settings = fr_db::lifecycle::support_settings_for(&client, &auth.project_id).await?;
    if settings.tickets && !settings.allow_creation {
        return Ok(json!({ "sent": false }));
    }
    if settings.customer_type == "none" {
        return Ok(json!({ "sent": false }));
    }
    // The public SDK key is in every copy of the app: limit by caller and project too, not only by
    // the (free-form) app user id.
    let hour = 3_600_000;
    let ip = crate::rejected::client_ip(headers);
    if !fr_db::rate_limit::hit(
        &client,
        &format!("ticket:ip:{}:{ip}", auth.project_id),
        TICKET_LIMITS_PER_IP,
        hour,
        now,
    )
    .await?
    {
        return Ok(json!({ "sent": false }));
    }
    if !fr_db::rate_limit::hit(
        &client,
        &format!("ticket:{}:{app_user_id}", auth.project_id),
        TICKET_LIMITS_PER_CUSTOMER,
        hour,
        now,
    )
    .await?
    {
        return Ok(json!({ "sent": false }));
    }
    let customer = fr_db::customers::find_customer(&client, &auth.project_id, &app_user_id).await?;
    let scan = match &customer {
        Some(customer) => {
            Some(fr_db::customers::scan_one(&client, &auth.project_id, customer, now).await?)
        }
        None => None,
    };
    // customer_type: who may open a ticket (active subscribers, everyone else, or all).
    let active = scan.as_ref().is_some_and(|scan| {
        matches!(scan.context.status(), "active" | "trialing")
            || !scan.context.active_entitlements().is_empty()
    });
    if (settings.customer_type == "active" && !active)
        || (settings.customer_type == "not_active" && active)
    {
        return Ok(json!({ "sent": false }));
    }
    if !fr_db::rate_limit::hit(
        &client,
        &format!("ticket:project:{}", auth.project_id),
        TICKET_LIMITS_PER_PROJECT,
        hour,
        now,
    )
    .await?
    {
        return Ok(json!({ "sent": false }));
    }
    let emailed_to = (is_email(&settings.email) && !settings.email.ends_with("@example.com"))
        .then_some(settings.email.clone());
    let id = fr_db::purchases::new_id(&client, "tkt_", 16).await?;
    fr_db::sdk_surface::insert_support_ticket(
        &client,
        &id,
        &auth.project_id,
        auth.app_id.as_deref(),
        customer.as_ref().map(|customer| customer.id.as_str()),
        &app_user_id,
        &email,
        &description,
        emailed_to.as_deref(),
        now,
    )
    .await?;
    if let Some(to) = emailed_to {
        let project_name: Option<String> = client
            .query_opt(
                "select name from projects where id = $1",
                &[&auth.project_id],
            )
            .await
            .map_err(fr_db::models::QueryError::from)?
            .map(|row| row.get("name"));
        let app_name: Option<String> = match auth.app_id.as_deref() {
            Some(app_id) => client
                .query_opt("select name from apps where id = $1", &[&app_id])
                .await
                .map_err(fr_db::models::QueryError::from)?
                .map(|row| row.get("name")),
            None => None,
        };
        let base = crate::lifecycle::public_origin(state, &Uri::from_static("/"), headers);
        let details = if settings.customer_details.is_empty() {
            DEFAULT_TICKET_DETAILS
                .iter()
                .map(|key| ((*key).to_owned(), true))
                .collect()
        } else {
            settings.customer_details.clone()
        };
        let lines = ticket_details(scan.as_ref(), &app_user_id, &details);
        let mail = support_ticket_email(&TicketMail {
            base: &base,
            project_name: project_name.as_deref().unwrap_or("your project"),
            app_name: app_name.as_deref(),
            customer_email: &email,
            description: &description,
            details: &lines,
            url: &format!(
                "{base}/projects/{}/lifecycle/support?ticket={id}",
                auth.project_id
            ),
        });
        let sent = match state.mailer() {
            Some(mailer) => matches!(
                mailer
                    .send(crate::OutgoingMail {
                        to,
                        subject: mail.0,
                        text: mail.1,
                        html: mail.2,
                        reply_to: Some(email.clone()),
                        ..crate::OutgoingMail::default()
                    })
                    .await,
                Ok(true)
            ),
            None => false,
        };
        if sent {
            client
                .execute(
                    "update support_tickets set emailed = true where id = $1",
                    &[&id],
                )
                .await
                .map_err(fr_db::models::QueryError::from)?;
        }
    }
    drop(client);
    Ok(json!({ "sent": true }))
}

/// `DEFAULT_DETAILS`: what the email shows when the project has not chosen.
const DEFAULT_TICKET_DETAILS: [&str; 8] = [
    "appUserId",
    "activeEntitlements",
    "country",
    "lastSeenAppVersion",
    "totalSpent",
    "userSince",
    "lastOpened",
    "deviceVersion",
];

/// `ticketDetails`: the customer facts the project allows in ticket emails.
fn ticket_details(
    scan: Option<&fr_db::customers::ScanCustomer>,
    app_user_id: &str,
    allow: &std::collections::BTreeMap<String, bool>,
) -> Vec<(String, String)> {
    let allowed = |key: &str| allow.get(key).copied().unwrap_or(false);
    let mut out = Vec::new();
    if allowed("appUserId") {
        out.push(("App user ID".to_owned(), app_user_id.to_owned()));
    }
    let Some(scan) = scan else {
        return out;
    };
    let customer = &scan.customer;
    let attribute = |key: &str| scan.attributes.get(key).cloned().flatten();
    if allowed("activeEntitlements") {
        let names = scan.context.active_entitlements().join(", ");
        out.push((
            "Active entitlements".to_owned(),
            if names.is_empty() {
                "None".to_owned()
            } else {
                names
            },
        ));
    }
    if allowed("totalSpent") {
        out.push((
            "Total spent".to_owned(),
            format!("${:.2}", scan.context.total_spent()),
        ));
    }
    if allowed("userSince") {
        out.push((
            "Customer since".to_owned(),
            customer.first_seen.format("%Y-%m-%d").to_string(),
        ));
    }
    if allowed("lastOpened") {
        out.push((
            "Last opened".to_owned(),
            format!("{} UTC", customer.last_seen.format("%Y-%m-%d %H:%M")),
        ));
    }
    if allowed("lastSeenAppVersion")
        && let Some(version) = customer
            .last_seen_app_version
            .clone()
            .filter(|v| !v.is_empty())
    {
        out.push(("App version".to_owned(), version));
    }
    if allowed("country")
        && let Some(country) = customer.last_seen_country.clone().filter(|c| !c.is_empty())
    {
        out.push(("Country".to_owned(), country.to_uppercase()));
    }
    for (key, label, attribute_key) in [
        ("deviceVersion", "Device", "$deviceVersion"),
        ("email", "Email on file", "$email"),
        ("ipAddress", "IP address", "$ip"),
        ("idfa", "IDFA", "$idfa"),
        ("idfv", "IDFV", "$idfv"),
        ("attConsent", "Tracking consent", "$attConsentStatus"),
        ("facebookAnonId", "Facebook anonymous ID", "$fbAnonId"),
    ] {
        if allowed(key)
            && let Some(value) = attribute(attribute_key).filter(|value| !value.is_empty())
        {
            out.push((label.to_owned(), value));
        }
    }
    out
}

struct TicketMail<'a> {
    base: &'a str,
    project_name: &'a str,
    app_name: Option<&'a str>,
    customer_email: &'a str,
    description: &'a str,
    details: &'a [(String, String)],
    url: &'a str,
}

/// `supportTicketEmail`: the Customer Center ticket, sent to the project's support address.
fn support_ticket_email(mail: &TicketMail<'_>) -> (String, String, String) {
    let in_app = mail
        .app_name
        .map(|name| format!(" in {name}"))
        .unwrap_or_default();
    let subject = format!(
        "Support request from {}{}",
        mail.customer_email,
        mail.app_name
            .map(|name| format!(" ({name})"))
            .unwrap_or_default()
    );
    let mut paragraphs = vec![
        format!(
            "{} wrote from the Customer Center{in_app}:",
            mail.customer_email
        ),
        mail.description.to_owned(),
    ];
    paragraphs.extend(
        mail.details
            .iter()
            .map(|(label, value)| format!("{label}: {value}")),
    );
    crate::billing::layout(
        &subject,
        &truncate_utf16(mail.description, 120),
        &format!("New support request in {}", mail.project_name),
        &paragraphs,
        "Open the ticket",
        mail.url,
        &["Reply to this email to answer the customer directly.".to_owned()],
        &format!(
            "You received this because this address is the Customer Center support email of {}.",
            mail.project_name
        ),
        &crate::billing::settings_url(mail.base),
    )
}

// ---- Offers and eligibility --------------------------------------------------------------------

/// `POST /v1/offers`: Apple promotional-offer signatures for `generate_offers`, signed with the
/// app's In-App Purchase key.
async fn offers(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let now = state.now();
    let response = match offers_answer(&state, &headers, &body, now).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn offers_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    let body = body_json(body);
    let app_user_id = sdk::body_app_user_id(&body, "app_user_id")?;
    let wanted: Vec<Value> = match body.get("generate_offers") {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    if wanted.is_empty() {
        return Err(SdkError::BadRequestParams(
            "generate_offers is required.".to_owned(),
        ));
    }
    let credentials = match (&auth.app_id, auth.app_type.as_deref()) {
        (Some(app_id), Some("app_store" | "mac_app_store")) => {
            let app = fr_db::notifications::notification_app(&client, app_id)
                .await?
                .ok_or_else(|| {
                    SdkError::InvalidAppleKey(
                        "Promotional offers need the app's App Store In-App Purchase key. Add it in the app's settings."
                            .to_owned(),
                    )
                })?;
            let app = crate::store_secrets::with_store_secrets(state, app)
                .map_err(|error| SdkError::Internal(error.to_string()))?;
            fr_stores::apple::apple_credentials(&app.credentials, app.bundle_id.as_deref())
                .map_err(|error| SdkError::InvalidAppleKey(error.to_string()))?
        }
        _ => None,
    };
    let Some(credentials) = credentials else {
        return Err(SdkError::InvalidAppleKey(
            "Promotional offers need the app's App Store In-App Purchase key. Add it in the app's settings."
                .to_owned(),
        ));
    };
    let storekit2 = sdk::header_str(headers, "x-storekit2-enabled") == Some("true")
        || sdk::header_str(headers, "x-storekit-version") == Some("2");
    let app_account_token = app_account_token_for(&app_user_id, storekit2);
    let mut offers = Vec::new();
    for offer in &wanted {
        let product_id = offer
            .get("product_id")
            .map(sdk::js_string)
            .unwrap_or_default();
        let offer_id = offer
            .get("offer_id")
            .map(sdk::js_string)
            .unwrap_or_default();
        let signature = sign_offer(
            &credentials,
            &product_id,
            &offer_id,
            &app_account_token,
            now,
        )?;
        offers.push(json!({
            "key_id": signature.key_id,
            "offer_id": offer_id,
            "product_id": product_id,
            "signature_data": {
                "nonce": signature.nonce,
                "signature": signature.signature,
                "timestamp": signature.timestamp,
            },
        }));
    }
    drop(client);
    Ok(json!({ "offers": offers }))
}

/// `appAccountTokenFor`: StoreKit 2 sends a lowercase UUID (or nothing when the app user id is not
/// one); StoreKit 1 sends the app user id as `applicationUsername`.
fn app_account_token_for(app_user_id: &str, storekit2: bool) -> String {
    if !storekit2 {
        return app_user_id.to_owned();
    }
    let bytes = app_user_id.as_bytes();
    let uuid = bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        });
    if uuid {
        app_user_id.to_lowercase()
    } else {
        String::new()
    }
}

struct OfferSignature {
    key_id: String,
    nonce: String,
    signature: String,
    timestamp: i64,
}

/// Apple's promotional-offer signature: ECDSA P-256 with SHA-256 over the U+2063-joined payload,
/// DER-encoded and base64 (`services/promo-offers.ts`).
fn sign_offer(
    credentials: &fr_stores::apple::AppleCredentials,
    product_id: &str,
    offer_id: &str,
    app_account_token: &str,
    now: DateTime<Utc>,
) -> Result<OfferSignature, SdkError> {
    let secret = p256::SecretKey::from_pkcs8_pem(&credentials.private_key)
        .map_err(|error| SdkError::Internal(error.to_string()))?;
    let key = SigningKey::from(secret);
    let nonce = uuid_v4();
    let timestamp = now.timestamp_millis();
    let payload = [
        credentials.bundle_id.as_str(),
        credentials.key_id.as_str(),
        product_id,
        offer_id,
        app_account_token,
        nonce.as_str(),
        &timestamp.to_string(),
    ]
    .join(&SEP.to_string());
    let signature: Signature = key.sign(payload.as_bytes());
    let der = signature.to_der();
    Ok(OfferSignature {
        key_id: credentials.key_id.clone(),
        nonce,
        signature: base64_encode(der.as_bytes()),
        timestamp,
    })
}

fn uuid_v4() -> String {
    use rand::RngCore;
    let mut bytes = [0_u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

fn base64_encode(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// `POST /v1/subscribers/{id}/intro_eligibility`: every asked product is `null` (unknown), so the
/// SDK decides.
async fn intro_eligibility(
    State(state): State<AppState>,
    Path(_app_user_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let response = match intro_eligibility_answer(&state, &headers, &body).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn intro_eligibility_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, SdkError> {
    let (client, _auth) = connect_and_authorize(state, headers).await?;
    drop(client);
    let body = body_json(body);
    let ids: Vec<String> = match body.get("product_identifiers") {
        Some(Value::Array(items)) => items.iter().map(sdk::js_string).collect(),
        _ => Vec::new(),
    };
    let mut out = Map::new();
    for id in ids {
        out.insert(id, Value::Null);
    }
    Ok(Value::Object(out))
}

/// `POST /v1/subscribers/{id}/restore/eligibility` (StoreKit 2): restoring is always allowed.
async fn restore_eligibility(
    State(state): State<AppState>,
    Path(_app_user_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = match connect_and_authorize(&state, &headers).await {
        Ok(_) => answer(
            now,
            StatusCode::OK,
            json!({ "is_purchase_allowed_by_restore_behavior": true }),
        ),
        Err(error) => sdk_error(now, error),
    };
    response
}

/// `POST /v1/subscribers/{id}/attribution` (deprecated `addAttributionData`): the identifiers and
/// Apple Search Ads data become reserved attributes; the SDK ignores the body.
async fn attribution(
    State(state): State<AppState>,
    Path(app_user_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let response = match attribution_answer(&state, &headers, &app_user_id, &body, now).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn attribution_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_app_user_id: &str,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    let app_user_id = sdk::path_app_user_id(raw_app_user_id)?;
    let body = body_json(body);
    let (customer, _created) =
        fr_db::models::get_or_create_customer(&client, &auth.project_id, &app_user_id, now).await?;
    let attributes = attribution_data_to_attributes(&body, now.timestamp_millis());
    // `setAttributionOnce`: an already stored key is kept (device identifiers are device facts).
    crate::adservices::set_attribution_once(&client, &customer.id, attributes, now).await?;
    drop(client);
    Ok(json!({}))
}

/// `attributionDataToAttributes`: the advertising identifiers become `$idfa`, `$idfv`, `$gpsAdId`
/// and `$ip`; Apple Search Ads (network 0) iAd data becomes `$mediaSource` and the campaign fields.
fn attribution_data_to_attributes(
    body: &Value,
    now_ms: i64,
) -> Vec<fr_db::sdk_surface::AttributeWrite> {
    const IDS: [(&str, &str); 4] = [
        ("rc_idfa", "$idfa"),
        ("rc_idfv", "$idfv"),
        ("rc_gps_adid", "$gpsAdId"),
        ("rc_ip_address", "$ip"),
    ];
    const IAD: [(&str, &str); 10] = [
        ("iad-campaign-name", "$campaign"),
        ("iad-adgroup-name", "$adGroup"),
        ("iad-keyword", "$keyword"),
        ("iad-creativeset-name", "$creative"),
        ("iad-campaign-id", "$appleAdsCampaignId"),
        ("iad-adgroup-id", "$appleAdsAdGroupId"),
        ("iad-keyword-id", "$appleAdsKeywordId"),
        ("iad-org-id", "$appleAdsOrgId"),
        ("iad-country-or-region", "$appleAdsCountryOrRegion"),
        ("iad-conversion-type", "$conversionType"),
    ];
    let data = body.get("data").filter(|value| value.is_object());
    let mut out: Vec<fr_db::sdk_surface::AttributeWrite> = Vec::new();
    let mut put = |key: &str, value: Option<&Value>| {
        let Some(value) = value else { return };
        if value.is_null() || value.is_object() || value.is_array() {
            return;
        }
        let text = sdk::js_string(value);
        if text.is_empty() {
            return;
        }
        out.push((
            key.to_owned(),
            Some(truncate_utf16(&text, 500).to_owned()),
            now_ms,
        ));
    };
    for (from, to) in IDS {
        put(to, data.and_then(|data| data.get(from)));
    }
    let network_is_zero = match body.get("network") {
        Some(Value::Number(number)) => number.as_f64() == Some(0.0),
        Some(Value::String(text)) => text.trim().parse::<f64>().is_ok_and(|value| value == 0.0),
        _ => false,
    };
    if network_is_zero {
        let top = data;
        let version = top
            .and_then(|data| data.get("Version3.1"))
            .filter(|value| value.is_object())
            .or(top);
        let attributed = version
            .and_then(|data| data.get("iad-attribution"))
            .is_some_and(|value| sdk::js_string(value) == "true");
        if attributed {
            put("$mediaSource", Some(&json!("Apple Search Ads")));
            for (from, to) in IAD {
                put(to, version.and_then(|data| data.get(from)));
            }
        }
    }
    out
}

/// `POST /v1/subscribers/{id}/adservices_attribution`: the token is resolved with Apple's public
/// API after the answer ([`crate::adservices`]).
async fn adservices_attribution(
    State(state): State<AppState>,
    Path(app_user_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let deferred = crate::deferred::Deferred::default();
    let mut response =
        match adservices_attribution_answer(&state, &headers, &app_user_id, &body, now, &deferred)
            .await
        {
            Ok(body) => answer(now, StatusCode::OK, body),
            Err(error) => sdk_error(now, error),
        };
    deferred.attach(&mut response);
    response
}

async fn adservices_attribution_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_app_user_id: &str,
    body: &[u8],
    now: DateTime<Utc>,
    deferred: &crate::deferred::Deferred,
) -> Result<Value, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    let app_user_id = sdk::path_app_user_id(raw_app_user_id)?;
    let body = body_json(body);
    let token = body
        .get("aad_attribution_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if token.is_empty() {
        return Err(SdkError::BadRequestParams(
            "aad_attribution_token is required.".to_owned(),
        ));
    }
    let (customer, _) =
        fr_db::models::get_or_create_customer(&client, &auth.project_id, &app_user_id, now).await?;
    drop(client);
    crate::adservices::resolve_in_background(state, deferred, &customer.id, token);
    Ok(json!({}))
}

/// `GET /v1/subscribers/{id}/health_report_availability`: no logs to report.
async fn health_report_availability(
    State(state): State<AppState>,
    Path(_app_user_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = match connect_and_authorize(&state, &headers).await {
        Ok(_) => answer(now, StatusCode::OK, json!({ "report_logs": false })),
        Err(error) => sdk_error(now, error),
    };
    response
}

/// `GET /v1/subscribers/{id}/health_report`: passed, with the app it was asked for.
async fn health_report(
    State(state): State<AppState>,
    Path(_app_user_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = match health_report_answer(&state, &headers).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn health_report_answer(state: &AppState, headers: &HeaderMap) -> Result<Value, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    drop(client);
    Ok(json!({
        "status": "passed",
        "project_id": auth.project_id,
        "app_id": auth.app_id,
        "checks": [],
    }))
}

// ---- Workflows, events and external purchases --------------------------------------------------

/// `GET /v1/subscribers/{id}/workflows`: no remote paywall workflows, so the SDK uses the offering's
/// own paywall.
async fn workflows(
    State(state): State<AppState>,
    Path(_app_user_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = match connect_and_authorize(&state, &headers).await {
        Ok(_) => answer(
            now,
            StatusCode::OK,
            json!({ "workflows": [], "ui_config": {} }),
        ),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn workflow_missing(
    State(state): State<AppState>,
    Path((_app_user_id, _workflow)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = match connect_and_authorize(&state, &headers).await {
        Ok(_) => sdk_error(now, SdkError::NotFound("Workflow not found.".to_owned())),
        Err(error) => sdk_error(now, error),
    };
    response
}

/// `POST /v1/events`: the SDK's batched paywall, Customer Center and ad events, kept in
/// `sdk_events` for the charts. The endpoint takes a public key and the SDK resends a batch until
/// it gets a 2xx, so a malformed event is skipped, duplicates (the same event id) are stored once,
/// and the batch never fails for its contents (only authentication and the database can).
async fn events(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let now = state.now();
    let deferred = crate::deferred::Deferred::default();
    let mut response = match events_answer(&state, &headers, &body, now, &deferred).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    deferred.attach(&mut response);
    response
}

/// `MAX_BODY_BYTES` (`services/sdk-events.ts`): an oversized batch is dropped unread.
const MAX_EVENTS_BODY_BYTES: usize = 512_000;
const MAX_EVENTS: usize = 500;
const MAX_EVENT_PAYLOAD: usize = 8_000;
const MAX_EVENT_STRING: usize = 500;

async fn events_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
    now: DateTime<Utc>,
    deferred: &crate::deferred::Deferred,
) -> Result<Value, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    let length = sdk::header_str(headers, "content-length")
        .and_then(|text| text.parse::<usize>().ok())
        .unwrap_or(body.len());
    if length > MAX_EVENTS_BODY_BYTES || body.len() > MAX_EVENTS_BODY_BYTES {
        drop(client);
        return Ok(json!({}));
    }
    let parsed = sdk::parse_body(body);
    let mut raw = match parsed.get("events") {
        Some(Value::Array(items)) => items.clone(),
        _ => {
            drop(client);
            return Ok(json!({}));
        }
    };
    // A subscriber token records events for its own app user id only (`ev?.app_user_id ===
    // sub.appUserId`: anything but that exact string is dropped).
    if let Some(subscriber) = &auth.subscriber {
        raw.retain(|event| event.get("app_user_id").and_then(Value::as_str) == Some(subscriber));
    }
    let app_type = auth.app_type.clone();
    let sandbox_header = sdk::header_str(headers, "x-is-sandbox") == Some("true");
    let mut sdk_ids = std::collections::HashSet::new();
    let rows: Vec<fr_db::rest_v1::SdkEventRow> = raw
        .iter()
        .take(MAX_EVENTS)
        .filter_map(|event| {
            let event = event.as_object()?;
            let event_type = match event.get("type") {
                Some(Value::String(event_type)) if !event_type.is_empty() => clean(event_type, 64),
                _ => return None,
            };
            let app_user_id = match event.get("app_user_id") {
                Some(Value::String(app_user_id)) if !app_user_id.is_empty() => {
                    Some(clean(app_user_id, 100))
                }
                _ => None,
            };
            let ms = event
                .get("timestamp_ms")
                .or_else(|| event.get("timestamp"))
                .map(sdk::js_string)
                .and_then(|text| text.parse::<f64>().ok());
            // Timestamps in the future (a wrong device clock) or before 2015 are replaced by the
            // time we received the event.
            let occurred_at = match ms {
                Some(ms)
                    if ms.is_finite()
                        && ms > 1_420_070_400_000.0
                        && ms <= now.timestamp_millis() as f64 + 86_400_000.0 =>
                {
                    DateTime::from_timestamp_millis(ms as i64).unwrap_or(now)
                }
                _ => now,
            };
            let is_sandbox = match event.get("is_sandbox") {
                Some(Value::Bool(value)) => *value,
                _ => sandbox_header || app_type.as_deref() == Some("test_store"),
            };
            let id = match event
                .get("id")
                .and_then(Value::as_str)
                .map(|id| clean(id, 64))
            {
                // Only events with the SDK's own id are forwarded: a resend maps to the same row.
                Some(id) if !id.is_empty() => {
                    sdk_ids.insert(id.clone());
                    id
                }
                _ => uuid_v4(),
            };
            Some(fr_db::rest_v1::SdkEventRow {
                id,
                app_user_id,
                event_type,
                is_sandbox,
                occurred_at,
                payload: payload_of(&Value::Object(event.clone())),
            })
        })
        .collect();
    if rows.is_empty() {
        drop(client);
        return Ok(json!({}));
    }
    let wanted: Vec<String> = rows
        .iter()
        .filter_map(|row| row.app_user_id.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let customer_ids = fr_db::rest_v1::customer_ids_for(&client, &auth.project_id, &wanted).await?;
    fr_db::rest_v1::insert_sdk_events(
        &client,
        &auth.project_id,
        auth.app_id.as_deref(),
        &rows,
        &customer_ids,
        now,
    )
    .await?;
    // Paywall events go to the webhooks and integrations whose filter names their type, after
    // the answer (`deps.defer`); this never fails the batch (the SDK would resend it forever).
    let forwarded: Vec<fr_db::rest_v1::SdkEventRow> = rows
        .into_iter()
        .filter(|row| sdk_ids.contains(&row.id))
        .collect();
    drop(client);
    if !forwarded.is_empty()
        && let Some(database_url) = state.database_url().map(str::to_owned)
    {
        let project_id = auth.project_id.clone();
        let app_id = auth.app_id.clone();
        let app_type = auth.app_type.clone();
        deferred.push(async move {
            let client = match fr_db::connect(&database_url).await {
                Ok(client) => client,
                Err(error) => {
                    eprintln!("Forwarding paywall events failed: {error}");
                    return;
                }
            };
            let rows: Vec<&fr_db::rest_v1::SdkEventRow> = forwarded.iter().collect();
            crate::paywall_events::forward(
                &client,
                &crate::paywall_events::Batch {
                    project_id: &project_id,
                    app_id: app_id.as_deref(),
                    app_type: app_type.as_deref(),
                    now,
                },
                &rows,
                &customer_ids,
            )
            .await;
        });
    }
    Ok(json!({}))
}

/// Strips NUL, which the TypeScript's Postgres rejects in text and jsonb.
fn clean(text: &str, max: usize) -> String {
    truncate_utf16(&text.replace('\u{0000}', ""), max).to_owned()
}

/// `sanitize`: no NUL characters, strings capped, nesting limited.
fn sanitize(value: &Value, depth: usize) -> Value {
    match value {
        Value::String(text) => Value::String(clean(text, MAX_EVENT_STRING)),
        Value::Null | Value::Number(_) | Value::Bool(_) => value.clone(),
        Value::Array(items) if depth < 4 => Value::Array(
            items
                .iter()
                .take(50)
                .map(|item| sanitize(item, depth + 1))
                .collect(),
        ),
        Value::Object(map) if depth < 4 => {
            let mut out = Map::new();
            for (key, item) in map.iter().take(100) {
                out.insert(clean(key, 100), sanitize(item, depth + 1));
            }
            Value::Object(out)
        }
        _ => Value::Null,
    }
}

/// `payloadOf`: the event itself, without nested objects when it is too large, else only its
/// scalars' first characters.
fn payload_of(event: &Value) -> Value {
    let sanitized = sanitize(event, 0);
    if serde_json::to_string(&sanitized)
        .map(|text| text.len())
        .unwrap_or(0)
        <= MAX_EVENT_PAYLOAD
    {
        return sanitized;
    }
    let mut flat = Map::new();
    if let Value::Object(map) = &sanitized {
        for (key, value) in map {
            if !value.is_object() && !value.is_array() {
                flat.insert(key.clone(), value.clone());
            }
        }
    }
    let flat = Value::Object(flat);
    if serde_json::to_string(&flat)
        .map(|text| text.len())
        .unwrap_or(0)
        <= MAX_EVENT_PAYLOAD
    {
        return flat;
    }
    let mut head = Map::new();
    if let Value::Object(map) = &flat {
        for (key, value) in map.iter().take(40) {
            head.insert(
                key.clone(),
                match value {
                    Value::String(text) => Value::String(truncate_utf16(text, 100).to_owned()),
                    other => other.clone(),
                },
            );
        }
    }
    Value::Object(head)
}

/// `POST /v1/diagnostics`: accepted.
async fn diagnostics(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let now = state.now();
    let response = match connect_and_authorize(&state, &headers).await {
        Ok(_) => answer(now, StatusCode::OK, json!({})),
        Err(error) => sdk_error(now, error),
    };
    response
}

/// `POST /v1/external_purchase_tokens` (Apple's external purchase and link-out flows): the token is
/// acknowledged with an id, which is all the SDK reads.
async fn external_purchase_token(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let response = match external_purchase_token_answer(&state, &headers, &body).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn external_purchase_token_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, SdkError> {
    let (client, _auth) = connect_and_authorize(state, headers).await?;
    drop(client);
    let body = body_json(body);
    let purchase_type = if body.get("purchase_type").and_then(Value::as_str) == Some("IN_APP") {
        "IN_APP"
    } else {
        "LINK_OUT"
    };
    let token_source = if body
        .get("token")
        .is_some_and(|token| !sdk::js_string(token).is_empty())
    {
        "APPLE_SDK"
    } else {
        "RC_GENERATED"
    };
    Ok(json!({
        "id": format!("ept{}", uuid_v4().replace('-', "")),
        "purchase_type": purchase_type,
        "is_sandbox": sdk::header_str(headers, "x-is-sandbox") == Some("true"),
        "token_source": token_source,
    }))
}

// ---- rcbilling ---------------------------------------------------------------------------------

/// `GET /rcbilling/v1/subscribers/{id}/products`: the web-billing catalogue in the shape
/// `fixtures/ios/resp-web-billing-products.json` describes.
async fn billing_products(
    State(state): State<AppState>,
    Path(app_user_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let now = state.now();
    let response = match billing_products_answer(&state, &headers, &app_user_id, &uri).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn billing_products_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_app_user_id: &str,
    uri: &Uri,
) -> Result<Value, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    let query = query_pairs(uri);
    let ids: Vec<String> = query
        .iter()
        .filter(|(key, _)| key == "id")
        .map(|(_, value)| value.clone())
        .collect();
    let rows = match &auth.app_id {
        Some(app_id) => fr_db::sdk_surface::billing_products(&client, app_id).await?,
        None => Vec::new(),
    };
    let rows: Vec<&fr_db::sdk_surface::BillingProductRow> = rows
        .iter()
        .filter(|product| ids.is_empty() || ids.contains(&product.store_identifier))
        .collect();
    let priced: Vec<String> = rows
        .iter()
        .filter(|product| product.test_store_price_micros.is_some())
        .map(|product| product.id.clone())
        .collect();
    let price_rows = fr_db::catalog::product_prices_for(&client, &priced).await?;
    let currency = query
        .iter()
        .find(|(key, _)| key == "currency")
        .map(|(_, value)| value.clone());
    let mut country = sdk::header_str(headers, "x-storefront")
        .and_then(|value| crate::country::alpha2(Some(value)));
    let app_user_id = crate::offerings::decode_uri_component(raw_app_user_id)
        .unwrap_or_else(|_| raw_app_user_id.to_owned());
    let choice = rows.iter().any(|product| {
        price_rows
            .iter()
            .filter(|row| row.product_id == product.id)
            .count()
            > 1
    });
    if country.is_none() && currency.is_none() && choice && !app_user_id.is_empty() {
        country =
            fr_db::sdk_surface::customer_country(&client, &auth.project_id, &app_user_id).await?;
    }
    let product_details: Vec<Value> = rows
        .iter()
        .map(|product| {
            let price = product_price(product, &price_rows, currency.as_deref(), country.as_deref());
            let amount_micros = price.as_ref().map(|(_, micros)| *micros).unwrap_or(0);
            let currency = price
                .as_ref()
                .map(|(currency, _)| currency.clone())
                .unwrap_or_else(|| "USD".to_owned());
            let price = json!({
                "amount": amount_micros as f64 / 1_000_000.0,
                "amount_micros": amount_micros,
                "currency": currency,
            });
            let subscription = product.product_type == "subscription";
            let period = product.duration.clone().unwrap_or_else(|| "P1M".to_owned());
            let option = json!({
                "id": "base",
                "price_id": "base",
                "base": if subscription { json!({ "period_duration": period, "cycle_count": 1, "price": price }) } else { Value::Null },
                "base_price": if subscription { Value::Null } else { price.clone() },
                "trial": Value::Null,
                "intro_price": Value::Null,
            });
            let product_type = if subscription {
                "subscription"
            } else if product.product_type == "consumable" {
                "consumable"
            } else {
                "non_consumable"
            };
            json!({
                "identifier": product.store_identifier,
                "product_type": product_type,
                "title": product.display_name.clone().unwrap_or_else(|| product.store_identifier.clone()),
                "description": Value::Null,
                "current_price": price,
                "normal_period_duration": if subscription { Value::String(period) } else { Value::Null },
                "default_purchase_option_id": "base",
                "default_subscription_option_id": if subscription { json!("base") } else { Value::Null },
                "purchase_options": { "base": option },
                "subscription_options": if subscription { json!({ "base": option }) } else { json!({}) },
            })
        })
        .collect();
    drop(client);
    Ok(json!({ "product_details": product_details }))
}

/// `priceList` + `pickPrice`: the default price, then the other currencies; the wanted currency, the
/// storefront's country currency, else the default.
fn product_price(
    product: &fr_db::sdk_surface::BillingProductRow,
    rows: &[fr_db::catalog::ProductPriceRow],
    currency: Option<&str>,
    country: Option<&str>,
) -> Option<(String, i64)> {
    let mut by_currency: std::collections::BTreeMap<String, i64> =
        std::collections::BTreeMap::new();
    for row in rows.iter().filter(|row| row.product_id == product.id) {
        by_currency.insert(row.currency.to_uppercase(), row.amount_micros);
    }
    let default = match (
        product.test_store_price_micros,
        product.test_store_price_currency.as_deref(),
    ) {
        (Some(micros), Some(currency)) if !currency.is_empty() => {
            let currency = currency.to_uppercase();
            let micros = by_currency.remove(&currency).unwrap_or(micros);
            Some((currency, micros))
        }
        _ => None,
    };
    let mut prices: Vec<(String, i64)> = default.into_iter().collect();
    prices.extend(by_currency);
    let find = |wanted: &str| {
        prices
            .iter()
            .find(|(code, _)| code == &wanted.to_uppercase())
            .cloned()
    };
    currency
        .and_then(find)
        .or_else(|| crate::country::currency_of_country(country).and_then(find))
        .or_else(|| prices.first().cloned())
}

/// `GET /rcbilling/v1/subscribers/{id}/offering_products`: no web offerings.
async fn billing_offering_products(
    State(state): State<AppState>,
    Path(_app_user_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = match connect_and_authorize(&state, &headers).await {
        Ok(_) => answer(now, StatusCode::OK, json!({ "offerings": {} })),
        Err(error) => sdk_error(now, error),
    };
    response
}

/// `GET /rcbilling/v1/branding`: the app's name and no custom look.
async fn branding(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let now = state.now();
    let response = match branding_answer(&state, &headers).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn branding_answer(state: &AppState, headers: &HeaderMap) -> Result<Value, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    let name = match &auth.app_id {
        Some(app_id) => fr_db::sdk_surface::app_name(&client, app_id).await?,
        None => None,
    };
    drop(client);
    let id = auth
        .app_id
        .clone()
        .unwrap_or_else(|| auth.project_id.clone());
    Ok(json!({
        "id": id,
        "app_name": name,
        "app_icon": Value::Null,
        "app_icon_webp": Value::Null,
        "app_wordmark": Value::Null,
        "app_wordmark_webp": Value::Null,
        "appearance": Value::Null,
        "support_email": Value::Null,
        "gateway_tax_collection_enabled": false,
        "brand_font_config": Value::Null,
    }))
}

/// `POST /rcbilling/v1/purchase` and the checkout start routes: web billing inside the SDK is not
/// available.
async fn no_checkout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let now = state.now();
    let response = match connect_and_authorize(&state, &headers).await {
        Ok(_) => answer(
            now,
            StatusCode::BAD_REQUEST,
            json!({
                "code": crate::error::INVALID_PLATFORM,
                "message": "Web Billing checkout inside the SDK is not available on FullRevenue. Use a purchase link or the hosted checkout.",
            }),
        ),
        Err(error) => sdk_error(now, error),
    };
    response
}

/// The checkout-session routes: no such session.
async fn no_session(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let now = state.now();
    let response = match connect_and_authorize(&state, &headers).await {
        Ok(_) => sdk_error(now, SdkError::NoOperationSession),
        Err(error) => sdk_error(now, error),
    };
    response
}

// ---- Subscriber-token aliases ------------------------------------------------------------------

/// The route each IAM path is served by (`IAM_PATHS` in `sdk.ts`).
#[derive(Debug, Clone, Copy)]
enum Iam {
    CustomerInfo,
    Offerings,
    IntroEligibility,
    Attribution,
    AttributesPost,
    AttributesGet,
    AdServices,
    HealthReport,
    CustomerCenter,
    CreateTicket,
    VirtualCurrencies,
    RestoreEligibility,
    RewardVerification,
    OfferingProducts,
    Products,
}

impl Iam {
    /// The served route's path for an (already encoded) app user id.
    fn path(self, user: &str, transaction: Option<&str>) -> String {
        match self {
            Self::CustomerInfo => format!("/v1/subscribers/{user}"),
            Self::Offerings => format!("/v1/subscribers/{user}/offerings"),
            Self::IntroEligibility => format!("/v1/subscribers/{user}/intro_eligibility"),
            Self::Attribution => format!("/v1/subscribers/{user}/attribution"),
            Self::AttributesPost | Self::AttributesGet => {
                format!("/v1/subscribers/{user}/attributes")
            }
            Self::AdServices => format!("/v1/subscribers/{user}/adservices_attribution"),
            Self::HealthReport => format!("/v1/subscribers/{user}/health_report"),
            Self::CustomerCenter => format!("/v1/customercenter/{user}"),
            Self::CreateTicket => "/v1/customercenter/support/create-ticket".to_owned(),
            Self::VirtualCurrencies => format!("/v1/subscribers/{user}/virtual_currencies"),
            Self::RestoreEligibility => format!("/v1/subscribers/{user}/restore/eligibility"),
            Self::RewardVerification => format!(
                "/v1/subscribers/{user}/ads/reward_verifications/{}",
                transaction.unwrap_or("")
            ),
            Self::OfferingProducts => format!("/rcbilling/v1/subscribers/{user}/offering_products"),
            Self::Products => format!("/rcbilling/v1/subscribers/{user}/products"),
        }
    }

    fn is_post(self) -> bool {
        matches!(
            self,
            Self::IntroEligibility
                | Self::Attribution
                | Self::AttributesPost
                | Self::AdServices
                | Self::CreateTicket
                | Self::RestoreEligibility
        )
    }
}

/// The `/v1/customer/*` and `/rcbilling/v1/customer/*` IAM paths: `subscriberOf` (an app key is 401
/// `7224`), then the matching `/v1/subscribers/{app_user_id}` route for the token's app user id,
/// with the query string, headers and body as sent. The TypeScript re-dispatches the rewritten
/// request through the SDK router (`r.fetch`), so the subscriber pin runs again on the rewritten
/// path; the handlers then read the path segment as the router would have decoded it once.
async fn iam(
    State(state): State<AppState>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
    target: Iam,
    transaction: Option<String>,
) -> Response {
    let now = state.now();
    let user = match iam_subscriber(&state, &headers).await {
        Ok(user) => user,
        Err(error) => return sdk_error(now, error),
    };
    let encoded = fr_stores::google::api::encode_uri_component(&user);
    let path = target.path(&encoded, transaction.as_deref());
    if sdk::sdk_auth::path_names_another_user(&path, target.is_post(), &user) {
        return sdk_error(now, sdk::sdk_auth::other_user());
    }
    let uri = match uri.query() {
        Some(query) => format!("{path}?{query}"),
        None => path,
    }
    .parse::<Uri>()
    .unwrap_or(uri);
    // The router decodes `encodeURIComponent(user)` once: the handlers get `user` back.
    let id = Path(user);
    let state = State(state);
    match target {
        Iam::CustomerInfo => sdk::subscriber(state, id, headers).await,
        Iam::Offerings => crate::offerings::offerings_subscriber(state, id, uri, headers).await,
        Iam::IntroEligibility => intro_eligibility(state, id, headers, body).await,
        Iam::Attribution => attribution(state, id, headers, body).await,
        Iam::AttributesPost => attributes_post(state, id, headers, body).await,
        Iam::AttributesGet => attributes_get(state, id, headers).await,
        Iam::AdServices => adservices_attribution(state, id, headers, body).await,
        Iam::HealthReport => health_report(state, id, headers).await,
        Iam::CustomerCenter => customer_center(state, id, headers).await,
        Iam::CreateTicket => create_ticket(state, headers, body).await,
        Iam::VirtualCurrencies => virtual_currencies(state, id, headers).await,
        Iam::RestoreEligibility => restore_eligibility(state, id, headers).await,
        Iam::RewardVerification => {
            let transaction = Path((id.0, transaction.unwrap_or_default()));
            sdk::reward_verification(state, transaction, headers).await
        }
        Iam::OfferingProducts => billing_offering_products(state, id, headers).await,
        Iam::Products => billing_products(state, id, headers, uri).await,
    }
}

/// `subscriberOf`: the token's app user id, or the handler's own 401 for an app key.
async fn iam_subscriber(state: &AppState, headers: &HeaderMap) -> Result<String, SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    drop(client);
    auth.subscriber.ok_or(SdkError::SubscriberRequired)
}

/// `new URL(c.req.url).searchParams`: the query pairs, in order, percent-decoded (`+` is a space).
fn query_pairs(uri: &Uri) -> Vec<(String, String)> {
    let path = uri
        .path_and_query()
        .map(|path| path.as_str())
        .unwrap_or("/");
    url::Url::parse(&format!("http://localhost{path}"))
        .map(|url| url.query_pairs().into_owned().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_account_token_matches_storekit_rules() {
        assert_eq!(app_account_token_for("user-1", false), "user-1");
        assert_eq!(
            app_account_token_for("01234567-89AB-CDEF-0123-456789ABCDEF", true),
            "01234567-89ab-cdef-0123-456789abcdef"
        );
        assert_eq!(app_account_token_for("user-1", true), "");
    }

    #[test]
    fn attribution_data_becomes_the_reserved_attributes() {
        let attrs = attribution_data_to_attributes(
            &json!({
                "network": 0,
                "data": {
                    "rc_idfa": "idfa-1",
                    "Version3.1": {
                        "iad-attribution": "true",
                        "iad-campaign-name": "Launch",
                        "iad-keyword": "scan"
                    }
                }
            }),
            1_000,
        );
        let map: std::collections::BTreeMap<String, Option<String>> = attrs
            .into_iter()
            .map(|(key, value, _)| (key, value))
            .collect();
        assert_eq!(map.get("$idfa"), Some(&Some("idfa-1".to_owned())));
        assert_eq!(
            map.get("$mediaSource"),
            Some(&Some("Apple Search Ads".to_owned()))
        );
        assert_eq!(map.get("$campaign"), Some(&Some("Launch".to_owned())));
        assert!(!map.contains_key("$adGroup"));
    }

    #[test]
    fn device_attributes_resolve_the_ip_marker() {
        let mut headers = HeaderMap::new();
        headers.insert("x-real-ip", "198.51.100.7".parse().unwrap());
        let attributes = resolve_device_attributes(
            &json!({ "$ip": { "value": "true" }, "$email": { "value": "a@b.co" } }),
            &headers,
        );
        let map: std::collections::BTreeMap<String, Value> = attributes.into_iter().collect();
        assert_eq!(map["$ip"]["value"], json!("198.51.100.7"));
        assert_eq!(map["$email"]["value"], json!("a@b.co"));
    }

    #[test]
    fn email_validation_matches_the_mailer() {
        assert!(is_email("ana@example.com"));
        assert!(is_email("a+tag@sub.example.co"));
        assert!(!is_email("ana@example"));
        assert!(!is_email("ana example@example.com"));
        assert!(!is_email("@example.com"));
    }

    #[test]
    fn offer_signature_is_der_and_verifies_over_the_apple_payload() {
        use p256::ecdsa::signature::Verifier;

        let secret = p256::SecretKey::random(&mut rand::rngs::OsRng);
        let pem = {
            use p256::pkcs8::EncodePrivateKey;
            secret
                .to_pkcs8_pem(p256::pkcs8::LineEnding::LF)
                .unwrap()
                .to_string()
        };
        let credentials = fr_stores::apple::AppleCredentials {
            key_id: "KEYID12345".to_owned(),
            issuer_id: "issuer".to_owned(),
            private_key: pem,
            bundle_id: "com.example.app".to_owned(),
        };
        let now = DateTime::parse_from_rfc3339("2026-09-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let signature = sign_offer(&credentials, "prod.monthly", "promo1", "user-1", now).unwrap();
        assert_eq!(signature.timestamp, now.timestamp_millis());
        let payload = [
            "com.example.app",
            "KEYID12345",
            "prod.monthly",
            "promo1",
            "user-1",
            signature.nonce.as_str(),
            &now.timestamp_millis().to_string(),
        ]
        .join(&SEP.to_string());
        let der = {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD
                .decode(&signature.signature)
                .unwrap()
        };
        let parsed = Signature::from_der(&der).unwrap();
        p256::ecdsa::VerifyingKey::from(secret.public_key())
            .verify(payload.as_bytes(), &parsed)
            .expect("the signature verifies over Apple's payload");
    }
}
