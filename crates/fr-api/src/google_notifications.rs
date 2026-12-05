//! `POST /v1/notifications/google/{app_id}`: Google Play real-time developer notifications.
//!
//! Sources: `apps/server/src/stores/google/notifications.ts` (the Pub/Sub route),
//! `apps/server/src/routes/notifications.ts` (the URL), `apps/server/src/stores/google/sync.ts`
//! (its database adapter) and `apps/server/src/stores/rejected.ts` (rejected requests and their
//! rate limits). The pure decisions live in `fr-stores`:
//! [`fr_stores::google::decode_pubsub_data`], [`fr_stores::google::notification_type`],
//! [`fr_stores::google::sync_subscription`], [`fr_stores::google::sync_one_time`] and
//! [`fr_stores::google::voided_sync`]. Applying a purchase is the same
//! [`crate::receipts::apply_from_store`] pipeline as `POST /v1/receipts`, the Apple and the Stripe
//! notifications.
//!
//! What this route keeps from the TypeScript:
//!
//! - an unknown id, or an app that is not `play_store`, is 404
//!   `{"code":7259,"message":"No Google Play app with this id."}`;
//! - a body without a `message` object is 400 `{"code":7000,…}`;
//! - with `credentials.pubsub_audience`, the push must carry a Google-signed OIDC token for that
//!   audience (and, with `credentials.pubsub_service_account`, for that account); a missing or
//!   invalid token is a rejected request and 401 `{"code":7224,…}`, never `apps.last_notification_at`;
//! - `message.data` is base64 (standard or URL alphabet) JSON; when push authentication is not
//!   configured, unreadable data and another package name are rejected requests answered 200
//!   `{"status":"ignored"}`, so a shared Play topic may send other packages here forever;
//! - the row id is `gpn_{app}_{messageId}`, plus a hash of `message.data` without push
//!   authentication, so a junk message cannot take Google's real message id; a redelivery of a
//!   processed message is `{"status":"duplicate"}`, a redelivery of a failed one is processed again;
//! - `type` and `subtype` are Google's notification type and subscription id / SKU / product kind;
//! - a test message is `processed`; a pending purchase, a canceled pending purchase, a partial
//!   one-time refund and an unknown notification kind are `ignored`; a one-time `PURCHASED` re-reads
//!   `purchases.products`; a `voidedPurchaseNotification` refunds the current subscription period or
//!   the one-time purchase; every other subscription notification re-reads
//!   `purchases.subscriptionsv2`;
//! - an unknown purchase is `unknown_purchase` and creates nothing unless
//!   `credentials.track_new_purchases` is true; a purchase token Google does not know is
//!   `invalid_token` (200), rejected as a request without push authentication, and stored with
//!   `invalid purchase token: …` under it;
//! - our own or Google's temporary failures are 500 `{"code":7101,"message":"Temporary failure;
//!   Pub/Sub will retry."}` with `processed_at` still null;
//! - `apps.last_notification_at` moves only when the result is `processed`, like the TypeScript;
//! - `environment` is `sandbox`/`production` when the payload said, else null.
//!
//! Replay: the id above makes Pub/Sub's redelivery find the row. Unlike Apple, the TypeScript calls
//! a row that reached `processed_at` a duplicate even when it recorded an error (an invalid token
//! under push authentication is final); [`fr_db::notifications::record_google`] keeps that rule.
//!
//! Gaps of this block (for `prd/rust-migration/EVIDENCE.md`): the `PlayGateway`, `PlayTokenSource`
//! and `GoogleJwksSource` implementations live in the deployment crates (`fr-api-worker`,
//! `fr-api-node`); a bare router that injects none answers 500 for a Play read (Pub/Sub retries) and
//! 503 when it must verify a push token; a scheduled pause's `auto_resume_date` is written after
//! the apply, so the derived SUBSCRIPTION_PAUSED event is not recorded (the row and customer info
//! carry the date). A chain imported by order id (`needs_token_refresh:`) takes the token on its
//! first notification (`crate::imported_chains`). A replacement (`linkedPurchaseToken`
//! naming a stored chain) ends the old chain with PRODUCT_CHANGE through the receipt pipeline, and
//! a newly inserted notification is forwarded to `apps.notification_forward_url` after the answer.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use fr_core::ids::is_anonymous;
use fr_core::{PeriodType, Price, PriceIncreaseStatus, Store, SubscriptionCancelReason};
use fr_stores::apple::{
    Reported as AppleReported, VerifiedOneTime as AppleOneTime,
    VerifiedPurchase as AppleVerifiedPurchase, VerifiedSubscription as AppleSubscription,
};
use fr_stores::google::api::{GoogleApiError, GoogleErrorKind, ProductPurchase};
use fr_stores::google::map::{
    Catalog, Reported, VerifiedOneTime, VerifiedSubscription, line_item_of,
};
use fr_stores::google::sync::{
    OneTimeDisposition, OneTimePlan, OneTimeSyncOptions, SubscriptionDisposition, SubscriptionPlan,
    SubscriptionSyncOptions, SyncError, SyncResult, SyncStatus, VoidedSync, refund_one_time,
    sync_one_time, sync_subscription as sync_subscription_decision, voided_sync,
};
use fr_stores::google::{DeveloperNotification, VoidedPurchaseNotification};
use fr_stores::google_oidc::{GoogleTokenError, verify_pubsub_token};
use serde_json::{Value, json};

use crate::deferred::Deferred;
use crate::google_client::{GoogleJwksSource, PlayReader};
use crate::{AppState, receipts, rejected};

/// The store string of every `store_notifications` row here.
const STORE: &str = "play_store";
/// The 400 when the body is not a Pub/Sub push envelope.
const EXPECTED_MESSAGE: &str = "Expected a Pub/Sub push body with a message.";
/// The stored error / rejected reason of an unreadable `message.data`.
const INVALID_DATA: &str = "message.data is not a base64 JSON developer notification";
/// The 500 body: Pub/Sub retries anything but a 2xx.
const RETRY_MESSAGE: &str = "Temporary failure; Pub/Sub will retry.";
/// The 503 when Google's OIDC certificates cannot be read.
const SIGNING_KEYS_MESSAGE: &str = "Could not load Google's signing keys.";
/// The 401 message.
const PUSH_TOKEN_MESSAGE: &str = "The Pub/Sub push token is missing or invalid.";

/// The Google Play notification route.
pub(crate) fn routes() -> Router<AppState> {
    Router::new().route(
        "/v1/notifications/google/{app_id}",
        post(google_notification),
    )
}

async fn google_notification(
    state: State<AppState>,
    app_id: Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let deferred = Deferred::default();
    let mut response = handle_google_notification(state, app_id, headers, body, &deferred).await;
    deferred.attach(&mut response);
    response
}

async fn handle_google_notification(
    State(state): State<AppState>,
    Path(app_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
    deferred: &Deferred,
) -> Response {
    let now = state.now();
    let Some(database_url) = state.database_url() else {
        return store_problem();
    };
    let mut client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("google notification: connect failed: {error}");
            return store_problem();
        }
    };
    let app = match fr_db::notifications::notification_app(&client, &app_id).await {
        Ok(app) => app,
        Err(error) => {
            eprintln!("google notification: reading the app failed: {error}");
            return store_problem();
        }
    };
    let Some(app) = app.filter(|app| app.app_type == STORE) else {
        return json_status(
            StatusCode::NOT_FOUND,
            json!({ "code": crate::error::NOT_FOUND, "message": "No Google Play app with this id." }),
        );
    };
    // The service account is sealed; opened in memory for this request only. A key this server
    // cannot open reads as "no key": the message is still acknowledged or retried as Pub/Sub expects.
    let app = crate::store_secrets::with_store_secrets_or_none(&state, app);
    let raw = String::from_utf8_lossy(&body).into_owned();

    // Pub/Sub push authentication: an audience alone requires any Google-signed token; a service
    // account as well makes the token prove it was issued for the developer's own subscription.
    let audience = credential_string(&app.credentials, "pubsub_audience");
    let service_account = credential_string(&app.credentials, "pubsub_service_account");
    let authenticated = audience.is_some() && service_account.is_some();
    if let Some(audience) = &audience {
        let Some(source) = state.google_jwks() else {
            return signing_keys_problem();
        };
        match verify_push(source, &headers, audience, service_account.as_deref(), now).await {
            Ok(true) => {}
            Ok(false) => {
                if let Err(error) = rejected::log_rejected(
                    &client,
                    &app.id,
                    &app.project_id,
                    &headers,
                    now,
                    rejected::Rejection {
                        store: STORE,
                        raw: &raw,
                        error: "rejected: the Pub/Sub push token is missing or invalid",
                        notification_type: None,
                        subtype: None,
                    },
                )
                .await
                {
                    eprintln!("google notification: storing a rejected push failed: {error}");
                    return store_problem();
                }
                // Past the limit the request is simply not kept; the answer stays 401.
                return json_status(
                    StatusCode::UNAUTHORIZED,
                    json!({ "code": crate::error::INVALID_AUTH_TOKEN, "message": PUSH_TOKEN_MESSAGE }),
                );
            }
            Err(()) => return signing_keys_problem(),
        }
    }

    let envelope: Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(_) => return bad_request(EXPECTED_MESSAGE),
    };
    let Some(message) = envelope.get("message").filter(|value| value.is_object()) else {
        return bad_request(EXPECTED_MESSAGE);
    };
    let data = message.get("data");
    let notification = data
        .and_then(Value::as_str)
        .and_then(fr_stores::google::decode_pubsub_data);
    let (notification_type, subtype) = fr_stores::google::notification_type(notification.as_ref());

    // Without push authentication, a message that is not a developer notification for this app is
    // someone else's: rejected before it is stored, so it never takes a message id.
    if !authenticated {
        let problem = if notification.is_none() {
            Some(INVALID_DATA.to_owned())
        } else {
            let package = notification
                .as_ref()
                .and_then(|notification| notification.package_name.as_deref())
                .filter(|package| !package.is_empty());
            match (
                package,
                app.bundle_id.as_deref().filter(|id| !id.is_empty()),
            ) {
                (Some(package), Some(bundle)) if package != bundle => Some(format!(
                    "package {package} does not match the app's {bundle}"
                )),
                _ => None,
            }
        };
        if let Some(problem) = problem {
            if let Err(error) = rejected::log_rejected(
                &client,
                &app.id,
                &app.project_id,
                &headers,
                now,
                rejected::Rejection {
                    store: STORE,
                    raw: &raw,
                    error: &format!("rejected: {problem}"),
                    notification_type: notification_type.as_deref(),
                    subtype: subtype.as_deref(),
                },
            )
            .await
            {
                eprintln!("google notification: storing a rejected request failed: {error}");
                return store_problem();
            }
            // Over the limit it is not kept; the answer is the same, because a shared Play topic
            // sends other packages here for good.
            return json_status(StatusCode::OK, json!({ "status": "ignored" }));
        }
    }

    let message_id = message_id_of(message).unwrap_or_else(rejected::random_hex_32);
    let id = if authenticated {
        format!("gpn_{}_{message_id}", app.id)
    } else {
        format!("gpn_{}_{message_id}_{}", app.id, data_hash(data))
    };
    match fr_db::notifications::record_google(
        &client,
        &fr_db::notifications::NewNotification {
            id: &id,
            project_id: &app.project_id,
            app_id: &app.id,
            store: STORE,
            body: &raw,
            received_at: now,
        },
    )
    .await
    {
        Ok(fr_db::notifications::Recorded::AlreadyProcessed) => {
            return json_status(StatusCode::OK, json!({ "status": "duplicate" }));
        }
        Ok(fr_db::notifications::Recorded::Inserted) => {
            // Only a message this delivery inserted is forwarded (`inserted.length`).
            if let Some(url) = app.notification_forward_url.as_deref() {
                crate::store_forward::forward_unguarded(
                    &state,
                    deferred,
                    url,
                    &id,
                    &raw,
                    "application/json",
                );
            }
        }
        Ok(fr_db::notifications::Recorded::Retried) => {}
        Err(error) => {
            eprintln!("google notification: storing the request failed: {error}");
            return store_problem();
        }
    }

    // An unreadable payload has no type at all (`typeOf(null)` is `{type: null}`); a decoded payload
    // with no known notification is `UNKNOWN`.
    if let Some(notification_type) = notification_type.as_deref()
        && let Err(error) = fr_db::notifications::classify(
            &client,
            &id,
            notification_type,
            subtype.as_deref(),
            None,
        )
        .await
    {
        eprintln!("google notification: classifying the request failed: {error}");
        return store_problem();
    }

    let Some(notification) = notification else {
        if let Err(error) = fr_db::notifications::mark_processed(&client, &id, now).await {
            eprintln!("google notification: marking an unreadable message failed: {error}");
            return store_problem();
        }
        if let Err(error) = fr_db::notifications::set_error(&client, &id, INVALID_DATA).await {
            eprintln!("google notification: storing the failure failed: {error}");
            return store_problem();
        }
        return json_status(StatusCode::OK, json!({ "status": "ignored" }));
    };
    if let (Some(package), Some(bundle)) = (
        notification
            .package_name
            .as_deref()
            .filter(|name| !name.is_empty()),
        app.bundle_id.as_deref().filter(|id| !id.is_empty()),
    ) && package != bundle
    {
        let message = format!("package {package} does not match the app's {bundle}");
        if let Err(error) = fr_db::notifications::mark_processed(&client, &id, now).await {
            eprintln!("google notification: marking another package failed: {error}");
            return store_problem();
        }
        if let Err(error) = fr_db::notifications::set_error(&client, &id, &message).await {
            eprintln!("google notification: storing the failure failed: {error}");
            return store_problem();
        }
        return json_status(StatusCode::OK, json!({ "status": "ignored" }));
    }

    let event_time = event_time(&notification, now);
    match handle(&state, &mut client, &app, &notification, event_time, now).await {
        Ok(result) => {
            let environment = result
                .sandbox
                .map(|sandbox| if sandbox { "sandbox" } else { "production" });
            if let Err(error) = fr_db::notifications::finish(&client, &id, now, environment).await {
                eprintln!("google notification: marking processed failed: {error}");
                return store_problem();
            }
            if result.status == SyncStatus::Processed
                && let Err(error) =
                    fr_db::notifications::touch_app_last_notification(&client, &app.id, now).await
            {
                eprintln!("google notification: updating last_notification_at failed: {error}");
                return store_problem();
            }
            json_status(StatusCode::OK, json!({ "status": result.status.as_str() }))
        }
        Err(Failure::InvalidToken(message)) => {
            let record_error = format!("invalid purchase token: {message}");
            if authenticated {
                // Google proved the message came from the developer's subscription: the token is
                // simply gone, so this is a final answer, not a request to reject.
                if let Err(error) = fr_db::notifications::mark_processed(&client, &id, now).await {
                    eprintln!("google notification: marking an invalid token failed: {error}");
                    return store_problem();
                }
                if let Err(error) =
                    fr_db::notifications::set_error(&client, &id, &record_error).await
                {
                    eprintln!("google notification: storing the failure failed: {error}");
                    return store_problem();
                }
            } else if let Err(error) = rejected::demote_to_rejected(
                &client,
                &app.id,
                &id,
                &headers,
                now,
                STORE,
                &format!("rejected: {record_error}"),
            )
            .await
            {
                eprintln!("google notification: demoting an invalid token failed: {error}");
                return store_problem();
            }
            json_status(StatusCode::OK, json!({ "status": "invalid_token" }))
        }
        Err(Failure::Internal(cause)) => {
            eprintln!("Google notification {id} failed: {cause}");
            if let Err(error) = fr_db::notifications::set_error(&client, &id, &cause).await {
                eprintln!("google notification: storing the failure failed: {error}");
            }
            store_problem()
        }
    }
}

/// Why a notification could not be applied: a token Google no longer knows (200 `invalid_token`)
/// or our own/Google's temporary failure (500, Pub/Sub retries).
#[derive(Debug)]
pub(crate) enum Failure {
    InvalidToken(String),
    Internal(String),
}

impl From<GoogleApiError> for Failure {
    fn from(error: GoogleApiError) -> Self {
        match error.kind {
            GoogleErrorKind::InvalidToken => Self::InvalidToken(error.message),
            GoogleErrorKind::Credentials
            | GoogleErrorKind::Transient
            | GoogleErrorKind::Conflict => Self::Internal(error.message),
        }
    }
}

impl From<fr_db::models::QueryError> for Failure {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Internal(error.to_string())
    }
}

/// `handle`: the pure dispatch to the Play reads.
async fn handle(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    notification: &DeveloperNotification,
    event_time: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<SyncResult, Failure> {
    if notification.test_notification.is_some() {
        return Ok(SyncResult::new(SyncStatus::Processed, None));
    }
    if let Some(subscription) = &notification.subscription_notification {
        let token = subscription.purchase_token.trim();
        if token.is_empty() || subscription.notification_type == 20 {
            return Ok(SyncResult::new(SyncStatus::Ignored, None));
        }
        return match subscription.notification_type {
            // SUBSCRIPTION_REVOKED: a refund of the current period.
            12 => {
                sync_subscription(
                    state,
                    client,
                    app,
                    token,
                    Some(event_time.min(now)),
                    None,
                    None,
                    now,
                )
                .await
            }
            // SUBSCRIPTION_PAUSE_SCHEDULE_CHANGED: v1 carries the resume time v2 omits.
            11 => {
                sync_subscription(
                    state,
                    client,
                    app,
                    token,
                    None,
                    None,
                    subscription.subscription_id.clone(),
                    now,
                )
                .await
            }
            _ => sync_subscription(state, client, app, token, None, None, None, now).await,
        };
    }
    if let Some(one_time) = &notification.one_time_product_notification {
        let token = one_time.purchase_token.trim();
        let Some(sku) = one_time
            .sku
            .as_deref()
            .map(str::trim)
            .filter(|sku| !sku.is_empty())
        else {
            return Ok(SyncResult::new(SyncStatus::Ignored, None));
        };
        if one_time.notification_type != 1 || token.is_empty() {
            return Ok(SyncResult::new(SyncStatus::Ignored, None));
        }
        return sync_one_time_purchase(state, client, app, sku, token, now).await;
    }
    if let Some(voided) = &notification.voided_purchase_notification {
        return apply_voided(state, client, app, voided, event_time, now).await;
    }
    Ok(SyncResult::new(SyncStatus::Ignored, None))
}

/// `syncSubscription`: re-read the chain from Google and apply it.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn sync_subscription(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    token: &str,
    refund_at: Option<DateTime<Utc>>,
    voided_order_id: Option<String>,
    pause_schedule_for: Option<String>,
    now: DateTime<Utc>,
) -> Result<SyncResult, Failure> {
    let reader = PlayReader::for_app(state, app).await?;
    let api = reader.api();
    let auth = reader.auth();
    let mut row =
        fr_db::purchases::subscription_by_store_key(client, &app.project_id, STORE, token).await?;
    let payload = match api.get_subscription_v2(auth, token).await {
        Ok(payload) => Some(payload),
        // A voided purchase can outlive its token (60 days after expiry): refund from what we stored.
        Err(error)
            if error.kind == GoogleErrorKind::InvalidToken
                && refund_at.is_some()
                && row.is_some() =>
        {
            None
        }
        Err(error) => return Err(Failure::from(error)),
    };
    // A chain imported by order id (no token yet) takes this token: its order ids, or those of the
    // token it replaced, match (`adoptImportedChain`).
    if let Some(subscription) = payload.as_ref()
        && row.is_none()
    {
        let order_ids: Vec<String> = [
            subscription.latest_order_id.clone(),
            line_item_of(subscription).and_then(|item| item.latest_successful_order_id.clone()),
        ]
        .into_iter()
        .flatten()
        .filter(|order_id| !order_id.is_empty())
        .collect();
        let linked = subscription.linked_purchase_token.as_deref();
        let mut replaced_order_ids = Vec::new();
        if let Some(linked) = linked
            && fr_db::purchases::subscription_by_store_key(client, &app.project_id, STORE, linked)
                .await?
                .is_none()
        {
            replaced_order_ids = replaced_order_ids_of(&reader, linked)
                .await
                .map_err(Failure::from)?;
        }
        crate::imported_chains::adopt_imported_chain(
            client,
            &app.project_id,
            &crate::imported_chains::ChainIds {
                store: STORE,
                store_key: token,
                chain_transaction_ids: order_ids,
                replaces_store_key: linked,
                replaced_order_ids,
                ..Default::default()
            },
            None,
        )
        .await?;
        row = fr_db::purchases::subscription_by_store_key(client, &app.project_id, STORE, token)
            .await?;
    }
    let linked_row = match payload
        .as_ref()
        .and_then(|subscription| subscription.linked_purchase_token.as_deref())
    {
        Some(linked) => {
            fr_db::purchases::subscription_by_store_key(client, &app.project_id, STORE, linked)
                .await?
        }
        None => None,
    };
    // The new token's purchase belongs to the customer of the chain it replaced.
    let linked_customer_hint = if row.is_none() {
        match &linked_row {
            Some(linked) => app_user_id_of(client, &linked.customer_id).await?,
            None => None,
        }
    } else {
        None
    };
    let stored = row.as_ref().map(row_to_verified_subscription);
    let create_if_unknown = app.credentials.get("track_new_purchases") == Some(&Value::Bool(true));
    let options = SubscriptionSyncOptions {
        create_if_unknown,
        linked_customer_hint: linked_customer_hint.clone(),
        refund_at,
        voided_order_id,
        pause_schedule_for,
    };
    let catalog = PlayCatalog::load(client, &app.id).await?;
    let decision = sync_subscription_decision(
        payload.as_ref(),
        token,
        stored.as_ref(),
        &options,
        &catalog,
        now,
    )
    .map_err(|error| match error {
        SyncError::UnknownToken => Failure::InvalidToken(error.to_string()),
        SyncError::Map(error) => Failure::Internal(error.to_string()),
    })?;
    let result = decision.result;
    let SubscriptionDisposition::Apply(plan) = decision.disposition else {
        // Ignored (pending payment) or a replacement cancellation of a stored chain: the new token's
        // sync ends the old chain, this notification changes nothing.
        return Ok(result);
    };
    let SubscriptionPlan {
        mut purchase,
        renewal_of_ended_chain,
        create_if_unknown,
        pause_schedule_for,
        clear_expired_event_at,
        acknowledge,
        ..
    } = *plan;

    // A scheduled pause's resume time is only on the v1 subscription.
    if let Some(subscription_id) = pause_schedule_for {
        match api.get_subscription_v1(auth, &subscription_id, token).await {
            Ok(v1) => {
                purchase.auto_resume_date = v1
                    .auto_resume_time_millis
                    .as_deref()
                    .and_then(|value| value.parse::<i64>().ok())
                    .and_then(DateTime::from_timestamp_millis);
            }
            Err(error) if error.kind == GoogleErrorKind::InvalidToken => {}
            Err(error) => return Err(Failure::from(error)),
        }
    }
    // A purchase that replaced another one ends the old chain where Google says it did; with no
    // stored chain to end, the link is dropped.
    if let Some(linked) = &linked_row {
        purchase.replaced_expires_date = replaced_expiry(&reader, &linked.store_key)
            .await
            .map_err(Failure::from)?;
    } else {
        purchase.replaces_store_key = None;
    }
    // A new order on a chain whose access had ended is Google renewing it: moving the stored end to
    // `now` keeps the derived event a RENEWAL, exactly like the TypeScript.
    if renewal_of_ended_chain {
        fr_db::purchases::set_subscription_expires_date(client, &app.project_id, STORE, token, now)
            .await?;
    }
    let sandbox = purchase.is_sandbox;
    let auto_resume_date = purchase.auto_resume_date;
    let cancel_survey_reason = purchase.cancel_survey_reason.clone();
    let store_purchase = AppleVerifiedPurchase::Subscription(to_apple_subscription(&purchase));
    let applied = receipts::apply_from_store(
        client,
        &app.project_id,
        &app.id,
        &store_purchase,
        now,
        create_if_unknown,
        linked_customer_hint.as_deref(),
        None,
    )
    .await
    .map_err(|error| Failure::Internal(error.to_string()))?;
    if clear_expired_event_at {
        fr_db::purchases::clear_expired_event_at(client, &app.project_id, STORE, token).await?;
    }
    // The generic purchase shape carries neither Google field; write them once the row exists.
    fr_db::purchases::set_subscription_auto_resume_date(
        client,
        &app.project_id,
        STORE,
        token,
        auto_resume_date,
    )
    .await?;
    match cancel_survey_reason {
        Reported::Unstated => {}
        Reported::Absent => {
            fr_db::purchases::set_subscription_cancel_survey_reason(
                client,
                &app.project_id,
                STORE,
                token,
                None,
            )
            .await?;
        }
        Reported::Present(reason) => {
            fr_db::purchases::set_subscription_cancel_survey_reason(
                client,
                &app.project_id,
                STORE,
                token,
                Some(&reason),
            )
            .await?;
        }
    }
    if acknowledge {
        let subscription_id = payload
            .as_ref()
            .and_then(line_item_of)
            .and_then(|item| item.product_id.as_deref())
            .filter(|product_id| !product_id.is_empty());
        if let Some(subscription_id) = subscription_id {
            api.acknowledge_subscription(auth, subscription_id, token)
                .await
                .map_err(|error| {
                    Failure::Internal(format!("acknowledging the purchase failed: {error}"))
                })?;
        }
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

/// `replacedInfo(...).orderIds`: the order ids Google reports for a replaced purchase token
/// (`latestOrderId`, the line item's `latestSuccessfulOrderId`), none when Google no longer knows it.
async fn replaced_order_ids_of(
    reader: &PlayReader,
    old_token: &str,
) -> Result<Vec<String>, GoogleApiError> {
    match reader
        .api()
        .get_subscription_v2(reader.auth(), old_token)
        .await
    {
        Ok(subscription) => Ok([
            subscription.latest_order_id.clone(),
            line_item_of(&subscription).and_then(|item| item.latest_successful_order_id.clone()),
        ]
        .into_iter()
        .flatten()
        .filter(|order_id| !order_id.is_empty())
        .collect()),
        Err(error) if error.kind == GoogleErrorKind::InvalidToken => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// `replacedInfo`: a replaced purchase token's end of access and its order ids (`None` and no ids
/// when Google no longer knows the token), from one read.
pub(crate) async fn replaced_info(
    reader: &PlayReader,
    old_token: &str,
) -> Result<(Option<DateTime<Utc>>, Vec<String>), GoogleApiError> {
    match reader
        .api()
        .get_subscription_v2(reader.auth(), old_token)
        .await
    {
        Ok(subscription) => {
            let item = line_item_of(&subscription);
            let expiry = item
                .and_then(|item| fr_stores::google::map::parse_date(item.expiry_time.as_deref()));
            let order_ids = [
                subscription.latest_order_id.clone(),
                item.and_then(|item| item.latest_successful_order_id.clone()),
            ]
            .into_iter()
            .flatten()
            .filter(|order_id| !order_id.is_empty())
            .collect();
            Ok((expiry, order_ids))
        }
        Err(error) if error.kind == GoogleErrorKind::InvalidToken => Ok((None, Vec::new())),
        Err(error) => Err(error),
    }
}

/// `replacedInfo(...).expiry`: a replaced purchase token's end of access, or `None` when Google no
/// longer knows the token.
pub(crate) async fn replaced_expiry(
    reader: &PlayReader,
    old_token: &str,
) -> Result<Option<DateTime<Utc>>, GoogleApiError> {
    match reader
        .api()
        .get_subscription_v2(reader.auth(), old_token)
        .await
    {
        Ok(subscription) => Ok(line_item_of(&subscription)
            .and_then(|item| fr_stores::google::map::parse_date(item.expiry_time.as_deref()))),
        Err(error) if error.kind == GoogleErrorKind::InvalidToken => Ok(None),
        Err(error) => Err(error),
    }
}

/// `syncOneTime`: a one-time product purchase notification.
async fn sync_one_time_purchase(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    sku: &str,
    token: &str,
    now: DateTime<Utc>,
) -> Result<SyncResult, Failure> {
    let reader = PlayReader::for_app(state, app).await?;
    let api = reader.api();
    let auth = reader.auth();
    let purchase: ProductPurchase = api
        .get_product(auth, sku, token)
        .await
        .map_err(Failure::from)?;
    let transaction_id = purchase
        .order_id
        .as_deref()
        .map(str::trim)
        .filter(|order_id| !order_id.is_empty())
        .unwrap_or(token);
    let stored_row = fr_db::purchases::non_subscription_by_store_transaction(
        client,
        &app.project_id,
        STORE,
        transaction_id,
    )
    .await?;
    let stored = stored_row.as_ref().map(row_to_verified_one_time);
    let catalog = PlayCatalog::load(client, &app.id).await?;
    let create_if_unknown = app.credentials.get("track_new_purchases") == Some(&Value::Bool(true));
    let decision = sync_one_time(
        &purchase,
        sku,
        token,
        stored.as_ref(),
        OneTimeSyncOptions { create_if_unknown },
        &catalog,
        now,
    );
    let result = decision.result;
    let OneTimeDisposition::Apply(plan) = decision.disposition else {
        return Ok(result);
    };
    let OneTimePlan {
        purchase,
        acknowledge,
        create_if_unknown,
    } = *plan;
    let sandbox = purchase.is_sandbox;
    let store_purchase = AppleVerifiedPurchase::NonSubscription(to_apple_one_time(&purchase));
    let applied = receipts::apply_from_store(
        client,
        &app.project_id,
        &app.id,
        &store_purchase,
        now,
        create_if_unknown,
        None,
        None,
    )
    .await
    .map_err(|error| Failure::Internal(error.to_string()))?;
    if acknowledge {
        api.acknowledge_product(auth, sku, token)
            .await
            .map_err(|error| {
                Failure::Internal(format!("acknowledging the purchase failed: {error}"))
            })?;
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

/// `applyVoided`: a refund, chargeback or revocation.
pub(crate) async fn apply_voided(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    notification: &VoidedPurchaseNotification,
    event_time: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<SyncResult, Failure> {
    match voided_sync(notification, event_time, now) {
        VoidedSync::Ignored => Ok(SyncResult::new(SyncStatus::Ignored, None)),
        VoidedSync::RefundSubscription {
            token,
            refund_at,
            voided_order_id,
        } => {
            sync_subscription(
                state,
                client,
                app,
                &token,
                Some(refund_at),
                voided_order_id,
                None,
                now,
            )
            .await
        }
        VoidedSync::RefundOneTime { ids, refund_at } => {
            let mut found = None;
            for id in &ids {
                if let Some(row) = fr_db::purchases::non_subscription_by_store_transaction(
                    client,
                    &app.project_id,
                    STORE,
                    id,
                )
                .await?
                {
                    found = Some(row);
                    break;
                }
            }
            let Some(row) = found else {
                return Ok(SyncResult::new(SyncStatus::UnknownPurchase, None));
            };
            let purchase = refund_one_time(&row_to_verified_one_time(&row), refund_at);
            let sandbox = purchase.is_sandbox;
            let store_purchase =
                AppleVerifiedPurchase::NonSubscription(to_apple_one_time(&purchase));
            receipts::apply_from_store(
                client,
                &app.project_id,
                &app.id,
                &store_purchase,
                now,
                false,
                None,
                None,
            )
            .await
            .map_err(|error| Failure::Internal(error.to_string()))?;
            Ok(SyncResult::new(SyncStatus::Processed, Some(sandbox)))
        }
    }
}

/// The catalog facts Google cannot tell us (`productInfo(appId)`).
struct PlayCatalog {
    products: Vec<fr_db::catalog::ProductRow>,
}

impl PlayCatalog {
    async fn load(client: &fr_db::Client, app_id: &str) -> Result<Self, fr_db::models::QueryError> {
        Ok(Self {
            products: fr_db::catalog::products_for_app(client, app_id).await?,
        })
    }

    /// A product by its store id, or by the subscription row that names it (`pro` finds
    /// `pro:monthly`).
    fn find(&self, store_id: &str) -> Option<&fr_db::catalog::ProductRow> {
        self.products
            .iter()
            .find(|product| product.store_identifier == store_id)
            .or_else(|| {
                self.products.iter().find(|product| {
                    product
                        .store_identifier
                        .strip_prefix(store_id)
                        .is_some_and(|rest| rest.starts_with(':'))
                })
            })
    }
}

impl Catalog for PlayCatalog {
    fn product_type(&self, store_id: &str) -> Option<&str> {
        self.find(store_id)
            .map(|product| product.product_type.as_str())
    }

    fn product_duration(&self, store_id: &str) -> Option<&str> {
        self.find(store_id)
            .and_then(|product| product.duration.as_deref())
    }
}

/// `rowToVerified`: the stored chain shaped as the verified purchase the sync merges against.
fn row_to_verified_subscription(row: &fr_db::models::SubscriptionRow) -> VerifiedSubscription {
    VerifiedSubscription {
        store: Store::PlayStore,
        store_key: row.store_key.clone(),
        product_identifier: row.product_identifier.clone(),
        product_plan_identifier: row.product_plan_identifier.clone(),
        is_sandbox: row.is_sandbox,
        purchase_date: row.purchase_date,
        original_purchase_date: row.original_purchase_date,
        expires_date: row.expires_date,
        period_type: row.period_type.parse().unwrap_or(PeriodType::Normal),
        unsubscribe_detected_at: row.unsubscribe_detected_at,
        billing_issues_detected_at: row.billing_issues_detected_at,
        grace_period_expires_date: row.grace_period_expires_date,
        refunded_at: row.refunded_at,
        auto_resume_date: row.auto_resume_date,
        store_transaction_id: row
            .store_transaction_id
            .clone()
            .unwrap_or_else(|| row.store_key.clone()),
        original_transaction_id: row.original_transaction_id.clone(),
        price: row_price(row.price_amount, row.price_currency.as_deref()),
        country_code: row.country_code.clone(),
        auto_renew_product_id: row.auto_renew_product_id.clone(),
        cancel_reason: row
            .cancel_reason
            .as_deref()
            .and_then(|reason| reason.parse::<SubscriptionCancelReason>().ok()),
        cancel_survey_reason: match &row.cancel_survey_reason {
            Some(reason) => Reported::Present(reason.clone()),
            None => Reported::Unstated,
        },
        price_increase_status: row
            .price_increase_status
            .as_deref()
            .and_then(|status| status.parse::<PriceIncreaseStatus>().ok()),
        replaces_store_key: None,
        replaced_expires_date: None,
        replaced_order_ids: None,
        offer_type: row
            .offer_type
            .as_deref()
            .and_then(|offer| offer.parse().ok()),
        offer_id: row.offer_id.clone(),
    }
}

/// `nonSubToVerified`: the stored one-time purchase shaped as the verified purchase.
fn row_to_verified_one_time(row: &fr_db::models::NonSubscriptionRow) -> VerifiedOneTime {
    VerifiedOneTime {
        store: Store::PlayStore,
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

/// The Apple-shaped purchase `apply_from_store` takes. Both shapes carry the fields the purchase
/// pipeline reads, the replaced chain (`replacesStoreKey`, `replacedExpiresDate`) included; the
/// Play-only fields (the replaced order ids, the cancel survey) are written around it or documented
/// as gaps.
pub(crate) fn to_apple_subscription(purchase: &VerifiedSubscription) -> AppleSubscription {
    AppleSubscription {
        store: purchase.store,
        store_key: purchase.store_key.clone(),
        product_identifier: purchase.product_identifier.clone(),
        product_plan_identifier: purchase.product_plan_identifier.clone(),
        is_sandbox: purchase.is_sandbox,
        purchase_date: purchase.purchase_date,
        original_purchase_date: purchase.original_purchase_date,
        expires_date: purchase.expires_date,
        period_type: purchase.period_type,
        ownership_type: fr_core::OwnershipType::Purchased,
        unsubscribe_detected_at: purchase.unsubscribe_detected_at,
        billing_issues_detected_at: purchase.billing_issues_detected_at,
        grace_period_expires_date: purchase.grace_period_expires_date,
        refunded_at: purchase.refunded_at,
        store_transaction_id: purchase.store_transaction_id.clone(),
        original_transaction_id: purchase
            .original_transaction_id
            .clone()
            .unwrap_or_else(|| purchase.store_key.clone()),
        price: purchase.price.clone(),
        country_code: purchase.country_code.clone(),
        auto_renew_product_id: purchase.auto_renew_product_id.clone(),
        // Google's snapshot always states the current consent state and, while auto-renew is off, the
        // reason: an absent value clears what we stored (the TypeScript's `null`).
        price_increase_status: match purchase.price_increase_status {
            Some(status) => AppleReported::Present(status),
            None => AppleReported::Absent,
        },
        cancel_reason: match (
            purchase.unsubscribe_detected_at.is_some(),
            purchase.cancel_reason,
        ) {
            (true, Some(reason)) => AppleReported::Present(reason),
            (true, None) => AppleReported::Absent,
            (false, _) => AppleReported::Unstated,
        },
        offer_type: purchase.offer_type,
        offer_id: purchase.offer_id.clone(),
        eligible_win_back_offer_ids: AppleReported::Unstated,
        app_account_token: None,
        revocation_reason: None,
        replaces_store_key: purchase.replaces_store_key.clone(),
        replaced_expires_date: purchase.replaced_expires_date,
        auto_resume_date: purchase.auto_resume_date,
        chain_transaction_ids: Vec::new(),
        replaced_order_ids: Vec::new(),
        plan_and_offer_unstated: false,
    }
}

pub(crate) fn to_apple_one_time(purchase: &VerifiedOneTime) -> AppleOneTime {
    AppleOneTime {
        store: purchase.store,
        product_identifier: purchase.product_identifier.clone(),
        store_transaction_id: purchase.store_transaction_id.clone(),
        is_sandbox: purchase.is_sandbox,
        is_consumable: purchase.is_consumable,
        purchase_date: purchase.purchase_date,
        refunded_at: purchase.refunded_at,
        price: purchase.price.clone(),
        country_code: purchase.country_code.clone(),
        app_account_token: None,
        revocation_reason: None,
    }
}

/// `appUserIdOf`: a non-anonymous alias when the customer has one, else any alias.
async fn app_user_id_of(
    client: &fr_db::Client,
    customer_id: &str,
) -> Result<Option<String>, fr_db::models::QueryError> {
    let aliases = fr_db::models::aliases_of(client, customer_id).await?;
    Ok(aliases
        .iter()
        .find(|alias| !is_anonymous(alias))
        .cloned()
        .or_else(|| aliases.first().cloned()))
}

/// `msg.messageId ?? msg.message_id ?? crypto.randomUUID()`, stringified like the TypeScript.
fn message_id_of(message: &Value) -> Option<String> {
    ["messageId", "message_id"].iter().find_map(|key| {
        message
            .get(*key)
            .filter(|value| !value.is_null())
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string())
            })
    })
}

/// `dataHash`: SHA-256 of the `data` string (empty when it is not a string), first 8 bytes as hex.
fn data_hash(data: Option<&Value>) -> String {
    let text = data.and_then(Value::as_str).unwrap_or("");
    fr_db::models::sha256_hex(text)[..16].to_owned()
}

/// `new Date(Number(eventTimeMillis))`, or `now` when it is absent or not a number.
fn event_time(notification: &DeveloperNotification, now: DateTime<Utc>) -> DateTime<Utc> {
    let Some(raw) = notification.event_time_millis.as_deref() else {
        return now;
    };
    if raw.is_empty() {
        return now;
    }
    let Ok(value) = raw.trim().parse::<f64>() else {
        return now;
    };
    if !value.is_finite() || value < i64::MIN as f64 || value > i64::MAX as f64 {
        return now;
    }
    DateTime::from_timestamp_millis(value.trunc() as i64).unwrap_or(now)
}

/// `credentials.pubsub_audience` / `pubsub_service_account`: a non-empty string.
fn credential_string(credentials: &Value, key: &str) -> Option<String> {
    credentials
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// The `Authorization` header's bearer token (`header.replace(/^Bearer\s+/i, "").trim()`).
fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let mut token = raw;
    if let Some(prefix) = token.get(..6)
        && prefix.eq_ignore_ascii_case("bearer")
        && token[6..].chars().next().is_some_and(char::is_whitespace)
    {
        token = token[6..].trim();
    }
    (!token.is_empty()).then(|| token.to_owned())
}

/// `verifyPushToken`: signature, issuer, audience, expiry and the optional service-account email.
/// `Err(())` is Google's certificate set failing to load (503); `Ok(false)` is a token that is not
/// Google's for this push (401).
async fn verify_push(
    source: &Arc<dyn GoogleJwksSource>,
    headers: &HeaderMap,
    audience: &str,
    service_account: Option<&str>,
    now: DateTime<Utc>,
) -> Result<bool, ()> {
    let Some(token) = bearer_token(headers) else {
        return Ok(false);
    };
    let jwks = source.fetch().await.map_err(|_| ())?;
    match verify_pubsub_token(&token, &jwks, audience, now.timestamp()) {
        Ok(claims) => Ok(service_account.is_none_or(|email| claims.matches_service_account(email))),
        // The TypeScript retries once with a forced refresh when no key matches the token's `kid`.
        Err(GoogleTokenError::UnknownKey) => {
            let jwks = source.fetch().await.map_err(|_| ())?;
            match verify_pubsub_token(&token, &jwks, audience, now.timestamp()) {
                Ok(claims) => {
                    Ok(service_account.is_none_or(|email| claims.matches_service_account(email)))
                }
                Err(_) => Ok(false),
            }
        }
        Err(_) => Ok(false),
    }
}

fn json_status(status: StatusCode, value: Value) -> Response {
    (status, Json(value)).into_response()
}

fn bad_request(message: &str) -> Response {
    json_status(
        StatusCode::BAD_REQUEST,
        json!({ "code": crate::error::BAD_REQUEST, "message": message }),
    )
}

fn store_problem() -> Response {
    json_status(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({ "code": crate::error::STORE_PROBLEM, "message": RETRY_MESSAGE }),
    )
}

fn signing_keys_problem() -> Response {
    json_status(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({ "code": crate::error::STORE_PROBLEM, "message": SIGNING_KEYS_MESSAGE }),
    )
}
