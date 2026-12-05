//! The dashboard's customer, subscription and purchase actions on API v2: promotional grants,
//! offering overrides, attributes, aliases, transfers, deletion, Customer Center and win-back
//! eligibility, in-app currency adjustments, store actions (cancel, extend, refund, restore by order
//! id), the subscription and purchase reads they answer with, Test Store purchases and the project
//! event log.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/customers.ts` (the customer actions, the subscription and purchase
//!   reads and `POST …/test_purchases` is `extensions.ts`);
//! - `apps/server/src/routes/v2/customer-extras.ts` (transfer, Customer Center, the authenticated
//!   management URL);
//! - `apps/server/src/routes/v2/store-ops.ts` and `services/store-ops.ts` (restore by order id);
//! - `apps/server/src/routes/v2/virtual-currencies.ts` (the two customer adjustments);
//! - `apps/server/src/services/store-actions.ts` (cancel, extend and refund, through the store
//!   clients' `fr-stores` request builders);
//! - `apps/server/src/stores/test-store.ts` (`testStoreScenario`);
//! - `apps/server/src/routes/v2/extensions.ts` (`GET …/events`).
//!
//! Wire rules kept exactly: the v2 error body and its kinds, zod's validation messages, the list
//! envelope (the request path, `starting_after` last), `ms()` timestamps, `201` on a grant and on a
//! test purchase, `{}` on an offering override, the `deleted_at` on a delete.
//!
//! Store actions go through the deployment seams: Google Play through [`crate::PlayGateway`] and the
//! app's service account, the App Store through [`crate::AppleGateway`] and the app's in-app
//! purchase key. Tests inject fakes.
//!
//! Known gaps versus the TypeScript (recorded in the block report): the Galaxy Store client (the
//! action answers 422 `store_error`, like the v1 routes), the Paddle customer portal link (a Paddle
//! subscription's management URL is `null`), the EXPIRATION events `applyPurchases` would derive
//! when a Test Store scenario ends, `recordDueExpirations`, and
//! webhook deliveries for the TRANSFER and VIRTUAL_CURRENCY_TRANSACTION rows this block writes.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use chrono::{DateTime, Utc};
use fr_core::events::{EventType, webhook_store};
use fr_core::tax::{TaxedRow, tax_share};
use fr_core::types::{OwnershipType, PeriodType, Price, Store};
use fr_db::models::{CustomerRow, NonSubscriptionRow, SubscriptionRow};
use fr_stores::apple::{
    AppleEnv, AppleJwsOptions, AppleMethod, AppleRequest, AppleTransaction, ExtendRenewalRequest,
    MapOptions, P256Signer, Reported, app_store_jwt, apple_credentials, lookup_order_url,
};
use fr_stores::google::map::{
    Catalog as _, CatalogMap, MapContext, base_order_id, map_product, map_subscription,
};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::sdk::rest_v1::{
    ActionError, action_app, extend_renewal_date, google_failure, internal, js_number, play_reader,
    resync_play, store_name, uuid_v4,
};
use crate::v2::{
    self, V2Error, authorize, authorize_scopes, database, first, list_of, page_limit, paginate,
};

/// The routes this module owns; `crate::customers::routes()` merges them.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}",
            delete(delete_customer),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/aliases",
            get(customer_aliases),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/attributes",
            get(customer_attributes).post(set_customer_attributes),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/active_entitlements",
            get(customer_active_entitlements),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/customer_center",
            get(customer_center),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/win_back_offers",
            get(win_back_offers),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/actions/grant_entitlement",
            post(grant_entitlement),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/actions/revoke_granted_entitlement",
            post(revoke_granted_entitlement),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/actions/assign_offering",
            post(assign_offering),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/actions/transfer",
            post(transfer_customer),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/actions/restore_purchase_by_order_id",
            post(restore_purchase),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/virtual_currencies/transactions",
            post(virtual_currency_transactions),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/virtual_currencies/update_balance",
            post(virtual_currency_update_balance),
        )
        .route(
            "/v2/projects/{project_id}/subscriptions/{subscription_id}",
            get(subscription_detail),
        )
        .route(
            "/v2/projects/{project_id}/subscriptions/{subscription_id}/entitlements",
            get(subscription_entitlements),
        )
        .route(
            "/v2/projects/{project_id}/subscriptions/{subscription_id}/transactions",
            get(subscription_transactions),
        )
        .route(
            "/v2/projects/{project_id}/subscriptions/{subscription_id}/actions/cancel",
            post(subscription_cancel),
        )
        .route(
            "/v2/projects/{project_id}/subscriptions/{subscription_id}/actions/extend",
            post(subscription_extend),
        )
        .route(
            "/v2/projects/{project_id}/subscriptions/{subscription_id}/actions/refund",
            post(subscription_refund),
        )
        .route(
            "/v2/projects/{project_id}/subscriptions/{subscription_id}/authenticated_management_url",
            get(authenticated_management_url),
        )
        .route(
            "/v2/projects/{project_id}/subscriptions/{subscription_id}/transactions/{transaction_id}/actions/refund",
            post(subscription_transaction_refund),
        )
        .route(
            "/v2/projects/{project_id}/purchases/{purchase_id}",
            get(purchase_detail),
        )
        .route(
            "/v2/projects/{project_id}/purchases/{purchase_id}/entitlements",
            get(purchase_entitlements),
        )
        .route(
            "/v2/projects/{project_id}/purchases/{purchase_id}/actions/refund",
            post(purchase_refund),
        )
        .route(
            "/v2/projects/{project_id}/test_purchases",
            post(test_purchases),
        )
        .route("/v2/projects/{project_id}/events", get(project_events))
}

/// Answer or error, the two shapes every handler here has.
fn answer(result: Result<Value, V2Error>, status: StatusCode) -> Response {
    match result {
        Ok(body) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

// ---- Request parsing ---------------------------------------------------------------------------

/// `z.object`'s type check; a `null` or missing body is `{}` (`body(c, …)` reads it the same way).
fn body_object(body: &[u8]) -> Result<Map<String, Value>, V2Error> {
    match crate::v2::read_json(body)? {
        Value::Object(object) => Ok(object),
        other => Err(crate::web::type_error(&other, "object", "")),
    }
}

/// `.strict()`: the first unknown key is the issue, with zod's wording.
fn strict(object: &Map<String, Value>, allowed: &[&str]) -> Result<(), V2Error> {
    let unknown: Vec<&str> = object
        .keys()
        .filter(|key| !allowed.contains(&key.as_str()))
        .map(String::as_str)
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let listed = unknown
        .iter()
        .map(|key| format!("'{key}'"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(crate::v2::zod_issue(
        "",
        format!("Unrecognized key(s) in object: {listed}"),
    ))
}

fn non_empty(text: String, path: &str, max: usize) -> Result<String, V2Error> {
    if text.is_empty() {
        return Err(crate::v2::zod_issue(
            path,
            "String must contain at least 1 character(s)",
        ));
    }
    if crate::v2::utf16_len(&text) > max {
        return Err(crate::v2::zod_issue(
            path,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(text)
}

/// `z.string().min(1).max(n)`.
fn required_bounded(object: &Map<String, Value>, key: &str, max: usize) -> Result<String, V2Error> {
    let value = crate::web::required_string(object, key, "")?;
    non_empty(value, key, max).map_err(|error| with_path(error, key))
}

fn with_path(error: V2Error, path: &str) -> V2Error {
    // `required_bounded` validates under the bare key; zod's issue path is the key itself.
    if error.kind == "parameter_error" && error.param.as_deref() == Some(path) {
        return error;
    }
    let message = match error.message.strip_prefix(&format!("{path}: ")) {
        Some(message) => message.to_owned(),
        None => error.message,
    };
    crate::v2::zod_issue(path, message)
}

/// `z.number().int()`.
fn required_int(object: &Map<String, Value>, key: &str) -> Result<i64, V2Error> {
    match object.get(key) {
        None => Err(crate::v2::zod_issue(key, "Required")),
        Some(Value::Number(number)) => match number.as_i64() {
            Some(value) => Ok(value),
            None => match number.as_f64() {
                Some(value) if value.fract() == 0.0 => Ok(value as i64),
                _ => Err(crate::v2::zod_issue(
                    key,
                    "Expected integer, received float".to_owned(),
                )),
            },
        },
        Some(other) => Err(crate::web::type_error(other, "number", key)),
    }
}

/// `z.array(z.string().min(1).max(n))` with a minimum length.
fn bounded_string_array(
    value: &Value,
    path: &str,
    min: Option<usize>,
    max_item: usize,
) -> Result<Vec<String>, V2Error> {
    let Some(items) = value.as_array() else {
        return Err(crate::web::type_error(value, "array", path));
    };
    if let Some(min) = min
        && items.len() < min
    {
        return Err(crate::v2::zod_issue(
            path,
            format!("Array must contain at least {min} element(s)"),
        ));
    }
    let mut out = Vec::with_capacity(items.len());
    for (at, item) in items.iter().enumerate() {
        let Value::String(text) = item else {
            return Err(crate::web::type_error(
                item,
                "string",
                &format!("{path}.{at}"),
            ));
        };
        out.push(non_empty(text.clone(), &format!("{path}.{at}"), max_item)?);
    }
    Ok(out)
}

// ---- Shared lookups ----------------------------------------------------------------------------

async fn find_customer(
    client: &fr_db::Client,
    project_id: &str,
    customer_id: &str,
) -> Result<fr_db::customers::CustomerFullRow, V2Error> {
    fr_db::customers::find_customer(client, project_id, customer_id)
        .await?
        .ok_or_else(|| v2::not_found("Customer"))
}

/// The customer row `applyPurchases` takes for a promotional chain.
async fn promotional_owner(
    client: &fr_db::Client,
    customer_id: &str,
) -> Result<CustomerRow, V2Error> {
    fr_db::models::customer_by_id(client, customer_id)
        .await?
        .ok_or_else(|| v2::not_found("Customer"))
}

/// A failure inside the purchase pipeline: the TypeScript's `applyPurchases` throw is a 500.
fn promotional_error(error: crate::error::SdkError) -> V2Error {
    V2Error::internal(format!("{error:?}"))
}

async fn detail(
    client: &fr_db::Client,
    project_id: &str,
    customer: &fr_db::customers::CustomerFullRow,
    now: DateTime<Utc>,
) -> Result<Value, V2Error> {
    crate::customers::customer_detail_value(client, project_id, customer, now).await
}

/// `findSub`: the row plus its customer, by internal subscription id.
async fn find_subscription(
    client: &fr_db::Client,
    project_id: &str,
    subscription_id: &str,
) -> Result<(SubscriptionRow, fr_db::customers::CustomerFullRow), V2Error> {
    let owner = fr_db::customer_actions::subscription_owner(client, project_id, subscription_id)
        .await?
        .ok_or_else(|| v2::not_found("Subscription"))?;
    let customer = fr_db::customers::customer_by_id(client, project_id, &owner)
        .await?
        .ok_or_else(|| v2::not_found("Subscription"))?;
    let row = fr_db::customers::subscriptions_for_customer(client, project_id, &customer.id, None)
        .await?
        .into_iter()
        .find(|row| row.id == subscription_id)
        .ok_or_else(|| v2::not_found("Subscription"))?;
    Ok((row, customer))
}

/// `findPurchase`: the row plus its customer, by internal purchase id.
async fn find_purchase(
    client: &fr_db::Client,
    project_id: &str,
    purchase_id: &str,
) -> Result<(NonSubscriptionRow, fr_db::customers::CustomerFullRow), V2Error> {
    let owner = fr_db::customer_actions::purchase_owner(client, project_id, purchase_id)
        .await?
        .ok_or_else(|| v2::not_found("Purchase"))?;
    let customer = fr_db::customers::customer_by_id(client, project_id, &owner)
        .await?
        .ok_or_else(|| v2::not_found("Purchase"))?;
    let row =
        fr_db::customers::non_subscriptions_for_customer(client, project_id, &customer.id, None)
            .await?
            .into_iter()
            .find(|row| row.id == purchase_id)
            .ok_or_else(|| v2::not_found("Purchase"))?;
    Ok((row, customer))
}

// ---- Store actions -----------------------------------------------------------------------------

/// `v2ActionError`: the store action failure in API v2's vocabulary.
fn v2_action_error(error: ActionError) -> V2Error {
    match error {
        ActionError::NotFound(message) => {
            V2Error::new(StatusCode::NOT_FOUND, "resource_missing", message)
        }
        ActionError::Unsupported(message) => V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            message,
        ),
        ActionError::Invalid(message) => {
            V2Error::new(StatusCode::BAD_REQUEST, "parameter_error", message)
        }
        ActionError::Rejected(message) => {
            V2Error::new(StatusCode::UNPROCESSABLE_ENTITY, "store_error", message)
        }
        ActionError::Unavailable(message) => V2Error {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            kind: "store_error",
            message,
            param: None,
            retryable: true,
        },
    }
}

fn v2_store_error(error: ActionError) -> V2Error {
    v2_action_error(error)
}

/// `appOf` + `withStoreSecrets` for a subscription row.
async fn store_app(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    row: &SubscriptionRow,
) -> Result<fr_db::notifications::NotificationAppRow, ActionError> {
    let app = action_app(state, client, project_id, row).await?;
    crate::store_secrets::with_store_secrets(state, app)
        .map_err(|error| ActionError::Unavailable(error.to_string()))
}

/// `cancelSubscription`: stop renewal; access continues to the end of the paid period.
async fn cancel_subscription(
    state: &AppState,
    client: &mut fr_db::Client,
    project_id: &str,
    row: &SubscriptionRow,
    now: DateTime<Utc>,
) -> Result<(), ActionError> {
    if row.store == "galaxy" {
        return crate::sdk::rest_v1::galaxy_action(
            client,
            state,
            project_id,
            row,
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
    let app = store_app(state, client, project_id, row).await?;
    let reader = play_reader(state, &app, "Google Play").await?;
    reader
        .api()
        .cancel_subscription(reader.auth(), &row.store_key)
        .await
        .map_err(|error| google_failure(error, "Google Play"))?;
    resync_play(state, client, &app, &row.store_key, None, None, now).await;
    Ok(())
}

/// `revokeSubscription`: refund the latest order and revoke access now.
async fn revoke_subscription(
    state: &AppState,
    client: &mut fr_db::Client,
    project_id: &str,
    row: &SubscriptionRow,
    now: DateTime<Utc>,
) -> Result<(), ActionError> {
    if row.store == "galaxy" {
        return crate::sdk::rest_v1::galaxy_action(
            client,
            state,
            project_id,
            row,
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
    let app = store_app(state, client, project_id, row).await?;
    let reader = play_reader(state, &app, "Google Play").await?;
    reader
        .api()
        .revoke_subscription(reader.auth(), &row.store_key)
        .await
        .map_err(|error| google_failure(error, "Google Play"))?;
    resync_play(state, client, &app, &row.store_key, Some(now), None, now).await;
    Ok(())
}

/// `extendSubscription`: Google Play defers, the App Store extends the renewal date.
async fn extend_subscription(
    state: &AppState,
    client: &mut fr_db::Client,
    project_id: &str,
    row: &SubscriptionRow,
    body: &Map<String, Value>,
    now: DateTime<Utc>,
) -> Result<(), ActionError> {
    let extend_by_days = body.get("extend_by_days").and_then(js_number);
    let expiry_time_ms = body.get("extend_until_ms").and_then(js_number);
    if row.store == "play_store" {
        let app = store_app(state, client, project_id, row).await?;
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
            .and_then(crate::sdk::rest_v1::parse_rfc3339_ms)
            .or_else(|| row.expires_date.map(|date| date.timestamp_millis()))
            .unwrap_or_else(|| now.timestamp_millis());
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
        return Ok(());
    }
    if row.store == "app_store" || row.store == "mac_app_store" {
        let mut days = extend_by_days;
        if days.is_none()
            && let (Some(expiry_time_ms), Some(expires)) = (expiry_time_ms, row.expires_date)
        {
            days =
                Some(((expiry_time_ms - expires.timestamp_millis() as f64) / 86_400_000.0).ceil());
        }
        let Some(days) = days.filter(|days| days.fract() == 0.0 && (1.0..=90.0).contains(days))
        else {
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
        let app = store_app(state, client, project_id, row).await?;
        let credentials = apple_credentials(&app.credentials, app.bundle_id.as_deref())
            .map_err(|error| ActionError::Unavailable(error.to_string()))?
            .ok_or_else(|| {
                ActionError::Unavailable(
                    "Extending App Store subscriptions needs the app's in-app purchase key. Add it in the app's settings."
                        .to_owned(),
                )
            })?;
        let Some(gateway) = state.apple_gateway() else {
            return Err(ActionError::Unavailable(
                "The App Store could not be reached: no App Store transport is configured."
                    .to_owned(),
            ));
        };
        let environment = if row.is_sandbox {
            AppleEnv::Sandbox
        } else {
            AppleEnv::Production
        };
        let original = row
            .original_transaction_id
            .clone()
            .unwrap_or_else(|| row.store_key.clone());
        let request = ExtendRenewalRequest {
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
        return Ok(());
    }
    Err(ActionError::Unsupported(format!(
        "Extending a subscription is not supported for {} purchases. It works for App Store and Google Play subscriptions.",
        store_name(&row.store)
    )))
}

/// `refundOrder`: refund one Google Play order (a subscription period) and revoke what it granted.
async fn refund_subscription_order(
    state: &AppState,
    client: &mut fr_db::Client,
    project_id: &str,
    row: &SubscriptionRow,
    order_id: &str,
    now: DateTime<Utc>,
) -> Result<(), ActionError> {
    if row.store == "galaxy" {
        return crate::sdk::rest_v1::galaxy_action(
            client,
            state,
            project_id,
            row,
            fr_stores::galaxy::GalaxyAction::Refund,
            Some(order_id.to_owned()),
            now,
        )
        .await;
    }
    if row.store != "play_store" {
        return Err(ActionError::Unsupported(format!(
            "Refunding a transaction is not supported for {} purchases. It works for Google Play and Galaxy Store subscriptions; App Store refunds go through Apple.",
            store_name(&row.store)
        )));
    }
    let app = store_app(state, client, project_id, row).await?;
    let reader = play_reader(state, &app, "Google Play").await?;
    reader
        .api()
        .refund_order(reader.auth(), order_id, true)
        .await
        .map_err(|error| google_failure(error, "Google Play"))?;
    resync_play(
        state,
        client,
        &app,
        &row.store_key,
        Some(now),
        Some(order_id),
        now,
    )
    .await;
    Ok(())
}

/// `refundOrder` for a one-time purchase.
async fn refund_purchase_order(
    state: &AppState,
    client: &mut fr_db::Client,
    project_id: &str,
    row: &NonSubscriptionRow,
) -> Result<(), ActionError> {
    if row.store != "play_store" {
        return Err(ActionError::Unsupported(format!(
            "Refunding a transaction is not supported for {} purchases. It works for Google Play and Galaxy Store subscriptions; App Store refunds go through Apple.",
            store_name(&row.store)
        )));
    }
    let app = fr_db::rest_v1::action_app(client, project_id, row.app_id.as_deref(), &row.store)
        .await
        .map_err(internal)?
        .ok_or_else(|| {
            ActionError::Invalid(format!(
                "The {} app this purchase belongs to no longer exists.",
                store_name(&row.store)
            ))
        })?;
    let app = crate::store_secrets::with_store_secrets(state, app)
        .map_err(|error| ActionError::Unavailable(error.to_string()))?;
    let reader = play_reader(state, &app, "Google Play").await?;
    reader
        .api()
        .refund_order(reader.auth(), &row.store_transaction_id, true)
        .await
        .map_err(|error| google_failure(error, "Google Play"))?;
    let now = v2::request_now(state);
    let notification = fr_stores::google::VoidedPurchaseNotification {
        purchase_token: Some(row.store_transaction_id.clone()),
        order_id: Some(row.store_transaction_id.clone()),
        product_type: Some(2),
        refund_type: Some(1),
    };
    let voided =
        crate::google_notifications::apply_voided(state, client, &app, &notification, now, now)
            .await;
    if let Err(error) = voided {
        eprintln!("Recording a one-time refund failed: {error:?}");
    }
    Ok(())
}

// ---- Customers --------------------------------------------------------------------------------

async fn customer_aliases(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:customers:read",
        )
        .await?;
        let customer = find_customer(&client, &project_id, &customer_id).await?;
        let rows = fr_db::customer_actions::customer_aliases(&client, &customer.id).await?;
        drop(client);
        paginate(
            &uri,
            &query,
            &rows,
            |row| row.app_user_id.clone(),
            |row| row.created_at.timestamp_millis(),
            |row| {
                json!({
                    "object": "customer.alias",
                    "id": row.app_user_id,
                    "created_at": row.created_at.timestamp_millis(),
                })
            },
        )
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn customer_attributes(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:customers:read",
        )
        .await?;
        let customer = find_customer(&client, &project_id, &customer_id).await?;
        let items = crate::customers::attribute_items(&client, &customer.id).await?;
        drop(client);
        paginate(
            &uri,
            &query,
            &items,
            |item| {
                item.get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            },
            |_| 0,
            |item| item.clone(),
        )
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn set_customer_attributes(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
    body: Bytes,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:customers:read_write",
        )
        .await?;
        let customer = find_customer(&client, &project_id, &customer_id).await?;
        let object = body_object(&body)?;
        let Some(attributes) = object.get("attributes") else {
            return Err(crate::v2::zod_issue("attributes", "Required"));
        };
        let Some(list) = attributes.as_array() else {
            return Err(crate::web::type_error(attributes, "array", "attributes"));
        };
        if list.is_empty() {
            return Err(crate::v2::zod_issue(
                "attributes",
                "Array must contain at least 1 element(s)",
            ));
        }
        if list.len() > 500 {
            return Err(crate::v2::zod_issue(
                "attributes",
                "Array must contain at most 500 element(s)",
            ));
        }
        let now = v2::request_now(&state);
        let mut values = Vec::with_capacity(list.len());
        for (at, item) in list.iter().enumerate() {
            let path = format!("attributes.{at}");
            let Value::Object(entry) = item else {
                return Err(crate::web::type_error(item, "object", &path));
            };
            let name = crate::web::required_string(entry, "name", &path)?;
            let name = non_empty(name, &format!("{path}.name"), 500)?;
            let value = match entry.get("value") {
                None => return Err(crate::v2::zod_issue(&format!("{path}.value"), "Required")),
                Some(Value::Null) => None,
                Some(Value::String(text)) => Some(if text.is_empty() {
                    String::new()
                } else {
                    text.clone()
                }),
                Some(other) => {
                    return Err(crate::web::type_error(
                        other,
                        "string",
                        &format!("{path}.value"),
                    ));
                }
            };
            values.push(fr_db::purchases::AttributeValues {
                key: name,
                value: value.filter(|value| !value.is_empty()),
                updated_at_ms: now.timestamp_millis(),
            });
        }
        fr_db::purchases::upsert_attributes(&client, &customer.id, &values).await?;
        fr_db::customers::sync_attribution_after_write(
            &client,
            &customer.id,
            values.iter().map(|value| value.key.as_str()),
            now,
        )
        .await?;
        let items = crate::customers::attribute_items(&client, &customer.id).await?;
        drop(client);
        Ok(list_of(&uri, &query, items, None))
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn customer_active_entitlements(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:customers:read",
        )
        .await?;
        let customer = find_customer(&client, &project_id, &customer_id).await?;
        let now = v2::request_now(&state);
        let items =
            crate::customers::active_entitlements(&client, &project_id, &customer, now).await?;
        drop(client);
        paginate(
            &uri,
            &query,
            &items,
            |item| {
                item.get("entitlement_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            },
            |_| 0,
            |item| item.clone(),
        )
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn delete_customer(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:customers:read_write",
        )
        .await?;
        let customer = find_customer(&client, &project_id, &customer_id).await?;
        let now = v2::request_now(&state);
        fr_db::rest_v1::delete_customer(&client, &customer.project_id, &customer.id).await?;
        drop(client);
        Ok(json!({
            "object": "customer",
            "id": customer_id,
            "deleted_at": now.timestamp_millis(),
        }))
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn grant_entitlement(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let result = async {
        let mut client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:customers:read_write",
        )
        .await?;
        let customer = find_customer(&client, &project_id, &customer_id).await?;
        let object = body_object(&body)?;
        let entitlement_id = required_bounded(&object, "entitlement_id", 1_500)?;
        let expires_at = required_int(&object, "expires_at")?;
        let now = v2::request_now(&state);
        let entitlement =
            fr_db::catalog_v2::entitlement(&client, &customer.project_id, &entitlement_id)
                .await?
                .ok_or_else(|| v2::not_found("Entitlement"))?;
        let Some(end) = DateTime::from_timestamp_millis(expires_at) else {
            return Err(V2Error::param(
                "expires_at must be in the future.",
                "expires_at",
            ));
        };
        if end <= now {
            return Err(V2Error::param(
                "expires_at must be in the future.",
                "expires_at",
            ));
        }
        let promos =
            fr_db::rest_v1::promotional_chains(&client, &customer.id, &entitlement.lookup_key)
                .await?;
        let duplicate = promos.iter().any(|promo| {
            promo
                .expires_date
                .is_some_and(|stored| (stored - end).num_milliseconds().abs() < 2 * 3_600_000)
        });
        if !duplicate {
            let store_key = fr_db::purchases::new_id(&client, "promo_", 16).await?;
            let row = promotional_owner(&client, &customer.id).await?;
            crate::receipts::apply_promotional(
                &mut client,
                row,
                &crate::receipts::PromotionalChain {
                    project_id: &customer.project_id,
                    app_user_id: &customer_id,
                    store_key: &store_key,
                    store_transaction_id: &store_key,
                    product_identifier: &format!("rc_promo_{}_custom", entitlement.lookup_key),
                    is_sandbox: false,
                    purchase_date: now,
                    original_purchase_date: now,
                    expires_date: Some(end),
                    entitlement: &entitlement.lookup_key,
                    now,
                },
            )
            .await
            .map_err(promotional_error)?;
        }
        let value = detail(&client, &customer.project_id, &customer, now).await?;
        drop(client);
        Ok(value)
    }
    .await;
    answer(result, StatusCode::CREATED)
}

async fn revoke_granted_entitlement(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let result = async {
        let mut client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:customers:read_write",
        )
        .await?;
        let customer = find_customer(&client, &project_id, &customer_id).await?;
        let object = body_object(&body)?;
        let entitlement_id = required_bounded(&object, "entitlement_id", 1_500)?;
        let now = v2::request_now(&state);
        let entitlement =
            fr_db::catalog_v2::entitlement(&client, &customer.project_id, &entitlement_id)
                .await?
                .ok_or_else(|| v2::not_found("Entitlement"))?;
        let promos =
            fr_db::rest_v1::promotional_chains(&client, &customer.id, &entitlement.lookup_key)
                .await?;
        let active: Vec<_> = promos
            .into_iter()
            .filter(|promo| promo.expires_date.is_none_or(|expires| expires > now))
            .collect();
        if active.is_empty() {
            return Err(V2Error {
                status: StatusCode::NOT_FOUND,
                kind: "resource_missing",
                message: "The customer has no active granted entitlement for this entitlement."
                    .to_owned(),
                param: Some("entitlement_id".to_owned()),
                retryable: false,
            });
        }
        for promo in active {
            // Re-applied with `expiresDate: now`: the chain ends with EXPIRATION.
            let row = promotional_owner(&client, &customer.id).await?;
            crate::receipts::apply_promotional(
                &mut client,
                row,
                &crate::receipts::PromotionalChain {
                    project_id: &customer.project_id,
                    app_user_id: &customer_id,
                    store_key: &promo.store_key,
                    store_transaction_id: promo
                        .store_transaction_id
                        .as_deref()
                        .unwrap_or(&promo.store_key),
                    product_identifier: &promo.product_identifier,
                    is_sandbox: false,
                    purchase_date: promo.purchase_date,
                    original_purchase_date: promo.original_purchase_date,
                    expires_date: Some(now),
                    entitlement: &entitlement.lookup_key,
                    now,
                },
            )
            .await
            .map_err(promotional_error)?;
        }
        let value = detail(&client, &customer.project_id, &customer, now).await?;
        drop(client);
        Ok(value)
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn assign_offering(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize_scopes(
            &client,
            &state,
            &headers,
            &project_id,
            &[
                "project_configuration:offerings:read",
                "customer_information:customers:read_write",
            ],
        )
        .await?;
        let customer = find_customer(&client, &project_id, &customer_id).await?;
        let object = body_object(&body)?;
        let offering_id = match object.get("offering_id") {
            None => return Err(crate::v2::zod_issue("offering_id", "Required")),
            Some(Value::Null) => None,
            Some(Value::String(text)) => Some(non_empty(text.clone(), "offering_id", 1_500)?),
            Some(other) => return Err(crate::web::type_error(other, "string", "offering_id")),
        };
        if let Some(offering_id) = &offering_id
            && fr_db::catalog_v2::offering(&client, &customer.project_id, offering_id)
                .await?
                .is_none()
        {
            return Err(v2::not_found("Offering"));
        }
        fr_db::rest_v1::set_offering_override(&client, &customer.id, offering_id.as_deref())
            .await?;
        drop(client);
        Ok(json!({}))
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn transfer_customer(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize_scopes(
            &client,
            &state,
            &headers,
            &project_id,
            &[
                "customer_information:customers:read_write",
                "customer_information:subscriptions:read_write",
                "customer_information:purchases:read_write",
            ],
        )
        .await?;
        let source = find_customer(&client, &project_id, &customer_id).await?;
        let object = body_object(&body)?;
        strict(&object, &["target_customer_id", "app_ids"])?;
        let target_id = required_bounded(&object, "target_customer_id", 1_500)?;
        let app_ids = match object.get("app_ids") {
            None | Some(Value::Null) => None,
            Some(value) => Some(bounded_string_array(value, "app_ids", None, 255)?),
        };
        if target_id == customer_id
            || fr_db::customers::find_customer(&client, &project_id, &target_id)
                .await?
                .is_some_and(|existing| existing.id == source.id)
        {
            return Err(V2Error::param(
                "target_customer_id must be a different customer.",
                "target_customer_id",
            ));
        }
        let now = v2::request_now(&state);
        let (target, _created) =
            fr_db::models::get_or_create_customer(&client, &project_id, &target_id, now).await?;
        if let Some(app_ids) = &app_ids {
            let apps = fr_db::catalog_v2::apps(&client, &project_id).await?;
            let missing: Vec<&str> = app_ids
                .iter()
                .filter(|id| !apps.iter().any(|app| &app.id == *id))
                .map(String::as_str)
                .collect();
            if !missing.is_empty() {
                return Err(V2Error::param(
                    format!("app_ids: unknown app id(s): {}.", missing.join(", ")),
                    "app_ids",
                ));
            }
        }
        let subscription_rows =
            fr_db::customers::subscriptions_for_customer(&client, &project_id, &source.id, None)
                .await?;
        let purchase_rows = fr_db::customers::non_subscriptions_for_customer(
            &client,
            &project_id,
            &source.id,
            None,
        )
        .await?;
        let subscriptions: Vec<&SubscriptionRow> = subscription_rows
            .iter()
            .filter(|row| {
                app_ids.as_ref().is_none_or(|ids| {
                    row.app_id
                        .as_ref()
                        .is_some_and(|app_id| ids.contains(app_id))
                })
            })
            .collect();
        let purchases: Vec<&NonSubscriptionRow> = purchase_rows
            .iter()
            .filter(|row| {
                app_ids.as_ref().is_none_or(|ids| {
                    row.app_id
                        .as_ref()
                        .is_some_and(|app_id| ids.contains(app_id))
                })
            })
            .collect();
        if subscriptions.is_empty() && purchases.is_empty() {
            return Err(V2Error::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_entity_error",
                "The customer has no subscriptions or one-time purchases to transfer.",
            ));
        }
        let subscription_ids: Vec<String> =
            subscriptions.iter().map(|row| row.id.clone()).collect();
        let purchase_ids: Vec<String> = purchases.iter().map(|row| row.id.clone()).collect();
        fr_db::customer_actions::move_subscriptions(&client, &subscription_ids, &target.id).await?;
        fr_db::customer_actions::move_purchases(&client, &purchase_ids, &target.id).await?;
        for subscription in &subscriptions {
            fr_db::customer_actions::move_subscription_transactions(
                &client,
                &source.id,
                &target.id,
                &subscription.store,
                &subscription.product_identifier,
            )
            .await?;
        }
        for purchase in &purchases {
            fr_db::customer_actions::move_purchase_transactions(
                &client,
                &source.id,
                &target.id,
                &purchase.store,
                &purchase.store_transaction_id,
            )
            .await?;
        }
        record_transfer(
            &client,
            &project_id,
            &source,
            &target,
            &subscriptions,
            &purchases,
            now,
        )
        .await?;
        let refreshed_source = fr_db::customers::customer_by_id(&client, &project_id, &source.id)
            .await?
            .ok_or_else(|| v2::not_found("Customer"))?;
        let refreshed_target = fr_db::customers::customer_by_id(&client, &project_id, &target.id)
            .await?
            .ok_or_else(|| v2::not_found("Customer"))?;
        let source_value = detail(&client, &project_id, &refreshed_source, now).await?;
        let target_value = detail(&client, &project_id, &refreshed_target, now).await?;
        drop(client);
        Ok(json!({
            "source_customer": source_value,
            "target_customer": target_value,
        }))
    }
    .await;
    answer(result, StatusCode::OK)
}

/// `recordEvent` for a TRANSFER: the webhook payload, the row and both alias lists.
#[allow(clippy::too_many_arguments)]
async fn record_transfer(
    client: &fr_db::Client,
    project_id: &str,
    source: &fr_db::customers::CustomerFullRow,
    target: &CustomerRow,
    subscriptions: &[&SubscriptionRow],
    purchases: &[&NonSubscriptionRow],
    now: DateTime<Utc>,
) -> Result<(), V2Error> {
    let first = subscriptions.first().copied();
    let one = purchases.first().copied();
    let (store, app_id) = match (first, one) {
        (Some(subscription), _) => (subscription.store.clone(), subscription.app_id.clone()),
        (None, Some(purchase)) => (purchase.store.clone(), purchase.app_id.clone()),
        (None, None) => return Ok(()),
    };
    let from_aliases = fr_db::models::aliases_of(client, &source.id).await?;
    let to_aliases = fr_db::models::aliases_of(client, &target.id).await?;
    let attributes = fr_db::models::attributes_for(client, &target.id).await?;
    let mut subscriber_attributes = Map::new();
    for attribute in &attributes {
        subscriber_attributes.insert(
            attribute.key.clone(),
            json!({
                "value": attribute.value,
                "updated_at_ms": attribute.updated_at_ms,
            }),
        );
    }
    let store_enum = store.parse::<Store>().unwrap_or(Store::AppStore);
    let id = fr_db::purchases::new_event_id(client).await?;
    let created_at = fr_db::purchases::event_created_at(client, &target.id, now).await?;
    let sandbox = first
        .map(|row| row.is_sandbox)
        .or(one.map(|row| row.is_sandbox))
        == Some(true);
    let environment = if sandbox { "SANDBOX" } else { "PRODUCTION" };
    // `recordEvent`'s TRANSFER shape: the common fields (`app_id` left out for the PROMOTIONAL
    // store), store, environment, attributes and both alias lists, under `{api_version, event}`.
    let mut event = Map::new();
    event.insert("id".to_owned(), json!(id));
    event.insert("type".to_owned(), json!(EventType::Transfer.as_str()));
    event.insert(
        "event_timestamp_ms".to_owned(),
        json!(now.timestamp_millis()),
    );
    if store_enum != Store::Promotional {
        event.insert("app_id".to_owned(), json!(app_id));
    }
    event.insert("store".to_owned(), json!(webhook_store(store_enum)));
    event.insert("environment".to_owned(), json!(environment));
    event.insert(
        "subscriber_attributes".to_owned(),
        Value::Object(subscriber_attributes),
    );
    event.insert("transferred_from".to_owned(), json!(from_aliases));
    event.insert("transferred_to".to_owned(), json!(to_aliases));
    fr_db::purchases::insert_event(
        client,
        &fr_db::purchases::EventValues {
            id: id.clone(),
            project_id: project_id.to_owned(),
            customer_id: target.id.clone(),
            event_type: EventType::Transfer.as_str().to_owned(),
            environment: environment.to_lowercase(),
            app_id: app_id.clone(),
            payload: json!({ "api_version": "1.0", "event": Value::Object(event.clone()) }),
            event_timestamp_ms: now.timestamp_millis(),
            created_at,
        },
    )
    .await?;
    crate::event_queue::queue_deliveries(
        client,
        &crate::event_queue::RecordedEvent {
            project_id,
            event_id: &id,
            event_type: EventType::Transfer.as_str(),
            environment,
            app_id: app_id.as_deref(),
            now,
            event: &event,
        },
    )
    .await?;
    Ok(())
}

// ---- Customer extras ---------------------------------------------------------------------------

async fn customer_center(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:customers:read",
        )
        .await?;
        find_customer(&client, &project_id, &customer_id).await?;
        if let Some(platform) = first(&query, "platform")
            && !["ios", "android", "macos", "web", "amazon"].contains(&platform)
        {
            return Err(V2Error::param(
                "platform must be ios, android, macos, web or amazon.",
                "platform",
            ));
        }
        let locales = first(&query, "locale").unwrap_or("");
        let center = fr_db::lifecycle::customer_center_for(&client, &project_id, locales).await?;
        drop(client);
        Ok(json!({
            "object": "customer_center_config",
            "customer_center": center,
        }))
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn win_back_offers(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:subscriptions:read",
        )
        .await?;
        let customer = find_customer(&client, &project_id, &customer_id).await?;
        let rows = fr_db::customer_actions::win_back_offers(&client, &customer.id).await?;
        drop(client);
        let items: Vec<Value> = rows
            .iter()
            .map(|row| {
                json!({
                    "object": "win_back_offer_eligibility",
                    "subscription_id": row.subscription_id,
                    "product_id": row.product_identifier,
                    "store": row.store,
                    "offer_ids": row.offer_ids,
                    "updated_at": crate::customers::ms(row.updated_at),
                })
            })
            .collect();
        Ok(list_of(&uri, &query, items, None))
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn authenticated_management_url(
    State(state): State<AppState>,
    Path((project_id, subscription_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:subscriptions:read",
        )
        .await?;
        let (row, _customer) = find_subscription(&client, &project_id, &subscription_id).await?;
        let url: Option<String> = match row.store.as_str() {
            "app_store" | "mac_app_store" => {
                Some("https://apps.apple.com/account/subscriptions".to_owned())
            }
            "play_store" => {
                let bundle = match &row.app_id {
                    Some(app_id) => fr_db::catalog_v2::app(&client, &project_id, app_id)
                        .await?
                        .and_then(|app| app.bundle_id),
                    None => None,
                };
                Some(format!(
                    "https://play.google.com/store/account/subscriptions?sku={}{}",
                    v2::encode_uri_component(&row.product_identifier),
                    bundle
                        .map(|bundle| format!("&package={}", v2::encode_uri_component(&bundle)))
                        .unwrap_or_default()
                ))
            }
            "galaxy" => Some("samsungapps://SubscriptionList/".to_owned()),
            "roku" => Some("https://my.roku.com/account/subscriptions".to_owned()),
            // `paddleManagementUrl` needs the Paddle API client, which this crate does not port yet.
            _ => None,
        };
        drop(client);
        Ok(json!({
            "object": "authenticated_management_url",
            "management_url": url,
        }))
    }
    .await;
    answer(result, StatusCode::OK)
}

// ---- Subscription reads ------------------------------------------------------------------------

async fn subscription_detail(
    State(state): State<AppState>,
    Path((project_id, subscription_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:subscriptions:read",
        )
        .await?;
        let (row, customer) = find_subscription(&client, &project_id, &subscription_id).await?;
        let now = v2::request_now(&state);
        let value =
            crate::customers::subscription_value(&client, &project_id, &customer, &row, now)
                .await?;
        drop(client);
        Ok(value)
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn subscription_entitlements(
    State(state): State<AppState>,
    Path((project_id, subscription_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:subscriptions:read",
        )
        .await?;
        let (row, customer) = find_subscription(&client, &project_id, &subscription_id).await?;
        let now = v2::request_now(&state);
        let shape =
            crate::customers::subscription_value(&client, &project_id, &customer, &row, now)
                .await?;
        drop(client);
        let items = shape["entitlements"]["items"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        paginate(
            &uri,
            &query,
            &items,
            |item| {
                item.get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            },
            |item| item.get("created_at").and_then(Value::as_i64).unwrap_or(0),
            |item| item.clone(),
        )
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn subscription_transactions(
    State(state): State<AppState>,
    Path((project_id, subscription_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:subscriptions:read",
        )
        .await?;
        let (row, customer) = find_subscription(&client, &project_id, &subscription_id).await?;
        let sort = first(&query, "sort")
            .filter(|value| !value.is_empty())
            .unwrap_or("id");
        let direction = first(&query, "direction")
            .filter(|value| !value.is_empty())
            .unwrap_or("asc");
        if sort != "id" && sort != "purchased_at" || (direction != "asc" && direction != "desc") {
            return Err(V2Error::param(
                "sort must be id or purchased_at, and direction asc or desc.",
                if sort != "id" && sort != "purchased_at" {
                    "sort"
                } else {
                    "direction"
                },
            ));
        }
        let mut items = crate::customers::subscription_transactions_value(
            &client,
            &project_id,
            &customer,
            &row,
        )
        .await?;
        let sign = if direction == "asc" { 1 } else { -1 };
        items.sort_by(|a, b| {
            let order = if sort == "purchased_at" {
                let left = a["purchased_at"].as_i64().unwrap_or(0);
                let right = b["purchased_at"].as_i64().unwrap_or(0);
                left.cmp(&right)
            } else {
                a["id"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["id"].as_str().unwrap_or(""))
            };
            if order == std::cmp::Ordering::Equal {
                a["id"]
                    .as_str()
                    .unwrap_or("")
                    .cmp(b["id"].as_str().unwrap_or(""))
            } else if sign < 0 {
                order.reverse()
            } else {
                order
            }
        });
        let limit = page_limit(&query);
        let start = match first(&query, "starting_after").filter(|value| !value.is_empty()) {
            None => 0,
            Some(cursor) => items
                .iter()
                .position(|item| item["id"].as_str() == Some(cursor))
                .map(|index| index + 1)
                .ok_or_else(|| {
                    V2Error::param(
                        "starting_after does not match a transaction of this subscription.",
                        "starting_after",
                    )
                })?,
        };
        let end = (start + limit).min(items.len());
        let page: Vec<Value> = items[start.min(items.len())..end].to_vec();
        let next = if start + limit < items.len() && !page.is_empty() {
            page.last()
                .and_then(|item| item["id"].as_str())
                .map(str::to_owned)
        } else {
            None
        };
        drop(client);
        Ok(list_of(&uri, &query, page, next))
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn purchase_detail(
    State(state): State<AppState>,
    Path((project_id, purchase_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:purchases:read",
        )
        .await?;
        let (row, customer) = find_purchase(&client, &project_id, &purchase_id).await?;
        let value = crate::customers::purchase_value(&client, &project_id, &customer, &row).await?;
        drop(client);
        Ok(value)
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn purchase_entitlements(
    State(state): State<AppState>,
    Path((project_id, purchase_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:purchases:read",
        )
        .await?;
        let (row, customer) = find_purchase(&client, &project_id, &purchase_id).await?;
        let shape = crate::customers::purchase_value(&client, &project_id, &customer, &row).await?;
        drop(client);
        let items = shape["entitlements"]["items"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        paginate(
            &uri,
            &query,
            &items,
            |item| {
                item.get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned()
            },
            |item| item.get("created_at").and_then(Value::as_i64).unwrap_or(0),
            |item| item.clone(),
        )
    }
    .await;
    answer(result, StatusCode::OK)
}

// ---- Store action routes -----------------------------------------------------------------------

async fn subscription_cancel(
    State(state): State<AppState>,
    Path((project_id, subscription_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let mut client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:subscriptions:read_write",
        )
        .await?;
        let (row, _customer) = find_subscription(&client, &project_id, &subscription_id).await?;
        let now = v2::request_now(&state);
        cancel_subscription(&state, &mut client, &project_id, &row, now)
            .await
            .map_err(v2_action_error)?;
        let (fresh, customer) = find_subscription(&client, &project_id, &subscription_id).await?;
        let value =
            crate::customers::subscription_value(&client, &project_id, &customer, &fresh, now)
                .await?;
        drop(client);
        Ok(value)
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn subscription_refund(
    State(state): State<AppState>,
    Path((project_id, subscription_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let mut client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:subscriptions:read_write",
        )
        .await?;
        let (row, _customer) = find_subscription(&client, &project_id, &subscription_id).await?;
        let now = v2::request_now(&state);
        revoke_subscription(&state, &mut client, &project_id, &row, now)
            .await
            .map_err(v2_action_error)?;
        let (fresh, customer) = find_subscription(&client, &project_id, &subscription_id).await?;
        let value =
            crate::customers::subscription_value(&client, &project_id, &customer, &fresh, now)
                .await?;
        drop(client);
        Ok(value)
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn subscription_extend(
    State(state): State<AppState>,
    Path((project_id, subscription_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let result = async {
        let mut client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:subscriptions:read_write",
        )
        .await?;
        let (row, _customer) = find_subscription(&client, &project_id, &subscription_id).await?;
        let object = body_object(&body)?;
        strict(
            &object,
            &["extend_by_days", "extend_until_ms", "extend_reason_code"],
        )?;
        let has_days = object.get("extend_by_days").is_some();
        let has_until = object.get("extend_until_ms").is_some();
        let extend = match (has_days, has_until) {
            (true, true) | (false, false) => {
                return Err(crate::v2::zod_issue(
                    "",
                    "Invalid input: expected a union member",
                ));
            }
            (true, false) => {
                let days = required_int(&object, "extend_by_days")?;
                if days < 1 {
                    return Err(crate::v2::zod_issue(
                        "extend_by_days",
                        "Number must be greater than or equal to 1",
                    ));
                }
                json!({ "extend_by_days": days })
            }
            (false, true) => {
                let until = required_int(&object, "extend_until_ms")?;
                json!({ "extend_until_ms": until })
            }
        };
        let reason = match object.get("extend_reason_code") {
            None => None,
            Some(Value::String(value)) => Some(
                ["undeclared", "customer_satisfaction", "other", "service_issue_or_outage"]
                    .iter()
                    .position(|code| code == value)
                    .map(|index| index as i64)
                    .ok_or_else(|| {
                        crate::v2::zod_issue(
                            "extend_reason_code",
                            "Invalid enum value. Expected 'undeclared' | 'customer_satisfaction' | 'other' | 'service_issue_or_outage', received '".to_owned()
                                + value
                                + "'",
                        )
                    })?,
            ),
            Some(other) => {
                return Err(crate::web::type_error(other, "string", "extend_reason_code"));
            }
        };
        if row.store == "app_store" || row.store == "mac_app_store" {
            if reason.is_none() {
                return Err(V2Error::param(
                    "extend_reason_code is required for App Store subscriptions.",
                    "extend_reason_code",
                ));
            }
            if extend["extend_by_days"].as_i64().is_some_and(|days| days > 90) {
                return Err(V2Error::param(
                    "App Store subscriptions can be extended by at most 90 days.",
                    "extend_by_days",
                ));
            }
        }
        let mut params = Map::new();
        if let Some(days) = extend.get("extend_by_days") {
            params.insert("extend_by_days".to_owned(), days.clone());
        }
        if let Some(until) = extend.get("extend_until_ms") {
            params.insert("extend_until_ms".to_owned(), until.clone());
        }
        if let Some(reason) = reason {
            params.insert("extend_reason_code".to_owned(), json!(reason));
        }
        let now = v2::request_now(&state);
        extend_subscription(&state, &mut client, &project_id, &row, &params, now)
            .await
            .map_err(v2_action_error)?;
        let (fresh, customer) = find_subscription(&client, &project_id, &subscription_id).await?;
        let value =
            crate::customers::subscription_value(&client, &project_id, &customer, &fresh, now)
                .await?;
        drop(client);
        Ok(value)
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn subscription_transaction_refund(
    State(state): State<AppState>,
    Path((project_id, subscription_id, transaction_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let mut client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:subscriptions:read_write",
        )
        .await?;
        let (row, customer) = find_subscription(&client, &project_id, &subscription_id).await?;
        let transactions = fr_db::customer_actions::transactions_for_customer_full(
            &client,
            &project_id,
            &customer.id,
        )
        .await?;
        let transaction = transactions.iter().find(|transaction| {
            transaction.store == row.store
                && transaction.store_transaction_id == transaction_id
                && matches!(
                    transaction.kind.as_str(),
                    "purchase" | "renewal" | "trial"
                )
        });
        if transaction.is_none() && transaction_id != row.store_transaction_id.clone().unwrap_or_default()
        {
            return Err(v2::not_found("Transaction"));
        }
        let now = v2::request_now(&state);
        refund_subscription_order(
            &state,
            &mut client,
            &project_id,
            &row,
            &transaction_id,
            now,
        )
        .await
        .map_err(v2_action_error)?;
        let after = find_subscription(&client, &project_id, &subscription_id).await?.0;
        let purchased_at = transaction
            .map(|transaction| transaction.purchased_at)
            .unwrap_or(row.purchase_date);
        let commission = crate::customers::CommissionModel::load(&client, &project_id).await?;
        let rate = commission.rate(&crate::customers::RateInput {
            store: &row.store,
            app_id: row.app_id.as_deref(),
            at: purchased_at.timestamp_millis(),
            kind: "renewal",
            country: row.country_code.as_deref(),
            first_seen: None,
            is_sandbox: row.is_sandbox,
            id: None,
        });
        let expires = transaction
            .and_then(|transaction| transaction.expires_at)
            .or(row.expires_date);
        let local = transaction
            .and_then(|transaction| transaction.price_amount)
            .or(row.price_amount);
        let currency = transaction
            .and_then(|transaction| transaction.price_currency.clone())
            .or(row.price_currency.clone());
        let tax = tax_share(&TaxedRow {
            store: row.store.clone(),
            country: transaction
                .and_then(|transaction| transaction.country_code.clone())
                .or(row.country_code.clone()),
            tax_amount: transaction.and_then(|transaction| transaction.tax_amount),
            price_amount: transaction.and_then(|transaction| transaction.price_amount),
        });
        let usd = transaction
            .map(|transaction| transaction.revenue_usd)
            .or(row.price_usd)
            .unwrap_or(0.0);
        let refunded_current = after.refunded_at.is_some()
            && after.store_transaction_id.as_deref() == Some(transaction_id.as_str());
        drop(client);
        Ok(json!({
            "object": "subscription_transaction",
            "id": transaction_id,
            "purchased_at": purchased_at.timestamp_millis(),
            "product_store_identifier": row.product_identifier,
            "revenue_in_local_currency": match (&currency, local) {
                (Some(currency), Some(local)) => crate::customers::monetary_for(local, currency, &row.store, rate, tax),
                _ => Value::Null,
            },
            "revenue_in_usd": crate::customers::monetary_for(usd, "USD", &row.store, rate, tax),
            "expiration_date": crate::customers::ms(expires),
            "effective_expiration_date": if refunded_current {
                crate::customers::ms(after.refunded_at)
            } else {
                crate::customers::ms(expires)
            },
        }))
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn purchase_refund(
    State(state): State<AppState>,
    Path((project_id, purchase_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let mut client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:purchases:read_write",
        )
        .await?;
        let (row, _customer) = find_purchase(&client, &project_id, &purchase_id).await?;
        refund_purchase_order(&state, &mut client, &project_id, &row)
            .await
            .map_err(v2_action_error)?;
        let (fresh, customer) = find_purchase(&client, &project_id, &purchase_id).await?;
        let value =
            crate::customers::purchase_value(&client, &project_id, &customer, &fresh).await?;
        drop(client);
        Ok(value)
    }
    .await;
    answer(result, StatusCode::OK)
}

// ---- In-app currencies -------------------------------------------------------------------------

/// The two customer adjustment routes: `ledger` writes the ledger, `update_balance` the cache only.
#[allow(clippy::too_many_arguments)]
async fn adjust_currencies(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    customer_id: &str,
    body: &[u8],
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
    ledger: bool,
) -> Result<Value, V2Error> {
    authorize(
        client,
        state,
        headers,
        project_id,
        "customer_information:purchases:read_write",
    )
    .await?;
    let customer = find_customer(client, project_id, customer_id).await?;
    let object = body_object(body)?;
    strict(&object, &["adjustments", "reference"])?;
    let Some(adjustments) = object.get("adjustments") else {
        return Err(crate::v2::zod_issue("adjustments", "Required"));
    };
    let Some(entries) = adjustments.as_object() else {
        return Err(crate::web::type_error(adjustments, "record", "adjustments"));
    };
    let codes: Vec<String> = entries.keys().cloned().collect();
    if codes.is_empty() {
        return Err(V2Error::param(
            "adjustments must name at least one currency.",
            "adjustments",
        ));
    }
    let currencies = fr_db::customer_actions::virtual_currencies(client, project_id).await?;
    for code in &codes {
        if !currencies.iter().any(|currency| &currency.code == code) {
            return Err(v2::not_found(&format!("In-app currency {code}")));
        }
    }
    let mut amounts: Vec<(&str, i32)> = Vec::with_capacity(codes.len());
    for code in &codes {
        let Some(Value::Number(number)) = entries.get(code) else {
            return Err(crate::web::type_error(
                entries.get(code).unwrap_or(&Value::Null),
                "number",
                &format!("adjustments.{code}"),
            ));
        };
        let Some(amount) = number
            .as_i64()
            .or_else(|| {
                number
                    .as_f64()
                    .filter(|value| value.fract() == 0.0)
                    .map(|value| value as i32 as i64)
            })
            .map(|value| value as i32)
        else {
            return Err(crate::v2::zod_issue(
                &format!("adjustments.{code}"),
                "Expected integer, received float",
            ));
        };
        amounts.push((code.as_str(), amount));
    }
    let have = fr_db::customer_actions::balances_for_codes(client, &customer.id, &codes).await?;
    for (code, amount) in &amounts {
        let current: i64 = i64::from(
            have.iter()
                .find(|(existing, _)| existing == code)
                .map(|(_, balance)| *balance)
                .unwrap_or(0),
        );
        if current + i64::from(*amount) < 0 {
            return Err(V2Error {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                kind: "unprocessable_entity_error",
                message: format!("Balance of {code} is {current}; it cannot go below zero."),
                param: Some("adjustments".to_owned()),
                retryable: false,
            });
        }
    }
    let reference = match object.get("reference") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(non_empty(text.clone(), "reference", 255)?),
        Some(other) => return Err(crate::web::type_error(other, "string", "reference")),
    };
    let key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let now = v2::request_now(state);
    for (code, amount) in amounts {
        if amount == 0 {
            continue;
        }
        if ledger {
            fr_db::customer_actions::adjust_virtual_currency(
                client,
                project_id,
                &customer.id,
                code,
                amount,
                "api",
                key.as_deref(),
                reference.as_deref(),
                now,
            )
            .await?;
        } else {
            fr_db::customer_actions::bump_virtual_currency_balance(
                client,
                &customer.id,
                code,
                amount,
            )
            .await?;
        }
    }
    let include_empty = first(query, "include_empty_balances") == Some("true");
    let all = fr_db::customers::virtual_currency_balances(
        client,
        project_id,
        &customer.id,
        include_empty,
    )
    .await?;
    let items: Vec<Value> = all
        .iter()
        .map(|balance| {
            let mut out = Map::new();
            out.insert("object".to_owned(), json!("virtual_currency_balance"));
            out.insert("currency_code".to_owned(), json!(balance.code));
            out.insert("balance".to_owned(), json!(balance.balance));
            out.insert("name".to_owned(), json!(balance.name));
            if let Some(description) = &balance.description
                && !description.is_empty()
            {
                out.insert("description".to_owned(), json!(description));
            }
            Value::Object(out)
        })
        .collect();
    Ok(list_of(uri, query, items, None))
}

async fn virtual_currency_transactions(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
    body: Bytes,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        let value = adjust_currencies(
            &state,
            &client,
            &project_id,
            &customer_id,
            &body,
            &headers,
            &query,
            &uri,
            true,
        )
        .await?;
        drop(client);
        Ok(value)
    }
    .await;
    answer(result, StatusCode::OK)
}

async fn virtual_currency_update_balance(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
    body: Bytes,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        let value = adjust_currencies(
            &state,
            &client,
            &project_id,
            &customer_id,
            &body,
            &headers,
            &query,
            &uri,
            false,
        )
        .await?;
        drop(client);
        Ok(value)
    }
    .await;
    answer(result, StatusCode::OK)
}

// ---- Project-wide reads ------------------------------------------------------------------------

async fn project_events(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let result = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:customers:read",
        )
        .await?;
        let environment = crate::customers::environment_param(&query)?;
        let include_paywall = match first(&query, "include_paywall_events") {
            None => false,
            Some("true") => true,
            Some("false") => false,
            Some(_) => {
                return Err(V2Error::param(
                    "include_paywall_events must be true or false.",
                    "include_paywall_events",
                ));
            }
        };
        let include_types: Vec<String> = query
            .iter()
            .filter(|(key, _)| key == "type")
            .flat_map(|(_, value)| value.split(','))
            .map(|value| value.trim().to_uppercase())
            .filter(|value| !value.is_empty())
            .collect();
        let exclude_types: Vec<String> = if include_types.is_empty() && !include_paywall {
            fr_core::PAYWALL_WEBHOOK_TYPES
                .iter()
                .map(|value| (*value).to_owned())
                .collect()
        } else {
            Vec::new()
        };
        let customer = match first(&query, "customer").filter(|value| !value.is_empty()) {
            Some(id) => match fr_db::customers::find_customer(&client, &project_id, id).await? {
                Some(customer) => Some(customer.id),
                None => {
                    drop(client);
                    return Ok(list_of(&uri, &query, Vec::new(), None));
                }
            },
            None => None,
        };
        let limit = page_limit(&query);
        let starting_after = first(&query, "starting_after").filter(|value| !value.is_empty());
        let rows = fr_db::customer_actions::project_events(
            &client,
            &project_id,
            environment.map(|sandbox| if sandbox { "sandbox" } else { "production" }),
            &include_types,
            &exclude_types,
            customer.as_deref(),
            (limit + 1) as i64,
            starting_after,
        )
        .await?
        .ok_or_else(|| {
            V2Error::param(
                "starting_after does not match an event in this project.",
                "starting_after",
            )
        })?;
        let page = &rows[..limit.min(rows.len())];
        let next = if rows.len() > limit {
            page.last().map(|row| row.id.clone())
        } else {
            None
        };
        let items: Vec<Value> = page.iter().map(crate::customers::event_json).collect();
        drop(client);
        Ok(list_of(&uri, &query, items, next))
    }
    .await;
    answer(result, StatusCode::OK)
}

// ---- Restore by order id -----------------------------------------------------------------------

/// `isGoogleOrderId`: `GPA.1234-5678-9012-34567` (with `..N` for renewals), or `<digits>.<digits>`.
fn is_google_order_id(id: &str) -> bool {
    let gpa = |text: &str| {
        let Some(rest) = text.strip_prefix("GPA.") else {
            return false;
        };
        let rest = match rest.split_once("..") {
            Some((base, suffix)) => {
                if suffix.is_empty() || !suffix.chars().all(|c| c.is_ascii_digit()) {
                    return false;
                }
                base
            }
            None => rest,
        };
        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '-')
    };
    if gpa(id) {
        return true;
    }
    if let Some((left, right)) = id.split_once('.') {
        return left.len() >= 10
            && left.chars().all(|c| c.is_ascii_digit())
            && !right.is_empty()
            && right.chars().all(|c| c.is_ascii_digit());
    }
    false
}

/// `appleKeySet`: an in-app purchase key with its id and issuer.
fn apple_key_set(app: &fr_db::notifications::NotificationAppRow) -> bool {
    let has = |key: &str| {
        app.credentials
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
    };
    (crate::setup::store_secret_set(
        &app.credentials,
        &app.secret_hints,
        "subscription_private_key",
    ) || crate::setup::store_secret_set(&app.credentials, &app.secret_hints, "private_key"))
        && (has("subscription_key_id") || has("key_id"))
        && (has("subscription_key_issuer") || has("issuer_id"))
}

fn restore_error(error: ActionError) -> V2Error {
    v2_store_error(error)
}

async fn restore_purchase(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let result = async {
        let mut client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:customers:read_write",
        )
        .await?;
        let customer = find_customer(&client, &project_id, &customer_id).await?;
        let object = body_object(&body)?;
        let order_id = required_bounded(&object, "order_id", 255)?;
        let order_id = order_id.trim().to_owned();
        if order_id.is_empty() {
            return Err(crate::v2::zod_issue(
                "order_id",
                "String must contain at least 1 character(s)",
            ));
        }
        let google = is_google_order_id(&order_id);
        let apps = fr_db::customer_actions::apps_with_secrets(&client, &project_id).await?;
        let candidates: Vec<&fr_db::notifications::NotificationAppRow> = apps
            .iter()
            .filter(|app| {
                if google {
                    app.app_type == "play_store"
                        && fr_stores::google::api::has_service_account(&app.credentials)
                } else {
                    matches!(app.app_type.as_str(), "app_store" | "mac_app_store")
                        && apple_key_set(app)
                }
            })
            .collect();
        if candidates.is_empty() {
            return Err(V2Error {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                kind: "unprocessable_entity_error",
                message: if google {
                    "Restoring a Google Play order needs a Play app with a service account (\"View financial data\" permission)."
                } else {
                    "Restoring an App Store order needs an App Store app with its In-App Purchase key."
                }
                .to_owned(),
                param: Some("order_id".to_owned()),
                retryable: false,
            });
        }
        let now = v2::request_now(&state);
        let source_row = fr_db::models::find_customer(&client, &project_id, &customer_id)
            .await?
            .ok_or_else(|| v2::not_found("Customer"))?;
        for candidate in candidates {
            let Ok(app) = crate::store_secrets::with_store_secrets(&state, candidate.clone())
            else {
                return Err(V2Error {
                    status: StatusCode::UNPROCESSABLE_ENTITY,
                    kind: "unprocessable_entity_error",
                    message: "This server cannot open the app's store secrets.".to_owned(),
                    param: Some("order_id".to_owned()),
                    retryable: false,
                });
            };
            let purchases = if google {
                google_order_purchases(&state, &client, &app, &order_id, now)
                    .await
                    .map_err(restore_error)?
            } else {
                apple_order_purchases(&state, &app, &order_id, now)
                    .await
                    .map_err(restore_error)?
            };
            let Some(purchases) = purchases.filter(|purchases| !purchases.is_empty()) else {
                continue;
            };
            let context = crate::receipts::ApplyContext {
                project_id: customer.project_id.clone(),
                app_id: Some(app.id.clone()),
                app_user_id: customer_id.clone(),
                now,
                presented_offering_id: None,
                customer_created: false,
                from_device: true,
            };
            let owner = crate::receipts::apply_purchases(
                &mut client,
                source_row.clone(),
                &purchases,
                &context,
            )
            .await
            .map_err(|error| V2Error::internal(format!("{error:?}")))?;
            let owner_full = fr_db::customers::customer_by_id(&client, &project_id, &owner.id)
                .await?
                .ok_or_else(|| v2::not_found("Customer"))?;
            let value = detail(&client, &project_id, &owner_full, now).await?;
            drop(client);
            return Ok(value);
        }
        Err(V2Error {
            status: StatusCode::NOT_FOUND,
            kind: "resource_missing",
            message: format!(
                "No {} order {order_id} was found for this project's apps.",
                if google { "Google Play" } else { "App Store" }
            ),
            param: Some("order_id".to_owned()),
            retryable: false,
        })
    }
    .await;
    answer(result, StatusCode::OK)
}

/// `purchasesForAppleOrder`: Look Up Order ID on each environment, then the verified purchases.
async fn apple_order_purchases(
    state: &AppState,
    app: &fr_db::notifications::NotificationAppRow,
    order_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<Vec<fr_stores::apple::VerifiedPurchase>>, ActionError> {
    let credentials = apple_credentials(&app.credentials, app.bundle_id.as_deref())
        .map_err(|error| {
            ActionError::Rejected(format!("The App Store rejected the request: {error}"))
        })?
        .ok_or_else(|| {
            ActionError::Invalid(
                "Looking up an App Store order needs the app's In-App Purchase key.".to_owned(),
            )
        })?;
    let Some(gateway) = state.apple_gateway() else {
        return Err(ActionError::Unavailable(
            "The App Store could not be reached: no App Store transport is configured.".to_owned(),
        ));
    };
    let token = app_store_jwt(&credentials, now, &P256Signer).map_err(|error| {
        ActionError::Rejected(format!("The App Store rejected the request: {error}"))
    })?;
    for environment in [AppleEnv::Production, AppleEnv::Sandbox] {
        let response = gateway
            .send(AppleRequest {
                method: AppleMethod::Get,
                url: lookup_order_url(environment, order_id),
                bearer_token: token.clone(),
                body: None,
            })
            .await
            .map_err(|reason| {
                ActionError::Unavailable(format!(
                    "The App Store could not be reached ({reason}). Try again later."
                ))
            })?;
        if !(200..300).contains(&response.status) {
            continue;
        }
        let body: fr_stores::apple::LookupOrderResponse = serde_json::from_str(&response.body)
            .map_err(|_| {
                ActionError::Unavailable(
                    "The App Store answered with a body this server cannot read.".to_owned(),
                )
            })?;
        let Some(transactions) = body.signed_transactions else {
            continue;
        };
        if body.status != Some(0) || transactions.is_empty() {
            continue;
        }
        let options = AppleJwsOptions::new(now);
        let store = if app.app_type == "mac_app_store" {
            Store::MacAppStore
        } else {
            Store::AppStore
        };
        let mut verified: Vec<fr_stores::apple::VerifiedPurchase> = Vec::new();
        let mut chains: Vec<String> = Vec::new();
        let mut ids: Vec<String> = Vec::new();
        let mut parsed: Vec<AppleTransaction> = Vec::new();
        for signed in &transactions {
            let Ok(transaction) =
                fr_stores::apple::verify_apple_jws::<AppleTransaction>(signed, &options)
            else {
                continue;
            };
            chains.push(transaction.original_transaction_id().to_owned());
            ids.push(transaction.transaction_id().to_owned());
            parsed.push(transaction);
        }
        for transaction in &parsed {
            let map_options = MapOptions {
                store,
                renewal: None,
                detected_at: now,
                previous: None,
                overrides: Default::default(),
            };
            if let Ok(purchase) = fr_stores::apple::from_transaction(transaction, &map_options) {
                verified.push(purchase);
            }
        }
        verified.retain(|purchase| match purchase {
            fr_stores::apple::VerifiedPurchase::Subscription(subscription) => {
                chains.contains(&subscription.store_key)
            }
            fr_stores::apple::VerifiedPurchase::NonSubscription(purchase) => {
                ids.contains(&purchase.store_transaction_id)
            }
        });
        if !verified.is_empty() {
            return Ok(Some(verified));
        }
    }
    Ok(None)
}

/// `purchaseForGoogleOrder`: orders.batchGet, then the subscription or the product behind it.
async fn google_order_purchases(
    state: &AppState,
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    order_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<Vec<fr_stores::apple::VerifiedPurchase>>, ActionError> {
    let reader = play_reader(state, app, "Google Play").await?;
    let api = reader.api();
    let auth = reader.auth();
    let orders = api
        .batch_get_orders(auth, &[order_id.to_owned()])
        .await
        .map_err(|error| google_failure(error, "Google Play"))?;
    let order = orders
        .iter()
        .find(|order| order.order_id == order_id)
        .or_else(|| {
            orders.iter().find(|order| {
                !order.order_id.is_empty()
                    && base_order_id(&order.order_id) == base_order_id(order_id)
            })
        });
    let Some(order) = order else {
        return Ok(None);
    };
    let Some(token) = order.purchase_token.clone() else {
        return Ok(None);
    };
    let line = order.line_items.as_ref().and_then(|items| items.first());
    let product_id = line.and_then(|line| line.product_id.clone());
    let catalog = google_catalog(client, &app.project_id).await?;
    let kind = match line {
        Some(line) if line.subscription_details.is_some() => "subscription",
        Some(line) if line.one_time_purchase_details.is_some() => "one_time",
        _ => match product_id
            .as_ref()
            .and_then(|product_id| catalog.product_type(product_id))
        {
            Some("subscription") => "subscription",
            Some(_) => "one_time",
            None => "unknown",
        },
    };
    if kind != "one_time" {
        match api.get_subscription_v2(auth, &token).await {
            Ok(subscription) => {
                let context = MapContext {
                    catalog: &catalog,
                    now,
                    posted: None,
                };
                match map_subscription(&subscription, &token, context) {
                    Ok(mut purchase) => {
                        // `verifySubscription`: an upgrade or downgrade ends the replaced chain
                        // now (PRODUCT_CHANGE), where Google says it ended.
                        if let Some(old_token) = purchase.replaces_store_key.clone() {
                            purchase.replaced_expires_date =
                                crate::google_notifications::replaced_expiry(&reader, &old_token)
                                    .await
                                    .map_err(|error| google_failure(error, "Google Play"))?;
                        }
                        return Ok(Some(vec![for_apply(
                            fr_stores::google::VerifiedPurchase::Subscription(purchase),
                        )]));
                    }
                    Err(_) if kind == "subscription" => {
                        return Err(ActionError::Rejected(
                            "Google Play did not return the order's subscription.".to_owned(),
                        ));
                    }
                    Err(_) => {}
                }
            }
            Err(error) if kind == "subscription" => {
                return Err(google_failure(error, "Google Play"));
            }
            Err(_) => {}
        }
    }
    let Some(product_id) = product_id else {
        return Ok(None);
    };
    let product = api
        .get_product(auth, &product_id, &token)
        .await
        .map_err(|error| google_failure(error, "Google Play"))?;
    let context = MapContext {
        catalog: &catalog,
        now,
        posted: None,
    };
    Ok(Some(vec![for_apply(
        fr_stores::google::VerifiedPurchase::NonSubscription(map_product(
            &product,
            &product_id,
            &token,
            context,
        )),
    )]))
}

/// The purchase pipeline (`applyPurchases`) stores the App Store-shaped verified purchase; a Google
/// purchase maps onto it field for field.
fn for_apply(purchase: fr_stores::google::VerifiedPurchase) -> fr_stores::apple::VerifiedPurchase {
    match purchase {
        fr_stores::google::VerifiedPurchase::NonSubscription(one) => {
            fr_stores::apple::VerifiedPurchase::NonSubscription(fr_stores::apple::VerifiedOneTime {
                store: one.store,
                product_identifier: one.product_identifier,
                store_transaction_id: one.store_transaction_id,
                is_sandbox: one.is_sandbox,
                is_consumable: one.is_consumable,
                purchase_date: one.purchase_date,
                refunded_at: one.refunded_at,
                price: one.price,
                country_code: one.country_code,
                app_account_token: None,
                revocation_reason: None,
            })
        }
        fr_stores::google::VerifiedPurchase::Subscription(subscription) => {
            let store_key = subscription.store_key.clone();
            fr_stores::apple::VerifiedPurchase::Subscription(
                fr_stores::apple::VerifiedSubscription {
                    store: subscription.store,
                    store_key: subscription.store_key,
                    product_identifier: subscription.product_identifier,
                    product_plan_identifier: subscription.product_plan_identifier,
                    is_sandbox: subscription.is_sandbox,
                    purchase_date: subscription.purchase_date,
                    original_purchase_date: subscription.original_purchase_date,
                    expires_date: subscription.expires_date,
                    period_type: subscription.period_type,
                    ownership_type: OwnershipType::Purchased,
                    unsubscribe_detected_at: subscription.unsubscribe_detected_at,
                    billing_issues_detected_at: subscription.billing_issues_detected_at,
                    grace_period_expires_date: subscription.grace_period_expires_date,
                    refunded_at: subscription.refunded_at,
                    store_transaction_id: subscription.store_transaction_id,
                    original_transaction_id: subscription
                        .original_transaction_id
                        .unwrap_or(store_key),
                    price: subscription.price,
                    country_code: subscription.country_code,
                    auto_renew_product_id: subscription.auto_renew_product_id,
                    price_increase_status: match subscription.price_increase_status {
                        Some(status) => Reported::Present(status),
                        None => Reported::Unstated,
                    },
                    cancel_reason: match subscription.cancel_reason {
                        Some(reason) => Reported::Present(reason),
                        None => Reported::Unstated,
                    },
                    offer_type: None,
                    offer_id: subscription.offer_id,
                    eligible_win_back_offer_ids: Reported::Unstated,
                    app_account_token: None,
                    revocation_reason: None,
                    replaces_store_key: subscription.replaces_store_key,
                    replaced_expires_date: subscription.replaced_expires_date,
                    auto_resume_date: None,
                    chain_transaction_ids: Vec::new(),
                    replaced_order_ids: Vec::new(),
                    plan_and_offer_unstated: false,
                },
            )
        }
    }
}

/// The catalog a Play mapping reads: product types and durations.
async fn google_catalog(
    client: &fr_db::Client,
    project_id: &str,
) -> Result<CatalogMap, ActionError> {
    let products = fr_db::catalog_v2::products(client, project_id, None)
        .await
        .map_err(internal)?;
    let mut catalog = CatalogMap::new();
    for product in products {
        catalog = catalog.with_product(
            product.store_identifier,
            product.product_type,
            product.duration.as_deref(),
        );
    }
    Ok(catalog)
}

// ---- Test purchases ----------------------------------------------------------------------------

/// `TestPurchase` (`routes/v2/extensions.ts`).
const TEST_SCENARIOS: [&str; 8] = [
    "purchase",
    "trial",
    "trial_conversion",
    "renewal",
    "cancel",
    "billing_issue",
    "refund",
    "expire",
];

/// `addDuration`: an ISO 8601 period added (calendar months and years, like JavaScript's `Date`).
fn add_duration(date: DateTime<Utc>, iso: &str, times: i64) -> Option<DateTime<Utc>> {
    fr_stores::google::map::add_duration(date, iso, times)
}

/// One step of a Test Store scenario (`testStoreScenario`).
#[derive(Clone)]
struct ScenarioStep {
    at: DateTime<Utc>,
    purchase: fr_stores::apple::VerifiedPurchase,
}

/// `testStoreScenario`: the purchase history the store would have reported, one state per step.
#[allow(clippy::too_many_arguments)]
fn test_store_scenario(
    scenario: &str,
    token: &str,
    product_id: &str,
    product_type: &str,
    duration: Option<&str>,
    start: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    price: Option<Price>,
    country_code: Option<&str>,
) -> Result<Vec<ScenarioStep>, String> {
    let one_time = product_type != "subscription";
    if one_time && scenario != "purchase" && scenario != "refund" {
        return Err(format!(
            "The {scenario} scenario needs a subscription product."
        ));
    }
    let duration = duration.unwrap_or("P1M");
    let default_start = match scenario {
        "trial_conversion" => add_duration(now, "P7D", -1).ok_or("bad duration")?,
        "renewal" | "billing_issue" | "expire" => {
            add_duration(now, duration, -1).ok_or("bad duration")?
        }
        _ => now,
    };
    let start = start.unwrap_or(default_start);
    if start > now {
        return Err("The scenario cannot start in the future.".to_owned());
    }
    if one_time {
        let purchase = fr_stores::apple::VerifiedPurchase::NonSubscription(
            fr_stores::apple::VerifiedOneTime {
                store: Store::TestStore,
                product_identifier: product_id.to_owned(),
                store_transaction_id: token.to_owned(),
                is_sandbox: true,
                is_consumable: product_type == "consumable",
                purchase_date: start,
                refunded_at: None,
                price: price.clone(),
                country_code: country_code.map(str::to_owned),
                app_account_token: None,
                revocation_reason: None,
            },
        );
        if scenario == "refund" {
            let refunded = match &purchase {
                fr_stores::apple::VerifiedPurchase::NonSubscription(one) => {
                    let mut one = one.clone();
                    one.refunded_at = Some(now);
                    fr_stores::apple::VerifiedPurchase::NonSubscription(one)
                }
                other => other.clone(),
            };
            return Ok(vec![
                ScenarioStep {
                    at: start,
                    purchase,
                },
                ScenarioStep {
                    at: now,
                    purchase: refunded,
                },
            ]);
        }
        return Ok(vec![ScenarioStep {
            at: start,
            purchase,
        }]);
    }

    let store_transaction = |n: i64| {
        if n == 0 {
            token.to_owned()
        } else {
            format!("{token}..{n}")
        }
    };
    let period = |from: DateTime<Utc>, n: i64, trial: bool| -> Result<ScenarioStep, String> {
        let expires =
            add_duration(from, if trial { "P7D" } else { duration }, 1).ok_or("bad duration")?;
        Ok(ScenarioStep {
            at: from,
            purchase: fr_stores::apple::VerifiedPurchase::Subscription(
                fr_stores::apple::VerifiedSubscription {
                    store: Store::TestStore,
                    store_key: token.to_owned(),
                    product_identifier: product_id.to_owned(),
                    product_plan_identifier: None,
                    is_sandbox: true,
                    purchase_date: from,
                    original_purchase_date: start,
                    expires_date: Some(expires),
                    period_type: if trial {
                        PeriodType::Trial
                    } else {
                        PeriodType::Normal
                    },
                    ownership_type: OwnershipType::Purchased,
                    unsubscribe_detected_at: None,
                    billing_issues_detected_at: None,
                    grace_period_expires_date: None,
                    refunded_at: None,
                    store_transaction_id: store_transaction(n),
                    original_transaction_id: token.to_owned(),
                    price: if trial {
                        price.as_ref().map(|price| Price {
                            amount: 0.0,
                            currency: price.currency.clone(),
                            tax: None,
                        })
                    } else {
                        price.clone()
                    },
                    country_code: country_code.map(str::to_owned),
                    auto_renew_product_id: None,
                    price_increase_status: Reported::Unstated,
                    cancel_reason: Reported::Unstated,
                    offer_type: None,
                    offer_id: None,
                    eligible_win_back_offer_ids: Reported::Unstated,
                    app_account_token: None,
                    revocation_reason: None,
                    replaces_store_key: None,
                    replaced_expires_date: None,
                    auto_resume_date: None,
                    chain_transaction_ids: Vec::new(),
                    replaced_order_ids: Vec::new(),
                    plan_and_offer_unstated: false,
                },
            ),
        })
    };

    let mut steps: Vec<ScenarioStep> = Vec::new();
    let first = period(start, 0, false)?;
    let first_expires = subscription_expires(&first);
    if scenario == "trial" || scenario == "trial_conversion" {
        let trial = period(start, 0, true)?;
        let trial_expires = subscription_expires(&trial);
        steps.push(trial);
        if scenario == "trial" {
            return Ok(steps);
        }
        let Some(trial_expires) = trial_expires else {
            return Ok(steps);
        };
        if trial_expires > now {
            return Err(
                "trial_conversion needs offset_days of at least 7 (the trial lasts a week)."
                    .to_owned(),
            );
        }
        let mut current = period(trial_expires, 1, false)?;
        steps.push(current.clone());
        while let Some(expires) = subscription_expires(&current) {
            if expires > now {
                break;
            }
            let n = steps.len() as i64;
            let next = period(expires, n, false)?;
            steps.push(next.clone());
            current = next;
        }
        return Ok(steps);
    }

    steps.push(first.clone());
    if scenario == "purchase" {
        return Ok(steps);
    }

    if scenario == "expire" {
        let mut off = first;
        set_unsubscribe(&mut off, Some(start));
        steps.push(ScenarioStep {
            at: start,
            purchase: off.purchase.clone(),
        });
        let end = match first_expires {
            Some(expires) if expires <= now => expires,
            _ => now,
        };
        set_expires(&mut off, Some(end));
        steps.push(ScenarioStep {
            at: end,
            purchase: off.purchase,
        });
        return Ok(steps);
    }

    if scenario == "billing_issue" {
        let Some(mut current_expires) = first_expires else {
            return Ok(steps);
        };
        if current_expires > now {
            return Err(
                "billing_issue needs offset_days of at least one period (the charge fails at a period end)."
                    .to_owned(),
            );
        }
        let mut current = first.clone();
        let mut n = 1;
        while let Some(next_expiry) = add_duration(current_expires, duration, 1) {
            if next_expiry > now {
                break;
            }
            let step = period(current_expires, n, false)?;
            steps.push(step.clone());
            current = step;
            current_expires = next_expiry;
            n += 1;
        }
        let failed_at = current_expires;
        let mut failed = current;
        set_billing_issue(&mut failed, Some(failed_at));
        set_unsubscribe(&mut failed, Some(failed_at));
        set_grace(&mut failed, add_duration(failed_at, "P7D", 1));
        steps.push(ScenarioStep {
            at: failed_at,
            purchase: failed.purchase,
        });
        return Ok(steps);
    }

    // renewal, cancel and refund renew until now.
    let mut current = first;
    while let Some(expires) = subscription_expires(&current) {
        if expires > now {
            break;
        }
        let n = steps.len() as i64;
        let next = period(expires, n, false)?;
        steps.push(next.clone());
        current = next;
    }
    if scenario == "renewal" {
        if steps.len() < 2 {
            return Err("renewal needs offset_days of at least one period.".to_owned());
        }
        return Ok(steps);
    }
    if scenario == "cancel" {
        let mut cancelled = current;
        set_unsubscribe(&mut cancelled, Some(now));
        steps.push(ScenarioStep {
            at: now,
            purchase: cancelled.purchase,
        });
        return Ok(steps);
    }
    let mut refunded = current;
    set_refunded(&mut refunded, Some(now));
    steps.push(ScenarioStep {
        at: now,
        purchase: refunded.purchase,
    });
    Ok(steps)
}

fn subscription_expires(step: &ScenarioStep) -> Option<DateTime<Utc>> {
    match &step.purchase {
        fr_stores::apple::VerifiedPurchase::Subscription(subscription) => subscription.expires_date,
        _ => None,
    }
}

fn with_subscription(
    step: &mut ScenarioStep,
    change: impl FnOnce(&mut fr_stores::apple::VerifiedSubscription),
) {
    if let fr_stores::apple::VerifiedPurchase::Subscription(subscription) = &mut step.purchase {
        change(subscription);
    }
}

fn set_unsubscribe(step: &mut ScenarioStep, at: Option<DateTime<Utc>>) {
    with_subscription(step, |subscription| {
        subscription.unsubscribe_detected_at = at
    });
}

fn set_expires(step: &mut ScenarioStep, at: Option<DateTime<Utc>>) {
    with_subscription(step, |subscription| subscription.expires_date = at);
}

fn set_billing_issue(step: &mut ScenarioStep, at: Option<DateTime<Utc>>) {
    with_subscription(step, |subscription| {
        subscription.billing_issues_detected_at = at
    });
}

fn set_grace(step: &mut ScenarioStep, at: Option<DateTime<Utc>>) {
    with_subscription(step, |subscription| {
        subscription.grace_period_expires_date = at
    });
}

fn set_refunded(step: &mut ScenarioStep, at: Option<DateTime<Utc>>) {
    with_subscription(step, |subscription| subscription.refunded_at = at);
}

async fn test_purchases(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let result = async {
        let mut client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:purchases:read_write",
        )
        .await?;
        let object = body_object(&body)?;
        let app_user_id = required_bounded(&object, "app_user_id", 100)?;
        let product_id = required_bounded(&object, "product_id", 100_000)?;
        let apps = fr_db::catalog_v2::apps(&client, &project_id).await?;
        let test_apps: Vec<_> = apps
            .iter()
            .filter(|app| app.app_type == "test_store")
            .collect();
        let app = match object.get("app_id") {
            None => test_apps.first().copied(),
            Some(Value::String(app_id)) => test_apps.iter().find(|app| &app.id == app_id).copied(),
            Some(other) => return Err(crate::web::type_error(other, "string", "app_id")),
        };
        let Some(app) = app else {
            return Err(V2Error::param(
                if object.contains_key("app_id") {
                    "app_id does not match a Test Store app in this project."
                } else {
                    "This project has no Test Store app."
                },
                "app_id",
            ));
        };
        let products = fr_db::catalog_v2::products(&client, &project_id, None).await?;
        let product = products
            .iter()
            .find(|product| {
                product.app_id == app.id
                    && (product.id == product_id || product.store_identifier == product_id)
            })
            .ok_or_else(|| {
                V2Error::param(
                    "product_id does not match a product of the Test Store app.",
                    "product_id",
                )
            })?;
        let now = v2::request_now(&state);
        let purchased_at = match object.get("purchased_at") {
            None => None,
            Some(_) => Some(required_int(&object, "purchased_at")?),
        };
        let offset_days = match object.get("offset_days") {
            None => None,
            Some(_) => Some(required_int(&object, "offset_days")?),
        };
        if purchased_at.is_some() && offset_days.is_some() {
            return Err(V2Error::param(
                "Send purchased_at or offset_days, not both.",
                "offset_days",
            ));
        }
        let offset = match offset_days {
            None => None,
            Some(days) if (0..=730).contains(&days) => Some(days),
            Some(_) => {
                return Err(V2Error::param(
                    "Number must be less than or equal to 730",
                    "offset_days",
                ));
            }
        };
        let start = purchased_at
            .and_then(DateTime::from_timestamp_millis)
            .or_else(|| offset.map(|days| now - chrono::Duration::days(days)));
        let scenario = match object.get("scenario") {
            None => "purchase".to_owned(),
            Some(Value::String(scenario)) if TEST_SCENARIOS.contains(&scenario.as_str()) => {
                scenario.clone()
            }
            Some(Value::String(_)) => {
                return Err(crate::v2::zod_issue(
                    "scenario",
                    format!(
                        "Invalid enum value. Expected {}, received",
                        TEST_SCENARIOS
                            .iter()
                            .map(|value| format!("'{value}'"))
                            .collect::<Vec<_>>()
                            .join(" | ")
                    ),
                ));
            }
            Some(other) => return Err(crate::web::type_error(other, "string", "scenario")),
        };
        let token = format!(
            "test_{}_{}",
            start.unwrap_or(now).timestamp_millis(),
            uuid_v4()
        );
        let price = match object.get("price") {
            None => None,
            Some(Value::Number(number)) => {
                let amount = number.as_f64().unwrap_or(0.0);
                if amount < 0.0 {
                    return Err(V2Error::param(
                        "Number must be greater than or equal to 0",
                        "price",
                    ));
                }
                let currency = match object.get("currency") {
                    Some(Value::String(currency)) => currency.to_uppercase(),
                    None => "USD".to_owned(),
                    Some(other) => return Err(crate::web::type_error(other, "string", "currency")),
                };
                Some(Price {
                    amount,
                    currency,
                    tax: None,
                })
            }
            Some(other) => return Err(crate::web::type_error(other, "number", "price")),
        };
        let country_code = match object.get("country_code") {
            None => None,
            Some(Value::String(code))
                if code.len() == 2 && code.chars().all(|c| c.is_ascii_uppercase()) =>
            {
                Some(code.clone())
            }
            Some(_) => {
                return Err(crate::v2::zod_issue("country_code", "Invalid"));
            }
        };
        let steps = test_store_scenario(
            &scenario,
            &token,
            &product.store_identifier,
            &product.product_type,
            product.duration.as_deref(),
            start,
            now,
            price,
            country_code.as_deref(),
        )
        .map_err(|message| {
            V2Error::param(
                message,
                if start.is_some_and(|start| start > now) {
                    "purchased_at"
                } else {
                    "scenario"
                },
            )
        })?;
        let presented_offering_id = match object.get("presented_offering_id") {
            None => None,
            Some(Value::String(id)) => Some(id.clone()),
            Some(other) => {
                return Err(crate::web::type_error(
                    other,
                    "string",
                    "presented_offering_id",
                ));
            }
        };
        let (customer, created) =
            fr_db::models::get_or_create_customer(&client, &project_id, &app_user_id, now).await?;
        let mut owner = customer.clone();
        for (index, step) in steps.iter().enumerate() {
            let context = crate::receipts::ApplyContext {
                project_id: project_id.clone(),
                app_id: Some(app.id.clone()),
                app_user_id: app_user_id.clone(),
                now: step.at,
                presented_offering_id: presented_offering_id.clone(),
                customer_created: index == 0 && created,
                from_device: index == 0,
            };
            owner = crate::receipts::apply_purchases(
                &mut client,
                owner,
                std::slice::from_ref(&step.purchase),
                &context,
            )
            .await
            .map_err(|error| V2Error::internal(format!("{error:?}")))?;
        }
        let subscriptions =
            fr_db::customers::subscriptions_for_customer(&client, &project_id, &owner.id, None)
                .await?;
        let chain = subscriptions
            .iter()
            .find(|row| row.store == "test_store" && row.store_key == token);
        let purchases =
            fr_db::customers::non_subscriptions_for_customer(&client, &project_id, &owner.id, None)
                .await?;
        let one = purchases
            .iter()
            .find(|row| row.store == "test_store" && row.store_transaction_id == token);
        let mut recorded: Vec<String> = Vec::new();
        let events = fr_db::customers::customer_events(
            &client,
            &project_id,
            &owner.id,
            &fr_db::customers::EventFilter {
                environment: None,
                include_types: &[],
                exclude_types: &[],
            },
            1_000,
            None,
        )
        .await?
        .unwrap_or_default();
        for event in events.iter().rev() {
            let original = event
                .payload
                .get("event")
                .and_then(|event| event.get("original_transaction_id"))
                .and_then(Value::as_str);
            if original == Some(token.as_str()) {
                recorded.push(event.event_type.clone());
            }
        }
        let owner = fr_db::customers::customer_by_id(&client, &project_id, &owner.id)
            .await?
            .ok_or_else(|| v2::not_found("Customer"))?;
        let now = v2::request_now(&state);
        let customer_value = detail(&client, &project_id, &owner, now).await?;
        let subscription_value = match chain {
            Some(row) => Some(
                crate::customers::subscription_value(&client, &project_id, &owner, row, now)
                    .await?,
            ),
            None => None,
        };
        let purchase_value = match one {
            Some(row) => {
                Some(crate::customers::purchase_value(&client, &project_id, &owner, row).await?)
            }
            None => None,
        };
        drop(client);
        Ok(json!({
            "object": "test_purchase",
            "scenario": scenario,
            "store_transaction_id": token,
            "event_types": recorded,
            "customer": customer_value,
            "subscription": subscription_value,
            "purchase": purchase_value,
        }))
    }
    .await;
    answer(result, StatusCode::CREATED)
}
