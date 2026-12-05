//! `POST /v1/notifications/amazon/{app_id}` (SNS) and `POST /v1/notifications/galaxy/{app_id}`
//! (Samsung Instant Server Notifications).
//!
//! Sources: `apps/server/src/stores/amazon/notifications.ts`, `amazon/sync.ts`, `amazon/sns.ts`,
//! `galaxy/notifications.ts`, `galaxy/sync.ts`, `galaxy/isn.ts`, `stores/rejected.ts` and the URLs
//! in `apps/server/src/routes/notifications.ts`. The pure protocol pieces live in `fr-stores`:
//! [`fr_stores::amazon::sns`] (SNS signatures, the canonical string, the SNS host allow-list) and
//! [`fr_stores::galaxy::isn`] (the RS256 notification JWT). Applying a purchase is the same
//! [`crate::receipts::apply_from_store`] pipeline as `POST /v1/receipts` and the other notification
//! routes.
//!
//! What the routes keep from the TypeScript:
//!
//! - an unknown id, or a non-Amazon/non-Galaxy app, is 404 `{"code":7259,…}`;
//! - Amazon: the body must be an SNS envelope whose `SigningCertURL` is an SNS host with a `.pem`
//!   path; the certificate is fetched (no redirects, 15 s timeout; one that verified a message is
//!   reused for 24 h) and its RSA PKCS#1 v1.5 signature
//!   over the canonical string must verify (SHA-1 for version 1, SHA-256 for version 2), also at the
//!   injected clock. A failed verification is a rejected request and 400; a certificate that could
//!   not be fetched is a rejected request and 503 so SNS retries;
//! - the topic must be the app's: `credentials.sns_topic_arn` when saved (only then is a message
//!   authenticated), else the first valid topic is kept as `credentials.sns_topic_arn_auto` and
//!   pinned; another topic is rejected;
//! - `SubscriptionConfirmation` fetches `SubscribeURL` (an SNS host only), answers
//!   `{"status":"confirmed"}` and moves `apps.last_notification_at`; `UnsubscribeConfirmation` and
//!   any other SNS type are `{"status":"ignored"}`;
//! - a redelivered SNS `MessageId` whose row reached `processed_at` is `{"status":"duplicate"}`
//!   without applying anything again;
//! - `Notification`: the receipt named by the message is re-read from RVS with the message's Amazon
//!   user id (RVS is the source of truth; the notification type only supplies what RVS cannot say,
//!   like a one-time refund before RVS shows the cancel date). RVS 410 refunds a one-time purchase
//!   or ends a subscription now; an unknown purchase creates nothing without
//!   `credentials.track_new_purchases`; a package mismatch is `ignored`;
//! - Galaxy: the body is an RS256 JWT; with `credentials.galaxy_iap_public_key` the signature must
//!   verify (5-minute clock tolerance), without it the body is only a trigger. `iss` must be
//!   Samsung's, `aud` the app's package id and `sub` the event. The purchase it names is always
//!   re-read from Samsung (receipt, and the Developer API for subscriptions);
//! - Galaxy events: `ITEM_PURCHASED`/`ITEM_REFUNDED`, the `ARS_*` subscription events,
//!   `ARS_UPDOWNGRADED` (the old chain renews into the new item), `TEST` (sandbox, processed) and
//!   `ORDER_HISTORY_DELETED` (ignored);
//! - a Galaxy row id is `galaxy_{app}_{event}_{purchase}_{iat}`, plus a hash of the body while the
//!   signature did not verify, so a forged body cannot take a real notification's id; a processed
//!   redelivery is `{"status":"duplicate"}`;
//! - `apps.last_notification_at` moves only when a notification concerned a purchase we know
//!   (`processed`);
//! - temporary failures are 500 `{"code":7101,…}` with `processed_at` still null, so the store
//!   retries.
//!
//! Credential failures (Amazon RVS 496, Samsung refusing the service account) are recorded in
//! `apps.credentials_status` with the shared `fr_db::stripe::record_credential_failure`, as the
//! TypeScript does.
//!
//! A newly inserted notification is forwarded to `apps.notification_forward_url` after the answer
//! (`forwardStoreNotification`, [`crate::store_forward`]): Amazon with `content-type: text/plain;
//! charset=UTF-8` and `x-amz-sns-message-type`, Galaxy with the request's content type (default
//! `text/plain`). An Amazon immediate tier change (`SUBSCRIPTION_MODIFIED_IMMEDIATE`) sets
//! `replaces_store_key`, so the receipt pipeline ends the cancelled chain of the same customer with
//! PRODUCT_CHANGE. Non-USD prices convert like a receipt's (`fr_db::fx::usd_value`).

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use fr_core::{PeriodType, Price, PriceIncreaseStatus, Store, SubscriptionCancelReason};
use fr_db::Executor;
use fr_stores::amazon::sns::{parse_sns, verify_sns};
use fr_stores::amazon::{
    AmazonApiError, AmazonErrorKind, MapContext as AmazonMap, VerifiedReceipt, map_receipt,
};
use fr_stores::apple::api::AppleMethod;
use fr_stores::apple::map::{Reported, VerifiedOneTime, VerifiedPurchase, VerifiedSubscription};
use fr_stores::galaxy::api::{GalaxyApi, GalaxyApiError, GalaxyCredentials, GalaxyErrorKind};
use fr_stores::galaxy::isn::{
    GalaxyNotification, GalaxyNotificationError, read_galaxy_notification,
};
use fr_stores::galaxy::map::{
    MapContext as GalaxyMap, is_subscription_receipt, map_item, map_subscription,
};
use fr_stores::google::map::Catalog;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::deferred::Deferred;
use crate::state::amazon_client;
use crate::state::galaxy_client;
use crate::{AppState, receipts, rejected};

/// The store string of every `store_notifications` row here.
const AMAZON: &str = "amazon";
const GALAXY: &str = "galaxy";
/// The 500 body: SNS and Samsung retry anything but a 2xx.
const RETRY_MESSAGE: &str = "Temporary failure; SNS will retry.";
const GALAXY_RETRY_MESSAGE: &str = "Temporary failure; try again.";

/// The Amazon SNS and Samsung ISN routes.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/notifications/amazon/{app_id}",
            post(amazon_notification),
        )
        .route(
            "/v1/notifications/galaxy/{app_id}",
            post(galaxy_notification),
        )
}

// ---- Amazon ------------------------------------------------------------------------------------

/// `AmazonNotification`: the JSON inside an SNS message, clamped to the fields the sync reads.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AmazonNotification {
    app_package_name: Option<String>,
    notification_type: Option<String>,
    app_user_id: Option<String>,
    receipt_id: Option<String>,
    related_receipts: Option<Value>,
    timestamp: Option<f64>,
    beta_product_transaction: Option<bool>,
    beta_product: Option<bool>,
}

impl AmazonNotification {
    fn cancelled_receipt_id(&self) -> Option<&str> {
        self.related_receipts
            .as_ref()
            .and_then(|receipts| receipts.get("cancelledReceiptId"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
    }
}

enum AmazonOutcome {
    Processed(Option<bool>),
    UnknownPurchase(Option<bool>),
    Ignored,
}

enum GalaxyOutcome {
    Processed(Option<bool>),
    UnknownPurchase(Option<bool>),
    Ignored,
}

enum SyncFailure {
    Amazon(AmazonApiError),
    Galaxy(GalaxyApiError),
    Db(String),
}

impl From<fr_db::models::QueryError> for SyncFailure {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Db(error.to_string())
    }
}

impl From<crate::error::SdkError> for SyncFailure {
    fn from(error: crate::error::SdkError) -> Self {
        Self::Db(error.to_string())
    }
}

async fn amazon_notification(
    state: State<AppState>,
    app_id: Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let deferred = Deferred::default();
    let mut response = handle_amazon_notification(state, app_id, headers, body, &deferred).await;
    deferred.attach(&mut response);
    response
}

async fn handle_amazon_notification(
    State(state): State<AppState>,
    Path(app_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
    deferred: &Deferred,
) -> Response {
    let now = state.now();
    let Some(database_url) = state.database_url() else {
        return store_problem(RETRY_MESSAGE);
    };
    let mut client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("amazon notification: connect failed: {error}");
            return store_problem(RETRY_MESSAGE);
        }
    };
    let app = match fr_db::notifications::notification_app(&client, &app_id).await {
        Ok(app) => app,
        Err(error) => {
            eprintln!("amazon notification: reading the app failed: {error}");
            return store_problem(RETRY_MESSAGE);
        }
    };
    let Some(app) = app.filter(|app| app.app_type == AMAZON) else {
        return json_status(
            StatusCode::NOT_FOUND,
            json!({ "code": crate::error::NOT_FOUND, "message": "No Amazon Appstore app with this id." }),
        );
    };
    let app = crate::store_secrets::with_store_secrets_or_none(&state, app);
    let raw = String::from_utf8_lossy(&body).into_owned();
    let Some(message) = parse_sns(&raw) else {
        return bad_request("Expected an Amazon SNS message.");
    };

    let notification: Option<AmazonNotification> = if message.kind == "Notification" {
        serde_json::from_str(&message.message).ok()
    } else {
        None
    };
    let notification_type = if message.kind == "Notification" {
        notification
            .as_ref()
            .and_then(|n| n.notification_type.clone())
            .unwrap_or_else(|| "UNKNOWN".to_owned())
    } else {
        match message.kind.as_str() {
            "SubscriptionConfirmation" => "SUBSCRIPTION_CONFIRMATION".to_owned(),
            "UnsubscribeConfirmation" => "UNSUBSCRIBE_CONFIRMATION".to_owned(),
            other => other.to_owned(),
        }
    };
    let subtype = notification
        .as_ref()
        .and_then(|n| n.receipt_id.as_deref())
        .map(|receipt| truncate(receipt, 120));

    // A message without a valid SNS signature from the app's topic is a rejected request.
    let reject = |status: StatusCode, error: String, answer: String| {
        let app = &app;
        let client = &client;
        let raw = &raw;
        let headers = &headers;
        let notification_type = notification_type.clone();
        let subtype = subtype.clone();
        async move {
            match rejected::log_rejected(
                client,
                &app.id,
                &app.project_id,
                headers,
                now,
                rejected::Rejection {
                    store: AMAZON,
                    raw,
                    error: &error,
                    notification_type: Some(&notification_type),
                    subtype: subtype.as_deref(),
                },
            )
            .await
            {
                Ok(Some(_)) => {}
                Ok(None) => return rejected::too_many_rejected(),
                Err(error) => {
                    eprintln!("amazon notification: storing a rejected message failed: {error}");
                    return store_problem(RETRY_MESSAGE);
                }
            }
            match status {
                StatusCode::SERVICE_UNAVAILABLE => json_status(
                    StatusCode::SERVICE_UNAVAILABLE,
                    json!({ "code": crate::error::STORE_PROBLEM, "message": answer }),
                ),
                _ => bad_request(&answer),
            }
        }
    };

    if let Err(error) = fr_stores::amazon::sns::check_envelope(&message) {
        return reject(
            StatusCode::BAD_REQUEST,
            format!("rejected: {}", error.message),
            error.message,
        )
        .await;
    }
    let cached = state
        .store_caches()
        .sns_certificate(&message.signing_cert_url, now);
    let fetched = match cached {
        Some(pem) => Ok((200, pem)),
        None => fetch_text(&state, &message.signing_cert_url).await,
    };
    let certificate = match fetched {
        Ok((200, body)) => body,
        Ok((status, _)) if status >= 500 => {
            return reject(
                StatusCode::SERVICE_UNAVAILABLE,
                format!("rejected: The SNS signing certificate answered {status}"),
                "Could not load the SNS signing certificate; SNS will retry.".to_owned(),
            )
            .await;
        }
        Ok((status, _)) => {
            let error = format!("The SNS signing certificate answered {status}");
            return reject(StatusCode::BAD_REQUEST, format!("rejected: {error}"), error).await;
        }
        Err(_) => {
            return reject(
                StatusCode::SERVICE_UNAVAILABLE,
                "rejected: The SNS signing certificate could not be fetched".to_owned(),
                "Could not load the SNS signing certificate; SNS will retry.".to_owned(),
            )
            .await;
        }
    };
    if let Err(error) = verify_sns(&message, &certificate, now) {
        let status = if error.transient {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::BAD_REQUEST
        };
        let answer = if error.transient {
            "Could not load the SNS signing certificate; SNS will retry.".to_owned()
        } else {
            error.message.clone()
        };
        return reject(status, format!("rejected: {}", error.message), answer).await;
    }
    // Only a certificate that verified a message is reused, so a bad fetch is never pinned.
    state
        .store_caches()
        .keep_sns_certificate(&message.signing_cert_url, &certificate, now);

    // Any AWS account can sign SNS messages: the message must come from the app's topic.
    let saved = credential_string(&app.credentials, "sns_topic_arn");
    let authenticated = saved.is_some();
    let mut pinned = saved.or_else(|| credential_string(&app.credentials, "sns_topic_arn_auto"));
    if pinned.is_none()
        && matches!(
            message.kind.as_str(),
            "SubscriptionConfirmation" | "Notification"
        )
        && is_topic_arn(&message.topic_arn)
    {
        let mut credentials = app.credentials.clone();
        if let Some(map) = credentials.as_object_mut() {
            map.insert(
                "sns_topic_arn_auto".to_owned(),
                Value::String(message.topic_arn.clone()),
            );
        }
        if let Err(error) = client
            .execute(
                "update apps set credentials = $2::jsonb where id = $1",
                &[&app.id, &credentials],
            )
            .await
        {
            eprintln!("amazon notification: pinning the SNS topic failed: {error}");
            return store_problem(RETRY_MESSAGE);
        }
        // Re-read: a concurrent confirmation may have pinned the topic first.
        pinned = match fr_db::notifications::notification_app(&client, &app.id).await {
            Ok(Some(fresh)) => credential_string(&fresh.credentials, "sns_topic_arn")
                .or_else(|| credential_string(&fresh.credentials, "sns_topic_arn_auto")),
            _ => Some(message.topic_arn.clone()),
        };
    }
    if pinned.as_deref() != Some(message.topic_arn.as_str()) {
        return reject(
            StatusCode::BAD_REQUEST,
            format!(
                "rejected: topic {} is not the app's SNS topic",
                message.topic_arn
            ),
            "This SNS topic is not the one configured for the app.".to_owned(),
        )
        .await;
    }

    let id = format!("amz_{}_{}", app.id, message.message_id);
    match fr_db::notifications::record_google(
        &client,
        &fr_db::notifications::NewNotification {
            id: &id,
            project_id: &app.project_id,
            app_id: &app.id,
            store: AMAZON,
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
            // Only a message this delivery inserted is forwarded (`inserted.length`).
            if let Some(url) = app.notification_forward_url.as_deref() {
                crate::store_forward::forward_store_notification(
                    &state,
                    deferred,
                    crate::store_forward::StoreForward {
                        url,
                        notification_id: &id,
                        raw: &raw,
                        headers: vec![
                            ("content-type", "text/plain; charset=UTF-8".to_owned()),
                            ("x-amz-sns-message-type", message.kind.clone()),
                        ],
                    },
                );
            }
        }
        Ok(fr_db::notifications::Recorded::Retried) => {}
        Err(error) => {
            eprintln!("amazon notification: storing the request failed: {error}");
            return store_problem(RETRY_MESSAGE);
        }
    }
    if let Err(error) =
        fr_db::notifications::classify(&client, &id, &notification_type, subtype.as_deref(), None)
            .await
    {
        eprintln!("amazon notification: classifying the request failed: {error}");
        return finish_error(&client, &id, RETRY_MESSAGE).await;
    }

    match message.kind.as_str() {
        "SubscriptionConfirmation" => {
            let Some(subscribe_url) = message
                .subscribe_url
                .as_deref()
                .filter(|url| fr_stores::amazon::sns::is_sns_host(url))
            else {
                settle_store_notification(
                    &client,
                    &app,
                    &id,
                    &headers,
                    now,
                    authenticated,
                    AMAZON,
                    "SubscribeURL is not an Amazon SNS URL".to_owned(),
                )
                .await;
                return bad_request("SubscribeURL is not an Amazon SNS URL.");
            };
            match fetch_text(&state, subscribe_url).await {
                Ok((status, _)) if (200..300).contains(&status) => {}
                outcome => {
                    let error = match outcome {
                        Ok((status, _)) => {
                            format!("confirming the SNS subscription failed: SNS answered {status}")
                        }
                        Err(error) => format!("confirming the SNS subscription failed: {error}"),
                    };
                    if authenticated {
                        let _ = fr_db::notifications::finish(&client, &id, now, None).await;
                        let _ = fr_db::notifications::set_error(&client, &id, &error).await;
                    } else {
                        settle_store_notification(
                            &client,
                            &app,
                            &id,
                            &headers,
                            now,
                            authenticated,
                            AMAZON,
                            error,
                        )
                        .await;
                    }
                    return json_status(
                        StatusCode::SERVICE_UNAVAILABLE,
                        json!({ "code": crate::error::STORE_PROBLEM, "message": "Confirming the subscription failed; SNS will retry." }),
                    );
                }
            }
            if let Err(error) = fr_db::notifications::finish(&client, &id, now, None).await {
                eprintln!("amazon notification: finishing the confirmation failed: {error}");
                return store_problem(RETRY_MESSAGE);
            }
            if let Err(error) =
                fr_db::notifications::touch_app_last_notification(&client, &app.id, now).await
            {
                eprintln!("amazon notification: updating last_notification_at failed: {error}");
                return store_problem(RETRY_MESSAGE);
            }
            return (StatusCode::OK, Json(json!({ "status": "confirmed" }))).into_response();
        }
        "Notification" => {}
        _ => {
            if let Err(error) = fr_db::notifications::finish(&client, &id, now, None).await {
                eprintln!("amazon notification: finishing an ignored message failed: {error}");
                return store_problem(RETRY_MESSAGE);
            }
            return (StatusCode::OK, Json(json!({ "status": "ignored" }))).into_response();
        }
    }

    let Some(notification) = notification else {
        settle_store_notification(
            &client,
            &app,
            &id,
            &headers,
            now,
            authenticated,
            AMAZON,
            "Message is not an Amazon Real-time Notification".to_owned(),
        )
        .await;
        return (StatusCode::OK, Json(json!({ "status": "ignored" }))).into_response();
    };
    if let Some(package) = notification
        .app_package_name
        .as_deref()
        .filter(|package| !package.is_empty())
        && let Some(bundle) = app.bundle_id.as_deref().filter(|bundle| !bundle.is_empty())
        && package != bundle
    {
        settle_store_notification(
            &client,
            &app,
            &id,
            &headers,
            now,
            authenticated,
            AMAZON,
            format!("package {package} does not match the app's {bundle}"),
        )
        .await;
        return (StatusCode::OK, Json(json!({ "status": "ignored" }))).into_response();
    }

    let event_time = notification
        .timestamp
        .filter(|timestamp| timestamp.is_finite())
        .and_then(|timestamp| DateTime::<Utc>::from_timestamp_millis(timestamp.trunc() as i64))
        .unwrap_or(now);
    match sync_amazon(&mut client, &app, &notification, event_time, now, &state).await {
        Ok(outcome) => {
            let (status, sandbox) = match outcome {
                AmazonOutcome::Processed(sandbox) => ("processed", sandbox),
                AmazonOutcome::UnknownPurchase(sandbox) => ("unknown_purchase", sandbox),
                AmazonOutcome::Ignored => ("ignored", None),
            };
            let environment = sandbox.map(|sandbox| if sandbox { "sandbox" } else { "production" });
            if let Err(error) = fr_db::notifications::finish(&client, &id, now, environment).await {
                eprintln!("amazon notification: finishing the request failed: {error}");
                return store_problem(RETRY_MESSAGE);
            }
            if status == "processed"
                && let Err(error) =
                    fr_db::notifications::touch_app_last_notification(&client, &app.id, now).await
            {
                eprintln!("amazon notification: updating last_notification_at failed: {error}");
                return store_problem(RETRY_MESSAGE);
            }
            (StatusCode::OK, Json(json!({ "status": status }))).into_response()
        }
        Err(SyncFailure::Amazon(error)) if error.kind == AmazonErrorKind::InvalidReceipt => {
            settle_store_notification(
                &client,
                &app,
                &id,
                &headers,
                now,
                authenticated,
                AMAZON,
                format!("invalid receipt: {}", error.message),
            )
            .await;
            (StatusCode::OK, Json(json!({ "status": "invalid_receipt" }))).into_response()
        }
        Err(failure) => {
            let message = failure.message();
            if let SyncFailure::Amazon(error) = &failure
                && error.kind == AmazonErrorKind::Credentials
                && let Err(error) =
                    fr_db::stripe::record_credential_failure(&client, &app.id, &error.message, now)
                        .await
            {
                eprintln!("amazon notification: recording the credential failure failed: {error}");
            }
            eprintln!("Amazon notification {id} failed: {message}");
            let _ = fr_db::notifications::set_error(&client, &id, &message).await;
            store_problem(RETRY_MESSAGE)
        }
    }
}

impl SyncFailure {
    fn message(&self) -> String {
        match self {
            Self::Amazon(error) => error.message.clone(),
            Self::Galaxy(error) => error.message.clone(),
            Self::Db(error) => error.clone(),
        }
    }
}

/// `syncAmazonNotification`: re-read the receipt and apply it, with the stored row's history.
async fn sync_amazon(
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    notification: &AmazonNotification,
    event_time: DateTime<Utc>,
    now: DateTime<Utc>,
    state: &AppState,
) -> Result<AmazonOutcome, SyncFailure> {
    let Some(rvs) = amazon_client::rvs(state) else {
        return Err(SyncFailure::Amazon(AmazonApiError::new(
            AmazonErrorKind::Transient,
            "No Amazon transport is configured for this deployment.",
            0,
        )));
    };
    let (Some(receipt_id), Some(user_id)) = (
        notification
            .receipt_id
            .as_deref()
            .filter(|id| !id.is_empty()),
        notification
            .app_user_id
            .as_deref()
            .filter(|id| !id.is_empty()),
    ) else {
        return Ok(AmazonOutcome::Ignored);
    };
    let at = event_time.min(now);
    let track = app.credentials.get("track_new_purchases") == Some(&Value::Bool(true));

    let verified: Option<VerifiedReceipt> =
        match rvs.verify(&app.credentials, user_id, receipt_id).await {
            Ok(receipt) => Some(receipt),
            Err(error) if error.kind == AmazonErrorKind::Cancelled => None,
            Err(error) => return Err(SyncFailure::Amazon(error)),
        };

    let Some(VerifiedReceipt { receipt, sandbox }) = verified else {
        // RVS 410: a one-time purchase is refunded, a subscription's access ends now.
        if let Some(row) = fr_db::purchases::non_subscription_by_store_transaction(
            client,
            &app.project_id,
            AMAZON,
            receipt_id,
        )
        .await?
        {
            let mut purchase = row_to_verified_one_time(&row);
            purchase.refunded_at = row.refunded_at.or(Some(at));
            let sandbox = row.is_sandbox;
            apply(
                client,
                app,
                &VerifiedPurchase::NonSubscription(purchase),
                now,
            )
            .await?;
            return Ok(AmazonOutcome::Processed(Some(sandbox)));
        }
        let Some(row) = fr_db::purchases::subscription_by_store_key(
            client,
            &app.project_id,
            AMAZON,
            receipt_id,
        )
        .await?
        else {
            return Ok(AmazonOutcome::UnknownPurchase(None));
        };
        let mut purchase = row_to_verified_subscription(&row);
        purchase.unsubscribe_detected_at = row.unsubscribe_detected_at.or(Some(at));
        purchase.grace_period_expires_date = None;
        if purchase.expires_date.is_none_or(|expires| expires > at) {
            purchase.expires_date = Some(at);
        }
        let sandbox = row.is_sandbox;
        apply(client, app, &VerifiedPurchase::Subscription(purchase), now).await?;
        return Ok(AmazonOutcome::Processed(Some(sandbox)));
    };

    let catalog = StoreCatalog::load(client, &app.id).await?;
    let mut receipt = receipt;
    receipt.receipt_id = Some(receipt_id.to_owned());
    let purchase = map_receipt(
        &receipt,
        &AmazonMap {
            catalog: &catalog,
            now,
            sandbox: sandbox
                || notification.beta_product_transaction == Some(true)
                || notification.beta_product == Some(true),
            posted: None,
        },
    );
    let notification_type = notification.notification_type.as_deref().unwrap_or("");

    match purchase {
        VerifiedPurchase::NonSubscription(mut purchase) => {
            let row = fr_db::purchases::non_subscription_by_store_transaction(
                client,
                &app.project_id,
                AMAZON,
                receipt_id,
            )
            .await?;
            if notification_type.ends_with("_CANCELLED") && purchase.refunded_at.is_none() {
                purchase.refunded_at = Some(at);
            }
            if let Some(row) = &row {
                purchase.price = row_price(row.price_amount, row.price_currency.as_deref())
                    .or_else(|| purchase.price.clone());
                purchase.purchase_date = row.purchase_date;
                // A refund stays a refund: the first time it was seen wins.
                purchase.refunded_at = row.refunded_at.or(purchase.refunded_at);
            }
            let sandbox = purchase.is_sandbox;
            let applied = apply_with_hint(
                client,
                app,
                &VerifiedPurchase::NonSubscription(purchase),
                now,
                track,
                None,
            )
            .await?;
            Ok(if applied {
                AmazonOutcome::Processed(Some(sandbox))
            } else {
                AmazonOutcome::UnknownPurchase(Some(sandbox))
            })
        }
        VerifiedPurchase::Subscription(purchase) => {
            let row = fr_db::purchases::subscription_by_store_key(
                client,
                &app.project_id,
                AMAZON,
                receipt_id,
            )
            .await?;
            let mut purchase = row
                .as_ref()
                .map(|row| merge_snapshot(&purchase, row, now))
                .unwrap_or(purchase);
            let mut hint = None;
            // An immediate tier change: Amazon issues a new receipt and names the one it cancelled.
            // The old chain ends now with PRODUCT_CHANGE, and the new receipt belongs to the same
            // customer. Only a chain of the same customer is ended: the cancelled receipt id comes
            // from the notification, not from RVS.
            if notification_type == "SUBSCRIPTION_MODIFIED_IMMEDIATE"
                && let Some(replaced) = notification.cancelled_receipt_id()
                && replaced != receipt_id
                && let Some(old) = fr_db::purchases::subscription_by_store_key(
                    client,
                    &app.project_id,
                    AMAZON,
                    replaced,
                )
                .await?
                && row
                    .as_ref()
                    .is_none_or(|row| row.customer_id == old.customer_id)
            {
                purchase.replaces_store_key = Some(replaced.to_owned());
                purchase.replaced_expires_date = Some(at);
                if row.is_none() {
                    hint = app_user_id_of(client, &old.customer_id).await?;
                }
            }
            let sandbox = purchase.is_sandbox;
            let applied = apply_with_hint(
                client,
                app,
                &VerifiedPurchase::Subscription(purchase),
                now,
                track,
                hint.as_deref(),
            )
            .await?;
            Ok(if applied {
                AmazonOutcome::Processed(Some(sandbox))
            } else {
                AmazonOutcome::UnknownPurchase(Some(sandbox))
            })
        }
    }
}

/// `applyFromStore` without creation (a refund/expiry of a known purchase).
async fn apply(
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    purchase: &VerifiedPurchase,
    now: DateTime<Utc>,
) -> Result<bool, SyncFailure> {
    apply_with_hint(client, app, purchase, now, false, None).await
}

/// `applyFromStore` through this module's error type.
async fn apply_with_hint(
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    purchase: &VerifiedPurchase,
    now: DateTime<Utc>,
    create_if_unknown: bool,
    hint: Option<&str>,
) -> Result<bool, SyncFailure> {
    receipts::apply_from_store(
        client,
        &app.project_id,
        &app.id,
        purchase,
        now,
        create_if_unknown,
        hint,
        None,
    )
    .await
    .map_err(SyncFailure::from)
}

/// The catalog facts Amazon and Samsung cannot tell us (`productInfo(appId)`).
#[derive(Clone)]
struct StoreCatalog {
    products: Vec<fr_db::catalog::ProductRow>,
}

impl StoreCatalog {
    async fn load(client: &fr_db::Client, app_id: &str) -> Result<Self, fr_db::models::QueryError> {
        Ok(Self {
            products: fr_db::catalog::products_for_app(client, app_id).await?,
        })
    }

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

impl Catalog for StoreCatalog {
    fn product_type(&self, store_id: &str) -> Option<&str> {
        self.find(store_id)
            .map(|product| product.product_type.as_str())
    }

    fn product_duration(&self, store_id: &str) -> Option<&str> {
        self.find(store_id)
            .and_then(|product| product.duration.as_deref())
    }
}

fn row_to_verified_subscription(row: &fr_db::models::SubscriptionRow) -> VerifiedSubscription {
    VerifiedSubscription {
        store: Store::Amazon,
        store_key: row.store_key.clone(),
        product_identifier: row.product_identifier.clone(),
        product_plan_identifier: row.product_plan_identifier.clone(),
        is_sandbox: row.is_sandbox,
        purchase_date: row.purchase_date,
        original_purchase_date: row.original_purchase_date,
        expires_date: row.expires_date,
        period_type: row.period_type.parse().unwrap_or(PeriodType::Normal),
        ownership_type: fr_core::OwnershipType::Purchased,
        unsubscribe_detected_at: row.unsubscribe_detected_at,
        billing_issues_detected_at: row.billing_issues_detected_at,
        grace_period_expires_date: row.grace_period_expires_date,
        refunded_at: row.refunded_at,
        store_transaction_id: row
            .store_transaction_id
            .clone()
            .unwrap_or_else(|| row.store_key.clone()),
        original_transaction_id: row
            .original_transaction_id
            .clone()
            .unwrap_or_else(|| row.store_key.clone()),
        price: row_price(row.price_amount, row.price_currency.as_deref()),
        country_code: row.country_code.clone(),
        auto_renew_product_id: row.auto_renew_product_id.clone(),
        price_increase_status: match &row.price_increase_status {
            Some(status) => match status.parse::<PriceIncreaseStatus>() {
                Ok(status) => Reported::Present(status),
                Err(_) => Reported::Absent,
            },
            None => Reported::Absent,
        },
        cancel_reason: match &row.cancel_reason {
            Some(reason) => match reason.parse::<SubscriptionCancelReason>() {
                Ok(reason) => Reported::Present(reason),
                Err(_) => Reported::Absent,
            },
            None => Reported::Absent,
        },
        offer_type: row
            .offer_type
            .as_deref()
            .and_then(|offer| offer.parse().ok()),
        offer_id: row.offer_id.clone(),
        eligible_win_back_offer_ids: Reported::Unstated,
        app_account_token: None,
        revocation_reason: None,
        replaces_store_key: None,
        replaced_expires_date: None,
        auto_resume_date: row.auto_resume_date,
        chain_transaction_ids: Vec::new(),
        replaced_order_ids: Vec::new(),
        plan_and_offer_unstated: false,
    }
}

fn row_to_verified_one_time(row: &fr_db::models::NonSubscriptionRow) -> VerifiedOneTime {
    VerifiedOneTime {
        store: Store::Amazon,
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

/// `mergeSnapshot` (`stores/rows.ts`): what notifications recorded survives a receipt re-read.
pub(crate) fn merge_snapshot(
    next: &VerifiedSubscription,
    row: &fr_db::models::SubscriptionRow,
    now: DateTime<Utc>,
) -> VerifiedSubscription {
    let mut out = next.clone();
    let stored = row_price(row.price_amount, row.price_currency.as_deref());
    if row.store_transaction_id.as_deref() == Some(next.store_transaction_id.as_str()) {
        out.purchase_date = row.purchase_date;
        out.period_type = row.period_type.parse().unwrap_or(next.period_type);
        let placeholder = stored.as_ref().is_some_and(|price| price.amount == 0.0)
            && next.price.as_ref().is_some_and(|price| price.amount > 0.0)
            && row.period_type != "trial"
            && next.period_type != PeriodType::Trial;
        out.price = if placeholder {
            next.price.clone()
        } else {
            stored.clone().or_else(|| next.price.clone())
        };
        if let (Some(stored_expires), Some(next_expires)) = (row.expires_date, next.expires_date)
            && stored_expires <= now
            && next_expires > stored_expires
            && next_expires <= now
        {
            out.expires_date = Some(stored_expires);
        }
        if let Some(refunded) = row.refunded_at
            && next.refunded_at.is_none()
        {
            out.refunded_at = Some(refunded);
            if out.expires_date.is_some_and(|expires| expires > refunded) {
                out.expires_date = Some(refunded);
            }
        }
    } else if next.price.is_none()
        && let Some(stored) = stored.filter(|price| price.amount > 0.0)
        && next.period_type != PeriodType::Trial
    {
        out.price = Some(stored);
    }
    if row.billing_issues_detected_at.is_some() && next.billing_issues_detected_at.is_some() {
        out.billing_issues_detected_at = row.billing_issues_detected_at;
    }
    if row.unsubscribe_detected_at.is_some() && next.unsubscribe_detected_at.is_some() {
        out.unsubscribe_detected_at = row.unsubscribe_detected_at;
    }
    out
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

pub(crate) async fn app_user_id_of(
    client: &fr_db::Client,
    customer_id: &str,
) -> Result<Option<String>, fr_db::models::QueryError> {
    let aliases = fr_db::models::aliases_of(client, customer_id).await?;
    Ok(aliases
        .iter()
        .find(|alias| !fr_core::ids::is_anonymous(alias))
        .cloned()
        .or_else(|| aliases.first().cloned()))
}

/// `str(v)`: a non-empty trimmed string.
fn credential_string(credentials: &Value, key: &str) -> Option<String> {
    credentials
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// `^arn:aws(-cn|-us-gov)?:sns:[a-z0-9-]+:\d{12}:[\w.-]+$`.
fn is_topic_arn(topic: &str) -> bool {
    let Some(rest) = topic.strip_prefix("arn:aws") else {
        return false;
    };
    let rest = rest
        .strip_prefix("-cn")
        .or_else(|| rest.strip_prefix("-us-gov"))
        .unwrap_or(rest);
    let Some(rest) = rest.strip_prefix(":sns:") else {
        return false;
    };
    let parts: Vec<&str> = rest.split(':').collect();
    if parts.len() != 3 {
        return false;
    }
    let (region, account, name) = (parts[0], parts[1], parts[2]);
    !region.is_empty()
        && region
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && account.len() == 12
        && account.bytes().all(|b| b.is_ascii_digit())
        && !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn truncate(text: &str, units: usize) -> String {
    text.chars().take(units).collect()
}

// ---- Galaxy ------------------------------------------------------------------------------------

/// The purchase a notification is about, for its row id and subtype.
fn purchase_of(data: &Value) -> Option<String> {
    [
        "purchaseId",
        "renewedPurchaseId",
        "resubscribedPurchaseId",
        "newPurchaseId",
        "refundedPurchaseId",
        "firstPurchaseId",
    ]
    .iter()
    .find_map(|key| {
        data.get(*key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    })
}

fn body_hash(raw: &str) -> String {
    fr_db::models::sha256_hex(raw.trim())[..16].to_owned()
}

async fn galaxy_notification(
    state: State<AppState>,
    app_id: Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let deferred = Deferred::default();
    let mut response = handle_galaxy_notification(state, app_id, headers, body, &deferred).await;
    deferred.attach(&mut response);
    response
}

async fn handle_galaxy_notification(
    State(state): State<AppState>,
    Path(app_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
    deferred: &Deferred,
) -> Response {
    let now = state.now();
    let Some(database_url) = state.database_url() else {
        return store_problem(GALAXY_RETRY_MESSAGE);
    };
    let mut client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("galaxy notification: connect failed: {error}");
            return store_problem(GALAXY_RETRY_MESSAGE);
        }
    };
    let app = match fr_db::notifications::notification_app(&client, &app_id).await {
        Ok(app) => app,
        Err(error) => {
            eprintln!("galaxy notification: reading the app failed: {error}");
            return store_problem(GALAXY_RETRY_MESSAGE);
        }
    };
    let Some(app) = app.filter(|app| app.app_type == GALAXY) else {
        return json_status(
            StatusCode::NOT_FOUND,
            json!({ "code": crate::error::NOT_FOUND, "message": "No Galaxy Store app with this id." }),
        );
    };
    let app = crate::store_secrets::with_store_secrets_or_none(&state, app);
    let raw = String::from_utf8_lossy(&body).into_owned();
    let public_key = credential_string(&app.credentials, "galaxy_iap_public_key");

    let notification = match read_galaxy_notification(
        &raw,
        app.bundle_id.as_deref(),
        public_key.as_deref(),
        now,
    ) {
        Ok(notification) => notification,
        Err(error) => return galaxy_rejection(&client, &app, &headers, &raw, error, now).await,
    };
    let verified = notification.verified;

    let purchase = purchase_of(&notification.data).unwrap_or_default();
    let environment = if notification.data.get("testPayYn").and_then(Value::as_str) == Some("Y")
        || notification.data.get("betaTestYn").and_then(Value::as_str) == Some("Y")
        || notification.event == "TEST"
    {
        "sandbox"
    } else {
        "production"
    };
    // Unverified, the id also carries a hash of the body, so a forged body cannot take a real id.
    let mut id = format!(
        "galaxy_{}_{}_{}_{}",
        app.id,
        notification.event,
        purchase,
        notification
            .iat
            .map(|iat| iat.to_string())
            .unwrap_or_default()
    );
    if !notification.verified {
        id.push('_');
        id.push_str(&body_hash(&raw));
    }
    let id: String = id.chars().take(500).collect();
    match fr_db::notifications::record_google(
        &client,
        &fr_db::notifications::NewNotification {
            id: &id,
            project_id: &app.project_id,
            app_id: &app.id,
            store: GALAXY,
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
            // Only a notification this delivery inserted is forwarded (`inserted.length`).
            if let Some(url) = app.notification_forward_url.as_deref() {
                let content_type = headers
                    .get("content-type")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or("text/plain")
                    .to_owned();
                crate::store_forward::forward_store_notification(
                    &state,
                    deferred,
                    crate::store_forward::StoreForward {
                        url,
                        notification_id: &id,
                        raw: &raw,
                        headers: vec![("content-type", content_type)],
                    },
                );
            }
        }
        Ok(fr_db::notifications::Recorded::Retried) => {}
        Err(error) => {
            eprintln!("galaxy notification: storing the request failed: {error}");
            return store_problem(GALAXY_RETRY_MESSAGE);
        }
    }
    let subtype = truncate(&purchase, 200);
    if let Err(error) = fr_db::notifications::classify(
        &client,
        &id,
        &notification.event,
        Some(subtype.as_str()).filter(|subtype| !subtype.is_empty()),
        Some(environment),
    )
    .await
    {
        eprintln!("galaxy notification: classifying the request failed: {error}");
        return finish_error(&client, &id, GALAXY_RETRY_MESSAGE).await;
    }

    match sync_galaxy(&mut client, &app, &notification, now, &state).await {
        Ok(outcome) => {
            let (status, sandbox) = match outcome {
                GalaxyOutcome::Processed(sandbox) => ("processed", sandbox),
                GalaxyOutcome::UnknownPurchase(sandbox) => ("unknown_purchase", sandbox),
                GalaxyOutcome::Ignored => ("ignored", None),
            };
            let environment = sandbox.map(|sandbox| if sandbox { "sandbox" } else { "production" });
            if let Err(error) = fr_db::notifications::finish(&client, &id, now, environment).await {
                eprintln!("galaxy notification: finishing the request failed: {error}");
                return store_problem(GALAXY_RETRY_MESSAGE);
            }
            if status == "processed"
                && let Err(error) =
                    fr_db::notifications::touch_app_last_notification(&client, &app.id, now).await
            {
                eprintln!("galaxy notification: updating last_notification_at failed: {error}");
                return store_problem(GALAXY_RETRY_MESSAGE);
            }
            (
                StatusCode::OK,
                Json(json!({ "status": status, "verified": verified })),
            )
                .into_response()
        }
        Err(SyncFailure::Galaxy(error))
            if matches!(
                error.kind,
                GalaxyErrorKind::Invalid | GalaxyErrorKind::NotFound
            ) =>
        {
            settle_store_notification(
                &client,
                &app,
                &id,
                &headers,
                now,
                verified,
                GALAXY,
                format!("Galaxy Store: {}", error.message),
            )
            .await;
            (
                StatusCode::OK,
                Json(json!({ "status": "invalid", "verified": verified })),
            )
                .into_response()
        }
        Err(failure) => {
            let message = failure.message();
            if let SyncFailure::Galaxy(error) = &failure
                && error.kind == GalaxyErrorKind::Credentials
                && let Err(error) =
                    fr_db::stripe::record_credential_failure(&client, &app.id, &error.message, now)
                        .await
            {
                eprintln!("galaxy notification: recording the credential failure failed: {error}");
            }
            eprintln!("Galaxy notification {id} failed: {message}");
            let _ = fr_db::notifications::set_error(&client, &id, &message).await;
            store_problem(GALAXY_RETRY_MESSAGE)
        }
    }
}

/// A body that is not Samsung's: either rejected (logged under its own id, within the limits), or,
/// with the app's key having verified the sender, a real failure of this URL (kept under an
/// `invalid` id, within the app's allowance).
async fn galaxy_rejection(
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    headers: &HeaderMap,
    raw: &str,
    error: GalaxyNotificationError,
    now: DateTime<Utc>,
) -> Response {
    if !error.authenticated {
        match rejected::log_rejected(
            client,
            &app.id,
            &app.project_id,
            headers,
            now,
            rejected::Rejection {
                store: GALAXY,
                raw,
                error: &format!("rejected: {}", error.message),
                notification_type: None,
                subtype: None,
            },
        )
        .await
        {
            Ok(Some(_)) => {}
            Ok(None) => return rejected::too_many_rejected(),
            Err(failure) => {
                eprintln!("galaxy notification: storing a rejected message failed: {failure}");
                return store_problem(GALAXY_RETRY_MESSAGE);
            }
        }
        return bad_request(&error.message);
    }
    match fr_db::rate_limit::hit(
        client,
        &format!("ntf-invalid:{}", app.id),
        rejected::REJECTED_APP_LIMIT,
        rejected::REJECTED_WINDOW_MS,
        now,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => return bad_request(&error.message),
        Err(failure) => {
            eprintln!("galaxy notification: counting a rejected message failed: {failure}");
            return store_problem(GALAXY_RETRY_MESSAGE);
        }
    }
    // Signed by the app's key pair but not for this app: a real failure of this URL, stored under
    // an `invalid` id (not a rejected request: the sender is Samsung).
    let id = format!("galaxy_{}_invalid_{}", app.id, rejected::random_hex_32());
    let body = truncate(raw, rejected::REJECTED_BODY_UNITS);
    if let Err(failure) = client
        .execute(
            "insert into store_notifications (id, project_id, app_id, store, body, created_at, \
             error) values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &id,
                &app.project_id,
                &app.id,
                &GALAXY,
                &body,
                &now,
                &error.message,
            ],
        )
        .await
    {
        eprintln!("galaxy notification: storing a rejected message failed: {failure}");
        return store_problem(GALAXY_RETRY_MESSAGE);
    }
    bad_request(&error.message)
}

/// One Samsung notification: re-read the purchase it names and apply it (`handleGalaxyNotification`).
async fn sync_galaxy(
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    notification: &GalaxyNotification,
    now: DateTime<Utc>,
    state: &AppState,
) -> Result<GalaxyOutcome, SyncFailure> {
    let Some(api) = galaxy_client::client(state) else {
        return Err(SyncFailure::Galaxy(GalaxyApiError::new(
            GalaxyErrorKind::Transient,
            "No Samsung transport is configured for this deployment.",
            0,
            None,
        )));
    };
    let data = &notification.data;
    let text = |key: &str| {
        data.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    // Unsigned: the body is only a trigger, so its test flag cannot move a real purchase to sandbox.
    let test_pay = notification.verified
        && (data.get("testPayYn").and_then(Value::as_str) == Some("Y")
            || data.get("betaTestYn").and_then(Value::as_str) == Some("Y"));
    if notification.event == "TEST" {
        return Ok(GalaxyOutcome::Processed(Some(true)));
    }
    if notification.event == "ORDER_HISTORY_DELETED" {
        return Ok(GalaxyOutcome::Ignored);
    }
    let catalog = StoreCatalog::load(client, &app.id).await?;
    let track = app.credentials.get("track_new_purchases") == Some(&Value::Bool(true));
    let credentials = galaxy_credentials(app)?;

    match notification.event.as_str() {
        "ITEM_PURCHASED" | "ITEM_REFUNDED" => {
            let Some(purchase_id) = text("purchaseId") else {
                return Ok(GalaxyOutcome::Ignored);
            };
            let purchase =
                purchase_for_id(&api, &credentials, app, &purchase_id, catalog.clone(), now)
                    .await?;
            // A refund Samsung's receipt already shows is in `purchase`; the notification's word
            // alone counts only when signed.
            let refund_item = notification.event == "ITEM_REFUNDED"
                && matches!(purchase, VerifiedPurchase::NonSubscription(_))
                && notification.verified;
            let sandbox = sandbox_of(&purchase);
            let applied = apply_galaxy(
                client,
                app,
                purchase,
                track,
                test_pay,
                None,
                None,
                refund_item,
                now,
            )
            .await?;
            Ok(if applied {
                GalaxyOutcome::Processed(Some(test_pay || sandbox))
            } else {
                GalaxyOutcome::UnknownPurchase(Some(test_pay || sandbox))
            })
        }
        "ARS_SUBSCRIBED"
        | "ARS_RESUBSCRIBED"
        | "ARS_RENEWED"
        | "ARS_OUT_GRACE_PERIOD"
        | "ARS_UNSUBSCRIBED"
        | "ARS_IN_GRACE_PERIOD"
        | "ARS_PRICECHANGE_AGREED"
        | "ARS_REFUNDED" => {
            let Some(purchase_id) = text("renewedPurchaseId")
                .or_else(|| text("resubscribedPurchaseId"))
                .or_else(|| text("purchaseId"))
                .or_else(|| text("firstPurchaseId"))
            else {
                return Ok(GalaxyOutcome::Ignored);
            };
            let purchase =
                purchase_for_id(&api, &credentials, app, &purchase_id, catalog.clone(), now)
                    .await?;
            let refund_at = data
                .get("refundedPurchaseDate")
                .and_then(Value::as_f64)
                .and_then(|seconds| {
                    DateTime::<Utc>::from_timestamp_millis((seconds * 1000.0) as i64)
                })
                .map(|at| at.min(now))
                .unwrap_or(now);
            let mut refund_order = if notification.event == "ARS_REFUNDED" {
                text("refundedOrderId")
            } else {
                None
            };
            // Unsigned: the refund counts only when Samsung's receipt of that payment says so.
            if refund_order.is_some() && !notification.verified {
                let refunded = text("refundedPurchaseId");
                let receipt = match refunded {
                    Some(refunded) => api.receipt(&refunded).await.ok(),
                    None => None,
                };
                let confirmed = receipt.is_some_and(|receipt| {
                    receipt.status.as_deref() == Some("cancel")
                        && receipt.order_id.as_deref() == refund_order.as_deref()
                });
                if !confirmed {
                    refund_order = None;
                }
            }
            let sandbox = sandbox_of(&purchase);
            let applied = apply_galaxy(
                client,
                app,
                purchase,
                track,
                test_pay,
                refund_order.as_deref(),
                refund_order.as_ref().map(|_| refund_at),
                false,
                now,
            )
            .await?;
            Ok(if applied {
                GalaxyOutcome::Processed(Some(test_pay || sandbox))
            } else {
                GalaxyOutcome::UnknownPurchase(Some(test_pay || sandbox))
            })
        }
        "ARS_UPDOWNGRADED" => {
            let (Some(new_id), Some(old_id)) = (text("newPurchaseId"), text("oldPurchaseId"))
            else {
                return Ok(GalaxyOutcome::Ignored);
            };
            let next =
                purchase_for_id(&api, &credentials, app, &new_id, catalog.clone(), now).await?;
            let mut applied = false;
            let mut owner_hint = None;
            if notification.verified {
                let old =
                    purchase_for_id(&api, &credentials, app, &old_id, catalog.clone(), now).await?;
                let old_subscription = match &old {
                    VerifiedPurchase::Subscription(old) => Some(old.clone()),
                    _ => None,
                };
                let old_row = match &old_subscription {
                    Some(old) => {
                        fr_db::purchases::subscription_by_store_key(
                            client,
                            &app.project_id,
                            GALAXY,
                            &old.store_key,
                        )
                        .await?
                    }
                    None => None,
                };
                if let Some(row) = &old_row {
                    owner_hint = app_user_id_of(client, &row.customer_id).await?;
                }
                if let (Some(mut old), Some(next_subscription)) =
                    (old_subscription, next_subscription(&next))
                    && old.store_key != next_subscription.store_key
                {
                    // The old chain renews into the new item: now for an immediate change, at the
                    // scheduled renewal otherwise.
                    let scheduled = data
                        .get("scheduledTimeOfRenewal")
                        .and_then(Value::as_f64)
                        .and_then(|seconds| {
                            DateTime::<Utc>::from_timestamp_millis((seconds * 1000.0) as i64)
                        });
                    let switch_at = scheduled
                        .filter(|at| *at > now)
                        .unwrap_or_else(|| next_subscription.purchase_date.min(now));
                    old.auto_renew_product_id = Some(next_subscription.product_identifier.clone());
                    old.unsubscribe_detected_at = None;
                    old.billing_issues_detected_at = None;
                    old.grace_period_expires_date = None;
                    if let Some(expires) = old.expires_date {
                        old.expires_date = Some(expires.min(switch_at));
                    }
                    applied = apply_galaxy(
                        client,
                        app,
                        VerifiedPurchase::Subscription(old),
                        track,
                        test_pay,
                        None,
                        None,
                        false,
                        now,
                    )
                    .await?
                        || applied;
                }
            }
            let sandbox = sandbox_of(&next);
            applied = apply_galaxy(
                client,
                app,
                next,
                track || owner_hint.is_some(),
                test_pay,
                None,
                None,
                false,
                now,
            )
            .await?
                || applied;
            Ok(if applied {
                GalaxyOutcome::Processed(Some(test_pay || sandbox))
            } else {
                GalaxyOutcome::UnknownPurchase(Some(test_pay || sandbox))
            })
        }
        _ => Ok(GalaxyOutcome::Ignored),
    }
}

/// `apply` in `galaxy/sync.ts`: merge the stored chain's history, mark the refund, then apply.
#[allow(clippy::too_many_arguments)]
async fn apply_galaxy(
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    mut purchase: VerifiedPurchase,
    track: bool,
    test_pay: bool,
    refund_order_id: Option<&str>,
    refund_at: Option<DateTime<Utc>>,
    refund_item: bool,
    now: DateTime<Utc>,
) -> Result<bool, SyncFailure> {
    if test_pay {
        set_sandbox(&mut purchase, true);
    }
    match purchase {
        VerifiedPurchase::Subscription(mut next) => {
            if let Some(row) = fr_db::purchases::subscription_by_store_key(
                client,
                &app.project_id,
                GALAXY,
                &next.store_key,
            )
            .await?
            {
                next = merge_snapshot(&next, &row, now);
                // Samsung ends a subscription whose grace period ran out by cancelling it: the
                // cancellation is a billing error.
                if row.billing_issues_detected_at.is_some()
                    && next.unsubscribe_detected_at.is_some()
                    && next.billing_issues_detected_at.is_none()
                    && Some(next.store_transaction_id.as_str())
                        == row.store_transaction_id.as_deref()
                {
                    next.billing_issues_detected_at = row.billing_issues_detected_at;
                    next.cancel_reason = Reported::Present(SubscriptionCancelReason::BillingError);
                }
                if let Some(order_id) = refund_order_id
                    && order_id == next.store_transaction_id
                {
                    let refunded = row.refunded_at.or(refund_at).unwrap_or(now);
                    next.refunded_at = Some(refunded);
                    if next.expires_date.is_some_and(|expires| expires > refunded) {
                        next.expires_date = Some(refunded);
                    }
                    next.grace_period_expires_date = None;
                }
            }
            apply_with_hint(
                client,
                app,
                &VerifiedPurchase::Subscription(next),
                now,
                track,
                None,
            )
            .await
        }
        VerifiedPurchase::NonSubscription(mut next) => {
            if let Some(row) = fr_db::purchases::non_subscription_by_store_transaction(
                client,
                &app.project_id,
                GALAXY,
                &next.store_transaction_id,
            )
            .await?
            {
                next.purchase_date = row.purchase_date;
                next.price =
                    row_price(row.price_amount, row.price_currency.as_deref()).or(next.price);
                next.refunded_at = next.refunded_at.or(row.refunded_at);
            }
            if refund_item {
                next.refunded_at = next.refunded_at.or(refund_at).or(Some(now));
            }
            apply_with_hint(
                client,
                app,
                &VerifiedPurchase::NonSubscription(next),
                now,
                track,
                None,
            )
            .await
        }
    }
}

fn next_subscription(purchase: &VerifiedPurchase) -> Option<&VerifiedSubscription> {
    match purchase {
        VerifiedPurchase::Subscription(subscription) => Some(subscription),
        VerifiedPurchase::NonSubscription(_) => None,
    }
}

fn sandbox_of(purchase: &VerifiedPurchase) -> bool {
    match purchase {
        VerifiedPurchase::Subscription(subscription) => subscription.is_sandbox,
        VerifiedPurchase::NonSubscription(purchase) => purchase.is_sandbox,
    }
}

fn set_sandbox(purchase: &mut VerifiedPurchase, sandbox: bool) {
    match purchase {
        VerifiedPurchase::Subscription(subscription) => subscription.is_sandbox = sandbox,
        VerifiedPurchase::NonSubscription(purchase) => purchase.is_sandbox = sandbox,
    }
}

/// `settle`: an authenticated notification records why it could not be applied; one the store did
/// not vouch for becomes a rejected request under an id of its own.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn settle_store_notification(
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    id: &str,
    headers: &HeaderMap,
    now: DateTime<Utc>,
    authenticated: bool,
    store: &str,
    error: String,
) {
    if authenticated {
        let _ = fr_db::notifications::finish(client, id, now, None).await;
        let _ = fr_db::notifications::set_error(client, id, &error).await;
    } else if let Err(failure) = rejected::demote_to_rejected(
        client,
        &app.id,
        id,
        headers,
        now,
        store,
        &format!("rejected: {error}"),
    )
    .await
    {
        eprintln!("{store} notification: demoting a rejected message failed: {failure}");
    }
}

fn galaxy_credentials(
    app: &fr_db::notifications::NotificationAppRow,
) -> Result<GalaxyCredentials, SyncFailure> {
    fr_stores::galaxy::api::credentials_of(&app.credentials, app.bundle_id.as_deref())
        .map_err(SyncFailure::Galaxy)
}

/// `purchaseForId`: the receipt, plus the Developer API state for a subscription.
async fn purchase_for_id(
    api: &GalaxyApi<galaxy_client::GatewayTransport>,
    credentials: &GalaxyCredentials,
    app: &fr_db::notifications::NotificationAppRow,
    purchase_id: &str,
    catalog: StoreCatalog,
    now: DateTime<Utc>,
) -> Result<VerifiedPurchase, SyncFailure> {
    let receipt = api
        .receipt(purchase_id)
        .await
        .map_err(SyncFailure::Galaxy)?;
    if let (Some(package), Some(bundle)) = (
        receipt
            .package_name
            .as_deref()
            .filter(|value| !value.is_empty()),
        app.bundle_id.as_deref().filter(|value| !value.is_empty()),
    ) && package != bundle
    {
        return Err(SyncFailure::Galaxy(GalaxyApiError::new(
            GalaxyErrorKind::Invalid,
            format!("This purchase belongs to {package}, not to this app's package {bundle}."),
            0,
            None,
        )));
    }
    let subscription = if is_subscription_receipt(&receipt, &catalog) {
        Some(
            api.subscription(credentials, purchase_id, now)
                .await
                .map_err(SyncFailure::Galaxy)?,
        )
    } else {
        None
    };
    let context = GalaxyMap {
        catalog: &catalog,
        now,
        purchase_id: purchase_id.to_owned(),
        posted: None,
    };
    match subscription {
        Some(subscription) => Ok(VerifiedPurchase::Subscription(
            map_subscription(Some(&receipt), &subscription, &context)
                .map_err(SyncFailure::Galaxy)?,
        )),
        None => Ok(VerifiedPurchase::NonSubscription(map_item(
            &receipt, &context,
        ))),
    }
}

// ---- Shared ------------------------------------------------------------------------------------

/// A plain outbound `GET` through the deployment's Apple transport (the same documented seam the
/// other store clients use: native `reqwest` or the Worker's `Fetch`, 15 s timeout, redirects
/// disabled). SNS needs exactly that for its signing certificate and its `SubscribeURL`.
async fn fetch_text(state: &AppState, url: &str) -> Result<(u16, String), String> {
    let gateway = state.apple_gateway().ok_or_else(|| {
        "No outbound HTTP transport is configured for this deployment.".to_owned()
    })?;
    let response = gateway
        .send(fr_stores::apple::api::AppleRequest {
            method: AppleMethod::Get,
            url: url.to_owned(),
            bearer_token: String::new(),
            body: None,
        })
        .await?;
    Ok((response.status, response.body))
}

pub(crate) fn json_status(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

pub(crate) fn bad_request(message: &str) -> Response {
    json_status(
        StatusCode::BAD_REQUEST,
        json!({ "code": crate::error::BAD_REQUEST, "message": message }),
    )
}

pub(crate) fn store_problem(message: &str) -> Response {
    json_status(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({ "code": crate::error::STORE_PROBLEM, "message": message }),
    )
}

async fn finish_error(client: &fr_db::Client, id: &str, message: &str) -> Response {
    if let Err(error) = fr_db::notifications::set_error(client, id, message).await {
        eprintln!("notification: storing the failure failed: {error}");
    }
    store_problem(message)
}

#[cfg(test)]
#[path = "store_notifications_tests.rs"]
mod tests;
