//! `POST /v1/receipts` with a Galaxy Store app's key against a real database, with a fake Samsung
//! receipt and Developer API behind the injected gateway.
//!
//! Mirrors `apps/server/test/galaxy.test.ts` ("POST /v1/receipts from the Galaxy SDK"):
//! - a subscription is read from the receipt and subscription APIs and keyed by its first purchase
//!   id; posting it again records nothing;
//! - test mode is sandbox, a free trial is a trial;
//! - a consumable is `should_consume`, a lifetime unlock never expires, an item refunded before it
//!   was posted is recorded and refunded;
//! - an unknown purchase and another package's purchase are 400 `7103`; Samsung down is 503 `7101`;
//!   a refused service account is 500 `7101` and marks the credentials failing; no service account
//!   is 500 `7101`; items need no service account.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use fr_api::{AppState, GalaxyFuture, GalaxyGateway};
use fr_db::{Client, Executor};
use fr_stores::galaxy::api::{GalaxyRequest, GalaxyResponse};
use fr_test_support::{TestDb as Database, connect_ready};
use http::{Method, Request, StatusCode, header};
use rsa::RsaPrivateKey;
use rsa::pkcs8::EncodePrivateKey;
use serde_json::{Value, json};
use tower::ServiceExt;

const PROJECT: &str = "proj_galaxy_rcpt";
const KEY: &str = "galx_rcpt_key";
const PACKAGE: &str = "com.example.galaxy";
/// 2026-09-01T12:00:00Z.
const T0: i64 = 1_788_264_000_000;

const SEED: &str = include_str!("sqlite/galaxy_receipts_seed.sql");

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(T0).expect("a valid timestamp")
}

// ---- The fake Samsung APIs ---------------------------------------------------------------------

#[derive(Default)]
struct FakeSamsung {
    receipts: Mutex<HashMap<String, Value>>,
    subscriptions: Mutex<HashMap<String, Value>>,
    urls: Mutex<Vec<String>>,
    /// Every call answers this status (Samsung down).
    outage: Mutex<Option<u16>>,
    /// The access-token call answers 401 (a service account Samsung refuses).
    refuse_token: Mutex<bool>,
}

impl FakeSamsung {
    fn receipt(&self, purchase_id: &str, value: Value) {
        self.receipts
            .lock()
            .unwrap()
            .insert(purchase_id.to_owned(), value);
    }

    fn subscription(&self, purchase_id: &str, value: Value) {
        self.subscriptions
            .lock()
            .unwrap()
            .insert(purchase_id.to_owned(), value);
    }

    fn urls(&self) -> Vec<String> {
        self.urls.lock().unwrap().clone()
    }
}

impl GalaxyGateway for FakeSamsung {
    fn send<'a>(&'a self, request: GalaxyRequest) -> GalaxyFuture<'a> {
        Box::pin(async move {
            let url = request.url.clone();
            self.urls.lock().unwrap().push(url.clone());
            let answer = |status: u16, body: Value| GalaxyResponse {
                status,
                body: body.to_string(),
            };
            if let Some(status) = *self.outage.lock().unwrap() {
                return Ok(answer(status, json!({"message": "unavailable"})));
            }
            if url.contains("/auth/accessToken") {
                if *self.refuse_token.lock().unwrap() {
                    return Ok(answer(
                        401,
                        json!({"code": "AUTH", "message": "invalid service account"}),
                    ));
                }
                return Ok(answer(
                    200,
                    json!({"ok": true, "createdItem": {"accessToken": "galaxy-token"}}),
                ));
            }
            if let Some((_, id)) = url.split_once("/purchases/subscriptions/") {
                return Ok(match self.subscriptions.lock().unwrap().get(id) {
                    Some(subscription) => answer(200, subscription.clone()),
                    None => answer(404, json!({"message": "not found"})),
                });
            }
            if let Some((_, id)) = url.split_once("purchaseID=") {
                return Ok(match self.receipts.lock().unwrap().get(id) {
                    Some(receipt) => answer(200, receipt.clone()),
                    None => answer(
                        200,
                        json!({"status": "fail", "errorCode": 9135, "errorMessage": "not exist order"}),
                    ),
                });
            }
            Ok(answer(404, json!({"message": "unknown endpoint"})))
        })
    }
}

// ---- Samsung objects ---------------------------------------------------------------------------

fn receipt(purchase_id: &str, item: &str, item_type: &str, mode: &str, status: &str) -> Value {
    json!({
        "purchaseId": purchase_id, "orderId": format!("order-{purchase_id}"),
        "packageName": PACKAGE, "itemId": item, "itemType": item_type,
        "purchaseDate": "2026-09-01 12:00:00", "paymentAmount": "4.99", "currencyCode": "USD",
        "countryCode": "USA", "status": status, "mode": mode,
    })
}

fn subscription(first: &str, plan: &str, end: &str, real_mode: &str) -> Value {
    json!({
        "subscriptionPurchaseDate": "2026-09-01 12:00:00", "subscriptionEndDate": end,
        "subscriptionStatus": "ACTIVE", "subscriptionFirstPurchaseID": first,
        "latestOrderId": format!("order-{first}"), "latestRenewalDate": "2026-09-01 12:00:00",
        "currentPaymentPlan": plan, "realMode": real_mode, "countryCode": "USA",
        "price": {"localCurrencyCode": "USD", "localPrice": 4.99},
    })
}

// ---- The harness -------------------------------------------------------------------------------

struct Harness {
    db: Database,
    fake: Arc<FakeSamsung>,
}

impl Harness {
    async fn start() -> Self {
        let harness = Self {
            db: Database::start(SEED).await,
            fake: Arc::new(FakeSamsung::default()),
        };
        harness.with_service_account("sa-1").await;
        harness
    }

    fn router(&self) -> Router {
        fr_api::router_with_state(
            AppState::with_clock(self.db.url(), now()).with_galaxy_gateway(self.fake.clone()),
        )
    }

    async fn client(&self) -> Client {
        connect_ready(&self.db.url()).await
    }

    async fn set_credentials(&self, credentials: Value) {
        self.client()
            .await
            .execute(
                "update apps set credentials = $1 where id = 'app_galaxy'",
                &[&credentials],
            )
            .await
            .expect("credentials");
    }

    async fn with_service_account(&self, id: &str) {
        let key = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).expect("an RSA key");
        let pem = key
            .to_pkcs8_pem(rsa::pkcs8::LineEnding::LF)
            .expect("a private key PEM")
            .to_string();
        self.set_credentials(json!({
            "galaxy_service_account_id": id, "galaxy_service_account_private_key": pem,
        }))
        .await;
    }

    /// The Galaxy SDK's post: `X-Platform: android`, the `galx_` key, Samsung's purchase id.
    async fn post(&self, purchase_id: &str, product: &str, user: &str) -> (StatusCode, Value) {
        let body = json!({
            "fetch_token": purchase_id, "product_ids": [product],
            "platform_product_ids": [{"product_id": product}], "app_user_id": user,
            "is_restore": false, "observer_mode": false, "price": 4.99, "currency": "USD",
        });
        let response = self
            .router()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/receipts")
                    .header("authorization", format!("Bearer {KEY}"))
                    .header("x-platform", "android")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).expect("JSON body"))
    }

    async fn code(&self, purchase_id: &str, product: &str) -> (StatusCode, Value) {
        let (status, body) = self.post(purchase_id, product, "galaxy_user").await;
        (status, body["code"].clone())
    }

    /// Every event, oldest first: (type, payload).
    async fn events(&self) -> Vec<Value> {
        self.client()
            .await
            .query(
                "select payload -> 'event' as event from events where project_id = $1 \
                 order by created_at, id",
                &[&PROJECT],
            )
            .await
            .expect("events")
            .iter()
            .map(|row| row.get::<_, Value>("event"))
            .collect()
    }

    async fn credentials_status(&self) -> Option<String> {
        self.client()
            .await
            .query_one(
                "select credentials_status from apps where id = 'app_galaxy'",
                &[],
            )
            .await
            .expect("the app")
            .get(0)
    }
}

fn of_type<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| event["type"] == json!(kind))
        .collect()
}

// ---- Tests -------------------------------------------------------------------------------------

#[tokio::test]
async fn a_subscription_is_read_from_both_apis_and_keyed_by_its_first_purchase_id() {
    let h = Harness::start().await;
    h.fake.receipt(
        "gp-first",
        receipt(
            "gp-first",
            "premium_monthly",
            "Subscription",
            "PRODUCTION",
            "success",
        ),
    );
    h.fake.subscription(
        "gp-first",
        subscription("gp-first", "R", "2026-10-01 12:00:00", "Y"),
    );
    let (status, body) = h.post("gp-first", "premium_monthly", "galaxy_user").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chain = &body["subscriber"]["subscriptions"]["premium_monthly"];
    assert_eq!(chain["store"], json!("galaxy"), "{body}");
    assert_eq!(chain["is_sandbox"], json!(false));
    assert_eq!(chain["period_type"], json!("normal"));
    assert_eq!(chain["store_transaction_id"], json!("order-gp-first"));
    assert_eq!(chain["expires_date"], json!("2026-10-01T12:00:00Z"));
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["expires_date"],
        json!("2026-10-01T12:00:00Z")
    );
    let events = h.events().await;
    let initial = of_type(&events, "INITIAL_PURCHASE");
    assert_eq!(initial.len(), 1);
    let event = initial[0];
    assert_eq!(event["store"], json!("GALAXY"));
    assert_eq!(event["price"], json!(4.99));
    assert_eq!(event["currency"], json!("USD"));
    assert_eq!(event["country_code"], json!("US"));
    assert_eq!(event["environment"], json!("PRODUCTION"));
    assert_eq!(event["transaction_id"], json!("order-gp-first"));
    assert_eq!(event["original_transaction_id"], json!("gp-first"));
    let urls = h.fake.urls();
    assert!(
        urls.contains(&"https://iap.samsungapps.com/iap/v6/receipt?purchaseID=gp-first".to_owned()),
        "{urls:?}"
    );
    assert!(urls.iter().any(|url| url.ends_with(&format!(
        "/iap/seller/v6/applications/{PACKAGE}/purchases/subscriptions/gp-first"
    ))));

    // Posting it again records nothing.
    assert_eq!(
        h.post("gp-first", "premium_monthly", "galaxy_user").await.0,
        StatusCode::OK
    );
    assert_eq!(of_type(&h.events().await, "INITIAL_PURCHASE").len(), 1);
}

#[tokio::test]
async fn test_mode_is_sandbox_and_a_free_trial_is_a_trial() {
    let h = Harness::start().await;
    h.fake.receipt(
        "gp-trial",
        receipt(
            "gp-trial",
            "premium_monthly",
            "Subscription",
            "TEST",
            "success",
        ),
    );
    h.fake.subscription(
        "gp-trial",
        subscription("gp-trial", "F", "2026-09-08 12:00:00", "N"),
    );
    let (status, body) = h.post("gp-trial", "premium_monthly", "galaxy_user").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chain = &body["subscriber"]["subscriptions"]["premium_monthly"];
    assert_eq!(chain["is_sandbox"], json!(true), "{body}");
    assert_eq!(chain["period_type"], json!("trial"));
    assert_eq!(chain["expires_date"], json!("2026-09-08T12:00:00Z"));
    let events = h.events().await;
    let initial = of_type(&events, "INITIAL_PURCHASE");
    assert_eq!(initial[0]["period_type"], json!("TRIAL"));
    assert_eq!(initial[0]["environment"], json!("SANDBOX"));
}

#[tokio::test]
async fn items_are_consumed_unlocked_for_life_or_recorded_refunded() {
    let h = Harness::start().await;
    h.fake.receipt(
        "gp-coins",
        receipt("gp-coins", "coins_100", "Item", "PRODUCTION", "success"),
    );
    let (status, body) = h.post("gp-coins", "coins_100", "galaxy_user").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["purchased_products"],
        json!({"coins_100": {"should_consume": true}})
    );

    h.fake.receipt(
        "gp-life",
        receipt("gp-life", "lifetime", "Item", "PRODUCTION", "success"),
    );
    let (_, body) = h.post("gp-life", "lifetime", "galaxy_user").await;
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["expires_date"],
        Value::Null,
        "{body}"
    );

    let mut refunded = receipt("gp-gone", "lifetime", "Item", "PRODUCTION", "cancel");
    refunded["cancelDate"] = json!("2026-09-01 12:00:00");
    h.fake.receipt("gp-gone", refunded);
    assert_eq!(
        h.post("gp-gone", "lifetime", "other_user").await.0,
        StatusCode::OK
    );
    // Events written in one clock tick have no order; compare them sorted.
    let mut types: Vec<String> = h
        .events()
        .await
        .iter()
        .map(|event| event["type"].as_str().unwrap_or_default().to_owned())
        .collect();
    types.sort();
    assert_eq!(
        types,
        vec![
            "CANCELLATION",
            "NON_RENEWING_PURCHASE",
            "NON_RENEWING_PURCHASE",
            "NON_RENEWING_PURCHASE",
        ]
    );
}

#[tokio::test]
async fn unknown_or_foreign_purchases_are_400_service_account_problems_500_outages_503() {
    let h = Harness::start().await;
    let bad = (StatusCode::BAD_REQUEST, json!(7103));
    assert_eq!(
        h.code("0123456789abcdef0123456789abcdef", "premium_monthly")
            .await,
        bad
    );
    let mut foreign = receipt(
        "gp-sub",
        "premium_monthly",
        "Subscription",
        "PRODUCTION",
        "success",
    );
    foreign["packageName"] = json!("com.other.app");
    h.fake.receipt("gp-sub", foreign);
    h.fake.subscription(
        "gp-sub",
        subscription("gp-sub", "R", "2026-10-01 12:00:00", "Y"),
    );
    assert_eq!(h.code("gp-sub", "premium_monthly").await, bad);
    h.fake.receipt(
        "gp-sub",
        receipt(
            "gp-sub",
            "premium_monthly",
            "Subscription",
            "PRODUCTION",
            "success",
        ),
    );

    *h.fake.outage.lock().unwrap() = Some(503);
    assert_eq!(
        h.code("gp-sub", "premium_monthly").await,
        (StatusCode::SERVICE_UNAVAILABLE, json!(7101))
    );
    *h.fake.outage.lock().unwrap() = None;

    *h.fake.refuse_token.lock().unwrap() = true;
    let (status, body) = h.post("gp-sub", "premium_monthly", "galaxy_user").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], json!(7101));
    assert!(
        body["message"]
            .as_str()
            .unwrap_or_default()
            .starts_with("Galaxy credentials problem")
    );
    assert_eq!(h.credentials_status().await.as_deref(), Some("failing"));
    *h.fake.refuse_token.lock().unwrap() = false;

    h.set_credentials(json!({})).await;
    assert_eq!(
        h.code("gp-sub", "premium_monthly").await,
        (StatusCode::INTERNAL_SERVER_ERROR, json!(7101))
    );
    // Items need no service account.
    h.fake.receipt(
        "gp-coins",
        receipt("gp-coins", "coins_100", "Item", "PRODUCTION", "success"),
    );
    assert_eq!(
        h.post("gp-coins", "coins_100", "galaxy_user").await.0,
        StatusCode::OK
    );
    assert!(of_type(&h.events().await, "INITIAL_PURCHASE").is_empty());
}
