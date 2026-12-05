//! `POST /v1/notifications/roku/{app_id}`: Roku Pay push notifications
//! (`apps/server/src/stores/roku/notifications.ts` and `sync.ts`).
//!
//! The developer's Roku account has one push URL. Each push is a JWS signed by Roku
//! ([`fr_stores::roku_push`]); Roku's key set is fetched through the outbound transport the Roku
//! client uses ([`crate::roku_receipts`]), refetched once when the push names a key it lacks. A push
//! for another channel goes to the project's Roku app with that `roku_channel_id`.
//!
//! - an unknown id or a non-Roku app is 404 `7259`;
//! - a body Roku did not sign is a rejected request (`stores/rejected.ts`) and 400;
//! - the row id is `roku_{app}_{x-Roku-message-key}`; a processed redelivery is acknowledged
//!   without applying anything again; a newly inserted push is forwarded to
//!   `apps.notification_forward_url` after the answer (`content-type: text/plain`);
//! - the push only says which transaction changed: the transaction is validated with Roku again and
//!   applied as a store update (`handleRokuPush`); a `Refund` also refunds that transaction's period;
//!   credits, chargebacks and a cancellation offer's start are ignored;
//! - an upgrade belongs to whoever owns the plan it replaced; a purchase first seen here is
//!   production and creates a customer only with `credentials.track_new_purchases`;
//! - success answers 200 with the push's `responseKey` as plain text; a transaction Roku does not
//!   know settles the row (for a channel saved on one of the project's apps) or demotes it to a
//!   rejected request (Roku signs every developer's pushes with one key set); a refused key marks
//!   the app's credentials failing; anything temporary is 500 `7101` and Roku retries for 36 hours.
//!
//! Roku's key set is fetched per push (the TypeScript caches it for an hour per isolate).

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use chrono::{DateTime, Utc};
use fr_stores::apple::{VerifiedPurchase, VerifiedSubscription};
use fr_stores::google_oidc::{Jwks, RsaJwk};
use fr_stores::roku_push::{RokuPushError, RokuPushMessage, read_push_header, verify_roku_push};
use serde_json::{Value, json};

use crate::AppState;
use crate::deferred::Deferred;
use crate::error::SdkError;
use crate::rejected;
use crate::roku_receipts::{RokuError, RokuErrorKind, roku_date, roku_key};
use crate::store_notifications::{
    app_user_id_of, bad_request, json_status, merge_snapshot, row_price, settle_store_notification,
    store_problem,
};
use crate::webhook_delivery::HttpRequest;

const ROKU: &str = "roku";
const RETRY_MESSAGE: &str = "Temporary failure; Roku will retry.";

/// Pushes that change nothing this server records (`IGNORED_TYPES`).
const IGNORED_TYPES: [&str; 5] = [
    "Credit",
    "Chargeback",
    "ChargebackReversed",
    "SecondChargeback",
    "CancellationOfferInitiated",
];

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/v1/notifications/roku/{app_id}", post(roku_notification))
}

async fn roku_notification(
    state: State<AppState>,
    app_id: Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let deferred = Deferred::default();
    let mut response = handle(state, app_id, headers, body, &deferred).await;
    deferred.attach(&mut response);
    response
}

/// `channelOf`: a number or a trimmed string.
fn channel_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::String(text)) => text.trim().to_owned(),
        _ => String::new(),
    }
}

/// Roku's key set (`keysOf`) through the outbound transport.
async fn keys_of(state: &AppState, url: &str) -> Result<Jwks, RokuPushError> {
    let unavailable = |message: String| RokuPushError {
        message,
        unknown_key: false,
    };
    let Some(transport) = state.export_transport() else {
        return Err(unavailable(
            "Roku's signing keys could not be fetched.".to_owned(),
        ));
    };
    let response = transport
        .send(HttpRequest {
            method: "GET".to_owned(),
            url: url.to_owned(),
            headers: vec![("accept".to_owned(), "application/json".to_owned())],
            body: String::new(),
        })
        .await
        .map_err(|_| unavailable("Roku's signing keys could not be fetched.".to_owned()))?;
    if !(200..300).contains(&response.status) {
        return Err(unavailable(format!(
            "Roku's signing keys could not be fetched (HTTP {}).",
            response.status
        )));
    }
    let body: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    let keys = body
        .get("keys")
        .and_then(Value::as_array)
        .map(|keys| {
            keys.iter()
                .filter_map(|key| serde_json::from_value::<RsaJwk>(key.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    Ok(Jwks { keys })
}

/// `verifyRokuPush` with the key set fetched for the header's key.
async fn verify(
    state: &AppState,
    raw: &str,
    now: DateTime<Utc>,
) -> Result<fr_stores::roku_push::VerifiedPush, RokuPushError> {
    let header = read_push_header(raw)?;
    let jwks = keys_of(state, header.jwks_url()).await?;
    match verify_roku_push(raw, &jwks, now.timestamp()) {
        Err(error) if error.unknown_key => {
            // A key Roku added since the last fetch.
            let jwks = keys_of(state, header.jwks_url()).await?;
            verify_roku_push(raw, &jwks, now.timestamp())
        }
        other => other,
    }
}

fn ack(message: &RokuPushMessage) -> Response {
    (
        StatusCode::OK,
        [("content-type", "text/plain; charset=UTF-8")],
        message.response_key.clone().unwrap_or_default(),
    )
        .into_response()
}

async fn handle(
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
            eprintln!("roku notification: connect failed: {error}");
            return store_problem(RETRY_MESSAGE);
        }
    };
    let row = match fr_db::notifications::notification_app(&client, &app_id).await {
        Ok(row) => row,
        Err(error) => {
            eprintln!("roku notification: reading the app failed: {error}");
            return store_problem(RETRY_MESSAGE);
        }
    };
    let Some(row) = row.filter(|app| app.app_type == ROKU) else {
        return json_status(
            StatusCode::NOT_FOUND,
            json!({ "code": crate::error::NOT_FOUND, "message": "No Roku app with this id." }),
        );
    };
    let raw = String::from_utf8_lossy(&body).into_owned();

    // A push Roku did not sign is a rejected request, never part of the app's notification status.
    let push = match verify(&state, &raw, now).await {
        Ok(push) => push,
        Err(error) => {
            return match rejected::log_rejected(
                &client,
                &row.id,
                &row.project_id,
                &headers,
                now,
                rejected::Rejection {
                    store: ROKU,
                    raw: &raw,
                    error: &format!("rejected: {}", error.message),
                    notification_type: None,
                    subtype: None,
                },
            )
            .await
            {
                Ok(Some(_)) => bad_request(&error.message),
                Ok(None) => rejected::too_many_rejected(),
                Err(failure) => {
                    eprintln!("roku notification: storing a rejected message failed: {failure}");
                    store_problem(RETRY_MESSAGE)
                }
            };
        }
    };
    let message = &push.message;

    // The channel the push is about: this app's, or another Roku app of the project with that id.
    let channel = message.channel_id.clone().unwrap_or_default();
    let own = channel_of(row.credentials.get("roku_channel_id"));
    let mut target = row.clone();
    if !channel.is_empty() && !own.is_empty() && channel != own {
        match project_roku_app(&client, &row.project_id, &channel).await {
            Ok(Some(app)) => target = app,
            Ok(None) => {}
            Err(error) => {
                eprintln!("roku notification: reading the project's apps failed: {error}");
                return store_problem(RETRY_MESSAGE);
            }
        }
    }
    let environment = if push.test { "sandbox" } else { "production" };
    let id: String = format!("roku_{}_{}", target.id, push.message_key)
        .chars()
        .take(500)
        .collect();
    match fr_db::notifications::record_google(
        &client,
        &fr_db::notifications::NewNotification {
            id: &id,
            project_id: &target.project_id,
            app_id: &target.id,
            store: ROKU,
            body: &raw,
            received_at: now,
        },
    )
    .await
    {
        Ok(fr_db::notifications::Recorded::AlreadyProcessed) => return ack(message),
        Ok(fr_db::notifications::Recorded::Inserted) => {
            if let Some(url) = target.notification_forward_url.as_deref() {
                crate::store_forward::forward_store_notification(
                    &state,
                    deferred,
                    crate::store_forward::StoreForward {
                        url,
                        notification_id: &id,
                        raw: &raw,
                        headers: vec![("content-type", "text/plain".to_owned())],
                    },
                );
            }
        }
        Ok(fr_db::notifications::Recorded::Retried) => {}
        Err(error) => {
            eprintln!("roku notification: storing the request failed: {error}");
            return store_problem(RETRY_MESSAGE);
        }
    }
    let subtype: String = message.transaction_id.chars().take(200).collect();
    if let Err(error) = fr_db::notifications::classify(
        &client,
        &id,
        &message.transaction_type,
        Some(subtype.as_str()),
        Some(environment),
    )
    .await
    {
        eprintln!("roku notification: classifying the request failed: {error}");
        let _ = fr_db::notifications::set_error(&client, &id, RETRY_MESSAGE).await;
        return store_problem(RETRY_MESSAGE);
    }
    let finish = async |client: &fr_db::Client| {
        fr_db::notifications::finish(client, &id, now, Some(environment)).await
    };
    // Another channel than this app's, and no app of the project has it: nothing to apply here.
    if !channel.is_empty() && !own.is_empty() && channel != own && target.id == row.id {
        if let Err(error) = finish(&client).await {
            eprintln!("roku notification: finishing the request failed: {error}");
            return store_problem(RETRY_MESSAGE);
        }
        return ack(message);
    }
    let app = match crate::store_secrets::with_store_secrets(&state, target) {
        Ok(app) => app,
        Err(error) => {
            let _ = fr_db::notifications::set_error(&client, &id, &error.to_string()).await;
            return json_status(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({
                    "code": crate::error::STORE_PROBLEM,
                    "message": "The app's Roku credentials could not be opened; Roku will retry.",
                }),
            );
        }
    };
    // Roku signs every developer's pushes with one key set: only a push for a channel saved on one
    // of the project's Roku apps is this developer's.
    let own_channel =
        !channel.is_empty() && channel_of(app.credentials.get("roku_channel_id")) == channel;
    match handle_push(&state, &mut client, &app, message, now).await {
        Ok(outcome) => {
            if let Err(error) = finish(&client).await {
                eprintln!("roku notification: finishing the request failed: {error}");
                return store_problem(RETRY_MESSAGE);
            }
            if outcome == PushOutcome::Processed
                && let Err(error) =
                    fr_db::notifications::touch_app_last_notification(&client, &app.id, now).await
            {
                eprintln!("roku notification: updating last_notification_at failed: {error}");
                return store_problem(RETRY_MESSAGE);
            }
            ack(message)
        }
        Err(PushFailure::Roku(error)) if error.kind == RokuErrorKind::Invalid => {
            settle_store_notification(
                &client,
                &app,
                &id,
                &headers,
                now,
                own_channel,
                ROKU,
                format!("Roku: {}", error.message),
            )
            .await;
            ack(message)
        }
        Err(PushFailure::Sdk(error)) if error.status().as_u16() < 500 => {
            settle_store_notification(
                &client,
                &app,
                &id,
                &headers,
                now,
                own_channel,
                ROKU,
                error.to_string(),
            )
            .await;
            ack(message)
        }
        Err(failure) => {
            let text = match &failure {
                PushFailure::Roku(error) => error.message.clone(),
                PushFailure::Sdk(error) => error.to_string(),
            };
            if let PushFailure::Roku(error) = &failure
                && error.kind == RokuErrorKind::Credentials
                && let Err(write) =
                    fr_db::stripe::record_credential_failure(&client, &app.id, &error.message, now)
                        .await
            {
                eprintln!("roku notification: recording the credential failure failed: {write}");
            }
            eprintln!("Roku push {id} failed: {text}");
            let _ = fr_db::notifications::set_error(&client, &id, &text).await;
            store_problem(RETRY_MESSAGE)
        }
    }
}

/// The project's Roku app with this channel id.
async fn project_roku_app(
    client: &fr_db::Client,
    project_id: &str,
    channel: &str,
) -> Result<Option<fr_db::notifications::NotificationAppRow>, fr_db::models::QueryError> {
    use fr_db::Executor;
    let rows = client
        .query(
            "select id from apps where project_id = $1 and type = 'roku' order by created_at, id",
            &[&project_id],
        )
        .await?;
    for row in &rows {
        let id: String = row.get("id");
        if let Some(app) = fr_db::notifications::notification_app(client, &id).await?
            && channel_of(app.credentials.get("roku_channel_id")) == channel
        {
            return Ok(Some(app));
        }
    }
    Ok(None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PushOutcome {
    Processed,
    UnknownPurchase,
    Ignored,
}

enum PushFailure {
    Roku(RokuError),
    Sdk(SdkError),
}

impl From<SdkError> for PushFailure {
    fn from(error: SdkError) -> Self {
        Self::Sdk(error)
    }
}

impl From<fr_db::models::QueryError> for PushFailure {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Sdk(SdkError::from(error))
    }
}

/// `handleRokuPush`: the transaction is validated with Roku again and applied as a store update.
async fn handle_push(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    message: &RokuPushMessage,
    now: DateTime<Utc>,
) -> Result<PushOutcome, PushFailure> {
    if IGNORED_TYPES.contains(&message.transaction_type.as_str()) {
        return Ok(PushOutcome::Ignored);
    }
    let key = roku_key(&app.credentials).ok_or_else(crate::roku_receipts::missing_key)?;
    let transaction = crate::roku_receipts::validate_with(state, &key, &message.transaction_id)
        .await
        .map_err(PushFailure::Roku)?;
    let catalog = crate::receipts::Catalog::load(client, &app.id).await?;
    let purchases = crate::roku_receipts::purchases_for_transaction(
        state,
        &key,
        &transaction,
        &catalog,
        now,
        false,
        None,
    )
    .await
    .map_err(PushFailure::Roku)?;
    if purchases.is_empty() {
        return Ok(PushOutcome::Ignored);
    }
    let refund = message.transaction_type == "Refund";
    let refund_at = message
        .event_date
        .as_deref()
        .and_then(|date| roku_date(Some(date)))
        .unwrap_or(now)
        .min(now);
    // An upgrade belongs to whoever owns the plan it replaced, also when Roku's push comes first.
    let mut owner_hint = None;
    let mut inherited = false;
    for purchase in purchases.iter().skip(1) {
        if let VerifiedPurchase::Subscription(subscription) = purchase
            && let Some(row) = fr_db::purchases::subscription_by_store_key(
                client,
                &app.project_id,
                ROKU,
                &subscription.store_key,
            )
            .await?
        {
            owner_hint = app_user_id_of(client, &row.customer_id).await?;
            inherited = row.is_sandbox;
            break;
        }
    }
    let track = app.credentials.get("track_new_purchases") == Some(&Value::Bool(true));
    let mut applied = false;
    for purchase in purchases {
        let purchase = match purchase {
            VerifiedPurchase::Subscription(subscription) => {
                let row = fr_db::purchases::subscription_by_store_key(
                    client,
                    &app.project_id,
                    ROKU,
                    &subscription.store_key,
                )
                .await?;
                let mut next: VerifiedSubscription = subscription;
                // Sandbox is what the receipt post said; a purchase first seen here is production.
                next.is_sandbox = row.as_ref().map_or(inherited, |row| row.is_sandbox);
                if let Some(row) = &row {
                    next = merge_snapshot(&next, row, now);
                }
                if refund && next.store_transaction_id == message.transaction_id {
                    let refunded = row
                        .as_ref()
                        .and_then(|row| row.refunded_at)
                        .unwrap_or(refund_at);
                    next.refunded_at = Some(refunded);
                    if next.expires_date.is_some_and(|expires| expires > refunded) {
                        next.expires_date = Some(refunded);
                    }
                    next.grace_period_expires_date = None;
                }
                VerifiedPurchase::Subscription(next)
            }
            VerifiedPurchase::NonSubscription(mut one_time) => {
                let row = fr_db::purchases::non_subscription_by_store_transaction(
                    client,
                    &app.project_id,
                    ROKU,
                    &one_time.store_transaction_id,
                )
                .await?;
                one_time.is_sandbox = row.as_ref().is_some_and(|row| row.is_sandbox);
                if let Some(row) = &row {
                    one_time.purchase_date = row.purchase_date;
                    one_time.price = row_price(row.price_amount, row.price_currency.as_deref())
                        .or(one_time.price);
                    one_time.refunded_at = row.refunded_at.or(one_time.refunded_at);
                }
                if refund && one_time.store_transaction_id == message.transaction_id {
                    one_time.refunded_at = one_time.refunded_at.or(Some(refund_at));
                }
                VerifiedPurchase::NonSubscription(one_time)
            }
        };
        let done = crate::receipts::apply_from_store(
            client,
            &app.project_id,
            &app.id,
            &purchase,
            now,
            track || owner_hint.is_some(),
            owner_hint.as_deref(),
            None,
        )
        .await?;
        applied = done || applied;
    }
    Ok(if applied {
        PushOutcome::Processed
    } else {
        PushOutcome::UnknownPurchase
    })
}
