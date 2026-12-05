//! Purchase grants of in-app currencies (`grantForPurchase`, `services/virtual-currencies.ts`)
//! against a real database, mirroring `packages/contract/test/v2-extras.test.ts` "in-app
//! currencies":
//! - a granting product credits the balance once per store transaction: two consumable purchases
//!   and a subscription make 100 + 100 + 500, a re-posted receipt credits nothing, and the SDK reads
//!   the balance;
//! - each grant records one VIRTUAL_CURRENCY_TRANSACTION in RevenueCat's field set, queued to the
//!   project's webhooks;
//! - an archived currency stops granting but keeps its balance;
//! - a blocked customer, and a sandbox purchase outside the sandbox testing access, credit nothing.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Duration, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const SEED: &str = r#"
insert into projects (id, name) values ('proj_vc', 'Coins');
insert into apps (id, project_id, name, type, public_key) values ('app_test', 'proj_vc', 'Test', 'test_store', 'test_vc_key');
insert into products (id, project_id, app_id, store_identifier, type, display_name, duration, test_store_price_micros, test_store_price_currency) values
  ('p_coins', 'proj_vc', 'app_test', 'coins_100', 'consumable', '100 coins', null, 990000, 'USD'),
  ('p_monthly', 'proj_vc', 'app_test', 'pro_monthly', 'subscription', null, 'P1M', 9990000, 'USD');
insert into webhooks (id, project_id, name, url, signing_secret) values ('wh_vc', 'proj_vc', 'All', 'https://hooks.test/vc', 'whsec_vc');
"#;

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .expect("timestamp")
        .with_timezone(&Utc)
}

fn now() -> DateTime<Utc> {
    ts("2026-09-01T12:00:00Z")
}

async fn call(
    router: &Router,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", "Bearer test_vc_key");
    let body = match body {
        Some(body) => {
            request = request.header("content-type", "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A Test Store receipt for `product` bought at `at`; `token` names the store transaction.
async fn buy(
    router: &Router,
    user: &str,
    product: &str,
    at: DateTime<Utc>,
    token: &str,
) -> StatusCode {
    let body = json!({
        "app_user_id": user,
        "fetch_token": format!("test_{}_{token}", at.timestamp_millis()),
        "product_id": product,
    });
    call(router, Method::POST, "/v1/receipts", Some(body))
        .await
        .0
}

async fn balance(client: &fr_db::Client, user: &str, code: &str) -> i64 {
    client
        .query_opt(
            "select b.balance from virtual_currency_balances b \
             join customer_aliases a on a.customer_id = b.customer_id \
             where a.app_user_id = $1 and b.code = $2",
            &[&user, &code],
        )
        .await
        .expect("balance")
        .map(|row| row.get::<_, i64>(0))
        .unwrap_or(0)
}

async fn currency(client: &fr_db::Client, code: &str, grants: Value) {
    client
        .execute(
            "insert into virtual_currencies (project_id, code, name, description, product_grants) \
             values ('proj_vc', $1, $2, $3, $4)",
            &[
                &code,
                &format!("{code} name"),
                &"The main currency unit",
                &grants,
            ],
        )
        .await
        .expect("currency");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_granting_product_credits_once_per_store_transaction_and_records_the_event() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    currency(
        &client,
        "GLD",
        json!([
            { "product_ids": ["p_coins"], "amount": 100, "trial_amount": 0, "expire_at_cycle_end": false },
            { "product_ids": ["p_monthly"], "amount": 500, "trial_amount": 10, "expire_at_cycle_end": false },
        ]),
    )
    .await;
    let router = fr_api::router_with_state(AppState::with_clock(&url, now()));
    let at = ts("2026-09-01T10:00:00Z");

    let first = "0d6f1e2a-3b4c-4d5e-8f60-718293a4b5c6";
    assert_eq!(
        buy(&router, "buyer", "coins_100", at, first).await,
        StatusCode::OK
    );
    assert_eq!(
        buy(
            &router,
            "buyer",
            "coins_100",
            at + Duration::seconds(1),
            "1d6f1e2a-3b4c-4d5e-8f60-718293a4b5c6"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        buy(
            &router,
            "buyer",
            "pro_monthly",
            at + Duration::seconds(2),
            "2d6f1e2a-3b4c-4d5e-8f60-718293a4b5c6"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(balance(&client, "buyer", "GLD").await, 100 + 100 + 500);
    // The same receipt again credits nothing (the transaction id is the ledger's key).
    assert_eq!(
        buy(&router, "buyer", "coins_100", at, first).await,
        StatusCode::OK
    );
    assert_eq!(balance(&client, "buyer", "GLD").await, 700);
    let ledger: i64 = client
        .query_one(
            "select count(*) from virtual_currency_transactions where source = 'purchase'",
            &[],
        )
        .await
        .expect("ledger")
        .get(0);
    assert_eq!(ledger, 3);

    // The SDK reads the balance.
    let (status, body) = call(
        &router,
        Method::GET,
        "/v1/subscribers/buyer/virtual_currencies",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["virtual_currencies"]["GLD"]["balance"], json!(700));

    // One VIRTUAL_CURRENCY_TRANSACTION per grant, in RevenueCat's field set, queued to the webhook.
    let rows = client
        .query(
            "select id, environment, payload from events where type = 'VIRTUAL_CURRENCY_TRANSACTION' \
             order by created_at",
            &[],
        )
        .await
        .expect("events");
    assert_eq!(rows.len(), 3);
    let payload: Value = rows[0].get("payload");
    assert_eq!(rows[0].get::<_, String>("environment"), "sandbox");
    let event = payload["event"].as_object().expect("event").clone();
    let mut keys: Vec<&str> = event.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "adjustments",
            "aliases",
            "app_id",
            "app_user_id",
            "event_timestamp_ms",
            "id",
            "product_display_name",
            "product_id",
            "purchase_environment",
            "source",
            "store",
            "subscriber_attributes",
            "transaction_id",
            "type",
            "virtual_currency_transaction_id",
        ]
    );
    assert_eq!(event["type"], json!("VIRTUAL_CURRENCY_TRANSACTION"));
    assert_eq!(event["source"], json!("in_app_purchase"));
    assert_eq!(event["product_id"], json!("coins_100"));
    assert_eq!(event["product_display_name"], json!("100 coins"));
    assert_eq!(event["app_user_id"], json!("buyer"));
    assert_eq!(event["app_id"], json!("app_test"));
    assert_eq!(event["purchase_environment"], json!("SANDBOX"));
    assert_eq!(event["store"], json!("TEST_STORE"));
    assert_eq!(
        event["adjustments"],
        json!([{ "amount": 100, "currency": { "code": "GLD", "description": "The main currency unit", "name": "GLD name" } }])
    );
    assert!(
        event["virtual_currency_transaction_id"]
            .as_str()
            .expect("id")
            .starts_with("vatx")
    );
    // A product without a display name reports its store identifier.
    let monthly: Value = rows[2].get("payload");
    assert_eq!(
        monthly["event"]["product_display_name"],
        json!("pro_monthly")
    );
    assert_eq!(monthly["event"]["adjustments"][0]["amount"], json!(500));
    let queued: i64 = client
        .query_one(
            "select count(*) from webhook_deliveries d join events e on e.id = d.event_id \
             where e.type = 'VIRTUAL_CURRENCY_TRANSACTION' and d.webhook_id = 'wh_vc'",
            &[],
        )
        .await
        .expect("deliveries")
        .get(0);
    assert_eq!(queued, 3);

    // An archived currency stops granting but keeps the balance.
    client
        .execute(
            "update virtual_currencies set state = 'inactive' where code = 'GLD'",
            &[],
        )
        .await
        .expect("archive");
    assert_eq!(
        buy(
            &router,
            "buyer",
            "coins_100",
            at + Duration::seconds(3),
            "3d6f1e2a-3b4c-4d5e-8f60-718293a4b5c6"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(balance(&client, "buyer", "GLD").await, 700);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocked_customers_and_sandbox_purchases_without_access_credit_nothing() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    currency(
        &client,
        "GEM",
        json!([{ "product_ids": ["p_coins"], "amount": 5, "trial_amount": 0, "expire_at_cycle_end": false }]),
    )
    .await;
    client
        .execute(
            "insert into blocked_customers (project_id, app_user_id) values ('proj_vc', 'blocked')",
            &[],
        )
        .await
        .expect("block");
    let router = fr_api::router_with_state(AppState::with_clock(&url, now()));
    let at = ts("2026-09-01T10:00:00Z");
    assert_eq!(
        buy(
            &router,
            "blocked",
            "coins_100",
            at,
            "4d6f1e2a-3b4c-4d5e-8f60-718293a4b5c6"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(balance(&client, "blocked", "GEM").await, 0);

    // Sandbox testing for the allowlist only: a Test Store (sandbox) purchase by anyone else
    // credits nothing; an allowlisted tester is credited.
    client
        .execute(
            "update projects set sandbox_testing_access = 'allowlist', sandbox_testers = $1 \
             where id = 'proj_vc'",
            &[&json!(["tester"])],
        )
        .await
        .expect("allowlist");
    assert_eq!(
        buy(
            &router,
            "outsider",
            "coins_100",
            at,
            "5d6f1e2a-3b4c-4d5e-8f60-718293a4b5c6"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(balance(&client, "outsider", "GEM").await, 0);
    assert_eq!(
        buy(
            &router,
            "tester",
            "coins_100",
            at,
            "6d6f1e2a-3b4c-4d5e-8f60-718293a4b5c6"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(balance(&client, "tester", "GEM").await, 5);
    let events: i64 = client
        .query_one(
            "select count(*) from events where type = 'VIRTUAL_CURRENCY_TRANSACTION'",
            &[],
        )
        .await
        .expect("events")
        .get(0);
    assert_eq!(events, 1);
}
