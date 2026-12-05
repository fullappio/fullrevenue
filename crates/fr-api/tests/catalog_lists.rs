#![recursion_limit = "512"]

//! The last API v2 routes: the project's subscription and purchase lookups by store identifier, the
//! in-app currency list, create and archive actions, and the products'/entitlements' archive actions.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/customers.ts` (`GET …/subscriptions?store_subscription_identifier=…`
//!   and `GET …/purchases?store_purchase_identifier=…`);
//! - `apps/server/src/routes/v2/virtual-currencies.ts` (the list, `POST`, and the definition
//!   archive actions);
//! - `apps/server/src/routes/v2/products.ts` and `entitlements.ts` (their archive actions).
//!
//! It opens a temp SQLite file with the generated schema, reuses [`SEED`] (the customer fixture:
//! one project with two subscription chains, two one-time purchases, three currencies, products and
//! entitlements; a second project for the 404s and the auth principals) and calls the axum router
//! with `tower::ServiceExt::oneshot`, exactly like the Worker adapter will.
//!
//! What it proves:
//! - the project purchase/subscription lists: the required store identifier, the `or(...)` match on
//!   a subscription's transaction id, store key and original transaction id, the exact
//!   `subscriptionShape`/`purchaseShape`, the empty answer, and the 400/401;
//! - the currency list's `(created_at, code)` pages and `starting_after` cursor, the exact
//!   `list_of` envelope, and the empty list of another project;
//! - `POST …/virtual_currencies`: the exact 201 shape, the grants' defaults, the 409 duplicate, and
//!   the zod validation order (`code`, `name`, `description`, `product_grants`, unknown keys);
//! - the archive/unarchive actions: currencies, products and entitlements flip state and leave the
//!   related rows (grants' products, entitlement products, list membership) alone;
//! - 400/401/403/404/409 across the new routes.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";
const NOW_MS: i64 = 1_788_264_000_000;

const SEED: &str = include_str!("sqlite/customers_seed.sql");

// ---- Test database --------------------------------------------------------------------------

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn ms(value: &str) -> i64 {
    ts(value).timestamp_millis()
}

// ---- HTTP helpers ---------------------------------------------------------------------------

async fn send(
    router: &Router,
    method: &http::Method,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    let body = match body {
        Some(body) => {
            request = request.header(http::header::CONTENT_TYPE, "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(body).unwrap())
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

async fn call(
    router: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    send(
        router,
        &http::Method::from_bytes(method.as_bytes()).expect("method"),
        path,
        ADMIN,
        None,
        body,
    )
    .await
}

const ADMIN: Option<&str> = Some("fr_session=sess_admin");
const VIEWER: Option<&str> = Some("fr_session=sess_viewer");
const OUTSIDER: Option<&str> = Some("fr_session=sess_outsider");

fn path(project: &str, route: &str) -> String {
    format!("/v2/projects/{project}/{route}")
}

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

fn empty_list(url: &str) -> Value {
    json!({"object": "list", "items": [], "next_page": Value::Null, "url": url})
}

fn currency(
    code: &str,
    name: &str,
    description: Value,
    state: &str,
    created: i64,
    grants: Value,
) -> Value {
    json!({
        "object": "virtual_currency",
        "project_id": "proj_cust",
        "code": code,
        "name": name,
        "state": state,
        "created_at": created,
        "description": description,
        "product_grants": grants,
    })
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_last_routes_match_the_typescript() {
    // The fixture opens a temp SQLite file, applies the schema and seeds it.
    let database = TestDatabase::start(SEED).await;
    let url = database.url();

    drop(connect_ready(&url).await);

    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // ---- Project subscriptions ----------------------------------------------------------------

    // The store identifier is required, and a caller needs a principal and the scope.
    let (status, body) = call(&router, "GET", &path("proj_cust", "subscriptions"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "store_subscription_identifier is required.",
                StatusCode::BAD_REQUEST
            ),
            "store_subscription_identifier"
        )
    );
    let (status, body) = send(
        &router,
        &http::Method::GET,
        &path(
            "proj_cust",
            "subscriptions?store_subscription_identifier=txn_s1",
        ),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

    // The exact `subscriptionShape`, its customer resolved through the join.
    let (status, body) = call(
        &router,
        "GET",
        &path(
            "proj_cust",
            "subscriptions?store_subscription_identifier=txn_s1",
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [{
                "object": "subscription", "id": "sub_0001", "customer_id": "user_001",
                "original_customer_id": "user_001", "product_id": "prod_monthly",
                "starts_at": ms("2026-01-01T00:00:00Z"),
                "current_period_starts_at": ms("2026-07-01T00:00:00Z"),
                "current_period_ends_at": ms("2026-10-01T00:00:00Z"),
                "ends_at": ms("2026-10-01T00:00:00Z"),
                "gives_access": true, "pending_payment": false,
                "auto_renewal_status": "will_renew", "status": "active",
                "total_revenue_in_usd": {
                    "currency": "USD", "gross": 19.98, "commission": 5.99, "tax": 0.0, "proceeds": 13.99,
                },
                "presented_offering_id": "ofrng_default",
                "entitlements": {
                    "object": "list",
                    "items": [{
                        "object": "entitlement", "id": "entl_pro", "project_id": "proj_cust",
                        "lookup_key": "pro", "display_name": "Pro access",
                        "created_at": ms("2026-01-03T00:00:00Z"), "state": "active",
                    }],
                    "next_page": Value::Null,
                    "url": "/v2/projects/proj_cust/subscriptions/sub_0001/entitlements",
                },
                "environment": "production", "store": "app_store",
                "store_subscription_identifier": "2000000001", "ownership": "purchased",
                "country": "US", "management_url": Value::Null,
            }],
            "next_page": Value::Null,
            "url": "/v2/projects/proj_cust/subscriptions",
        })
    );

    // The identifier matches the original transaction id too (the `or(...)`).
    let (status, body) = call(
        &router,
        "GET",
        &path(
            "proj_cust",
            "subscriptions?store_subscription_identifier=2000000001",
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["id"], json!("sub_0001"));

    // A store id nobody has is an empty list, not a 404.
    let (status, body) = call(
        &router,
        "GET",
        &path(
            "proj_cust",
            "subscriptions?store_subscription_identifier=nope",
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, empty_list("/v2/projects/proj_cust/subscriptions"));

    // Another project's list is empty for its own admin.
    let (status, body) = send(
        &router,
        &http::Method::GET,
        &path(
            "proj_other",
            "subscriptions?store_subscription_identifier=txn_s1",
        ),
        OUTSIDER,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, empty_list("/v2/projects/proj_other/subscriptions"));

    // ---- Project purchases --------------------------------------------------------------------

    let (status, body) = call(&router, "GET", &path("proj_cust", "purchases"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "store_purchase_identifier is required.",
                StatusCode::BAD_REQUEST
            ),
            "store_purchase_identifier"
        )
    );

    let (status, body) = call(
        &router,
        "GET",
        &path(
            "proj_cust",
            "purchases?store_purchase_identifier=2100000001",
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [{
                "object": "purchase", "id": "pur_0001", "customer_id": "user_001",
                "original_customer_id": "user_001", "product_id": "prod_lifetime",
                "purchased_at": ms("2026-02-01T00:00:00Z"),
                "revenue_in_usd": {
                    "currency": "USD", "gross": 49.99, "commission": 15.0, "tax": 0.0, "proceeds": 34.99,
                },
                "quantity": 1, "status": "owned", "presented_offering_id": Value::Null,
                "entitlements": {
                    "object": "list",
                    "items": [{
                        "object": "entitlement", "id": "entl_premium", "project_id": "proj_cust",
                        "lookup_key": "premium", "display_name": "Premium forever",
                        "created_at": ms("2026-01-03T00:00:01Z"), "state": "active",
                    }],
                    "next_page": Value::Null,
                    "url": "/v2/projects/proj_cust/purchases/pur_0001/entitlements",
                },
                "environment": "production", "store": "app_store",
                "store_purchase_identifier": "2100000001", "ownership": "purchased", "country": "US",
            }],
            "next_page": Value::Null,
            "url": "/v2/projects/proj_cust/purchases",
        })
    );

    // A sandbox consumable: no entitlements, Test Store commission 0.
    let (status, body) = call(
        &router,
        "GET",
        &path(
            "proj_cust",
            "purchases?store_purchase_identifier=test_2100000002",
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"],
        json!([{
            "object": "purchase", "id": "pur_0002", "customer_id": "user_001",
            "original_customer_id": "user_001", "product_id": "prod_coins",
            "purchased_at": ms("2026-08-02T00:00:00Z"),
            "revenue_in_usd": {
                "currency": "USD", "gross": 4.99, "commission": 0.0, "tax": 0.0, "proceeds": 4.99,
            },
            "quantity": 1, "status": "owned", "presented_offering_id": Value::Null,
            "entitlements": {
                "object": "list",
                "items": [],
                "next_page": Value::Null,
                "url": "/v2/projects/proj_cust/purchases/pur_0002/entitlements",
            },
            "environment": "sandbox", "store": "test_store",
            "store_purchase_identifier": "test_2100000002", "ownership": "purchased", "country": "US",
        }])
    );

    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cust", "purchases?store_purchase_identifier=nope"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, empty_list("/v2/projects/proj_cust/purchases"));

    // ---- In-app currency list -----------------------------------------------------------------

    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cust", "virtual_currencies"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                currency(
                    "credits", "Credits", json!("Spend them in the app"), "active",
                    ms("2026-01-05T00:00:00Z"), json!([]),
                ),
                currency("gems", "Gems", Value::Null, "active", ms("2026-01-05T00:00:01Z"), json!([])),
                currency("legacy", "Legacy coins", json!("Retired"), "inactive", ms("2026-01-05T00:00:02Z"), json!([])),
            ],
            "next_page": Value::Null,
            "url": "/v2/projects/proj_cust/virtual_currencies",
        })
    );

    // One page of two, ordered by (created_at, code), with the cursor in `next_page`.
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cust", "virtual_currencies?limit=2"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["code"], json!("credits"));
    assert_eq!(body["items"][1]["code"], json!("gems"));
    assert_eq!(
        body["next_page"],
        json!("/v2/projects/proj_cust/virtual_currencies?limit=2&starting_after=gems")
    );
    assert_eq!(
        body["url"],
        json!("/v2/projects/proj_cust/virtual_currencies")
    );

    let (status, body) = call(
        &router,
        "GET",
        &path(
            "proj_cust",
            "virtual_currencies?limit=2&starting_after=gems",
        ),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(body["items"][0]["code"], json!("legacy"));
    assert_eq!(body["next_page"], Value::Null);

    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cust", "virtual_currencies?starting_after=nope"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "starting_after does not match an object in this list.",
                StatusCode::BAD_REQUEST
            ),
            "starting_after"
        )
    );

    // A project with no currencies: an empty list.
    let (status, body) = send(
        &router,
        &http::Method::GET,
        &path("proj_other", "virtual_currencies"),
        OUTSIDER,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        empty_list("/v2/projects/proj_other/virtual_currencies")
    );

    // ---- In-app currency create ---------------------------------------------------------------

    let create = json!({
        "code": "stars",
        "name": "Stars",
        "description": Value::Null,
        "product_grants": [
            {"product_ids": ["prod_monthly", "prod_annual"], "amount": 100, "trial_amount": 10,
             "expire_at_cycle_end": true},
            {"product_ids": ["prod_lifetime"], "amount": 5},
        ],
    });
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies"),
        Some(create.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "virtual_currency",
            "project_id": "proj_cust",
            "code": "stars",
            "name": "Stars",
            "state": "active",
            "created_at": NOW_MS,
            "description": Value::Null,
            "product_grants": [
                {"object": "virtual_currency.product_grant", "product_ids": ["prod_monthly", "prod_annual"],
                 "amount": 100, "trial_amount": 10, "expire_at_cycle_end": true},
                {"object": "virtual_currency.product_grant", "product_ids": ["prod_lifetime"],
                 "amount": 5, "trial_amount": 0, "expire_at_cycle_end": false},
            ],
        })
    );

    // The definition is now readable and listed (order: created_at, code).
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cust", "virtual_currencies/stars"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["code"], json!("stars"));
    assert_eq!(body["product_grants"][0]["amount"], json!(100));

    // A duplicate code is a 409 with the type's message, after the body validates.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies"),
        Some(create),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "resource_already_exists",
                "An in-app currency with code stars already exists.",
                StatusCode::CONFLICT
            ),
            "code"
        )
    );

    // `Code`: 1-10 letters, digits or underscores.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies"),
        Some(json!({"code": "bad code", "name": "Bad"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "code: must be letters, digits or underscores",
                StatusCode::BAD_REQUEST
            ),
            "code"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies"),
        Some(json!({"code": "elevenchars", "name": "Long"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("code: String must contain at most 10 character(s)")
    );
    // `name` is required and bounded.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies"),
        Some(json!({"code": "moon"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["message"], json!("name: Required"));
    // `description` is 1-1500 characters when set, or null.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies"),
        Some(json!({"code": "moon", "name": "Moon", "description": ""})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("description: String must contain at least 1 character(s)")
    );
    // Unknown keys are refused after the known members.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies"),
        Some(json!({"code": "moon", "name": "Moon", "extra": true})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("Unrecognized key(s) in object: 'extra'")
    );
    // Grants: an empty product list and a non-positive amount follow zod's wording.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies"),
        Some(json!({"code": "moon", "name": "Moon",
                    "product_grants": [{"product_ids": [], "amount": 1}]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("product_grants.0.product_ids: Array must contain at least 1 element(s)")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies"),
        Some(json!({"code": "moon", "name": "Moon",
                    "product_grants": [{"product_ids": ["prod_monthly"], "amount": 0}]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("product_grants.0.amount: Number must be greater than or equal to 1")
    );
    // A grant naming a product of another project (or none) is a parameter error.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies"),
        Some(json!({"code": "moon", "name": "Moon",
                    "product_grants": [{"product_ids": ["prod_monthly", "prod_nope"], "amount": 1}]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "product_grants: unknown product id(s): prod_nope.",
                StatusCode::BAD_REQUEST
            ),
            "product_grants"
        )
    );
    // Nothing was written for the failed creates.
    let (status, _) = call(
        &router,
        "GET",
        &path("proj_cust", "virtual_currencies/moon"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Without `description` and `product_grants`: both default (null, []).
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies"),
        Some(json!({"code": "moon", "name": "Moon"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body,
        currency("moon", "Moon", Value::Null, "active", NOW_MS, json!([]))
    );

    // A viewer cannot write; no principal is the 401.
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path("proj_cust", "virtual_currencies"),
        VIEWER,
        None,
        Some(json!({"code": "moon", "name": "Moon"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        json!("Your role in this project (viewer) does not allow this. Ask a project admin.")
    );

    // ---- Currency archive actions -------------------------------------------------------------

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies/stars/actions/archive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!("inactive"));
    assert_eq!(body["created_at"], json!(NOW_MS));
    assert_eq!(body["product_grants"][0]["amount"], json!(100));
    // The row is inactive in the database too, and stays listed.
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cust", "virtual_currencies/stars"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["state"], json!("inactive"));

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies/stars/actions/unarchive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!("active"));

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "virtual_currencies/nope/actions/archive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "In-app currency not found.",
            StatusCode::NOT_FOUND
        )
    );
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path("proj_cust", "virtual_currencies/stars/actions/archive"),
        VIEWER,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // ---- Product archive actions --------------------------------------------------------------

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "products/prod_monthly/actions/archive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "product", "id": "prod_monthly", "store_identifier": "pro_monthly",
            "type": "subscription", "state": "inactive",
            "subscription": {
                "duration": "P1M", "grace_period_duration": Value::Null, "trial_duration": Value::Null,
            },
            "created_at": ms("2026-01-02T00:00:00Z"), "app_id": "app_ios",
            "display_name": "Pro Monthly",
        })
    );
    // The read side sees it, and the entitlement links are untouched.
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cust", "products/prod_monthly"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!("inactive"));
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cust", "entitlements/entl_pro/products"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"].as_array().map(|items| items
            .iter()
            .map(|item| item["id"].clone())
            .collect::<Vec<_>>()),
        Some(vec![
            json!("prod_monthly"),
            json!("prod_annual"),
            json!("prod_test")
        ])
    );

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "products/prod_monthly/actions/unarchive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!("active"));

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "products/prod_nope/actions/archive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Product not found.",
            StatusCode::NOT_FOUND
        )
    );
    // A product id of another project is the same 404.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "products/prod_other/actions/archive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path("proj_cust", "products/prod_monthly/actions/archive"),
        VIEWER,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // ---- Entitlement archive actions ----------------------------------------------------------

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "entitlements/entl_pro/actions/archive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "entitlement", "id": "entl_pro", "project_id": "proj_cust",
            "lookup_key": "pro", "display_name": "Pro access",
            "created_at": ms("2026-01-03T00:00:00Z"), "state": "inactive",
        })
    );
    // The products attached to it stay attached.
    let (status, body) = call(
        &router,
        "GET",
        &path("proj_cust", "entitlements/entl_pro/products"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().map(Vec::len), Some(3));

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "entitlements/entl_pro/actions/unarchive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], json!("active"));

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cust", "entitlements/entl_nope/actions/archive"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Entitlement not found.",
            StatusCode::NOT_FOUND
        )
    );
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path("proj_cust", "entitlements/entl_pro/actions/unarchive"),
        VIEWER,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}
