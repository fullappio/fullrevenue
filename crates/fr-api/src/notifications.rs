//! `POST /v1/notifications/apple/{app_id}`: App Store Server Notifications V2.
//!
//! Sources: `apps/server/src/stores/apple/notifications.ts` (the route),
//! `apps/server/src/routes/notifications.ts` (the URL) and `apps/server/src/stores/rejected.ts`
//! (rejected requests and their rate limits). The pure decisions live in `fr-stores`:
//! [`fr_stores::apple::verify_notification_body`], [`check_app`], [`action_of`],
//! [`plan_application`] and [`overrides`].
//!
//! What this route keeps from the TypeScript:
//!
//! - an unknown id, or an id of an app that is not `app_store`/`mac_app_store`, is 404
//!   `{"error":"Unknown App Store app."}`;
//! - `{ signedPayload }` is verified against Apple Root CA - G3 and the app's Xcode StoreKit test
//!   certificate (`credentials.xcode_certificate`); the bundle id and, for production traffic, the
//!   Apple app id must be the app's;
//! - a request that does not verify is a *rejected request*: its raw body is kept (`rejected = true`,
//!   `error = "rejected: …"`), capped at 30 per (app, IP /64) and 300 per app every 10 minutes
//!   (429 past that), and answered 400 with the message — never `apps.last_notification_at`;
//! - a verified request is stored in `store_notifications`, classified, applied through the same
//!   purchase pipeline as `POST /v1/receipts` ([`crate::receipts::apply_from_store`]), marked
//!   processed and, when it concerned a purchase we know, moves `apps.last_notification_at`;
//! - a payload that verifies but cannot be applied answers 400 (its `error` is the response
//!   message); our own failures answer 500 with `The notification could not be processed.`;
//! - `TEST` and summary notifications are acknowledged, an unknown purchase is acknowledged without
//!   creating anything unless `credentials.track_new_purchases` is true, an older period never rolls
//!   the chain back, and a replayed notification applies nothing new.
//!
//! Replay: the row id of a notification that names its `notificationUUID` is derived from
//! `(app, uuid)`, so Apple's retry finds the processed row ([`fr_db::notifications::Recorded`]) and
//! is acknowledged without applying it again. A retry of a failed row is processed again. The
//! TypeScript stores a random `ntf_…` row per delivery; the applied state is identical because the
//! purchase pipeline is idempotent.
//!
//! Gaps of this block (for `prd/rust-migration/EVIDENCE.md`): the app's sealed In-App Purchase key is
//! opened in memory, but Refund Control itself is a later block, so a `CONSUMPTION_REQUEST` is
//! acknowledged without a consumption answer and no `refund_requests` row is written;
//! `REFUND`/`REFUND_DECLINED` do not update Refund Control rows. A subscription chain an import
//! keyed by a guessed id takes Apple's original transaction id before the purchase is looked up
//! (`crate::imported_chains`).
//!
//! Forwarding: with `apps.notification_forward_url` set, every delivery (a rejected one within the
//! rejected-request limit too) is posted to it after the answer, with the request's content type,
//! and the answer is recorded as `forward_status` ([`crate::store_forward`]).

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use fr_core::types::Store;
use fr_stores::apple::{
    AppleJwsOptions, AppleRenewalInfo, AppleTransaction, ApplyDecision, NotificationAction,
    NotificationPayload, StoredChain, action_of, check_app, plan_application, verify_apple_jws,
    verify_notification_body,
};
use serde_json::{Value, json};

use crate::AppState;
use crate::deferred::Deferred;
use crate::receipts;
use crate::rejected;
use crate::sdk;

/// The store notification routes: Apple here, Google Play in [`crate::google_notifications`],
/// Stripe in [`crate::stripe_notifications`] and Paddle in [`crate::paddle_notifications`].
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/notifications/apple/{app_id}", post(apple_notification))
        .merge(crate::google_notifications::routes())
        .merge(crate::stripe_notifications::routes())
        .merge(crate::paddle_notifications::routes())
        .merge(crate::store_notifications::routes())
        .merge(crate::roku_notifications::routes())
}

/// `POST /v1/notifications/apple/{app_id}`. A forward to `apps.notification_forward_url` runs after
/// the answer ([`crate::deferred`]).
async fn apple_notification(
    state: State<AppState>,
    app_id: Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let deferred = Deferred::default();
    let mut response = handle_apple_notification(state, app_id, headers, body, &deferred).await;
    deferred.attach(&mut response);
    response
}

async fn handle_apple_notification(
    State(state): State<AppState>,
    Path(app_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
    deferred: &Deferred,
) -> Response {
    let now = state.now();
    let Some(database_url) = state.database_url() else {
        return internal();
    };
    let mut client = match fr_db::connect(database_url).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("apple notification: connect failed: {error}");
            return internal();
        }
    };
    let app = match fr_db::notifications::notification_app(&client, &app_id).await {
        Ok(app) => app,
        Err(error) => {
            eprintln!("apple notification: reading the app failed: {error}");
            return internal();
        }
    };
    let Some(app) =
        app.filter(|app| app.app_type == "app_store" || app.app_type == "mac_app_store")
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Unknown App Store app." })),
        )
            .into_response();
    };
    let store = apple_store_of(&app.app_type);
    let raw = String::from_utf8_lossy(&body).into_owned();
    let expected_bundle = expected_bundle(&app);
    let options = jws_options(&state, &app, now);
    let forward = Forward {
        state: &state,
        deferred,
        content_type: headers
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("application/json"),
    };

    // Apple's signature and this app first: anything else is a rejected request, which never
    // changes the app's status.
    let payload = match verify_notification_body(&raw, &options) {
        Ok(payload) => payload,
        Err(error) => {
            return reject(
                &client,
                &app,
                store,
                &raw,
                error.to_string(),
                &headers,
                now,
                &forward,
            )
            .await;
        }
    };
    if let Err(error) = check_app(
        &payload,
        expected_bundle.as_deref(),
        app_apple_id(&app.credentials),
    ) {
        return reject(
            &client,
            &app,
            store,
            &raw,
            error.to_string(),
            &headers,
            now,
            &forward,
        )
        .await;
    }

    // One row per Apple notification: a UUID names it, a payload without one keeps a random id.
    let id = match payload
        .notification_uuid
        .as_deref()
        .filter(|uuid| !uuid.is_empty())
    {
        Some(uuid) => format!(
            "ntf_{}",
            &fr_db::models::sha256_hex(&format!("{}\n{uuid}", app.id))[..16]
        ),
        None => match fr_db::purchases::new_id(&client, "ntf_", 16).await {
            Ok(id) => id,
            Err(error) => {
                eprintln!("apple notification: generating an id failed: {error}");
                return internal();
            }
        },
    };
    let recorded = fr_db::notifications::record(
        &client,
        &fr_db::notifications::NewNotification {
            id: &id,
            project_id: &app.project_id,
            app_id: &app.id,
            store: store.as_str(),
            body: &raw,
            received_at: now,
        },
    )
    .await;
    let recorded = match recorded {
        Ok(recorded) => recorded,
        Err(error) => {
            eprintln!("apple notification: storing the request failed: {error}");
            return internal();
        }
    };
    // The TypeScript stores and forwards every delivery under a new id, so each delivery is
    // forwarded here too: a new row, a retried one and a replay of a processed one alike. The
    // status is 0 until the forward's answer is recorded (#167): one the Worker cancels before
    // its answer stays 0, and the cron retries it (`crate::tick`).
    if app.notification_forward_url.is_some()
        && let Err(error) = fr_db::notifications::set_forward_status(&client, &id, 0).await
    {
        eprintln!("apple notification: marking the forward failed: {error}");
    }
    forward.send(&app, &id, &raw);
    if recorded == fr_db::notifications::Recorded::AlreadyProcessed {
        return (StatusCode::OK, Json(json!({ "ok": true }))).into_response();
    }

    let notification_type = payload.notification_type().unwrap_or_default();
    if let Err(error) = fr_db::notifications::classify(
        &client,
        &id,
        notification_type,
        payload.subtype(),
        payload.environment().as_deref(),
    )
    .await
    {
        eprintln!("apple notification: classifying the request failed: {error}");
        return fail(
            &client,
            &id,
            StatusCode::INTERNAL_SERVER_ERROR,
            "The notification could not be processed.",
        )
        .await;
    }

    // Only a request Apple signed gets the app's sealed In-App Purchase key (refund answers,
    // re-reads), in memory only. A key this server cannot open reads as "no key": notifications keep
    // flowing, and the steps that need a key are skipped.
    let app = crate::store_secrets::with_store_secrets_or_none(&state, app);
    let create_if_unknown = app.credentials.get("track_new_purchases") == Some(&Value::Bool(true));
    let outcome = process(
        &state,
        &mut client,
        &app,
        &payload,
        store,
        expected_bundle.as_deref(),
        create_if_unknown,
        &options,
        now,
    )
    .await;
    match outcome {
        Ok(known) => {
            if let Err(error) = fr_db::notifications::mark_processed(&client, &id, now).await {
                eprintln!("apple notification: marking processed failed: {error}");
                return fail(
                    &client,
                    &id,
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "The notification could not be processed.",
                )
                .await;
            }
            if known
                && let Err(error) =
                    fr_db::notifications::touch_app_last_notification(&client, &app.id, now).await
            {
                eprintln!("apple notification: updating last_notification_at failed: {error}");
                return fail(
                    &client,
                    &id,
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "The notification could not be processed.",
                )
                .await;
            }
            (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
        }
        Err(Failure::Notification(message)) => {
            fail(&client, &id, StatusCode::BAD_REQUEST, &message).await
        }
        Err(Failure::Internal(cause)) => {
            eprintln!("Processing an Apple notification failed: {cause}");
            fail(
                &client,
                &id,
                StatusCode::INTERNAL_SERVER_ERROR,
                "The notification could not be processed.",
            )
            .await
        }
    }
}

/// `noteAppleRefund` with the transaction's revocation date (or now).
async fn note_apple_refund(
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    store: Store,
    transaction: &AppleTransaction,
    now: DateTime<Utc>,
) -> Result<(), fr_db::models::QueryError> {
    let at = transaction
        .revocation_date
        .and_then(DateTime::<Utc>::from_timestamp_millis)
        .unwrap_or(now);
    crate::refunds::note_apple_refund(
        client,
        &app.project_id,
        store.as_str(),
        transaction.transaction_id(),
        at,
    )
    .await
}

/// Why a verified notification cannot be applied: a 400 the caller may show, or our own failure.
enum Failure {
    /// `NotificationError` in the TypeScript: 400, and its message is the response body.
    Notification(String),
    /// Anything else: 500 with the generic body.
    Internal(String),
}

impl From<fr_db::models::QueryError> for Failure {
    fn from(error: fr_db::models::QueryError) -> Self {
        Self::Internal(error.to_string())
    }
}

/// `processNotification`: what this notification does to the purchase, and whether it concerns a
/// purchase we know (`apps.last_notification_at` moves only then).
#[allow(clippy::too_many_arguments)]
async fn process(
    state: &AppState,
    client: &mut fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    payload: &NotificationPayload,
    store: Store,
    expected_bundle: Option<&str>,
    create_if_unknown: bool,
    options: &AppleJwsOptions,
    now: DateTime<Utc>,
) -> Result<bool, Failure> {
    let action = action_of(payload);
    match action {
        NotificationAction::Acknowledge => return Ok(true),
        NotificationAction::NoPurchase => return Ok(false),
        _ => {}
    }
    let Some(transaction_jws) = payload.signed_transaction_info() else {
        // `action_of` only returns the actions below when a transaction is present.
        return Ok(false);
    };
    let transaction = verify_transaction(transaction_jws, options, expected_bundle)?;
    let renewal = match payload.signed_renewal_info() {
        Some(jws) => Some(
            verify_apple_jws::<AppleRenewalInfo>(jws, options).map_err(|error| {
                Failure::Notification(format!("The App Store renewal info is not valid: {error}."))
            })?,
        ),
        None => None,
    };
    // A chain imported under a guessed key takes Apple's original_transaction_id now
    // (`adoptImportedChain`, after the Refund Control actions as in the TypeScript).
    if transaction.is_subscription()
        && !matches!(
            action,
            NotificationAction::ConsumptionRequest { .. } | NotificationAction::RefundDeclined
        )
    {
        crate::imported_chains::adopt_imported_chain(
            client,
            &app.project_id,
            &crate::imported_chains::ChainIds {
                store: store.as_str(),
                store_key: transaction.original_transaction_id(),
                store_transaction_id: Some(transaction.transaction_id()),
                original_transaction_id: Some(transaction.original_transaction_id()),
                ..Default::default()
            },
            None,
        )
        .await?;
    }

    match action {
        // Refund Control: answer Apple's refund request, or record that Apple declined one
        // (`services/refunds.ts`).
        NotificationAction::ConsumptionRequest {
            reason,
            requested_at_ms,
        } => {
            crate::refunds::handle_consumption_request(
                state,
                client,
                app,
                &transaction,
                requested_at_ms,
                reason.as_deref(),
                now,
            )
            .await?;
            Ok(true)
        }
        NotificationAction::RefundDeclined => {
            let at = payload
                .signed_date
                .and_then(DateTime::<Utc>::from_timestamp_millis)
                .unwrap_or(now);
            crate::refunds::note_refund_declined(client, app, &transaction, at, now).await?;
            Ok(true)
        }
        NotificationAction::Observe => {
            Ok(purchase_is_known(client, &app.project_id, store, &transaction).await?)
        }
        NotificationAction::StateChange => {
            let previous = existing_subscription(client, &app.project_id, store, &transaction)
                .await?
                .map(|row| {
                    let subscription = sdk::subscription_from_row(&row)
                        .map_err(|error| Failure::Internal(error.to_string()))?;
                    Ok::<_, Failure>(StoredChain::from_core(&subscription))
                })
                .transpose()?;
            let decision = plan_application(
                payload,
                &transaction,
                renewal.as_ref(),
                store,
                now,
                previous.as_ref(),
                create_if_unknown,
            )
            .map_err(|error| Failure::Internal(format!("mapping the purchase failed: {error}")))?;
            match decision {
                ApplyDecision::OlderPeriod { record_refund } => {
                    // An older period never rolls the chain back, but a REFUND still answers a
                    // refund request for that transaction (`noteAppleRefund`).
                    if record_refund {
                        note_apple_refund(client, app, store, &transaction, now).await?;
                    }
                    Ok(true)
                }
                ApplyDecision::Apply(plan) => {
                    if plan.record_refund {
                        note_apple_refund(client, app, store, &transaction, now).await?;
                    }
                    receipts::apply_from_store(
                        client,
                        &app.project_id,
                        &app.id,
                        &plan.purchase,
                        now,
                        plan.create_if_unknown,
                        plan.app_user_id_hint.as_deref(),
                        None,
                    )
                    .await
                    .map_err(|error| Failure::Internal(error.to_string()))
                }
            }
        }
        NotificationAction::Acknowledge | NotificationAction::NoPurchase => Ok(false),
    }
}

/// `existingFor` for a subscription: the chain its `original_transaction_id` names.
async fn existing_subscription(
    client: &fr_db::Client,
    project_id: &str,
    store: Store,
    transaction: &AppleTransaction,
) -> Result<Option<fr_db::models::SubscriptionRow>, Failure> {
    if !transaction.is_subscription() {
        return Ok(None);
    }
    Ok(fr_db::purchases::subscription_by_store_key(
        client,
        project_id,
        store.as_str(),
        transaction.original_transaction_id(),
    )
    .await?)
}

/// `!!existingFor(...)`: whether this project/store already holds the purchase the transaction
/// names (a chain by its key, a one-time purchase by its transaction id).
async fn purchase_is_known(
    client: &fr_db::Client,
    project_id: &str,
    store: Store,
    transaction: &AppleTransaction,
) -> Result<bool, Failure> {
    if transaction.is_subscription() {
        return Ok(
            existing_subscription(client, project_id, store, transaction)
                .await?
                .is_some(),
        );
    }
    Ok(fr_db::purchases::non_subscription_by_store_transaction(
        client,
        project_id,
        store.as_str(),
        transaction.transaction_id(),
    )
    .await?
    .is_some())
}

/// `verifyTransactionJws` with `source: "device"`: a bad JWS or another bundle id is a 400.
fn verify_transaction(
    jws: &str,
    options: &AppleJwsOptions,
    expected_bundle: Option<&str>,
) -> Result<AppleTransaction, Failure> {
    let transaction: AppleTransaction = verify_apple_jws(jws, options).map_err(|error| {
        Failure::Notification(format!("The App Store transaction is not valid: {error}."))
    })?;
    let transaction = transaction.normalized().map_err(|_| {
        Failure::Notification("The JWS is not an App Store transaction.".to_owned())
    })?;
    if let Some(expected) = expected_bundle.filter(|expected| !expected.is_empty())
        && transaction.bundle_id.as_deref() != Some(expected)
    {
        let found = transaction
            .bundle_id
            .clone()
            .unwrap_or_else(|| "undefined".to_owned());
        return Err(Failure::Notification(format!(
            "The transaction is for bundle id {found}, not {expected}."
        )));
    }
    Ok(transaction)
}

/// The JWS options for this app: Apple's roots (or the test override) and its Xcode test root.
pub(crate) fn jws_options(
    state: &AppState,
    app: &fr_db::notifications::NotificationAppRow,
    now: DateTime<Utc>,
) -> AppleJwsOptions {
    let mut options = AppleJwsOptions::new(now);
    if let Some(roots) = state.apple_test_roots() {
        options = options.with_apple_roots(roots.to_vec());
    }
    options.with_xcode_roots(xcode_roots(app))
}

/// `expectedBundleId`: the credentials' `bundle_id`, else the app's.
pub(crate) fn expected_bundle(app: &fr_db::notifications::NotificationAppRow) -> Option<String> {
    app.credentials
        .get("bundle_id")
        .and_then(Value::as_str)
        .filter(|bundle| !bundle.is_empty())
        .map(str::to_owned)
        .or_else(|| app.bundle_id.clone().filter(|bundle| !bundle.is_empty()))
}

/// `credentials.app_apple_id`, as the number the production check compares.
fn app_apple_id(credentials: &Value) -> Option<i64> {
    match credentials.get("app_apple_id") {
        Some(Value::Number(number)) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .filter(|value| value.fract() == 0.0)
                .map(|value| value as i64)
        }),
        Some(Value::String(value)) => value.trim().parse().ok(),
        _ => None,
    }
}

/// `xcodeRootsOf`: the DER of `credentials.xcode_certificate` (PEM or base64 DER), or none when it
/// is absent or does not decode.
fn xcode_roots(app: &fr_db::notifications::NotificationAppRow) -> Vec<Vec<u8>> {
    let certificate = app
        .credentials
        .get("xcode_certificate")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|certificate| !certificate.is_empty());
    certificate
        .and_then(|certificate| decode_certificate(certificate).ok())
        .into_iter()
        .collect()
}

/// `pemToDer` (`stores/apple/jws.ts`): the markers out, the base64 decoded leniently.
fn decode_certificate(pem: &str) -> Result<Vec<u8>, base64::DecodeError> {
    let body = pem
        .replace("-----BEGIN CERTIFICATE-----", "")
        .replace("-----END CERTIFICATE-----", "");
    let mut normalized = String::with_capacity(body.len());
    for byte in body.bytes() {
        match byte {
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            b'-' => normalized.push('+'),
            b'_' => normalized.push('/'),
            byte => normalized.push(byte as char),
        }
    }
    base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD_NO_PAD,
        normalized.trim_end_matches('='),
    )
}

/// `appleStoreOf`.
pub(crate) fn apple_store_of(app_type: &str) -> Store {
    if app_type == "mac_app_store" {
        Store::MacAppStore
    } else {
        Store::AppStore
    }
}

/// `logRejected`: keeps the request (within the limits) and answers 400 with its message.
#[allow(clippy::too_many_arguments)]
async fn reject(
    client: &fr_db::Client,
    app: &fr_db::notifications::NotificationAppRow,
    store: Store,
    raw: &str,
    message: String,
    headers: &HeaderMap,
    now: DateTime<Utc>,
    forward: &Forward<'_>,
) -> Response {
    let error = format!("rejected: {message}");
    match rejected::log_rejected(
        client,
        &app.id,
        &app.project_id,
        headers,
        now,
        rejected::Rejection {
            store: store.as_str(),
            raw,
            error: &error,
            notification_type: None,
            subtype: None,
        },
    )
    .await
    {
        // Still forwarded (within the rejected-request limit), so a dual run's other server
        // decides for itself.
        Ok(Some(rejected_id)) => forward.send(app, &rejected_id, raw),
        Ok(None) => return rejected::too_many_rejected(),
        Err(error) => {
            eprintln!("apple notification: counting a rejected request failed: {error}");
            return internal();
        }
    }
    (StatusCode::BAD_REQUEST, Json(json!({ "error": message }))).into_response()
}

/// The Apple `forward()`: the exact body Apple sent, with the request's content type, to the app's
/// forwarding URL (no outbound guard, as in the TypeScript), after the answer.
struct Forward<'a> {
    state: &'a AppState,
    deferred: &'a Deferred,
    content_type: &'a str,
}

impl Forward<'_> {
    fn send(&self, app: &fr_db::notifications::NotificationAppRow, id: &str, raw: &str) {
        if let Some(url) = app.notification_forward_url.as_deref() {
            crate::store_forward::forward_unguarded(
                self.state,
                self.deferred,
                url,
                id,
                raw,
                self.content_type,
            );
        }
    }
}

/// The 500 body (`The notification could not be processed.`), also used for infrastructure failures
/// that happen before a row exists.
fn internal() -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "error": "The notification could not be processed." })),
    )
        .into_response()
}

/// `fail`: records the message on the row and answers with it.
async fn fail(client: &fr_db::Client, id: &str, status: StatusCode, message: &str) -> Response {
    if let Err(error) = fr_db::notifications::set_error(client, id, message).await {
        eprintln!("apple notification: storing the failure failed: {error}");
    }
    (status, Json(json!({ "error": message }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn certificates_decode_from_pem_and_base64_der() {
        let der = [0x30, 0x03, 0x02, 0x01, 0x01];
        let base64 = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, der);
        assert_eq!(decode_certificate(&base64).unwrap(), der);
        let pem = format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----",
            base64
        );
        assert_eq!(decode_certificate(&pem).unwrap(), der);
    }

    #[test]
    fn the_xcode_certificate_is_a_trusted_root() {
        let credentials = json!({ "xcode_certificate": "-----BEGIN CERTIFICATE-----\nMAMCAQE=\n-----END CERTIFICATE-----" });
        let app = fr_db::notifications::NotificationAppRow {
            id: "app_ios".to_owned(),
            project_id: "proj".to_owned(),
            app_type: "app_store".to_owned(),
            bundle_id: Some("com.example.scanner".to_owned()),
            credentials,
            secrets: None,
            secret_hints: json!({}),
            notification_forward_url: None,
            last_notification_at: None,
        };
        assert_eq!(xcode_roots(&app), vec![vec![0x30, 0x03, 0x02, 0x01, 0x01]]);
    }

    #[test]
    fn bundle_and_apple_app_id_follow_the_credentials_first() {
        let mut app = fr_db::notifications::NotificationAppRow {
            id: "app_ios".to_owned(),
            project_id: "proj".to_owned(),
            app_type: "app_store".to_owned(),
            bundle_id: Some("com.example.app".to_owned()),
            credentials: json!({}),
            secrets: None,
            secret_hints: json!({}),
            notification_forward_url: None,
            last_notification_at: None,
        };
        assert_eq!(expected_bundle(&app).as_deref(), Some("com.example.app"));
        app.credentials = json!({ "bundle_id": "com.example.scanner" });
        assert_eq!(
            expected_bundle(&app).as_deref(),
            Some("com.example.scanner")
        );
        app.credentials = json!({ "bundle_id": "", "app_apple_id": "1234567890" });
        assert_eq!(expected_bundle(&app).as_deref(), Some("com.example.app"));
        assert_eq!(app_apple_id(&app.credentials), Some(1_234_567_890));
        assert_eq!(app_apple_id(&json!({ "app_apple_id": 42 })), Some(42));
        assert_eq!(app_apple_id(&json!({ "app_apple_id": "nope" })), None);
    }
}
