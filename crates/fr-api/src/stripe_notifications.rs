//! `POST /v1/notifications/stripe/{app_id}` and `POST /v1/notifications/stripe-connect`.
//!
//! Sources: `apps/server/src/stores/stripe/notifications.ts` and `connect-notifications.ts`, the
//! route wiring of `apps/server/src/routes/notifications.ts`, and the hosted-checkout branch of
//! `apps/server/src/services/web/checkout.ts` (`completeWebCheckout`). The pure decisions live in
//! `fr-stores`: [`fr_stores::stripe::parse_event`], [`verify_stripe_signature`],
//! [`fr_stores::stripe::route_event`], [`fr_stores::stripe::sync_subscription`],
//! [`fr_stores::stripe::sync_checkout_session`], [`fr_stores::stripe::apply_refund`] and the Connect
//! helpers. Applying a purchase is the same [`crate::receipts::apply_from_store`] pipeline as
//! `POST /v1/receipts` and the Apple notifications.
//!
//! What this route keeps from the TypeScript:
//!
//! - an unknown id, or an app that is not `stripe`, is 404 `{code: 7259, message: "No Stripe app
//!   with this id."}`;
//! - a body without a valid `Stripe-Signature` for the app's `credentials.stripe_webhook_secret` is
//!   a *rejected request*: kept with a random id and `rejected = true`, capped at 30 per (app, IP
//!   /64) and 300 per app every 10 minutes (429 past that), answered 400 with the message, never
//!   `apps.last_notification_at`;
//! - a connected app's own endpoint acknowledges Stripe's copies and drops them (200
//!   `{"status":"ignored"}` with the Connect message);
//! - a signed body that is not an event is a row of its own (`stripe_{app}_invalid_{uuid}`) and 400;
//! - an event is one row per `(app, event id)`: a redelivery of a processed event is `duplicate`, a
//!   redelivery of a failed one is processed again; `type`, `subtype` and the environment are
//!   recorded, and `apps.last_notification_at` moves only when a known purchase was applied;
//! - subscription and invoice events re-read the subscription from Stripe; Checkout completion
//!   re-reads the session; `charge.refunded` re-reads the invoice (or `invoice_payments` after API
//!   2025-03-31); every read goes through the injected [`crate::StripeGateway`];
//! - a FullRevenue hosted checkout (`metadata.fr_checkout`) completes through the Stripe store path:
//!   its `web_checkouts` row flips to `completed`, its buyer gets the purchases, and only the
//!   winning call works;
//! - Stripe's own 404/invalid answers are 200 `invalid` (never retried); temporary failures are
//!   500 with the generic body so Stripe retries.
//!
//! A newly inserted event (from the app's endpoint or the Connect endpoint) is forwarded to
//! `apps.notification_forward_url` after the answer (`forwardStoreNotification`,
//! [`crate::store_forward`]) with its `stripe-signature`.
//!
//! Gaps (for `prd/rust-migration/EVIDENCE.md`): `deps.kick()` event delivery is not wired; credential failures for Connect are not recorded;
//! the hosted checkout's redemption token/email and discount redemption count are written here, but
//! the funnel `purchase` event is not (`PURCHASE_REDEEMED` is recorded and queued at redemption,
//! `crate::web_checkout`); Refund Control and
//! the `refund_requests` bookkeeping are later blocks.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use fr_core::js::truncate_utf16;
use fr_core::{OwnershipType, PeriodType, Price};
use fr_stores::stripe::{
    CONNECT_NOT_SET_UP, CONNECTED_APP_MESSAGE, CheckoutPlan, CheckoutSyncOptions, ConnectAnswer,
    EventRoute, MapError, NO_SECRET_MESSAGE, NOT_AN_EVENT_MESSAGE, NotificationAnswer,
    NotificationStatus, RefundMark, RegisterOn, STORE_PROBLEM_MESSAGE, STRIPE_TOLERANCE_SECONDS,
    StoredOneTime, StoredSubscription, StripeCharge, StripeEvent, StripeSignatureError,
    SubscriptionSyncOptions, SyncResult, SyncStatus, TokenContext, TokenKind, account_updated,
    connect_account, event_environment, failure_for, hosted_checkout_answer,
    hosted_checkout_session_id, invalid_notification_id, is_account_updated, is_deauthorized,
    is_foreign_deauthorization, is_full_refund, mode_accepts, notification_id, parse_event,
    platform_answer, purchases_for_token, record_environment, refund_at, success, targets_answer,
    unknown_account_answer, verify_stripe_signature, webhook_secret,
};
use serde_json::{Value, json};

use crate::deferred::Deferred;
use crate::stripe_client::{StripeFailure, StripeReader};
use crate::{AppState, receipts, rejected};

/// The store string of every `store_notifications` row here.
const STORE: &str = "stripe";
/// `withStoreSecrets` failed: the app's sealed store credentials could not be opened (or a hint
/// names a key with no sealed value), so Stripe retries.
const SEALED_CREDENTIALS_MESSAGE: &str =
    "The app's Stripe credentials could not be opened; Stripe will retry.";

/// The Stripe notification routes this module owns.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/notifications/stripe/{app_id}",
            post(stripe_notification),
        )
        .route(
            "/v1/notifications/stripe-connect",
            post(stripe_connect_notification),
        )
}

// ---- The app's own endpoint --------------------------------------------------------------------

async fn stripe_notification(
    state: State<AppState>,
    app_id: Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let deferred = Deferred::default();
    let mut response = handle_stripe_notification(state, app_id, headers, body, &deferred).await;
    deferred.attach(&mut response);
    response
}

async fn handle_stripe_notification(
    State(state): State<AppState>,
    Path(app_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
    deferred: &Deferred,
) -> Response {
    let now = state.now();
    let Some(database_url) = state.database_url() else {
        return store_problem(STORE_PROBLEM_MESSAGE);
    };
    let mut client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("stripe notification: connect failed: {error}");
            return store_problem(STORE_PROBLEM_MESSAGE);
        }
    };
    let app = match fr_db::notifications::notification_app(&client, &app_id).await {
        Ok(app) => app,
        Err(error) => {
            eprintln!("stripe notification: reading the app failed: {error}");
            return store_problem(STORE_PROBLEM_MESSAGE);
        }
    };
    let Some(app) = app.filter(|app| app.app_type == STORE) else {
        return not_found("No Stripe app with this id.");
    };
    // `withStoreSecrets` first: a sealed key this server cannot open is a server problem, answered
    // 500 so Stripe retries; a hint alone (no `apps.secrets` value) reads as "not configured".
    let app = match crate::store_secrets::with_store_secrets(&state, app) {
        Ok(app) => app,
        Err(error) => {
            eprintln!("Stripe event for {app_id}: {error}");
            return store_problem(SEALED_CREDENTIALS_MESSAGE);
        }
    };
    let raw = String::from_utf8_lossy(&body).into_owned();
    let event = parse_event(&raw);
    let object_id = event.as_ref().and_then(fr_stores::stripe::object_id);
    let signature = headers
        .get("stripe-signature")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);

    // `withStoreSecrets` already opened the sealed credentials; a hint that names a webhook secret
    // with no opened value cannot happen here, and the TypeScript answers 400 for it.
    // A connected app's events arrive at the platform endpoint, signed with the platform's secret.
    // An endpoint the developer set up before connecting still gets Stripe's copies: acknowledge and
    // drop them, so the endpoint never shows as failing.
    if app.credentials.get("stripe_connected") == Some(&Value::Bool(true)) {
        return (
            StatusCode::OK,
            Json(json!({ "status": "ignored", "message": CONNECTED_APP_MESSAGE })),
        )
            .into_response();
    }

    let Some(secret) = webhook_secret(&app.credentials) else {
        return reject(
            &client,
            &app,
            &raw,
            "rejected: no webhook signing secret is saved for this app".to_owned(),
            NO_SECRET_MESSAGE,
            event.as_ref().map(|event| event.event_type.as_str()),
            object_id,
            &headers,
            now,
        )
        .await;
    };
    // Over the raw body, before anything is parsed into state.
    if let Err(error) = verify_stripe_signature(
        &raw,
        signature.as_deref(),
        &secret,
        now.timestamp(),
        STRIPE_TOLERANCE_SECONDS,
    ) {
        let message = error.to_string();
        return reject(
            &client,
            &app,
            &raw,
            format!("rejected: {message}"),
            &message,
            event.as_ref().map(|event| event.event_type.as_str()),
            object_id,
            &headers,
            now,
        )
        .await;
    }
    let Some(event) = event else {
        // Signed with the app's secret but not an event: a real failure of this app's endpoint.
        let id = invalid_notification_id(&app.id, &rejected::random_hex_32());
        if let Err(error) = fr_db::stripe::insert_invalid_stripe(
            &client,
            &fr_db::stripe::InvalidStripeNotification {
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
            eprintln!("stripe notification: storing an invalid body failed: {error}");
            return store_problem(STORE_PROBLEM_MESSAGE);
        }
        return bad_request(NOT_AN_EVENT_MESSAGE);
    };

    let answer = process_stripe_event(
        &state,
        deferred,
        &mut client,
        &app,
        &raw,
        &event,
        signature.as_deref(),
        now,
    )
    .await;
    answer_response(answer)
}

/// One verified event, for the app's own endpoint or a Connect target.
#[allow(clippy::too_many_arguments)]
async fn process_stripe_event(
    state: &AppState,
    deferred: &Deferred,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    raw: &str,
    event: &StripeEvent,
    signature: Option<&str>,
    now: DateTime<Utc>,
) -> NotificationAnswer {
    let id = notification_id(&app.id, &event.id);
    match fr_db::stripe::record_stripe(
        client,
        &fr_db::stripe::NewStripeNotification {
            id: &id,
            project_id: &app.project_id,
            app_id: &app.id,
            store: STORE,
            event_type: &event.event_type,
            subtype: fr_stores::stripe::object_id(event),
            body: raw,
            received_at: now,
        },
    )
    .await
    {
        Ok(fr_db::notifications::Recorded::AlreadyProcessed) => {
            return fr_stores::stripe::duplicate();
        }
        Ok(fr_db::notifications::Recorded::Inserted) => {
            // Only an event this delivery inserted is forwarded (`inserted.length`).
            if let Some(url) = app.notification_forward_url.as_deref() {
                crate::store_forward::forward_store_notification(
                    state,
                    deferred,
                    crate::store_forward::StoreForward {
                        url,
                        notification_id: &id,
                        raw,
                        headers: signature
                            .map(|signature| ("stripe-signature", signature.to_owned()))
                            .into_iter()
                            .collect(),
                    },
                );
            }
        }
        Ok(fr_db::notifications::Recorded::Retried) => {}
        Err(error) => {
            eprintln!("stripe event {id}: storing it failed: {error}");
            return NotificationAnswer::StoreProblem;
        }
    }

    let event_time = fr_stores::stripe::event_time(event, now);
    // A session from FullRevenue's hosted checkout completes its web checkout first.
    if let Some(session_id) = hosted_checkout_session_id(event) {
        let mail_base = crate::web_checkout::mail_pay_base(state, None);
        match complete_hosted_checkout(state, client, app, session_id, now, mail_base.as_deref())
            .await
        {
            Ok(Some(completion)) => {
                finish(client, &id, event, false, now).await;
                if completion.outcome == HostedOutcome::Completed
                    && let Err(error) =
                        fr_db::notifications::touch_app_last_notification(client, &app.id, now)
                            .await
                {
                    eprintln!("stripe event {id}: updating last_notification_at failed: {error}");
                    return NotificationAnswer::StoreProblem;
                }
                return hosted_checkout_answer(completion.outcome == HostedOutcome::Completed);
            }
            Ok(None) => {}
            Err(failure) => {
                return record_failure(client, &id, app, now, failure).await;
            }
        }
    }

    match handle_event(state, client, app, event, event_time, now).await {
        Ok(result) => {
            finish(client, &id, event, result.sandbox == Some(true), now).await;
            if result.status == SyncStatus::Processed
                && let Err(error) =
                    fr_db::notifications::touch_app_last_notification(client, &app.id, now).await
            {
                eprintln!("stripe event {id}: updating last_notification_at failed: {error}");
                return NotificationAnswer::StoreProblem;
            }
            success(notification_status(result.status))
        }
        Err(failure) => record_failure(client, &id, app, now, failure).await,
    }
}

/// The environment and processed time `finish({ processedAt, error: null, environment })` writes.
async fn finish(
    client: &fr_db::Client,
    id: &str,
    event: &StripeEvent,
    sandbox_purchase: bool,
    now: DateTime<Utc>,
) {
    let environment = record_environment(event, sandbox_purchase);
    if let Err(error) = fr_db::stripe::finish_stripe(client, id, now, environment.as_str()).await {
        eprintln!("stripe event {id}: marking processed failed: {error}");
    }
}

/// What a failed event records and answers (the TypeScript's `catch`).
async fn record_failure(
    client: &fr_db::Client,
    id: &str,
    app: &fr_db::notifications::NotificationAppRow,
    now: DateTime<Utc>,
    failure: SyncFailure,
) -> NotificationAnswer {
    match failure {
        SyncFailure::Api(error) => {
            let failure = failure_for(&error);
            if failure.processed_at
                && let Err(error) = fr_db::notifications::mark_processed(client, id, now).await
            {
                eprintln!("stripe event {id}: marking processed failed: {error}");
            }
            if let Err(error) =
                fr_db::notifications::set_error(client, id, &failure.record_error).await
            {
                eprintln!("stripe event {id}: storing the failure failed: {error}");
            }
            if failure.credential_failure
                && let Err(error) =
                    fr_db::stripe::record_credential_failure(client, &app.id, &error.message, now)
                        .await
            {
                eprintln!("stripe event {id}: recording the credential failure failed: {error}");
            }
            failure.answer
        }
        SyncFailure::NoKey(message) => {
            if let Err(error) = fr_db::notifications::set_error(client, id, &message).await {
                eprintln!("stripe event {id}: storing the failure failed: {error}");
            }
            NotificationAnswer::StoreProblem
        }
        SyncFailure::Sealed => {
            if let Err(error) =
                fr_db::notifications::set_error(client, id, SEALED_CREDENTIALS_MESSAGE).await
            {
                eprintln!("stripe event {id}: storing the failure failed: {error}");
            }
            NotificationAnswer::StoreProblem
        }
        SyncFailure::Invalid(message) => {
            if let Err(error) = fr_db::notifications::mark_processed(client, id, now).await {
                eprintln!("stripe event {id}: marking processed failed: {error}");
            }
            if let Err(error) =
                fr_db::notifications::set_error(client, id, &format!("Stripe: {message}")).await
            {
                eprintln!("stripe event {id}: storing the failure failed: {error}");
            }
            success(NotificationStatus::Invalid)
        }
        SyncFailure::Ignored(message) => {
            if let Err(error) = fr_db::notifications::mark_processed(client, id, now).await {
                eprintln!("stripe event {id}: marking processed failed: {error}");
            }
            if let Err(error) = fr_db::notifications::set_error(client, id, &message).await {
                eprintln!("stripe event {id}: storing the failure failed: {error}");
            }
            success(NotificationStatus::Ignored)
        }
        SyncFailure::Internal(cause) => {
            eprintln!("stripe event {id} failed: {cause}");
            if let Err(error) = fr_db::notifications::set_error(client, id, &cause).await {
                eprintln!("stripe event {id}: storing the failure failed: {error}");
            }
            NotificationAnswer::StoreProblem
        }
    }
}

fn notification_status(status: SyncStatus) -> NotificationStatus {
    match status {
        SyncStatus::Processed => NotificationStatus::Processed,
        SyncStatus::UnknownPurchase => NotificationStatus::UnknownPurchase,
        SyncStatus::Ignored => NotificationStatus::Ignored,
    }
}

// ---- Applying an event -------------------------------------------------------------------------

/// Why applying an event stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SyncFailure {
    Api(fr_stores::stripe::StripeApiError),
    /// The app has no key this server can use.
    NoKey(String),
    /// `secret_hints` name a key with no opened value (a hint-only row).
    Sealed,
    /// The event can never succeed (`Stripe: …` in the row, 200 `invalid`).
    Invalid(String),
    /// A 4xx `RCError` in the TypeScript: acknowledged as `ignored`.
    Ignored(String),
    /// Our own failure: 500, Stripe retries.
    Internal(String),
}

impl From<StripeFailure> for SyncFailure {
    fn from(failure: StripeFailure) -> Self {
        match failure {
            StripeFailure::Api(error) => Self::Api(error),
            StripeFailure::NoKey(message) => Self::NoKey(message),
            StripeFailure::Sealed => Self::Sealed,
        }
    }
}

impl From<fr_db::models::QueryError> for SyncFailure {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Internal(error.to_string())
    }
}

impl From<fr_stores::stripe::MapError> for SyncFailure {
    fn from(error: MapError) -> Self {
        if error.is_not_yet_paid() {
            Self::Ignored(error.message())
        } else {
            Self::Invalid(error.message())
        }
    }
}

/// The catalog facts Stripe cannot tell us (`productInfo(appId)`).
struct StripeCatalog {
    products: Vec<fr_db::catalog::ProductRow>,
}

impl StripeCatalog {
    async fn load(client: &fr_db::Client, app_id: &str) -> Result<Self, SyncFailure> {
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

impl fr_stores::stripe::Catalog for StripeCatalog {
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
fn stored_subscription(row: &fr_db::models::SubscriptionRow) -> StoredSubscription {
    StoredSubscription {
        store_transaction_id: row.store_transaction_id.clone(),
        purchase_date: row.purchase_date,
        period_type: row
            .period_type
            .parse::<PeriodType>()
            .unwrap_or(PeriodType::Normal),
        price: row_price(row.price_amount, row.price_currency.as_deref()),
        expires_date: row.expires_date,
        refunded_at: row.refunded_at,
        billing_issues_detected_at: row.billing_issues_detected_at,
        unsubscribe_detected_at: row.unsubscribe_detected_at,
    }
}

/// The stored one-time row, as `nonSubRowToVerified` builds it.
fn stored_one_time(row: &fr_db::models::NonSubscriptionRow) -> StoredOneTime {
    StoredOneTime {
        product_identifier: row.product_identifier.clone(),
        store_transaction_id: row.store_transaction_id.clone(),
        is_sandbox: row.is_sandbox,
        is_consumable: row.is_consumable,
        purchase_date: row.purchase_date,
        refunded_at: row.refunded_at,
        price: row_price(row.price_amount, row.price_currency.as_deref()),
        country_code: row.country_code.clone(),
    }
}

fn row_price(amount: Option<f64>, currency: Option<&str>) -> Option<Price> {
    match (amount, currency) {
        (Some(amount), Some(currency)) if !currency.is_empty() => Some(Price {
            amount,
            currency: currency.to_owned(),
            tax: None,
        }),
        _ => None,
    }
}

/// The Apple-shaped purchase `apply_from_store` takes, from a Stripe mapping. The two shapes carry
/// the same fields the purchase pipeline reads; Apple-only fields are left unstated.
pub(crate) fn to_store_purchase(
    purchase: &fr_stores::stripe::VerifiedPurchase,
) -> fr_stores::VerifiedPurchase {
    use fr_stores::apple::Reported;
    match purchase {
        fr_stores::stripe::VerifiedPurchase::Subscription(subscription) => {
            fr_stores::VerifiedPurchase::Subscription(fr_stores::apple::VerifiedSubscription {
                store: subscription.store,
                store_key: subscription.store_key.clone(),
                product_identifier: subscription.product_identifier.clone(),
                product_plan_identifier: subscription.product_plan_identifier.clone(),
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
                store_transaction_id: subscription.store_transaction_id.clone(),
                original_transaction_id: subscription
                    .original_transaction_id
                    .clone()
                    .unwrap_or_else(|| subscription.store_key.clone()),
                price: subscription.price.clone(),
                country_code: subscription.country_code.clone(),
                auto_renew_product_id: subscription.auto_renew_product_id.clone(),
                price_increase_status: Reported::Unstated,
                cancel_reason: subscription
                    .cancel_reason
                    .map(Reported::Present)
                    .unwrap_or(Reported::Unstated),
                offer_type: subscription.offer_type,
                offer_id: subscription.offer_id.clone(),
                eligible_win_back_offer_ids: Reported::Unstated,
                app_account_token: None,
                revocation_reason: None,
                replaces_store_key: None,
                replaced_expires_date: None,
                auto_resume_date: None,
                chain_transaction_ids: Vec::new(),
                replaced_order_ids: Vec::new(),
                plan_and_offer_unstated: false,
            })
        }
        fr_stores::stripe::VerifiedPurchase::NonSubscription(one_time) => {
            fr_stores::VerifiedPurchase::NonSubscription(fr_stores::apple::VerifiedOneTime {
                store: one_time.store,
                product_identifier: one_time.product_identifier.clone(),
                store_transaction_id: one_time.store_transaction_id.clone(),
                is_sandbox: one_time.is_sandbox,
                is_consumable: one_time.is_consumable,
                purchase_date: one_time.purchase_date,
                refunded_at: one_time.refunded_at,
                price: one_time.price.clone(),
                country_code: one_time.country_code.clone(),
                app_account_token: None,
                revocation_reason: None,
            })
        }
    }
}

/// The reader for this app, or the temporary failure the route answers.
fn reader_for(
    state: &AppState,
    app: &fr_db::notifications::NotificationAppRow,
) -> Result<StripeReader, SyncFailure> {
    let Some(gateway) = state.stripe_gateway() else {
        return Err(SyncFailure::Api(
            fr_stores::stripe::StripeApiError::transient("Stripe could not be reached"),
        ));
    };
    StripeReader::for_app(app, gateway).map_err(SyncFailure::from)
}

/// `handleStripeEvent`: route one verified event and apply it.
async fn handle_event(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    event: &StripeEvent,
    event_time: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<SyncResult, SyncFailure> {
    match fr_stores::stripe::route_event(event) {
        EventRoute::SyncSubscription(id) => {
            sync_subscription(state, client, app, &id, None, None, now).await
        }
        EventRoute::SyncCheckoutSession(id) => {
            sync_checkout_session(state, client, app, &id, now).await
        }
        EventRoute::Refund => apply_charge_refund(state, client, app, event, event_time, now).await,
        EventRoute::Ignored { sandbox } => Ok(SyncResult::ignored(Some(sandbox))),
    }
}

/// `syncSubscription`: re-read the chain from Stripe and apply it.
async fn sync_subscription(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    subscription_id: &str,
    metadata: Option<&BTreeMap<String, String>>,
    refund: Option<&RefundMark>,
    now: DateTime<Utc>,
) -> Result<SyncResult, SyncFailure> {
    let reader = reader_for(state, app)?;
    let stored = fr_db::purchases::subscription_by_store_key(
        client,
        &app.project_id,
        STORE,
        subscription_id,
    )
    .await?
    .as_ref()
    .map(stored_subscription);
    let subscription = reader.subscription(subscription_id).await?;
    let catalog = StripeCatalog::load(client, &app.id).await?;
    let options = SubscriptionSyncOptions {
        register_on: RegisterOn::of(&app.credentials),
        metadata,
        refund,
        credentials: &app.credentials,
        now,
    };
    let plan = match fr_stores::stripe::sync_subscription(
        &subscription,
        stored.as_ref(),
        &options,
        &catalog,
    ) {
        Ok(plan) => plan,
        Err(error) if error.is_not_yet_paid() => {
            return Ok(SyncResult::ignored(Some(!subscription.livemode)));
        }
        Err(error) => return Err(SyncFailure::Invalid(error.message())),
    };
    let purchase = to_store_purchase(&fr_stores::stripe::VerifiedPurchase::Subscription(
        plan.purchase.clone(),
    ));
    let applied = receipts::apply_from_store(
        client,
        &app.project_id,
        &app.id,
        &purchase,
        now,
        plan.create_if_unknown,
        plan.app_user_hint.as_deref(),
        plan.presented_offering_id.as_deref(),
    )
    .await
    .map_err(|error| SyncFailure::Internal(error.to_string()))?;
    Ok(plan.result(applied))
}

/// `syncCheckoutSession`: its subscription, or its one-time purchases.
async fn sync_checkout_session(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    session_id: &str,
    now: DateTime<Utc>,
) -> Result<SyncResult, SyncFailure> {
    let reader = reader_for(state, app)?;
    let session = reader.checkout_session(session_id).await?;
    let catalog = StripeCatalog::load(client, &app.id).await?;
    // The stored one-time rows, by transaction id, merge into the mapped purchases.
    let mut stored = Vec::new();
    if session.status.as_deref() == Some("complete")
        && session.mode == "payment"
        && matches!(
            session.payment_status.as_deref(),
            Some("paid" | "no_payment_required")
        )
    {
        let mapped = fr_stores::stripe::map_checkout_one_time(&session, &catalog, now)
            .map_err(SyncFailure::from)?;
        for purchase in mapped {
            if let Some(row) = fr_db::purchases::non_subscription_by_store_transaction(
                client,
                &app.project_id,
                STORE,
                &purchase.store_transaction_id,
            )
            .await?
            {
                stored.push(stored_one_time(&row));
            }
        }
    }
    let options = CheckoutSyncOptions {
        credentials: &app.credentials,
        stored: &stored,
        now,
    };
    let plan = fr_stores::stripe::sync_checkout_session(&session, &options, &catalog)
        .map_err(SyncFailure::from)?;
    match plan {
        CheckoutPlan::Ignored { sandbox } => Ok(SyncResult::ignored(sandbox)),
        CheckoutPlan::Subscription {
            subscription_id,
            metadata,
        } => {
            sync_subscription(
                state,
                client,
                app,
                &subscription_id,
                metadata.as_ref(),
                None,
                now,
            )
            .await
        }
        CheckoutPlan::Purchases {
            purchases,
            create_if_unknown,
            app_user_hint,
            presented_offering_id,
        } => {
            let mut applied = false;
            for purchase in purchases {
                let purchase = to_store_purchase(
                    &fr_stores::stripe::VerifiedPurchase::NonSubscription(purchase),
                );
                applied |= receipts::apply_from_store(
                    client,
                    &app.project_id,
                    &app.id,
                    &purchase,
                    now,
                    create_if_unknown,
                    app_user_hint.as_deref(),
                    presented_offering_id.as_deref(),
                )
                .await
                .map_err(|error| SyncFailure::Internal(error.to_string()))?;
            }
            Ok(SyncResult::new(
                if applied {
                    SyncStatus::Processed
                } else {
                    SyncStatus::UnknownPurchase
                },
                Some(!session.livemode),
            ))
        }
    }
}

/// `applyRefund`: a full refund of the invoice's subscription period, or a one-time purchase keyed
/// by its PaymentIntent.
async fn apply_charge_refund(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    event: &StripeEvent,
    event_time: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<SyncResult, SyncFailure> {
    let charge: StripeCharge = serde_json::from_value(event.data.object.clone())
        .map_err(|_| SyncFailure::Invalid("The Stripe charge is not valid.".to_owned()))?;
    if !is_full_refund(&charge) {
        return Ok(SyncResult::ignored(
            charge.livemode.map(|livemode| !livemode),
        ));
    }
    let reader = reader_for(state, app)?;
    let at = refund_at(&charge, event_time, now);
    let payment_intent =
        fr_stores::stripe::id_of(charge.payment_intent.as_ref()).map(str::to_owned);
    let mut invoice_id = fr_stores::stripe::id_of(charge.invoice.as_ref()).map(str::to_owned);
    if invoice_id.is_none()
        && let Some(payment_intent) = &payment_intent
    {
        invoice_id = reader.invoice_for_payment_intent(payment_intent).await?;
    }
    if let Some(invoice_id) = invoice_id {
        let invoice = reader.invoice(&invoice_id).await?;
        if let Some(subscription_id) = fr_stores::stripe::invoice_subscription_id(&invoice) {
            let subscription_id = subscription_id.to_owned();
            let refund = RefundMark { invoice_id, at };
            return sync_subscription(
                state,
                client,
                app,
                &subscription_id,
                None,
                Some(&refund),
                now,
            )
            .await;
        }
    }
    let Some(payment_intent) = payment_intent else {
        return Ok(SyncResult::ignored(None));
    };
    let Some(row) = fr_db::purchases::non_subscription_by_store_transaction(
        client,
        &app.project_id,
        STORE,
        &payment_intent,
    )
    .await?
    else {
        return Ok(SyncResult::new(SyncStatus::UnknownPurchase, None));
    };
    let mut purchase = stored_one_time(&row).to_verified();
    purchase.refunded_at = row.refunded_at.or(Some(at));
    let purchase = to_store_purchase(&fr_stores::stripe::VerifiedPurchase::NonSubscription(
        purchase,
    ));
    receipts::apply_from_store(
        client,
        &app.project_id,
        &app.id,
        &purchase,
        now,
        false,
        None,
        None,
    )
    .await
    .map_err(|error| SyncFailure::Internal(error.to_string()))?;
    Ok(SyncResult::new(SyncStatus::Processed, Some(row.is_sandbox)))
}

// ---- Hosted Checkout completion ----------------------------------------------------------------

/// `completeWebCheckout`'s status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostedOutcome {
    Completed,
    /// Not paid yet (`StripeNotYetPaid`): the webhook is acknowledged, the page can retry.
    Processing,
    Expired,
}

/// What one completion did: the status, the row and the redemption token the page shows.
pub(crate) struct HostedCompletion {
    pub(crate) outcome: HostedOutcome,
    pub(crate) row: fr_db::stripe::WebCheckoutRow,
    pub(crate) token: Option<String>,
}

/// Hosted checkout completion: the session's purchases through the Stripe store path, once.
/// `mail_base` is where the redemption email's link points (`mailPayBase`); without one no email is
/// sent and the success page still shows the token.
pub(crate) async fn complete_hosted_checkout(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    session_id: &str,
    now: DateTime<Utc>,
    mail_base: Option<&str>,
) -> Result<Option<HostedCompletion>, SyncFailure> {
    let Some(row) = fr_db::stripe::web_checkout_by_session(client, session_id).await? else {
        return Ok(None);
    };
    // Only a checkout of this Stripe app: the signature proves the event came from its account.
    if row.app_id != app.id {
        return Ok(None);
    }
    complete_hosted_row(state, client, app, row, session_id, now, mail_base).await
}

/// Completion for one already-loaded checkout (the success page, which read it by id).
pub(crate) async fn complete_checkout_row(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::catalog_v2::AppCatalogRow,
    row: &fr_db::stripe::WebCheckoutRow,
    session_id: &str,
    now: DateTime<Utc>,
    mail_base: Option<&str>,
) -> Result<Option<HostedCompletion>, SyncFailure> {
    if row.app_id != app.id || row.project_id != app.project_id {
        return Ok(None);
    }
    if row.stripe_session_id.as_deref() != Some(session_id) {
        return Ok(None);
    }
    let app = fr_db::notifications::NotificationAppRow {
        id: app.id.clone(),
        project_id: app.project_id.clone(),
        app_type: app.app_type.clone(),
        bundle_id: app.bundle_id.clone(),
        credentials: app.credentials.clone(),
        secrets: app.secrets.clone(),
        secret_hints: app.secret_hints.clone(),
        notification_forward_url: None,
        last_notification_at: None,
    };
    complete_hosted_row(state, client, &app, row.clone(), session_id, now, mail_base).await
}

async fn complete_hosted_row(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    row: fr_db::stripe::WebCheckoutRow,
    session_id: &str,
    now: DateTime<Utc>,
    mail_base: Option<&str>,
) -> Result<Option<HostedCompletion>, SyncFailure> {
    let config = match fr_db::catalog_v2::app(client, &row.project_id, &row.app_id).await? {
        Some(app_row) => crate::web::web_config_of(client, &app_row).await.ok(),
        None => None,
    };
    let hours = config
        .as_ref()
        .and_then(|config| config.config.get("redemption_link_hours"))
        .and_then(Value::as_i64)
        .unwrap_or(24);
    if row.status == "completed" {
        let token = crate::web_checkout::current_token(state, client, &row, hours)
            .await
            .map_err(|error| match error {
                crate::web_checkout::WebFailure::Internal(message) => {
                    SyncFailure::Internal(message)
                }
                crate::web_checkout::WebFailure::Checkout(error) => {
                    SyncFailure::Internal(error.message)
                }
            })?;
        return Ok(Some(HostedCompletion {
            outcome: HostedOutcome::Completed,
            row,
            token,
        }));
    }
    let reader = reader_for(state, app)?;
    let catalog = StripeCatalog::load(client, &app.id).await?;
    let session = reader.checkout_session(session_id).await?;
    // A subscription session names its subscription by id; the store path reads it like a receipt.
    let (stored, subscription) = match session
        .subscription
        .as_ref()
        .map(fr_stores::stripe::Expandable::id)
    {
        Some(subscription_id) => {
            let stored = fr_db::purchases::subscription_by_store_key(
                client,
                &app.project_id,
                STORE,
                subscription_id,
            )
            .await?
            .as_ref()
            .map(|row| fr_stores::stripe::StoredPeriod {
                store_transaction_id: row.store_transaction_id.clone(),
                purchase_date: row.purchase_date,
                price: row_price(row.price_amount, row.price_currency.as_deref()),
            });
            (stored, Some(reader.subscription(subscription_id).await?))
        }
        None => (None, None),
    };
    let context = TokenContext {
        catalog: &catalog,
        register_on: RegisterOn::of(&app.credentials),
        now,
        stored: stored.as_ref(),
    };
    let verified = match purchases_for_token(
        TokenKind::CheckoutSession,
        subscription.as_ref(),
        Some(&session),
        context,
    ) {
        Ok(verified) => verified,
        Err(MapError::CheckoutExpired) => {
            if let Err(error) = fr_db::stripe::expire_web_checkout(client, &row.id).await {
                eprintln!(
                    "stripe checkout {}: marking expired failed: {error}",
                    row.id
                );
            }
            let expired = fr_db::stripe::web_checkout_by_id(client, &row.id)
                .await?
                .unwrap_or(row);
            return Ok(Some(HostedCompletion {
                outcome: HostedOutcome::Expired,
                row: expired,
                token: None,
            }));
        }
        Err(error) if error.is_not_yet_paid() => {
            return Ok(Some(HostedCompletion {
                outcome: HostedOutcome::Processing,
                row,
                token: None,
            }));
        }
        Err(error) => return Err(SyncFailure::Invalid(error.message())),
    };
    let mut purchases = verified.purchases;
    // `mergeStoredState`: a re-read keeps a refund and the first price, not a new purchase date.
    for purchase in &mut purchases {
        match purchase {
            fr_stores::stripe::VerifiedPurchase::Subscription(subscription) => {
                if let Some(row) = fr_db::purchases::subscription_by_store_key(
                    client,
                    &app.project_id,
                    STORE,
                    &subscription.store_key,
                )
                .await?
                {
                    *subscription = fr_stores::stripe::merge_snapshot(
                        subscription,
                        &stored_subscription(&row),
                        now,
                    );
                }
            }
            fr_stores::stripe::VerifiedPurchase::NonSubscription(one_time) => {
                if let Some(row) = fr_db::purchases::non_subscription_by_store_transaction(
                    client,
                    &app.project_id,
                    STORE,
                    &one_time.store_transaction_id,
                )
                .await?
                {
                    one_time.refunded_at = one_time.refunded_at.or(row.refunded_at);
                    one_time.price = one_time
                        .price
                        .clone()
                        .or_else(|| row_price(row.price_amount, row.price_currency.as_deref()));
                }
            }
        }
    }

    let (customer, created) =
        fr_db::models::get_or_create_customer(client, &app.project_id, &row.app_user_id, now)
            .await?;
    let email = row.email.clone().or_else(|| {
        session
            .customer_details
            .as_ref()
            .and_then(|details| details.email.clone())
    });
    let mut attributes: BTreeMap<String, String> = row
        .attributes
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| value.as_str().map(|value| (key.clone(), value.to_owned())))
        .collect();
    if let Some(email) = &email {
        attributes
            .entry("$email".to_owned())
            .or_insert_with(|| email.clone());
    }
    // Anyone can name an existing app user id on the page: never overwrite what that customer has.
    let existing: Vec<String> = if !row.anonymous && !created {
        fr_db::models::attributes_for(client, &customer.id)
            .await?
            .into_iter()
            .map(|attribute| attribute.key)
            .collect()
    } else {
        Vec::new()
    };
    attributes.retain(|key, _| !existing.contains(key));
    if !attributes.is_empty() {
        let values: Vec<fr_db::purchases::AttributeValues> = attributes
            .into_iter()
            .map(|(key, value)| fr_db::purchases::AttributeValues {
                key,
                value: Some(value),
                updated_at_ms: now.timestamp_millis(),
            })
            .collect();
        fr_db::purchases::upsert_attributes(client, &customer.id, &values).await?;
        fr_db::customers::sync_attribution_after_write(
            client,
            &customer.id,
            values.iter().map(|value| value.key.as_str()),
            now,
        )
        .await?;
    }

    let offering = match row.offering_id.as_deref() {
        Some(offering_id) => fr_db::stripe::offering_lookup_key(client, offering_id).await?,
        None => None,
    };
    let mut applied = false;
    let mut first_transaction: Option<String> = None;
    let mut sandbox = false;
    for purchase in &purchases {
        sandbox |= purchase_sandbox(purchase);
        if first_transaction.is_none() {
            first_transaction = Some(purchase_transaction(purchase).to_owned());
        }
        let store_purchase = to_store_purchase(purchase);
        applied |= receipts::apply_from_store(
            client,
            &app.project_id,
            &app.id,
            &store_purchase,
            now,
            true,
            Some(&row.app_user_id),
            offering.as_deref(),
        )
        .await
        .map_err(|error| SyncFailure::Internal(error.to_string()))?;
    }
    if !applied {
        return Ok(Some(HostedCompletion {
            outcome: HostedOutcome::Processing,
            row,
            token: None,
        }));
    }
    let amount_usd = match first_transaction {
        Some(transaction) => {
            fr_db::stripe::transaction_revenue_usd(client, &app.project_id, STORE, &transaction)
                .await?
        }
        None => None,
    };
    let seed = row.anonymous.then(rejected::random_hex_32);
    let won = fr_db::stripe::complete_web_checkout(
        client,
        &row.id,
        now,
        email.as_deref(),
        sandbox,
        amount_usd,
        seed.as_deref(),
    )
    .await?;
    if won.is_none() {
        // Another completion flipped the row: its work is the one that counts.
        let Some(current) = fr_db::stripe::web_checkout_by_id(client, &row.id).await? else {
            return Ok(None);
        };
        let token = crate::web_checkout::current_token(state, client, &current, hours)
            .await
            .map_err(|error| match error {
                crate::web_checkout::WebFailure::Internal(message) => {
                    SyncFailure::Internal(message)
                }
                crate::web_checkout::WebFailure::Checkout(error) => {
                    SyncFailure::Internal(error.message)
                }
            })?;
        return Ok(Some(HostedCompletion {
            outcome: HostedOutcome::Completed,
            row: current,
            token,
        }));
    }
    let mut done = won.expect("checked");
    // The funnel's purchase, with the revenue the checkout recorded.
    if done.source_type == "funnel"
        && let (Some(funnel_id), Some(session_id)) =
            (done.source_id.as_deref(), done.funnel_session_id.as_deref())
        && let Ok(Some(funnel)) = fr_db::web::funnel_of_id(client, funnel_id).await
    {
        let mut event = crate::funnel_events::FunnelEvent::new(
            &app.project_id,
            &funnel,
            session_id,
            "purchase",
            now,
        );
        event.app_user_id = Some(done.app_user_id.clone());
        event.customer_id = Some(customer.id.clone());
        event.revenue_usd = Some(done.amount_usd.unwrap_or(0.0));
        event.sandbox = done.is_sandbox;
        event.extra.insert(
            "product_id".to_owned(),
            json!(purchases.first().map(purchase_product)),
        );
        if let Err(error) = crate::funnel_events::record(client, &event).await {
            eprintln!("funnel event: {error}");
        }
    }
    let mut token: Option<String> = None;
    if done.anonymous {
        let (fresh, saved) = {
            let issued = crate::web_checkout::current_token(state, client, &done, hours)
                .await
                .map_err(|error| match error {
                    crate::web_checkout::WebFailure::Internal(message) => {
                        SyncFailure::Internal(message)
                    }
                    crate::web_checkout::WebFailure::Checkout(error) => {
                        SyncFailure::Internal(error.message)
                    }
                })?;
            (
                issued,
                fr_db::stripe::web_checkout_by_id(client, &done.id).await?,
            )
        };
        token = fresh;
        if let Some(saved) = saved {
            done = saved;
        }
        // The flip's winner sends the one email, with the token whichever call wrote it.
        if let (Some(token), Some(mail_base)) = (token.as_deref(), mail_base) {
            let _ =
                crate::web_checkout::send_redemption(state, client, &done, token, mail_base).await;
        }
    }
    Ok(Some(HostedCompletion {
        outcome: HostedOutcome::Completed,
        row: done,
        token,
    }))
}

fn purchase_sandbox(purchase: &fr_stores::stripe::VerifiedPurchase) -> bool {
    match purchase {
        fr_stores::stripe::VerifiedPurchase::Subscription(subscription) => subscription.is_sandbox,
        fr_stores::stripe::VerifiedPurchase::NonSubscription(one_time) => one_time.is_sandbox,
    }
}

fn purchase_product(purchase: &fr_stores::stripe::VerifiedPurchase) -> &str {
    match purchase {
        fr_stores::stripe::VerifiedPurchase::Subscription(subscription) => {
            &subscription.product_identifier
        }
        fr_stores::stripe::VerifiedPurchase::NonSubscription(one_time) => {
            &one_time.product_identifier
        }
    }
}

fn purchase_transaction(purchase: &fr_stores::stripe::VerifiedPurchase) -> &str {
    match purchase {
        fr_stores::stripe::VerifiedPurchase::Subscription(subscription) => {
            &subscription.store_transaction_id
        }
        fr_stores::stripe::VerifiedPurchase::NonSubscription(one_time) => {
            &one_time.store_transaction_id
        }
    }
}

// ---- The platform's Connect endpoint -----------------------------------------------------------

async fn stripe_connect_notification(
    state: State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let deferred = Deferred::default();
    let mut response = handle_stripe_connect_notification(state, headers, body, &deferred).await;
    deferred.attach(&mut response);
    response
}

async fn handle_stripe_connect_notification(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
    deferred: &Deferred,
) -> Response {
    let now = state.now();
    let Some(database_url) = state.database_url() else {
        return connect_store_problem();
    };
    let mut client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("stripe connect: connect failed: {error}");
            return connect_store_problem();
        }
    };
    let secrets: Vec<String> = state
        .stripe_connect()
        .map(|config| config.webhook_secrets.clone())
        .unwrap_or_default();
    if secrets.is_empty() {
        return not_found(CONNECT_NOT_SET_UP);
    }
    let raw = String::from_utf8_lossy(&body).into_owned();
    let signature = headers
        .get("stripe-signature")
        .and_then(|value| value.to_str().ok());
    let mut verified = false;
    let mut last_error = "The Stripe-Signature header is missing.".to_owned();
    for secret in &secrets {
        match verify_stripe_signature(
            &raw,
            signature,
            secret,
            now.timestamp(),
            STRIPE_TOLERANCE_SECONDS,
        ) {
            Ok(()) => {
                verified = true;
                break;
            }
            Err(StripeSignatureError::Missing) => {
                last_error = StripeSignatureError::Missing.to_string();
            }
            Err(error) => last_error = error.to_string(),
        }
    }
    if !verified {
        return bad_request(&last_error);
    }
    let Some(event) = parse_event(&raw) else {
        return bad_request(NOT_AN_EVENT_MESSAGE);
    };
    let Some(account) = connect_account(&event).map(str::to_owned) else {
        // Events on the platform's own account carry no `account`: nothing of a developer's.
        return connect_response(platform_answer());
    };
    let targets = match fr_db::stripe::apps_for_account(&client, &account).await {
        Ok(targets) => targets,
        Err(error) => {
            eprintln!("stripe connect: reading the account's apps failed: {error}");
            return connect_store_problem();
        }
    };
    if targets.is_empty() {
        return connect_response(unknown_account_answer());
    }
    let client_id = state
        .stripe_connect()
        .and_then(|config| config.client_id.as_deref());
    if is_deauthorized(&event) {
        // Only our platform disconnects: another application's object is ignored.
        if is_foreign_deauthorization(&event, client_id) {
            return connect_response(platform_answer());
        }
        let ids: Vec<String> = targets.iter().map(|app| app.id.clone()).collect();
        if let Err(error) = fr_db::stripe::disconnect_accounts(&client, &ids, now).await {
            eprintln!("stripe connect: disconnecting the account failed: {error}");
            return connect_store_problem();
        }
        for target in &targets {
            if let Err(error) = record_connect_event(&client, target, &event, &raw, now).await {
                eprintln!("stripe connect: recording the event failed: {error}");
                return connect_store_problem();
            }
        }
        return connect_response(fr_stores::stripe::disconnected_answer());
    }
    if is_account_updated(&event) {
        let status = account_updated(&event.data.object);
        let ids: Vec<String> = targets.iter().map(|app| app.id.clone()).collect();
        if let Err(error) = fr_db::stripe::account_updated(
            &client,
            &ids,
            status.charges_enabled,
            status.details_submitted,
            now,
        )
        .await
        {
            eprintln!("stripe connect: updating the account failed: {error}");
            return connect_store_problem();
        }
        for target in &targets {
            if let Err(error) = record_connect_event(&client, target, &event, &raw, now).await {
                eprintln!("stripe connect: recording the event failed: {error}");
                return connect_store_problem();
            }
        }
        return answer_response(success(NotificationStatus::Processed));
    }

    let mut statuses: Vec<String> = Vec::with_capacity(targets.len());
    let mut failed = false;
    for row in &targets {
        // A test-mode connection acts with the platform's test key: live events are not its own.
        let mode = fr_stores::stripe::ConnectMode::of(&row.credentials);
        if !mode_accepts(event.livemode, mode) {
            statuses.push(fr_stores::stripe::OTHER_MODE.to_owned());
            continue;
        }
        // `withStoreSecrets` per target: the opened account id and the platform key are what make
        // the app's own Stripe calls act on the connected account.
        let row = match crate::store_secrets::with_store_secrets(&state, row.clone()) {
            Ok(row) => row,
            Err(error) => {
                eprintln!("Stripe Connect event for {}: {error}", row.id);
                failed = true;
                continue;
            }
        };
        let answer = process_stripe_event(
            &state,
            deferred,
            &mut client,
            &row,
            &raw,
            &event,
            signature,
            now,
        )
        .await;
        if answer.http_status() >= 500 {
            failed = true;
        }
        statuses.push(
            answer
                .status()
                .map(str::to_owned)
                .unwrap_or_else(|| answer.http_status().to_string()),
        );
    }
    let borrowed: Vec<&str> = statuses.iter().map(String::as_str).collect();
    connect_response(targets_answer(&borrowed, failed))
}

/// `recordConnectEvent`: one processed row per app, without a subtype.
async fn record_connect_event(
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    event: &StripeEvent,
    raw: &str,
    now: DateTime<Utc>,
) -> Result<(), fr_db::models::QueryError> {
    fr_db::stripe::record_connect(
        client,
        &fr_db::stripe::NewConnectNotification {
            id: &fr_stores::stripe::connect_notification_id(&app.id, &event.id),
            project_id: &app.project_id,
            app_id: &app.id,
            store: STORE,
            event_type: &event.event_type,
            body: &truncate_utf16(raw, 64_000),
            received_at: now,
            environment: event_environment(event).as_str(),
        },
    )
    .await
}

/// The statuses of the Connect endpoint (joined by commas when several apps are connected).
fn answer_response(answer: NotificationAnswer) -> Response {
    status_response(answer.http_status(), answer.body())
}

fn status_response(status: u16, body: Value) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(body)).into_response()
}

fn connect_response(answer: ConnectAnswer) -> Response {
    status_response(answer.http_status(), answer.body())
}

fn not_found(message: &str) -> Response {
    status_response(
        StatusCode::NOT_FOUND.as_u16(),
        json!({ "code": crate::error::NOT_FOUND, "message": message }),
    )
}

fn bad_request(message: &str) -> Response {
    status_response(
        StatusCode::BAD_REQUEST.as_u16(),
        json!({ "code": crate::error::BAD_REQUEST, "message": message }),
    )
}

fn store_problem(message: &str) -> Response {
    status_response(
        StatusCode::INTERNAL_SERVER_ERROR.as_u16(),
        json!({ "code": crate::error::STORE_PROBLEM, "message": message }),
    )
}

fn connect_store_problem() -> Response {
    status_response(
        StatusCode::INTERNAL_SERVER_ERROR.as_u16(),
        json!({ "code": crate::error::STORE_PROBLEM, "message": STORE_PROBLEM_MESSAGE }),
    )
}

/// `logRejected`: keeps the request (within the limits) and answers 400 with its message.
#[allow(clippy::too_many_arguments)]
async fn reject(
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    raw: &str,
    error: String,
    message: &str,
    event_type: Option<&str>,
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
            notification_type: event_type,
            subtype,
        },
    )
    .await
    {
        Ok(Some(_)) => {}
        Ok(None) => return rejected::too_many_rejected(),
        Err(error) => {
            eprintln!("stripe notification: storing a rejected request failed: {error}");
            return store_problem(STORE_PROBLEM_MESSAGE);
        }
    }
    bad_request(message)
}
