#![recursion_limit = "512"]

//! The API v2 audiences against a real database: the saved audiences (list, detail, create, update,
//! delete and their 409s), `filter_options`, the preview counts and sample, and the Customers list
//! with an audience or the condition builder's rules.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`](customers_seed.sql) (40
//! customers, seven saved audiences, a targeting rule, an experiment and a win-back campaign) and
//! calls the axum router with `tower::ServiceExt::oneshot`, exactly like the Worker adapter will.
//!
//! What it proves:
//! - the audience shape (`customer_list_id`, `rules` echoed as stored, `created_at`/`updated_at`),
//!   its expands (`stats`, `customer_sample`, `used_by`) and the list order;
//! - create (201), update (200, `updated_at` moves), delete (200) and the 409s naming the targeting
//!   rule, the experiment and the win-back campaign;
//! - `filter_options`: attribution values by name, custom attributes with `cardinality_exceeded`,
//!   `latestProduct`, the default field order and the 400 for a field without options;
//! - the preview's exact counts and its ten most recently seen members;
//! - the Customers list through a saved audience and through `rules=`, with sorting, pagination,
//!   the exact summary cards, the CSV export, and the 400/404 edges;
//! - auth: 401 without a session, 403 for a role or key without the scope, 404 for another project
//!   and an unknown audience, 400 for every malformed body.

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

/// The customer fixture; also applied by hand to compare against the TypeScript server.
const SEED: &str = include_str!("sqlite/customers_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

/// `new Date(value).getTime()`.
fn ms(value: &str) -> i64 {
    ts(value).timestamp_millis()
}

// ---- HTTP helpers ---------------------------------------------------------------------------

async fn call(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
) -> (StatusCode, Value) {
    let (status, bytes) = call_raw(router, path, cookie, authorization).await;
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, body)
}

async fn call_raw(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
) -> (StatusCode, Vec<u8>) {
    let mut request = Request::builder().uri(path);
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
    let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, bytes)
}

const ADMIN: Option<&str> = Some("fr_session=sess_admin");

fn path(route: &str) -> String {
    format!("/v2/projects/proj_cust/{route}")
}

/// A v2 error document.
fn error_body(kind: &str, message: &str, status: StatusCode) -> Value {
    json!({
        "object": "error",
        "type": kind,
        "message": message,
        "doc_url": format!("https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}", kind.replace('_', "-")),
        "retryable": status.is_server_error(),
    })
}

fn with_param(mut body: Value, param: &str) -> Value {
    body["param"] = json!(param);
    body
}

fn summary(customers: i64, trialing: i64, paid: i64, revenue: f64) -> Value {
    json!({
        "object": "customer_list_summary",
        "customers": customers,
        "trialing_subscribers": trialing,
        "paid_subscribers": paid,
        "total_revenue_in_usd": revenue,
        "is_approximate": false,
        "is_counting": false,
        "counted_at": ms(NOW),
    })
}

// ---- HTTP helpers for bodies ------------------------------------------------------------------

async fn call_json(
    router: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if body.is_some() {
        request = request.header(http::header::CONTENT_TYPE, "application/json");
    }
    let body = body
        .map(|body| Body::from(body.to_string()))
        .unwrap_or_else(Body::empty);
    let response = router
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, body)
}

async fn get(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    call_json(router, "GET", path, cookie, None).await
}

async fn post(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: &Value,
) -> (StatusCode, Value) {
    call_json(router, "POST", path, cookie, Some(body)).await
}

async fn delete(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    call_json(router, "DELETE", path, cookie, None).await
}

/// `encodeURIComponent`, for a JSON query parameter.
fn enc(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// One `audience` document.
fn audience(
    id: &str,
    name: &str,
    rules: Value,
    created_at: &str,
    updated_at: Option<&str>,
) -> Value {
    json!({
        "object": "audience",
        "id": id,
        "project_id": "proj_cust",
        "customer_list_id": format!("cl{}", &id[3..]),
        "name": name,
        "rules": rules,
        "created_at": ms(created_at),
        "updated_at": updated_at.map(ms),
    })
}

const TRIAL_RULES: &str =
    r#"{"groups":[{"conditions":[{"field":"status","operator":"is","value":"trialing"}]}]}"#;

/// The user_001 list row: the production subscription leads, the latest purchase is the sandbox
/// coins pack.
fn user_001_row() -> Value {
    json!({
        "object": "customer_list_row",
        "id": "user_001",
        "customer_uuid": "cus_0001",
        "email": "one@example.com",
        "subscription_status": "active",
        "auto_renewal_status": "on",
        "first_seen_at": ms("2026-01-01T00:01:00Z"),
        "last_seen_at": ms("2026-01-02T00:01:00Z"),
        "spent_in_usd": 69.97,
        "latest_purchase": {
            "product_id": "coins_100",
            "store": "test_store",
            "purchased_at": ms("2026-08-02T00:00:00Z"),
            "environment": "sandbox",
        },
        "country": "US",
        "platform": "iOS",
    })
}

fn trial_row(n: usize) -> Value {
    json!({
        "object": "customer_list_row",
        "id": format!("user_{n:03}"),
        "customer_uuid": format!("cus_{n:04}"),
        "email": Value::Null,
        "subscription_status": "trialing",
        "auto_renewal_status": "on",
        "first_seen_at": ms(&format!("2026-01-01T00:{n:02}:00Z")),
        "last_seen_at": ms(&format!("2026-01-02T00:{n:02}:00Z")),
        "spent_in_usd": 0.0,
        "latest_purchase": {
            "product_id": "pro_monthly",
            "store": "app_store",
            "purchased_at": ms("2026-08-20T00:00:00Z"),
            "environment": "production",
        },
        "country": Value::Null,
        "platform": Value::Null,
    })
}

fn plain_row(n: usize) -> Value {
    json!({
        "object": "customer_list_row",
        "id": format!("user_{n:03}"),
        "customer_uuid": format!("cus_{n:04}"),
        "email": Value::Null,
        "subscription_status": "none",
        "auto_renewal_status": Value::Null,
        "first_seen_at": ms(&format!("2026-01-01T00:{n:02}:00Z")),
        "last_seen_at": ms(&format!("2026-01-02T00:{n:02}:00Z")),
        "spent_in_usd": 0.0,
        "latest_purchase": Value::Null,
        "country": Value::Null,
        "platform": Value::Null,
    })
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audiences_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the customers and audiences");
    drop(client);

    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // 1. The audience list: oldest first, every expand off.
    let (status, body) = get(&router, &path("audiences"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                audience("audus0000000001", "US customers", json!({
                    "groups": [{ "conditions": [{ "field": "country", "operator": "is", "value": "US" }] }]
                }), "2026-01-10T00:00:00Z", None),
                audience("audtrial0000001", "Trials", json!({
                    "groups": [{ "conditions": [{ "field": "status", "operator": "is", "value": "trialing" }] }]
                }), "2026-01-11T00:00:00Z", None),
                audience("audeveryone0001", "Everyone", json!({ "groups": [] }), "2026-01-12T00:00:00Z", None),
                audience("audemail0000001", "Has an email", json!({
                    "groups": [{ "conditions": [{ "field": "email", "operator": "isNotEmpty" }] }]
                }), "2026-01-13T00:00:00Z", Some("2026-01-13T01:00:00Z")),
                audience("audattrib000001", "Apple Search Ads", json!({
                    "groups": [{ "conditions": [{ "field": "mediaSource", "operator": "is", "value": "Apple Search Ads" }] }]
                }), "2026-01-14T00:00:00Z", None),
                audience("audspend0000001", "Spent 49.99 or more", json!({
                    "groups": [{ "conditions": [{ "field": "totalSpent", "operator": "greaterThanOrEqual", "value": "49.99" }] }]
                }), "2026-01-15T00:00:00Z", None),
                audience("audsandbox00001", "Sandbox buyers", json!({
                    "groups": [{ "conditions": [{ "field": "hasMadeSandboxPurchase", "operator": "is", "value": "true" }] }]
                }), "2026-01-16T00:00:00Z", None),
            ],
            "next_page": Value::Null,
            "url": "/v2/projects/proj_cust/audiences",
        })
    );

    // 2. One audience, with every expand.
    let (status, body) = get(&router, &path("audiences/audus0000000001"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        audience(
            "audus0000000001",
            "US customers",
            json!({
                "groups": [{ "conditions": [{ "field": "country", "operator": "is", "value": "US" }] }]
            }),
            "2026-01-10T00:00:00Z",
            None
        )
    );

    let (status, body) = get(
        &router,
        &path("audiences/audus0000000001?expand=stats,customer_sample,used_by"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut expected = audience(
        "audus0000000001",
        "US customers",
        json!({
            "groups": [{ "conditions": [{ "field": "country", "operator": "is", "value": "US" }] }]
        }),
        "2026-01-10T00:00:00Z",
        None,
    );
    expected["stats"] = json!({
        "total_customers": 1,
        "active_subscriptions": 1,
        "active_trials": 0,
        "total_revenue": 69.97,
        "currency": "USD",
        "is_approximate": false,
    });
    expected["customer_sample"] = json!([{
        "object": "audience_member",
        "app_user_id": "user_001",
        "app_uuid": "cus_0001",
        "email": "one@example.com",
        "first_seen_at": ms("2026-01-01T00:01:00Z"),
        "last_seen_at": ms("2026-01-02T00:01:00Z"),
        "status": "active",
        "total_spent": 69.97,
        "currency": "USD",
        "latest_product_name": "coins_100",
    }]);
    expected["used_by"] = json!({
        "object": "audience_used_by",
        "targeting_rules": [{
            "object": "targeting_rule_reference",
            "id": "trgtus00000001",
            "display_name": "US first",
            "state": "active",
        }],
        "experiments": [],
    });
    assert_eq!(body, expected);

    // The experiment's audience: five trials, ten most recently seen first.
    let (status, body) = get(
        &router,
        &path("audiences/audtrial0000001?expand=stats,customer_sample"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["stats"]["total_customers"], json!(5));
    assert_eq!(body["stats"]["active_subscriptions"], json!(0));
    assert_eq!(body["stats"]["active_trials"], json!(5));
    assert_eq!(body["stats"]["total_revenue"], json!(0.0));
    let sampled: Vec<&str> = body["customer_sample"]
        .as_array()
        .unwrap()
        .iter()
        .map(|member| member["app_user_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        sampled,
        ["user_020", "user_019", "user_018", "user_017", "user_016"]
    );
    assert_eq!(body["customer_sample"][0]["status"], json!("trialing"));
    assert_eq!(
        body["customer_sample"][0]["latest_product_name"],
        json!("pro_monthly")
    );
    let (_, used) = get(
        &router,
        &path("audiences/audtrial0000001?expand=used_by"),
        ADMIN,
    )
    .await;
    assert_eq!(
        used["used_by"],
        json!({
            "object": "audience_used_by",
            "targeting_rules": [],
            "experiments": [{
                "object": "experiment_reference",
                "id": "exp_001",
                "display_name": "Checkout copy",
                "status": "running",
            }],
        })
    );

    // 3. Create: 201, a `aud` id, the rules echoed as sent.
    let created = json!({
        "name": "German buyers",
        "rules": { "groups": [{ "conditions": [{ "field": "country", "operator": "is", "value": "DE" }] }] },
    });
    let (status, body) = post(&router, &path("audiences"), ADMIN, &created).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let created_id = body["id"].as_str().expect("id").to_owned();
    assert!(created_id.starts_with("aud"), "{created_id}");
    assert_eq!(created_id.len(), 15, "{created_id}");
    assert_eq!(
        body,
        audience(
            &created_id,
            "German buyers",
            json!({ "groups": [{ "conditions": [{ "field": "country", "operator": "is", "value": "DE" }] }] }),
            NOW,
            None
        )
    );
    let (status, fetched) = get(&router, &path(&format!("audiences/{created_id}")), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{fetched}");
    assert_eq!(fetched, body);

    // 4. Update: only the sent member changes and `updated_at` moves to the request time.
    let (status, updated) = post(
        &router,
        &path(&format!("audiences/{created_id}")),
        ADMIN,
        &json!({ "name": "German buyers, renamed" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["name"], json!("German buyers, renamed"));
    assert_eq!(updated["rules"], body["rules"]);
    assert_eq!(updated["updated_at"], json!(ms(NOW)));
    let (status, updated) = post(
        &router,
        &path(&format!("audiences/{created_id}")),
        ADMIN,
        &json!({ "rules": { "groups": [{ "conditions": [{ "field": "platform", "operator": "is", "value": "ios" }] }] } }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["name"], json!("German buyers, renamed"));
    assert_eq!(updated["created_at"], json!(ms(NOW)));
    let (status, body) = post(
        &router,
        &path(&format!("audiences/{created_id}")),
        ADMIN,
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        error_body(
            "parameter_error",
            "Send name, rules or both.",
            StatusCode::BAD_REQUEST
        )
    );

    // 5. Delete: 200, then 404.
    let (status, body) = delete(&router, &path(&format!("audiences/{created_id}")), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "audience", "id": created_id, "deleted_at": ms(NOW) })
    );
    let (status, body) = get(&router, &path(&format!("audiences/{created_id}")), ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Audience not found.",
            StatusCode::NOT_FOUND
        )
    );
    let (status, body) = delete(&router, &path(&format!("audiences/{created_id}")), ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // 6. An audience a rule, an experiment or a win-back campaign uses cannot be deleted.
    for (id, message) in [
        (
            "audus0000000001",
            "The audience is used by a targeting rule or an experiment. Remove it there first.",
        ),
        (
            "audtrial0000001",
            "The audience is used by a targeting rule or an experiment. Remove it there first.",
        ),
        (
            "audeveryone0001",
            "The audience is used by the win-back campaign \"Lapsed annual\". Remove it there first.",
        ),
    ] {
        let (status, body) = delete(&router, &path(&format!("audiences/{id}")), ADMIN).await;
        assert_eq!(status, StatusCode::CONFLICT, "{id}: {body}");
        assert_eq!(
            body,
            error_body("resource_already_exists", message, StatusCode::CONFLICT)
        );
    }

    // 7. filter_options: the builder's suggestions.
    let (status, body) = get(
        &router,
        &path("audiences/filter_options?fields=campaign,mediaSource,adGroup,latestProduct,customAttribute:plan"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "audience_filter_field_options",
                    "field": "campaign",
                    "options": [{ "object": "audience_filter_option", "id": "Launch", "display_name": "Launch" }],
                },
                {
                    "object": "audience_filter_field_options",
                    "field": "mediaSource",
                    "options": [{ "object": "audience_filter_option", "id": "Apple Search Ads", "display_name": "Apple Search Ads" }],
                },
                {
                    "object": "audience_filter_field_options",
                    "field": "adGroup",
                    "options": [{ "object": "audience_filter_option", "id": "Group A", "display_name": "Group A" }],
                },
                {
                    "object": "audience_filter_field_options",
                    "field": "latestProduct",
                    "options": [
                        { "object": "audience_filter_option", "id": "prod_monthly", "display_name": "Pro Monthly" },
                        { "object": "audience_filter_option", "id": "prod_annual", "display_name": "Pro Annual" },
                        { "object": "audience_filter_option", "id": "prod_lifetime", "display_name": "Lifetime" },
                        { "object": "audience_filter_option", "id": "prod_coins", "display_name": "100 coins" },
                        { "object": "audience_filter_option", "id": "prod_test", "display_name": "Test Monthly" },
                    ],
                },
                {
                    "object": "audience_filter_field_options",
                    "field": "customAttribute:plan",
                    "options": [{ "object": "audience_filter_option", "id": "vip", "display_name": "vip" }],
                    "cardinality_exceeded": false,
                },
            ],
            "next_page": Value::Null,
            "url": "/v2/projects/proj_cust/audiences/filter_options",
        })
    );

    // Without `fields`: the six attribution fields, in `Object.keys(ATTR)` order.
    let (status, body) = get(&router, &path("audiences/filter_options"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let fields: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["field"].as_str().unwrap())
        .collect();
    assert_eq!(
        fields,
        [
            "mediaSource",
            "campaign",
            "adGroup",
            "ad",
            "keyword",
            "creative"
        ]
    );
    assert_eq!(body["items"][3]["options"][0]["id"], json!("Ad 1"));
    assert_eq!(body["items"][4]["options"][0]["id"], json!("scanner"));
    assert_eq!(body["items"][5]["options"][0]["id"], json!("creative_1"));

    // A plain builder field has no suggestions (only the attribution fields and
    // `customAttribute:` keys do), exactly like `filter_options`'s key lookup.
    let (status, body) = get(
        &router,
        &path("audiences/filter_options?fields=email"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "fields: email has no options.",
                StatusCode::BAD_REQUEST
            ),
            "fields"
        )
    );

    // A field without options is a 400.
    let (status, body) = get(
        &router,
        &path("audiences/filter_options?fields=country"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "fields: country has no options.",
                StatusCode::BAD_REQUEST
            ),
            "fields"
        )
    );

    // 8. The Customers list through a saved audience.
    let (status, body) = get(&router, &path("customer_lists?list=audus0000000001"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [user_001_row()],
            "next_page": Value::Null,
            "url": "/v2/projects/proj_cust/customer_lists",
            "summary": summary(1, 0, 1, 69.97),
        })
    );

    // Pagination: the cursor is the internal customer id, and a sparse audience answers fewer rows
    // than the limit because every customer up to the cursor was checked.
    let (status, body) = get(
        &router,
        &path("customer_lists?list=audtrial0000001&limit=2"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [trial_row(20), trial_row(19)],
            "next_page": "/v2/projects/proj_cust/customer_lists?list=audtrial0000001&limit=2&starting_after=cus_0019",
            "url": "/v2/projects/proj_cust/customer_lists",
            "summary": summary(5, 5, 0, 0.0),
        })
    );
    let (status, body) = get(
        &router,
        &path("customer_lists?list=audtrial0000001&limit=2&starting_after=cus_0019"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"], json!([trial_row(18), trial_row(17)]));
    assert_eq!(
        body["next_page"],
        json!(
            "/v2/projects/proj_cust/customer_lists?list=audtrial0000001&limit=2&starting_after=cus_0017"
        )
    );

    let (status, body) = get(
        &router,
        &path("customer_lists?list=audeveryone0001&limit=3"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut row_040 = plain_row(40);
    row_040["country"] = json!("FR");
    row_040["platform"] = json!("android");
    let mut row_038 = plain_row(38);
    row_038["country"] = json!("DE");
    row_038["platform"] = json!("android");
    let mut row_039 = plain_row(39);
    row_039["platform"] = json!("android");
    assert_eq!(body["items"], json!([row_040, row_039, row_038]));
    assert_eq!(
        body["next_page"],
        json!(
            "/v2/projects/proj_cust/customer_lists?list=audeveryone0001&limit=3&starting_after=cus_0038"
        )
    );
    assert_eq!(body["summary"], summary(40, 5, 15, 499.62));

    // 9. The same scan through `rules=`, including OR groups and the operators the builder emits.
    let (status, body) = get(
        &router,
        &path(&format!(
            "customer_lists?list=all&rules={}",
            enc(TRIAL_RULES)
        )),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["user_020", "user_019", "user_018", "user_017", "user_016"]
    );
    assert_eq!(body["summary"], summary(5, 5, 0, 0.0));

    let or_rules = r#"{"groups":[{"conditions":[{"field":"status","operator":"is","value":"trialing"}]},{"conditions":[{"field":"email","operator":"isNotEmpty"}]}]}"#;
    let (status, body) = get(
        &router,
        &path(&format!("customer_lists?list=all&rules={}", enc(or_rules))),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "user_030", "user_020", "user_019", "user_018", "user_017", "user_016", "user_002",
            "user_001"
        ]
    );
    assert_eq!(body["summary"], summary(8, 5, 2, 139.94));

    let spend_rules = r#"{"groups":[{"conditions":[{"field":"totalSpent","operator":"greaterThanOrEqual","value":"49.99"}]}]}"#;
    let (status, body) = get(
        &router,
        &path(&format!(
            "customer_lists?list=audspend0000001&rules={}",
            enc(spend_rules)
        )),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["user_030", "user_029", "user_001"]);
    assert_eq!(body["summary"], summary(3, 0, 1, 169.95));

    let sandbox_rules = r#"{"groups":[{"conditions":[{"field":"hasMadeSandboxPurchase","operator":"is","value":"true"}]}]}"#;
    let (status, body) = get(
        &router,
        &path(&format!(
            "customer_lists?list=allsandbox&rules={}",
            enc(sandbox_rules)
        )),
        ADMIN,
    )
    .await;
    // An unknown `list` is a 404 before the rules are evaluated, like `resolve` returning null.
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, body) = get(
        &router,
        &path(&format!(
            "customer_lists?list=all&rules={}",
            enc(sandbox_rules)
        )),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "user_032", "user_031", "user_028", "user_027", "user_026", "user_001"
        ]
    );
    assert_eq!(body["summary"], summary(6, 0, 1, 69.97));

    // Case-insensitive values, `isNot`, `isEmpty`, version comparison and an attribution field.
    for (rules, expected) in [
        (
            r#"{"groups":[{"conditions":[{"field":"country","operator":"is","value":"us"}]}]}"#,
            vec!["user_001"],
        ),
        (
            r#"{"groups":[{"conditions":[{"field":"status","operator":"isNot","value":"never"},{"field":"hasMadeNonSubscriptionPurchase","operator":"is","value":"true"}]}]}"#,
            vec!["user_032", "user_031", "user_030", "user_029", "user_001"],
        ),
        (
            r#"{"groups":[{"conditions":[{"field":"sdkVersion","operator":"greaterThan","value":"4.9"}]}]}"#,
            vec!["user_002"],
        ),
        (
            r#"{"groups":[{"conditions":[{"field":"mediaSource","operator":"is","value":"Apple Search Ads"}]}]}"#,
            vec!["user_001"],
        ),
        (
            r#"{"groups":[{"conditions":[{"field":"customAttribute:plan","operator":"is","value":"vip"}]}]}"#,
            vec!["user_001"],
        ),
        (
            r#"{"groups":[{"conditions":[{"field":"appVersion","operator":"lessThan","value":"2.0.0"}]}]}"#,
            vec!["user_001"],
        ),
        (
            r#"{"groups":[{"conditions":[{"field":"lastSeenAt","operator":"within","value":"7d"}]}]}"#,
            vec![],
        ),
    ] {
        let (status, body) = get(
            &router,
            &path(&format!("customer_lists?list=all&rules={}", enc(rules))),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{rules}: {body}");
        let ids: Vec<&str> = body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, expected, "{rules}");
    }

    // `isEmpty` selects the 37 customers without an `$email`.
    let (status, body) = get(
        &router,
        &path(&format!(
            "customer_lists?list=all&rules={}",
            enc(r#"{"groups":[{"conditions":[{"field":"email","operator":"isEmpty"}]}]}"#)
        )),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["summary"]["customers"], json!(37));
    assert!(
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["id"] != json!("user_001"))
    );

    // The email filter's members are the three customers with `$email`.
    let (status, body) = get(
        &router,
        &path("customer_lists?list=audemail0000001&limit=100"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 3);
    assert_eq!(body["summary"], summary(3, 0, 2, 139.94));

    // Sorting scans in the sort order and keeps the summary exact.
    let (status, body) = get(
        &router,
        &path("customer_lists?list=audeveryone0001&sort=spent_in_usd&direction=desc&limit=5"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["user_001", "user_030", "user_029", "user_015", "user_014"]
    );
    assert_eq!(body["summary"], summary(40, 5, 15, 499.62));

    // The CSV export of an audience.
    let (status, bytes) = call_raw(
        &router,
        &path("customer_lists/export?list=audtrial0000001"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let csv = String::from_utf8(bytes).expect("utf8");
    assert!(csv.starts_with("app_user_id,email,subscription_status,"));
    let ids: Vec<&str> = csv
        .trim()
        .split("\r\n")
        .skip(1)
        .map(|line| line.split(',').next().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["user_020", "user_019", "user_018", "user_017", "user_016"]
    );

    // 10. The preview.
    let trial_preview = json!({ "rules": { "groups": [{ "conditions": [{ "field": "status", "operator": "is", "value": "trialing" }] }] } });
    let (status, body) = post(
        &router,
        &path("audiences/actions/preview"),
        ADMIN,
        &trial_preview,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "audience_preview",
            "stats": {
                "total_customers": 5,
                "active_subscriptions": 0,
                "active_trials": 5,
                "total_revenue": 0.0,
                "currency": "USD",
                "is_approximate": false,
            },
            "customer_sample": [
                { "object": "audience_member", "app_user_id": "user_020", "app_uuid": "cus_0020", "email": Value::Null,
                  "first_seen_at": ms("2026-01-01T00:20:00Z"), "last_seen_at": ms("2026-01-02T00:20:00Z"),
                  "status": "trialing", "total_spent": 0.0, "currency": "USD", "latest_product_name": "pro_monthly" },
                { "object": "audience_member", "app_user_id": "user_019", "app_uuid": "cus_0019", "email": Value::Null,
                  "first_seen_at": ms("2026-01-01T00:19:00Z"), "last_seen_at": ms("2026-01-02T00:19:00Z"),
                  "status": "trialing", "total_spent": 0.0, "currency": "USD", "latest_product_name": "pro_monthly" },
                { "object": "audience_member", "app_user_id": "user_018", "app_uuid": "cus_0018", "email": Value::Null,
                  "first_seen_at": ms("2026-01-01T00:18:00Z"), "last_seen_at": ms("2026-01-02T00:18:00Z"),
                  "status": "trialing", "total_spent": 0.0, "currency": "USD", "latest_product_name": "pro_monthly" },
                { "object": "audience_member", "app_user_id": "user_017", "app_uuid": "cus_0017", "email": Value::Null,
                  "first_seen_at": ms("2026-01-01T00:17:00Z"), "last_seen_at": ms("2026-01-02T00:17:00Z"),
                  "status": "trialing", "total_spent": 0.0, "currency": "USD", "latest_product_name": "pro_monthly" },
                { "object": "audience_member", "app_user_id": "user_016", "app_uuid": "cus_0016", "email": Value::Null,
                  "first_seen_at": ms("2026-01-01T00:16:00Z"), "last_seen_at": ms("2026-01-02T00:16:00Z"),
                  "status": "trialing", "total_spent": 0.0, "currency": "USD", "latest_product_name": "pro_monthly" },
            ],
        })
    );

    let (status, body) = post(
        &router,
        &path("audiences/actions/preview"),
        ADMIN,
        &json!({ "audience_uuid": "audus0000000001" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["stats"]["total_customers"], json!(1));
    assert_eq!(body["stats"]["active_subscriptions"], json!(1));
    assert_eq!(body["stats"]["total_revenue"], json!(69.97));
    assert_eq!(body["customer_sample"][0]["app_user_id"], json!("user_001"));
    assert_eq!(
        body["customer_sample"][0]["email"],
        json!("one@example.com")
    );

    // Inference's edges: an empty body, an unknown audience, unsupported rules.
    let (status, body) = post(
        &router,
        &path("audiences/actions/preview"),
        ADMIN,
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        error_body("parameter_error", "Invalid input", StatusCode::BAD_REQUEST)
    );
    let (status, body) = post(
        &router,
        &path("audiences/actions/preview"),
        ADMIN,
        &json!({ "audience_uuid": "aud_missing" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = post(
        &router,
        &path("audiences/actions/preview"),
        ADMIN,
        &json!({ "rules": { "groups": [{ "conditions": [{ "field": "shoeSize", "operator": "is", "value": "9" }] }] } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], json!("rules.groups.0.conditions.0.field"));
    let (status, body) = post(
        &router,
        &path("audiences/actions/preview"),
        ADMIN,
        &json!({ "rules": { "groups": [{ "conditions": [{ "field": "country", "operator": "near", "value": "US" }] }] } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], json!("rules.groups.0.conditions.0.operator"));

    // 11. The `rules` and `list` edges of the Customers list.
    let (status, body) = get(&router, &path("customer_lists?list=aud_missing"), ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Audience not found.",
            StatusCode::NOT_FOUND
        )
    );
    for (query, param, message) in [
        (
            "customer_lists?rules=nope",
            "rules",
            "rules must be JSON: {\"groups\":[{\"conditions\":[...]}]}.",
        ),
        ("customer_lists?rules=%7B%7D", "rules", "rules: Required"),
        (
            "customer_lists?rules=%7B%22groups%22%3A%5B%7B%22conditions%22%3A%5B%7B%22field%22%3A%22shoeSize%22%2C%22operator%22%3A%22is%22%2C%22value%22%3A%229%22%7D%5D%7D%5D%7D",
            "rules.groups.0.conditions.0.field",
            "rules.groups.0.conditions.0.field: shoeSize is not supported by this server.",
        ),
        (
            "customer_lists?rules=%7B%22groups%22%3A%5B%7B%22conditions%22%3A%5B%7B%22field%22%3A%22country%22%2C%22operator%22%3A%22near%22%2C%22value%22%3A%22US%22%7D%5D%7D%5D%7D",
            "rules.groups.0.conditions.0.operator",
            "rules.groups.0.conditions.0.operator: unknown operator near.",
        ),
    ] {
        let (status, body) = get(&router, &path(query), ADMIN).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(
            body,
            with_param(
                error_body("parameter_error", message, StatusCode::BAD_REQUEST),
                param
            ),
            "{query}"
        );
    }

    // 12. Auth: sessions by role, a key with one scope, another project and unknown ids.
    let (status, body) = get(&router, &path("audiences"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body,
        error_body(
            "authentication_error",
            "Missing API key. Send Authorization: Bearer <secret key>.",
            StatusCode::UNAUTHORIZED
        )
    );
    let (status, _) = get(&router, &path("audiences"), Some("fr_session=sess_viewer")).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = post(
        &router,
        &path("audiences"),
        Some("fr_session=sess_viewer"),
        &json!({ "name": "x", "rules": { "groups": [] } }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Your role in this project (viewer) does not allow this. Ask a project admin.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, body) = call(
        &router,
        &path("audiences"),
        None,
        Some("Bearer sk_customers"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): audiences:audiences:read.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, body) = get(
        &router,
        "/v2/projects/proj_cust/audiences",
        Some("fr_session=sess_outsider"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Project not found.",
            StatusCode::NOT_FOUND
        )
    );
    // Another project's audience is the same 404 as an unknown one.
    let (status, body) = get(&router, &path("audiences/audother0000001"), ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = get(&router, &path("audiences/aud_missing"), ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // 13. Bad bodies: zod's messages, in zod's order.
    for (body, param, message) in [
        (
            json!([]),
            None,
            "Expected object, received array".to_owned(),
        ),
        (json!({}), Some("name"), "name: Required".to_owned()),
        (
            json!({ "name": "" }),
            Some("name"),
            "name: String must contain at least 1 character(s)".to_owned(),
        ),
        (
            json!({ "name": 3 }),
            Some("name"),
            "name: Expected string, received number".to_owned(),
        ),
        (
            json!({ "name": "x" }),
            Some("rules"),
            "rules: Required".to_owned(),
        ),
        (
            json!({ "name": "x", "rules": { "groups": "all" } }),
            Some("rules.groups"),
            "rules.groups: Expected array, received string".to_owned(),
        ),
        (
            json!({ "name": "x", "rules": { "groups": [] }, "extra": 1 }),
            None,
            "Unrecognized key(s) in object: 'extra'".to_owned(),
        ),
        (
            json!({ "name": "x", "rules": { "groups": [{ "conditions": [ { "field": "", "operator": "is" } ] }] } }),
            Some("rules.groups.0.conditions.0.field"),
            "rules.groups.0.conditions.0.field: String must contain at least 1 character(s)"
                .to_owned(),
        ),
        (
            json!({ "name": "x", "rules": { "groups": [{ "conditions": [ { "field": "country", "operator": "is", "value": 3 } ] }] } }),
            Some("rules.groups.0.conditions.0.value"),
            "rules.groups.0.conditions.0.value: Expected string, received number".to_owned(),
        ),
    ] {
        let (status, body) = post(&router, &path("audiences"), ADMIN, &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        let expected = match param {
            Some(param) => with_param(
                error_body("parameter_error", &message, StatusCode::BAD_REQUEST),
                param,
            ),
            None => error_body("parameter_error", &message, StatusCode::BAD_REQUEST),
        };
        assert_eq!(body, expected, "{body}");
    }

    // The array limits: 20 groups and 50 conditions per group.
    let conditions: Vec<Value> = (0..51)
        .map(|i| json!({ "field": "country", "operator": "is", "value": format!("C{i}") }))
        .collect();
    let (status, body) = post(
        &router,
        &path("audiences"),
        ADMIN,
        &json!({ "name": "x", "rules": { "groups": [{ "conditions": conditions }] } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], json!("rules.groups.0.conditions"));
    assert_eq!(
        body["message"],
        json!("rules.groups.0.conditions: Array must contain at most 50 element(s)")
    );
    let groups: Vec<Value> = (0..21)
        .map(|_| json!({ "conditions": [{ "field": "country", "operator": "is", "value": "US" }] }))
        .collect();
    let (status, body) = post(
        &router,
        &path("audiences"),
        ADMIN,
        &json!({ "name": "x", "rules": { "groups": groups } }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], json!("rules.groups"));
    assert_eq!(
        body["message"],
        json!("rules.groups: Array must contain at most 20 element(s)")
    );

    // Malformed JSON is the shared `readJson` error.
    let request = Request::builder()
        .method("POST")
        .uri(path("audiences"))
        .header(http::header::COOKIE, "fr_session=sess_admin")
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(Body::from("{"))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        error_body(
            "invalid_request",
            "The request body is not valid JSON.",
            StatusCode::BAD_REQUEST
        )
    );
}

/// `customer-scale.test.ts`, "background counts above the in-request limit": with the inline
/// limit below the project's size, the preview and an audience list answer "counting", the tick
/// counts in resumable pages, and the stored counts then equal the in-request ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn background_counts_above_the_inline_limit() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the customers and audiences");

    let inline = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));
    let small =
        fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)).with_count_inline_limit(1));
    let trials = json!({ "rules": { "groups": [{ "conditions": [{ "field": "status", "operator": "is", "value": "trialing" }] }] } });
    let list = path("customer_lists?list=audtrial0000001&limit=2");

    let (status, exact_preview) =
        post(&inline, &path("audiences/actions/preview"), ADMIN, &trials).await;
    assert_eq!(status, StatusCode::OK, "{exact_preview}");
    let (_, exact_list) = get(&inline, &list, ADMIN).await;

    // First request: nothing stored yet, so zero totals and "counting"; rows do not wait.
    let (status, before) = post(&small, &path("audiences/actions/preview"), ADMIN, &trials).await;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert_eq!(
        before["stats"],
        json!({
            "total_customers": 0,
            "active_subscriptions": 0,
            "active_trials": 0,
            "total_revenue": 0.0,
            "currency": "USD",
            "is_approximate": true,
        })
    );
    let (_, before_list) = get(&small, &list, ADMIN).await;
    assert_eq!(before_list["summary"]["is_counting"], true);
    assert_eq!(before_list["summary"]["counted_at"], Value::Null);
    assert_eq!(before_list["summary"]["customers"], 0);
    assert_eq!(before_list["items"], exact_list["items"]);

    // A tiny budget: each run counts one page of 10 and saves its place.
    let mut runs = 0;
    let mut finished = 0;
    while finished < 2 {
        runs += 1;
        assert!(runs < 50, "the counts never finished");
        let ticks = std::sync::atomic::AtomicI64::new(0);
        let clock = || ticks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let run = fr_api::customer_counts::run_count_jobs(&client, ts(NOW), 1, 10, &clock)
            .await
            .expect("count jobs");
        assert!(run.pages <= 1, "{run:?}");
        finished += run.finished;
    }
    // 40 customers in pages of 10, for two counts: each count spans several ticks.
    assert!(runs >= 8, "{runs}");

    let (_, after) = post(&small, &path("audiences/actions/preview"), ADMIN, &trials).await;
    assert_eq!(after["stats"], exact_preview["stats"]);
    let (_, after_list) = get(&small, &list, ADMIN).await;
    assert_eq!(after_list["summary"], exact_list["summary"]);
}
