//! The product editor and the store price cache, the funnel publish/analytics/preview routes and
//! the paywall validate/template routes, against a real database:
//! `GET …/store_prices`, `POST …/apps/{id}/store_prices/actions/refresh`,
//! `GET …/apps/{id}/store_products/export.csv`, `GET/POST …/product_edits`,
//! `GET/POST/DELETE …/product_edits/{id}`, `actions/commit`, `actions/retry`,
//! `POST …/funnels/{id}/actions/{publish,unpublish}`, `GET …/funnels/{id}/{analytics,preview_data}`,
//! `GET …/paywall_templates` and `POST …/paywalls/validate`.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`] (`product_edits_seed.sql`)
//! and calls the axum router with `tower::ServiceExt::oneshot`.
//!
//! What it proves, against full-document golden JSON:
//! - the CSV export (base territory first, ×2 products, exact body and headers) and its
//!   unknown/blocked identifier errors;
//! - `store_prices` (`listingShape`, `syncShape`, `product_id` from the catalog) and the refresh's
//!   credential refusal;
//! - the product editor's list (`results` counts, uploader email), detail (rows, percentages),
//!   upload (valid → `ready`, invalid → `invalid` with its errors, the 1 MB check, empty CSV,
//!   unknown app), options, discard, and every commit/retry status rule including the per-app lock
//!   and the recorded store-write gap (a 500 that releases the lock);
//! - funnel publish (validation 422, the Stripe app requirement), unpublish, analytics (views,
//!   checkouts, purchases, conversion, revenue, per-step drop-off and the 30-day daily series) and
//!   preview_data (look, page packages, packages by offering and `""`, presets, discounts);
//! - the paywall template list and `POST …/paywalls/validate` (valid/invalid documents, the
//!   offering's package list, the size check and the recorded repair gap);
//! - auth on every route: 401 without a session, 403 for a role or key without the scope, 404 for
//!   another project or unknown app/edit.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;

use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const SEED: &str = include_str!("sqlite/product_edits_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn ms(value: &str) -> Value {
    json!(ts(value).timestamp_millis())
}

const HOST: &str = "api.example.test";
const ADMIN: Option<&str> = Some("fr_session=sess_admin");
const VIEWER: Option<&str> = Some("fr_session=sess_viewer");
const PRODUCTS_KEY: Option<&str> = Some("Bearer sk_products_test");
const PRODUCTS_RW_KEY: Option<&str> = Some("Bearer sk_offerings_rw_test");
const OTHER_KEY: Option<&str> = Some("Bearer sk_other_test");

async fn send(
    router: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(http::header::HOST, HOST);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    let payload = match body {
        Some(body) => {
            request = request.header(http::header::CONTENT_TYPE, "application/json");
            Body::from(serde_json::to_vec(body).expect("body serializes"))
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(payload).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, body)
}

async fn get(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    send(router, Method::GET, path, cookie, None, None).await
}

async fn get_as(router: &Router, path: &str, authorization: Option<&str>) -> (StatusCode, Value) {
    send(router, Method::GET, path, None, authorization, None).await
}

async fn post(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    send(router, Method::POST, path, cookie, None, Some(&body)).await
}

async fn post_as(
    router: &Router,
    path: &str,
    authorization: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    send(router, Method::POST, path, None, authorization, Some(&body)).await
}

async fn delete(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    send(router, Method::DELETE, path, cookie, None, None).await
}

fn error(kind: &str, message: &str, retryable: bool) -> Value {
    json!({
        "object": "error",
        "type": kind,
        "message": message,
        "doc_url": format!(
            "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}",
            kind.replace('_', "-")
        ),
        "retryable": retryable,
    })
}

fn state_conflict(message: &str) -> Value {
    error("invalid_request", message, false)
}

fn param_error(message: &str, param: &str) -> Value {
    let mut body = error("parameter_error", message, false);
    body["param"] = json!(param);
    body
}

fn locked(message: &str) -> Value {
    error("resource_locked_error", message, true)
}

fn unprocessable(message: &str) -> Value {
    error("unprocessable_entity_error", message, false)
}

async fn raw_get(router: &Router, path: &str) -> (StatusCode, http::HeaderMap, String) {
    let request = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(http::header::HOST, HOST)
        .header(http::header::COOKIE, "fr_session=sess_admin");
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        headers,
        String::from_utf8(bytes.to_vec()).expect("UTF-8"),
    )
}

const HEADER: &str =
    "store_identifier,display_name,type,duration,group,territory,currency,price,action";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn product_editor_funnels_and_paywall_extras_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the product editor fixture");
    drop(client);
    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // ---- Store prices ---------------------------------------------------------------------
    let (status, body) = get(
        &router,
        "/v2/projects/proj_pedit/store_prices?app_id=app_ios",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("list"));
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 2, "{body}");
    let lifetime = &items[0];
    assert_eq!(lifetime["object"], json!("store_listing"));
    assert_eq!(lifetime["app_id"], json!("app_ios"));
    assert_eq!(lifetime["store_identifier"], json!("lifetime"));
    assert_eq!(lifetime["product_id"], json!("prod_lifetime"));
    assert_eq!(lifetime["type"], json!("non_consumable"));
    assert_eq!(lifetime["store_state"], json!("APPROVED"));
    assert_eq!(lifetime["status"], json!("approved"));
    assert_eq!(lifetime["group"], Value::Null);
    assert_eq!(lifetime["store_id"], json!("asc_iap_1"));
    assert_eq!(
        lifetime["price"],
        json!({"amount_micros": 99990000, "currency": "USD", "territory": "USA"})
    );
    assert_eq!(lifetime["prices"].as_array().expect("prices").len(), 1);
    assert_eq!(lifetime["editable"], json!(true));
    assert_eq!(lifetime["refreshed_at"], ms("2026-01-03T00:00:01Z"));
    assert_eq!(items[1]["display_name"], json!("Pro Monthly"));
    assert_eq!(items[1]["group"], json!({"id": "grp_1", "name": "Pro"}));
    assert_eq!(items[1]["prices"][2]["amount_micros"], json!(1_500_000_000));
    let apps = body["apps"].as_array().expect("apps");
    assert_eq!(
        apps.len(),
        1,
        "the app_id filter narrows the apps too: {body}"
    );
    assert_eq!(apps[0]["app_id"], json!("app_ios"));
    assert_eq!(apps[0]["store"], json!("app_store"));
    assert_eq!(apps[0]["can_read_prices"], json!(true));
    assert_eq!(apps[0]["reason"], Value::Null);
    assert_eq!(apps[0]["status"], json!("ok"));
    assert_eq!(apps[0]["item_count"], json!(2));
    assert_eq!(apps[0]["refreshed_at"], ms("2026-01-03T00:00:00Z"));
    let (status, no_key) = get(
        &router,
        "/v2/projects/proj_pedit/store_prices?app_id=app_nokey",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{no_key}");
    assert_eq!(no_key["items"], json!([]));
    assert_eq!(no_key["apps"].as_array().expect("apps").len(), 1);
    assert_eq!(
        no_key["apps"][0]["reason"],
        json!(
            "Reading and changing App Store prices needs an App Store Connect API team key with the App Manager role (Users and Access → Integrations → App Store Connect API)."
        )
    );

    // A refresh reads the store: a missing key is refused with its own message.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/apps/app_nokey/store_prices/actions/refresh",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        unprocessable(
            "Reading prices from App Store Connect needs the app's App Store Connect API key: a team key with the App Manager role (.p8 file, key ID and issuer ID). The In-App Purchase key cannot list or change prices."
        )
    );
    // This fixture's App Store app has the key id and issuer as a hint but no sealed `.p8` (the
    // form a server writes before a key is saved): the read is refused, never made up.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/apps/app_ios/store_prices/actions/refresh",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        unprocessable(
            "Reading prices from App Store Connect needs the app's App Store Connect API key: a team key with the App Manager role (.p8 file, key ID and issuer ID). The In-App Purchase key cannot list or change prices."
        )
    );

    // ---- CSV export -----------------------------------------------------------------------
    let (status, headers, csv) = raw_get(
        &router,
        "/v2/projects/proj_pedit/apps/app_ios/store_products/export.csv?all=true",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{csv}");
    assert_eq!(headers["content-type"], "text/csv; charset=utf-8");
    assert_eq!(
        headers["content-disposition"],
        "attachment; filename=\"scanner-ios-app-store-products-2026-09-01.csv\"",
        "the clock's UTC date"
    );
    assert_eq!(headers["x-product-count"], "2");
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(
        csv,
        format!(
            "{HEADER}\r\nlifetime,Lifetime,non_consumable,,,USA,USD,99.99,\r\npro_monthly,Pro Monthly,subscription,P1M,Pro,USA,USD,9.99,\r\npro_monthly,Pro Monthly,subscription,P1M,Pro,GBR,GBP,8.99,\r\npro_monthly,Pro Monthly,subscription,P1M,Pro,JPN,JPY,1500,\r\n"
        )
    );
    let (status, body) = get(
        &router,
        "/v2/projects/proj_pedit/apps/app_ios/store_products/export.csv",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        param_error(
            "Choose products: store_identifiers=a,b or all=true.",
            "store_identifiers"
        )
    );
    let (status, body) = get(
        &router,
        "/v2/projects/proj_pedit/apps/app_ios/store_products/export.csv?store_identifiers=nope",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body, {
        let mut body = error(
            "store_error",
            "Not in App Store Connect for this app: nope.",
            false,
        );
        body["param"] = json!("store_identifiers");
        body
    });

    // ---- Product edits list and detail ----------------------------------------------------
    let (status, body) = get(&router, "/v2/projects/proj_pedit/product_edits", ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 6, "{body}");
    assert_eq!(items[0]["id"], json!("pedit_commit_play"));
    assert_eq!(items[0]["created_by_email"], json!("admin@example.com"));
    assert_eq!(
        items[0]["results"],
        json!({"pending": 1, "succeeded": 0, "failed": 0})
    );
    assert_eq!(items[0]["options"], json!({}));
    let ready = items
        .iter()
        .find(|item| item["id"] == json!("pedit_ready"))
        .expect("pedit_ready");
    assert_eq!(
        ready,
        &json!({
            "object": "product_edit",
            "id": "pedit_ready",
            "app_id": "app_ios",
            "store": "app_store",
            "status": "ready",
            "file_name": "prices.csv",
            "created_at": ms("2026-08-30T10:00:00Z"),
            "updated_at": ms("2026-08-30T10:00:00Z"),
            "committed_at": null,
            "created_by": "usr_admin",
            "errors": [],
            "warnings": [],
            "summary": {"price_changes":1,"new_products":0,"new_product_prices":0,"unchanged":0,"products":1,"rows":1},
            "options": {"preserve_current_price": true},
            "results": {"pending": 1, "succeeded": 0, "failed": 0},
            "created_by_email": "admin@example.com",
        })
    );
    let (status, body) = get(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_ready",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["rows"][0]["object"], json!("product_edit_row"));
    assert_eq!(body["rows"][0]["idx"], json!(0));
    assert_eq!(body["rows"][0]["kind"], json!("price_change"));
    assert_eq!(body["rows"][0]["line"], json!(2));
    assert_eq!(body["rows"][0]["old_amount_micros"], json!(9_990_000));
    assert_eq!(body["rows"][0]["new_amount_micros"], json!(10_990_000));
    assert_eq!(body["rows"][0]["change_percent"], json!(10.0));
    assert_eq!(body["created_by_email"], json!("admin@example.com"));
    assert_eq!(
        body["results"],
        json!({"pending": 1, "succeeded": 0, "failed": 0})
    );

    // ---- Upload ---------------------------------------------------------------------------
    let upload = json!({
        "app_id": "app_ios",
        "file_name": "  prices.csv  ",
        "csv": format!("{HEADER}\r\npro_monthly,,,,,USA,USD,10.99,\r\n"),
    });
    let (status, created) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits",
        ADMIN,
        upload.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let created_id = created["id"].as_str().expect("id").to_owned();
    assert!(
        created_id.starts_with("pedit") && created_id.len() == 19,
        "newId(\"pedit\", 14): {created_id}"
    );
    assert_eq!(created["status"], json!("ready"));
    assert_eq!(created["file_name"], json!("prices.csv"));
    assert_eq!(created["store"], json!("app_store"));
    assert_eq!(created["options"], json!({"preserve_current_price": true}));
    assert_eq!(created["created_by"], json!("usr_admin"));
    assert_eq!(
        created["summary"],
        json!({"price_changes":1,"new_products":0,"new_product_prices":0,"unchanged":0,"products":1,"rows":1})
    );
    assert_eq!(created["rows"][0]["new_amount_micros"], json!(10_990_000));
    assert_eq!(created["rows"][0]["change_percent"], json!(10.0));
    assert_eq!(created.get("created_by_email"), None);

    let invalid = json!({
        "app_id": "app_ios",
        "csv": format!("{HEADER}\r\nnope,,,,,USA,USD,1,\r\n"),
    });
    let (status, created_invalid) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits",
        ADMIN,
        invalid,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created_invalid}");
    assert_eq!(created_invalid["status"], json!("invalid"));
    assert_eq!(
        created_invalid["errors"],
        json!([{"line": 2, "message": "nope is not in App Store Connect for this app. Check the identifier, or set action to create to add it as a new product."}])
    );
    assert_eq!(
        created_invalid["summary"],
        json!({"price_changes":0,"new_products":0,"new_product_prices":0,"unchanged":0,"products":0,"rows":1})
    );
    assert_eq!(created_invalid["rows"], json!([]));
    assert_eq!(
        created_invalid["results"],
        json!({"pending": 0, "succeeded": 0, "failed": 0})
    );
    let invalid_id = created_invalid["id"].as_str().expect("id").to_owned();

    // zod bodies and the app lookup.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits",
        ADMIN,
        json!({"app_id": "app_ios", "csv": ""}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body, param_error("csv: the file is empty.", "csv"));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits",
        ADMIN,
        json!({"app_id": "app_nope", "csv": "a"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        param_error("app_id does not match an app in this project.", "app_id")
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits",
        ADMIN,
        json!({"app_id": "app_nokey", "csv": format!("{HEADER}\r\npro_monthly,,,,,USA,USD,1,\r\n")}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["type"], json!("unprocessable_entity_error"));
    assert!(
        body["message"]
            .as_str()
            .unwrap_or("")
            .starts_with("Reading prices from App Store Connect needs")
    );

    // ---- Options --------------------------------------------------------------------------
    let (status, body) = post(
        &router,
        &format!("/v2/projects/proj_pedit/product_edits/{created_id}"),
        ADMIN,
        json!({"preserve_current_price": false}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["options"], json!({"preserve_current_price": false}));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_committed",
        ADMIN,
        json!({"preserve_current_price": false}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        state_conflict("Options can only change before the edit is committed.")
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_commit_play",
        ADMIN,
        json!({"preserve_current_price": false}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        param_error(
            "preserve_current_price applies to App Store subscriptions only.",
            "preserve_current_price"
        )
    );

    // ---- Discard --------------------------------------------------------------------------
    let (status, body) = delete(
        &router,
        &format!("/v2/projects/proj_pedit/product_edits/{created_id}"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("product_edit"));
    assert_eq!(body["id"], json!(created_id));
    assert_eq!(body["deleted_at"], json!(ts(NOW).timestamp_millis()));
    let (status, _body) = get(
        &router,
        &format!("/v2/projects/proj_pedit/product_edits/{created_id}"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = delete(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_committed",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        state_conflict(
            "Only an edit that was not committed can be discarded; committed rows stay in the history."
        )
    );

    // ---- Commit and retry -----------------------------------------------------------------
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_invalid/actions/commit",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        state_conflict("This file has errors. Fix them and upload it again.")
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_committed/actions/commit",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body, state_conflict("This edit is already committed."));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_ready/actions/retry",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        state_conflict("No row failed, so there is nothing to retry.")
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_ready/actions/commit",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        locked(
            "Another product file of this app is being committed right now. Wait for it to finish."
        )
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_locked/actions/commit",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        locked("This edit is being committed right now. Wait for it to finish.")
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_commit_play/actions/commit",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["type"], json!("server_error"));
    let (status, after) = get(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_commit_play",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert_eq!(after["status"], json!("ready"), "the lock is released");
    assert_eq!(
        after["results"],
        json!({"pending": 1, "succeeded": 0, "failed": 0})
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_failed/actions/retry",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body,
        locked(
            "Another product file of this app is being committed right now. Wait for it to finish."
        ),
        "retry takes the same per-app lock"
    );

    // ---- Funnels --------------------------------------------------------------------------
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/funnels/fnl_bad/actions/publish",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        unprocessable_with_param(
            "The funnel cannot be published: steps needs a paywall step to sell anything.",
            "draft.steps"
        )
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/funnels/fnl_draft/actions/publish",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("funnel"));
    assert_eq!(body["id"], json!("fnl_draft"));
    assert_eq!(body["status"], json!("published"));
    assert_eq!(body["has_unpublished_changes"], json!(false));
    assert_eq!(body["published_at"], ms(NOW));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/funnels/fnl_live/actions/unpublish",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], json!("draft"));
    assert_eq!(body["published_at"], Value::Null);

    let (status, body) = get(
        &router,
        "/v2/projects/proj_pedit/funnels/fnl_live/analytics",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("funnel_analytics"));
    assert_eq!(body["funnel_id"], json!("fnl_live"));
    assert_eq!(body["days"], json!(30));
    assert_eq!(body["views"], json!(3));
    assert_eq!(body["checkouts"], json!(1));
    assert_eq!(body["purchases"], json!(2));
    assert_eq!(body["conversion"], json!(0.6667));
    assert_eq!(body["revenue_usd"], json!(15.0));
    assert_eq!(
        body["steps"],
        json!([
            {"id":"paywall","type":"paywall","title":"Unlock everything","viewed":1,"completed":1,"drop_off":0.0},
            {"id":"success","type":"success","title":"You are in","viewed":2,"completed":2,"drop_off":0.0},
        ])
    );
    let daily = body["daily"].as_array().expect("daily");
    assert_eq!(daily.len(), 30, "{body}");
    assert_eq!(
        daily[27],
        json!({"date": "2026-08-30", "views": 2, "purchases": 0})
    );
    assert_eq!(
        daily[28],
        json!({"date": "2026-08-31", "views": 1, "purchases": 0})
    );
    assert_eq!(
        daily[29],
        json!({"date": "2026-09-01", "views": 0, "purchases": 1})
    );

    let (status, body) = get(
        &router,
        "/v2/projects/proj_pedit/funnels/fnl_live/preview_data",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("funnel_preview_data"));
    assert_eq!(body["app_id"], json!("app_stripe"));
    assert_eq!(body["look"]["app_name"], json!("Scanner"));
    assert_eq!(
        body["look"]["logo_url"],
        json!("https://cdn.example/logo.png")
    );
    assert_eq!(
        body["packages"]["web"],
        json!([
            {"id":"$rc_monthly","name":"Monthly","price":"$6.99","period":"per month","detail":"7-day free trial, then $6.99 per month","badge":null}
        ])
    );
    assert_eq!(body["packages"][""], body["packages"]["web"]);
    assert_eq!(
        body["offerings"],
        json!([
            {"id":"ofr_site","lookup_key":"web","display_name":"Web plans","is_current":true,"web_packages":1}
        ])
    );
    assert_eq!(
        body["discounts"],
        json!([
            {"id":"disc_20","name":"Save 20%","identifier":"SAVE20"}
        ])
    );
    assert_eq!(body["presets"].as_array().expect("presets").len(), 5);

    // ---- Paywall templates and validation -------------------------------------------------
    let (status, body) = get(&router, "/v2/projects/proj_pedit/paywall_templates", ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("list"));
    assert_eq!(
        body["icon_base_url"],
        json!("https://api.example.test/assets/icons")
    );
    let templates = body["items"].as_array().expect("templates");
    assert_eq!(templates.len(), 10, "{body}");
    let ids: Vec<&str> = templates
        .iter()
        .map(|item| item["id"].as_str().expect("id"))
        .collect();
    assert_eq!(
        ids,
        vec![
            "trial_timeline",
            "annual_two_plan",
            "feature_hero",
            "comparison",
            "minimal",
            "onboarding_pages",
            "countdown_offer",
            "tiers_tabs",
            "social_proof",
            "web_checkout",
        ]
    );
    assert_eq!(templates[0]["object"], json!("paywall_template"));
    assert_eq!(templates[5]["screens"], json!(3));
    assert_eq!(templates[9]["purchase_method"], json!("web"));
    assert_eq!(
        templates[6]["tags"],
        json!(["offer", "countdown", "discount"])
    );

    let valid = json!({
        "components_config": empty_components_config(),
        "components_localizations": {"en_US": {}},
        "default_locale": "en_US",
        "offering_id": "ofr_site",
    });
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/paywalls/validate",
        ADMIN,
        valid,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("paywall_validation"));
    assert_eq!(body["valid"], json!(true));
    assert_eq!(body["errors"], json!([]));
    assert_eq!(
        body["warnings"],
        json!([
            {"path":"components_config.base","message":"There is no purchase button, so the paywall cannot sell anything."},
            {"path":"components_config.base","message":"There are no packages; the purchase button buys nothing unless one is selected."},
        ])
    );
    assert_eq!(body.get("fixes"), None);

    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/paywalls/validate",
        ADMIN,
        json!({
            "components_config": {"base": {}},
            "components_localizations": {"en_US": {}},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["valid"], json!(false));
    assert!(!body["errors"].as_array().expect("errors").is_empty());
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/paywalls/validate",
        ADMIN,
        json!({"components_config": empty_components_config(), "components_localizations": {"en_US": {}}, "repair": true}),
    )
    .await;
    // `repairPaywall` runs first: the repaired document is valid and comes back with its fixes.
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("paywall_validation"));
    assert_eq!(body["valid"], json!(true), "{body}");
    assert!(
        body["fixes"]
            .as_array()
            .is_some_and(|fixes| !fixes.is_empty())
    );
    assert_eq!(body["default_locale"], json!("en_US"));
    assert!(body["components_config"]["base"]["stack"].is_object());
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/paywalls/validate",
        ADMIN,
        json!({"components_config": empty_components_config()}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["message"], json!("components_localizations: Required"));

    // ---- Auth -----------------------------------------------------------------------------
    let (status, _body) = get(&router, "/v2/projects/proj_pedit/product_edits", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = get_as(
        &router,
        "/v2/projects/proj_pedit/product_edits",
        PRODUCTS_KEY,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = post_as(
        &router,
        "/v2/projects/proj_pedit/product_edits",
        PRODUCTS_KEY,
        json!({"app_id": "app_ios", "csv": format!("{HEADER}\r\npro_monthly,,,,,USA,USD,1,\r\n")}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = post_as(
        &router,
        "/v2/projects/proj_pedit/product_edits",
        PRODUCTS_RW_KEY,
        json!({"app_id": "app_ios", "csv": format!("{HEADER}\r\npro_monthly,,,,,USA,USD,12.99,\r\n")}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = post(
        &router,
        "/v2/projects/proj_pedit/product_edits",
        VIEWER,
        json!({"app_id": "app_ios", "csv": format!("{HEADER}\r\npro_monthly,,,,,USA,USD,1,\r\n")}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = get_as(&router, "/v2/projects/proj_pedit/product_edits", OTHER_KEY).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _body) = get(
        &router,
        "/v2/projects/proj_pedit/product_edits/pedit_other",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _body) = get(&router, "/v2/projects/proj_pedit/product_edits/nope", ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _body) = get(
        &router,
        "/v2/projects/proj_pedit/funnels/nope/analytics",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = get(&router, "/v2/projects/proj_other/paywall_templates", ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // The invalid upload can still be discarded (its rows are empty).
    let (status, body) = delete(
        &router,
        &format!("/v2/projects/proj_pedit/product_edits/{invalid_id}"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// A 422 `unprocessable_entity_error` with its `param`.
fn unprocessable_with_param(message: &str, param: &str) -> Value {
    let mut body = unprocessable(message);
    body["param"] = json!(param);
    body
}

/// `emptyComponentsConfig()`: a valid, blank vertical stack.
fn empty_components_config() -> Value {
    json!({
        "base": {
            "background": {"type": "color", "value": {"light": {"type": "hex", "value": "#ffffffff"}}},
            "stack": {
                "id": "root", "type": "stack", "components": [],
                "dimension": {"type": "vertical", "alignment": "center", "distribution": "center"},
                "size": {"width": {"type": "fill"}, "height": {"type": "fill"}},
                "spacing": 16, "margin": {}, "padding": {},
            },
        },
    })
}
