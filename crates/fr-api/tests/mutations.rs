#![recursion_limit = "512"]

//! The last API v2 mutations against a real database: products, offerings and entitlements' create,
//! update and delete, the customer create, the project delete, the root custom-pay-host pages and
//! the `/v2/*` fallback.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/products.ts` (create, update, delete);
//! - `apps/server/src/routes/v2/offerings.ts` (create, update, delete and the experiment refusal);
//! - `apps/server/src/routes/v2/entitlements.ts` (create, update, delete);
//! - `apps/server/src/routes/v2/customers.ts` (`POST …/customers`);
//! - `apps/server/src/routes/v2/setup.ts` (`DELETE /v2/projects/:project_id`);
//! - `apps/server/src/routes/v2/index.ts` (`r.all("/v2/*")`);
//! - `apps/server/src/routes/pay.ts` (`GET /:project/:slug` and `…/success` at a pay host's root).
//!
//! It opens a temp SQLite file with the generated schema, seeds `catalog_seed.sql`,
//! `catalog_write_seed.sql` and `mutations_seed.sql`, and calls the axum router with
//! `tower::ServiceExt::oneshot`.
//!
//! What it proves:
//! - every mutation's exact document and status (201/200) and the full JSON of create, update and
//!   delete;
//! - the validation messages, in zod's order, with their `param`: the product's type, duration,
//!   price and store rules; the offering's lookup key, name, metadata and current rules; the
//!   entitlement's lookup key and name; the customer's id, attributes and duplicate; the
//!   400/401/403/404/409 of every route;
//! - the catalog invariants: exactly one current offering, a package's products and an entitlement's
//!   products vanish with the product or entitlement, and deleting an offering unlinks its packages
//!   and clears a customer's offering override;
//! - the project delete cascades every project-owned row and stays dashboard-admin only;
//! - the root `/<project>/<slug>` and `/<project>/<slug>/success` pages answer the pay handler (its
//!   own 404 page for an unknown slug), the reserved prefixes stay bare 404s, and `/v2/...` keeps
//!   resolving to its own routes and its JSON 404 fallback.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";
const NOW_MS: i64 = 1_788_264_000_000;

const SEED: &str = include_str!("sqlite/catalog_seed.sql");

const WRITE_SEED: &str = include_str!("sqlite/catalog_write_seed.sql");

const MUTATIONS_SEED: &str = include_str!("sqlite/mutations_seed.sql");

// ---- Test database --------------------------------------------------------------------------

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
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
    let (status, _, _, body) = raw(router, method, path, cookie, authorization, body, &[]).await;
    let body = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&body).unwrap_or_else(|error| panic!("{body}: {error}"))
    };
    (status, body)
}

/// The full answer: status, content type, every header name and the body text.
async fn raw(
    router: &Router,
    method: &http::Method,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<Value>,
    extra_headers: &[(&str, &str)],
) -> (StatusCode, Option<String>, Vec<String>, String) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    for (name, value) in extra_headers {
        request = request.header(*name, *value);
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
    let content_type = response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let headers = response
        .headers()
        .keys()
        .map(|name| name.as_str().to_owned())
        .collect();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        content_type,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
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

async fn html(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
) -> (StatusCode, Option<String>, String) {
    let (status, content_type, _, body) =
        raw(router, &http::Method::GET, path, cookie, None, None, &[]).await;
    (status, content_type, body)
}

const ADMIN: Option<&str> = Some("fr_session=sess_admin");
const VIEWER: Option<&str> = Some("fr_session=sess_viewer");
const DEVELOPER: Option<&str> = Some("fr_session=sess_dev");
const DELETER: Option<&str> = Some("fr_session=sess_del");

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

fn param_error(message: &str, param: &str) -> Value {
    with_param(
        error_body("parameter_error", message, StatusCode::BAD_REQUEST),
        param,
    )
}

async fn count(client: &Client, sql: &str, value: &str) -> i64 {
    client
        .query_one(sql, &[&value])
        .await
        .unwrap_or_else(|error| panic!("{sql}: {error}"))
        .get("n")
}

fn project_path(project: &str) -> String {
    format!("/v2/projects/{project}")
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_and_customer_mutations_match_the_typescript() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();

    let client = connect_ready(&url).await;
    client
        .batch_execute(WRITE_SEED)
        .await
        .expect("seed the writes");
    client
        .batch_execute(MUTATIONS_SEED)
        .await
        .expect("seed the mutations");

    let router = fr_api::router_with_state(
        AppState::with_clock(&url, ts(NOW))
            .with_pay_url(Some("https://pay.fullrevenue.test".to_owned()))
            .with_public_url(Some("https://app.fullrevenue.test".to_owned()))
            .with_api_url(Some("https://api.fullrevenue.test".to_owned())),
    );

    // ---- Auth, scopes and project scoping across the new routes ------------------------------

    for (method, route, message) in [
        (
            "POST",
            "products",
            "This API key is missing the permission(s): project_configuration:products:read_write.",
        ),
        (
            "POST",
            "offerings",
            "This API key is missing the permission(s): \
             project_configuration:offerings:read_write.",
        ),
        (
            "POST",
            "entitlements",
            "This API key is missing the permission(s): \
             project_configuration:entitlements:read_write.",
        ),
        (
            "POST",
            "customers",
            "This API key is missing the permission(s): \
             customer_information:customers:read_write.",
        ),
    ] {
        let (status, body) = send(
            &router,
            &http::Method::from_bytes(method.as_bytes()).unwrap(),
            &path("proj_cat", route),
            None,
            Some("Bearer sk_products_test"),
            None,
        )
        .await;
        // The products key has `products:read`; the other scopes are missing too.
        assert_eq!(status, StatusCode::FORBIDDEN, "{route}: {body}");
        if route == "products" {
            assert_eq!(
                body,
                error_body("authorization_error", message, StatusCode::FORBIDDEN)
            );
        } else {
            assert_eq!(
                body["type"],
                json!("authorization_error"),
                "{route}: {body}"
            );
        }
    }
    // A viewer cannot write.
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path("proj_cat", "products"),
        VIEWER,
        None,
        None,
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
    // No principal at all is the missing-key 401.
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path("proj_cat", "products"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body,
        error_body(
            "authentication_error",
            "Missing API key. Send Authorization: Bearer <secret key>.",
            StatusCode::UNAUTHORIZED
        )
    );
    // Another project's product id answers 404 before any validation.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products/prod_other"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Product not found.",
            StatusCode::NOT_FOUND
        )
    );

    // ---- Products: create ------------------------------------------------------------------

    let created = json!({
        "store_identifier": "  mut_monthly  ",
        "app_id": "app_test",
        "type": "subscription",
        "display_name": null,
        "price_identifier": "ignored",
        "title": "Mut Monthly",
        "subscription": { "duration": " P1M " },
        "test_store_price": { "amount_micros": 4_990_000, "currency": "eur" },
    });
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(created),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let product_id = body["id"].as_str().expect("id").to_owned();
    assert!(product_id.starts_with("prod"), "{product_id}");
    assert_eq!(product_id.len(), 14, "{product_id}");
    assert_eq!(
        body,
        json!({
            "object": "product",
            "id": product_id,
            "store_identifier": "mut_monthly",
            "type": "subscription",
            "state": "active",
            "subscription": { "duration": "P1M", "grace_period_duration": null, "trial_duration": null },
            "created_at": NOW_MS,
            "app_id": "app_test",
            "display_name": "Mut Monthly",
        })
    );
    // The price is the product's default, as a row and on the product.
    let row = client
        .query_one(
            "select test_store_price_micros, test_store_price_currency from products where id = $1",
            &[&product_id],
        )
        .await
        .unwrap();
    assert_eq!(
        row.get::<_, Option<i64>>("test_store_price_micros"),
        Some(4_990_000)
    );
    assert_eq!(
        row.get::<_, Option<String>>("test_store_price_currency")
            .as_deref(),
        Some("EUR")
    );
    assert_eq!(
        count(
            &client,
            "select count(*)::bigint as n from product_prices where product_id = $1",
            &product_id
        )
        .await,
        1
    );

    // A duplicate store identifier for the same app is a 409 naming `store_identifier`.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(json!({ "store_identifier": "mut_monthly", "app_id": "app_test", "type": "consumable" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "resource_already_exists",
                "A product with store_identifier mut_monthly already exists for this app.",
                StatusCode::CONFLICT
            ),
            "store_identifier"
        )
    );
    // The same identifier on another app is another app's product.
    let (status, _) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(
            json!({ "store_identifier": "mut_monthly", "app_id": "app_ios", "type": "consumable" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    // ---- Products: validation --------------------------------------------------------------

    let (status, body) = call(&router, "POST", &path("proj_cat", "products"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error("store_identifier: Required", "store_identifier")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(json!({ "store_identifier": "x", "app_id": "app_test", "type": "bogus" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "type: Invalid enum value. Expected 'subscription' | 'one_time' | 'consumable' | \
             'non_consumable' | 'non_renewing_subscription', received 'bogus'",
            "type"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(json!({ "store_identifier": "  ", "app_id": "app_test", "type": "consumable" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "store_identifier: String must contain at least 1 character(s)",
            "store_identifier"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(json!({ "store_identifier": "x", "app_id": "nope", "type": "consumable" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error("app_id does not match an app in this project.", "app_id")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(json!({
            "store_identifier": "x", "app_id": "app_test", "type": "subscription",
            "subscription": { "duration": "1M" }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "subscription.duration: must be an ISO 8601 period such as P1M, P1Y or P3D",
            "subscription.duration"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(json!({
            "store_identifier": "x", "app_id": "app_test", "type": "subscription",
            "subscription": { "duration": "P1D1W" }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("subscription.duration"));
    // A price on a store app is refused, naming test_store_price.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(json!({
            "store_identifier": "x", "app_id": "app_ios", "type": "consumable",
            "test_store_price": { "amount_micros": 100, "currency": "USD" }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "test_store_price is only supported for Test Store products.",
            "test_store_price"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(json!({
            "store_identifier": "x", "app_id": "app_test", "type": "consumable",
            "test_store_price": { "amount_micros": 100, "currency": "12" }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "test_store_price.currency: must be an ISO 4217 code such as USD",
            "test_store_price.currency"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(json!({
            "store_identifier": "x", "app_id": "app_test", "type": "consumable",
            "test_store_price": { "amount_micros": 1_000_000_000_000_001i64, "currency": "USD" }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "test_store_price.amount_micros: Number must be less than or equal to 1000000000000000",
            "test_store_price.amount_micros"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(json!({
            "store_identifier": "x", "app_id": "app_test", "type": "consumable",
            "test_store_price": { "amount_micros": -1 }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "test_store_price.amount_micros: Number must be greater than or equal to 0",
            "test_store_price.amount_micros"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(json!({ "store_identifier": "x", "app_id": "app_test", "type": "consumable", "display_name": 3 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "display_name: Expected string, received number",
            "display_name"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(json!({ "store_identifier": "x", "app_id": "app_test", "type": "consumable", "subscription": "x" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "subscription: Expected object, received string",
            "subscription"
        )
    );
    // A malformed body is the v2 invalid_request, not a validation issue.
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(http::Method::POST)
                .uri(path("proj_cat", "products"))
                .header(http::header::COOKIE, "fr_session=sess_admin")
                .header(http::header::CONTENT_TYPE, "application/json")
                .body(Body::from("{oops"))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        error_body(
            "invalid_request",
            "The request body is not valid JSON.",
            StatusCode::BAD_REQUEST
        )
    );

    // ---- Products: update ------------------------------------------------------------------

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("products/{product_id}")),
        Some(json!({
            "display_name": "Renamed",
            "type": "non_consumable",
            "subscription": { "duration": null },
            "test_store_price": { "amount_micros": 1_230_000, "currency": "usd" },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "product",
            "id": product_id,
            "store_identifier": "mut_monthly",
            "type": "non_consumable",
            "state": "active",
            "one_time": { "is_consumable": false },
            "created_at": NOW_MS,
            "app_id": "app_test",
            "display_name": "Renamed",
        })
    );
    let row = client
        .query_one(
            "select duration, test_store_price_currency from products where id = $1",
            &[&product_id],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, Option<String>>("duration"), None);
    assert_eq!(
        row.get::<_, Option<String>>("test_store_price_currency")
            .as_deref(),
        Some("USD")
    );
    // An absent body changes nothing; `expand=app` adds the app object.
    let (status, body) = send(
        &router,
        &http::Method::POST,
        &path(
            "proj_cat",
            &format!("products/{product_id}?expand=app,indicative_price"),
        ),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["display_name"], json!("Renamed"));
    assert_eq!(body["app"]["object"], json!("app"));
    assert_eq!(
        body["indicative_price"],
        json!({ "object": "indicative_price", "currency": "USD", "country": null, "amount_micros": 1_230_000 })
    );
    // `test_store_price: null` clears the default and every price row.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("products/{product_id}")),
        Some(json!({ "test_store_price": null })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let row = client
        .query_one(
            "select test_store_price_micros, test_store_price_currency from products where id = $1",
            &[&product_id],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, Option<i64>>("test_store_price_micros"), None);
    assert_eq!(
        row.get::<_, Option<String>>("test_store_price_currency"),
        None
    );
    assert_eq!(
        count(
            &client,
            "select count(*)::bigint as n from product_prices where product_id = $1",
            &product_id
        )
        .await,
        0
    );
    // The update's validation order: display_name, type, subscription, test_store_price.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("products/{product_id}")),
        Some(json!({ "display_name": 3 })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "display_name: Expected string, received number",
            "display_name"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("products/{product_id}")),
        Some(json!({ "type": "subscription", "subscription": {} })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error("subscription.duration: Required", "subscription.duration")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("products/{product_id}")),
        Some(json!({ "test_store_price": { "amount_micros": 1, "currency": "ZZZ" } })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "test_store_price.currency: is not a currency FullRevenue can convert to USD; use an ISO \
             4217 code such as USD or EUR",
            "test_store_price.currency"
        )
    );
    // The product of another project is a 404.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products/prod_other"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Product not found.",
            StatusCode::NOT_FOUND
        )
    );

    // ---- Products: delete detaches its packages and entitlements -----------------------------

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "products"),
        Some(
            json!({ "store_identifier": "mut_delete", "app_id": "app_test", "type": "consumable" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let doomed = body["id"].as_str().unwrap().to_owned();
    let (status, _) = call(
        &router,
        "POST",
        &path("proj_cat", "entitlements/entl_ads/actions/attach_products"),
        Some(json!({ "product_ids": [doomed] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(
        &router,
        "POST",
        &path("proj_cat", "packages/pkge_monthly/actions/attach_products"),
        Some(json!({ "products": [{ "product_id": doomed, "eligibility_criteria": "all" }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &router,
        "DELETE",
        &path("proj_cat", &format!("products/{doomed}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "product", "id": doomed, "deleted_at": NOW_MS })
    );
    assert_eq!(
        count(
            &client,
            "select count(*)::bigint as n from products where id = $1",
            &doomed
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &client,
            "select count(*)::bigint as n from package_products where product_id = $1",
            &doomed
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &client,
            "select count(*)::bigint as n from entitlement_products where product_id = $1",
            &doomed
        )
        .await,
        0
    );

    // ---- Offerings: create, current flag, metadata ------------------------------------------

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings"),
        Some(json!({ "lookup_key": " mut_offer ", "display_name": " Mut Offering ", "metadata": { "a": 1 } })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let offering_id = body["id"].as_str().expect("id").to_owned();
    assert!(offering_id.starts_with("ofrng"), "{offering_id}");
    assert_eq!(offering_id.len(), 15, "{offering_id}");
    assert_eq!(
        body,
        json!({
            "object": "offering",
            "id": offering_id,
            "lookup_key": "mut_offer",
            "display_name": "Mut Offering",
            "is_current": false,
            "created_at": NOW_MS,
            "project_id": "proj_cat",
            "state": "active",
            "paywall_id": null,
            "metadata": { "a": 1 },
        })
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings"),
        Some(json!({ "lookup_key": "mut_offer", "display_name": "Again" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        with_param(
            error_body(
                "resource_already_exists",
                "An offering with lookup_key mut_offer already exists.",
                StatusCode::CONFLICT
            ),
            "lookup_key"
        )
    );
    // The project's first offering becomes current; this project already has some.
    let (status, body) = call(&router, "POST", &path("proj_cat", "offerings"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, param_error("lookup_key: Required", "lookup_key"));
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings"),
        Some(json!({ "lookup_key": "x", "display_name": "  " })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "display_name: String must contain at least 1 character(s)",
            "display_name"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings"),
        Some(json!({ "lookup_key": "x", "display_name": "X", "metadata": "nope" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error("metadata: Expected object, received string", "metadata")
    );

    // The update moves the current flag: exactly one offering stays current.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("offerings/{offering_id}")),
        Some(json!({ "display_name": "Mut Two", "is_current": true, "metadata": { "b": [1] } })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["display_name"], json!("Mut Two"));
    assert_eq!(body["is_current"], json!(true));
    assert_eq!(body["metadata"], json!({ "b": [1] }));
    assert_eq!(
        count(
            &client,
            "select count(*)::bigint as n from offerings where project_id = $1 and is_current",
            "proj_cat"
        )
        .await,
        1
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("offerings/{offering_id}")),
        Some(json!({ "metadata": null })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["metadata"], Value::Null);
    assert_eq!(body["is_current"], json!(true));
    // An archived offering cannot be made current.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_legacy"),
        Some(json!({ "is_current": true })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "entity_references_archived_entities",
                "An archived offering cannot be made current. Unarchive it first.",
                StatusCode::UNPROCESSABLE_ENTITY
            ),
            "is_current"
        )
    );
    // Validation order: display_name, is_current, metadata.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("offerings/{offering_id}")),
        Some(json!({ "is_current": "yes" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "is_current: Expected boolean, received string",
            "is_current"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_other"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Offering not found.",
            StatusCode::NOT_FOUND
        )
    );

    // ---- Offerings: delete -------------------------------------------------------------------

    // An experiment that may still serve the offering keeps it.
    let (status, body) = call(
        &router,
        "DELETE",
        &path("proj_cat", "offerings/ofrng_winback"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        error_body(
            "resource_already_exists",
            "The offering is used by the running experiment \"Price test\", so it cannot be \
             deleted. Stop the experiment or pick another offering in it first.",
            StatusCode::CONFLICT
        )
    );
    // A stopped experiment does not block the delete.
    let (status, body) = call(
        &router,
        "DELETE",
        &path("proj_cat", "offerings/ofrng_legacy"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "offering", "id": "ofrng_legacy", "deleted_at": NOW_MS })
    );
    // Delete the created offering with one package and a product: both go.
    let (status, _) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("offerings/{offering_id}/packages")),
        Some(json!({ "lookup_key": "$rc_monthly", "display_name": "Monthly" })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let package_id: String = client
        .query_one(
            "select id from packages where offering_id = $1",
            &[&offering_id],
        )
        .await
        .unwrap()
        .get("id");
    let (status, _) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("packages/{package_id}/actions/attach_products")),
        Some(json!({ "products": [{ "product_id": "prod_lifetime", "eligibility_criteria": "all" }] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &router,
        "DELETE",
        &path("proj_cat", &format!("offerings/{offering_id}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "offering", "id": offering_id, "deleted_at": NOW_MS })
    );
    assert_eq!(
        count(
            &client,
            "select count(*)::bigint as n from packages where offering_id = $1",
            &offering_id
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &client,
            "select count(*)::bigint as n from packages where id = $1",
            &package_id
        )
        .await,
        0
    );
    // Make it current again, then delete it: the TypeScript has no guard against deleting the
    // current offering.
    let (status, _) = call(
        &router,
        "POST",
        &path("proj_cat", "offerings/ofrng_default"),
        Some(json!({ "is_current": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &router,
        "DELETE",
        &path("proj_cat", "offerings/ofrng_default"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // Deleting the offering clears the customer override that pointed at it.
    assert_eq!(
        client
            .query_one(
                "select offering_override_id from customers where id = 'cust_1'",
                &[]
            )
            .await
            .unwrap()
            .get::<_, Option<String>>("offering_override_id"),
        None
    );
    // The paywall it carried survives with a null offering (FK `set null`).
    assert_eq!(
        client
            .query_one(
                "select offering_id from paywalls where id = 'pw_default'",
                &[]
            )
            .await
            .unwrap()
            .get::<_, Option<String>>("offering_id"),
        None
    );

    // ---- Entitlements: create, update, delete ------------------------------------------------

    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "entitlements"),
        Some(json!({ "lookup_key": " vip ", "display_name": " VIP access " })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let entitlement_id = body["id"].as_str().expect("id").to_owned();
    assert!(entitlement_id.starts_with("entl"), "{entitlement_id}");
    assert_eq!(entitlement_id.len(), 14, "{entitlement_id}");
    assert_eq!(
        body,
        json!({
            "object": "entitlement",
            "id": entitlement_id,
            "project_id": "proj_cat",
            "lookup_key": "vip",
            "display_name": "VIP access",
            "created_at": NOW_MS,
            "state": "active",
        })
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "entitlements"),
        Some(json!({ "lookup_key": "vip", "display_name": "Again" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        with_param(
            error_body(
                "resource_already_exists",
                "An entitlement with lookup_key vip already exists.",
                StatusCode::CONFLICT
            ),
            "lookup_key"
        )
    );
    let (status, body) = call(&router, "POST", &path("proj_cat", "entitlements"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, param_error("lookup_key: Required", "lookup_key"));
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("entitlements/{entitlement_id}")),
        Some(json!({ "display_name": "VIP 2" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "entitlement",
            "id": entitlement_id,
            "project_id": "proj_cat",
            "lookup_key": "vip",
            "display_name": "VIP 2",
            "created_at": NOW_MS,
            "state": "active",
        })
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("entitlements/{entitlement_id}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, param_error("display_name: Required", "display_name"));
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", &format!("entitlements/{entitlement_id}")),
        Some(json!({ "display_name": "" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "display_name: String must contain at least 1 character(s)",
            "display_name"
        )
    );
    // Attach a product, then delete: the link goes with it.
    let (status, _) = call(
        &router,
        "POST",
        &path(
            "proj_cat",
            &format!("entitlements/{entitlement_id}/actions/attach_products"),
        ),
        Some(json!({ "product_ids": ["prod_monthly"] })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &router,
        "DELETE",
        &path("proj_cat", &format!("entitlements/{entitlement_id}")),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "entitlement", "id": entitlement_id, "deleted_at": NOW_MS })
    );
    assert_eq!(
        count(
            &client,
            "select count(*)::bigint as n from entitlement_products where entitlement_id = $1",
            &entitlement_id
        )
        .await,
        0
    );
    let (status, body) = call(
        &router,
        "DELETE",
        &path("proj_cat", "entitlements/entl_other"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Entitlement not found.",
            StatusCode::NOT_FOUND
        )
    );

    // ---- Customers: create -------------------------------------------------------------------

    let created = json!({
        "id": "mut-customer",
        "attributes": [
            { "name": "$email", "value": "mut@example.com" },
            { "name": "$mediaSource", "value": "google" },
            { "name": "tier", "value": "" },
        ],
    });
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "customers"),
        Some(created),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "customer",
            "id": "mut-customer",
            "project_id": "proj_cat",
            "first_seen_at": NOW_MS,
            "last_seen_at": NOW_MS,
            "last_seen_app_version": null,
            "last_seen_country": null,
            "last_seen_platform": null,
            "last_seen_platform_version": null,
            "active_entitlements": {
                "object": "list",
                "items": [],
                "next_page": null,
                "url": "/v2/projects/proj_cat/customers/mut-customer/active_entitlements",
            },
            "experiment": null,
        })
    );
    let customer_id: String = client
        .query_one(
            "select id from customers where project_id = 'proj_cat' and original_app_user_id = 'mut-customer'",
            &[],
        )
        .await
        .unwrap()
        .get("id");
    // The attributes are upserted: the empty value is stored as NULL.
    let attributes = client
        .query(
            "select key, value, updated_at_ms from customer_attributes where customer_id = $1 order by key",
            &[&customer_id],
        )
        .await
        .unwrap();
    assert_eq!(attributes.len(), 3);
    assert_eq!(attributes[0].get::<_, String>("key"), "$email");
    assert_eq!(
        attributes[0].get::<_, Option<String>>("value").as_deref(),
        Some("mut@example.com")
    );
    assert_eq!(attributes[1].get::<_, String>("key"), "$mediaSource");
    assert_eq!(
        attributes[1].get::<_, Option<String>>("value").as_deref(),
        Some("google")
    );
    assert_eq!(attributes[2].get::<_, String>("key"), "tier");
    assert_eq!(attributes[2].get::<_, Option<String>>("value"), None);
    assert_eq!(attributes[0].get::<_, i64>("updated_at_ms"), NOW_MS);
    // A reserved attribution attribute also writes the first-class row (`syncCustomerAttribution`).
    let attribution = client
        .query_one(
            "select media_source, project_id from customer_attribution where customer_id = $1",
            &[&customer_id],
        )
        .await
        .unwrap();
    assert_eq!(
        attribution
            .get::<_, Option<String>>("media_source")
            .as_deref(),
        Some("google")
    );
    assert_eq!(attribution.get::<_, String>("project_id"), "proj_cat");
    // The alias is what makes the id findable.
    assert_eq!(
        client
            .query_one(
                "select count(*)::bigint as n from customer_aliases where project_id = $1 and app_user_id = $2",
                &[&"proj_cat", &"mut-customer"],
            )
            .await
            .unwrap()
            .get::<_, i64>("n"),
        1
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "customers"),
        Some(json!({ "id": "mut-customer" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        with_param(
            error_body(
                "resource_already_exists",
                "A customer with id mut-customer already exists.",
                StatusCode::CONFLICT
            ),
            "id"
        )
    );
    // An existing alias is a duplicate too.
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "customers"),
        Some(json!({ "id": "user-1" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["param"], json!("id"));
    let (status, body) = call(&router, "POST", &path("proj_cat", "customers"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, param_error("id: Required", "id"));
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "customers"),
        Some(json!({ "id": "" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error("id: String must contain at least 1 character(s)", "id")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "customers"),
        Some(json!({ "id": "new", "attributes": "nope" })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error("attributes: Expected array, received string", "attributes")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "customers"),
        Some(json!({ "id": "new", "attributes": [{ "name": "a" }] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error("attributes.0.value: Required", "attributes.0.value")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "customers"),
        Some(json!({ "id": "new", "attributes": [{ "name": "", "value": "v" }] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "attributes.0.name: String must contain at least 1 character(s)",
            "attributes.0.name"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "customers"),
        Some(json!({ "id": "new", "attributes": ["x"] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "attributes.0: Expected object, received string",
            "attributes.0"
        )
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("proj_cat", "customers"),
        Some(json!({ "id": "new", "attributes": [{ "name": "a", "value": 3 }] })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "attributes.0.value: Expected string, received number",
            "attributes.0.value"
        )
    );

    // ---- The root custom-pay-host pages ------------------------------------------------------

    for route in [
        "/catalog/probe_id",
        "/probe_id/probe_id",
        "/catalog/probe_id/success",
    ] {
        let (status, content_type, body) = html(&router, route, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{route}: {body}");
        assert_eq!(
            content_type.as_deref(),
            Some("text/html; charset=utf-8"),
            "{route}"
        );
        assert!(body.contains("Page not found"), "{route}: {body}");
    }
    // The reserved prefixes keep the bare router 404 (they never become a hosted page).
    for route in ["/v1/nope/nope", "/assets/nope", "/share/nope", "/auth/nope"] {
        let (status, content_type, body) = html(&router, route, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{route}");
        assert!(body.is_empty(), "{route}: {body}");
        assert_ne!(
            content_type.as_deref(),
            Some("text/html; charset=utf-8"),
            "{route}"
        );
    }

    // ---- The `/v2/*` fallback and route precedence -------------------------------------------

    let (status, content_type, body) = html(&router, "/v2/not/a/registered/route", ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(content_type.as_deref(), Some("application/json"));
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        error_body(
            "resource_missing",
            "Resource not found.",
            StatusCode::NOT_FOUND
        )
    );
    // Without a principal the v2 middleware answers first.
    let (status, body) = send(
        &router,
        &http::Method::GET,
        "/v2/not/a/registered/route",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body,
        error_body(
            "authentication_error",
            "Missing API key. Send Authorization: Bearer <secret key>.",
            StatusCode::UNAUTHORIZED
        )
    );
    // A registered v2 route still wins over both catch-alls.
    let (status, body) = call(&router, "GET", &path("proj_cat", "products?limit=1"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("list"));
    let (status, body) = call(&router, "GET", "/v2/overview", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("account_overview"));

    // ---- Project delete ----------------------------------------------------------------------

    // A key cannot delete a project.
    let (status, body) = send(
        &router,
        &http::Method::DELETE,
        &project_path("proj_cat"),
        None,
        Some("Bearer sk_all_test"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Projects can only be deleted from the dashboard by an admin.",
            StatusCode::FORBIDDEN
        )
    );
    // A developer has the scope but not the role.
    let (status, body) = send(
        &router,
        &http::Method::DELETE,
        &project_path("proj_cat"),
        DEVELOPER,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Only project admins can delete a project.",
            StatusCode::FORBIDDEN
        )
    );
    // A project the caller is not a member of is a 404.
    let (status, body) = send(
        &router,
        &http::Method::DELETE,
        &project_path("proj_del"),
        ADMIN,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Project not found.",
            StatusCode::NOT_FOUND
        )
    );
    // The admin deletes the project; every project-owned row cascades.
    let (status, body) = send(
        &router,
        &http::Method::DELETE,
        &project_path("proj_del"),
        DELETER,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "object": "project", "id": "proj_del", "deleted_at": NOW_MS })
    );
    for (table, column) in [
        ("projects", "id"),
        ("apps", "project_id"),
        ("products", "project_id"),
        ("entitlements", "project_id"),
        ("offerings", "project_id"),
        ("packages", "offering_id"),
        ("customers", "project_id"),
        ("customer_aliases", "project_id"),
        ("web_domains", "project_id"),
        ("verified_pages", "project_id"),
        ("purchase_links", "project_id"),
        ("api_keys", "project_id"),
        ("memberships", "project_id"),
    ] {
        let value = if table == "packages" {
            "ofrng_del"
        } else {
            "proj_del"
        };
        let sql = format!("select count(*)::bigint as n from {table} where {column} = $1");
        assert_eq!(count(&client, &sql, value).await, 0, "{table}");
    }
    // The user and session stay; only the project's membership went.
    assert_eq!(
        count(
            &client,
            "select count(*)::bigint as n from users where id = $1",
            "usr_del"
        )
        .await,
        1
    );
}
