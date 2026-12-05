//! The secret-key REST API v1 subscriber actions (`apps/server/src/routes/rest-v1.ts`).
//!
//! Sources, ported literally:
//! - `routes/rest-v1.ts` (the routes, the bodies, the answers);
//! - `services/store-actions.ts` (`revokeSubscription`, `cancelSubscription`,
//!   `extendSubscription`, `refundOrder`, the id lookups and the error kinds);
//! - `services/purchases.ts` (`applyPurchases`' promotional chain);
//! - `repo/customers.ts` (`loadState` through [`crate::sdk::customer_state`]).
//!
//! What stays on the wire exactly like the TypeScript:
//! - every route authenticates first (an unknown key is 401 `7225`), then requires a **secret** key:
//!   a public app key is 403 `7225` "This endpoint requires a secret API key.";
//! - a subscriber that does not exist is 404 `7259` "Subscriber not found.", except on the grant
//!   (`promotional`) and override (`offerings/{offering}/override`) paths, which create the
//!   customer like `getOrCreateCustomer` does;
//! - every answer is the customer-info document with attributes (the SDK's `GET
//!   /v1/subscribers/{id}` body for a secret key), except the subscriber delete (`{app_user_id}`)
//!   and the alias route;
//! - store actions answer the backend codes the clients know: 7259 no such subscription, 7000 the
//!   action does not exist for this store, 7226 bad parameters, 7101 the store refused (400) or
//!   could not be reached (503).
//!
//! Known gaps versus the TypeScript (recorded in the block report):
//! - a Galaxy Store action calls Samsung's subscription API and reads the purchase back, but the
//!   token is minted per call (the TypeScript caches it for 50 minutes) and the notification-aware
//!   merge of a re-read (`mergeSnapshot`) is not ported;
//! - the App Store extension is not read back after Apple accepts it (`readAppleSubscription`
//!   is not ported); the next notification or receipt sync records the new renewal date.

// The handlers mirror the TypeScript's `const response = …; return response`, which the server-time
// header is attached to.
#![allow(clippy::let_and_return)]

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{delete, post};
use chrono::{DateTime, Utc};
use fr_core::customer_info::{CustomerInfoOptions, build_customer_info};
use serde_json::{Value, json};

use crate::AppState;
use crate::apple_client::AppleGateway;
use crate::error::SdkError;
use crate::sdk::sdk_rest::{answer, connect_and_authorize, sdk_error};
use crate::sdk::{self, KeyKind};

/// The routes this module owns.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/subscribers/{id}", delete(delete_subscriber))
        .route(
            "/v1/subscribers/{id}/entitlements/{entitlement}/promotional",
            post(promotional),
        )
        .route(
            "/v1/subscribers/{id}/entitlements/{entitlement}/revoke_promotionals",
            post(revoke_promotionals),
        )
        .route(
            "/v1/subscribers/{id}/offerings/{offering}/override",
            post(set_offering_override),
        )
        .route(
            "/v1/subscribers/{id}/offerings/override",
            delete(clear_offering_override),
        )
        .route(
            "/v1/subscribers/{id}/subscriptions/{product}/revoke",
            post(revoke_subscription),
        )
        .route(
            "/v1/subscribers/{id}/subscriptions/{product}/cancel",
            post(cancel_subscription),
        )
        .route(
            "/v1/subscribers/{id}/subscriptions/{product}/defer",
            post(defer_subscription),
        )
        .route(
            "/v1/subscribers/{id}/subscriptions/{product}/extend",
            post(extend_subscription),
        )
        .route(
            "/v1/subscribers/{id}/transactions/{transaction}/refund",
            post(refund_transaction),
        )
}

/// `DURATIONS` from `routes/rest-v1.ts`: the deprecated duration enum (`null` is lifetime).
const DURATIONS: [(&str, Option<&str>); 10] = [
    ("daily", Some("P1D")),
    ("three_day", Some("P3D")),
    ("weekly", Some("P1W")),
    ("two_week", Some("P2W")),
    ("monthly", Some("P1M")),
    ("two_month", Some("P2M")),
    ("three_month", Some("P3M")),
    ("six_month", Some("P6M")),
    ("yearly", Some("P1Y")),
    ("lifetime", None),
];

// ---- Shared plumbing ---------------------------------------------------------------------------

/// `c.req.param("id")` through the route's own `decodeURIComponent` (Hono decodes the path once;
/// Axum already did, so this is that second pass).
fn path_id(raw: &str) -> Result<String, SdkError> {
    crate::offerings::decode_uri_component(raw)
        .map_err(|_| SdkError::Internal("the app user id is not decodable".to_owned()))
}

/// `requireSecret`: the REST v1 surface is secret-key only.
fn require_secret(auth: &sdk::Auth) -> Result<(), SdkError> {
    if auth.kind == KeyKind::Secret {
        Ok(())
    } else {
        Err(SdkError::SecretKeyRequired)
    }
}

/// One request: open the connection, authenticate, read the path id.
async fn begin(
    state: &AppState,
    headers: &HeaderMap,
    raw_id: &str,
) -> Result<(fr_db::Client, sdk::Auth, String), SdkError> {
    let (client, auth) = connect_and_authorize(state, headers).await?;
    require_secret(&auth)?;
    let app_user_id = path_id(raw_id)?;
    Ok((client, auth, app_user_id))
}

/// `respond`: the customer-info document a secret key reads, attributes included.
async fn subscriber_body(
    client: &fr_db::Client,
    project_id: &str,
    customer: &fr_db::models::CustomerRow,
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let (domain_state, entitlement_map) = sdk::customer_state(client, project_id, customer).await?;
    let body = build_customer_info(
        &domain_state,
        &entitlement_map,
        now,
        CustomerInfoOptions {
            include_attributes: true,
        },
    );
    serde_json::to_value(&body).map_err(|error| {
        SdkError::Internal(format!("the customer info did not serialize: {error}"))
    })
}

/// The customer the route names, by id, after the action moved it.
async fn respond_by_id(
    client: &fr_db::Client,
    project_id: &str,
    customer_id: &str,
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let customer = fr_db::models::customer_by_id(client, customer_id)
        .await?
        .ok_or_else(|| SdkError::NotFound("Subscriber not found.".to_owned()))?;
    subscriber_body(client, project_id, &customer, now).await
}

// ---- Subscriber delete -------------------------------------------------------------------------

/// `DELETE /v1/subscribers/{id}`: every subscriber token of the customer's aliases, then the
/// customer row (its aliases, subscriptions, purchases and attributes cascade).
async fn delete_subscriber(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = match delete_subscriber_answer(&state, &headers, &raw_id).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn delete_subscriber_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_id: &str,
) -> Result<Value, SdkError> {
    let (client, auth, app_user_id) = begin(state, headers, raw_id).await?;
    let customer = fr_db::models::find_customer(&client, &auth.project_id, &app_user_id)
        .await?
        .ok_or_else(|| SdkError::NotFound("Subscriber not found.".to_owned()))?;
    fr_db::rest_v1::delete_customer(&client, &auth.project_id, &customer.id).await?;
    drop(client);
    Ok(json!({ "app_user_id": app_user_id }))
}

// ---- Promotional entitlements ------------------------------------------------------------------

/// `POST /v1/subscribers/{id}/entitlements/{entitlement}/promotional`: access until `end_time_ms`,
/// or the deprecated duration enum from `start_time_ms`.
async fn promotional(
    State(state): State<AppState>,
    Path((raw_id, entitlement)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let response =
        match promotional_answer(&state, &headers, &raw_id, &entitlement, &body, now).await {
            Ok(body) => answer(now, StatusCode::OK, body),
            Err(error) => sdk_error(now, error),
        };
    response
}

async fn promotional_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_id: &str,
    entitlement: &str,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let (mut client, auth, app_user_id) = begin(state, headers, raw_id).await?;
    let body = sdk::parse_body(body);
    let start = match body.get("start_time_ms") {
        Some(value) if js_truthy(value) => datetime_ms(value, "start_time_ms")?,
        _ => now,
    };
    let (end, label) = promotional_window(&body, start, now)?;

    if fr_db::ads::entitlement_key(&client, &auth.project_id, entitlement)
        .await?
        .is_none()
    {
        return Err(SdkError::NotFound(format!(
            "Entitlement {entitlement} not found."
        )));
    }
    let (customer, _created) =
        fr_db::models::get_or_create_customer(&client, &auth.project_id, &app_user_id, now).await?;

    // A grant within 2 hours of an existing promotional expiry for the same entitlement is a
    // duplicate: RevenueCat's REST API is idempotent over that window.
    let existing = fr_db::rest_v1::promotional_chains(&client, &customer.id, entitlement).await?;
    let duplicate = existing
        .iter()
        .any(|chain| match (&chain.expires_date, &end) {
            (None, None) => true,
            (Some(stored), Some(wanted)) => {
                (*stored - *wanted).num_milliseconds().abs() < 2 * 3_600_000
            }
            _ => false,
        });
    if !duplicate {
        let store_key = fr_db::purchases::new_id(&client, "promo_", 16).await?;
        let store_transaction_id = fr_db::purchases::new_id(&client, "promo_", 16).await?;
        // `applyPurchases` with the promotional chain: the row, INITIAL_PURCHASE and its ledger
        // row; then the entitlement is named on the row.
        crate::receipts::apply_promotional(
            &mut client,
            customer.clone(),
            &crate::receipts::PromotionalChain {
                project_id: &auth.project_id,
                app_user_id: &app_user_id,
                store_key: &store_key,
                store_transaction_id: &store_transaction_id,
                product_identifier: &format!("rc_promo_{entitlement}_{label}"),
                is_sandbox: false,
                purchase_date: start,
                original_purchase_date: start,
                expires_date: end,
                entitlement,
                now,
            },
        )
        .await?;
    }
    let answer = respond_by_id(&client, &auth.project_id, &customer.id, now).await;
    drop(client);
    answer
}

/// The start/end pair and the label the grant's product identifier carries (`promotional`).
fn promotional_window(
    body: &Value,
    start: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<(Option<DateTime<Utc>>, String), SdkError> {
    let end: Option<DateTime<Utc>>;
    let label: String;
    if body.get("end_time_ms").is_some_and(js_truthy) {
        end = Some(datetime_ms(
            body.get("end_time_ms").unwrap_or(&Value::Null),
            "end_time_ms",
        )?);
        label = "custom".to_owned();
    } else if let Some(duration) = body.get("duration").and_then(Value::as_str)
        && let Some((_, iso)) = DURATIONS.iter().find(|(name, _)| *name == duration)
    {
        end = match iso {
            Some(iso) => Some(
                crate::receipts::add_duration(start, iso, 1)
                    .ok_or_else(|| SdkError::BadDuration(duration.to_owned()))?,
            ),
            None => None,
        };
        label = duration.to_owned();
    } else {
        return Err(SdkError::BadRequest(
            "end_time_ms or duration is required.".to_owned(),
        ));
    }
    if end.is_some_and(|end| end <= now) {
        return Err(SdkError::BadRequest(
            "end_time_ms must be in the future.".to_owned(),
        ));
    }
    Ok((end, label))
}

/// `Boolean(value)`: the JavaScript truthiness the TypeScript reads `end_time_ms` and
/// `start_time_ms` with.
fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// `new Date(Number(value))`: a non-numeric value is the insert failure the TypeScript answers 500
/// for.
fn datetime_ms(value: &Value, field: &str) -> Result<DateTime<Utc>, SdkError> {
    let number = match value {
        Value::Number(number) => number.as_f64().unwrap_or(f64::NAN),
        Value::String(text) => text.trim().parse::<f64>().unwrap_or(f64::NAN),
        Value::Bool(true) => 1.0,
        Value::Bool(false) => 0.0,
        Value::Null => f64::NAN,
        _ => f64::NAN,
    };
    if !number.is_finite() {
        return Err(SdkError::Internal(format!("{field} is not a date")));
    }
    Ok(DateTime::from_timestamp_millis(number as i64).unwrap_or_else(now_or_epoch))
}

fn now_or_epoch() -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(0, 0).unwrap_or_default()
}

/// `POST /v1/subscribers/{id}/entitlements/{entitlement}/revoke_promotionals`: every promotional
/// chain of the entitlement that still grants access expires now.
async fn revoke_promotionals(
    State(state): State<AppState>,
    Path((raw_id, entitlement)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response =
        match revoke_promotionals_answer(&state, &headers, &raw_id, &entitlement, now).await {
            Ok(body) => answer(now, StatusCode::OK, body),
            Err(error) => sdk_error(now, error),
        };
    response
}

async fn revoke_promotionals_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_id: &str,
    entitlement: &str,
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let (mut client, auth, app_user_id) = begin(state, headers, raw_id).await?;
    let customer = fr_db::models::find_customer(&client, &auth.project_id, &app_user_id)
        .await?
        .ok_or_else(|| SdkError::NotFound("Subscriber not found.".to_owned()))?;
    for chain in fr_db::rest_v1::promotional_chains(&client, &customer.id, entitlement).await? {
        if chain.expires_date.is_none_or(|expires| expires > now) {
            // Re-applied with `expiresDate: now`: the chain ends with EXPIRATION.
            crate::receipts::apply_promotional(
                &mut client,
                customer.clone(),
                &crate::receipts::PromotionalChain {
                    project_id: &auth.project_id,
                    app_user_id: &app_user_id,
                    store_key: &chain.store_key,
                    store_transaction_id: chain
                        .store_transaction_id
                        .as_deref()
                        .unwrap_or(&chain.store_key),
                    product_identifier: &chain.product_identifier,
                    is_sandbox: false,
                    purchase_date: chain.purchase_date,
                    original_purchase_date: chain.original_purchase_date,
                    expires_date: Some(now),
                    entitlement,
                    now,
                },
            )
            .await?;
        }
    }
    let answer = respond_by_id(&client, &auth.project_id, &customer.id, now).await;
    drop(client);
    answer
}

// ---- Offering override -------------------------------------------------------------------------

/// `POST /v1/subscribers/{id}/offerings/{offering}/override`: an offering override wins over
/// targeting and experiments (the offerings route reads it the same way).
async fn set_offering_override(
    State(state): State<AppState>,
    Path((raw_id, offering)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response =
        match set_offering_override_answer(&state, &headers, &raw_id, &offering, now).await {
            Ok(body) => answer(now, StatusCode::OK, body),
            Err(error) => sdk_error(now, error),
        };
    response
}

async fn set_offering_override_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_id: &str,
    key: &str,
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let (client, auth, app_user_id) = begin(state, headers, raw_id).await?;
    let offerings = fr_db::catalog::offering_keys(&client, &auth.project_id).await?;
    let offering = offerings
        .iter()
        .find(|offering| offering.id == key)
        .or_else(|| offerings.iter().find(|offering| offering.lookup_key == key))
        .ok_or_else(|| SdkError::NotFound("Offering not found.".to_owned()))?;
    let (customer, _created) =
        fr_db::models::get_or_create_customer(&client, &auth.project_id, &app_user_id, now).await?;
    fr_db::rest_v1::set_offering_override(&client, &customer.id, Some(&offering.id)).await?;
    let answer = respond_by_id(&client, &auth.project_id, &customer.id, now).await;
    drop(client);
    answer
}

/// `DELETE /v1/subscribers/{id}/offerings/override`: back to the project's current offering.
async fn clear_offering_override(
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = match clear_offering_override_answer(&state, &headers, &raw_id, now).await {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    };
    response
}

async fn clear_offering_override_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_id: &str,
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let (client, auth, app_user_id) = begin(state, headers, raw_id).await?;
    let customer = fr_db::models::find_customer(&client, &auth.project_id, &app_user_id)
        .await?
        .ok_or_else(|| SdkError::NotFound("Subscriber not found.".to_owned()))?;
    fr_db::rest_v1::set_offering_override(&client, &customer.id, None).await?;
    let answer = respond_by_id(&client, &auth.project_id, &customer.id, now).await;
    drop(client);
    answer
}

// ---- Store actions -----------------------------------------------------------------------------

/// Why a store action could not run (`StoreActionErrorKind` in `services/store-actions.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ActionError {
    /// `not_found`: 404 `7259`.
    NotFound(String),
    /// `unsupported`: 400 `7000`, the action does not exist for this store.
    Unsupported(String),
    /// `invalid`: 400 `7226`, the parameters the action needs were wrong.
    Invalid(String),
    /// `rejected`: 400 `7101`, the store refused the request.
    Rejected(String),
    /// `unavailable`: 503 `7101`, the store could not be reached (worth retrying).
    Unavailable(String),
}

impl From<ActionError> for SdkError {
    fn from(error: ActionError) -> Self {
        match error {
            ActionError::NotFound(message) => Self::NotFound(message),
            ActionError::Unsupported(message) => Self::InvalidPlatform(message),
            ActionError::Invalid(message) => Self::BadRequestParams(message),
            ActionError::Rejected(message) => Self::StoreRefused(message),
            ActionError::Unavailable(message) => Self::StoreProblem(message),
        }
    }
}

/// `storeName`: the human name the action messages carry.
pub(crate) fn store_name(store: &str) -> &'static str {
    match store {
        "app_store" | "mac_app_store" => "App Store",
        "play_store" => "Google Play",
        "galaxy" => "Galaxy Store",
        "test_store" => "Test Store",
        "promotional" => "promotional",
        _ => "store",
    }
}

/// The store action a route asks for (`storeAction`'s `run` callback).
enum Action {
    Revoke,
    Cancel,
    Defer(Value),
    Extend(Value),
    Refund,
}

/// The store action every route runs: authenticate as a secret key, find the subscriber (404 when
/// absent), run the action, then answer the customer info.
async fn store_action(
    state: &AppState,
    headers: &HeaderMap,
    raw_id: &str,
    product: &str,
    action: Action,
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let (mut client, auth, app_user_id) = begin(state, headers, raw_id).await?;
    let customer = fr_db::models::find_customer(&client, &auth.project_id, &app_user_id)
        .await?
        .ok_or_else(|| SdkError::NotFound("Subscriber not found.".to_owned()))?;
    dispatch_action(state, &mut client, &customer.id, product, action, now).await?;
    let answer = respond_by_id(&client, &auth.project_id, &customer.id, now).await;
    drop(client);
    answer
}

async fn dispatch_action(
    state: &AppState,
    client: &mut fr_db::Client,
    customer_id: &str,
    product: &str,
    action: Action,
    now: DateTime<Utc>,
) -> Result<(), ActionError> {
    match action {
        Action::Revoke => revoke(client, state, customer_id, product, now).await,
        Action::Cancel => cancel(client, state, customer_id, product, now).await,
        Action::Defer(body) => defer(client, state, customer_id, product, &body, now).await,
        Action::Extend(body) => extend(client, state, customer_id, product, &body, now).await,
        Action::Refund => refund(client, state, customer_id, product, now).await,
    }
}

/// `POST /v1/subscribers/{id}/subscriptions/{product}/revoke`: refund the latest order and revoke
/// access (Google Play) or refund and end access (Galaxy Store).
async fn revoke_subscription(
    State(state): State<AppState>,
    Path((raw_id, product)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = store_action(&state, &headers, &raw_id, &product, Action::Revoke, now).await;
    match response {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    }
}

async fn revoke(
    client: &mut fr_db::Client,
    state: &AppState,
    customer_id: &str,
    product: &str,
    now: DateTime<Utc>,
) -> Result<(), ActionError> {
    let project_id = project_of(client, customer_id).await?;
    let row = fr_db::rest_v1::subscription_by_product(client, customer_id, product)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            ActionError::NotFound(format!("The customer has no subscription to {product}."))
        })?;
    if row.store == "galaxy" {
        return galaxy_action(
            client,
            state,
            &project_id,
            &row,
            fr_stores::galaxy::GalaxyAction::Revoke,
            row.store_transaction_id.clone(),
            now,
        )
        .await;
    }
    if row.store != "play_store" {
        return Err(ActionError::Unsupported(format!(
            "Refunding and revoking a subscription is not supported for {} purchases. It works for Google Play and Galaxy Store subscriptions.",
            store_name(&row.store)
        )));
    }
    let app = action_app(state, client, &project_id, &row).await?;
    let reader = play_reader(state, &app, "Google Play").await?;
    reader
        .api()
        .revoke_subscription(reader.auth(), &row.store_key)
        .await
        .map_err(|error| google_failure(error, "Google Play"))?;
    resync_play(state, client, &app, &row.store_key, Some(now), None, now).await;
    Ok(())
}

/// `POST /v1/subscribers/{id}/subscriptions/{product}/cancel`: stop renewal; access continues to
/// the end of the paid period.
async fn cancel_subscription(
    State(state): State<AppState>,
    Path((raw_id, product)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = store_action(&state, &headers, &raw_id, &product, Action::Cancel, now).await;
    match response {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    }
}

async fn cancel(
    client: &mut fr_db::Client,
    state: &AppState,
    customer_id: &str,
    product: &str,
    now: DateTime<Utc>,
) -> Result<(), ActionError> {
    // v1 cancel names the chain by a store transaction id, not by product.
    let project_id = project_of(client, customer_id).await?;
    let row = fr_db::rest_v1::subscription_by_transaction(client, customer_id, product)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            ActionError::NotFound(format!(
                "The customer has no subscription with transaction {product}."
            ))
        })?;
    if row.store == "galaxy" {
        return galaxy_action(
            client,
            state,
            &project_id,
            &row,
            fr_stores::galaxy::GalaxyAction::Cancel,
            None,
            now,
        )
        .await;
    }
    if row.store != "play_store" {
        return Err(ActionError::Unsupported(format!(
            "Cancelling a subscription is not supported for {} purchases. It works for Google Play and Galaxy Store subscriptions.",
            store_name(&row.store)
        )));
    }
    let app = action_app(state, client, &project_id, &row).await?;
    let reader = play_reader(state, &app, "Google Play").await?;
    reader
        .api()
        .cancel_subscription(reader.auth(), &row.store_key)
        .await
        .map_err(|error| google_failure(error, "Google Play"))?;
    resync_play(state, client, &app, &row.store_key, None, None, now).await;
    Ok(())
}

/// `POST /v1/subscribers/{id}/subscriptions/{product}/defer`: move the next renewal later (Google
/// Play only).
async fn defer_subscription(
    State(state): State<AppState>,
    Path((raw_id, product)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let response = defer_answer(&state, &headers, &raw_id, &product, &body, now).await;
    match response {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    }
}

async fn defer_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_id: &str,
    product: &str,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let body = sdk::parse_body(body);
    store_action(state, headers, raw_id, product, Action::Defer(body), now).await
}

async fn defer(
    client: &mut fr_db::Client,
    state: &AppState,
    customer_id: &str,
    product: &str,
    body: &Value,
    now: DateTime<Utc>,
) -> Result<(), ActionError> {
    let project_id = project_of(client, customer_id).await?;
    let row = fr_db::rest_v1::subscription_by_product(client, customer_id, product)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            ActionError::NotFound(format!("The customer has no subscription to {product}."))
        })?;
    if row.store != "play_store" {
        return Err(ActionError::Unsupported(
            "Deferring is only supported for Google Play subscriptions. Use extend for App Store subscriptions."
                .to_owned(),
        ));
    }
    let app = action_app(state, client, &project_id, &row).await?;
    let reader = play_reader(state, &app, "Google Play").await?;
    let api = reader.api();
    let current = api
        .get_subscription_v2(reader.auth(), &row.store_key)
        .await
        .map_err(|error| google_failure(error, "Google Play"))?;
    let expiry = current
        .line_items
        .as_ref()
        .and_then(|items| items.first())
        .and_then(|line| line.expiry_time.as_deref())
        .and_then(parse_rfc3339_ms)
        .or_else(|| row.expires_date.map(|date| date.timestamp_millis()))
        .unwrap_or_else(|| now.timestamp_millis());
    let expiry_time_ms = body.get("expiry_time_ms").and_then(js_number);
    let extend_by_days = body.get("extend_by_days").and_then(js_number);
    let seconds = match (expiry_time_ms, extend_by_days) {
        (Some(expiry_time_ms), _) => {
            if expiry_time_ms <= expiry as f64 {
                return Err(ActionError::Invalid(
                    "The new expiry time must be later than the subscription's current expiry."
                        .to_owned(),
                ));
            }
            (expiry_time_ms - expiry as f64) / 1000.0
        }
        (None, Some(days)) => {
            if days.fract() != 0.0 || !(1.0..=365.0).contains(&days) {
                return Err(ActionError::Invalid(
                    "extend_by_days must be a whole number from 1 to 365.".to_owned(),
                ));
            }
            days * 86_400.0
        }
        _ => {
            return Err(ActionError::Invalid(
                "expiry_time_ms or extend_by_days is required.".to_owned(),
            ));
        }
    };
    if seconds > 365.0 * 86_400.0 {
        return Err(ActionError::Invalid(
            "Google Play defers a subscription by at most 365 days.".to_owned(),
        ));
    }
    let etag = current.etag.clone().unwrap_or_default();
    if etag.is_empty() {
        return Err(ActionError::Rejected(
            "Google Play did not return the subscription's etag, so it cannot be deferred."
                .to_owned(),
        ));
    }
    api.defer_subscription(reader.auth(), &row.store_key, &etag, seconds)
        .await
        .map_err(|error| google_failure(error, "Google Play"))?;
    resync_play(state, client, &app, &row.store_key, None, None, now).await;
    Ok(())
}

/// `POST /v1/subscribers/{id}/subscriptions/{product}/extend`: move the next renewal later (App
/// Store only through this route; Google Play uses `defer`).
async fn extend_subscription(
    State(state): State<AppState>,
    Path((raw_id, product)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let response = extend_answer(&state, &headers, &raw_id, &product, &body, now).await;
    match response {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    }
}

async fn extend_answer(
    state: &AppState,
    headers: &HeaderMap,
    raw_id: &str,
    product: &str,
    body: &[u8],
    now: DateTime<Utc>,
) -> Result<Value, SdkError> {
    let body = sdk::parse_body(body);
    store_action(state, headers, raw_id, product, Action::Extend(body), now).await
}

async fn extend(
    client: &mut fr_db::Client,
    state: &AppState,
    customer_id: &str,
    product: &str,
    body: &Value,
    now: DateTime<Utc>,
) -> Result<(), ActionError> {
    let project_id = project_of(client, customer_id).await?;
    let row = fr_db::rest_v1::subscription_by_transaction(client, customer_id, product)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            ActionError::NotFound(format!(
                "The customer has no subscription with transaction {product}."
            ))
        })?;
    if row.store == "play_store" {
        return Err(ActionError::Unsupported(
            "Extending is only supported for App Store subscriptions. Use defer for Google Play subscriptions."
                .to_owned(),
        ));
    }
    if !matches!(row.store.as_str(), "app_store" | "mac_app_store") {
        return Err(ActionError::Unsupported(format!(
            "Extending a subscription is not supported for {} purchases. It works for App Store and Google Play subscriptions.",
            store_name(&row.store)
        )));
    }
    let extend_by_days = body.get("extend_by_days").and_then(js_number);
    let expiry_time_ms = body.get("expiry_time_ms").and_then(js_number);
    let mut days = extend_by_days;
    if days.is_none()
        && let (Some(expiry_time_ms), Some(expires)) = (expiry_time_ms, row.expires_date)
    {
        days = Some(((expiry_time_ms - expires.timestamp_millis() as f64) / 86_400_000.0).ceil());
    }
    let Some(days) = days.filter(|days| days.fract() == 0.0 && (1.0..=90.0).contains(days)) else {
        return Err(ActionError::Invalid(
            "extend_by_days must be a whole number from 1 to 90 for App Store subscriptions."
                .to_owned(),
        ));
    };
    let reason = body.get("extend_reason_code").and_then(js_number);
    let Some(reason) =
        reason.filter(|reason| reason.fract() == 0.0 && (0.0..=3.0).contains(reason))
    else {
        return Err(ActionError::Invalid(
            "extend_reason_code (0 to 3) is required for App Store subscriptions.".to_owned(),
        ));
    };
    let app = action_app(state, client, &project_id, &row).await?;
    let app = crate::store_secrets::with_store_secrets(state, app)
        .map_err(|error| ActionError::Unavailable(error.to_string()))?;
    let credentials = fr_stores::apple::apple_credentials(&app.credentials, app.bundle_id.as_deref())
        .map_err(|error| ActionError::Unavailable(error.to_string()))?
        .ok_or_else(|| {
            ActionError::Unavailable(
                "Extending App Store subscriptions needs the app's in-app purchase key. Add it in the app's settings."
                    .to_owned(),
            )
        })?;
    let Some(gateway) = state.apple_gateway() else {
        return Err(ActionError::Unavailable(
            "The App Store could not be reached: no App Store transport is configured.".to_owned(),
        ));
    };
    let environment = if row.is_sandbox {
        fr_stores::apple::AppleEnv::Sandbox
    } else {
        fr_stores::apple::AppleEnv::Production
    };
    let original = row
        .original_transaction_id
        .clone()
        .unwrap_or_else(|| row.store_key.clone());
    let request = fr_stores::apple::ExtendRenewalRequest {
        extend_by_days: days as i64,
        extend_reason_code: reason as i64,
        request_identifier: uuid_v4(),
    };
    let response = extend_renewal_date(
        gateway.as_ref(),
        &credentials,
        environment,
        &original,
        &request,
        now,
    )
    .await?
    .ok_or_else(|| {
        ActionError::NotFound(
            "The App Store has no subscription with this original transaction id.".to_owned(),
        )
    })?;
    if response.success == Some(false) {
        return Err(ActionError::Rejected(
            "The App Store did not extend the subscription (free offers, billing retry and expired subscriptions cannot be extended)."
                .to_owned(),
        ));
    }
    // `readAppleSubscription` is not ported: the next notification or receipt sync records the
    // new renewal date.
    Ok(())
}

/// `POST /v1/subscribers/{id}/transactions/{transaction}/refund`: refund one Google Play order (a
/// subscription period or a one-time purchase).
async fn refund_transaction(
    State(state): State<AppState>,
    Path((raw_id, transaction)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let response = store_action(&state, &headers, &raw_id, &transaction, Action::Refund, now).await;
    match response {
        Ok(body) => answer(now, StatusCode::OK, body),
        Err(error) => sdk_error(now, error),
    }
}

async fn refund(
    client: &mut fr_db::Client,
    state: &AppState,
    customer_id: &str,
    transaction: &str,
    now: DateTime<Utc>,
) -> Result<(), ActionError> {
    let project_id = project_of(client, customer_id).await?;
    let target = fr_db::rest_v1::transaction_target(client, customer_id, transaction)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            ActionError::NotFound(format!(
                "The customer has no subscription with transaction {transaction}."
            ))
        })?;
    let (store, app_row_id, store_key, order_id) = match &target {
        fr_db::rest_v1::TransactionTarget::Subscription(row) => (
            row.store.clone(),
            row.app_id.clone(),
            row.store_key.clone(),
            transaction.to_owned(),
        ),
        fr_db::rest_v1::TransactionTarget::Purchase(row) => (
            row.store.clone(),
            row.app_id.clone(),
            row.store_transaction_id.clone(),
            row.store_transaction_id.clone(),
        ),
    };
    if store == "galaxy" {
        let Some(row) = galaxy_subscription_row(client, &project_id, &store_key).await? else {
            return Err(ActionError::NotFound(format!(
                "The customer has no subscription with transaction {transaction}."
            )));
        };
        return galaxy_action(
            client,
            state,
            &project_id,
            &row,
            fr_stores::galaxy::GalaxyAction::Refund,
            Some(order_id),
            now,
        )
        .await;
    }
    if store != "play_store" {
        return Err(ActionError::Unsupported(format!(
            "Refunding a transaction is not supported for {} purchases. It works for Google Play and Galaxy Store subscriptions; App Store refunds go through Apple.",
            store_name(&store)
        )));
    }
    let app = match fr_db::rest_v1::action_app(client, &project_id, app_row_id.as_deref(), &store)
        .await
        .map_err(internal)?
    {
        Some(app) => app,
        None => {
            return Err(ActionError::Invalid(format!(
                "The {} app this purchase belongs to no longer exists.",
                store_name(&store)
            )));
        }
    };
    let app = crate::store_secrets::with_store_secrets(state, app)
        .map_err(|error| ActionError::Unavailable(error.to_string()))?;
    let reader = play_reader(state, &app, "Google Play").await?;
    reader
        .api()
        .refund_order(reader.auth(), &order_id, true)
        .await
        .map_err(|error| google_failure(error, "Google Play"))?;
    match target {
        fr_db::rest_v1::TransactionTarget::Subscription(_) => {
            resync_play(
                state,
                client,
                &app,
                &store_key,
                Some(now),
                Some(&order_id),
                now,
            )
            .await;
        }
        fr_db::rest_v1::TransactionTarget::Purchase(_) => {
            let notification = fr_stores::google::VoidedPurchaseNotification {
                purchase_token: Some(store_key),
                order_id: Some(order_id),
                product_type: Some(2),
                refund_type: Some(1),
            };
            let voided = crate::google_notifications::apply_voided(
                state,
                client,
                &app,
                &notification,
                now,
                now,
            )
            .await;
            if let Err(error) = voided {
                eprintln!("Recording a one-time refund failed: {error:?}");
            }
        }
    }
    Ok(())
}

/// `galaxyAction`: one subscription action through Samsung, then the chain read back.
pub(crate) async fn galaxy_action(
    client: &mut fr_db::Client,
    state: &AppState,
    project_id: &str,
    row: &fr_db::models::SubscriptionRow,
    action: fr_stores::galaxy::GalaxyAction,
    refund_order_id: Option<String>,
    now: DateTime<Utc>,
) -> Result<(), ActionError> {
    let app = action_app(state, client, project_id, row).await?;
    let app = crate::store_secrets::with_store_secrets(state, app)
        .map_err(|error| ActionError::Unavailable(error.to_string()))?;
    let credentials = fr_stores::galaxy::credentials_of(&app.credentials, app.bundle_id.as_deref())
        .map_err(galaxy_failure)?;
    let Some(galaxy) = crate::state::galaxy_client::client(state) else {
        return Err(ActionError::Unavailable(
            "Samsung could not be reached: no Galaxy Store transport is configured.".to_owned(),
        ));
    };
    galaxy
        .subscription_action(&credentials, &row.store_key, action, now)
        .await
        .map_err(galaxy_failure)?;
    // The action already happened, so a failed read only logs (the next notification or customer
    // read records the new state).
    if let Err(error) = resync_galaxy(
        client,
        &app,
        &galaxy,
        &credentials,
        &row.store_key,
        refund_order_id.as_deref(),
        now,
    )
    .await
    {
        eprintln!(
            "Reading {} back from Samsung after a store action failed: {error}",
            row.store_key
        );
    }
    Ok(())
}

/// `storeFailure` for Samsung: a rejected request is `rejected`, credentials and transport problems
/// are `unavailable` (retry).
fn galaxy_failure(error: fr_stores::galaxy::GalaxyApiError) -> ActionError {
    use fr_stores::galaxy::GalaxyErrorKind;
    match error.kind {
        GalaxyErrorKind::Invalid | GalaxyErrorKind::NotFound => {
            ActionError::Rejected(format!("Samsung rejected the request: {}", error.message))
        }
        GalaxyErrorKind::Credentials => {
            ActionError::Unavailable(format!("Galaxy credentials problem: {}", error.message))
        }
        GalaxyErrorKind::Transient => {
            ActionError::Unavailable(format!("Samsung could not be reached: {}", error.message))
        }
    }
}

/// `syncGalaxyPurchase` after a store action: the receipt and, for a subscription, its state are
/// read again and applied; a refund marks the period of `refund_order_id`.
async fn resync_galaxy(
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    galaxy: &fr_stores::galaxy::GalaxyApi<crate::state::galaxy_client::GatewayTransport>,
    credentials: &fr_stores::galaxy::GalaxyCredentials,
    purchase_id: &str,
    refund_order_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), String> {
    let receipt = galaxy
        .receipt(purchase_id)
        .await
        .map_err(|error| error.message)?;
    let catalog = crate::receipts::Catalog::load(client, &app.id)
        .await
        .map_err(|error| error.to_string())?;
    // The subscription read happens before the mapping: the mapping context borrows the catalog,
    // which is not `Send`, so it must not live across an await.
    let subscription = if fr_stores::galaxy::is_subscription_receipt(&receipt, &catalog) {
        Some(
            galaxy
                .subscription(credentials, purchase_id, now)
                .await
                .map_err(|error| error.message)?,
        )
    } else {
        None
    };
    // The mapping borrows the catalog through a trait object, which is not `Send`: it is built and
    // dropped between two awaits.
    let mut purchase = {
        let ctx = fr_stores::galaxy::MapContext {
            catalog: &catalog,
            now,
            purchase_id: purchase_id.to_owned(),
            posted: None,
        };
        match &subscription {
            Some(subscription) => fr_stores::galaxy::VerifiedPurchase::Subscription(
                fr_stores::galaxy::map_subscription(Some(&receipt), subscription, &ctx)
                    .map_err(|error| error.message)?,
            ),
            None => fr_stores::galaxy::VerifiedPurchase::NonSubscription(
                fr_stores::galaxy::map_item(&receipt, &ctx),
            ),
        }
    };
    if let Some(refund_order_id) = refund_order_id {
        match &mut purchase {
            fr_stores::galaxy::VerifiedPurchase::Subscription(subscription) => {
                if subscription.store_transaction_id == refund_order_id {
                    subscription.refunded_at = Some(now);
                    if let Some(expires) = subscription.expires_date {
                        subscription.expires_date = Some(expires.min(now));
                    }
                    subscription.grace_period_expires_date = None;
                }
            }
            fr_stores::galaxy::VerifiedPurchase::NonSubscription(one_time) => {
                one_time.refunded_at = Some(now);
            }
        }
    }
    let track_new_purchases =
        app.credentials.get("track_new_purchases") == Some(&Value::Bool(true));
    crate::receipts::apply_from_store(
        client,
        &app.project_id,
        &app.id,
        &purchase,
        now,
        track_new_purchases,
        None,
        None,
    )
    .await
    .map_err(|error| error.to_string())?;
    Ok(())
}

/// The Galaxy subscription row a refund names, by store key.
async fn galaxy_subscription_row(
    client: &fr_db::Client,
    project_id: &str,
    store_key: &str,
) -> Result<Option<fr_db::models::SubscriptionRow>, ActionError> {
    fr_db::purchases::subscription_by_store_key(client, project_id, "galaxy", store_key)
        .await
        .map_err(internal)
}

/// The project the customer belongs to, for the lookups that need it.
async fn project_of(client: &fr_db::Client, customer_id: &str) -> Result<String, ActionError> {
    let customer = fr_db::models::customer_by_id(client, customer_id)
        .await
        .map_err(internal)?
        .ok_or_else(|| ActionError::NotFound("Subscriber not found.".to_owned()))?;
    Ok(customer.project_id)
}

/// `appOf`: the app that sold the purchase (the row's own app, else the project's app of that
/// store), with its sealed keys opened.
pub(crate) async fn action_app(
    _state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    row: &fr_db::models::SubscriptionRow,
) -> Result<fr_db::notifications::NotificationAppRow, ActionError> {
    let app = fr_db::rest_v1::action_app(client, project_id, row.app_id.as_deref(), &row.store)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            ActionError::Invalid(format!(
                "The {} app this purchase belongs to no longer exists.",
                store_name(&row.store)
            ))
        })?;
    Ok(app)
}

/// The Play reader for one app, or the message the action answers when the deployment cannot reach
/// Google.
pub(crate) async fn play_reader(
    state: &AppState,
    app: &fr_db::notifications::NotificationAppRow,
    store: &str,
) -> Result<crate::google_client::PlayReader, ActionError> {
    crate::google_client::PlayReader::for_app(state, app)
        .await
        .map_err(|error| google_failure(error, store))
}

/// `storeFailure` for Google: a rejected purchase is `rejected`, a credentials or transient problem
/// `unavailable`.
pub(crate) fn google_failure(
    error: fr_stores::google::api::GoogleApiError,
    store: &str,
) -> ActionError {
    use fr_stores::google::api::GoogleErrorKind;
    match error.kind {
        GoogleErrorKind::InvalidToken => {
            ActionError::Rejected(format!("{store} rejected the request: {}", error.message))
        }
        GoogleErrorKind::Credentials => {
            ActionError::Unavailable(format!("{store} credentials problem: {}", error.message))
        }
        _ => ActionError::Unavailable(format!("{store} could not be reached: {}", error.message)),
    }
}

/// `resyncGoogle`: read the chain back after the action already happened; a failed read is logged
/// and never fails the action.
pub(crate) async fn resync_play(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    token: &str,
    refund_at: Option<DateTime<Utc>>,
    voided_order_id: Option<&str>,
    now: DateTime<Utc>,
) {
    let result = crate::google_notifications::sync_subscription(
        state,
        client,
        app,
        token,
        refund_at,
        voided_order_id.map(str::to_owned),
        None,
        now,
    )
    .await;
    if let Err(error) = result {
        eprintln!("Reading {token} back from Google Play after a store action failed: {error:?}");
    }
}

/// `num()`: an absent or empty value is `None`, else the JavaScript number.
pub(crate) fn js_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) if text.trim().is_empty() => None,
        Value::String(text) => {
            let number = text.trim().parse::<f64>().ok()?;
            number.is_finite().then_some(number)
        }
        Value::Bool(true) => Some(1.0),
        Value::Bool(false) => Some(0.0),
        _ => None,
    }
}

pub(crate) fn parse_rfc3339_ms(text: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|date| date.timestamp_millis())
}

pub(crate) fn internal(error: fr_db::models::QueryError) -> ActionError {
    ActionError::Unavailable(format!("The database could not be read: {error}"))
}

pub(crate) fn uuid_v4() -> String {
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

/// `PUT /inApps/v1/subscriptions/extend/{original_transaction_id}` ("Extend a Subscription Renewal
/// Date") over the deployment's [`AppleGateway`] seam.
///
/// The call is shaped here rather than through `fr_stores::apple::AppStoreServerApi`: that client
/// keeps its JWT cache behind a `RefCell` on wasm32, which makes its future `!Send` and therefore
/// unusable from a route handler. The request is byte-for-byte the one its `call` builds.
pub(crate) async fn extend_renewal_date(
    gateway: &dyn AppleGateway,
    credentials: &fr_stores::apple::AppleCredentials,
    environment: fr_stores::apple::AppleEnv,
    original_transaction_id: &str,
    request: &fr_stores::apple::ExtendRenewalRequest,
    now: DateTime<Utc>,
) -> Result<Option<fr_stores::apple::ExtendRenewalResponse>, ActionError> {
    let token = fr_stores::apple::app_store_jwt(credentials, now, &fr_stores::apple::P256Signer)
        .map_err(|error| {
            ActionError::Rejected(format!("The App Store rejected the request: {error}"))
        })?;
    let body = serde_json::to_string(request).map_err(|error| {
        ActionError::Unavailable(format!("The request could not be encoded: {error}"))
    })?;
    let response = gateway
        .send(fr_stores::apple::AppleRequest {
            method: fr_stores::apple::AppleMethod::Put,
            url: fr_stores::apple::extend_renewal_url(environment, original_transaction_id),
            bearer_token: token,
            body: Some(body),
        })
        .await
        .map_err(|reason| {
            ActionError::Unavailable(format!(
                "The App Store could not be reached ({reason}). Try again later."
            ))
        })?;
    match response.status {
        404 => Ok(None),
        401 => Err(ActionError::Rejected(
            "The App Store rejected the in-app purchase key (key_id, issuer_id or private_key is wrong)."
                .to_owned(),
        )),
        status if (200..300).contains(&status) => {
            let parsed = if response.body.trim().is_empty() {
                fr_stores::apple::ExtendRenewalResponse::default()
            } else {
                serde_json::from_str(&response.body).map_err(|_| {
                    ActionError::Unavailable(
                        "The App Store answered with a body this server cannot read.".to_owned(),
                    )
                })?
            };
            Ok(Some(parsed))
        }
        status if status >= 500 => Err(ActionError::Unavailable(format!(
            "The App Store answered {status}. Try again later."
        ))),
        status => {
            let message = serde_json::from_str::<Value>(&response.body)
                .ok()
                .and_then(|body| {
                    body.get("errorMessage")
                        .or_else(|| body.get("error_message"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| format!("The App Store answered {status}."));
            let code = serde_json::from_str::<Value>(&response.body)
                .ok()
                .and_then(|body| body.get("errorCode").and_then(Value::as_i64))
                .map(|code| format!(" ({code})"))
                .unwrap_or_default();
            Err(ActionError::Rejected(format!(
                "The App Store rejected the request: {message}{code}"
            )))
        }
    }
}
