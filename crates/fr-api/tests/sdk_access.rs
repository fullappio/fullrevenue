//! Project access rules on the SDK paths (`repo/access.ts` `accessOf`, applied by `loadState`).
//!
//! Opens a temp SQLite file with the generated schema, seeds one project with a Test Store app (its
//! purchases are always sandbox), an App Store app, a secret key and an entitlement, then calls the
//! full axum router with `tower::ServiceExt::oneshot`. Mirrors `apps/server/test/
//! project-settings-tabs.test.ts` ("sandbox testing access", "blocked customers") for the SDK
//! answers:
//!
//! - sandbox testing access `anybody` (default) lets sandbox purchases unlock; `allowlist` keeps
//!   them for allowlisted app user ids (an alias counts) and leaves them out for everybody else in
//!   customer info, the receipt answer and the logIn answer, while the purchase stays listed;
//!   `nobody` leaves every sandbox purchase out, and production purchases are never affected;
//! - a blocked app user id loses every entitlement (public key, secret key, a new receipt) but keeps
//!   its purchases; a blocked alias blocks the whole customer; unblocking restores access.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_db::Client;
use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
/// `NOW` in epoch milliseconds: Test Store tokens carry their purchase time.
const NOW_MS: i64 = 1_788_264_000_000;
const TEST_KEY: &str = "test_access_key";
const IOS_KEY: &str = "appl_access_key";
const SECRET: &str = "sk_access_secret";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

const SEED: &str = r#"
insert into projects (id, name) values ('proj_access', 'Access rules');
insert into apps (id, project_id, name, type, public_key)
  values ('app_test', 'proj_access', 'Access Test Store', 'test_store', 'test_access_key'),
         ('app_ios', 'proj_access', 'Access iOS', 'app_store', 'appl_access_key');
insert into products (id, project_id, app_id, store_identifier, type, duration,
                      test_store_price_micros, test_store_price_currency)
  values ('prod_monthly', 'proj_access', 'app_test', 'pro_monthly', 'subscription', 'P1M',
          9990000, 'USD');
insert into entitlements (id, project_id, lookup_key, display_name)
  values ('ent_pro', 'proj_access', 'pro', 'Pro');
insert into entitlement_products (entitlement_id, product_id) values ('ent_pro', 'prod_monthly');
"#;

async fn setup() -> (TestDatabase, Router, Client) {
    let database = TestDatabase::start(SEED).await;
    let client = connect_ready(&database.url()).await;
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix) values ($1, $2, $3, $4, $5)",
            &[
                &"key_access",
                &"proj_access",
                &"Access secret",
                &fr_db::models::sha256_hex(SECRET),
                &"sk_acce",
            ],
        )
        .await
        .expect("insert secret key");
    let router = fr_api::router_with_state(AppState::with_clock(database.url(), ts(NOW)));
    (database, router, client)
}

async fn call(
    router: &Router,
    method: Method,
    path: &str,
    key: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {key}"));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let body = match body {
        Some(value) => {
            request = request.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (status, serde_json::from_slice(&bytes).expect("JSON body"))
}

/// A Test Store purchase of `pro_monthly` (always sandbox): the receipt answer.
async fn buy(router: &Router, user: &str, n: i64) -> Value {
    // Token suffixes are `[A-Za-z0-9_-]`: the app user id's other characters become `-`.
    let label: String = user
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let (status, body) = call(
        router,
        Method::POST,
        "/v1/receipts",
        TEST_KEY,
        &[],
        Some(json!({
            "app_user_id": user,
            "fetch_token": format!("test_{}_{label}-{n}", NOW_MS - 60_000),
            "product_id": "pro_monthly",
            "price": 9.99,
            "currency": "USD",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// `GET /v1/subscribers/{id}` with the App Store app's public key: the `subscriber` object.
async fn info(router: &Router, user: &str) -> Value {
    info_with(router, user, IOS_KEY, &[]).await
}

async fn info_with(router: &Router, user: &str, key: &str, headers: &[(&str, &str)]) -> Value {
    let path = format!("/v1/subscribers/{}", user.replace('$', "%24"));
    let (status, body) = call(router, Method::GET, &path, key, headers, None).await;
    assert!(status.is_success(), "{status}: {body}");
    body["subscriber"].clone()
}

fn entitlement_keys(subscriber: &Value) -> Vec<String> {
    subscriber["entitlements"]
        .as_object()
        .expect("entitlements")
        .keys()
        .cloned()
        .collect()
}

fn subscription_keys(subscriber: &Value) -> Vec<String> {
    subscriber["subscriptions"]
        .as_object()
        .expect("subscriptions")
        .keys()
        .cloned()
        .collect()
}

async fn identify(router: &Router, old: &str, new: &str) -> Value {
    let (status, body) = call(
        router,
        Method::POST,
        "/v1/subscribers/identify",
        IOS_KEY,
        &[],
        Some(json!({ "app_user_id": old, "new_app_user_id": new })),
    )
    .await;
    assert!(status.is_success(), "{status}: {body}");
    body["subscriber"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sandbox_testing_access_decides_whether_sandbox_purchases_unlock() {
    let (_database, router, client) = setup().await;

    // anybody (the default): every sandbox purchase unlocks.
    buy(&router, "tester_1", 1).await;
    buy(&router, "stranger", 1).await;
    assert_eq!(entitlement_keys(&info(&router, "stranger").await), ["pro"]);

    client
        .execute(
            "update projects set sandbox_testing_access = 'allowlist', \
             sandbox_testers = '[\"tester_1\",\"qa_2\"]' where id = $1",
            &[&"proj_access"],
        )
        .await
        .expect("allowlist");
    // Customer info and the receipt answer leave sandbox purchases out for non-testers; the
    // purchase itself stays listed.
    let stranger = info(&router, "stranger").await;
    assert_eq!(stranger["entitlements"], json!({}));
    assert_eq!(subscription_keys(&stranger), ["pro_monthly"]);
    assert_eq!(entitlement_keys(&info(&router, "tester_1").await), ["pro"]);
    // The secret key's customer info applies the same rules.
    assert_eq!(
        info_with(&router, "stranger", SECRET, &[("x-platform", "ios")]).await["entitlements"],
        json!({})
    );
    let receipt = buy(&router, "stranger_2", 1).await;
    assert_eq!(receipt["subscriber"]["entitlements"], json!({}));
    assert_eq!(
        receipt["purchased_products"],
        json!({ "pro_monthly": { "should_consume": false } })
    );

    // An alias of an allowlisted id counts: the anonymous buyer logs in as an allowlisted id, and
    // the logIn answer already unlocks.
    let anon = "$RCAnonymousID:00000000000000000000000000000001";
    buy(&router, anon, 1).await;
    assert_eq!(info(&router, anon).await["entitlements"], json!({}));
    let logged_in = identify(&router, anon, "qa_2").await;
    assert_eq!(entitlement_keys(&logged_in), ["pro"]);
    assert_eq!(entitlement_keys(&info(&router, "qa_2").await), ["pro"]);
    // ...and so the anonymous id itself, which is now an alias of that customer.
    assert_eq!(entitlement_keys(&info(&router, anon).await), ["pro"]);

    client
        .execute(
            "update projects set sandbox_testing_access = 'nobody' where id = $1",
            &[&"proj_access"],
        )
        .await
        .expect("nobody");
    assert_eq!(info(&router, "tester_1").await["entitlements"], json!({}));
    // Production purchases are never affected.
    client
        .batch_execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
               product_identifier, is_sandbox, purchase_date, original_purchase_date, \
               expires_date, period_type, ownership_type, store_transaction_id, \
               entitlement_identifier, updated_at) \
             select 'sub_production', 'proj_access', a.customer_id, 'app_ios', 'app_store', \
               'chain-production', 'pro_monthly', 0, '2026-08-31T00:00:00.000Z', \
               '2026-08-31T00:00:00.000Z', '2026-09-30T00:00:00.000Z', 'normal', 'PURCHASED', \
               'txn-production', 'pro', '2026-08-31T00:00:00.000Z' \
             from customer_aliases a where a.app_user_id = 'stranger'",
        )
        .await
        .expect("production purchase");
    assert_eq!(entitlement_keys(&info(&router, "stranger").await), ["pro"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_blocked_app_user_id_loses_every_entitlement_and_keeps_its_purchases() {
    let (_database, router, client) = setup().await;

    buy(&router, "bad_actor", 1).await;
    assert_eq!(entitlement_keys(&info(&router, "bad_actor").await), ["pro"]);
    client
        .execute(
            "insert into blocked_customers (project_id, app_user_id, note) values ($1, $2, $3)",
            &[&"proj_access", &"bad_actor", &"Chargeback fraud"],
        )
        .await
        .expect("block");

    // Every SDK path: customer info (public and secret key) and a new receipt.
    let blocked = info(&router, "bad_actor").await;
    assert_eq!(blocked["entitlements"], json!({}));
    assert_eq!(subscription_keys(&blocked), ["pro_monthly"]);
    assert_eq!(
        info_with(&router, "bad_actor", SECRET, &[("x-platform", "ios")]).await["entitlements"],
        json!({})
    );
    let again = buy(&router, "bad_actor", 2).await;
    assert_eq!(again["subscriber"]["entitlements"], json!({}));

    // A blocked alias blocks the whole customer.
    let anon = "$RCAnonymousID:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    buy(&router, anon, 1).await;
    assert_eq!(
        entitlement_keys(&identify(&router, anon, "second").await),
        ["pro"]
    );
    client
        .execute(
            "insert into blocked_customers (project_id, app_user_id) values ($1, $2)",
            &[&"proj_access", &anon],
        )
        .await
        .expect("block the alias");
    assert_eq!(info(&router, "second").await["entitlements"], json!({}));
    assert_eq!(
        identify(&router, anon, "second").await["entitlements"],
        json!({})
    );

    // Unblock.
    client
        .execute(
            "delete from blocked_customers where project_id = $1 and app_user_id = $2",
            &[&"proj_access", &"bad_actor"],
        )
        .await
        .expect("unblock");
    assert_eq!(entitlement_keys(&info(&router, "bad_actor").await), ["pro"]);
}
