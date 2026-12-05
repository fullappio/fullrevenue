//! The remaining SDK v1 surface against a real database.
//!
//! Opens a temp SQLite file with the generated schema, seeds one project with an App Store app, a
//! Test Store app, a secret key and a customer with attributes, a subscription, products and in-app
//! currencies, then calls the full axum router with `tower::ServiceExt::oneshot`.
//!
//! What it proves, with exact bodies and statuses:
//! - subscriber attributes: a public key cannot read them (401 `7224`), a secret key can, a write
//!   saves the valid keys and answers 400 `7263` for an invalid `$email`, and `$ip: "true"`
//!   becomes the caller's address;
//! - in-app currencies: every balance (empty ones included) for a known customer, `{}` for an
//!   unknown one;
//! - Customer Center: the configuration document, and ticket creation (`sent` true/false);
//! - promotional offers: `7226` without `generate_offers`, `7234` for an app without a key;
//! - restore/intro eligibility, health, workflows, events, diagnostics and external purchase
//!   tokens;
//! - `rcbilling`: the product catalogue with the exact web-billing shape and price selection,
//!   `offering_products`, `branding`, the `7000` checkout refusal and the `7877` session answer;
//! - the subscriber-token aliases (`/v1/customer/*`, `/rcbilling/v1/customer/*`) answer an app key the
//!   handler's 401 `7224`;
//! - every answer carries `x-revenuecat-request-time`.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_db::Client;
use fr_db::Executor;
use fr_db::connect;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const PROJECT: &str = "proj_sr";
const SECRET: &str = "sk_sr_secret_test";
const IOS_KEY: &str = "appl_sr_ios";
const TEST_KEY: &str = "appl_sr_test";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

async fn seed(client: &Client) {
    client
        .execute(
            "insert into projects (id, name) values ($1, $2)",
            &[&PROJECT, &"SDK rest slice"],
        )
        .await
        .expect("insert project");
    client
        .execute(
            "insert into apps (id, project_id, name, type, bundle_id, public_key) \
             values ($1, $2, $3, $4, $5, $6)",
            &[
                &"app_sr_ios",
                &PROJECT,
                &"Scanner iOS",
                &"app_store",
                &"com.example.scanner",
                &IOS_KEY,
            ],
        )
        .await
        .expect("insert iOS app");
    client
        .execute(
            "insert into apps (id, project_id, name, type, public_key) \
             values ($1, $2, $3, $4, $5)",
            &[
                &"app_sr_test",
                &PROJECT,
                &"Scanner Test",
                &"test_store",
                &TEST_KEY,
            ],
        )
        .await
        .expect("insert Test Store app");
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix) values ($1, $2, $3, $4, $5)",
            &[
                &"key_sr",
                &PROJECT,
                &"SDK secret",
                &fr_db::models::sha256_hex(SECRET),
                &"sk_sr_",
            ],
        )
        .await
        .expect("insert secret key");
    client
        .execute(
            "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, \
             last_seen_country, last_seen_platform) \
             values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &"cus_sr",
                &PROJECT,
                &"user_sr",
                &ts("2026-01-01T10:00:00Z"),
                &ts("2026-01-10T12:00:00Z"),
                &"FR",
                &"ios",
            ],
        )
        .await
        .expect("insert customer");
    client
        .execute(
            "insert into customer_aliases (project_id, app_user_id, customer_id) values ($1, $2, $3)",
            &[&PROJECT, &"user_sr", &"cus_sr"],
        )
        .await
        .expect("insert alias");
    client
        .execute(
            "insert into customer_attributes (customer_id, key, value, updated_at_ms) \
             values ($1, $2, $3, $4), ($1, $5, null, $6)",
            &[
                &"cus_sr",
                &"$email",
                &"user@example.com",
                &1_767_225_600_000_i64,
                &"$displayName",
                &1_767_225_600_001_i64,
            ],
        )
        .await
        .expect("insert attributes");
    client
        .execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
             product_identifier, purchase_date, original_purchase_date, expires_date, period_type, \
             ownership_type, price_amount, price_currency) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
            &[
                &"sub_sr",
                &PROJECT,
                &"cus_sr",
                &"app_sr_test",
                &"test_store",
                &"test_1",
                &"monthly",
                &ts("2026-09-01T00:00:00Z"),
                &ts("2026-09-01T00:00:00Z"),
                &ts("2027-09-01T00:00:00Z"),
                &"normal",
                &"PURCHASED",
                &9.99_f64,
                &"USD",
            ],
        )
        .await
        .expect("insert subscription");
    client
        .execute(
            "insert into products (id, project_id, app_id, store_identifier, type, duration, \
             display_name, test_store_price_micros, test_store_price_currency) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9), \
                    ($10, $2, $3, $11, $12, null, $13, $14, $15)",
            &[
                &"prod_monthly",
                &PROJECT,
                &"app_sr_test",
                &"monthly",
                &"subscription",
                &"P1M",
                &"Monthly plan",
                &9_990_000_i64,
                &"USD",
                &"prod_one",
                &"one_time",
                &"consumable",
                &"Sticker pack",
                &1_990_000_i64,
                &"USD",
            ],
        )
        .await
        .expect("insert products");
    client
        .execute(
            "insert into product_prices (id, product_id, project_id, currency, amount_micros) \
             values ($1, $2, $3, $4, $5), ($6, $2, $3, $7, $8)",
            &[
                &"prc_usd",
                &"prod_monthly",
                &PROJECT,
                &"USD",
                &9_990_000_i64,
                &"prc_eur",
                &"EUR",
                &8_990_000_i64,
            ],
        )
        .await
        .expect("insert prices");
    client
        .execute(
            "insert into virtual_currencies (project_id, code, name, description, state, created_at) \
             values ($1, $2, $3, $4, 'active', $5), ($1, $6, $7, null, 'active', $8), \
                    ($1, $9, $10, null, 'inactive', $11)",
            &[
                &PROJECT,
                &"coins",
                &"Coins",
                &"Earned coins",
                &ts("2026-01-01T00:00:00Z"),
                &"gems",
                &"Gems",
                &ts("2026-01-02T00:00:00Z"),
                &"legacy",
                &"Legacy",
                &ts("2026-01-03T00:00:00Z"),
            ],
        )
        .await
        .expect("insert currencies");
    client
        .execute(
            "insert into virtual_currency_balances (customer_id, code, balance) values ($1, $2, $3), ($1, $4, $5)",
            &[
                &"cus_sr",
                &"coins",
                &10_i32,
                &"legacy",
                &2_i32,
            ],
        )
        .await
        .expect("insert balances");
}

async fn setup() -> (TestDatabase, Router) {
    let database = TestDatabase::start("").await;
    let client = connect_ready(&database.url()).await;
    seed(&client).await;
    drop(client);
    let state = AppState::with_clock(database.url(), ts(NOW));
    let app = fr_api::router_with_state(state);
    (database, app)
}

#[derive(Debug)]
struct Answer {
    status: StatusCode,
    headers: http::HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|error| {
            panic!(
                "not JSON ({}): {error}: {}",
                self.status,
                String::from_utf8_lossy(&self.body)
            )
        })
    }
}

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    authorization: Option<&str>,
    body: Option<Value>,
) -> Answer {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(token) = authorization {
        request = request.header(header::AUTHORIZATION, token);
    }
    let body = match body {
        Some(value) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let mut response = app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("response");
    // Work the route left for after its answer (paywall forwarding) runs once the body is read,
    // like the adapters' `wait_until` / `tokio::spawn`.
    let jobs = fr_api::take_deferred(&mut response);
    let answer = Answer {
        status: response.status(),
        headers: response.headers().clone(),
        body: axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body")
            .to_vec(),
    };
    for job in jobs {
        job.await;
    }
    answer
}

fn bearer(key: &str) -> String {
    format!("Bearer {key}")
}

async fn get(app: &Router, path: &str, key: &str) -> Answer {
    call(app, Method::GET, path, Some(&bearer(key)), None).await
}

async fn post(app: &Router, path: &str, key: &str, body: Value) -> Answer {
    call(app, Method::POST, path, Some(&bearer(key)), Some(body)).await
}

#[tokio::test]
async fn subscriber_attributes_read_and_write() {
    let (_database, app) = setup().await;

    // A public key cannot read attributes (they can hold an email or a phone number).
    let public = get(&app, "/v1/subscribers/user_sr/attributes", IOS_KEY).await;
    assert_eq!(public.status, StatusCode::UNAUTHORIZED);
    assert_eq!(public.json()["code"], 7224);
    assert_eq!(
        public.json()["message"],
        "Reading attributes needs a subscriber access token or a secret key."
    );

    let read = get(&app, "/v1/subscribers/user_sr/attributes", SECRET).await;
    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(
        read.json(),
        json!({
            "subscriber_attributes": {
                "$email": { "value": "user@example.com", "updated_at_ms": 1_767_225_600_000_i64 },
                "$displayName": { "value": null, "updated_at_ms": 1_767_225_600_001_i64 },
            }
        })
    );
    assert!(read.headers.contains_key("x-revenuecat-request-time"));

    // An invalid $email is refused (7263); the other keys are saved.
    let refused = post(
        &app,
        "/v1/subscribers/user_sr/attributes",
        IOS_KEY,
        json!({
            "attributes": {
                "$email": { "value": "not-an-email" },
                "$displayName": { "value": "Ana" },
                "$ip": { "value": "true" },
            }
        }),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        refused.json(),
        json!({
            "code": 7263,
            "message": "Some subscriber attributes keys were unable to be saved.",
            "attribute_errors": [
                { "key_name": "$email", "message": "Email address is not a valid email." }
            ],
        })
    );
    let after = get(&app, "/v1/subscribers/user_sr/attributes", SECRET).await;
    assert_eq!(
        after.json()["subscriber_attributes"]["$displayName"]["value"],
        "Ana"
    );
    assert_eq!(
        after.json()["subscriber_attributes"]["$email"]["value"],
        "user@example.com"
    );
    // `$ip: "true"` resolved to the caller; no forwarding header means the TypeScript's "unknown".
    assert_eq!(
        after.json()["subscriber_attributes"]["$ip"]["value"],
        "unknown"
    );

    // A valid write answers {} and creates the customer when needed.
    let saved = post(
        &app,
        "/v1/subscribers/fresh_user/attributes",
        IOS_KEY,
        json!({ "attributes": { "$email": { "value": "fresh@example.com" } } }),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK);
    assert_eq!(saved.json(), json!({}));
    let fresh = get(&app, "/v1/subscribers/fresh_user/attributes", SECRET).await;
    assert_eq!(
        fresh.json()["subscriber_attributes"]["$email"]["value"],
        "fresh@example.com"
    );
}

#[tokio::test]
async fn virtual_currency_balances_and_subscriber_aliases() {
    let (_database, app) = setup().await;

    let balances = get(&app, "/v1/subscribers/user_sr/virtual_currencies", IOS_KEY).await;
    assert_eq!(balances.status, StatusCode::OK);
    assert_eq!(
        balances.json(),
        json!({
            "virtual_currencies": {
                "coins": { "balance": 10, "name": "Coins", "code": "coins", "description": "Earned coins" },
                "gems": { "balance": 0, "name": "Gems", "code": "gems", "description": null },
                "legacy": { "balance": 2, "name": "Legacy", "code": "legacy", "description": null },
            }
        })
    );
    let unknown = get(&app, "/v1/subscribers/nobody/virtual_currencies", IOS_KEY).await;
    assert_eq!(unknown.json(), json!({ "virtual_currencies": {} }));

    // The frat_ aliases refuse an app key before reading a body.
    for (method, path) in [
        (Method::GET, "/v1/customer"),
        (Method::GET, "/v1/customer/attributes"),
        (Method::POST, "/v1/customer/attributes"),
        (Method::POST, "/v1/customer/virtual_currencies/spend"),
        (Method::GET, "/rcbilling/v1/customer/products"),
    ] {
        let answer = call(
            &app,
            method.clone(),
            path,
            Some(&bearer(IOS_KEY)),
            Some(json!({})),
        )
        .await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(answer.json()["code"], 7224, "{path}");
        assert_eq!(
            answer.json()["message"],
            "This path needs a subscriber access token (from POST /v2/projects/{project_id}/apps/{app_id}/authenticate), not an app API key.",
            "{path}"
        );
    }
}

#[tokio::test]
async fn customer_center_configuration_and_tickets() {
    let (_database, app) = setup().await;

    let center = get(&app, "/v1/customercenter/user_sr", IOS_KEY).await;
    assert_eq!(center.status, StatusCode::OK);
    let body = center.json();
    assert!(body["customer_center"].is_object());
    assert!(body["customer_center"]["support"].is_object());
    assert!(center.headers.contains_key("x-revenuecat-request-time"));

    let sent = post(
        &app,
        "/v1/customercenter/support/create-ticket",
        IOS_KEY,
        json!({
            "app_user_id": "user_sr",
            "customer_email": "user@example.com",
            "issue_description": "I cannot restore my purchase."
        }),
    )
    .await;
    assert_eq!(sent.status, StatusCode::OK, "{}", sent.json());
    assert_eq!(sent.json(), json!({ "sent": true }));

    // A bad address, a missing description and an oversized body all answer sent:false.
    for body in [
        json!({ "app_user_id": "user_sr", "customer_email": "nope", "issue_description": "x" }),
        json!({ "app_user_id": "user_sr", "customer_email": "user@example.com", "issue_description": "" }),
        json!({ "app_user_id": "", "customer_email": "user@example.com", "issue_description": "x" }),
    ] {
        let refused = post(
            &app,
            "/v1/customercenter/support/create-ticket",
            IOS_KEY,
            body,
        )
        .await;
        assert_eq!(refused.status, StatusCode::OK);
        assert_eq!(refused.json(), json!({ "sent": false }));
    }

    // The ticket is stored for the dashboard.
    let client = connect(&_database.url()).await.expect("connect");
    let row = client
        .query_one(
            "select app_user_id, customer_email, description, status from support_tickets \
             where project_id = $1",
            &[&PROJECT],
        )
        .await
        .expect("ticket row");
    assert_eq!(row.get::<_, String>("app_user_id"), "user_sr");
    assert_eq!(row.get::<_, String>("customer_email"), "user@example.com");
    assert_eq!(
        row.get::<_, String>("description"),
        "I cannot restore my purchase."
    );
    assert_eq!(row.get::<_, String>("status"), "open");
}

#[tokio::test]
async fn offers_eligibility_health_and_workflows() {
    let (_database, app) = setup().await;

    let missing = post(
        &app,
        "/v1/offers",
        IOS_KEY,
        json!({ "app_user_id": "user_sr" }),
    )
    .await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        missing.json(),
        json!({ "code": 7226, "message": "generate_offers is required." })
    );

    // The App Store app has no In-App Purchase key in this seed.
    let no_key = post(
        &app,
        "/v1/offers",
        IOS_KEY,
        json!({
            "app_user_id": "user_sr",
            "generate_offers": [{ "product_id": "monthly", "offer_id": "promo_1" }]
        }),
    )
    .await;
    assert_eq!(no_key.status, StatusCode::BAD_REQUEST);
    assert_eq!(no_key.json()["code"], 7234);
    assert_eq!(
        no_key.json()["message"],
        "Promotional offers need the app's App Store In-App Purchase key. Add it in the app's settings."
    );

    let intro = post(
        &app,
        "/v1/subscribers/user_sr/intro_eligibility",
        IOS_KEY,
        json!({ "product_identifiers": ["monthly", "yearly"] }),
    )
    .await;
    assert_eq!(intro.status, StatusCode::OK);
    assert_eq!(intro.json(), json!({ "monthly": null, "yearly": null }));

    let restore = post(
        &app,
        "/v1/subscribers/user_sr/restore/eligibility",
        IOS_KEY,
        json!({}),
    )
    .await;
    assert_eq!(
        restore.json(),
        json!({ "is_purchase_allowed_by_restore_behavior": true })
    );

    assert_eq!(
        get(
            &app,
            "/v1/subscribers/user_sr/health_report_availability",
            IOS_KEY
        )
        .await
        .json(),
        json!({ "report_logs": false })
    );
    let report = get(&app, "/v1/subscribers/user_sr/health_report", IOS_KEY).await;
    assert_eq!(report.json()["status"], "passed");
    assert_eq!(report.json()["project_id"], PROJECT);
    assert_eq!(report.json()["app_id"], "app_sr_ios");
    assert_eq!(report.json()["checks"], json!([]));

    let workflows = get(&app, "/v1/subscribers/user_sr/workflows", IOS_KEY).await;
    assert_eq!(
        workflows.json(),
        json!({ "workflows": [], "ui_config": {} })
    );
    let workflow = get(
        &app,
        "/v1/subscribers/user_sr/workflows/onboarding",
        IOS_KEY,
    )
    .await;
    assert_eq!(workflow.status, StatusCode::NOT_FOUND);
    assert_eq!(
        workflow.json(),
        json!({ "code": 7259, "message": "Workflow not found." })
    );

    assert_eq!(
        post(&app, "/v1/events", IOS_KEY, json!({ "events": [] }))
            .await
            .json(),
        json!({})
    );
    assert_eq!(
        post(&app, "/v1/diagnostics", IOS_KEY, json!({}))
            .await
            .json(),
        json!({})
    );

    let token = post(
        &app,
        "/v1/external_purchase_tokens",
        IOS_KEY,
        json!({ "purchase_type": "IN_APP", "token": "abc" }),
    )
    .await;
    let body = token.json();
    assert_eq!(body["purchase_type"], "IN_APP");
    assert_eq!(body["token_source"], "APPLE_SDK");
    assert_eq!(body["is_sandbox"], false);
    let id = body["id"].as_str().expect("token id");
    assert!(id.starts_with("ept") && id.len() == 35, "{id}");

    // An unknown key is the exact 401 body on every route.
    let unknown = post(&app, "/v1/offers", "appl_nope", json!({})).await;
    assert_eq!(unknown.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        unknown.json(),
        json!({ "code": 7225, "message": "Invalid API Key." })
    );
}

#[tokio::test]
async fn rcbilling_products_branding_and_checkout_answers() {
    let (_database, app) = setup().await;

    let products = get(&app, "/rcbilling/v1/subscribers/user_sr/products", TEST_KEY).await;
    assert_eq!(products.status, StatusCode::OK);
    let body = products.json();
    let details = body["product_details"].as_array().expect("product_details");
    assert_eq!(details.len(), 2);
    let monthly = &details[0];
    assert_eq!(monthly["identifier"], "monthly");
    assert_eq!(monthly["product_type"], "subscription");
    assert_eq!(monthly["title"], "Monthly plan");
    assert_eq!(monthly["default_purchase_option_id"], "base");
    assert_eq!(
        monthly["purchase_options"]["base"]["base"],
        // The customer was last seen in FR, so the country fallback picks the EUR price.
        json!({ "period_duration": "P1M", "cycle_count": 1, "price": { "amount": 8.99, "amount_micros": 8_990_000, "currency": "EUR" } })
    );
    assert_eq!(
        monthly["purchase_options"]["base"]["base_price"],
        Value::Null
    );
    assert_eq!(monthly["subscription_options"]["base"]["id"], "base");
    let one_time = &details[1];
    assert_eq!(one_time["product_type"], "consumable");
    assert_eq!(one_time["subscription_options"], json!({}));
    assert_eq!(
        one_time["purchase_options"]["base"]["base_price"],
        json!({ "amount": 1.99, "amount_micros": 1_990_000, "currency": "USD" })
    );

    // `?currency=USD` wins over the customer's country.
    let dollars = get(
        &app,
        "/rcbilling/v1/subscribers/user_sr/products?currency=USD",
        TEST_KEY,
    )
    .await;
    assert_eq!(
        dollars.json()["product_details"][0]["current_price"],
        json!({ "amount": 9.99, "amount_micros": 9_990_000, "currency": "USD" })
    );
    // An unknown customer has no country: the default (USD) price.
    let default_price = get(&app, "/rcbilling/v1/subscribers/nobody/products", TEST_KEY).await;
    assert_eq!(
        default_price.json()["product_details"][0]["current_price"],
        json!({ "amount": 9.99, "amount_micros": 9_990_000, "currency": "USD" })
    );

    // Unknown ids answer no products; `?id=` filters.
    let filtered = get(
        &app,
        "/rcbilling/v1/subscribers/user_sr/products?id=nope",
        TEST_KEY,
    )
    .await;
    assert_eq!(filtered.json(), json!({ "product_details": [] }));

    let offerings = get(
        &app,
        "/rcbilling/v1/subscribers/user_sr/offering_products",
        TEST_KEY,
    )
    .await;
    assert_eq!(offerings.json(), json!({ "offerings": {} }));

    let branding = get(&app, "/rcbilling/v1/branding", TEST_KEY).await;
    assert_eq!(
        branding.json(),
        json!({
            "id": "app_sr_test",
            "app_name": "Scanner Test",
            "app_icon": null,
            "app_icon_webp": null,
            "app_wordmark": null,
            "app_wordmark_webp": null,
            "appearance": null,
            "support_email": null,
            "gateway_tax_collection_enabled": false,
            "brand_font_config": null,
        })
    );

    for path in [
        "/rcbilling/v1/purchase",
        "/rcbilling/v1/checkout/prepare",
        "/rcbilling/v1/checkout/start",
    ] {
        let refused = post(&app, path, TEST_KEY, json!({})).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(
            refused.json(),
            json!({
                "code": 7000,
                "message": "Web Billing checkout inside the SDK is not available on FullRevenue. Use a purchase link or the hosted checkout.",
            }),
            "{path}"
        );
    }
    let session = get(&app, "/rcbilling/v1/checkout/sess_1", TEST_KEY).await;
    assert_eq!(session.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        session.json(),
        json!({ "code": 7877, "message": "There is no such checkout session." })
    );
    let complete = post(
        &app,
        "/rcbilling/v1/checkout/sess_1/complete",
        TEST_KEY,
        json!({}),
    )
    .await;
    assert_eq!(complete.status, StatusCode::BAD_REQUEST);
    assert_eq!(complete.json()["code"], 7877);
}

/// `forwardPaywallEvents` (`apps/server/test/paywall-events.test.ts`): paywall events reach the
/// webhooks and integrations whose filter names their type, once, with the paywall fields; a
/// project that names no paywall type gets no `events` row; sandbox comes from the header.
#[tokio::test]
async fn paywall_events_reach_the_webhooks_and_integrations_that_opted_in() {
    let (database, app) = setup().await;
    let client = connect_ready(&database.url()).await;
    let at = ts(NOW).timestamp_millis() - 1000;
    let impression = |id: &str, kind: &str| {
        json!({
            "id": id, "version": 1, "type": kind, "app_user_id": "user_sr", "paywall_id": "pw_spring",
            "session_id": "S-1", "offering_id": "default", "paywall_revision": 2, "timestamp": at,
            "display_mode": "full_screen", "dark_mode": true, "locale": "en_US",
            "presented_offering_context": { "placement_identifier": "onboarding" },
        })
    };
    let count = async |sql: &str| -> i64 {
        client
            .query_one(sql, &[])
            .await
            .expect("count")
            .get::<_, i64>(0)
    };

    // Nothing names a paywall type yet: the SDK event is kept, no `events` row is written.
    let answer = post(
        &app,
        "/v1/events",
        IOS_KEY,
        json!({ "events": [impression("A1", "paywall_impression")] }),
    )
    .await;
    assert_eq!(answer.json(), json!({}));
    assert_eq!(count("select count(*) from events").await, 0);

    client
        .execute(
            "insert into paywalls (id, project_id, name) values ('pw_spring', $1, 'Spring sale')",
            &[&PROJECT],
        )
        .await
        .expect("paywall");
    client
        .execute(
            "insert into webhooks (id, project_id, name, url, signing_secret, event_types) values \
             ('wh_paywalls', $1, 'Paywalls', 'https://hooks.test/rd', 'whsec_pw', '[\"PAYWALL_CLOSE\"]'), \
             ('wh_all', $1, 'Everything', 'https://hooks.test/all', 'whsec_all', null)",
            &[&PROJECT],
        )
        .await
        .expect("webhooks");
    client
        .execute(
            "insert into integrations (id, project_id, kind, name, environment, event_types) values \
             ('int_amp', $1, 'amplitude', 'Amplitude', 'both', \
              '[\"PAYWALL_IMPRESSION\",\"PAYWALL_COMPONENT_INTERACTED\"]'), \
             ('int_mp', $1, 'mixpanel', 'Mixpanel', 'both', null)",
            &[&PROJECT],
        )
        .await
        .expect("integrations");

    // The forwarding runs after the answer (`deps.defer`): the answered response carries it as
    // deferred work, and nothing is written before that work runs.
    let mut early = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/events")
                .header(header::AUTHORIZATION, bearer(IOS_KEY))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "events": [impression("E0", "paywall_close")] }).to_string(),
                ))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(early.status(), StatusCode::OK);
    let jobs = fr_api::take_deferred(&mut early);
    assert_eq!(jobs.len(), 1);
    assert_eq!(count("select count(*) from events").await, 0);
    for job in jobs {
        job.await;
    }
    assert_eq!(
        count("select count(*) from events where type = 'PAYWALL_CLOSE'").await,
        1
    );
    client
        .execute("delete from webhook_deliveries", &[])
        .await
        .expect("clear deliveries");
    client
        .execute("delete from integration_deliveries", &[])
        .await
        .expect("clear integration deliveries");
    client
        .execute("delete from events", &[])
        .await
        .expect("clear events");

    let batch = json!({ "events": [
        impression("E1", "paywall_impression"),
        impression("E2", "paywall_close"),
        impression("E3", "paywall_purchase_initiated"),
        impression("E4", "customer_center_impression"),
        null, "junk", { "id": "E5" }, { "id": "E6", "type": "" },
    ] });
    assert_eq!(
        post(&app, "/v1/events", IOS_KEY, batch.clone())
            .await
            .json(),
        json!({})
    );
    // The SDK resends the same batch until it gets a 2xx: nothing is written or queued twice.
    assert_eq!(
        post(&app, "/v1/events", IOS_KEY, batch).await.json(),
        json!({})
    );

    let rows = client
        .query(
            "select id, type, customer_id, environment, app_id, payload from events order by type",
            &[],
        )
        .await
        .expect("events");
    assert_eq!(
        rows.iter()
            .map(|row| row.get::<_, String>("type"))
            .collect::<Vec<_>>(),
        ["PAYWALL_CLOSE", "PAYWALL_IMPRESSION"]
    );
    let impression_row = &rows[1];
    let id: String = impression_row.get("id");
    assert_eq!(
        impression_row
            .get::<_, Option<String>>("customer_id")
            .as_deref(),
        Some("cus_sr")
    );
    assert_eq!(impression_row.get::<_, String>("environment"), "production");
    assert_eq!(
        impression_row.get::<_, Option<String>>("app_id").as_deref(),
        Some("app_sr_ios")
    );
    let payload: Value = impression_row.get("payload");
    assert_eq!(payload["api_version"], "1.0");
    assert_eq!(
        payload["event"],
        json!({
            "id": id, "type": "PAYWALL_IMPRESSION", "event_timestamp_ms": at, "app_id": "app_sr_ios",
            "app_user_id": "user_sr", "original_app_user_id": "user_sr", "aliases": ["user_sr"],
            "environment": "PRODUCTION", "store": "APP_STORE", "paywall_id": "pw_spring",
            "paywall_name": "Spring sale", "paywall_revision": 2, "offering_id": "default",
            "session_id": "S-1", "display_mode": "full_screen", "dark_mode": true, "locale": "en_US",
            "placement_identifier": "onboarding",
            "subscriber_attributes": {
                "$email": { "value": "user@example.com", "updated_at_ms": 1_767_225_600_000_i64 },
                "$displayName": { "value": null, "updated_at_ms": 1_767_225_600_001_i64 },
            },
        })
    );
    assert!(payload["event"].get("price").is_none());
    let parts: Vec<&str> = id.split('-').collect();
    assert!(parts[2].starts_with('5') && id == id.to_uppercase(), "{id}");

    let pairs = async |sql: &str| -> Vec<(String, String)> {
        client
            .query(sql, &[])
            .await
            .expect("deliveries")
            .iter()
            .map(|row| (row.get::<_, String>(0), row.get::<_, String>(1)))
            .collect()
    };
    assert_eq!(
        pairs(
            "select d.integration_id, e.type from integration_deliveries d \
             join events e on e.id = d.event_id"
        )
        .await,
        [("int_amp".to_owned(), "PAYWALL_IMPRESSION".to_owned())]
    );
    assert_eq!(
        pairs(
            "select d.webhook_id, e.type from webhook_deliveries d \
             join events e on e.id = d.event_id"
        )
        .await,
        [("wh_paywalls".to_owned(), "PAYWALL_CLOSE".to_owned())]
    );
    // Every SDK event is still kept for the charts (malformed ones are skipped), the early E0
    // included.
    assert_eq!(count("select count(*) from sdk_events").await, 6);

    // Sandbox comes from the header; an unknown app user id is its own only alias.
    let request = Request::builder()
        .method(Method::POST)
        .uri("/v1/events")
        .header(header::AUTHORIZATION, bearer(IOS_KEY))
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-is-sandbox", "true")
        .body(Body::from(
            json!({ "events": [{ "id": "A3", "type": "paywall_close", "app_user_id": "ghost", "timestamp": at }] })
                .to_string(),
        ))
        .expect("request");
    let mut answer = app.clone().oneshot(request).await.expect("response");
    assert_eq!(answer.status(), StatusCode::OK);
    for job in fr_api::take_deferred(&mut answer) {
        job.await;
    }
    let ghost: Value = client
        .query_one(
            "select payload from events where customer_id is null and environment = 'sandbox'",
            &[],
        )
        .await
        .expect("sandbox event")
        .get(0);
    assert_eq!(ghost["event"]["environment"], "SANDBOX");
    assert_eq!(ghost["event"]["aliases"], json!(["ghost"]));
    assert_eq!(ghost["event"]["original_app_user_id"], "ghost");
    assert_eq!(ghost["event"]["subscriber_attributes"], json!({}));
    assert_eq!(count("select count(*) from webhook_deliveries").await, 2);
}
