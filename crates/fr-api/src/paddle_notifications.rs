//! `POST /v1/notifications/paddle/{app_id}`: Paddle Billing webhooks (a notification destination in
//! the developer's Paddle account).
//!
//! Sources: `apps/server/src/stores/paddle/{notifications,signature,sync,map}.ts`, the route wiring
//! of `apps/server/src/routes/notifications.ts`, and `apps/server/src/stores/rejected.ts`. The pure
//! decisions live in `fr-stores`: [`fr_stores::paddle::verify_paddle_signature`],
//! [`fr_stores::paddle::parse_event`], [`fr_stores::paddle::route_event`],
//! [`fr_stores::paddle::map_subscription`] and [`fr_stores::paddle::map_one_time`]. Applying a
//! purchase is the same [`crate::receipts::apply_from_store`] pipeline as `POST /v1/receipts`, the
//! App Store and Play notifications.
//!
//! What this route keeps from the TypeScript:
//!
//! - an unknown id, or an app that is not `paddle`, is 404 `{code: 7259, message: "No Paddle app
//!   with this id."}`;
//! - `withStoreSecrets` first: a sealed store credential this server cannot open is 500
//!   (`The app's Paddle credentials could not be opened; Paddle will retry.`), a hint alone reads as
//!   "not configured";
//! - a body without a valid `Paddle-Signature` for `credentials.paddle_webhook_secret`, or with no
//!   saved secret, is a *rejected request*: kept with a random id and `rejected = true`, capped at
//!   30 per (app, IP /64) and 300 per app every 10 minutes (429 past that), answered 400 with the
//!   message, never `apps.last_notification_at`;
//! - a signed body that is not an event is a row of its own (`paddle_{app}_invalid_{uuid}`) and 400;
//! - a simulated event (`ntfsimevt_…`, or no `notification_id`) is acknowledged `simulated` and
//!   moves `apps.last_notification_at`;
//! - an event is one row per `(app, event id)` in `store_notifications` (`paddle_{app}_{event id}`;
//!   the schema has no `paddle_events` table): a redelivery of a processed event is `duplicate`, a
//!   redelivery of a failed one is processed again; `type`, `subtype` and the environment are
//!   recorded with the row, and `apps.last_notification_at` moves only when a known purchase was
//!   applied;
//! - subscriptions are re-read from Paddle (`GET /subscriptions/{id}` + the newest transactions), so
//!   delivery order does not matter; a one-time transaction is re-read as Paddle has it now;
//!   adjustments mark the paid period refunded (`chargeback_reverse` takes it back);
//! - Paddle's own 404/invalid answers are 200 `invalid`, a subscription whose first transaction is
//!   not paid yet is 200 `ignored`, and temporary failures are 500 with the retry body so Paddle
//!   retries.
//!
//! A newly inserted event is forwarded to `apps.notification_forward_url` after the answer
//! (`forwardStoreNotification`, [`crate::store_forward`]) with its `paddle-signature`.
//!
//! A paused subscription's `scheduled_change.resume_at` is its auto-resume date: the first pause
//! records SUBSCRIPTION_PAUSED.
//!
//! Gaps (for `prd/rust-migration/EVIDENCE.md`): `deps.kick()` event delivery is not wired; credential failures
//! (`recordCredentialFailure`) are not recorded; FullRevenue's own receipt path for Paddle tokens
//! (`stores/paddle/index.ts`) is a different block.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use fr_core::js::truncate_utf16;
use fr_core::types::Price;
use fr_stores::apple::{VerifiedOneTime, VerifiedPurchase};
use fr_stores::paddle::{
    EventRoute, MapContext, MapError, OneTimeContext, PADDLE_TOLERANCE_SECONDS, PaddleAdjustment,
    PaddleApiError, PaddleEnv, PaddleErrorKind, PaddleEvent, PaddleSignatureError,
    PaddleTransaction, StoredChain, StoredPeriod, SyncResult, SyncStatus, app_user_id_for, date,
    is_simulated, map_one_time, map_subscription, merge_snapshot, object_id, paddle_env_of,
    paddle_key_of, parse_event, route_event, tracks_new_purchases, verify_paddle_signature,
};
use serde_json::{Value, json};

use crate::deferred::Deferred;
use crate::error::{BAD_REQUEST, NOT_FOUND, STORE_PROBLEM};
use crate::paddle_client::{PaddleFailure, PaddleReader};
use crate::{AppState, receipts, rejected};

/// The store string of every `store_notifications` row here.
const STORE: &str = "paddle";
/// `withStoreSecrets` failed: the app's sealed store credentials could not be opened.
const SEALED_CREDENTIALS_MESSAGE: &str =
    "The app's Paddle credentials could not be opened; Paddle will retry.";
/// The no-secret rejection's message (`notifications.ts`).
const NO_SECRET_MESSAGE: &str = "Save the notification destination's secret key (pdl_ntfset_…) in the app's settings, or use Apply in Paddle.";
/// A body signed with the destination's secret that is not an event.
const NOT_AN_EVENT_MESSAGE: &str = "The body is not a Paddle event.";
/// The 500 body: Paddle retries a non-200 delivery.
const TEMPORARY_MESSAGE: &str = "Temporary failure; Paddle will retry.";

/// The Paddle notification route this module owns.
pub(crate) fn routes() -> Router<AppState> {
    Router::new().route(
        "/v1/notifications/paddle/{app_id}",
        post(paddle_notification),
    )
}

async fn paddle_notification(
    state: State<AppState>,
    app_id: Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let deferred = Deferred::default();
    let mut response = handle_paddle_notification(state, app_id, headers, body, &deferred).await;
    deferred.attach(&mut response);
    response
}

async fn handle_paddle_notification(
    State(state): State<AppState>,
    Path(app_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
    deferred: &Deferred,
) -> Response {
    let now = state.now();
    let Some(database_url) = state.database_url() else {
        return store_problem(TEMPORARY_MESSAGE);
    };
    let mut client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("paddle notification: connect failed: {error}");
            return store_problem(TEMPORARY_MESSAGE);
        }
    };
    let app = match fr_db::notifications::notification_app(&client, &app_id).await {
        Ok(app) => app,
        Err(error) => {
            eprintln!("paddle notification: reading the app failed: {error}");
            return store_problem(TEMPORARY_MESSAGE);
        }
    };
    let Some(app) = app.filter(|app| app.app_type == STORE) else {
        return not_found("No Paddle app with this id.");
    };
    // `withStoreSecrets`: a sealed key this server cannot open is a server problem, answered 500 so
    // Paddle retries.
    let app = match crate::store_secrets::with_store_secrets(&state, app) {
        Ok(app) => app,
        Err(error) => {
            eprintln!("Paddle event for {app_id}: {error}");
            return store_problem(SEALED_CREDENTIALS_MESSAGE);
        }
    };
    let raw = String::from_utf8_lossy(&body).into_owned();
    let event = parse_event(&raw);
    let object = event.as_ref().and_then(object_id);
    let signature = headers
        .get("paddle-signature")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);

    // A body without a valid signature is a rejected request: logged under an id of its own, so an
    // unsigned body can never take a real event's id and never becomes part of the app's status.
    let secret = app
        .credentials
        .get("paddle_webhook_secret")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|secret| !secret.is_empty())
        .map(str::to_owned);
    let Some(secret) = secret else {
        return reject(
            &client,
            &app,
            &raw,
            "rejected: no notification secret key is saved for this app".to_owned(),
            NO_SECRET_MESSAGE,
            event.as_ref().map(|event| event.event_type.as_str()),
            object.as_deref(),
            &headers,
            now,
        )
        .await;
    };
    // Over the raw body, before anything is parsed into state.
    if let Err(error) = verify_paddle_signature(
        &raw,
        signature.as_deref(),
        &secret,
        now,
        PADDLE_TOLERANCE_SECONDS,
    ) {
        let message = paddle_signature_message(&error);
        return reject(
            &client,
            &app,
            &raw,
            format!("rejected: {message}"),
            &message,
            event.as_ref().map(|event| event.event_type.as_str()),
            object.as_deref(),
            &headers,
            now,
        )
        .await;
    }
    let Some(event) = event else {
        // Signed with the destination's secret but not an event: a real failure of this endpoint.
        let id = format!("paddle_{}_invalid_{}", app.id, rejected::random_hex_32());
        if let Err(error) = fr_db::notifications::insert_invalid_paddle(
            &client,
            &fr_db::notifications::InvalidPaddleNotification {
                id: &id,
                project_id: &app.project_id,
                app_id: &app.id,
                store: STORE,
                body: &truncate_utf16(&raw, 64_000),
                error: NOT_AN_EVENT_MESSAGE,
                received_at: now,
            },
        )
        .await
        {
            eprintln!("paddle notification: storing an invalid body failed: {error}");
            return store_problem(TEMPORARY_MESSAGE);
        }
        return bad_request(NOT_AN_EVENT_MESSAGE);
    };

    let environment = environment_of(&app.credentials);
    // One row per `(app, event id)`: Paddle's redelivery finds the processed row.
    let id = format!("paddle_{}_{}", app.id, event.event_id);
    match fr_db::notifications::record_paddle(
        &client,
        &fr_db::notifications::NewPaddleNotification {
            id: &id,
            project_id: &app.project_id,
            app_id: &app.id,
            store: STORE,
            event_type: &event.event_type,
            subtype: object.as_deref(),
            environment,
            body: &raw,
            received_at: now,
        },
    )
    .await
    {
        Ok(fr_db::notifications::Recorded::AlreadyProcessed) => {
            return (StatusCode::OK, Json(json!({ "status": "duplicate" }))).into_response();
        }
        Ok(fr_db::notifications::Recorded::Inserted) => {
            // Only an event this delivery inserted is forwarded (`inserted.length`).
            if let Some(url) = app.notification_forward_url.as_deref() {
                crate::store_forward::forward_store_notification(
                    &state,
                    deferred,
                    crate::store_forward::StoreForward {
                        url,
                        notification_id: &id,
                        raw: &raw,
                        headers: signature
                            .iter()
                            .map(|signature| ("paddle-signature", signature.clone()))
                            .collect(),
                    },
                );
            }
        }
        Ok(fr_db::notifications::Recorded::Retried) => {}
        Err(error) => {
            eprintln!("paddle event {id}: storing it failed: {error}");
            return store_problem(TEMPORARY_MESSAGE);
        }
    }

    // Simulated events prove the URL and the secret work but name no real purchase.
    if is_simulated(&event) {
        finish(&client, &id, now).await;
        if let Err(error) =
            fr_db::notifications::touch_app_last_notification(&client, &app.id, now).await
        {
            eprintln!("paddle event {id}: updating last_notification_at failed: {error}");
            return store_problem(TEMPORARY_MESSAGE);
        }
        return (StatusCode::OK, Json(json!({ "status": "simulated" }))).into_response();
    }

    match handle_event(&state, &mut client, &app, &event, now).await {
        Ok(result) => {
            finish(&client, &id, now).await;
            if result.status == SyncStatus::Processed
                && let Err(error) =
                    fr_db::notifications::touch_app_last_notification(&client, &app.id, now).await
            {
                eprintln!("paddle event {id}: updating last_notification_at failed: {error}");
                return store_problem(TEMPORARY_MESSAGE);
            }
            (
                StatusCode::OK,
                Json(json!({ "status": result.status.as_str() })),
            )
                .into_response()
        }
        Err(failure) => record_failure(&client, &id, failure, now).await,
    }
}

/// `finish({ processedAt, error: null })`.
async fn finish(client: &fr_db::Client, id: &str, now: DateTime<Utc>) {
    if let Err(error) = fr_db::notifications::finish_paddle(client, id, now).await {
        eprintln!("paddle event {id}: marking processed failed: {error}");
    }
}

/// `sandbox` or `production`, from the key's prefix else `paddle_is_sandbox`.
fn environment_of(credentials: &Value) -> &'static str {
    let key = paddle_key_of(credentials);
    match paddle_env_of(credentials, key.as_deref()) {
        PaddleEnv::Sandbox => "sandbox",
        PaddleEnv::Live => "production",
    }
}

pub(crate) fn is_sandbox(credentials: &Value) -> bool {
    let key = paddle_key_of(credentials);
    paddle_env_of(credentials, key.as_deref()) == PaddleEnv::Sandbox
}

fn paddle_signature_message(error: &PaddleSignatureError) -> String {
    error.to_string()
}

/// Why applying an event stopped.
#[derive(Debug)]
enum Failure {
    /// Paddle answered; `not_found`/`invalid` are final (200 `invalid`), everything else retries.
    Api(PaddleApiError),
    /// The app has no key this server can use.
    NoKey(String),
    /// `secret_hints` name a key with no opened value (a hint-only row).
    Sealed,
    /// The subscription's first transaction is not paid yet: acknowledged as `ignored`.
    NotYetPaid(String),
    /// Our own failure: 500, Paddle retries.
    Internal(String),
}

impl From<PaddleFailure> for Failure {
    fn from(failure: PaddleFailure) -> Self {
        match failure {
            PaddleFailure::Api(error) => Self::Api(error),
            PaddleFailure::NoKey(message) => Self::NoKey(message),
            PaddleFailure::Sealed => Self::Sealed,
        }
    }
}

impl From<MapError> for Failure {
    fn from(error: MapError) -> Self {
        match error {
            MapError::NotYetPaid => Self::NotYetPaid(error.message()),
            MapError::Api(error) => Self::Api(error),
        }
    }
}

impl From<fr_db::models::QueryError> for Failure {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Internal(error.to_string())
    }
}

/// What a failed event records and answers (the TypeScript's `catch`).
async fn record_failure(
    client: &fr_db::Client,
    id: &str,
    failure: Failure,
    now: DateTime<Utc>,
) -> Response {
    match failure {
        Failure::Api(error) => {
            if error.kind == PaddleErrorKind::NotFound || error.kind == PaddleErrorKind::Invalid {
                finish(client, id, now).await;
                if let Err(error) = fr_db::notifications::set_error(
                    client,
                    id,
                    &format!("Paddle: {}", error.message),
                )
                .await
                {
                    eprintln!("paddle event {id}: storing the failure failed: {error}");
                }
                return (StatusCode::OK, Json(json!({ "status": "invalid" }))).into_response();
            }
            eprintln!("paddle event {id} failed: {error}");
            if let Err(error) = fr_db::notifications::set_error(client, id, &error.message).await {
                eprintln!("paddle event {id}: storing the failure failed: {error}");
            }
            store_problem(TEMPORARY_MESSAGE)
        }
        Failure::NoKey(message) => {
            if let Err(error) = fr_db::notifications::set_error(client, id, &message).await {
                eprintln!("paddle event {id}: storing the failure failed: {error}");
            }
            store_problem(TEMPORARY_MESSAGE)
        }
        Failure::Sealed => {
            if let Err(error) =
                fr_db::notifications::set_error(client, id, SEALED_CREDENTIALS_MESSAGE).await
            {
                eprintln!("paddle event {id}: storing the failure failed: {error}");
            }
            store_problem(TEMPORARY_MESSAGE)
        }
        Failure::NotYetPaid(message) => {
            finish(client, id, now).await;
            if let Err(error) = fr_db::notifications::set_error(client, id, &message).await {
                eprintln!("paddle event {id}: storing the failure failed: {error}");
            }
            (StatusCode::OK, Json(json!({ "status": "ignored" }))).into_response()
        }
        Failure::Internal(cause) => {
            eprintln!("paddle event {id} failed: {cause}");
            if let Err(error) = fr_db::notifications::set_error(client, id, &cause).await {
                eprintln!("paddle event {id}: storing the failure failed: {error}");
            }
            store_problem(TEMPORARY_MESSAGE)
        }
    }
}

// ---- Applying an event -------------------------------------------------------------------------

/// The catalog facts Paddle cannot tell us (`productInfo(appId)`).
pub(crate) struct PaddleCatalog {
    pub(crate) products: Vec<fr_db::catalog::ProductRow>,
}

impl PaddleCatalog {
    async fn load(client: &fr_db::Client, app_id: &str) -> Result<Self, Failure> {
        Ok(Self {
            products: fr_db::catalog::products_for_app(client, app_id).await?,
        })
    }

    fn product(&self, store_id: &str) -> Option<&fr_db::catalog::ProductRow> {
        self.products
            .iter()
            .find(|product| product.store_identifier == store_id)
    }
}

impl fr_stores::paddle::Catalog for PaddleCatalog {
    fn product_type(&self, store_id: &str) -> Option<&str> {
        self.product(store_id)
            .or_else(|| self.product(store_id.split(':').next().unwrap_or(store_id)))
            .map(|product| product.product_type.as_str())
    }

    fn product_duration(&self, store_id: &str) -> Option<&str> {
        self.product(store_id)
            .and_then(|product| product.duration.as_deref())
    }
}

/// The stored chain as `mergeSnapshot` reads it.
pub(crate) fn stored_chain(row: &fr_db::models::SubscriptionRow) -> StoredChain {
    StoredChain {
        store_transaction_id: row.store_transaction_id.clone(),
        purchase_date: row.purchase_date,
        period_type: row
            .period_type
            .parse::<fr_core::PeriodType>()
            .unwrap_or(fr_core::PeriodType::Normal),
        price: row_price(row.price_amount, row.price_currency.as_deref()),
        expires_date: row.expires_date,
        refunded_at: row.refunded_at,
        billing_issues_detected_at: row.billing_issues_detected_at,
        unsubscribe_detected_at: row.unsubscribe_detected_at,
    }
}

/// The stored period a Paddle re-read merges with (`StoredPeriod` in `map.ts`).
fn stored_period(row: &fr_db::models::SubscriptionRow) -> StoredPeriod {
    StoredPeriod {
        store_transaction_id: row.store_transaction_id.clone(),
        purchase_date: row.purchase_date,
        price: row_price(row.price_amount, row.price_currency.as_deref()),
        expires_date: row.expires_date,
    }
}

pub(crate) fn row_price(amount: Option<f64>, currency: Option<&str>) -> Option<Price> {
    match (amount, currency) {
        (Some(amount), Some(currency)) if !currency.is_empty() => Some(Price {
            amount,
            currency: currency.to_owned(),
            tax: None,
        }),
        _ => None,
    }
}

/// `nonSubRowToVerified`, for a store notification that only changes part of the state.
fn one_time_from_row(row: &fr_db::models::NonSubscriptionRow) -> VerifiedOneTime {
    VerifiedOneTime {
        store: fr_core::Store::Paddle,
        product_identifier: row.product_identifier.clone(),
        store_transaction_id: row.store_transaction_id.clone(),
        is_sandbox: row.is_sandbox,
        is_consumable: row.is_consumable,
        purchase_date: row.purchase_date,
        refunded_at: row.refunded_at,
        price: row_price(row.price_amount, row.price_currency.as_deref()),
        country_code: row.country_code.clone(),
        app_account_token: None,
        revocation_reason: None,
    }
}

/// `readSubscription`'s reader: the app's key, or the temporary failure the route answers.
fn reader_for(
    state: &AppState,
    app: &fr_db::notifications::NotificationAppRow,
) -> Result<PaddleReader, Failure> {
    let Some(gateway) = state.paddle_gateway() else {
        return Err(Failure::Api(PaddleApiError::transient(
            "Paddle could not be reached",
        )));
    };
    let catalog = fr_db::catalog_v2::AppCatalogRow {
        id: app.id.clone(),
        project_id: app.project_id.clone(),
        app_type: app.app_type.clone(),
        name: String::new(),
        bundle_id: app.bundle_id.clone(),
        public_key: String::new(),
        credentials: app.credentials.clone(),
        secrets: app.secrets.clone(),
        secret_hints: app.secret_hints.clone(),
        created_at: state.now(),
    };
    PaddleReader::for_app(&catalog, gateway).map_err(Failure::from)
}

/// The subscription's re-read, merged with the stored chain and (for a refund) marked.
#[allow(clippy::too_many_arguments)]
async fn sync_subscription(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    subscription_id: &str,
    custom_data: Option<&Value>,
    refund: Option<&RefundMark>,
    now: DateTime<Utc>,
) -> Result<SyncResult, Failure> {
    let sandbox = is_sandbox(&app.credentials);
    let reader = reader_for(state, app)?;
    let stored = fr_db::purchases::subscription_by_store_key(
        client,
        &app.project_id,
        STORE,
        subscription_id,
    )
    .await?;
    let (subscription, paid, latest) = reader.read_subscription(subscription_id).await?;
    let catalog = PaddleCatalog::load(client, &app.id).await?;
    let stored_values = stored.as_ref().map(stored_period);
    let mapped = map_subscription(
        &subscription,
        &MapContext {
            catalog: &catalog,
            now,
            sandbox,
            paid: paid.as_ref(),
            latest: latest.as_ref(),
            stored: stored_values.as_ref(),
        },
    );
    let mut purchase = match mapped {
        Ok(purchase) => purchase,
        Err(MapError::NotYetPaid) => return Ok(SyncResult::ignored(Some(sandbox))),
        Err(MapError::Api(error)) => return Err(Failure::Api(error)),
    };
    let fresh_expires = purchase.expires_date;
    if let Some(row) = &stored {
        purchase = merge_snapshot(&purchase, &stored_chain(row), now);
    }
    if let Some(refund) =
        refund.filter(|refund| refund.transaction_id == purchase.store_transaction_id)
    {
        if let Some(at) = refund.at {
            let at = stored
                .as_ref()
                .and_then(|row| row.refunded_at)
                .unwrap_or(at);
            purchase.refunded_at = Some(at);
            if let Some(expires) = purchase.expires_date {
                purchase.expires_date = Some(expires.min(at));
            }
            purchase.grace_period_expires_date = None;
        } else {
            // A chargeback reversed: the refund is taken back and access returns to the period's end.
            purchase.refunded_at = None;
            purchase.expires_date = fresh_expires;
        }
    }
    let custom = merged_custom_data(
        custom_data,
        paid.as_ref().and_then(|paid| paid.custom_data.as_ref()),
        subscription.custom_data.as_ref(),
    );
    let track = tracks_new_purchases(&app.credentials);
    let hint = if stored.is_none() && track {
        app_user_id_for(&app.credentials, custom.as_ref())
    } else {
        None
    };
    let applied = receipts::apply_from_store(
        client,
        &app.project_id,
        &app.id,
        &VerifiedPurchase::Subscription(purchase),
        now,
        track,
        hint.as_deref(),
        None,
    )
    .await
    .map_err(|error| Failure::Internal(error.to_string()))?;
    Ok(SyncResult::new(
        if applied {
            SyncStatus::Processed
        } else {
            SyncStatus::UnknownPurchase
        },
        Some(sandbox),
    ))
}

/// `{...opts.customData, ...paid.custom_data, ...sub.custom_data}`: later objects win.
fn merged_custom_data(
    first: Option<&Value>,
    second: Option<&Value>,
    third: Option<&Value>,
) -> Option<Value> {
    let mut merged = serde_json::Map::new();
    for value in [first, second, third].into_iter().flatten() {
        if let Some(object) = value.as_object() {
            for (key, value) in object {
                merged.insert(key.clone(), value.clone());
            }
        }
    }
    (!merged.is_empty()).then_some(Value::Object(merged))
}

/// A paid transaction without a subscription: its one-time purchases.
async fn sync_one_time(
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    transaction: &PaddleTransaction,
    custom_data: Option<&Value>,
    now: DateTime<Utc>,
) -> Result<SyncResult, Failure> {
    let sandbox = is_sandbox(&app.credentials);
    if transaction.status != "completed" && transaction.status != "paid" {
        return Ok(SyncResult::ignored(Some(sandbox)));
    }
    let catalog = PaddleCatalog::load(client, &app.id).await?;
    let track = tracks_new_purchases(&app.credentials);
    let hint = if track {
        app_user_id_for(&app.credentials, custom_data)
    } else {
        None
    };
    let purchases = map_one_time(
        transaction,
        &OneTimeContext {
            catalog: &catalog,
            now,
            sandbox,
        },
    )?;
    let mut applied = false;
    for mut purchase in purchases {
        if let Some(row) = fr_db::purchases::non_subscription_by_store_transaction(
            client,
            &app.project_id,
            STORE,
            &purchase.store_transaction_id,
        )
        .await?
        {
            purchase.purchase_date = row.purchase_date;
            if let Some(price) = row_price(row.price_amount, row.price_currency.as_deref()) {
                purchase.price = Some(price);
            }
            purchase.refunded_at = row.refunded_at;
        }
        applied |= receipts::apply_from_store(
            client,
            &app.project_id,
            &app.id,
            &VerifiedPurchase::NonSubscription(purchase),
            now,
            track,
            hint.as_deref(),
            None,
        )
        .await
        .map_err(|error| Failure::Internal(error.to_string()))?;
    }
    Ok(SyncResult::new(
        if applied {
            SyncStatus::Processed
        } else {
            SyncStatus::UnknownPurchase
        },
        Some(sandbox),
    ))
}

/// `applyAdjustment`: an approved full refund or chargeback marks the transaction refunded, an
/// approved chargeback reversal takes it back. Pending, rejected, partial and credit adjustments
/// change nothing (a partial refund leaves the purchase).
async fn apply_adjustment(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    adjustment: &PaddleAdjustment,
    now: DateTime<Utc>,
) -> Result<SyncResult, Failure> {
    let sandbox = is_sandbox(&app.credentials);
    if adjustment.status != "approved" {
        return Ok(SyncResult::ignored(Some(sandbox)));
    }
    let reverse = adjustment.action == "chargeback_reverse";
    let full_refund = (adjustment.action == "refund" || adjustment.action == "chargeback")
        && adjustment.adjustment_type.as_deref() != Some("partial");
    if !reverse && !full_refund {
        return Ok(SyncResult::ignored(Some(sandbox)));
    }
    let at = if reverse {
        None
    } else {
        Some(
            date(adjustment.updated_at.as_deref())
                .or_else(|| date(adjustment.created_at.as_deref()))
                .unwrap_or(now)
                .min(now),
        )
    };
    if let Some(subscription_id) = adjustment
        .subscription_id
        .as_deref()
        .filter(|id| !id.is_empty())
    {
        let refund = RefundMark {
            transaction_id: adjustment.transaction_id.clone(),
            at,
        };
        return sync_subscription(
            state,
            client,
            app,
            subscription_id,
            None,
            Some(&refund),
            now,
        )
        .await;
    }
    // One-time purchases: the transaction id (and `{txn}:{n}` for further items).
    let reader = reader_for(state, app)?;
    let transaction = reader.transaction(&adjustment.transaction_id).await?;
    let mut applied = false;
    for index in 0..transaction.items.len().max(1) {
        let key = if index == 0 {
            transaction.id.clone()
        } else {
            format!("{}:{}", transaction.id, index)
        };
        let Some(row) = fr_db::purchases::non_subscription_by_store_transaction(
            client,
            &app.project_id,
            STORE,
            &key,
        )
        .await?
        else {
            continue;
        };
        let mut purchase = one_time_from_row(&row);
        purchase.refunded_at = if reverse {
            None
        } else {
            row.refunded_at.or(at)
        };
        receipts::apply_from_store(
            client,
            &app.project_id,
            &app.id,
            &VerifiedPurchase::NonSubscription(purchase),
            now,
            false,
            None,
            None,
        )
        .await
        .map_err(|error| Failure::Internal(error.to_string()))?;
        applied = true;
    }
    Ok(SyncResult::new(
        if applied {
            SyncStatus::Processed
        } else {
            SyncStatus::UnknownPurchase
        },
        Some(sandbox),
    ))
}

/// A refund applies to the period it paid for: `refund` marks it, `reverse` takes it back.
struct RefundMark {
    transaction_id: String,
    /// `None` reverses the refund (`chargeback_reverse`).
    at: Option<DateTime<Utc>>,
}

/// `handlePaddleEvent`: route one verified event and apply it.
async fn handle_event(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    event: &PaddleEvent,
    now: DateTime<Utc>,
) -> Result<SyncResult, Failure> {
    match route_event(event) {
        EventRoute::Subscription { id, custom_data } => {
            sync_subscription(state, client, app, &id, custom_data.as_ref(), None, now).await
        }
        EventRoute::Transaction { id, .. } => {
            // The one-time transaction as Paddle has it now, not as the event body says: its own
            // `custom_data` names the app user, like `syncOneTime(ctx, client.transaction(…))`.
            let reader = reader_for(state, app)?;
            let transaction = reader.transaction(&id).await?;
            let custom_data = transaction.custom_data.clone();
            sync_one_time(client, app, &transaction, custom_data.as_ref(), now).await
        }
        EventRoute::Adjustment(adjustment) => {
            apply_adjustment(state, client, app, &adjustment, now).await
        }
        EventRoute::Ignored => Ok(SyncResult::ignored(Some(is_sandbox(&app.credentials)))),
    }
}

// ---- Answers -----------------------------------------------------------------------------------

/// `logRejected`: keeps the request (within the limits) and answers 400 with its message.
#[allow(clippy::too_many_arguments)]
async fn reject(
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    raw: &str,
    error: String,
    message: &str,
    notification_type: Option<&str>,
    subtype: Option<&str>,
    headers: &HeaderMap,
    now: DateTime<Utc>,
) -> Response {
    match rejected::log_rejected(
        client,
        &app.id,
        &app.project_id,
        headers,
        now,
        rejected::Rejection {
            store: STORE,
            raw,
            error: &error,
            notification_type,
            subtype,
        },
    )
    .await
    {
        Ok(Some(_)) => {}
        Ok(None) => return rejected::too_many_rejected(),
        Err(error) => {
            eprintln!("paddle notification: counting a rejected request failed: {error}");
            return store_problem(TEMPORARY_MESSAGE);
        }
    }
    bad_request(message)
}

fn bad_request(message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "code": BAD_REQUEST, "message": message })),
    )
        .into_response()
}

fn not_found(message: &str) -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "code": NOT_FOUND, "message": message })),
    )
        .into_response()
}

fn store_problem(message: &str) -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "code": STORE_PROBLEM, "message": message })),
    )
        .into_response()
}
