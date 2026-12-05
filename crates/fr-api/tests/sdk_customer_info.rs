//! The first vertical SDK slice against a real database: `GET /v1/subscribers/{app_user_id}`.
//!
//! It opens a temp SQLite file with the generated schema, seeds one project/app/customer and calls
//! the axum router with `tower::ServiceExt::oneshot` exactly like the Worker adapter will.
//!
//! What it proves:
//! - a public app key answers customer info for the customer named by an alias, with the canonical
//!   `original_app_user_id`, subscriptions, entitlements and non-subscriptions;
//! - a secret key works too, resolves the customer by its original id and adds
//!   `subscriber_attributes` (public keys do not, like the TypeScript `isSecret(c)`);
//! - an unknown key is the exact RevenueCat 401 body, code 7225;
//! - a first request creates the customer and answers 201; the next one answers 200;
//! - `/v1/health` and `/v1/health/connectivity` answer `{"status":"ok"}` without a key;
//! - `request_date` has the `Date.toISOString()` shape, second precision, ending in `Z`;
//! - every `/v1` response carries `x-revenuecat-request-time` in epoch milliseconds.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{HeaderMap, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

/// One project, one App Store app, one secret key, one customer with an alias, an attribute, a
/// subscription that unlocks `pro`, and a one-time purchase.
async fn seed(client: &Client) {
    client
        .execute(
            "insert into projects (id, name) values ($1, $2)",
            &[&"proj_sdk", &"SDK slice"],
        )
        .await
        .expect("insert project");
    client
        .execute(
            "insert into apps (id, project_id, name, type, public_key) values ($1, $2, $3, $4, $5)",
            &[
                &"app_ios",
                &"proj_sdk",
                &"Scanner iOS",
                &"app_store",
                &"appl_sdk_test",
            ],
        )
        .await
        .expect("insert app");
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix) values ($1, $2, $3, $4, $5)",
            &[
                &"key_sdk",
                &"proj_sdk",
                &"SDK secret",
                &fr_db::models::sha256_hex("sk_sdk_secret_test"),
                &"sk_sdk_",
            ],
        )
        .await
        .expect("insert secret key");
    client
        .execute(
            "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, \
             original_application_version, original_purchase_date) \
             values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &"cus_sdk",
                &"proj_sdk",
                &"user_original",
                &ts("2026-01-01T10:00:00Z"),
                &ts("2026-01-10T12:00:00Z"),
                &"1.0.0",
                &ts("2026-01-01T00:00:00Z"),
            ],
        )
        .await
        .expect("insert customer");
    client
        .execute(
            "insert into customer_aliases (project_id, app_user_id, customer_id) values ($1, $2, $3)",
            &[&"proj_sdk", &"alias_user", &"cus_sdk"],
        )
        .await
        .expect("insert alias");
    client
        .execute(
            "insert into customer_attributes (customer_id, key, value, updated_at_ms) \
             values ($1, $2, $3, $4)",
            &[
                &"cus_sdk",
                &"$email",
                &"sdk@example.com",
                &1_767_225_600_000_i64,
            ],
        )
        .await
        .expect("insert attribute");
    client
        .execute(
            "insert into products (id, project_id, app_id, store_identifier, type) \
             values ($1, $2, $3, $4, $5)",
            &[
                &"prod_pro",
                &"proj_sdk",
                &"app_ios",
                &"pro_monthly",
                &"subscription",
            ],
        )
        .await
        .expect("insert product");
    client
        .execute(
            "insert into entitlements (id, project_id, lookup_key, display_name) \
             values ($1, $2, $3, $4)",
            &[&"ent_pro", &"proj_sdk", &"pro", &"Pro"],
        )
        .await
        .expect("insert entitlement");
    client
        .execute(
            "insert into entitlement_products (entitlement_id, product_id) values ($1, $2)",
            &[&"ent_pro", &"prod_pro"],
        )
        .await
        .expect("insert entitlement product");
    client
        .execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
             product_identifier, purchase_date, original_purchase_date, expires_date, period_type, \
             ownership_type, store_transaction_id, price_amount, price_currency) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
            &[
                &"sub_sdk",
                &"proj_sdk",
                &"cus_sdk",
                &"app_ios",
                &"app_store",
                &"1000001",
                &"pro_monthly",
                &ts("2026-11-01T00:00:00Z"),
                &ts("2026-01-01T00:00:00Z"),
                &ts("2026-12-01T00:00:00Z"),
                &"normal",
                &"PURCHASED",
                &"txn_1",
                &9.99_f64,
                &"USD",
            ],
        )
        .await
        .expect("insert subscription");
    client
        .execute(
            "insert into non_subscriptions (id, project_id, customer_id, app_id, store, \
             product_identifier, store_transaction_id, is_consumable, purchase_date, price_amount, \
             price_currency) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            &[
                &"ns_sdk",
                &"proj_sdk",
                &"cus_sdk",
                &"app_ios",
                &"app_store",
                &"coins_100",
                &"txn_2",
                &true,
                &ts("2026-06-01T00:00:00Z"),
                &1.99_f64,
                &"USD",
            ],
        )
        .await
        .expect("insert non-subscription");
}

async fn call(
    router: &Router,
    path: &str,
    authorization: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder().uri(path);
    if let Some(value) = authorization {
        request = request.header(header::AUTHORIZATION, value);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn customer_info_answers_from_the_database_for_public_and_secret_keys() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    seed(&client).await;
    drop(client);

    let now = ts("2026-11-30T12:00:00.500Z");
    let request_time = now.timestamp_millis().to_string();
    let router = fr_api::router_with_state(AppState::with_clock(&url, now));

    // 1. Public key, customer named by an alias: canonical id and all three purchase blocks.
    let (status, headers, body) = call(
        &router,
        "/v1/subscribers/alias_user",
        Some("Bearer appl_sdk_test"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        headers
            .get("x-revenuecat-request-time")
            .expect("x-revenuecat-request-time")
            .to_str()
            .unwrap(),
        request_time
    );
    assert_eq!(body["request_date"], json!(fr_core::format_rc(now)));
    assert_eq!(body["request_date_ms"], json!(now.timestamp_millis()));
    let request_date = body["request_date"].as_str().expect("request_date string");
    assert!(request_date.ends_with('Z'));
    assert_eq!(request_date.len(), 20, "{request_date}");
    assert_eq!(
        DateTime::parse_from_rfc3339(request_date)
            .expect("RFC 3339 request_date")
            .with_timezone(&Utc),
        fr_core::dates::parse_iso("2026-11-30T12:00:00Z").unwrap()
    );

    let subscriber = &body["subscriber"];
    assert_eq!(subscriber["original_app_user_id"], json!("user_original"));
    assert_eq!(subscriber["first_seen"], json!("2026-01-01T10:00:00Z"));
    assert_eq!(subscriber["last_seen"], json!("2026-01-10T12:00:00Z"));
    assert_eq!(subscriber["original_application_version"], json!("1.0.0"));
    assert_eq!(
        subscriber["original_purchase_date"],
        json!("2026-01-01T00:00:00Z")
    );
    assert_eq!(subscriber["management_url"], json!(null));
    assert_eq!(subscriber["other_purchases"], json!({}));
    // The public-key path does not include subscriber_attributes, like the SDK route.
    assert!(subscriber.get("subscriber_attributes").is_none());

    let subscription = &subscriber["subscriptions"]["pro_monthly"];
    assert_eq!(subscription["store"], json!("app_store"));
    assert_eq!(subscription["is_sandbox"], json!(false));
    assert_eq!(subscription["purchase_date"], json!("2026-11-01T00:00:00Z"));
    assert_eq!(
        subscription["original_purchase_date"],
        json!("2026-01-01T00:00:00Z")
    );
    assert_eq!(subscription["expires_date"], json!("2026-12-01T00:00:00Z"));
    assert_eq!(subscription["period_type"], json!("normal"));
    assert_eq!(subscription["ownership_type"], json!("PURCHASED"));
    assert_eq!(subscription["store_transaction_id"], json!("txn_1"));
    assert_eq!(
        subscription["price"],
        json!({ "amount": 9.99, "currency": "USD" })
    );
    assert!(subscription.get("product_plan_identifier").is_none());

    let entitlement = &subscriber["entitlements"]["pro"];
    assert_eq!(entitlement["product_identifier"], json!("pro_monthly"));
    assert_eq!(entitlement["purchase_date"], json!("2026-11-01T00:00:00Z"));
    assert_eq!(entitlement["expires_date"], json!("2026-12-01T00:00:00Z"));
    assert_eq!(entitlement["grace_period_expires_date"], json!(null));

    let non_subscription = &subscriber["non_subscriptions"]["coins_100"][0];
    assert_eq!(non_subscription["id"], json!("ns_sdk"));
    assert_eq!(non_subscription["store"], json!("app_store"));
    assert_eq!(
        non_subscription["purchase_date"],
        json!("2026-06-01T00:00:00Z")
    );
    // No original date on the row: the core falls back to purchase_date, like the TS mapping.
    assert_eq!(
        non_subscription["original_purchase_date"],
        json!("2026-06-01T00:00:00Z")
    );
    assert_eq!(
        non_subscription["price"],
        json!({ "amount": 1.99, "currency": "USD" })
    );

    // 2. An unknown key is the exact RevenueCat error body, and still carries the request time.
    let (status, headers, body) = call(
        &router,
        "/v1/subscribers/alias_user",
        Some("Bearer unknown_key"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "code": 7225, "message": "Invalid API Key." }));
    assert_eq!(
        headers
            .get("x-revenuecat-request-time")
            .expect("x-revenuecat-request-time")
            .to_str()
            .unwrap(),
        request_time
    );

    // 3. Secret key, customer named by its original id: same payload plus subscriber_attributes.
    let (status, headers, body) = call(
        &router,
        "/v1/subscribers/user_original",
        Some("Bearer sk_sdk_secret_test"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        headers
            .get("x-revenuecat-request-time")
            .expect("x-revenuecat-request-time")
            .to_str()
            .unwrap(),
        request_time
    );
    assert_eq!(
        body["subscriber"]["original_app_user_id"],
        json!("user_original")
    );
    assert_eq!(
        body["subscriber"]["subscriber_attributes"]["$email"],
        json!({ "value": "sdk@example.com", "updated_at_ms": 1_767_225_600_000_i64 })
    );

    // 4. A first request creates the customer (201, empty purchases); the next one is a plain 200.
    let (status, _, body) = call(
        &router,
        "/v1/subscribers/fresh_user",
        Some("Bearer appl_sdk_test"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["subscriber"]["original_app_user_id"],
        json!("fresh_user")
    );
    assert_eq!(body["subscriber"]["first_seen"], json!(request_date));
    assert_eq!(body["subscriber"]["last_seen"], json!(request_date));
    assert_eq!(body["subscriber"]["subscriptions"], json!({}));
    assert_eq!(body["subscriber"]["entitlements"], json!({}));
    assert_eq!(body["subscriber"]["non_subscriptions"], json!({}));
    let (status, _, _) = call(
        &router,
        "/v1/subscribers/fresh_user",
        Some("Bearer appl_sdk_test"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 5. Health needs no key but still carries the RevenueCat request time.
    for path in ["/v1/health", "/v1/health/connectivity"] {
        let (status, headers, body) = call(&router, path, None).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert_eq!(body, json!({ "status": "ok" }), "{path}");
        assert_eq!(
            headers
                .get("x-revenuecat-request-time")
                .expect("x-revenuecat-request-time")
                .to_str()
                .unwrap(),
            request_time,
            "{path}"
        );
    }
}
