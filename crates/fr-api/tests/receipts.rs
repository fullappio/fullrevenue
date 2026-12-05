//! `POST /v1/receipts` (Test Store) against a real database.
//!
//! It opens a temp SQLite file with the generated schema, seeds a Test Store app with a catalog (a
//! monthly subscription with two prices, a consumable, a non-consumable and a subscription without
//! a price), then calls the axum router with `tower::ServiceExt::oneshot`.
//!
//! What it proves:
//! - a Test Store subscription writes the `subscriptions`, `transactions` and `events` rows with the
//!   token as the store key, always sandbox, and answers the customer-info body plus
//!   `purchased_products`;
//! - re-posting the receipt (and the `is_restore` form of it) is idempotent: no second transaction,
//!   no second event, one chain;
//! - a consumable writes `non_subscriptions` with a `one_time` ledger row and a
//!   NON_RENEWING_PURCHASE event, and `should_consume` is true;
//! - the catalog's Test Store price answers when the body has no price, in the currency of an
//!   alpha-3 `store_country`;
//! - `product_ids` and `platform_product_ids` both name the product;
//! - a restore posted by another app user id transfers the chain (default
//!   `projects.transfer_behavior`) and records a TRANSFER event, without duplicating the ledger;
//! - a bad token, a missing product, a missing `fetch_token`, a bad key, a secret key without
//!   `X-Platform`, an App Store app given a Test Store token and a Roku app are the exact
//!   400/401/501 bodies;
//! - attributes on the receipt are stored (with the device placeholders resolved), even though a
//!   public-key customer-info body does not include them.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{HeaderMap, Method, Request, StatusCode, header};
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

/// One project with a Test Store app (public key `test_receipts_key`) and an App Store app, a
/// secret key, and the Test Store catalog.
async fn seed(client: &Client) {
    client
        .execute(
            "insert into projects (id, name) values ($1, $2)",
            &[&"proj_receipts", &"Receipts slice"],
        )
        .await
        .expect("insert project");
    for (id, app_type, public_key) in [
        ("app_test", "test_store", "test_receipts_key"),
        ("app_ios", "app_store", "appl_receipts_key"),
        ("app_roku", "roku", "roku_receipts_key"),
    ] {
        client
            .execute(
                "insert into apps (id, project_id, name, type, public_key) \
                 values ($1, $2, $3, $4, $5)",
                &[
                    &id,
                    &"proj_receipts",
                    &format!("Receipts {app_type}"),
                    &app_type,
                    &public_key,
                ],
            )
            .await
            .expect("insert app");
    }
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix) values ($1, $2, $3, $4, $5)",
            &[
                &"key_receipts",
                &"proj_receipts",
                &"Receipts secret",
                &fr_db::models::sha256_hex("sk_receipts_secret"),
                &"sk_receipts_",
            ],
        )
        .await
        .expect("insert secret key");

    for (id, store_identifier, product_type, duration, micros) in [
        (
            "prod_monthly",
            "pro_monthly",
            "subscription",
            Some("P1M"),
            Some(9_990_000_i64),
        ),
        (
            "prod_coins",
            "coins_100",
            "consumable",
            None,
            Some(1_990_000_i64),
        ),
        (
            "prod_lifetime",
            "lifetime",
            "non_consumable",
            None,
            Some(79_990_000_i64),
        ),
        (
            "prod_legacy",
            "legacy_yearly",
            "subscription",
            Some("P1Y"),
            None,
        ),
    ] {
        client
            .execute(
                "insert into products (id, project_id, app_id, store_identifier, type, duration, \
                 test_store_price_micros, test_store_price_currency) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8)",
                &[
                    &id,
                    &"proj_receipts",
                    &"app_test",
                    &store_identifier,
                    &product_type,
                    &duration,
                    &micros,
                    &micros.map(|_| "USD"),
                ],
            )
            .await
            .expect("insert product");
    }
    for (id, product_id, currency, amount_micros) in [
        ("prc_monthly_usd", "prod_monthly", "USD", 9_990_000_i64),
        ("prc_monthly_eur", "prod_monthly", "EUR", 8_990_000_i64),
        ("prc_coins_usd", "prod_coins", "USD", 1_990_000_i64),
    ] {
        client
            .execute(
                "insert into product_prices (id, product_id, project_id, currency, amount_micros) \
                 values ($1, $2, $3, $4, $5)",
                &[
                    &id,
                    &product_id,
                    &"proj_receipts",
                    &currency,
                    &amount_micros,
                ],
            )
            .await
            .expect("insert product price");
    }
    client
        .execute(
            "insert into entitlements (id, project_id, lookup_key, display_name) \
             values ($1, $2, $3, $4)",
            &[&"ent_pro", &"proj_receipts", &"pro", &"Pro"],
        )
        .await
        .expect("insert entitlement");
    for product_id in ["prod_monthly", "prod_lifetime"] {
        client
            .execute(
                "insert into entitlement_products (entitlement_id, product_id) values ($1, $2)",
                &[&"ent_pro", &product_id],
            )
            .await
            .expect("insert entitlement product");
    }
}

/// POST a JSON body and return status, headers and the JSON body.
async fn post(
    router: &Router,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder().method(Method::POST).uri(path);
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

async fn count(client: &Client, sql: &str, value: &str) -> i64 {
    client
        .query_one(sql, &[&value])
        .await
        .expect("count")
        .get(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_store_receipts_follow_the_typescript_pipeline() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    seed(&client).await;
    drop(client);

    let now = ts("2026-11-30T12:00:00.500Z");
    let request_time = now.timestamp_millis().to_string();
    let router = fr_api::router_with_state(AppState::with_clock(&url, now));
    let public = [("authorization", "Bearer test_receipts_key")];
    let client = connect_ready(&url).await;

    // 1. Auth and app resolution, before the body is read.
    let (status, headers, body) = post(
        &router,
        "/v1/receipts",
        &[("authorization", "Bearer unknown_key")],
        Some(r#"{"app_user_id":"x"}"#),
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

    // A secret key needs X-Platform; with it, the selected app is not a Test Store app.
    let secret = [("authorization", "Bearer sk_receipts_secret")];
    let (status, _, body) = post(
        &router,
        "/v1/receipts",
        &secret,
        Some(r#"{"app_user_id":"x","fetch_token":"test_1_a"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({
            "code": 7000,
            "message": "X-Platform header is required with a secret key.",
        })
    );
    let (status, _, body) = post(
        &router,
        "/v1/receipts",
        &[
            ("authorization", "Bearer sk_receipts_secret"),
            ("x-platform", "ios"),
        ],
        Some(r#"{"app_user_id":"x","fetch_token":"test_1_a"}"#),
    )
    .await;
    // The App Store app verifies the token as an App Store receipt, which this one is not.
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({
            "code": 7103,
            "message": "The receipt is not a valid App Store receipt.",
        })
    );
    let (status, _, body) = post(
        &router,
        "/v1/receipts",
        &[("authorization", "Bearer appl_receipts_key")],
        Some(r#"{"app_user_id":"x","fetch_token":"test_1_a"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], json!(7103));
    // A Roku app without its Roku Pay API key cannot validate anything: 500, never a 4xx
    // (`tests/roku_receipts.rs` covers the validation itself).
    let (status, _, body) = post(
        &router,
        "/v1/receipts",
        &[("authorization", "Bearer roku_receipts_key")],
        Some(r#"{"app_user_id":"x","fetch_token":"test_1_a"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        body,
        json!({
            "code": 7101,
            "message": "This Roku app has no Roku Pay API key yet. Add it in the app's settings (Roku developer dashboard → Roku Pay web services).",
        })
    );

    // 2. Body validation, in the TypeScript's order: app user id, token, product, required token.
    let (status, _, body) = post(
        &router,
        "/v1/receipts",
        &public,
        Some(r#"{"fetch_token":"test_1_a"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({ "code": 7220, "message": "Invalid app_user_id." })
    );

    let invalid_token = json!({
        "code": 7103,
        "message": "The receipt is not a valid Test Store purchase token.",
    });
    for token in ["nope", "test__abc", "test_1_a.b"] {
        let body = json!({
            "app_user_id": "validation_user",
            "fetch_token": token,
            "product_id": "pro_monthly",
        });
        let (status, _, answer) =
            post(&router, "/v1/receipts", &public, Some(&body.to_string())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{token}");
        assert_eq!(answer, invalid_token, "{token}");
    }

    let (status, _, body) = post(
        &router,
        "/v1/receipts",
        &public,
        Some(r#"{"app_user_id":"validation_user","fetch_token":"test_1764504000000_a"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({
            "code": 7103,
            "message": "product_id is required for Test Store purchases.",
        })
    );

    let (status, _, body) = post(
        &router,
        "/v1/receipts",
        &public,
        Some(r#"{"app_user_id":"validation_user","product_id":"pro_monthly"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({
            "code": 7103,
            "message": "fetch_token or app_transaction is required.",
        })
    );

    // An app_transaction-only post to a Test Store app passes the required-token check and proves
    // no purchase, like `input.fetchToken ? verify(...) : []`.
    let (status, _, body) = post(
        &router,
        "/v1/receipts",
        &public,
        Some(r#"{"app_user_id":"app_transaction_user","app_transaction":"jws"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["subscriber"]["subscriptions"], json!({}));
    assert_eq!(
        count(
            &client,
            "select count(*) from subscriptions s join customers c on c.id = s.customer_id \
             where c.original_app_user_id = $1",
            "app_transaction_user"
        )
        .await,
        0
    );

    // 3. The monthly subscription. The token's epoch is the purchase date, so the response and the
    //    database carry dates derived from the token, not from the request clock.
    let monthly_token = "test_1764504000000_receipt-sub-1";
    let monthly = json!({
        "app_user_id": "subscriber_one",
        "fetch_token": monthly_token,
        "product_id": "pro_monthly",
        "price": 9.99,
        "currency": "USD",
        "store_country": "US",
        "attributes": {
            "$email": { "value": "one@example.com" },
            "plan_source": { "value": "paywall_v3", "updated_at_ms": 1_764_504_000_000_i64 },
            "$deviceVersion": { "value": "true" },
        },
    });
    let device_headers = [
        ("authorization", "Bearer test_receipts_key"),
        ("x-platform-device", "Pixel 8"),
        ("x-platform", "android"),
        ("x-platform-version", "15"),
    ];
    let (status, headers, body) = post(
        &router,
        "/v1/receipts",
        &device_headers,
        Some(&monthly.to_string()),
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
    let subscriber = &body["subscriber"];
    assert_eq!(subscriber["original_app_user_id"], json!("subscriber_one"));
    assert_eq!(subscriber["first_seen"], json!("2025-11-30T12:00:00Z"));
    assert_eq!(subscriber["last_seen"], json!("2026-11-30T12:00:00Z"));
    let subscription = &subscriber["subscriptions"]["pro_monthly"];
    assert_eq!(subscription["store"], json!("test_store"));
    assert_eq!(subscription["is_sandbox"], json!(true));
    assert_eq!(subscription["purchase_date"], json!("2025-11-30T12:00:00Z"));
    assert_eq!(subscription["expires_date"], json!("2025-12-30T12:00:00Z"));
    assert_eq!(subscription["period_type"], json!("normal"));
    assert_eq!(subscription["ownership_type"], json!("PURCHASED"));
    assert_eq!(subscription["store_transaction_id"], json!(monthly_token));
    assert_eq!(
        subscriber["entitlements"]["pro"]["product_identifier"],
        json!("pro_monthly")
    );
    // A public key never sees subscriber_attributes.
    assert!(subscriber.get("subscriber_attributes").is_none());
    assert_eq!(
        body["purchased_products"],
        json!({ "pro_monthly": { "should_consume": false } })
    );

    let chain = client
        .query_one(
            "select store_key, store, is_sandbox, expires_date from subscriptions \
             where project_id = $1 and store_key = $2",
            &[&"proj_receipts", &monthly_token],
        )
        .await
        .expect("subscription row");
    assert_eq!(chain.get::<_, String>("store_key"), monthly_token);
    assert_eq!(chain.get::<_, String>("store"), "test_store");
    assert!(chain.get::<_, bool>("is_sandbox"));
    assert_eq!(
        chain.get::<_, Option<DateTime<Utc>>>("expires_date"),
        Some(ts("2025-12-30T12:00:00Z"))
    );

    let ledger = client
        .query_one(
            "select kind, revenue_usd, is_sandbox, price_amount from transactions \
             where project_id = $1 and store_transaction_id = $2",
            &[&"proj_receipts", &monthly_token],
        )
        .await
        .expect("transaction row");
    assert_eq!(ledger.get::<_, String>("kind"), "purchase");
    assert!((ledger.get::<_, f64>("revenue_usd") - 9.99).abs() < 1e-9);
    assert!(ledger.get::<_, bool>("is_sandbox"));
    assert_eq!(ledger.get::<_, Option<f64>>("price_amount"), Some(9.99));

    let event = client
        .query_one(
            "select type, environment, payload from events where customer_id = \
             (select id from customers where original_app_user_id = $1)",
            &[&"subscriber_one"],
        )
        .await
        .expect("event row");
    assert_eq!(event.get::<_, String>("type"), "INITIAL_PURCHASE");
    assert_eq!(event.get::<_, String>("environment"), "sandbox");
    let payload: Value = event.get("payload");
    assert_eq!(payload["api_version"], json!("1.0"));
    assert_eq!(payload["event"]["type"], json!("INITIAL_PURCHASE"));
    assert_eq!(payload["event"]["store"], json!("TEST_STORE"));
    assert_eq!(payload["event"]["environment"], json!("SANDBOX"));
    assert_eq!(payload["event"]["product_id"], json!("pro_monthly"));
    assert_eq!(payload["event"]["transaction_id"], json!(monthly_token));
    assert_eq!(payload["event"]["price"], json!(9.99));
    assert_eq!(payload["event"]["entitlement_ids"], json!(["pro"]));

    let attributes: Vec<(String, Option<String>, i64)> = client
        .query(
            "select key, value, updated_at_ms from customer_attributes where customer_id = \
             (select id from customers where original_app_user_id = $1) order by key",
            &[&"subscriber_one"],
        )
        .await
        .expect("attributes")
        .iter()
        .map(|row| (row.get("key"), row.get("value"), row.get("updated_at_ms")))
        .collect();
    assert_eq!(
        attributes,
        vec![
            (
                "$deviceVersion".to_owned(),
                Some("Pixel 8, android 15".to_owned()),
                1_796_040_000_500_i64
            ),
            (
                "$email".to_owned(),
                Some("one@example.com".to_owned()),
                1_796_040_000_500_i64
            ),
            (
                "plan_source".to_owned(),
                Some("paywall_v3".to_owned()),
                1_764_504_000_000_i64
            ),
        ]
    );

    // 4. A repeated receipt, and its is_restore form, record nothing new.
    for restore in [false, true] {
        let mut body = monthly.clone();
        if restore {
            body["is_restore"] = json!(true);
        }
        let (status, _, answer) =
            post(&router, "/v1/receipts", &public, Some(&body.to_string())).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            answer["purchased_products"],
            json!({ "pro_monthly": { "should_consume": false } })
        );
    }
    assert_eq!(
        count(
            &client,
            "select count(*) from subscriptions where store_key = $1",
            monthly_token
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from transactions where store_transaction_id = $1",
            monthly_token
        )
        .await,
        1,
        "the repeated receipt added no ledger row"
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from events where customer_id = \
             (select id from customers where original_app_user_id = $1)",
            "subscriber_one"
        )
        .await,
        1,
        "the repeated receipt added no event"
    );

    // 5. A consumable without a price: the catalog's Test Store price answers, and the alpha-3
    //    store country is stored as posted.
    let coins_token = "test_1764504600000_receipt-coins-1";
    let coins = json!({
        "app_user_id": "subscriber_one",
        "fetch_token": coins_token,
        "product_id": "coins_100",
        "store_country": "USA",
    });
    let (status, _, body) = post(&router, "/v1/receipts", &public, Some(&coins.to_string())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let purchases = &body["subscriber"]["non_subscriptions"]["coins_100"];
    assert_eq!(purchases.as_array().expect("array").len(), 1, "{body}");
    assert_eq!(purchases[0]["store"], json!("test_store"));
    assert_eq!(purchases[0]["is_sandbox"], json!(true));
    assert_eq!(purchases[0]["price"]["amount"], json!(1.99));
    assert_eq!(purchases[0]["price"]["currency"], json!("USD"));
    assert_eq!(
        body["purchased_products"],
        json!({ "coins_100": { "should_consume": true } })
    );
    let one_time = client
        .query_one(
            "select kind, product_identifier, is_sandbox, country_code from transactions \
             where store_transaction_id = $1",
            &[&coins_token],
        )
        .await
        .expect("one-time transaction");
    assert_eq!(one_time.get::<_, String>("kind"), "one_time");
    assert_eq!(one_time.get::<_, String>("product_identifier"), "coins_100");
    assert!(one_time.get::<_, bool>("is_sandbox"));
    assert_eq!(
        one_time.get::<_, Option<String>>("country_code").as_deref(),
        Some("USA")
    );
    let event_type: String = client
        .query_one(
            "select type from events where customer_id = \
             (select id from customers where original_app_user_id = $1) order by event_timestamp_ms desc, created_at desc limit 1",
            &[&"subscriber_one"],
        )
        .await
        .expect("event")
        .get(0);
    assert_eq!(event_type, "NON_RENEWING_PURCHASE");

    // 6. product_ids (array) and platform_product_ids both name the product.
    for (index, body) in [
        json!({
            "app_user_id": "subscriber_one",
            "fetch_token": "test_1764504700000_receipt-coins-2",
            "product_ids": ["coins_100"],
            "price": 1.99,
            "currency": "USD",
        }),
        json!({
            "app_user_id": "subscriber_one",
            "fetch_token": "test_1764504800000_receipt-coins-3",
            "platform_product_ids": [{ "product_id": "coins_100", "base_plan_id": null }],
        }),
    ]
    .into_iter()
    .enumerate()
    {
        let (status, _, answer) =
            post(&router, "/v1/receipts", &public, Some(&body.to_string())).await;
        assert_eq!(status, StatusCode::OK, "{index}: {answer}");
        assert_eq!(
            answer["purchased_products"]["coins_100"],
            json!({ "should_consume": true })
        );
    }
    assert_eq!(
        count(
            &client,
            "select count(*) from non_subscriptions where product_identifier = $1",
            "coins_100"
        )
        .await,
        3
    );

    // 7. A subscription without a body price takes the Test Store price of the store country's
    //    currency (FRA -> FR -> EUR), converted to USD at the purchase date's rate (no rates
    //    cached here, so the bundled ECB table, `fr_db::fx::usd_value`).
    let eur_token = "test_1764505000000_receipt-eur-1";
    let eur = json!({
        "app_user_id": "subscriber_eur",
        "fetch_token": eur_token,
        "product_id": "pro_monthly",
        "store_country": "FRA",
    });
    let (status, _, body) = post(&router, "/v1/receipts", &public, Some(&eur.to_string())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let subscription = &body["subscriber"]["subscriptions"]["pro_monthly"];
    assert_eq!(subscription["price"]["amount"], json!(8.99));
    assert_eq!(subscription["price"]["currency"], json!("EUR"));
    let eur_row = client
        .query_one(
            "select revenue_usd, country_code from transactions \
             where store_transaction_id = $1",
            &[&eur_token],
        )
        .await
        .expect("EUR transaction");
    let expected = fr_db::fx::usd_value(&client, 8.99, "EUR", ts("2025-11-30T12:16:40Z"), now)
        .await
        .expect("FX")
        .expect("a bundled EUR rate");
    assert!(expected > 8.99, "{expected}");
    assert_eq!(eur_row.get::<_, f64>("revenue_usd"), expected);
    assert_eq!(
        eur_row.get::<_, Option<String>>("country_code").as_deref(),
        Some("FRA")
    );

    // 8. Restore: another app user id posts the same token. Default transfer_behavior moves the
    //    chain and records a TRANSFER event; the ledger is not duplicated.
    let restore = json!({
        "app_user_id": "subscriber_restore",
        "fetch_token": monthly_token,
        "product_id": "pro_monthly",
        "price": 9.99,
        "currency": "USD",
        "store_country": "US",
        "is_restore": true,
    });
    let (status, _, body) =
        post(&router, "/v1/receipts", &public, Some(&restore.to_string())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["subscriber"]["original_app_user_id"],
        json!("subscriber_restore")
    );
    assert_eq!(
        body["subscriber"]["subscriptions"]["pro_monthly"]["store_transaction_id"],
        json!(monthly_token)
    );
    let owner: String = client
        .query_one(
            "select customer_id from subscriptions where store_key = $1",
            &[&monthly_token],
        )
        .await
        .expect("chain owner")
        .get(0);
    let expected_owner: String = client
        .query_one(
            "select id from customers where original_app_user_id = $1",
            &[&"subscriber_restore"],
        )
        .await
        .expect("restore customer")
        .get(0);
    assert_eq!(owner, expected_owner);
    let transfer_events: i64 = client
        .query_one(
            "select count(*) from events where customer_id = $1 and type = 'TRANSFER'",
            &[&expected_owner],
        )
        .await
        .expect("transfer event")
        .get(0);
    assert_eq!(transfer_events, 1);
    assert_eq!(
        count(
            &client,
            "select count(*) from transactions where store_transaction_id = $1",
            monthly_token
        )
        .await,
        1,
        "a restore does not duplicate the ledger"
    );

    // 9. A subscription product without a catalog price and without a body price is free.
    let free_body = json!({
        "app_user_id": "subscriber_free",
        "fetch_token": "test_1764506000000_receipt-free-1",
        "product_id": "legacy_yearly",
    });
    let (status, _, body) = post(
        &router,
        "/v1/receipts",
        &public,
        Some(&free_body.to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["subscriber"]["subscriptions"]["legacy_yearly"]["expires_date"],
        json!("2026-11-30T12:33:20Z")
    );
}
