//! The Paywalls page and Overview panels' read routes against a real database:
//! `GET /v2/projects/{project_id}/paywalls` (list, pagination, `expand=items.offering`),
//! `GET …/paywalls/{paywall_id}` (`expand=components`, `expand=offering`), `GET …/paywalls/ai`,
//! `GET …/transactions` (environment and customer filters, keyset pages) and
//! `GET …/setup_health`.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`] (one project with
//! paywalls, transactions, apps, notifications, webhooks, deliveries and SDK versions, plus a
//! second project for the 404s and the auth principals) and calls the axum router with
//! `tower::ServiceExt::oneshot`, exactly like the Worker adapter will.
//!
//! What it proves, against golden JSON:
//! - the paywall object (name/offering nulls, `ms()` timestamps, `published_at`, revision), the list
//!   envelope and `(created_at, id)` cursor pages, `expand=offering` (and `items.offering`) with
//!   `paywall_id`, `expand=components` with published/draft versions and `state_declarations`;
//! - the AI status with no key (the exact document the dashboard reads) and with a configured model;
//! - the transaction feed: newest first with the `(purchased_at, id)` tie order, the environment and
//!   alias-resolved customer filters, `limit` clamping, `next_page` keeping the filters, an unknown
//!   customer as an empty page and an unknown cursor as a 400;
//! - setup health: each app's notification URL and status (failing/received/waiting/ready), the
//!   rejected-request window, `credentials_configured` per store, the 24-hour webhook counts, the
//!   `failing` entries (`sending` read as `pending`, failures older than 24 h still listed) and the
//!   SDK versions with support, caveats and 30-day customer counts;
//! - `FULLREVENUE_API_URL` overriding the notification origin;
//! - auth on every route: 401 without a session, 403 for a role or key without the scope, 404 for
//!   another project or an unknown paywall.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;

use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";

/// The fixture.
const SEED: &str = include_str!("sqlite/paywalls_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

/// The `ms()` a golden document carries for an ISO timestamp.
fn ms(value: &str) -> Value {
    json!(ts(value).timestamp_millis())
}

// ---- HTTP helpers ---------------------------------------------------------------------------

const HOST: &str = "api.example.test";
const ADMIN: Option<&str> = Some("fr_session=sess_admin");

async fn call(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .uri(path)
        .header(http::header::HOST, HOST);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, body)
}

fn error_body(kind: &str, message: &str, status: StatusCode) -> Value {
    json!({
        "object": "error",
        "type": kind,
        "message": message,
        "doc_url": format!(
            "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}",
            kind.replace('_', "-")
        ),
        "retryable": status.is_server_error(),
    })
}

fn param_error(message: &str, param: &str) -> Value {
    let mut body = error_body("parameter_error", message, StatusCode::BAD_REQUEST);
    body["param"] = json!(param);
    body
}

fn paywall_base(
    id: &str,
    name: Option<&str>,
    offering_id: Option<&str>,
    created_at: &str,
    published_at: Option<&str>,
    scale: bool,
    revision: i64,
) -> Value {
    json!({
        "object": "paywall",
        "id": id,
        "name": name,
        "offering_id": offering_id,
        "created_at": ms(created_at),
        "published_at": match published_at {
            Some(at) => ms(at),
            None => Value::Null,
        },
        "automatically_scale_font_size": scale,
        "revision": revision,
    })
}

fn offering_json(
    id: &str,
    lookup_key: &str,
    display_name: &str,
    is_current: bool,
    metadata: Value,
    created_at: &str,
    paywall_id: &str,
) -> Value {
    json!({
        "object": "offering",
        "id": id,
        "lookup_key": lookup_key,
        "display_name": display_name,
        "is_current": is_current,
        "created_at": ms(created_at),
        "project_id": "proj_pw",
        "state": "active",
        "paywall_id": paywall_id,
        "metadata": metadata,
    })
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paywalls_transactions_and_setup_health_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the paywalls fixture");
    drop(client);

    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // 1. The paywall list: every paywall, base members only, oldest first.
    let (status, list) = call(&router, "/v2/projects/proj_pw/paywalls", ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list,
        json!({
            "object": "list",
            "items": [
                paywall_base("pw_published", Some("Published only"), Some("ofr_default"),
                    "2026-01-10T00:00:00Z", Some("2026-02-01T00:00:00Z"), true, 2),
                paywall_base("pw_draft", None, None,
                    "2026-01-11T00:00:00Z", None, true, 1),
                paywall_base("pw_changes", Some("Published with changes"), Some("ofr_winback"),
                    "2026-01-12T00:00:00Z", Some("2026-03-01T00:00:00Z"), false, 3),
            ],
            "next_page": null,
            "url": "/v2/projects/proj_pw/paywalls",
        })
    );

    // 2. `limit` and the cursor page: `next_page` keeps the other parameters.
    let (status, first) = call(
        &router,
        "/v2/projects/proj_pw/paywalls?limit=2",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let ids: Vec<&str> = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["pw_published", "pw_draft"]);
    assert_eq!(
        first["next_page"],
        json!("/v2/projects/proj_pw/paywalls?limit=2&starting_after=pw_draft")
    );
    let (status, second) = call(
        &router,
        "/v2/projects/proj_pw/paywalls?limit=2&starting_after=pw_draft",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["items"].as_array().unwrap().len(), 1, "{second}");
    assert_eq!(second["items"][0]["id"], json!("pw_changes"));
    assert_eq!(second["next_page"], Value::Null);
    // An empty `starting_after` is no cursor (the TypeScript's `|| null`), not a 400.
    let (status, again) = call(
        &router,
        "/v2/projects/proj_pw/paywalls?limit=2&starting_after=",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["items"], first["items"]);

    // 3. `expand=items.offering` (what the dashboard sends): the offering without packages, its
    //    `paywall_id` naming this paywall, null without an offering.
    let (status, expanded) = call(
        &router,
        "/v2/projects/proj_pw/paywalls?limit=100&expand=items.offering",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{expanded}");
    assert_eq!(
        expanded["items"][0]["offering"],
        offering_json(
            "ofr_default",
            "default",
            "Standard plans",
            true,
            json!({"tier": "pro"}),
            "2026-01-01T00:00:00Z",
            "pw_published"
        )
    );
    assert_eq!(expanded["items"][1]["offering"], Value::Null);
    assert_eq!(
        expanded["items"][2]["offering"],
        offering_json(
            "ofr_winback",
            "winback",
            "Win-back 50% off",
            false,
            Value::Null,
            "2026-01-01T00:00:01Z",
            "pw_changes"
        )
    );
    assert!(expanded["items"][0].get("components").is_none());

    // 4. One paywall with components and offering: both versions, `state_declarations` always
    //    present, `exit_offers` (not part of the shape) left out.
    let (status, detail) = call(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_changes?expand=components&expand=offering",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(
        detail,
        json!({
            "object": "paywall",
            "id": "pw_changes",
            "name": "Published with changes",
            "offering_id": "ofr_winback",
            "created_at": ms("2026-01-12T00:00:00Z"),
            "published_at": ms("2026-03-01T00:00:00Z"),
            "automatically_scale_font_size": false,
            "revision": 3,
            "offering": offering_json(
                "ofr_winback", "winback", "Win-back 50% off", false, Value::Null,
                "2026-01-01T00:00:01Z", "pw_changes"
            ),
            "components": {
                "published": {
                    "revision": 1,
                    "components_config": {},
                    "default_locale": "en_US",
                    "components_localizations": {},
                    "automatically_scale_font_size": false,
                    "state_declarations": null,
                },
                "draft": {
                    "revision": 3,
                    "components_config": {"stack": {"type": "stack", "children": []}},
                    "default_locale": "en_US",
                    "components_localizations": {
                        "en_US": {"title": "Half price"},
                        "fr_FR": {"title": "Moitié prix"},
                    },
                    "automatically_scale_font_size": false,
                    "state_declarations": {"selected": "annual"},
                },
            },
        })
    );
    // Without expands the detail is the base object only.
    let (status, plain) = call(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_draft",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{plain}");
    assert_eq!(
        plain,
        paywall_base(
            "pw_draft",
            None,
            None,
            "2026-01-11T00:00:00Z",
            None,
            true,
            1
        )
    );
    // `expand=components` alone: the draft is a version, the published side is null.
    let (status, components) = call(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_draft?expand=components",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{components}");
    assert_eq!(components["components"]["published"], Value::Null);
    assert_eq!(components["components"]["draft"]["revision"], json!(1));
    assert!(components.get("offering").is_none());

    // 5. Unknown paywalls and another project's rows are 404s.
    let (status, body) = call(&router, "/v2/projects/proj_pw/paywalls/nope", ADMIN, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Paywall not found.",
            StatusCode::NOT_FOUND
        )
    );
    let (status, body) = call(
        &router,
        "/v2/projects/proj_other/paywalls/pw_published",
        Some("fr_session=sess_outsider"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("Paywall not found."));
    let (status, body) = call(
        &router,
        "/v2/projects/proj_pw/paywalls?starting_after=nope",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "starting_after does not match an object in this list.",
            "starting_after"
        )
    );

    // 6. The AI status: no key configured is the exact document the page reads.
    let (status, ai) = call(&router, "/v2/projects/proj_pw/paywalls/ai", ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{ai}");
    assert_eq!(
        ai,
        json!({
            "object": "paywall_ai",
            "available": false,
            "provider": null,
            "model": null,
            "max_prompt_length": 2000,
        })
    );
    // With a model configured (`FULLREVENUE_PAYWALL_MODEL`/`AI_GATEWAY_API_KEY`) the two members fill.
    let configured = fr_api::router_with_state(
        AppState::with_clock(&url, ts(NOW)).with_paywall_ai(Some(fr_api::PaywallAi {
            provider: "Vercel AI Gateway",
            model: "openai/gpt-6-sol".to_owned(),
        })),
    );
    let (status, ai) = call(&configured, "/v2/projects/proj_pw/paywalls/ai", ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{ai}");
    assert_eq!(ai["available"], json!(true));
    assert_eq!(ai["provider"], json!("Vercel AI Gateway"));
    assert_eq!(ai["model"], json!("openai/gpt-6-sol"));

    // 7. The transaction feed: newest first, the tie ordered by id descending, `ms()` timestamps,
    //    the customer's original app user id, price only with an amount and a currency.
    let (status, feed) = call(&router, "/v2/projects/proj_pw/transactions", ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{feed}");
    assert_eq!(feed["url"], json!("/v2/projects/proj_pw/transactions"));
    assert_eq!(feed["next_page"], Value::Null);
    let ids: Vec<&str> = feed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "txn_a2",
            "txn_b2",
            "txn_b1",
            "txn_c1",
            "txn_a1",
            "txn_d1",
            "txn_d2",
            "txn_tie_b",
            "txn_tie_a",
            "txn_e1"
        ]
    );
    assert_eq!(
        feed["items"][0],
        json!({
            "object": "transaction",
            "id": "txn_a2",
            "customer_id": "user_a",
            "app_id": "app_ios",
            "store": "app_store",
            "store_transaction_id": "2002",
            "product_identifier": "pro_monthly",
            "kind": "renewal",
            "environment": "production",
            "purchased_at": ms("2026-09-01T09:00:00Z"),
            "expires_at": ms("2026-10-01T09:00:00Z"),
            "revenue_in_usd": 9.99,
            "price": {"amount": 9.99, "currency": "USD"},
            "country": null,
        })
    );
    // A refund without a price, a sandbox row, a promo row with no app, a zero-price trial.
    assert_eq!(feed["items"][1]["price"], Value::Null);
    assert_eq!(feed["items"][1]["revenue_in_usd"], json!(-4.99));
    assert_eq!(feed["items"][1]["environment"], json!("sandbox"));
    assert_eq!(
        feed["items"][2]["price"],
        json!({"amount": 4.99, "currency": "EUR"})
    );
    assert_eq!(feed["items"][6]["app_id"], Value::Null);
    assert_eq!(feed["items"][6]["store"], json!("promotional"));
    assert_eq!(
        feed["items"][5]["price"],
        json!({"amount": 0.0, "currency": "USD"})
    );
    assert_eq!(feed["items"][5]["kind"], json!("trial"));
    assert_eq!(feed["items"][9]["country"], json!("US"));

    // 8. `limit`, `starting_after` and the filters: the next page keeps every parameter.
    let (status, page) = call(
        &router,
        "/v2/projects/proj_pw/transactions?limit=3",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(
        page["next_page"],
        json!("/v2/projects/proj_pw/transactions?limit=3&starting_after=txn_b1")
    );
    let (status, page2) = call(
        &router,
        "/v2/projects/proj_pw/transactions?limit=3&starting_after=txn_b1",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page2}");
    let ids: Vec<&str> = page2["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["txn_c1", "txn_a1", "txn_d1"]);
    // The tie: after the higher id comes the lower one.
    let (status, tie) = call(
        &router,
        "/v2/projects/proj_pw/transactions?limit=2&starting_after=txn_tie_b",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{tie}");
    let ids: Vec<&str> = tie["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["txn_tie_a", "txn_e1"]);
    // `limit` clamps like `Number()`: 0 is one row, a non-number is the default.
    let (status, clamped) = call(
        &router,
        "/v2/projects/proj_pw/transactions?limit=0",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{clamped}");
    assert_eq!(clamped["items"].as_array().unwrap().len(), 1);
    assert_eq!(clamped["items"][0]["id"], json!("txn_a2"));
    assert_eq!(
        clamped["next_page"],
        json!("/v2/projects/proj_pw/transactions?limit=0&starting_after=txn_a2")
    );
    let (status, all) = call(
        &router,
        "/v2/projects/proj_pw/transactions?limit=abc",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert_eq!(all["items"].as_array().unwrap().len(), 10);

    // Environment and customer filters.
    let (status, sandbox) = call(
        &router,
        "/v2/projects/proj_pw/transactions?environment=sandbox&limit=100",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sandbox}");
    let ids: Vec<&str> = sandbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["txn_b2", "txn_b1"]);
    let (status, production) = call(
        &router,
        "/v2/projects/proj_pw/transactions?environment=production&limit=100",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{production}");
    assert_eq!(production["items"].as_array().unwrap().len(), 8);
    // An empty environment is no filter (the TypeScript's `|| undefined`).
    let (status, no_filter) = call(
        &router,
        "/v2/projects/proj_pw/transactions?environment=&limit=100",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{no_filter}");
    assert_eq!(no_filter["items"].as_array().unwrap().len(), 10);
    for (customer, expected) in [
        ("user_a", vec!["txn_a2", "txn_a1", "txn_e1"]),
        // The same customer through an alias.
        ("user_a_alias", vec!["txn_a2", "txn_a1", "txn_e1"]),
        ("user_b", vec!["txn_b2", "txn_b1"]),
    ] {
        let (status, filtered) = call(
            &router,
            &format!("/v2/projects/proj_pw/transactions?customer={customer}"),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{customer}: {filtered}");
        let ids: Vec<&str> = filtered["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, expected, "{customer}");
    }
    // An unknown app user id is an empty page, not a 404.
    let (status, none) = call(
        &router,
        "/v2/projects/proj_pw/transactions?customer=nobody",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{none}");
    assert_eq!(none["items"], json!([]));
    assert_eq!(none["next_page"], Value::Null);
    // Another project's transactions never leak.
    let (status, other) = call(
        &router,
        "/v2/projects/proj_other/transactions",
        Some("fr_session=sess_outsider"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{other}");
    assert_eq!(other["items"][0]["id"], json!("txn_other"));
    assert_eq!(other["items"].as_array().unwrap().len(), 1);
    // Parameter failures, in the TypeScript's order: environment first, then the cursor.
    let (status, body) = call(
        &router,
        "/v2/projects/proj_pw/transactions?environment=staging",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error("environment must be sandbox or production.", "environment")
    );
    let (status, body) = call(
        &router,
        "/v2/projects/proj_pw/transactions?starting_after=nope",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "starting_after does not match a transaction in this project.",
            "starting_after"
        )
    );

    // 9. Setup health: the full document the Overview panel reads.
    let (status, health) = call(&router, "/v2/projects/proj_pw/setup_health", ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{health}");
    assert_eq!(
        health,
        json!({
            "object": "setup_health",
            "project_id": "proj_pw",
            "checked_at": ms(NOW),
            "apps": [
                {
                    "id": "app_ios",
                    "name": "Scanner iOS",
                    "type": "app_store",
                    "notification_url": format!("https://{HOST}/v1/notifications/apple/app_ios"),
                    "last_notification_at": ms("2026-08-20T00:00:00Z"),
                    "last_notification_received_at": ms("2026-08-31T00:00:00Z"),
                    "last_notification_error": {
                        "at": ms("2026-08-31T00:00:00Z"),
                        "type": "DID_RENEW",
                        "message": "Bundle ID mismatch",
                    },
                    "notification_status": "failing",
                    "rejected_requests": {
                        "last_24h": 1,
                        "last": {"at": ms("2026-08-31T18:00:00Z"), "message": "Invalid signature"},
                    },
                    "credentials_configured": false,
                },
                {
                    "id": "app_play",
                    "name": "Scanner Android",
                    "type": "play_store",
                    "notification_url": format!("https://{HOST}/v1/notifications/google/app_play"),
                    "last_notification_at": Value::Null,
                    "last_notification_received_at": Value::Null,
                    "last_notification_error": Value::Null,
                    "notification_status": "waiting",
                    "rejected_requests": {"last_24h": 0, "last": Value::Null},
                    "credentials_configured": true,
                },
                {
                    "id": "app_test",
                    "name": "Test Store",
                    "type": "test_store",
                    "notification_url": Value::Null,
                    "last_notification_at": Value::Null,
                    "last_notification_received_at": Value::Null,
                    "last_notification_error": Value::Null,
                    "notification_status": "waiting",
                    "rejected_requests": {"last_24h": 0, "last": Value::Null},
                    "credentials_configured": true,
                },
                {
                    "id": "app_stripe",
                    "name": "Web (Stripe)",
                    "type": "stripe",
                    "notification_url": format!("https://{HOST}/v1/notifications/stripe/app_stripe"),
                    "last_notification_at": Value::Null,
                    "last_notification_received_at": ms("2026-08-30T12:00:00Z"),
                    "last_notification_error": Value::Null,
                    "notification_status": "received",
                    "rejected_requests": {"last_24h": 0, "last": Value::Null},
                    "credentials_configured": true,
                },
                {
                    "id": "app_paddle",
                    "name": "Web (Paddle)",
                    "type": "paddle",
                    "notification_url": format!("https://{HOST}/v1/notifications/paddle/app_paddle"),
                    "last_notification_at": Value::Null,
                    "last_notification_received_at": Value::Null,
                    "last_notification_error": Value::Null,
                    "notification_status": "waiting",
                    "rejected_requests": {"last_24h": 0, "last": Value::Null},
                    "credentials_configured": false,
                },
            ],
            "webhooks": {
                "total": 3,
                "attempted_24h": 3,
                "delivered_24h": 1,
                "failed_24h": 1,
                "pending": 2,
                "delivered_percent_24h": 33.3,
                "failing": [
                    {
                        "id": "wh_bad",
                        "name": "Failing hook",
                        "url": "https://hooks.example.com/fail?x=1",
                        "last_status": Value::Null,
                        "last_error": "timeout",
                        "last_attempt_at": ms("2026-09-01T11:05:00Z"),
                        "delivery_status": "pending",
                    },
                    {
                        "id": "wh_old",
                        "name": "Old failure",
                        "url": "https://example.com/hooks/old",
                        "last_status": 500,
                        "last_error": "HTTP 500",
                        "last_attempt_at": ms("2026-08-30T00:00:00Z"),
                        "delivery_status": "failed",
                    },
                ],
            },
            "sdk_versions": [
                {
                    "app_id": "app_ios",
                    "platform": "iOS",
                    "platform_flavor": "native",
                    "platform_flavor_version": Value::Null,
                    "sdk_version": "5.92.0",
                    "support": "verified",
                    "caveats": [
                        "Trusted Entitlements: the stock SDK checks RevenueCat's signing key, so keep entitlement verification off (the default) or switch to the FullRevenue fork."
                    ],
                    "customers_30d": 3,
                    "platform_version": "18.0",
                    "app_version": "3.4.1",
                    "app_build": "341",
                    "bundle_id": "com.example.scanner",
                    "last_app_user_id": "user_a",
                    "first_seen_at": ms("2026-08-01T00:00:00Z"),
                    "last_seen_at": ms("2026-09-01T10:00:00Z"),
                },
                {
                    "app_id": Value::Null,
                    "platform": "android",
                    "platform_flavor": "flutter",
                    "platform_flavor_version": "3.24.0",
                    "sdk_version": "10.24.0",
                    "support": "verified",
                    "caveats": [
                        "Trusted Entitlements: the stock SDK checks RevenueCat's signing key, so keep entitlement verification off (the default) or switch to the FullRevenue fork.",
                        "Paywall and ad events from the stock Android SDK still go to RevenueCat, not to this server.",
                    ],
                    "customers_30d": 1,
                    "platform_version": Value::Null,
                    "app_version": Value::Null,
                    "app_build": Value::Null,
                    "bundle_id": Value::Null,
                    "last_app_user_id": Value::Null,
                    "first_seen_at": ms("2026-08-02T00:00:00Z"),
                    "last_seen_at": ms("2026-09-01T09:00:00Z"),
                },
                {
                    "app_id": "app_test",
                    "platform": "web",
                    "platform_flavor": "flutter",
                    "platform_flavor_version": Value::Null,
                    "sdk_version": "1.0.0",
                    "support": "untested",
                    "caveats": [
                        "Trusted Entitlements: the stock SDK checks RevenueCat's signing key, so keep entitlement verification off (the default) or switch to the FullRevenue fork.",
                        "Flutter web ignores setProxyURL in the stock SDK; use the FullRevenue fork on the web.",
                    ],
                    "customers_30d": 0,
                    "platform_version": Value::Null,
                    "app_version": Value::Null,
                    "app_build": Value::Null,
                    "bundle_id": Value::Null,
                    "last_app_user_id": Value::Null,
                    "first_seen_at": ms("2026-08-03T00:00:00Z"),
                    "last_seen_at": ms("2026-08-31T09:00:00Z"),
                },
                {
                    "app_id": "app_ios",
                    "platform": "iOS",
                    "platform_flavor": "native",
                    "platform_flavor_version": Value::Null,
                    "sdk_version": "4.0.0",
                    "support": "untested",
                    "caveats": [
                        "Trusted Entitlements: the stock SDK checks RevenueCat's signing key, so keep entitlement verification off (the default) or switch to the FullRevenue fork."
                    ],
                    "customers_30d": 0,
                    "platform_version": Value::Null,
                    "app_version": Value::Null,
                    "app_build": Value::Null,
                    "bundle_id": Value::Null,
                    "last_app_user_id": Value::Null,
                    "first_seen_at": ms("2026-07-01T00:00:00Z"),
                    "last_seen_at": ms("2026-08-30T00:00:00Z"),
                },
            ],
        })
    );

    // `FULLREVENUE_API_URL` wins over the request's origin, trailing slashes trimmed.
    let configured = fr_api::router_with_state(
        AppState::with_clock(&url, ts(NOW))
            .with_api_url(Some("https://api.fullrevenue.test/".to_owned())),
    );
    let (status, health) = call(
        &configured,
        "/v2/projects/proj_pw/setup_health",
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{health}");
    assert_eq!(
        health["apps"][0]["notification_url"],
        json!("https://api.fullrevenue.test/v1/notifications/apple/app_ios")
    );
    // A project with no rows still answers every member.
    let (status, empty) = call(
        &router,
        "/v2/projects/proj_other/setup_health",
        Some("fr_session=sess_outsider"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty["apps"].as_array().unwrap().len(), 1);
    assert_eq!(empty["webhooks"]["total"], 0);
    assert_eq!(empty["webhooks"]["delivered_percent_24h"], Value::Null);
    assert_eq!(empty["webhooks"]["failing"], json!([]));

    // 10. Auth, in the middleware's order: missing session, role, membership, then the scope.
    for path in [
        "/v2/projects/proj_pw/paywalls",
        "/v2/projects/proj_pw/paywalls/pw_published",
        "/v2/projects/proj_pw/paywalls/ai",
        "/v2/projects/proj_pw/transactions",
        "/v2/projects/proj_pw/setup_health",
    ] {
        let (status, body) = call(&router, path, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(
            body["message"],
            json!("Missing API key. Send Authorization: Bearer <secret key>."),
            "{path}"
        );
        let (status, _) = call(&router, path, Some("fr_session=sess_expired"), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        let (status, _) = call(&router, path, Some("fr_session=sess_viewer"), None).await;
        assert_eq!(status, StatusCode::OK, "viewer reads {path}");
        let (status, body) = call(&router, path, Some("fr_session=sess_member"), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(
            body["message"],
            json!("Your role in this project (member) does not allow this. Ask a project admin."),
            "{path}"
        );
        let (status, body) = call(&router, path, Some("fr_session=sess_outsider"), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(body["message"], json!("Project not found."), "{path}");
    }
    // Secret keys: each route's own scope.
    let (status, _) = call(
        &router,
        "/v2/projects/proj_pw/paywalls",
        None,
        Some("Bearer sk_offering_test"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &router,
        "/v2/projects/proj_pw/paywalls/pw_published",
        None,
        Some("Bearer sk_none_test"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): project_configuration:offerings:read.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, _) = call(
        &router,
        "/v2/projects/proj_pw/transactions",
        None,
        Some("Bearer sk_purchases_test"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &router,
        "/v2/projects/proj_pw/transactions",
        None,
        Some("Bearer sk_offering_test"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): customer_information:purchases:read.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, _) = call(
        &router,
        "/v2/projects/proj_pw/setup_health",
        None,
        Some("Bearer sk_apps_test"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Another project's key is a 404 before any lookup.
    let (status, body) = call(
        &router,
        "/v2/projects/proj_pw/paywalls",
        None,
        Some("Bearer sk_other_test"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["message"], json!("Project not found."));
}
