//! Amazon and Galaxy store paths against a real database, with fake store transports.
//!
//! What it proves:
//! - `POST /v1/receipts` on an Amazon app sends the receipt id and the Amazon user id to RVS, maps
//!   the receipt to a sandbox-aware purchase, writes the `subscriptions` / `non_subscriptions` row
//!   and answers the customer-info body with `purchased_products`;
//! - RVS's statuses become the SDK's codes: 400/410 a 400 `7103`, 496 a 500 `7101` that marks the
//!   app's credentials failing, 429/5xx a 503 `7101`, and a different receipt id Amazon returns is refused;
//! - `GET /v1/receipts/amazon/{store_user_id}/{receipt_id}` answers RVS's JSON unchanged (the
//!   receipt id may contain "/"), 400 `7662` for another app's key and 400 `7103` for a bad path;
//! - a Galaxy Store `cancel`, `revoke` and `refund` call Samsung's subscription API, read the chain
//!   back and apply it; Samsung's 400 is a 400 `7101`, a missing transport a 503 `7101`, and an
//!   unknown purchase a 404 `7259`.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{HeaderMap, Method, Request, StatusCode, header};
use rsa::pkcs8::EncodePrivateKey;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::AppState;
use crate::state::amazon_client::{AmazonFuture, AmazonGateway};
use crate::state::galaxy_client::{GalaxyFuture, GalaxyGateway};
use fr_db::Client;
use fr_db::Executor;
use fr_stores::amazon::api::{RvsRequest, RvsResponse};
use fr_stores::galaxy::api::{GalaxyRequest, GalaxyResponse};
use fr_test_support::{TestDb, connect_ready};

const PROJECT: &str = "proj_store_actions";
const AMAZON_KEY: &str = "amzn_store_actions_key";
const GALAXY_SECRET: &str = "sk_store_actions_secret";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- Fake transports -------------------------------------------------------------------------

/// The RVS fake: a queue of answers and every request it saw.
#[derive(Default)]
struct AmazonFake {
    answers: Mutex<Vec<(u16, String)>>,
    requests: Mutex<Vec<RvsRequest>>,
}

impl AmazonFake {
    fn with_answers(answers: &[(u16, &str)]) -> Arc<Self> {
        let fake = AmazonFake::default();
        *fake.answers.lock().unwrap() = answers
            .iter()
            .map(|(status, body)| (*status, (*body).to_owned()))
            .collect();
        Arc::new(fake)
    }

    fn urls(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.url.clone())
            .collect()
    }
}

impl AmazonGateway for AmazonFake {
    fn send<'a>(&'a self, request: RvsRequest) -> AmazonFuture<'a> {
        Box::pin(async move {
            self.requests.lock().unwrap().push(request);
            let next = self.answers.lock().unwrap().remove(0);
            Ok(RvsResponse {
                status: next.0,
                body: next.1,
            })
        })
    }
}

/// The Samsung fake: (method, URL contains, status, body) in order, and every request it saw.
struct GalaxyFake {
    routes: Vec<(&'static str, &'static str, u16, String)>,
    requests: Mutex<Vec<GalaxyRequest>>,
}

impl GalaxyFake {
    fn new(routes: Vec<(&'static str, &'static str, u16, Value)>) -> Arc<Self> {
        Arc::new(GalaxyFake {
            routes: routes
                .into_iter()
                .map(|(method, path, status, body)| {
                    (method, path, status, serde_json::to_string(&body).unwrap())
                })
                .collect(),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn methods_and_urls(&self) -> Vec<(String, String)> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| (request.method.to_owned(), request.url.clone()))
            .collect()
    }
}

impl GalaxyGateway for GalaxyFake {
    fn send<'a>(&'a self, request: GalaxyRequest) -> GalaxyFuture<'a> {
        Box::pin(async move {
            let url = request.url.clone();
            let method = request.method;
            self.requests.lock().unwrap().push(request);
            let answer = self
                .routes
                .iter()
                .find(|(route_method, path, _, _)| *route_method == method && url.contains(path))
                .map(|(_, _, status, body)| GalaxyResponse {
                    status: *status,
                    body: body.clone(),
                });
            Ok(answer.unwrap_or(GalaxyResponse {
                status: 404,
                body: String::new(),
            }))
        })
    }
}

// ---- Seed ------------------------------------------------------------------------------------

async fn seed(client: &Client, galaxy_key: &str) {
    client
        .execute(
            "insert into projects (id, name) values ($1, $2)",
            &[&PROJECT, &"Store actions slice"],
        )
        .await
        .expect("insert project");
    client
        .execute(
            "insert into apps (id, project_id, name, type, bundle_id, public_key, credentials) \
             values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &"app_amazon",
                &PROJECT,
                &"Scanner Amazon",
                &"amazon",
                &"com.example.amazon",
                &AMAZON_KEY,
                &json!({"shared_secret": "amzn-shared-secret"}),
            ],
        )
        .await
        .expect("insert Amazon app");
    client
        .execute(
            "insert into apps (id, project_id, name, type, bundle_id, public_key, credentials) \
             values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &"app_galaxy",
                &PROJECT,
                &"Scanner Galaxy",
                &"galaxy",
                &"com.example.app",
                &"galx_store_actions_key",
                &json!({
                    "galaxy_service_account_id": "sa-store-actions",
                    "galaxy_service_account_private_key": galaxy_key,
                    "track_new_purchases": false,
                }),
            ],
        )
        .await
        .expect("insert Galaxy app");
    client
        .execute(
            "insert into apps (id, project_id, name, type, public_key) values ($1, $2, $3, $4, $5)",
            &[
                &"app_test",
                &PROJECT,
                &"Scanner Test",
                &"test_store",
                &"test_store_actions_key",
            ],
        )
        .await
        .expect("insert Test Store app");
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix) values ($1, $2, $3, $4, $5)",
            &[
                &"key_store_actions",
                &PROJECT,
                &"Store actions secret",
                &fr_db::models::sha256_hex(GALAXY_SECRET),
                &"sk_store_actions_",
            ],
        )
        .await
        .expect("insert secret key");

    for (id, store_identifier, product_type, duration) in [
        (
            "prod_amzn_sub",
            "amzn.sub.monthly",
            "subscription",
            Some("P1M"),
        ),
        ("prod_amzn_coins", "amzn.coins", "consumable", None),
        (
            "prod_galaxy_sub",
            "gal.monthly",
            "subscription",
            Some("P1M"),
        ),
    ] {
        client
            .execute(
                "insert into products (id, project_id, app_id, store_identifier, type, duration) \
                 values ($1, $2, $3, $4, $5, $6)",
                &[
                    &id,
                    &PROJECT,
                    &"app_amazon",
                    &store_identifier,
                    &product_type,
                    &duration,
                ],
            )
            .await
            .expect("insert product");
    }
    client
        .execute(
            "insert into entitlements (id, project_id, lookup_key, display_name) \
             values ($1, $2, $3, $4)",
            &[&"ent_pro", &PROJECT, &"pro", &"Pro"],
        )
        .await
        .expect("insert entitlement");
    for product in ["prod_amzn_sub", "prod_galaxy_sub"] {
        client
            .execute(
                "insert into entitlement_products (entitlement_id, product_id) values ($1, $2)",
                &[&"ent_pro", &product],
            )
            .await
            .expect("insert entitlement product");
    }
    client
        .execute(
            "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) \
             values ($1, $2, $3, $4, $5)",
            &[
                &"cus_gal",
                &PROJECT,
                &"user_gal",
                &ts("2026-06-01T10:00:00Z"),
                &ts("2026-06-10T12:00:00Z"),
            ],
        )
        .await
        .expect("insert customer");
    client
        .execute(
            "insert into customer_aliases (project_id, app_user_id, customer_id) values ($1, $2, $3)",
            &[&PROJECT, &"user_gal", &"cus_gal"],
        )
        .await
        .expect("insert alias");
    // The Galaxy chain: keyed by its first purchase id, its latest order id is what a refund names.
    client
        .execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
             product_identifier, purchase_date, original_purchase_date, expires_date, period_type, \
             ownership_type, store_transaction_id, original_transaction_id) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
            &[
                &"sub_gal",
                &PROJECT,
                &"cus_gal",
                &"app_galaxy",
                &"galaxy",
                &"first-1",
                &"gal.monthly",
                &ts("2026-06-01T01:02:03Z"),
                &ts("2026-06-01T01:02:03Z"),
                &ts("2026-07-01T01:02:03Z"),
                &"normal",
                &"PURCHASED",
                &"order-2",
                &"first-1",
            ],
        )
        .await
        .expect("insert Galaxy subscription");
}

// ---- Helpers ---------------------------------------------------------------------------------

async fn call(
    router: &Router,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if body.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let response = router
        .clone()
        .oneshot(
            request
                .body(Body::from(body.unwrap_or("").to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, headers, body)
}

fn amazon_receipt(receipt_id: &str, product: &str, start: i64) -> Value {
    json!({
        "receiptId": receipt_id,
        "productId": product,
        "productType": "SUBSCRIPTION",
        "purchaseDate": start,
        "renewalDate": start + 2_592_000_000i64,
        "term": "1 Month",
        "autoRenewing": true,
        "countryCode": "US",
    })
}

fn amazon_one_time_receipt(receipt_id: &str, product: &str, start: i64) -> Value {
    json!({
        "receiptId": receipt_id,
        "productId": product,
        "productType": "CONSUMABLE",
        "purchaseDate": start,
        "countryCode": "US",
    })
}

fn galaxy_receipt(status: &str) -> Value {
    json!({
        "itemId": "gal.monthly", "itemType": "Subscription", "purchaseDate": "2026-06-01 01:02:03",
        "status": status, "mode": "PRODUCTION", "countryCode": "USA"
    })
}

fn galaxy_subscription(status: &str, end: &str) -> Value {
    json!({
        "itemID": "gal.monthly",
        "subscriptionPurchaseDate": "2026-06-01 01:02:03",
        "subscriptionEndDate": end,
        "subscriptionStatus": status,
        "subscriptionFirstPurchaseID": "first-1",
        "latestOrderId": "order-2",
        "latestRenewalDate": "2026-06-01 01:02:03",
        "currentPaymentPlan": "R",
        "cancelSubscriptionDate": "2026-06-05 00:00:00",
        "price": {"localCurrencyCode": "USD", "localPrice": 4.99}
    })
}

/// The token handshake every Developer API call starts with.
fn galaxy_token() -> (&'static str, &'static str, u16, Value) {
    (
        "POST",
        "/auth/accessToken",
        200,
        json!({"ok": true, "createdItem": {"accessToken": "galaxy-token"}}),
    )
}

// ---- Amazon ----------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn amazon_receipts_and_the_rvs_receipt_route() {
    let database = TestDb::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    seed(&client, "placeholder-key").await;
    drop(client);

    let now = ts("2026-11-30T12:00:00.500Z");
    let start = ts("2026-11-01T00:00:00Z").timestamp_millis();
    // Production, then the sandbox for a receipt production does not know (RVS 400 twice here).
    let fake = AmazonFake::with_answers(&[
        (
            200,
            &amazon_receipt("rcpt-1", "amzn.sub.monthly", start).to_string(),
        ),
        (400, "{}"),
        (400, "{}"),
        (496, "{}"),
        (503, "{}"),
        (
            200,
            &amazon_receipt("rcpt-9", "amzn.sub.monthly", start).to_string(),
        ),
        (
            200,
            &amazon_one_time_receipt("rcpt-3", "amzn.coins", start).to_string(),
        ),
    ]);
    let router = Router::new()
        .merge(crate::receipts::routes())
        .with_state(AppState::with_clock(&url, now).with_amazon_gateway(fake.clone()));
    let auth = [("authorization", "Bearer amzn_store_actions_key")];
    let client = connect_ready(&url).await;

    // 1. A subscription receipt: RVS is called with both ids, the row is written, the answer carries
    // the purchase.
    let body = json!({
        "app_user_id": "user_amzn",
        "fetch_token": "rcpt-1",
        "store_user_id": "amzn-user",
        "product_id": "amzn.sub.monthly",
        "price": 4.99,
        "currency": "USD",
    });
    let (status, headers, answer) = call(
        &router,
        Method::POST,
        "/v1/receipts",
        &auth,
        Some(&body.to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        headers["x-revenuecat-request-time"].to_str().unwrap(),
        now.timestamp_millis().to_string()
    );
    assert_eq!(
        answer["purchased_products"],
        json!({"amzn.sub.monthly": {"should_consume": false}})
    );
    assert_eq!(
        answer["subscriber"]["entitlements"]["pro"]["product_identifier"],
        json!("amzn.sub.monthly")
    );
    let row = client
        .query_one(
            "select store, store_key, expires_date, is_sandbox, price_amount, price_currency, \
             store_transaction_id from subscriptions where store = 'amazon' and store_key = $1",
            &[&"rcpt-1"],
        )
        .await
        .expect("the Amazon subscription row");
    assert_eq!(row.get::<_, String>(0), "amazon");
    assert!(!row.get::<_, bool>(3));
    assert_eq!(row.get::<_, f64>(4), 4.99);
    assert_eq!(row.get::<_, String>(5), "USD");
    assert_eq!(row.get::<_, String>(6), "rcpt-1");
    let urls = fake.urls();
    assert_eq!(urls.len(), 1);
    assert!(urls[0].contains("/developer/amzn-shared-secret/user/amzn-user/receiptId/rcpt-1"));

    // 2. The Amazon user id is required.
    let (status, _, answer) = call(
        &router,
        Method::POST,
        "/v1/receipts",
        &auth,
        Some(r#"{"app_user_id":"user_amzn","fetch_token":"rcpt-1"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer,
        json!({
            "code": 7103,
            "message": "store_user_id (the Amazon user id) is required for Amazon receipts.",
        })
    );

    // 3. RVS 400 is a 400 7103; 496 a 500 7101; 5xx a 503 7101 (never a 4xx, so the device retries).
    let (status, _, answer) = call(
        &router,
        Method::POST,
        "/v1/receipts",
        &auth,
        Some(
            &json!({"app_user_id": "user_amzn", "fetch_token": "rcpt-x", "store_user_id": "amzn-user"})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer,
        json!({"code": 7103, "message": "Amazon does not know this receipt id."})
    );
    let (status, _, answer) = call(
        &router,
        Method::POST,
        "/v1/receipts",
        &auth,
        Some(
            &json!({"app_user_id": "user_amzn", "fetch_token": "rcpt-x", "store_user_id": "amzn-user"})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(answer["code"], 7101);
    assert!(
        answer["message"]
            .as_str()
            .unwrap()
            .starts_with("Amazon credentials problem: Amazon rejected the shared key"),
        "{answer}"
    );
    // The refused key marks the app's credentials failing (`withCredentialHealth`).
    let failing: Option<String> = client
        .query_one(
            "select credentials_status from apps where public_key = 'amzn_store_actions_key'",
            &[],
        )
        .await
        .expect("the Amazon app")
        .get(0);
    assert_eq!(failing.as_deref(), Some("failing"));
    let (status, _, answer) = call(
        &router,
        Method::POST,
        "/v1/receipts",
        &auth,
        Some(
            &json!({"app_user_id": "user_amzn", "fetch_token": "rcpt-x", "store_user_id": "amzn-user"})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer["code"], 7101);
    assert!(
        answer["message"]
            .as_str()
            .unwrap()
            .starts_with("Amazon is temporarily unavailable:"),
        "{answer}"
    );

    // 4. A receipt Amazon answers with another id is refused.
    let (status, _, answer) = call(
        &router,
        Method::POST,
        "/v1/receipts",
        &auth,
        Some(
            &json!({"app_user_id": "user_amzn", "fetch_token": "rcpt-2", "store_user_id": "amzn-user"})
                .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer,
        json!({"code": 7103, "message": "Amazon returned a different receipt."})
    );

    // 5. A consumable receipt is a one-time purchase the SDK must consume.
    let (status, _, answer) = call(
        &router,
        Method::POST,
        "/v1/receipts",
        &auth,
        Some(
            &json!({
                "app_user_id": "user_amzn", "fetch_token": "rcpt-3", "store_user_id": "amzn-user",
                "product_id": "amzn.coins", "price": 1.99, "currency": "USD"
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["purchased_products"],
        json!({"amzn.coins": {"should_consume": true}})
    );
    let count: i64 = client
        .query_one(
            "select count(*) from non_subscriptions where store = 'amazon' and store_transaction_id = $1",
            &[&"rcpt-3"],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(count, 1);

    // 6. The receipt route answers RVS's JSON, with a receipt id that contains a slash.
    let fake_part = amazon_receipt("rcpt-4/a", "amzn.sub.monthly", start);
    let second = AmazonFake::with_answers(&[(200, &fake_part.to_string())]);
    let router = Router::new()
        .merge(crate::receipts::routes())
        .with_state(AppState::with_clock(&url, now).with_amazon_gateway(second.clone()));
    let (status, headers, answer) = call(
        &router,
        Method::GET,
        "/v1/receipts/amazon/amzn-user/rcpt-4%2Fa",
        &auth,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["productId"], "amzn.sub.monthly");
    assert_eq!(answer["termSku"], Value::Null);
    assert_eq!(
        headers["x-revenuecat-request-time"].to_str().unwrap(),
        now.timestamp_millis().to_string()
    );
    assert_eq!(
        second.urls(),
        vec![
            "https://appstore-sdk.amazon.com/version/1.0/verifyReceiptId/developer/amzn-shared-secret/user/amzn-user/receiptId/rcpt-4%2Fa"
                .to_owned()
        ]
    );

    // 7. Another app's key and a bad path are the SDK's own refusals.
    let (status, _, answer) = call(
        &router,
        Method::GET,
        "/v1/receipts/amazon/amzn-user/rcpt-4",
        &[("authorization", "Bearer test_store_actions_key")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer,
        json!({
            "code": 7662,
            "message": "This API key does not belong to an Amazon Appstore app.",
        })
    );
    let (status, _, answer) = call(
        &router,
        Method::GET,
        "/v1/receipts/amazon/onlyone",
        &auth,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer,
        json!({
            "code": 7103,
            "message": "Expected /v1/receipts/amazon/{store_user_id}/{receipt_id}.",
        })
    );
    let (status, _, answer) = call(
        &router,
        Method::GET,
        "/v1/receipts/amazon/amzn-user/rcpt-4",
        &[("authorization", "Bearer nope")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer["code"], 7225);

    // 8. A receipt production does not know is looked up in the RVS cloud sandbox, and a receipt
    // Amazon marks as a test transaction is stored as sandbox.
    let mut sandbox_receipt = amazon_receipt("rcpt-5", "amzn.sub.monthly", start);
    sandbox_receipt["testTransaction"] = json!(true);
    let sandbox = AmazonFake::with_answers(&[(400, "{}"), (200, &sandbox_receipt.to_string())]);
    let router = Router::new()
        .merge(crate::receipts::routes())
        .with_state(AppState::with_clock(&url, now).with_amazon_gateway(sandbox.clone()));
    let (status, _, answer) = call(
        &router,
        Method::POST,
        "/v1/receipts",
        &auth,
        Some(
            &json!({
                "app_user_id": "user_amzn", "fetch_token": "rcpt-5", "store_user_id": "amzn-user",
                "product_id": "amzn.sub.monthly"
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let urls = sandbox.urls();
    assert_eq!(urls.len(), 2);
    assert!(urls[0].contains("appstore-sdk.amazon.com/version/1.0"));
    assert!(urls[1].contains("appstore-sdk.amazon.com/sandbox/version/1.0"));
    let row = client
        .query_one(
            "select is_sandbox from subscriptions where store = 'amazon' and store_key = $1",
            &[&"rcpt-5"],
        )
        .await
        .expect("the sandbox subscription row");
    assert!(row.get::<_, bool>(0));

    // 9. A rate-limited RVS (429) is a 503 the device retries, never a 4xx that ends the purchase.
    let limited = AmazonFake::with_answers(&[(429, "{}")]);
    let router = Router::new()
        .merge(crate::receipts::routes())
        .with_state(AppState::with_clock(&url, now).with_amazon_gateway(limited.clone()));
    let (status, _, answer) = call(
        &router,
        Method::POST,
        "/v1/receipts",
        &auth,
        Some(
            &json!({
                "app_user_id": "user_amzn", "fetch_token": "rcpt-6", "store_user_id": "amzn-user"
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer["code"], 7101);
}

// ---- Galaxy ----------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn galaxy_store_actions_call_samsung_and_read_back() {
    let database = TestDb::start("").await;
    let url = database.url();
    let key = rsa::RsaPrivateKey::new(&mut rand::thread_rng(), 2048)
        .expect("RSA key")
        .to_pkcs8_pem(rsa::pkcs8::LineEnding::LF)
        .expect("PKCS#8 PEM");
    let client = connect_ready(&url).await;
    seed(&client, key.as_str()).await;
    drop(client);

    let now = ts("2026-06-10T00:00:00Z");
    let fake = GalaxyFake::new(vec![
        galaxy_token(),
        (
            "PATCH",
            "/purchases/subscriptions/first-1",
            200,
            json!({"ok": true}),
        ),
        (
            "GET",
            "/purchases/subscriptions/first-1",
            200,
            galaxy_subscription("CANCEL", "2026-07-01 01:02:03"),
        ),
        (
            "GET",
            "/iap/v6/receipt?purchaseID=first-1",
            200,
            galaxy_receipt("success"),
        ),
    ]);
    let state = AppState::with_clock(&url, now).with_galaxy_gateway(fake.clone());
    let router = router::routes_with(state);
    let secret = [
        ("authorization", format!("Bearer {GALAXY_SECRET}")),
        ("x-platform", "galaxy".to_owned()),
    ];
    let secret_refs: Vec<(&str, &str)> = secret
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    let client = connect_ready(&url).await;

    // cancel: Samsung is asked to cancel, then the chain is read back and applied.
    let (status, _, answer) = call(
        &router,
        Method::POST,
        "/v1/subscribers/user_gal/subscriptions/order-2/cancel",
        &secret_refs,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["subscriber"]["original_app_user_id"], "user_gal");
    let seen = fake.methods_and_urls();
    assert_eq!(seen[0].0, "POST");
    assert_eq!(seen[1].0, "PATCH");
    assert!(seen[1].1.ends_with("/purchases/subscriptions/first-1"));
    assert_eq!(seen[2].0, "GET");
    let row = client
        .query_one(
            "select unsubscribe_detected_at, expires_date from subscriptions where id = 'sub_gal'",
            &[],
        )
        .await
        .expect("the Galaxy row");
    assert!(
        row.get::<_, Option<DateTime<Utc>>>(0).is_some(),
        "the cancellation is recorded"
    );

    // A public key is refused (403 7225): the REST v1 surface is secret-key only.
    let (status, _, answer) = call(
        &router,
        Method::POST,
        "/v1/subscribers/user_gal/subscriptions/order-2/cancel",
        &[("authorization", "Bearer test_store_actions_key")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(answer["code"], 7225);
    // An unknown chain is the v1 404.
    let (status, _, answer) = call(
        &router,
        Method::POST,
        "/v1/subscribers/user_gal/subscriptions/nope/cancel",
        &secret_refs,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["code"], 7259);

    // A refund names one order: Samsung is asked to refund, and the period that order paid for is
    // marked refunded when the chain is read back.
    let refund_fake = GalaxyFake::new(vec![
        galaxy_token(),
        (
            "PATCH",
            "/purchases/subscriptions/first-1",
            200,
            json!({"ok": true}),
        ),
        (
            "GET",
            "/purchases/subscriptions/first-1",
            200,
            galaxy_subscription("CANCEL", "2026-07-01 01:02:03"),
        ),
        (
            "GET",
            "/iap/v6/receipt?purchaseID=first-1",
            200,
            galaxy_receipt("cancel"),
        ),
    ]);
    let refund_router = router::routes_with(
        AppState::with_clock(&url, now).with_galaxy_gateway(refund_fake.clone()),
    );
    let (status, _, answer) = call(
        &refund_router,
        Method::POST,
        "/v1/subscribers/user_gal/transactions/order-2/refund",
        &secret_refs,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let seen = refund_fake.methods_and_urls();
    assert_eq!(seen[1].0, "PATCH");
    let refunded: Option<DateTime<Utc>> = client
        .query_one(
            "select refunded_at from subscriptions where id = 'sub_gal'",
            &[],
        )
        .await
        .expect("the refunded row")
        .get(0);
    assert_eq!(
        refunded,
        Some(now),
        "the refunded period ends at the refund"
    );

    // Samsung's own 400 is a 400 7101 the caller can act on (the request was wrong, not temporary).
    let rejecting = GalaxyFake::new(vec![
        galaxy_token(),
        (
            "PATCH",
            "/purchases/subscriptions/first-1",
            400,
            json!({"code": "4000", "message": "not allowed"}),
        ),
    ]);
    let rejecting_router =
        router::routes_with(AppState::with_clock(&url, now).with_galaxy_gateway(rejecting.clone()));
    let (status, _, answer) = call(
        &rejecting_router,
        Method::POST,
        "/v1/subscribers/user_gal/subscriptions/order-2/cancel",
        &secret_refs,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(answer["code"], 7101);
    assert_eq!(
        answer["message"],
        "Samsung rejected the request: 4000: not allowed"
    );
}

/// The router the parent merges: `receipts::routes()` plus the rest-v1 routes.
pub(crate) mod router {
    use axum::Router;

    use crate::AppState;

    /// The routes this test file calls.
    pub(crate) fn routes_with(state: AppState) -> Router {
        Router::new()
            .merge(crate::receipts::routes())
            .merge(crate::sdk::rest_v1::routes())
            .with_state(state)
    }
}
