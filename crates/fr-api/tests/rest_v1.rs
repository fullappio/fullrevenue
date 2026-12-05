//! The secret-key REST API v1 subscriber actions, the SDK event batch and the remote
//! configuration, against a real database.
//!
//! Opens a temp SQLite file with the generated schema, seeds one project with an App Store app, a
//! Test Store app, a secret key, a customer with a subscription and one-time purchase, an
//! entitlement, an offering with a published paywall and an Amazon-style app, then calls the full
//! axum router with `tower::ServiceExt::oneshot`.
//!
//! What it proves, with exact bodies and statuses:
//! - every REST v1 route needs a secret key: a public key is 403 `7225` "This endpoint requires a
//!   secret API key.", an unknown key 401 `7225`;
//! - `DELETE /v1/subscribers/{id}` removes the customer (and its aliases) and answers the id;
//! - the promotional grant takes `end_time_ms` or the deprecated `duration`, names the entitlement
//!   on the chain, refuses the past and an unknown entitlement, and is idempotent within 2 hours;
//!   `revoke_promotionals` expires the chain now;
//! - the offering override is set by id or lookup key and cleared again;
//! - the store actions answer 7259 (no such subscription), 7000 (not for this store) and 7101 (the
//!   app cannot reach the store) with the TypeScript's messages;
//! - `POST /v1/events` stores the batch once (duplicate ids collapse), resolves the customer and
//!   falls back to the request time for a bad timestamp;
//! - `POST /v1/config/app` builds the RC Container with `ui_config` and the published paywall's
//!   workflow, answers 204 when the SDK's manifest is current, and `GET /v1/config/app` is 204.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_api::{AppleFuture, AppleGateway};
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const PROJECT: &str = "proj_rv1";
const SECRET: &str = "sk_rv1_secret_test";
const IOS_KEY: &str = "appl_rv1_ios";
const TEST_KEY: &str = "appl_rv1_test";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

async fn seed(client: &Client) {
    client
        .execute(
            "insert into projects (id, name) values ($1, $2)",
            &[&PROJECT, &"REST v1 slice"],
        )
        .await
        .expect("insert project");
    client
        .execute(
            "insert into apps (id, project_id, name, type, bundle_id, public_key) \
             values ($1, $2, $3, $4, $5, $6)",
            &[
                &"app_rv1_ios",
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
                &"app_rv1_test",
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
                &"key_rv1",
                &PROJECT,
                &"REST v1 secret",
                &fr_db::models::sha256_hex(SECRET),
                &"sk_rv1_",
            ],
        )
        .await
        .expect("insert secret key");
    client
        .execute(
            "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) \
             values ($1, $2, $3, $4, $5)",
            &[
                &"cus_rv1",
                &PROJECT,
                &"user_rv1",
                &ts("2026-01-01T10:00:00Z"),
                &ts("2026-01-10T12:00:00Z"),
            ],
        )
        .await
        .expect("insert customer");
    client
        .execute(
            "insert into customer_aliases (project_id, app_user_id, customer_id) values ($1, $2, $3)",
            &[&PROJECT, &"user_rv1", &"cus_rv1"],
        )
        .await
        .expect("insert alias");
    client
        .execute(
            "insert into entitlements (id, project_id, lookup_key, display_name) \
             values ($1, $2, $3, $4)",
            &[&"ent_pro", &PROJECT, &"pro", &"Pro"],
        )
        .await
        .expect("insert entitlement");
    // A Test Store subscription for the customer (revoke/refund are not for it).
    client
        .execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
             product_identifier, purchase_date, original_purchase_date, expires_date, period_type, \
             ownership_type, price_amount, price_currency) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
            &[
                &"sub_rv1_test",
                &PROJECT,
                &"cus_rv1",
                &"app_rv1_test",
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
        .expect("insert Test Store subscription");
    // An App Store chain for the customer, with its transaction ids.
    client
        .execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
             product_identifier, purchase_date, original_purchase_date, expires_date, period_type, \
             ownership_type, store_transaction_id, original_transaction_id) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
            &[
                &"sub_rv1_ios",
                &PROJECT,
                &"cus_rv1",
                &"app_rv1_ios",
                &"app_store",
                &"2000000001",
                &"pro.monthly",
                &ts("2026-08-01T00:00:00Z"),
                &ts("2026-08-01T00:00:00Z"),
                &ts("2026-10-01T00:00:00Z"),
                &"normal",
                &"PURCHASED",
                &"2000000009",
                &"2000000001",
            ],
        )
        .await
        .expect("insert App Store subscription");
    client
        .execute(
            "insert into non_subscriptions (id, project_id, customer_id, app_id, store, \
             product_identifier, store_transaction_id, is_consumable, purchase_date) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            &[
                &"non_rv1",
                &PROJECT,
                &"cus_rv1",
                &"app_rv1_test",
                &"test_store",
                &"one_time",
                &"test_ot_1",
                &true,
                &ts("2026-08-15T00:00:00Z"),
            ],
        )
        .await
        .expect("insert one-time purchase");
    // An active offering with a published paywall, for the remote configuration.
    client
        .execute(
            "insert into offerings (id, project_id, lookup_key, display_name, is_current, state) \
             values ($1, $2, $3, $4, true, 'active')",
            &[&"off_default", &PROJECT, &"default", &"Default"],
        )
        .await
        .expect("insert offering");
    client
        .execute(
            "insert into paywalls (id, project_id, name, offering_id, automatically_scale_font_size, \
             revision, published, published_at) \
             values ($1, $2, $3, $4, false, 3, $5, $6)",
            &[
                &"pw_rv1",
                &PROJECT,
                &"Launch paywall",
                &"off_default",
                &json!({
                    "revision": 3,
                    "default_locale": "en_US",
                    "components_config": { "stack": { "type": "stack", "components": [] } },
                    "components_localizations": { "fr_FR": { "monthly": "Mensuel" } },
                    "automatically_scale_font_size": false,
                }),
                &ts("2026-08-01T00:00:00Z"),
            ],
        )
        .await
        .expect("insert paywall");
}

async fn setup() -> (TestDatabase, Router) {
    let (database, state) = setup_state().await;
    let app = fr_api::router_with_state(state);
    (database, app)
}

async fn setup_state() -> (TestDatabase, AppState) {
    let database = TestDatabase::start("").await;
    let client = connect_ready(&database.url()).await;
    seed(&client).await;
    drop(client);
    let state = AppState::with_clock(database.url(), ts(NOW));
    (database, state)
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
    let response = app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("response");
    Answer {
        status: response.status(),
        headers: response.headers().clone(),
        body: axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body")
            .to_vec(),
    }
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

async fn delete(app: &Router, path: &str, key: &str) -> Answer {
    call(app, Method::DELETE, path, Some(&bearer(key)), None).await
}

fn database_url(database: &TestDatabase) -> String {
    database.url()
}

#[tokio::test]
async fn rest_v1_requires_a_secret_key() {
    let (_database, app) = setup().await;
    for (method, path) in [
        (Method::DELETE, "/v1/subscribers/user_rv1"),
        (
            Method::POST,
            "/v1/subscribers/user_rv1/entitlements/pro/promotional",
        ),
        (
            Method::POST,
            "/v1/subscribers/user_rv1/entitlements/pro/revoke_promotionals",
        ),
        (
            Method::POST,
            "/v1/subscribers/user_rv1/offerings/default/override",
        ),
        (
            Method::POST,
            "/v1/subscribers/user_rv1/subscriptions/monthly/revoke",
        ),
        (
            Method::POST,
            "/v1/subscribers/user_rv1/transactions/test_ot_1/refund",
        ),
    ] {
        let body = if method == Method::DELETE {
            None
        } else {
            Some(json!({ "duration": "monthly" }))
        };
        // A public key is refused before the body or the subscriber is read.
        let public = call(
            &app,
            method.clone(),
            path,
            Some(&bearer(IOS_KEY)),
            body.clone(),
        )
        .await;
        assert_eq!(public.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(
            public.json(),
            json!({
                "code": 7225,
                "message": "This endpoint requires a secret API key.",
            }),
            "{path}"
        );
        // An unknown key is the SDK's invalid API key.
        let unknown = call(&app, method.clone(), path, Some(&bearer("sk_nope")), body).await;
        assert_eq!(unknown.status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(unknown.json()["code"], 7225, "{path}");
    }
}

#[tokio::test]
async fn promotional_grant_and_revoke() {
    let (database, app) = setup().await;

    // An unknown entitlement is 404, with the TypeScript's message.
    let missing = post(
        &app,
        "/v1/subscribers/user_rv1/entitlements/gold/promotional",
        SECRET,
        json!({ "duration": "monthly" }),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json()["code"], 7259);
    assert_eq!(missing.json()["message"], "Entitlement gold not found.");

    // Neither end_time_ms nor duration: 400 7000.
    let absent = post(
        &app,
        "/v1/subscribers/user_rv1/entitlements/pro/promotional",
        SECRET,
        json!({}),
    )
    .await;
    assert_eq!(absent.status, StatusCode::BAD_REQUEST);
    assert_eq!(absent.json()["code"], 7000);
    assert_eq!(
        absent.json()["message"],
        "end_time_ms or duration is required."
    );

    // A past end_time_ms is refused.
    let past = post(
        &app,
        "/v1/subscribers/user_rv1/entitlements/pro/promotional",
        SECRET,
        json!({ "end_time_ms": 1_700_000_000_000_i64 }),
    )
    .await;
    assert_eq!(past.status, StatusCode::BAD_REQUEST);
    assert_eq!(past.json()["code"], 7000);
    assert_eq!(past.json()["message"], "end_time_ms must be in the future.");

    // `monthly` grants one month from now: the customer info lists the entitlement.
    let granted = post(
        &app,
        "/v1/subscribers/user_rv1/entitlements/pro/promotional",
        SECRET,
        json!({ "duration": "monthly" }),
    )
    .await;
    assert_eq!(granted.status, StatusCode::OK);
    let body = granted.json();
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["product_identifier"],
        "rc_promo_pro_monthly"
    );
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["expires_date"],
        "2026-10-01T12:00:00Z"
    );
    assert!(granted.headers.contains_key("x-revenuecat-request-time"));

    // A second grant within 2 hours of the same expiry is the same grant.
    let again = post(
        &app,
        "/v1/subscribers/user_rv1/entitlements/pro/promotional",
        SECRET,
        json!({ "duration": "monthly" }),
    )
    .await;
    assert_eq!(again.status, StatusCode::OK);

    let client = connect_ready(&database_url(&database)).await;
    let rows = client
        .query(
            "select product_identifier, expires_date from subscriptions \
             where customer_id = 'cus_rv1' and store = 'promotional'",
            &[],
        )
        .await
        .expect("read promotional chains");
    assert_eq!(rows.len(), 1, "the duplicate grant added no chain");
    let expires: DateTime<Utc> = rows[0].get("expires_date");
    assert_eq!(expires, ts("2026-10-01T12:00:00Z"));
    assert_eq!(
        rows[0].get::<_, String>("product_identifier"),
        "rc_promo_pro_monthly"
    );

    // `lifetime` has no expiry at all.
    let lifetime = post(
        &app,
        "/v1/subscribers/user_rv1/entitlements/pro/promotional",
        SECRET,
        json!({ "duration": "lifetime" }),
    )
    .await;
    assert_eq!(lifetime.status, StatusCode::OK);
    let rows = client
        .query(
            "select expires_date from subscriptions \
             where customer_id = 'cus_rv1' and store = 'promotional' \
               and product_identifier = 'rc_promo_pro_lifetime'",
            &[],
        )
        .await
        .expect("read the lifetime grant");
    assert_eq!(rows.len(), 1);
    assert!(
        rows[0]
            .get::<_, Option<DateTime<Utc>>>("expires_date")
            .is_none()
    );

    // revoke_promotionals expires both chains now: the entitlement is gone.
    let revoked = post(
        &app,
        "/v1/subscribers/user_rv1/entitlements/pro/revoke_promotionals",
        SECRET,
        json!({}),
    )
    .await;
    assert_eq!(revoked.status, StatusCode::OK);
    // The entitlement stays listed (every entitlement a purchase ever unlocked is), expired now:
    // the SDK compares `expires_date` with the request date and sees it inactive.
    assert_eq!(
        revoked.json()["subscriber"]["entitlements"]["pro"]["expires_date"],
        NOW
    );
    let live = client
        .query_one(
            "select count(*)::bigint as n from subscriptions \
             where customer_id = 'cus_rv1' and store = 'promotional' \
               and (expires_date is null or expires_date > $1)",
            &[&ts(NOW)],
        )
        .await
        .expect("count live promotional chains");
    assert_eq!(live.get::<_, i64>("n"), 0);

    // The promotional chain goes through the purchase pipeline (`applyPurchases`): each grant
    // records INITIAL_PURCHASE (no `app_id`, PROMOTIONAL store, price 0) and a zero ledger row;
    // each revocation records EXPIRATION.
    let events = client
        .query(
            "select type, app_id, payload from events where customer_id = 'cus_rv1'              order by event_timestamp_ms, created_at",
            &[],
        )
        .await
        .expect("read events");
    let types: Vec<String> = events.iter().map(|row| row.get("type")).collect();
    assert_eq!(
        types,
        [
            "INITIAL_PURCHASE",
            "INITIAL_PURCHASE",
            "EXPIRATION",
            "EXPIRATION"
        ]
    );
    let first: Value = events[0].get("payload");
    assert!(events[0].get::<_, Option<String>>("app_id").is_none());
    assert!(first["event"].get("app_id").is_none(), "{first}");
    assert_eq!(first["event"]["store"], "PROMOTIONAL");
    assert_eq!(first["event"]["period_type"], "PROMOTIONAL");
    assert_eq!(first["event"]["product_id"], "rc_promo_pro_monthly");
    // A grant has no price (`money(null)`), and its commission is 0.
    assert_eq!(first["event"]["price"], Value::Null);
    assert_eq!(first["event"]["commission_percentage"], json!(0));
    let ledger = client
        .query(
            "select kind, revenue_usd, app_id from transactions where customer_id = 'cus_rv1'              and store = 'promotional' order by purchased_at",
            &[],
        )
        .await
        .expect("read the ledger");
    assert_eq!(ledger.len(), 2);
    for row in &ledger {
        assert_eq!(row.get::<_, String>("kind"), "purchase");
        assert_eq!(row.get::<_, f64>("revenue_usd"), 0.0);
        assert!(row.get::<_, Option<String>>("app_id").is_none());
    }

    // A subscriber that does not exist is 404 "Subscriber not found.".
    let unknown = post(
        &app,
        "/v1/subscribers/nobody/entitlements/pro/revoke_promotionals",
        SECRET,
        json!({}),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown.json()["message"], "Subscriber not found.");
}

#[tokio::test]
async fn offering_override_and_delete_subscriber() {
    let (database, app) = setup().await;
    let client = connect_ready(&database_url(&database)).await;

    // Unknown offering: 404.
    let missing = post(
        &app,
        "/v1/subscribers/user_rv1/offerings/nope/override",
        SECRET,
        json!({}),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json()["message"], "Offering not found.");

    // By lookup key.
    let set = post(
        &app,
        "/v1/subscribers/user_rv1/offerings/default/override",
        SECRET,
        json!({}),
    )
    .await;
    assert_eq!(set.status, StatusCode::OK);
    let override_id: Option<String> = client
        .query_one(
            "select offering_override_id from customers where id = 'cus_rv1'",
            &[],
        )
        .await
        .expect("read override")
        .get(0);
    assert_eq!(override_id.as_deref(), Some("off_default"));

    // By id too.
    let by_id = post(
        &app,
        "/v1/subscribers/user_rv1/offerings/off_default/override",
        SECRET,
        json!({}),
    )
    .await;
    assert_eq!(by_id.status, StatusCode::OK);

    // DELETE clears it.
    let cleared = delete(&app, "/v1/subscribers/user_rv1/offerings/override", SECRET).await;
    assert_eq!(cleared.status, StatusCode::OK);
    let override_id: Option<String> = client
        .query_one(
            "select offering_override_id from customers where id = 'cus_rv1'",
            &[],
        )
        .await
        .expect("read override")
        .get(0);
    assert_eq!(override_id, None);

    // An unknown subscriber cannot be cleared (404), and the delete answers the app user id.
    let unknown = delete(&app, "/v1/subscribers/nobody/offerings/override", SECRET).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);

    let deleted = delete(&app, "/v1/subscribers/user_rv1", SECRET).await;
    assert_eq!(deleted.status, StatusCode::OK);
    assert_eq!(deleted.json(), json!({ "app_user_id": "user_rv1" }));
    let remaining = client
        .query_one("select count(*)::bigint as n from customers", &[])
        .await
        .expect("count customers");
    assert_eq!(remaining.get::<_, i64>("n"), 0);
    let aliases = client
        .query_one("select count(*)::bigint as n from customer_aliases", &[])
        .await
        .expect("count aliases");
    assert_eq!(aliases.get::<_, i64>("n"), 0);

    let again = delete(&app, "/v1/subscribers/user_rv1", SECRET).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    assert_eq!(again.json()["message"], "Subscriber not found.");
}

#[tokio::test]
async fn store_actions_answer_the_backend_codes() {
    let (_database, app) = setup().await;

    // No subscription for that product: 404 7259.
    let missing = post(
        &app,
        "/v1/subscribers/user_rv1/subscriptions/nope/revoke",
        SECRET,
        json!({}),
    )
    .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.json()["code"], 7259);
    assert_eq!(
        missing.json()["message"],
        "The customer has no subscription to nope."
    );

    // A Test Store subscription cannot be revoked: 400 7000.
    let unsupported = post(
        &app,
        "/v1/subscribers/user_rv1/subscriptions/monthly/revoke",
        SECRET,
        json!({}),
    )
    .await;
    assert_eq!(unsupported.status, StatusCode::BAD_REQUEST);
    assert_eq!(unsupported.json()["code"], 7000);
    assert_eq!(
        unsupported.json()["message"],
        "Refunding and revoking a subscription is not supported for Test Store purchases. It works for Google Play and Galaxy Store subscriptions."
    );

    // Deferring is Google Play only.
    let defer = post(
        &app,
        "/v1/subscribers/user_rv1/subscriptions/monthly/defer",
        SECRET,
        json!({ "extend_by_days": 3 }),
    )
    .await;
    assert_eq!(defer.status, StatusCode::BAD_REQUEST);
    assert_eq!(defer.json()["code"], 7000);
    assert_eq!(
        defer.json()["message"],
        "Deferring is only supported for Google Play subscriptions. Use extend for App Store subscriptions."
    );

    // Cancelling by transaction: the App Store chain is not cancellable here.
    let cancel = post(
        &app,
        "/v1/subscribers/user_rv1/subscriptions/2000000009/cancel",
        SECRET,
        json!({}),
    )
    .await;
    assert_eq!(cancel.status, StatusCode::BAD_REQUEST);
    assert_eq!(cancel.json()["code"], 7000);
    assert_eq!(
        cancel.json()["message"],
        "Cancelling a subscription is not supported for App Store purchases. It works for Google Play and Galaxy Store subscriptions."
    );

    // An unknown transaction is 404 7259.
    let unknown = post(
        &app,
        "/v1/subscribers/user_rv1/subscriptions/does-not-exist/cancel",
        SECRET,
        json!({}),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(
        unknown.json()["message"],
        "The customer has no subscription with transaction does-not-exist."
    );

    // Extending an App Store chain is validated before the store is called: 7226.
    let bad_days = post(
        &app,
        "/v1/subscribers/user_rv1/subscriptions/2000000001/extend",
        SECRET,
        json!({ "extend_by_days": 200, "extend_reason_code": 1 }),
    )
    .await;
    assert_eq!(bad_days.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_days.json()["code"], 7226);
    assert_eq!(
        bad_days.json()["message"],
        "extend_by_days must be a whole number from 1 to 90 for App Store subscriptions."
    );

    let bad_reason = post(
        &app,
        "/v1/subscribers/user_rv1/subscriptions/2000000001/extend",
        SECRET,
        json!({ "extend_by_days": 7 }),
    )
    .await;
    assert_eq!(bad_reason.status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_reason.json()["code"], 7226);
    assert_eq!(
        bad_reason.json()["message"],
        "extend_reason_code (0 to 3) is required for App Store subscriptions."
    );

    // The app has no In-App Purchase key: the Extend a Subscription Renewal Date call cannot be
    // made, which is the TypeScript's "unavailable" (503 7101), never a 4xx that would hide a
    // retryable problem.
    let no_key = post(
        &app,
        "/v1/subscribers/user_rv1/subscriptions/2000000001/extend",
        SECRET,
        json!({ "extend_by_days": 7, "extend_reason_code": 1 }),
    )
    .await;
    assert_eq!(no_key.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(no_key.json()["code"], 7101);
    assert_eq!(
        no_key.json()["message"],
        "Extending App Store subscriptions needs the app's in-app purchase key. Add it in the app's settings."
    );

    // Extending a Test Store chain is not an App Store action.
    let test_extend = post(
        &app,
        "/v1/subscribers/user_rv1/subscriptions/test_1/extend",
        SECRET,
        json!({ "extend_by_days": 7, "extend_reason_code": 1 }),
    )
    .await;
    assert_eq!(test_extend.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        test_extend.json()["message"],
        "Extending a subscription is not supported for Test Store purchases. It works for App Store and Google Play subscriptions."
    );

    // Refunding a Test Store one-time purchase is not a store action.
    let refund = post(
        &app,
        "/v1/subscribers/user_rv1/transactions/test_ot_1/refund",
        SECRET,
        json!({}),
    )
    .await;
    assert_eq!(refund.status, StatusCode::BAD_REQUEST);
    assert_eq!(refund.json()["code"], 7000);
    assert_eq!(
        refund.json()["message"],
        "Refunding a transaction is not supported for Test Store purchases. It works for Google Play and Galaxy Store subscriptions; App Store refunds go through Apple."
    );

    // An unknown transaction is 404 for refunds too.
    let unknown_refund = post(
        &app,
        "/v1/subscribers/user_rv1/transactions/nope/refund",
        SECRET,
        json!({}),
    )
    .await;
    assert_eq!(unknown_refund.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn sdk_events_are_stored_once() {
    let (database, app) = setup().await;
    let batch = json!({
        "events": [
            {
                "id": "evt_1",
                "type": "paywall_impression",
                "app_user_id": "user_rv1",
                "timestamp_ms": 1_788_000_000_000_i64,
                "paywall_id": "pw_rv1",
            },
            {
                "id": "evt_1",
                "type": "paywall_close",
                "app_user_id": "user_rv1",
                "timestamp_ms": 1_788_000_000_000_i64,
            },
            { "id": "evt_no_type" },
            {
                "id": "evt_old_clock",
                "type": "rc_ads_ad_displayed",
                "app_user_id": "user_rv1",
                "timestamp": 1,
            },
        ]
    });
    let accepted = post(&app, "/v1/events", IOS_KEY, batch).await;
    assert_eq!(accepted.status, StatusCode::OK);
    assert_eq!(accepted.json(), json!({}));

    let client = connect_ready(&database_url(&database)).await;
    let rows = client
        .query(
            "select id, type, customer_id, app_user_id, occurred_at, is_sandbox, payload, app_id \
             from sdk_events order by id",
            &[],
        )
        .await
        .expect("read sdk events");
    // Two rows: the duplicate id collapsed, the event without a type was skipped.
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].get::<_, String>("id"), "evt_1");
    assert_eq!(rows[0].get::<_, String>("type"), "paywall_impression");
    assert_eq!(
        rows[0].get::<_, Option<String>>("customer_id").as_deref(),
        Some("cus_rv1")
    );
    assert_eq!(
        rows[0].get::<_, Option<String>>("app_user_id").as_deref(),
        Some("user_rv1")
    );
    let occurred: DateTime<Utc> = rows[0].get("occurred_at");
    assert_eq!(occurred, ts("2026-08-29T10:40:00Z"));
    assert!(!rows[0].get::<_, bool>("is_sandbox"));
    let payload: Value = rows[0].get("payload");
    assert_eq!(payload["paywall_id"], "pw_rv1");
    // A bad timestamp falls back to the request time.
    assert_eq!(rows[1].get::<_, String>("id"), "evt_old_clock");
    let occurred: DateTime<Utc> = rows[1].get("occurred_at");
    assert_eq!(occurred, ts(NOW));

    // The same batch again stores nothing new.
    let again = post(
        &app,
        "/v1/events",
        IOS_KEY,
        json!({ "events": [{ "id": "evt_1", "type": "paywall_impression" }] }),
    )
    .await;
    assert_eq!(again.status, StatusCode::OK);
    let count = client
        .query_one("select count(*)::bigint as n from sdk_events", &[])
        .await
        .expect("count events");
    assert_eq!(count.get::<_, i64>("n"), 2);

    // A body that is not an events batch is accepted (the SDK never resends), and an unknown key is
    // still 401.
    let junk = post(&app, "/v1/events", IOS_KEY, json!({ "nope": true })).await;
    assert_eq!(junk.status, StatusCode::OK);
    let unauthorized = post(&app, "/v1/events", "appl_nope", json!({ "events": [] })).await;
    assert_eq!(unauthorized.status, StatusCode::UNAUTHORIZED);
    assert_eq!(unauthorized.json()["code"], 7225);
}

/// The container's elements: checksum, then payload (`parseContainer` in `services/remote-config.ts`).
fn parse_container(bytes: &[u8]) -> Vec<Vec<u8>> {
    assert_eq!(&bytes[..3], &[0x52, 0x43, 0x01], "not an RC container");
    let mut out = Vec::new();
    let mut at = 8;
    while at + 32 <= bytes.len() {
        let size = u32::from_le_bytes([
            bytes[at + 24],
            bytes[at + 25],
            bytes[at + 26],
            bytes[at + 27],
        ]) as usize;
        out.push(bytes[at + 32..at + 32 + size].to_vec());
        at += 32 + size + ((8 - (size % 8)) % 8);
    }
    out
}

fn blob_ref(payload: &[u8]) -> String {
    use base64::Engine as _;
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(payload);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&digest[..24])
}

#[tokio::test]
async fn remote_config_builds_the_container() {
    let (_database, app) = setup().await;

    let answer = post(&app, "/v1/config/app", IOS_KEY, json!({})).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        answer
            .headers
            .get(header::CONTENT_TYPE)
            .expect("content type"),
        "application/x-rc-format"
    );
    assert_eq!(
        answer.headers.get(header::CACHE_CONTROL).expect("cache"),
        "no-store"
    );
    assert!(answer.headers.contains_key("x-revenuecat-request-time"));

    let elements = parse_container(&answer.body);
    // The configuration and its blobs: app, localizations, variable_config, custom_variables and
    // the paywall's workflow.
    assert_eq!(elements.len(), 6);
    let config: Value = serde_json::from_slice(&elements[0]).expect("config json");
    assert_eq!(config["domain"], "app");
    assert_eq!(
        config["active_topics"],
        json!(["sources", "ui_config", "workflows"])
    );
    let manifest = config["manifest"].as_str().expect("manifest");
    assert!(manifest.starts_with("v1."));
    // Blob refs are the checksums of the inlined payloads.
    let ui_app_ref = config["topics"]["ui_config"]["app"]["blob_ref"]
        .as_str()
        .expect("app blob ref");
    assert_eq!(ui_app_ref, blob_ref(&elements[1]));
    assert_eq!(
        config["topics"]["ui_config"]["app"]["prefetch"],
        json!(true)
    );
    // The published paywall became a workflow for its offering.
    let workflows = config["topics"]["workflows"]
        .as_object()
        .expect("workflows");
    assert_eq!(workflows.len(), 1);
    let workflow = workflows.get("wf_pw_rv1").expect("paywall workflow");
    assert_eq!(workflow["offering_identifier"], "default");
    assert_eq!(workflow["prefetch"], json!(true));
    let workflow_payload: Value = serde_json::from_slice(&elements[5]).expect("workflow json");
    assert_eq!(workflow_payload["id"], "wf_pw_rv1");
    assert_eq!(workflow_payload["display_name"], "Launch paywall");
    assert_eq!(
        workflow_payload["screens"]["screen_1"]["offering_identifier"],
        "default"
    );
    assert_eq!(
        workflow_payload["screens"]["screen_1"]["components_localizations"]["fr_FR"]["monthly"],
        "Mensuel"
    );
    // `ui_config.localizations` carries the paywall's locales.
    assert_eq!(
        config["topics"]["ui_config"]["localizations"]["blob_ref"],
        blob_ref(&elements[2])
    );

    // The SDK echoing the manifest gets 204.
    let current = post(
        &app,
        "/v1/config/app",
        IOS_KEY,
        json!({ "manifest": manifest }),
    )
    .await;
    assert_eq!(current.status, StatusCode::NO_CONTENT);
    assert!(current.body.is_empty());

    // A blob the SDK already has is not inlined again: the container keeps the configuration only.
    let prefetched = config["topics"]["ui_config"]["app"]["blob_ref"]
        .as_str()
        .expect("ref");
    let some = post(
        &app,
        "/v1/config/app",
        IOS_KEY,
        json!({ "prefetched_blobs": [prefetched] }),
    )
    .await;
    assert_eq!(some.status, StatusCode::OK);
    assert_eq!(parse_container(&some.body).len(), 5);

    // The JSON fallback host: no configuration.
    let fallback = get(&app, "/v1/config/app", IOS_KEY).await;
    assert_eq!(fallback.status, StatusCode::NO_CONTENT);
    assert!(fallback.body.is_empty());

    // Authentication runs first.
    let unauthorized = post(&app, "/v1/config/app", "appl_nope", json!({})).await;
    assert_eq!(unauthorized.status, StatusCode::UNAUTHORIZED);
    assert_eq!(unauthorized.json()["code"], 7225);
}

/// A fake App Store Server API: records the request and answers what the test sets.
struct FakeApple {
    status: u16,
    body: String,
    seen: std::sync::Mutex<Vec<fr_stores::apple::AppleRequest>>,
}

impl AppleGateway for FakeApple {
    fn send<'a>(&'a self, request: fr_stores::apple::AppleRequest) -> AppleFuture<'a> {
        self.seen.lock().expect("lock").push(request.clone());
        Box::pin(async move {
            Ok(fr_stores::apple::AppleResponse {
                status: self.status,
                body: self.body.clone(),
                retry_after: None,
            })
        })
    }
}

#[tokio::test]
async fn app_store_extend_calls_the_extend_renewal_date_endpoint() {
    let (database, state) = setup_state().await;
    let fake = std::sync::Arc::new(FakeApple {
        status: 200,
        body: json!({
            "effectiveDate": 1_790_000_000_000_i64,
            "originalTransactionId": "2000000001",
            "success": true,
            "webOrderLineItemId": "2000000009",
        })
        .to_string(),
        seen: std::sync::Mutex::new(Vec::new()),
    });
    let state = state.with_apple_gateway(fake.clone());
    let app = fr_api::router_with_state(state);

    // The seeded App Store app has a key: sign with it so the handler reaches the transport.
    let client = connect_ready(&database.url()).await;
    seed_apple_key(&client).await;
    drop(client);

    let extended = post(
        &app,
        "/v1/subscribers/user_rv1/subscriptions/2000000009/extend",
        SECRET,
        json!({ "extend_by_days": 7, "extend_reason_code": 1 }),
    )
    .await;
    assert_eq!(extended.status, StatusCode::OK);
    let requests = fake.seen.lock().expect("lock").clone();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, fr_stores::apple::AppleMethod::Put);
    assert_eq!(
        request.url,
        "https://api.storekit.itunes.apple.com/inApps/v1/subscriptions/extend/2000000001"
    );
    let body: Value = serde_json::from_str(request.body.as_deref().expect("body")).expect("json");
    assert_eq!(body["extendByDays"], 7);
    assert_eq!(body["extendReasonCode"], 1);
    let identifier = body["requestIdentifier"]
        .as_str()
        .expect("request identifier");
    assert_eq!(identifier.len(), 36, "{identifier}");
    // The JWT is Apple's ES256 App Store Connect token.
    assert_eq!(request.bearer_token.split('.').count(), 3);

    // Apple's `success: false` is a rejected action: 400 7101.
    let refused = std::sync::Arc::new(FakeApple {
        status: 200,
        body: json!({ "success": false }).to_string(),
        seen: std::sync::Mutex::new(Vec::new()),
    });
    let app = fr_api::router_with_state(
        AppState::with_clock(database.url(), ts(NOW)).with_apple_gateway(refused),
    );
    let answer = post(
        &app,
        "/v1/subscribers/user_rv1/subscriptions/2000000009/extend",
        SECRET,
        json!({ "extend_by_days": 7, "extend_reason_code": 1 }),
    )
    .await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.json()["code"], 7101);
    assert_eq!(
        answer.json()["message"],
        "The App Store did not extend the subscription (free offers, billing retry and expired subscriptions cannot be extended)."
    );

    // A 5xx is retryable: 503 7101.
    let down = std::sync::Arc::new(FakeApple {
        status: 503,
        body: String::new(),
        seen: std::sync::Mutex::new(Vec::new()),
    });
    let app = fr_api::router_with_state(
        AppState::with_clock(database.url(), ts(NOW)).with_apple_gateway(down),
    );
    let answer = post(
        &app,
        "/v1/subscribers/user_rv1/subscriptions/2000000009/extend",
        SECRET,
        json!({ "extend_by_days": 7, "extend_reason_code": 1 }),
    )
    .await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.json()["code"], 7101);
    assert_eq!(
        answer.json()["message"],
        "The App Store answered 503. Try again later."
    );
}

/// A valid App Store Connect in-app purchase key: the identifiers in `apps.credentials`, the `.p8`
/// sealed in `apps.secrets` (`plain:` base64 here, the form a server without an encryption key
/// writes and `store_secrets` opens).
async fn seed_apple_key(client: &Client) {
    use base64::Engine as _;
    use p256::pkcs8::EncodePrivateKey;
    let secret = p256::SecretKey::random(&mut rand::rngs::OsRng);
    let pem = secret
        .to_pkcs8_pem(p256::pkcs8::LineEnding::LF)
        .expect("pkcs8")
        .to_string();
    let sealed = format!(
        "plain:{}",
        base64::engine::general_purpose::STANDARD
            .encode(json!({ "subscription_private_key": pem }).to_string())
    );
    client
        .execute(
            "update apps set credentials = $2, secrets = $3 where id = $1",
            &[
                &"app_rv1_ios",
                &json!({
                    "subscription_key_id": "KEYID12345",
                    "subscription_key_issuer": "issuer-uuid",
                }),
                &sealed,
            ],
        )
        .await
        .expect("save the apple key");
}
