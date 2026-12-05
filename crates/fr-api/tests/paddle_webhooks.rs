//! `POST /v1/notifications/paddle/{app_id}` against a real database, with a fake Paddle API behind
//! the injected gateway.
//!
//! The fake answers the re-reads the TypeScript makes: `GET /subscriptions/{id}`,
//! `GET /transactions/{id}` and `GET /transactions?subscription_id=…`. The router is driven with
//! `tower::ServiceExt::oneshot`, exactly like `apple_notifications`.
//!
//! What it proves:
//! - a valid `Paddle-Signature` (`ts=…;h1=…`, HMAC-SHA256 of `"{ts}:{raw body}"`) applies a
//!   subscription through the receipt pipeline (subscription, transaction, INITIAL_PURCHASE,
//!   customer info) and records `store_notifications` with type/subtype/environment, then moves
//!   `apps.last_notification_at`;
//! - a one-time `transaction.completed` records a NON_RENEWING_PURCHASE keyed by its transaction id;
//! - a timestamp outside the five-minute window, another secret, a malformed header and a missing
//!   secret are 400 rejected requests and apply nothing; an unknown or non-Paddle app is 404;
//! - an approved full refund marks the paid period refunded (CANCELLATION with `is_refund`), and a
//!   chargeback reversal takes it back (REFUND_REVERSED);
//! - `subscription.canceled` ends access at `canceled_at` and records CANCELLATION;
//! - the same event id again is `duplicate` and adds no event row;
//! - a database that cannot be reached is 500 with the retry body (Paddle retries only a 5xx).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use fr_api::{AppState, PaddleFuture, PaddleGateway};
use fr_db::{Client, Executor};
use fr_stores::paddle::api::{PaddleRequest, PaddleResponse};
use fr_stores::paddle::sign_paddle_payload;
use fr_test_support::{TestDb as Database, connect_ready};
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

mod forward_common;
use forward_common::{FakeForward, forward_status, header, set_forward_url};

/// 2026-09-01T12:00:00Z.
const T0: i64 = 1_788_264_000_000;
const DAY: i64 = 86_400_000;
const PROJECT: &str = "proj_paddle_hooks";
const APP: &str = "app_paddle_hook";
const SECRET: &str = "pdl_ntfset_testonlysecret000000000000";

const SEED: &str = include_str!("sqlite/paddle_webhooks_seed.sql");

fn t0() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(T0).expect("a valid timestamp")
}

fn at(days: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(T0 + days * DAY).expect("a valid timestamp")
}

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn stamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

// ---- The fake Paddle API -----------------------------------------------------------------------

/// Answers the subscription/transaction reads a webhook makes, from fixtures the test sets.
#[derive(Default)]
struct FakePaddle {
    subscriptions: Mutex<HashMap<String, Value>>,
    transactions: Mutex<HashMap<String, Value>>,
    calls: Mutex<Vec<String>>,
}

impl FakePaddle {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn put_subscription(&self, id: &str, subscription: Value) {
        self.subscriptions
            .lock()
            .unwrap()
            .insert(id.to_owned(), subscription);
    }

    fn put_transaction(&self, id: &str, transaction: Value) {
        self.transactions
            .lock()
            .unwrap()
            .insert(id.to_owned(), transaction);
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl PaddleGateway for FakePaddle {
    fn send<'a>(&'a self, request: PaddleRequest) -> PaddleFuture<'a> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(request.url.clone());
            let path = request.path().to_owned();
            let path = path.split('?').next().unwrap_or_default();
            let not_found = || {
                PaddleResponse::json(
                    404,
                    json!({"error": {"code": "entity_not_found", "detail": "Not found"}})
                        .to_string(),
                )
            };
            if let Some(id) = path.strip_prefix("/subscriptions/") {
                return Ok(match self.subscriptions.lock().unwrap().get(id) {
                    Some(subscription) => {
                        PaddleResponse::json(200, json!({"data": subscription}).to_string())
                    }
                    None => not_found(),
                });
            }
            if let Some(id) = path.strip_prefix("/transactions/") {
                return Ok(match self.transactions.lock().unwrap().get(id) {
                    Some(transaction) => {
                        PaddleResponse::json(200, json!({"data": transaction}).to_string())
                    }
                    None => not_found(),
                });
            }
            if path == "/transactions" {
                let subscription_id = request
                    .url
                    .split("subscription_id=")
                    .nth(1)
                    .and_then(|rest| rest.split('&').next())
                    .unwrap_or_default();
                let data: Vec<Value> = self
                    .transactions
                    .lock()
                    .unwrap()
                    .values()
                    .filter(|transaction| {
                        transaction
                            .get("subscription_id")
                            .and_then(Value::as_str)
                            .is_some_and(|id| id == subscription_id)
                    })
                    .cloned()
                    .collect();
                return Ok(PaddleResponse::json(
                    200,
                    json!({"data": data, "meta": {"pagination": {"has_more": false, "next": null}}})
                        .to_string(),
                ));
            }
            Ok(PaddleResponse::json(
                404,
                json!({"error": {"code": "not_found", "detail": "Not found"}}).to_string(),
            ))
        })
    }
}

// ---- Fixtures ----------------------------------------------------------------------------------

fn subscription(status: &str) -> Value {
    json!({
        "id": "sub_1", "status": status, "customer_id": "ctm_1", "currency_code": "USD",
        "created_at": "2026-01-01T00:00:00Z", "started_at": "2026-01-01T00:00:00Z",
        "current_billing_period": {"starts_at": "2026-09-01T00:00:00Z", "ends_at": "2026-10-01T00:00:00Z"},
        "items": [{
            "status": "active", "quantity": 1, "recurring": true,
            "price": {"id": "pri_monthly", "product_id": "pro_1",
                      "unit_price": {"amount": "999", "currency_code": "USD"}}
        }],
        "custom_data": {"app_user_id": "user_1"}
    })
}

fn paid_transaction() -> Value {
    json!({
        "id": "txn_1", "status": "completed", "currency_code": "USD", "origin": "web",
        "subscription_id": "sub_1",
        "billing_period": {"starts_at": "2026-09-01T00:00:00Z", "ends_at": "2026-10-01T00:00:00Z"},
        "items": [{"price": {"id": "pri_monthly", "product_id": "pro_1",
                              "unit_price": {"amount": "999", "currency_code": "USD"}}, "quantity": 1}],
        "details": {"totals": {"total": "1069", "tax": "70", "currency_code": "USD"}},
        "address": {"country_code": "FR"}
    })
}

fn one_time_transaction() -> Value {
    json!({
        "id": "txn_9", "status": "completed", "currency_code": "USD", "origin": "web",
        "billed_at": "2026-08-20T10:00:00Z",
        "items": [{"price": {"id": "pri_lifetime", "product_id": "pro_lifetime",
                              "unit_price": {"amount": "4999", "currency_code": "USD"}}, "quantity": 1}],
        "details": {"totals": {"total": "4999", "currency_code": "USD"}},
        "address": {"country_code": "US"}
    })
}

fn event(id: &str, event_type: &str, data: Value) -> Value {
    json!({
        "event_id": id,
        "event_type": event_type,
        "occurred_at": stamp(t0()),
        "notification_id": format!("ntf_{id}"),
        "data": data
    })
}

fn adjustment(id: &str, action: &str, kind: &str, at: DateTime<Utc>) -> Value {
    json!({
        "event_id": id,
        "event_type": "adjustment.updated",
        "occurred_at": stamp(at),
        "notification_id": format!("ntf_{id}"),
        "data": {
            "id": "adj_1", "action": action, "type": kind, "status": "approved",
            "transaction_id": "txn_1", "subscription_id": "sub_1", "customer_id": "ctm_1",
            "currency_code": "USD",
            "created_at": stamp(at),
            "updated_at": stamp(at)
        }
    })
}

// ---- The harness -------------------------------------------------------------------------------

fn router(url: &str, fake: &Arc<FakePaddle>) -> Router {
    fr_api::router_with_state(AppState::with_clock(url, t0()).with_paddle_gateway(fake.clone()))
}

async fn post(
    router: &Router,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(Method::POST).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut response = router
        .clone()
        .oneshot(
            request
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    // The forwards queued for after the answer (`flushStoreForwards()`).
    for job in fr_api::take_deferred(&mut response) {
        job.await;
    }
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, body)
}

async fn notify(
    router: &Router,
    app: &str,
    event: &Value,
    secret: &str,
    timestamp: i64,
) -> (StatusCode, Value) {
    let raw = serde_json::to_string(event).expect("an event");
    notify_raw(router, app, &raw, secret, timestamp).await
}

async fn notify_raw(
    router: &Router,
    app: &str,
    raw: &str,
    secret: &str,
    timestamp: i64,
) -> (StatusCode, Value) {
    let signature = sign_paddle_payload(secret, raw, timestamp);
    let (status, body) = post(
        router,
        &format!("/v1/notifications/paddle/{app}"),
        &[("paddle-signature", &signature)],
        raw,
    )
    .await;
    (status, body)
}

async fn count(client: &Client, sql: &str) -> i64 {
    client
        .query_one(sql, &[])
        .await
        .expect("a count")
        .get("count")
}

async fn event_types(client: &Client) -> Vec<String> {
    client
        .query(
            "select type from events where project_id = $1 order by created_at, id",
            &[&PROJECT],
        )
        .await
        .expect("event rows")
        .into_iter()
        .map(|row| row.get::<_, String>("type"))
        .collect()
}

// ---- Tests -------------------------------------------------------------------------------------

#[tokio::test]
async fn a_signed_subscription_event_applies_the_purchase() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    fake.put_subscription("sub_1", subscription("active"));
    fake.put_transaction("txn_1", paid_transaction());
    let router = router(&db.url(), &fake);
    let client = connect_ready(&db.url()).await;

    let created = event(
        "evt_1",
        "subscription.created",
        json!({"id": "sub_1", "custom_data": {"app_user_id": "user_1"}}),
    );
    let (status, body) = notify(&router, APP, &created, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"status": "processed"}));

    let row = fr_db::purchases::subscription_by_store_key(&client, PROJECT, "paddle", "sub_1")
        .await
        .expect("the chain")
        .expect("a stored chain");
    assert_eq!(row.product_identifier, "pri_monthly");
    assert_eq!(row.store_transaction_id.as_deref(), Some("txn_1"));
    assert_eq!(row.price_amount, Some(10.69));
    assert_eq!(row.price_currency.as_deref(), Some("USD"));
    assert!(row.is_sandbox);
    assert_eq!(row.expires_date, Some(ts("2026-10-01T00:00:00Z")));
    assert_eq!(row.country_code.as_deref(), Some("FR"));
    assert_eq!(row.period_type, "normal");
    // The custom_data hint named the customer; a chain with no owner would be anonymous.
    let customer = fr_db::models::customer_by_id(&client, &row.customer_id)
        .await
        .expect("a customer read")
        .expect("a customer");
    assert_eq!(customer.original_app_user_id, "user_1");

    assert_eq!(
        event_types(&client).await,
        vec!["INITIAL_PURCHASE".to_owned()]
    );

    let notification = client
        .query_one(
            "select type, subtype, environment, processed_at, error, rejected from store_notifications where id = $1",
            &[&format!("paddle_{APP}_evt_1")],
        )
        .await
        .expect("the notification row");
    assert_eq!(
        notification.get::<_, String>("type"),
        "subscription.created"
    );
    assert_eq!(notification.get::<_, String>("subtype"), "sub_1");
    assert_eq!(notification.get::<_, String>("environment"), "sandbox");
    assert!(
        notification
            .get::<_, Option<DateTime<Utc>>>("processed_at")
            .is_some()
    );
    assert_eq!(notification.get::<_, Option<String>>("error"), None);
    assert!(!notification.get::<_, bool>("rejected"));

    let last: Option<DateTime<Utc>> = client
        .query_one(
            "select last_notification_at from apps where id = $1",
            &[&APP],
        )
        .await
        .expect("the app row")
        .get("last_notification_at");
    assert!(last.is_some(), "a processed purchase moves the app's stamp");

    // The re-read is the whole subscription: the chain, its newest transactions.
    let calls = fake.calls();
    assert!(
        calls.iter().any(|url| url.contains("/subscriptions/sub_1")),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|url| url.contains("/transactions?") && url.contains("subscription_id=sub_1")),
        "{calls:?}"
    );
}

#[tokio::test]
async fn a_signed_one_time_transaction_applies_a_purchase() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    fake.put_transaction("txn_9", one_time_transaction());
    let router = router(&db.url(), &fake);
    let client = connect_ready(&db.url()).await;

    let completed = event("evt_9", "transaction.completed", json!({"id": "txn_9"}));
    let (status, body) = notify(&router, APP, &completed, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"status": "processed"}));

    let row = fr_db::purchases::non_subscription_by_store_transaction(
        &client, PROJECT, "paddle", "txn_9",
    )
    .await
    .expect("the purchase")
    .expect("a one-time purchase");
    assert_eq!(row.product_identifier, "pri_lifetime");
    assert_eq!(row.price_amount, Some(49.99));
    assert_eq!(row.purchase_date, ts("2026-08-20T10:00:00Z"));
    assert!(row.is_sandbox);
    assert_eq!(
        event_types(&client).await,
        vec!["NON_RENEWING_PURCHASE".to_owned()]
    );
    assert_eq!(
        count(
            &client,
            "select count(*) as count from store_notifications where id = 'paddle_app_paddle_hook_evt_9' and processed_at is not null"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn a_replay_window_a_wrong_secret_and_a_malformed_header_are_rejected() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    fake.put_subscription("sub_1", subscription("active"));
    fake.put_transaction("txn_1", paid_transaction());
    let router = router(&db.url(), &fake);
    let client = connect_ready(&db.url()).await;
    let created = event("evt_1", "subscription.created", json!({"id": "sub_1"}));

    // 301 seconds old: outside the five-minute tolerance, and its signature is otherwise valid.
    let (status, body) = notify(&router, APP, &created, SECRET, t0().timestamp() - 301).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], json!(7000));
    assert_eq!(
        body["message"],
        json!("The Paddle-Signature timestamp is outside the 5-minute tolerance.")
    );

    let (status, body) = notify(
        &router,
        APP,
        &created,
        "pdl_ntfset_anothersecret0000000000000",
        t0().timestamp(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!(
            "No signature in Paddle-Signature matches the payload. Check the notification destination's secret key."
        )
    );

    let raw = serde_json::to_string(&created).unwrap();
    let (status, body) = post(
        &router,
        &format!("/v1/notifications/paddle/{APP}"),
        &[("paddle-signature", "ts=soon;h1=abc")],
        &raw,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("The Paddle-Signature header has no ts or no h1 signature.")
    );

    // Nothing applied, and every rejection is kept as a rejected request (never the app's status).
    assert!(
        fr_db::purchases::subscription_by_store_key(&client, PROJECT, "paddle", "sub_1")
            .await
            .expect("the read")
            .is_none()
    );
    assert_eq!(
        count(
            &client,
            "select count(*) as count from store_notifications where rejected"
        )
        .await,
        3
    );
}

#[tokio::test]
async fn an_unknown_app_a_non_paddle_app_and_a_missing_secret_are_refused() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    let router = router(&db.url(), &fake);
    let created = event("evt_1", "subscription.created", json!({"id": "sub_1"}));

    let (status, body) = notify(&router, "app_nope", &created, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["code"], json!(7259));
    assert_eq!(body["message"], json!("No Paddle app with this id."));

    let (status, body) = notify(
        &router,
        "app_paddle_hook_store",
        &created,
        SECRET,
        t0().timestamp(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["code"], json!(7259));

    let (status, body) = notify(
        &router,
        "app_paddle_hook_nosecret",
        &created,
        SECRET,
        t0().timestamp(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], json!(7000));
    assert_eq!(
        body["message"],
        json!(
            "Save the notification destination's secret key (pdl_ntfset_…) in the app's settings, or use Apply in Paddle."
        )
    );
}

#[tokio::test]
async fn the_same_event_id_twice_is_a_duplicate_and_changes_nothing() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    fake.put_subscription("sub_1", subscription("active"));
    fake.put_transaction("txn_1", paid_transaction());
    let router = router(&db.url(), &fake);
    let client = connect_ready(&db.url()).await;
    let created = event(
        "evt_1",
        "subscription.created",
        json!({"id": "sub_1", "custom_data": {"app_user_id": "user_1"}}),
    );

    let (status, body) = notify(&router, APP, &created, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"status": "processed"}));

    let (status, body) = notify(&router, APP, &created, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"status": "duplicate"}));

    assert_eq!(
        event_types(&client).await,
        vec!["INITIAL_PURCHASE".to_owned()]
    );
    assert_eq!(
        count(
            &client,
            "select count(*) as count from transactions where project_id = 'proj_paddle_hooks'"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn an_approved_refund_marks_the_period_and_a_reversal_takes_it_back() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    fake.put_subscription("sub_1", subscription("active"));
    fake.put_transaction("txn_1", paid_transaction());
    let router = router(&db.url(), &fake);
    let client = connect_ready(&db.url()).await;
    let created = event(
        "evt_1",
        "subscription.created",
        json!({"id": "sub_1", "custom_data": {"app_user_id": "user_1"}}),
    );
    let (status, body) = notify(&router, APP, &created, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let refunded_at = ts("2026-09-01T06:00:00Z");
    let (status, body) = notify(
        &router,
        APP,
        &adjustment("adj_refund", "refund", "full", refunded_at),
        SECRET,
        t0().timestamp(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"status": "processed"}));

    let row = fr_db::purchases::subscription_by_store_key(&client, PROJECT, "paddle", "sub_1")
        .await
        .expect("the chain")
        .expect("a stored chain");
    assert_eq!(row.refunded_at, Some(refunded_at));
    assert_eq!(row.expires_date, Some(refunded_at));
    assert!(
        event_types(&client)
            .await
            .contains(&"CANCELLATION".to_owned())
    );
    let refund = client
        .query(
            "select payload from events where project_id = $1 and type = 'CANCELLATION'",
            &[&PROJECT],
        )
        .await
        .expect("the refund event");
    assert_eq!(refund.len(), 1);
    let payload: Value = refund[0].get("payload");
    assert_eq!(payload["event"]["type"], json!("CANCELLATION"));
    // The pipeline's refund shape: CUSTOMER_SUPPORT and a negative price. (`isRefund` itself is a
    // gap of `receipts.rs`, the same for Apple and Stripe refunds, so it is not asserted here.)
    assert_eq!(payload["event"]["cancel_reason"], json!("CUSTOMER_SUPPORT"));
    assert_eq!(payload["event"]["price"], json!(-10.69));

    // The chargeback reversal restores the period's own end.
    let (status, body) = notify(
        &router,
        APP,
        &adjustment("adj_reverse", "chargeback_reverse", "full", at(2)),
        SECRET,
        t0().timestamp(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"status": "processed"}));
    let row = fr_db::purchases::subscription_by_store_key(&client, PROJECT, "paddle", "sub_1")
        .await
        .expect("the chain")
        .expect("a stored chain");
    assert_eq!(row.refunded_at, None);
    assert_eq!(row.expires_date, Some(ts("2026-10-01T00:00:00Z")));
    assert!(
        event_types(&client)
            .await
            .contains(&"REFUND_REVERSED".to_owned())
    );
}

#[tokio::test]
async fn a_canceled_subscription_unsubscribes_and_ends_access() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    fake.put_subscription("sub_1", subscription("active"));
    fake.put_transaction("txn_1", paid_transaction());
    let router = router(&db.url(), &fake);
    let client = connect_ready(&db.url()).await;
    let created = event(
        "evt_1",
        "subscription.created",
        json!({"id": "sub_1", "custom_data": {"app_user_id": "user_1"}}),
    );
    let (status, body) = notify(&router, APP, &created, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let mut canceled = subscription("canceled");
    canceled["canceled_at"] = json!(stamp(at(14)));
    fake.put_subscription("sub_1", canceled);
    let (status, body) = notify(
        &router,
        APP,
        &event(
            "evt_cancel",
            "subscription.canceled",
            json!({"id": "sub_1"}),
        ),
        SECRET,
        t0().timestamp(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"status": "processed"}));

    let row = fr_db::purchases::subscription_by_store_key(&client, PROJECT, "paddle", "sub_1")
        .await
        .expect("the chain")
        .expect("a stored chain");
    assert_eq!(row.unsubscribe_detected_at, Some(at(14)));
    assert_eq!(row.expires_date, Some(at(14)));
    let events = event_types(&client).await;
    assert!(
        events.contains(&"INITIAL_PURCHASE".to_owned()),
        "{events:?}"
    );
    assert!(events.contains(&"CANCELLATION".to_owned()), "{events:?}");
}

/// A paused subscription with a scheduled resume (`scheduled_change.resume_at`) records the
/// auto-resume date and SUBSCRIPTION_PAUSED with `auto_resume_at_ms` (OPEN #25).
#[tokio::test]
async fn a_paused_subscription_records_its_resume_date_and_subscription_paused() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    fake.put_subscription("sub_1", subscription("active"));
    fake.put_transaction("txn_1", paid_transaction());
    let router = router(&db.url(), &fake);
    let client = connect_ready(&db.url()).await;
    let created = event(
        "evt_1",
        "subscription.created",
        json!({"id": "sub_1", "custom_data": {"app_user_id": "user_1"}}),
    );
    let (status, body) = notify(&router, APP, &created, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let mut paused = subscription("paused");
    paused["paused_at"] = json!(stamp(at(0)));
    paused["scheduled_change"] = json!({
        "action": "resume", "effective_at": stamp(at(10)), "resume_at": stamp(at(10))
    });
    fake.put_subscription("sub_1", paused);
    let (status, body) = notify(
        &router,
        APP,
        &event("evt_pause", "subscription.paused", json!({"id": "sub_1"})),
        SECRET,
        t0().timestamp(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let row = fr_db::purchases::subscription_by_store_key(&client, PROJECT, "paddle", "sub_1")
        .await
        .expect("the chain")
        .expect("a stored chain");
    assert_eq!(row.auto_resume_date, Some(at(10)));
    let events = event_types(&client).await;
    assert!(
        events.contains(&"SUBSCRIPTION_PAUSED".to_owned()),
        "{events:?}"
    );
    let payload: Value = client
        .query_one(
            "select payload from events where type = 'SUBSCRIPTION_PAUSED'",
            &[],
        )
        .await
        .expect("the pause event")
        .get("payload");
    assert_eq!(
        payload["event"]["auto_resume_at_ms"],
        json!(at(10).timestamp_millis())
    );
}

#[tokio::test]
async fn a_database_that_cannot_be_reached_is_a_retryable_500() {
    // No database: the route cannot read the app, so Paddle must retry.
    let url = "/nonexistent-fullrevenue-dir/paddle.db";
    let fake = FakePaddle::new();
    let router = router(url, &fake);
    let created = event("evt_1", "subscription.created", json!({"id": "sub_1"}));
    let (status, body) = notify(&router, APP, &created, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], json!(7101));
    assert_eq!(
        body["message"],
        json!("Temporary failure; Paddle will retry.")
    );
}

/// A signed body that is not an event is 400 and kept, with an id of its own.
#[tokio::test]
async fn a_signed_body_that_is_not_an_event_is_refused() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    let router = router(&db.url(), &fake);
    let client = connect_ready(&db.url()).await;
    let raw = r#"{"hello":"world"}"#;
    let (status, body) = notify_raw(&router, APP, raw, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["code"], json!(7000));
    assert_eq!(body["message"], json!("The body is not a Paddle event."));
    assert_eq!(
        count(
            &client,
            "select count(*) as count from store_notifications where id like 'paddle_app_paddle_hook_invalid_%' and error = 'The body is not a Paddle event.'"
        )
        .await,
        1
    );
    // A body that is signed but not an event never becomes a rejected request.
    assert_eq!(
        count(
            &client,
            "select count(*) as count from store_notifications where rejected"
        )
        .await,
        0
    );
    assert!(fake.calls().is_empty());
}

/// A simulated event (Paddle's "Simulate" tool) is acknowledged without a purchase.
#[tokio::test]
async fn a_simulated_event_is_acknowledged() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    let router = router(&db.url(), &fake);
    let client = connect_ready(&db.url()).await;
    let simulated = json!({
        "event_id": "ntfsimevt_1", "event_type": "subscription.created",
        "notification_id": "ntf_sim_1", "data": {"id": "sub_1"}
    });
    let (status, body) = notify(&router, APP, &simulated, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"status": "simulated"}));
    assert!(event_types(&client).await.is_empty());
    let last: Option<DateTime<Utc>> = client
        .query_one(
            "select last_notification_at from apps where id = $1",
            &[&APP],
        )
        .await
        .expect("the app row")
        .get("last_notification_at");
    assert!(last.is_some());
}

/// A live key records the production environment; the sandbox flag does not move it.
#[tokio::test]
async fn a_live_key_records_the_production_environment() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    fake.put_subscription("sub_1", subscription("active"));
    fake.put_transaction("txn_1", paid_transaction());
    let router = router(&db.url(), &fake);
    let client = connect_ready(&db.url()).await;
    let created = event(
        "evt_live",
        "subscription.created",
        json!({"id": "sub_1", "custom_data": {"app_user_id": "user_1"}}),
    );
    let (status, body) = notify(
        &router,
        "app_paddle_hook_live",
        &created,
        SECRET,
        t0().timestamp(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = fr_db::purchases::subscription_by_store_key(&client, PROJECT, "paddle", "sub_1")
        .await
        .expect("the chain")
        .expect("a stored chain");
    assert!(!row.is_sandbox);
    let environment: String = client
        .query_one(
            "select environment from store_notifications where id = $1",
            &[&"paddle_app_paddle_hook_live_evt_live"],
        )
        .await
        .expect("the notification row")
        .get("environment");
    assert_eq!(environment, "production");
}

/// A Paddle 500 is a 500 with the retry body, and the row keeps its error for the retry.
#[tokio::test]
async fn a_paddle_failure_is_a_retryable_500() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    let broken = BrokenPaddle;
    let router = fr_api::router_with_state(
        AppState::with_clock(db.url(), t0()).with_paddle_gateway(Arc::new(broken)),
    );
    let client = connect_ready(&db.url()).await;
    let created = event("evt_500", "subscription.created", json!({"id": "sub_1"}));
    let (status, body) = notify(&router, APP, &created, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], json!(7101));
    let row = client
        .query_one(
            "select processed_at, error from store_notifications where id = $1",
            &[&format!("paddle_{APP}_evt_500")],
        )
        .await
        .expect("the notification row");
    assert!(
        row.get::<_, Option<DateTime<Utc>>>("processed_at")
            .is_none(),
        "a temporary failure is retried"
    );
    assert!(row.get::<_, Option<String>>("error").is_some());
    assert!(fake.calls().is_empty());
}

/// The gateway that always answers a 500, like a Paddle outage.
struct BrokenPaddle;

impl PaddleGateway for BrokenPaddle {
    fn send<'a>(&'a self, _request: PaddleRequest) -> PaddleFuture<'a> {
        Box::pin(async move {
            Ok(PaddleResponse::json(
                500,
                json!({"error": {"code": "internal", "detail": "busy"}}).to_string(),
            ))
        })
    }
}

// ---- Forwarding (`apps.notification_forward_url`) -------------------------------------------------

fn forwarding_router(
    url: &str,
    fake: &Arc<FakePaddle>,
    forward: &Arc<FakeForward>,
    edition: fr_api::Edition,
) -> Router {
    fr_api::router_with_state(
        AppState::with_clock(url, t0())
            .with_edition(edition)
            .with_paddle_gateway(fake.clone())
            .with_export_transport(forward.clone()),
    )
}

/// `forwardStoreNotification`: a new event's raw body goes to the forward URL with the JSON content
/// type and its `paddle-signature`, the answer is recorded, and a redelivery is not forwarded again.
#[tokio::test]
async fn a_new_event_is_forwarded_once_with_its_signature() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    fake.put_subscription("sub_1", subscription("active"));
    fake.put_transaction("txn_1", paid_transaction());
    let forward = FakeForward::answering(202);
    let router = forwarding_router(&db.url(), &fake, &forward, fr_api::Edition::SelfHosted);
    let client = connect_ready(&db.url()).await;
    set_forward_url(&client, APP, "https://forward.example.com/paddle").await;

    let created = event(
        "evt_1",
        "subscription.created",
        json!({"id": "sub_1", "custom_data": {"app_user_id": "user_1"}}),
    );
    let raw = serde_json::to_string(&created).unwrap();
    let signature = sign_paddle_payload(SECRET, &raw, t0().timestamp());
    let (status, body) = post(
        &router,
        &format!("/v1/notifications/paddle/{APP}"),
        &[("paddle-signature", &signature)],
        &raw,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let requests = forward.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].url, "https://forward.example.com/paddle");
    assert_eq!(
        forward.follows(),
        vec![false],
        "a guarded forward records a 3xx unfollowed (`redirect: \"manual\"`)"
    );
    assert_eq!(requests[0].body, raw, "the raw body, byte for byte");
    assert_eq!(
        header(&requests[0], "content-type"),
        Some("application/json")
    );
    assert_eq!(
        header(&requests[0], "paddle-signature"),
        Some(signature.as_str())
    );
    let id = format!("paddle_{APP}_evt_1");
    assert_eq!(forward_status(&client, &id).await, Some(202));

    // Paddle's redelivery is a duplicate: not forwarded again.
    let (status, body) = post(
        &router,
        &format!("/v1/notifications/paddle/{APP}"),
        &[("paddle-signature", &signature)],
        &raw,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"status": "duplicate"}));
    assert_eq!(forward.requests().len(), 1);
}

/// A row left unprocessed by an earlier attempt is processed again, but only an insert forwards.
#[tokio::test]
async fn a_retried_event_is_not_forwarded_again() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    fake.put_subscription("sub_1", subscription("active"));
    fake.put_transaction("txn_1", paid_transaction());
    let forward = FakeForward::answering(200);
    let router = forwarding_router(&db.url(), &fake, &forward, fr_api::Edition::SelfHosted);
    let client = connect_ready(&db.url()).await;
    set_forward_url(&client, APP, "https://forward.example.com/paddle").await;
    let id = format!("paddle_{APP}_evt_1");
    // The first delivery was stored and forwarded (502), then failed before `processed_at`.
    client
        .execute(
            "insert into store_notifications (id, project_id, app_id, store, body, error, \
             forward_status, created_at) values ($1, $2, $3, 'paddle', '{}', 'boom', 502, $4)",
            &[&id, &PROJECT, &APP, &t0()],
        )
        .await
        .unwrap();

    let created = event(
        "evt_1",
        "subscription.created",
        json!({"id": "sub_1", "custom_data": {"app_user_id": "user_1"}}),
    );
    let (status, body) = notify(&router, APP, &created, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"status": "processed"}));
    assert!(forward.requests().is_empty(), "a retry is not forwarded");
    // The first forward's answer stays recorded.
    assert_eq!(forward_status(&client, &id).await, Some(502));
}

/// On Cloud the outbound guard refuses a private address: recorded as 0, with no request.
#[tokio::test]
async fn a_refused_forward_url_records_no_answer_without_a_request() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    fake.put_subscription("sub_1", subscription("active"));
    fake.put_transaction("txn_1", paid_transaction());
    let forward = FakeForward::answering(200);
    let router = forwarding_router(&db.url(), &fake, &forward, fr_api::Edition::Cloud);
    let client = connect_ready(&db.url()).await;
    set_forward_url(&client, APP, "https://10.0.0.7/paddle").await;

    let created = event(
        "evt_1",
        "subscription.created",
        json!({"id": "sub_1", "custom_data": {"app_user_id": "user_1"}}),
    );
    let (status, body) = notify(&router, APP, &created, SECRET, t0().timestamp()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(forward.requests().is_empty());
    assert_eq!(
        forward_status(&client, &format!("paddle_{APP}_evt_1")).await,
        Some(0)
    );
}

/// A rejected (unsigned) body is never forwarded.
#[tokio::test]
async fn a_rejected_event_is_not_forwarded() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    let forward = FakeForward::answering(200);
    let router = forwarding_router(&db.url(), &fake, &forward, fr_api::Edition::SelfHosted);
    let client = connect_ready(&db.url()).await;
    set_forward_url(&client, APP, "https://forward.example.com/paddle").await;
    let created = event("evt_1", "subscription.created", json!({"id": "sub_1"}));
    let (status, body) = notify(&router, APP, &created, "pdl_ntfset_wrong", t0().timestamp()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(forward.requests().is_empty());
}
