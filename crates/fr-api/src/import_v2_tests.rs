//! The migration import endpoints against a real database.
//!
//! One throwaway database per test ([`TestDb`]: a temp SQLite file with the generated schema),
//! seeded with [`SEED`], called through a router that merges [`super::routes()`].
//!
//! What it proves: the import status counts (including the Google `needs_token_refresh:` chains and
//! the unknown app bucket), the public key rules (store prefix, characters, another app's key) and
//! their write, and one page of customers: created, then idempotent on a second run, with its
//! subscription, one-time purchase and revenue rows.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::AppState;
use fr_db::Executor;
use fr_test_support::{TestDb, connect_ready};

const SEED: &str = include_str!("../tests/sqlite/import_v2_seed.sql");
const NOW: &str = "2026-09-01T12:00:00Z";
const ADMIN: &str = "fr_session=sess_imp";

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    body: Option<Value>,
    cookie: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header("cookie", cookie);
    }
    let body = match body {
        None => Body::empty(),
        Some(body) => {
            request = request.header("content-type", "application/json");
            Body::from(body.to_string())
        }
    };
    let response = app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes)))
    };
    (status, body)
}

fn customer_page() -> Value {
    json!({
        "customers": [{
            "id": "ana",
            "aliases": ["ana-old"],
            "first_seen_at": 1780000000000_i64,
            "last_seen_at": 1787000000000_i64,
            "last_seen_country": "FR",
            "last_seen_platform": "Android",
            "attributes": [{"name": "plan", "value": "pro", "updated_at": 1780000000000_i64}],
            "subscriptions": [{
                "source_id": "sub_1",
                "app_id": "app_play",
                "store": "play_store",
                "product_identifier": "pro:monthly",
                "environment": "production",
                "ownership": "purchased",
                "starts_at": 1770000000000_i64,
                "current_period_starts_at": 1786000000000_i64,
                "current_period_ends_at": 1788000000000_i64,
                "status": "active",
                "auto_renewal_status": "will_renew",
                "store_subscription_identifier": "GPA.1234",
                "original_transaction_id": "GP.1234",
                "period_type": "normal",
                "country": "fr",
                "price": {"amount": 4.99, "currency": "EUR"},
                "transactions": [
                    {"id": "GPA.1234", "purchased_at": 1786000000000_i64,
                     "expires_at": 1788000000000_i64, "revenue_usd": 5.49}
                ]
            }],
            "purchases": [{
                "app_id": "app_play",
                "store": "play_store",
                "product_identifier": "coins_100",
                "environment": "production",
                "purchased_at": 1785000000000_i64,
                "store_purchase_identifier": "GPA.9999",
                "status": "owned",
                "consumable": true,
                "price": {"amount": 1.99, "currency": "USD"},
                "revenue_usd": 1.99
            }]
        }],
        "emit_events": false
    })
}

#[tokio::test]
async fn import_status_public_key_and_one_customer_page() {
    let database = TestDb::start(SEED).await;
    let url = database.url();
    let now = DateTime::parse_from_rfc3339(NOW)
        .expect("clock")
        .with_timezone(&Utc);
    let state = AppState::new(Some(url.clone()), move || now)
        .with_api_url(Some("https://up.vocostar.com".to_owned()));
    let app = Router::new().merge(super::routes()).with_state(state);
    let client = connect_ready(&url).await;

    // ---- Status ---------------------------------------------------------------------------
    let (status, body) = call(
        &app,
        Method::GET,
        "/v2/projects/proj_imp/import/status",
        None,
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "import_status");
    // The seed already has one customer (the two Google chains belong to it).
    assert_eq!(body["customers"], 1);
    assert_eq!(body["subscriptions"], 2);
    assert_eq!(body["needs_token_refresh"], 2);
    assert_eq!(
        body["needs_token_refresh_by_app"],
        json!({"app_play": 1, "unknown": 1})
    );

    // ---- The public key -------------------------------------------------------------------
    let (status, body) = call(
        &app,
        Method::POST,
        "/v2/projects/proj_imp/import/apps/app_imp/public_key",
        Some(json!({"public_key": "appl_newkey"})),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "public_api_key");
    assert_eq!(body["id"], "pk_app_imp");
    assert_eq!(body["key"], "appl_newkey");
    assert_eq!(body["environment"], "production");
    assert_eq!(body["app_id"], "app_imp");
    // The app's own creation time (the seed leaves it to the database's default).
    assert!(body["created_at"].as_i64().is_some_and(|at| at > 0));
    let row = client
        .query_one("select public_key from apps where id = 'app_imp'", &[])
        .await
        .expect("app");
    assert_eq!(row.get::<_, String>(0), "appl_newkey");

    let (status, body) = call(
        &app,
        Method::POST,
        "/v2/projects/proj_imp/import/apps/app_imp/public_key",
        Some(json!({"public_key": "goog_wrong"})),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "A app_store app's public key starts with appl_."
    );

    let (status, body) = call(
        &app,
        Method::POST,
        "/v2/projects/proj_imp/import/apps/app_imp/public_key",
        Some(json!({"public_key": "appl_bad-key"})),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "public_key may only contain letters, digits and underscores."
    );

    let (status, body) = call(
        &app,
        Method::POST,
        "/v2/projects/proj_imp/import/apps/app_imp/public_key",
        Some(json!({"public_key": "appl_taken"})),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body["message"],
        "This public key is already used by another app."
    );

    let (status, body) = call(
        &app,
        Method::POST,
        "/v2/projects/proj_imp/import/apps/app_imp/public_key",
        Some(json!({"public_key": "ab"})),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], "public_key");

    // ---- One page of customers ------------------------------------------------------------
    let (status, body) = call(
        &app,
        Method::POST,
        "/v2/projects/proj_imp/import/customers",
        Some(customer_page()),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "import_result");
    assert_eq!(body["emit_events"], false);
    let reports = body["customers"].as_array().expect("customers");
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0]["id"], "ana");
    assert_eq!(reports[0]["status"], "created");
    assert_eq!(reports[0]["subscriptions"], 1);
    assert_eq!(reports[0]["purchases"], 1);
    assert_eq!(reports[0]["needs_token_refresh"], 1);

    let row = client
        .query_one(
            "select s.store_key, s.product_identifier, s.product_plan_identifier, s.price_usd, \
                    s.country_code, s.is_sandbox, s.period_type, s.ownership_type \
             from subscriptions s join customers c on c.id = s.customer_id \
             where c.original_app_user_id = 'ana'",
            &[],
        )
        .await
        .expect("subscription");
    assert_eq!(row.get::<_, String>(0), "needs_token_refresh:GP.1234");
    assert_eq!(row.get::<_, String>(1), "pro");
    assert_eq!(row.get::<_, Option<String>>(2).as_deref(), Some("monthly"));
    assert_eq!(row.get::<_, Option<String>>(4).as_deref(), Some("FR"));
    assert!(!row.get::<_, bool>(5));
    assert_eq!(row.get::<_, String>(6), "normal");
    assert_eq!(row.get::<_, String>(7), "PURCHASED");

    // Aliases, attributes and the project's import mark.
    let aliases: i64 = client
        .query_one(
            "select count(*) from customer_aliases where project_id = 'proj_imp'",
            &[],
        )
        .await
        .expect("aliases")
        .get(0);
    assert_eq!(aliases, 2);
    let attribute = client
        .query_one(
            "select value, updated_at_ms from customer_attributes where key = 'plan'",
            &[],
        )
        .await
        .expect("attribute");
    assert_eq!(
        attribute.get::<_, Option<String>>(0).as_deref(),
        Some("pro")
    );
    assert_eq!(attribute.get::<_, i64>(1), 1780000000000);
    let import_at: Option<DateTime<Utc>> = client
        .query_one(
            "select rc_import_at from projects where id = 'proj_imp'",
            &[],
        )
        .await
        .expect("project")
        .get(0);
    assert!(import_at.is_some());

    // Revenue rows: the subscription period, the purchase and its chain.
    let kinds = client
        .query(
            "select kind, revenue_usd, source from transactions where project_id = 'proj_imp' \
             order by kind",
            &[],
        )
        .await
        .expect("transactions");
    assert_eq!(kinds.len(), 2, "{kinds:?}");
    assert_eq!(kinds[0].get::<_, String>(0), "one_time");
    // Google's chain is keyed by its base order id, so the period's own order id is a renewal (as
    // in `importTransactions`).
    assert_eq!(kinds[1].get::<_, String>(0), "renewal");
    assert_eq!(kinds[0].get::<_, String>(2), "import");
    assert_eq!(kinds[1].get::<_, f64>(1), 5.49);

    // The status now counts the imported rows.
    let (status, body) = call(
        &app,
        Method::GET,
        "/v2/projects/proj_imp/import/status",
        None,
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["customers"], 2);
    assert_eq!(body["subscriptions"], 3);
    assert_eq!(body["needs_token_refresh"], 3);

    // ---- The same page again changes nothing ----------------------------------------------
    let (status, body) = call(
        &app,
        Method::POST,
        "/v2/projects/proj_imp/import/customers",
        Some(customer_page()),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["customers"][0]["status"], "updated");
    let counts = client
        .query_one(
            "select (select count(*) from customers), (select count(*) from subscriptions), \
                    (select count(*) from transactions)",
            &[],
        )
        .await
        .expect("counts");
    assert_eq!(counts.get::<_, i64>(0), 2);
    assert_eq!(counts.get::<_, i64>(1), 3);
    assert_eq!(counts.get::<_, i64>(2), 2);

    // ---- The body's own rules -------------------------------------------------------------
    let (status, body) = call(
        &app,
        Method::POST,
        "/v2/projects/proj_imp/import/customers",
        Some(json!({"customers": []})),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "customers: Array must contain at least 1 element(s)"
    );

    let mut bad = customer_page();
    bad["customers"][0]["subscriptions"][0]["store"] = json!("nintendo");
    let (status, body) = call(
        &app,
        Method::POST,
        "/v2/projects/proj_imp/import/customers",
        Some(bad),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], "customers.0.subscriptions.0.store");

    let mut foreign = customer_page();
    foreign["customers"][0]["subscriptions"][0]["app_id"] = json!("app_other");
    let (status, body) = call(
        &app,
        Method::POST,
        "/v2/projects/proj_imp/import/customers",
        Some(foreign),
        Some(ADMIN),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "app_id app_other is not an app in this project (customer ana)."
    );
}
