//! `POST /v1/receipts` with a Paddle app's key against a real database, with a fake Paddle API
//! behind the injected gateway.
//!
//! Mirrors `apps/server/test/paddle.test.ts` "POST /v1/receipts with X-Platform: paddle" and
//! "Paddle receipts keep what notifications recorded" (`stores/paddle/index.ts`
//! `purchasesForToken`, `paddleReceiptError`, `toRCError`; `stores/rows.ts` `mergeStoredState`;
//! `services/credential-health.ts` `withCredentialHealth`).
//!
//! What it proves:
//! - a `sub_…` token reads the subscription and its newest transactions from the sandbox API with
//!   the app's key, records it under the price id (customer info, entitlement, INITIAL_PURCHASE with
//!   Paddle's tax inside the price), and posting it again records nothing;
//! - a `txn_…` token of a subscription reads its subscription; a trial is price 0;
//! - a `txn_…` token without a subscription records its one-time purchases (`should_consume` for a
//!   consumable, a lifetime unlock without an end);
//! - what will never work is 400 `7103` (unknown subscription, a token that is not a Paddle id, a
//!   canceled checkout, an empty token), what may work later is 503 `7101` (a checkout not paid
//!   yet, Paddle rate-limiting, no Paddle transport), a refused key is 500 `7101` and marks the app's
//!   credentials failing, and an app without a key is 500 `7101`;
//! - a live key reads the live API and records production purchases;
//! - a re-post after a refund webhook keeps the refund (no REFUND_REVERSED).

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

/// 2026-09-01T12:00:00Z.
const T0: i64 = 1_788_264_000_000;
const DAY: i64 = 86_400_000;
const PROJECT: &str = "proj_paddle_rcpt";
const KEY: &str = "paddle_rcpt_key";
const API_KEY: &str = "pdl_sdbx_apikey_01testonlyfullrevenuefake_00testonlysecret0000000000_abc";
const REVOKED_KEY: &str =
    "pdl_sdbx_apikey_01testonlyfullrevenuerevk_00testonlysecret0000000000_xyz";
const SECRET: &str = "pdl_ntfset_testonlysecret000000000000";

const SEED: &str = include_str!("sqlite/paddle_receipts_seed.sql");

fn at(days: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(T0 + days * DAY).expect("a valid timestamp")
}

fn stamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

// ---- The fake Paddle API -----------------------------------------------------------------------

/// Answers `GET /subscriptions/{id}`, `GET /transactions/{id}` and
/// `GET /transactions?subscription_id=…` from fixtures, refuses the revoked key with 403
/// `invalid_token`, and answers every call with `outage` while it is set.
#[derive(Default)]
struct FakePaddle {
    subscriptions: Mutex<HashMap<String, Value>>,
    transactions: Mutex<HashMap<String, Value>>,
    /// (URL, bearer key) of every call.
    calls: Mutex<Vec<(String, String)>>,
    outage: Mutex<Option<u16>>,
}

impl FakePaddle {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn put_subscription(&self, subscription: Value) {
        let id = subscription["id"].as_str().expect("an id").to_owned();
        self.subscriptions.lock().unwrap().insert(id, subscription);
    }

    fn put_transaction(&self, transaction: Value) {
        let id = transaction["id"].as_str().expect("an id").to_owned();
        self.transactions.lock().unwrap().insert(id, transaction);
    }

    fn calls(&self) -> Vec<(String, String)> {
        self.calls.lock().unwrap().clone()
    }

    fn set_outage(&self, status: Option<u16>) {
        *self.outage.lock().unwrap() = status;
    }
}

impl PaddleGateway for FakePaddle {
    fn send<'a>(&'a self, request: PaddleRequest) -> PaddleFuture<'a> {
        Box::pin(async move {
            self.calls
                .lock()
                .unwrap()
                .push((request.url.clone(), request.api_key.clone()));
            if let Some(status) = *self.outage.lock().unwrap() {
                return Ok(PaddleResponse::json(
                    status,
                    json!({"error": {"code": "too_many_requests", "detail": "Slow down"}})
                        .to_string(),
                ));
            }
            if request.api_key == REVOKED_KEY {
                return Ok(PaddleResponse::json(
                    403,
                    json!({"error": {"code": "invalid_token", "detail": "Invalid or revoked API key"}})
                        .to_string(),
                ));
            }
            let path = request.path().to_owned();
            let path = path.split('?').next().unwrap_or_default();
            let not_found = || {
                PaddleResponse::json(
                    404,
                    json!({"error": {"code": "entity_not_found", "detail": "Entity not found"}})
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
                        transaction["subscription_id"].as_str() == Some(subscription_id)
                    })
                    .cloned()
                    .collect();
                return Ok(PaddleResponse::json(
                    200,
                    json!({"data": data, "meta": {"pagination": {"has_more": false, "next": null}}})
                        .to_string(),
                ));
            }
            Ok(not_found())
        })
    }
}

// ---- Fixtures ----------------------------------------------------------------------------------

fn item(price: &str, product: &str, amount: &str) -> Value {
    json!({"id": price, "product_id": product,
           "unit_price": {"amount": amount, "currency_code": "USD"}})
}

/// A monthly subscription bought at T0 and its paid first transaction ($9.99 with $1.00 of tax).
fn monthly(subscription_id: &str, transaction_id: &str) -> (Value, Value) {
    let period = json!({"starts_at": stamp(at(0)), "ends_at": stamp(at(30))});
    let subscription = json!({
        "id": subscription_id, "status": "active", "customer_id": "ctm_01buyer",
        "currency_code": "USD", "created_at": stamp(at(0)), "started_at": stamp(at(0)),
        "current_billing_period": period,
        "items": [{"status": "active", "quantity": 1, "recurring": true,
                   "price": item("pri_monthly", "pro_01scannerpro", "999")}],
        "custom_data": {"app_user_id": "web_user_1"}
    });
    let transaction = json!({
        "id": transaction_id, "status": "completed", "currency_code": "USD", "origin": "web",
        "subscription_id": subscription_id, "billed_at": stamp(at(0)),
        "billing_period": period,
        "items": [{"price": item("pri_monthly", "pro_01scannerpro", "999"), "quantity": 1}],
        "details": {"totals": {"total": "999", "tax": "100", "currency_code": "USD"}},
        "address": {"country_code": "US"}
    });
    (subscription, transaction)
}

fn one_time(transaction_id: &str, price: &str, product: &str, amount: &str) -> Value {
    json!({
        "id": transaction_id, "status": "completed", "currency_code": "USD", "origin": "web",
        "billed_at": stamp(at(0)),
        "items": [{"price": item(price, product, amount), "quantity": 1}],
        "details": {"totals": {"total": amount, "currency_code": "USD"}},
        "address": {"country_code": "US"}
    })
}

// ---- The harness -------------------------------------------------------------------------------

fn router(url: &str, now: DateTime<Utc>, fake: &Arc<FakePaddle>) -> Router {
    fr_api::router_with_state(AppState::with_clock(url, now).with_paddle_gateway(fake.clone()))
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
    let response = router
        .clone()
        .oneshot(
            request
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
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

async fn receipt(router: &Router, key: &str, body: Value) -> (StatusCode, Value) {
    post(
        router,
        "/v1/receipts",
        &[("authorization", &format!("Bearer {key}"))],
        &body.to_string(),
    )
    .await
}

/// `[status, code]` of an error answer.
async fn code(router: &Router, key: &str, token: &str) -> (StatusCode, Value) {
    let (status, body) = receipt(
        router,
        key,
        json!({"app_user_id": "u", "fetch_token": token}),
    )
    .await;
    (status, body["code"].clone())
}

async fn events(client: &Client, event_type: &str) -> Vec<Value> {
    client
        .query(
            "select payload -> 'event' as event from events where project_id = $1 and type = $2 \
             order by created_at, id",
            &[&PROJECT, &event_type],
        )
        .await
        .expect("events")
        .iter()
        .map(|row| row.get::<_, Value>("event"))
        .collect()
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
async fn a_subscription_token_reads_the_sandbox_api_and_records_it_under_the_price_id() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    let (subscription, transaction) = monthly("sub_01monthly", "txn_01monthly");
    fake.put_subscription(subscription);
    fake.put_transaction(transaction);
    let router = router(&db.url(), at(0), &fake);
    let client = connect_ready(&db.url()).await;

    let (status, body) = receipt(
        &router,
        KEY,
        json!({"app_user_id": "web_user_1", "fetch_token": "sub_01monthly"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chain = &body["subscriber"]["subscriptions"]["pri_monthly"];
    assert_eq!(chain["store"], json!("paddle"), "{body}");
    assert_eq!(chain["period_type"], json!("normal"));
    assert_eq!(chain["is_sandbox"], json!(true));
    assert_eq!(chain["store_transaction_id"], json!("txn_01monthly"));
    assert_eq!(chain["purchase_date"], json!("2026-09-01T12:00:00Z"));
    assert_eq!(chain["expires_date"], json!("2026-10-01T12:00:00Z"));
    let pro = &body["subscriber"]["entitlements"]["pro"];
    assert_eq!(pro["product_identifier"], json!("pri_monthly"));
    assert_eq!(pro["expires_date"], json!("2026-10-01T12:00:00Z"));
    assert_eq!(
        body["purchased_products"],
        json!({"pri_monthly": {"should_consume": false}})
    );

    let initial = events(&client, "INITIAL_PURCHASE").await;
    assert_eq!(initial.len(), 1);
    let event = &initial[0];
    assert_eq!(event["store"], json!("PADDLE"));
    assert_eq!(event["product_id"], json!("pri_monthly"));
    assert_eq!(event["price"], json!(9.99));
    assert_eq!(event["currency"], json!("USD"));
    assert_eq!(event["environment"], json!("SANDBOX"));
    assert_eq!(event["transaction_id"], json!("txn_01monthly"));
    assert_eq!(event["original_transaction_id"], json!("sub_01monthly"));
    assert_eq!(event["country_code"], json!("US"));
    assert_eq!(event["app_user_id"], json!("web_user_1"));
    assert_eq!(event["entitlement_ids"], json!(["pro"]));
    // Paddle reported $1.00 of tax inside the $9.99: shares of the gross, the 5% fee taken from
    // what is left.
    assert_eq!(event["tax_percentage"], json!(0.1001));
    assert_eq!(event["commission_percentage"], json!(0.045));
    assert_eq!(event["takehome_percentage"], json!(0.8549));

    // Every read went to the sandbox API with the app's key.
    let calls = fake.calls();
    assert!(!calls.is_empty());
    for (url, key) in &calls {
        assert!(url.starts_with("https://sandbox-api.paddle.com/"), "{url}");
        assert_eq!(key, API_KEY);
    }

    // Posting it again changes nothing.
    let (status, body) = receipt(
        &router,
        KEY,
        json!({"app_user_id": "web_user_1", "fetch_token": "sub_01monthly"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(event_types(&client).await, vec!["INITIAL_PURCHASE"]);
}

#[tokio::test]
async fn a_transaction_token_of_a_trial_reads_its_subscription() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    let trial_period = json!({"starts_at": stamp(at(0)), "ends_at": stamp(at(7))});
    fake.put_subscription(json!({
        "id": "sub_01trial", "status": "trialing", "customer_id": "ctm_01trial",
        "currency_code": "USD", "created_at": stamp(at(0)), "started_at": stamp(at(0)),
        "current_billing_period": trial_period,
        "items": [{"status": "trialing", "quantity": 1, "recurring": true,
                   "price": item("pri_trial", "pro_01scannerpro", "999"),
                   "trial_dates": trial_period}]
    }));
    fake.put_transaction(json!({
        "id": "txn_01trial", "status": "completed", "currency_code": "USD", "origin": "web",
        "subscription_id": "sub_01trial", "billed_at": stamp(at(0)),
        "billing_period": trial_period,
        "items": [{"price": item("pri_trial", "pro_01scannerpro", "999"), "quantity": 1}],
        "details": {"totals": {"total": "0", "currency_code": "USD"}},
        "address": {"country_code": "US"}
    }));
    let router = router(&db.url(), at(0), &fake);
    let client = connect_ready(&db.url()).await;

    let (status, body) = receipt(
        &router,
        KEY,
        json!({"app_user_id": "trial_user", "fetch_token": "txn_01trial"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chain = &body["subscriber"]["subscriptions"]["pri_trial"];
    assert_eq!(chain["period_type"], json!("trial"), "{body}");
    assert_eq!(chain["expires_date"], json!("2026-09-08T12:00:00Z"));
    let initial = events(&client, "INITIAL_PURCHASE").await;
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0]["period_type"], json!("TRIAL"));
    assert_eq!(initial[0]["price"], json!(0));
    assert_eq!(initial[0]["original_transaction_id"], json!("sub_01trial"));
}

#[tokio::test]
async fn one_time_transactions_record_a_consumable_and_a_lifetime_unlock() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    fake.put_transaction(one_time("txn_01coins", "pri_coins", "pro_01coins", "199"));
    fake.put_transaction(one_time(
        "txn_01life",
        "pri_lifetime",
        "pro_01lifetime",
        "4999",
    ));
    let router = router(&db.url(), at(0), &fake);
    let client = connect_ready(&db.url()).await;

    let (status, body) = receipt(
        &router,
        KEY,
        json!({"app_user_id": "buyer", "fetch_token": "txn_01coins"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["purchased_products"],
        json!({"pri_coins": {"should_consume": true}})
    );
    let (status, body) = receipt(
        &router,
        KEY,
        json!({"app_user_id": "buyer", "fetch_token": "txn_01life"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let pro = &body["subscriber"]["entitlements"]["pro"];
    assert_eq!(pro["product_identifier"], json!("pri_lifetime"), "{body}");
    assert_eq!(pro["expires_date"], Value::Null);
    let purchases: Vec<(Value, Value, Value)> = events(&client, "NON_RENEWING_PURCHASE")
        .await
        .into_iter()
        .map(|event| {
            (
                event["product_id"].clone(),
                event["price"].clone(),
                event["transaction_id"].clone(),
            )
        })
        .collect();
    assert_eq!(
        purchases,
        vec![
            (json!("pri_coins"), json!(1.99), json!("txn_01coins")),
            (json!("pri_lifetime"), json!(49.99), json!("txn_01life")),
        ]
    );
}

#[tokio::test]
async fn what_never_works_is_400_and_what_may_work_later_is_5xx() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    let router = router(&db.url(), at(0), &fake);
    let client = connect_ready(&db.url()).await;
    let bad_request = (StatusCode::BAD_REQUEST, json!(7103));
    let retry = (StatusCode::SERVICE_UNAVAILABLE, json!(7101));
    let broken_key = (StatusCode::INTERNAL_SERVER_ERROR, json!(7101));

    // Paddle does not know the subscription; the token is not a Paddle id.
    assert_eq!(
        code(&router, KEY, "sub_01nosuchsubscription000000000").await,
        bad_request
    );
    let (status, body) = receipt(
        &router,
        KEY,
        json!({"app_user_id": "u", "fetch_token": "cs_test_123"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"code": 7103, "message": "Paddle: fetch_token must be a Paddle subscription id (sub_…) or transaction id (txn_…)."})
    );
    // A token of spaces is posted (truthy) but empty once trimmed.
    let (status, body) = receipt(
        &router,
        KEY,
        json!({"app_user_id": "u", "fetch_token": "   "}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"code": 7103, "message": "fetch_token (a Paddle subscription or transaction id) is required."})
    );

    // A checkout that is not finished yet: the backend posts it again later.
    let mut draft = one_time("txn_01draft", "pri_coins", "pro_01coins", "199");
    draft["status"] = json!("ready");
    fake.put_transaction(draft.clone());
    let (status, body) = receipt(
        &router,
        KEY,
        json!({"app_user_id": "u", "fetch_token": "txn_01draft"}),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body,
        json!({"code": 7101, "message": "The Paddle transaction is not paid yet (checkout not completed). Post it again once Paddle reports the payment."})
    );
    draft["status"] = json!("billed");
    fake.put_transaction(draft.clone());
    assert_eq!(code(&router, KEY, "txn_01draft").await, retry);
    draft["status"] = json!("canceled");
    fake.put_transaction(draft);
    let (status, body) = receipt(
        &router,
        KEY,
        json!({"app_user_id": "u", "fetch_token": "txn_01draft"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"code": 7103, "message": "Paddle: The Paddle transaction was canceled without a payment."})
    );

    // A subscription whose first transaction is not paid yet.
    let (subscription, mut transaction) = monthly("sub_01unpaid", "txn_01unpaid");
    transaction["status"] = json!("ready");
    fake.put_subscription(subscription);
    fake.put_transaction(transaction);
    let (status, body) = receipt(
        &router,
        KEY,
        json!({"app_user_id": "u", "fetch_token": "sub_01unpaid"}),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body["message"],
        json!(
            "The subscription's first transaction is not paid yet. Post it again once Paddle reports the payment."
        )
    );

    // Paddle rate-limiting: never a 4xx.
    fake.set_outage(Some(429));
    let (status, body) = receipt(
        &router,
        KEY,
        json!({"app_user_id": "u", "fetch_token": "sub_01any0000000000000000000000"}),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body,
        json!({"code": 7101, "message": "Paddle is temporarily unavailable: Slow down. Try again later."})
    );
    fake.set_outage(None);

    // A revoked key: Paddle answers 403 invalid_token, and the app's credentials are marked failing.
    let (status, body) = receipt(
        &router,
        "paddle_rcpt_revoked_key",
        json!({"app_user_id": "u", "fetch_token": "sub_01any0000000000000000000000"}),
    )
    .await;
    assert_eq!((status, body["code"].clone()), broken_key, "{body}");
    assert_eq!(
        body["message"],
        json!("Paddle credentials problem: Invalid or revoked API key")
    );
    let app = client
        .query_one(
            "select credentials_status, credentials_error, credentials_checked_at from apps \
             where id = 'app_paddle_rcpt_revoked'",
            &[],
        )
        .await
        .expect("the revoked app");
    assert_eq!(
        app.get::<_, Option<String>>("credentials_status")
            .as_deref(),
        Some("failing")
    );
    assert_eq!(
        app.get::<_, Option<String>>("credentials_error").as_deref(),
        Some("Paddle credentials problem: Invalid or revoked API key")
    );
    assert_eq!(
        app.get::<_, Option<DateTime<Utc>>>("credentials_checked_at"),
        Some(at(0))
    );

    // No key at all: the client's own 500, which is the developer's setup, not a refused key.
    let (status, body) = receipt(
        &router,
        "paddle_rcpt_nokey_key",
        json!({"app_user_id": "u", "fetch_token": "sub_01any0000000000000000000000"}),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        body,
        json!({"code": 7101, "message": "This Paddle app has no API key yet. Add it in the app's settings."})
    );
    let app = client
        .query_one(
            "select credentials_status from apps where id = 'app_paddle_rcpt_nokey'",
            &[],
        )
        .await
        .expect("the app without a key");
    assert_eq!(app.get::<_, Option<String>>("credentials_status"), None);

    // A deployment without a Paddle transport answers 503, never a 4xx.
    let bare = fr_api::router_with_state(AppState::with_clock(db.url(), at(0)));
    assert_eq!(code(&bare, KEY, "sub_01monthly").await, retry);

    // Nothing was recorded by any of these.
    assert!(event_types(&client).await.is_empty());
}

#[tokio::test]
async fn a_live_key_reads_the_live_api() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    let (subscription, transaction) = monthly("sub_01live", "txn_01live");
    fake.put_subscription(subscription);
    fake.put_transaction(transaction);
    let router = router(&db.url(), at(0), &fake);
    let client = connect_ready(&db.url()).await;

    let (status, body) = receipt(
        &router,
        "paddle_rcpt_live_key",
        json!({"app_user_id": "web_user_1", "fetch_token": "sub_01live"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["subscriber"]["subscriptions"]["pri_monthly"]["is_sandbox"],
        json!(false),
        "{body}"
    );
    assert!(
        fake.calls()
            .iter()
            .any(|(url, _)| url.starts_with("https://api.paddle.com/subscriptions/")),
        "{:?}",
        fake.calls()
    );
    assert_eq!(
        events(&client, "INITIAL_PURCHASE").await[0]["environment"],
        json!("PRODUCTION")
    );
}

#[tokio::test]
async fn a_re_post_after_a_refund_keeps_the_refund() {
    let db = Database::start(SEED).await;
    let fake = FakePaddle::new();
    let (subscription, transaction) = monthly("sub_01refund", "txn_01refund");
    fake.put_subscription(subscription);
    fake.put_transaction(transaction);
    let client = connect_ready(&db.url()).await;

    let (status, body) = receipt(
        &router(&db.url(), at(0), &fake),
        KEY,
        json!({"app_user_id": "web_user_1", "fetch_token": "sub_01refund"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Two days later Paddle approves a full refund of the paid period.
    let later = router(&db.url(), at(2), &fake);
    let refund = json!({
        "event_id": "evt_01refund",
        "event_type": "adjustment.updated",
        "occurred_at": stamp(at(2)),
        "notification_id": "ntf_01refund",
        "data": {
            "id": "adj_01refund", "action": "refund", "type": "full", "status": "approved",
            "transaction_id": "txn_01refund", "subscription_id": "sub_01refund",
            "customer_id": "ctm_01buyer", "currency_code": "USD",
            "created_at": stamp(at(2)), "updated_at": stamp(at(2))
        }
    });
    let raw = refund.to_string();
    let signature = sign_paddle_payload(SECRET, &raw, at(2).timestamp());
    let (status, body) = post(
        &later,
        "/v1/notifications/paddle/app_paddle_rcpt",
        &[("paddle-signature", &signature)],
        &raw,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The backend posts the subscription again: Paddle still reports the period as paid, the
    // stored refund wins.
    let (status, body) = receipt(
        &later,
        KEY,
        json!({"app_user_id": "web_user_1", "fetch_token": "sub_01refund"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        event_types(&client).await,
        vec!["INITIAL_PURCHASE", "CANCELLATION"]
    );
    let row =
        fr_db::purchases::subscription_by_store_key(&client, PROJECT, "paddle", "sub_01refund")
            .await
            .expect("the chain")
            .expect("a stored chain");
    assert_eq!(row.refunded_at, Some(at(2)));
}
