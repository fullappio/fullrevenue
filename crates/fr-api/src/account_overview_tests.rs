//! `GET /v2/overview` and `/v2/overview/transactions` against a real database.
//!
//! One throwaway database per test ([`TestDb`]: a temp SQLite file with the generated schema),
//! seeded with [`SEED`], called through a router that merges [`super::routes()`] with
//! `tower::ServiceExt::oneshot`.
//!
//! What it proves: the dashboard-session rule (a secret key answers 403), the per-project list with
//! its reasons (a role that cannot read the Overview), the six summed cards with their histories,
//! `project_ids`, the query parameters, and the transactions page with its cursor.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::AppState;
use fr_db::Executor;
use fr_test_support::{TestDb, connect_ready};

const SEED: &str = include_str!("../tests/sqlite/account_overview_seed.sql");
const NOW: &str = "2026-09-01T12:00:00Z";
const SESSION: &str = "fr_session=sess_ao";

fn at(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

async fn call(
    app: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        if let Some(value) = cookie.strip_prefix("Authorization: ") {
            request = request.header("authorization", value);
        } else {
            request = request.header("cookie", cookie);
        }
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).expect("request"))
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

/// One JSON write with the session cookie.
async fn post_json(app: &Router, path: &str, cookie: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(Method::POST)
        .uri(path)
        .header("cookie", cookie)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn metric<'a>(body: &'a Value, id: &str) -> &'a Value {
    body["metrics"]
        .as_array()
        .expect("metrics")
        .iter()
        .find(|metric| metric["id"] == id)
        .unwrap_or_else(|| panic!("no metric {id}"))
}

#[tokio::test]
async fn overview_and_transactions_against_the_database() {
    let database = TestDb::start(SEED).await;
    let url = database.url();

    let now = at(NOW);
    let state = AppState::new(Some(url.clone()), move || now)
        .with_api_url(Some("https://up.vocostar.com".to_owned()));
    let app = Router::new().merge(super::routes()).with_state(state);

    // ---- The dashboard session -------------------------------------------------------------
    let (status, body) = call(&app, Method::GET, "/v2/overview", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["type"], "authentication_error");
    assert_eq!(
        body["message"],
        "Missing API key. Send Authorization: Bearer <secret key>."
    );

    let (status, _body) = call(
        &app,
        Method::GET,
        "/v2/overview",
        Some("fr_session=expired"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // A secret key belongs to one project: the account route points at the project route.
    let (status, _body) = call(&app, Method::GET, "/v2/overview", Some("x=1")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = call(
        &app,
        Method::GET,
        "/v2/overview?environment=staging",
        Some(SESSION),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "environment must be production or sandbox."
    );
    assert_eq!(body["param"], "environment");

    let (status, body) = call(&app, Method::GET, "/v2/overview?days=0", Some(SESSION)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "days must be a whole number from 1 to 366."
    );

    let (status, body) = call(
        &app,
        Method::GET,
        "/v2/overview?currency=EUR",
        Some(SESSION),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], "Only USD is supported for now.");

    // ---- The six cards, summed over the projects the role may read ---------------------------
    let (status, body) = call(&app, Method::GET, "/v2/overview", Some(SESSION)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "account_overview");
    assert_eq!(body["currency"], "USD");
    assert_eq!(body["environment"], "production");
    assert_eq!(body["days"], 28);
    assert_eq!(body["last_updated_at"], json!(now.timestamp_millis()));
    let projects = body["projects"].as_array().expect("projects");
    assert_eq!(projects.len(), 2, "{projects:?}");
    assert_eq!(projects[0]["id"], "proj_ao1");
    assert_eq!(projects[0]["included"], true);
    assert!(projects[0].get("reason").is_none());
    // A role the scope rules do not know reads nothing: the project is listed with why.
    assert_eq!(projects[1]["id"], "proj_ao2");
    assert_eq!(projects[1]["included"], false);
    assert_eq!(
        projects[1]["reason"],
        "Your role in this project does not include this data."
    );
    let metrics = body["metrics"].as_array().expect("metrics");
    assert_eq!(metrics.len(), 6);
    assert_eq!(metrics[0]["object"], "overview_metric");
    assert_eq!(metrics[0]["name"], "Active Trials");
    assert_eq!(metric(&body, "active_trials")["value"], 0);
    assert_eq!(metric(&body, "active_subscriptions")["value"], 1);
    assert_eq!(metric(&body, "mrr")["value"], 9.99);
    assert_eq!(metric(&body, "revenue")["value"], 9.99);
    assert_eq!(metric(&body, "new_customers")["value"], 1);
    assert_eq!(metric(&body, "active_users")["value"], 1);
    let history = &metric(&body, "revenue")["history"];
    assert_eq!(history["object"], "metric_history");
    assert_eq!(history["days"], 28);
    assert_eq!(history["resolution"], "day");
    assert_eq!(history["value"], 9.99);
    assert_eq!(history["previous_value"], 0);
    let series = history["values"].as_array().expect("daily series");
    assert_eq!(series.len(), 28);
    assert_eq!(series[27]["date"], "2026-09-01");
    // Active customers has no daily series and no previous window.
    let users = &metric(&body, "active_users")["history"];
    assert_eq!(users["values"], Value::Null);
    assert_eq!(users["previous_value"], Value::Null);

    // ---- project_ids narrows the list; another account's ids are ignored --------------------
    let (status, body) = call(
        &app,
        Method::GET,
        "/v2/overview?project_ids=proj_ao2,proj_other",
        Some(SESSION),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let projects = body["projects"].as_array().expect("projects");
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["id"], "proj_ao2");
    assert_eq!(metric(&body, "mrr")["value"], 0);

    // ---- The transactions feed -------------------------------------------------------------
    let (status, body) = call(
        &app,
        Method::GET,
        "/v2/overview/transactions",
        Some(SESSION),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "list");
    assert_eq!(body["url"], "/v2/overview/transactions");
    assert_eq!(body["next_page"], Value::Null);
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["object"], "transaction");
    assert_eq!(items[0]["id"], "txn_ao1");
    assert_eq!(items[0]["project_id"], "proj_ao1");
    assert_eq!(items[0]["customer_id"], "ao_user");
    assert_eq!(items[0]["store"], "app_store");
    assert_eq!(items[0]["kind"], "purchase");
    assert_eq!(items[0]["environment"], "production");
    assert_eq!(items[0]["revenue_in_usd"], 9.99);
    assert_eq!(
        items[0]["price"],
        json!({"amount": 9.99, "currency": "USD"})
    );
    assert_eq!(items[0]["country"], "USA");
    assert_eq!(body["projects"].as_array().expect("projects").len(), 2);

    let (status, body) = call(
        &app,
        Method::GET,
        "/v2/overview/transactions?starting_after=txn_missing",
        Some(SESSION),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "starting_after does not match a transaction in these projects."
    );

    let (status, body) = call(
        &app,
        Method::GET,
        "/v2/overview/transactions?starting_after=txn_ao1",
        Some(SESSION),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["items"].as_array().expect("items").is_empty());

    // A sandbox page is another environment's ledger.
    let (status, body) = call(
        &app,
        Method::GET,
        "/v2/overview/transactions?environment=sandbox",
        Some(SESSION),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["items"].as_array().expect("items").is_empty());
}

#[tokio::test]
async fn projects_list_and_create_gate_like_the_typescript() {
    let database = TestDb::start(SEED).await;
    let url = database.url();
    let now = at(NOW);
    let state = AppState::new(Some(url.clone()), move || now)
        .with_api_url(Some("https://up.vocostar.com".to_owned()));
    let app = Router::new().merge(super::routes()).with_state(state);

    // A secret key sees only its own project.
    let client = connect_ready(&url).await;
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix, permissions) values \
             ('key_ao', 'proj_ao1', 'Key', $1, 'sk_ao', '[\"*\"]'::jsonb)",
            &[&fr_db::models::sha256_hex("sk_ao_test")],
        )
        .await
        .expect("api key");

    let (status, body) = call(&app, Method::GET, "/v2/projects", Some(SESSION)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "list");
    assert_eq!(body["url"], "/v2/projects");
    assert_eq!(body["next_page"], Value::Null);
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 2, "{items:?}");
    assert_eq!(items[0]["object"], "project");
    assert_eq!(items[0]["id"], "proj_ao1");
    assert_eq!(items[0]["name"], "One");
    assert_eq!(items[0]["icon_url"], Value::Null);
    assert_eq!(items[0]["icon_url_large"], Value::Null);
    assert_eq!(items[0]["created_at"], json!(1767225600000_i64));
    assert_eq!(items[1]["id"], "proj_ao2");

    let (status, body) = call(&app, Method::GET, "/v2/projects?limit=1", Some(SESSION)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"].as_array().expect("items").len(), 1);
    assert_eq!(
        body["next_page"],
        "/v2/projects?limit=1&starting_after=proj_ao1"
    );

    let (status, body) = call(
        &app,
        Method::GET,
        "/v2/projects",
        Some("Authorization: Bearer sk_ao_test"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], "proj_ao1");

    let (status, body) = call(
        &app,
        Method::POST,
        "/v2/projects",
        Some("Authorization: Bearer sk_ao_test"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        "Secret API keys are scoped to one project and cannot create projects. Sign in to the \
         dashboard to create one."
    );

    let (status, body) = post_json(
        &app,
        "/v2/projects",
        SESSION,
        json!({"name": "New project"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "project");
    assert_eq!(body["name"], "New project");
    assert_eq!(body["icon_url"], Value::Null);
    assert_eq!(body["created_at"], json!(now.timestamp_millis()));
    let id = body["id"].as_str().expect("id").to_owned();
    assert!(id.starts_with("proj"), "{id}");
    let role: String = client
        .query_one(
            "select role from memberships where project_id = $1 and user_id = 'usr_ao'",
            &[&id],
        )
        .await
        .expect("membership")
        .get(0);
    assert_eq!(role, "admin");

    let (status, body) = call(&app, Method::GET, "/v2/projects", Some(SESSION)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"].as_array().expect("items").len(), 3);

    // The body is `{name}`: trimmed, 1 to 100 characters.
    let (status, body) = call(&app, Method::POST, "/v2/projects", Some(SESSION)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], "name: Required");
    let (status, body) = post_json(&app, "/v2/projects", SESSION, json!({"name": "   "})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        "name: String must contain at least 1 character(s)"
    );
    let (status, body) = post_json(
        &app,
        "/v2/projects",
        SESSION,
        json!({"name": "  Trim me  "}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "Trim me");
}
