#![recursion_limit = "512"]

//! The dashboard's customer, subscription and purchase actions against a real database.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`](customer_actions_seed.sql)
//! and calls the axum router with `tower::ServiceExt::oneshot`, exactly like the Worker adapter
//! will. Google Play is a fake gateway: the requests are captured and answered with canned Play
//! payloads, so the store actions (cancel, refund, defer, restore by order id) run their real code
//! without a network.
//!
//! What it proves:
//! - every route answers with its exact status and body, including the v2 error documents
//!   (401, 403, 404, 400 with zod's messages, 409-shaped 422s);
//! - the writes land: promotional grants and their revocation, offering overrides, attribute
//!   upserts, the customer delete and its subscriber tokens, the transfer's rows and TRANSFER event,
//!   the in-app currency ledger, the Test Store purchase pipeline;
//! - the store actions reach the Play seam and the subscription shape reflects the read-back.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::{AppState, PlayFuture, PlayGateway, PlayTokenFuture, PlayTokenSource};
use fr_db::Client;
use fr_db::Executor;

use fr_stores::google::api::{PlayRequest, PlayResponse, ServiceAccount};
use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";

/// The revoked promotional subscription's expiry, as the exact text the TypeScript writes.
const EXPIRES_AT_TEXT_SQL: &str = "select strftime('%Y-%m-%dT%H:%M:%SZ', expires_date) from subscriptions where customer_id = 'cust_free' and store = 'promotional'";

const SEED: &str = include_str!("sqlite/customer_actions_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn ms(value: &str) -> i64 {
    ts(value).timestamp_millis()
}

// ---- The Play seam ------------------------------------------------------------------------------

/// Answers the Play calls the actions make and records them.
#[derive(Default)]
struct FakePlay {
    requests: Mutex<Vec<PlayRequest>>,
}

impl FakePlay {
    fn urls(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|request| request.url.clone())
            .collect()
    }
}

fn subscription_body() -> String {
    json!({
        "kind": "androidpublisher#subscriptionPurchaseV2",
        "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
        "lineItems": [{
            "productId": "pro_monthly",
            "expiryTime": "2026-12-01T00:00:00Z",
            "autoRenewingPlan": { "autoRenewEnabled": true },
        }],
        "etag": "etag-1",
        "latestOrderId": "GPA.1111-2222-3333-44444",
        "testPurchase": {},
    })
    .to_string()
}

impl PlayGateway for FakePlay {
    fn send<'a>(&'a self, request: PlayRequest) -> PlayFuture<'a> {
        self.requests.lock().unwrap().push(request.clone());
        let body = if request.url.contains("orders:batchGet") {
            json!({
                "orders": [{
                    "orderId": "GPA.1111-2222-3333-44444",
                    "purchaseToken": "play_token",
                    "lineItems": [{ "productId": "pro_monthly", "subscriptionDetails": {} }],
                }]
            })
            .to_string()
        } else if request.url.contains("/purchases/subscriptionsv2/tokens/") {
            subscription_body()
        } else if request.url.contains("/purchases/products/") {
            json!({
                "purchaseState": 0,
                "purchaseTimeMillis": "1767225600000",
                "consumptionState": 0,
                "orderId": "GPA.9999-8888-7777-66666",
                "purchaseType": 0,
            })
            .to_string()
        } else {
            String::new()
        };
        Box::pin(async move { Ok(PlayResponse::json(200, body)) })
    }
}

struct FakeTokens;

impl PlayTokenSource for FakeTokens {
    fn access_token<'a>(&'a self, _account: &'a ServiceAccount) -> PlayTokenFuture<'a> {
        Box::pin(async { Ok("play-access-token".to_owned()) })
    }
}

// ---- HTTP helpers ------------------------------------------------------------------------------

async fn call(
    router: &Router,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(http::header::COOKIE, "fr_session=sess_admin")
        .header(http::header::CONTENT_TYPE, "application/json");
    let request = match body {
        Some(body) => request.body(Body::from(body.to_string())).unwrap(),
        None => request.body(Body::empty()).unwrap(),
    };
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            panic!(
                "{method} {path}: not JSON: {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, value)
}

async fn call_as(
    router: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        builder = builder.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        builder = builder.header(http::header::AUTHORIZATION, authorization);
    }
    builder = builder.header(http::header::CONTENT_TYPE, "application/json");
    let request = match body {
        Some(body) => builder.body(Body::from(body.to_string())).unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, value)
}

fn path(route: &str) -> String {
    format!("/v2/projects/proj_act/{route}")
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

fn param_error(message: &str, param: &str) -> Value {
    let mut body = json!({
        "object": "error",
        "type": "parameter_error",
        "message": message,
        "param": param,
        "doc_url": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#parameter-error",
        "retryable": false,
    });
    body["message"] = json!(format!("{param}: {message}"));
    body
}

async fn scalar(client: &Client, sql: &str, params: &[&dyn fr_db::Param]) -> Value {
    let row = client.query_one(sql, params).await.expect(sql);
    let value: Option<String> = row.get(0);
    json!(value)
}

// ---- The test ----------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn customer_actions_match_the_typescript() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();

    let client = connect_ready(&url).await;
    drop(client);

    let play = Arc::new(FakePlay::default());
    let state = AppState::with_clock(&url, ts(NOW))
        .with_play_gateway(play.clone())
        .with_play_tokens(Arc::new(FakeTokens));
    let router = fr_api::router_with_state(state);

    // 1. Auth: no session is 401, a viewer is 403 on every write, a read-only key too, another
    //    project is 404.
    let (status, body) = call_as(
        &router,
        "GET",
        &path("customers/user_paid/aliases"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(
        body,
        error_body(
            "authentication_error",
            "Missing API key. Send Authorization: Bearer <secret key>.",
            StatusCode::UNAUTHORIZED
        )
    );
    let (status, body) = call_as(
        &router,
        "DELETE",
        &path("customers/user_free"),
        Some("fr_session=sess_viewer"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["type"], json!("authorization_error"));
    let (status, body) = call_as(
        &router,
        "POST",
        &path("customers/user_free/actions/assign_offering"),
        None,
        Some("Bearer test"),
        Some(&json!({"offering_id": null})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let (status, body) = call_as(
        &router,
        "POST",
        "/v2/projects/proj_other/customers/user_other/actions/assign_offering",
        Some("fr_session=sess_admin"),
        None,
        Some(&json!({"offering_id": null})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["type"], json!("resource_missing"));

    // 2. GET /aliases: the list envelope, `created_at` in ms, an unknown cursor is a 400.
    let (status, body) = call(&router, "GET", &path("customers/user_paid/aliases"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                {"object": "customer.alias", "id": "user_paid", "created_at": ms("2026-01-10T00:00:00Z")},
                {"object": "customer.alias", "id": "anon_paid", "created_at": ms("2026-01-10T01:00:00Z")},
            ],
            "next_page": null,
            "url": "/v2/projects/proj_act/customers/user_paid/aliases",
        })
    );
    let (status, body) = call(
        &router,
        "GET",
        &path("customers/user_paid/aliases?starting_after=nobody"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("starting_after"));

    // 3. GET /attributes lists every value-bearing attribute, sorted by name.
    let (status, body) = call(
        &router,
        "GET",
        &path("customers/user_paid/attributes"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"],
        json!([
            {"object": "customer.attribute", "name": "$email", "value": "paid@example.com", "updated_at": 1},
            {"object": "customer.attribute", "name": "plan", "value": "gold", "updated_at": 2},
        ])
    );

    // 4. POST /attributes: API writes win, `null` deletes, the answer is the whole list.
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/attributes"),
        Some(&json!({"attributes": [{"name": "plan", "value": "silver"}, {"name": "$email", "value": null}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [{"object": "customer.attribute", "name": "plan", "value": "silver", "updated_at": ms(NOW)}],
            "next_page": null,
            "url": "/v2/projects/proj_act/customers/user_free/attributes",
        })
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/attributes"),
        Some(&json!({"attributes": []})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        param_error("Array must contain at least 1 element(s)", "attributes")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/attributes"),
        Some(&json!({"attributes": [{"name": "", "value": "x"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("attributes.0.name"));

    // 5. GET /active_entitlements: the catalog's lookup order and the expiry.
    let (status, body) = call(
        &router,
        "GET",
        &path("customers/user_paid/active_entitlements"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"],
        json!([
            {"object": "customer.active_entitlement", "entitlement_id": "entl_premium", "expires_at": Value::Null},
            {"object": "customer.active_entitlement", "entitlement_id": "entl_pro", "expires_at": ms("2026-12-01T00:00:00Z")},
        ])
    );

    // 6. GET /win_back_offers: one item per App Store chain, oldest first.
    let (status, body) = call(
        &router,
        "GET",
        &path("customers/user_trial/win_back_offers"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"],
        json!([{
            "object": "win_back_offer_eligibility",
            "subscription_id": "sub_trial",
            "product_id": "pro_monthly",
            "store": "app_store",
            "offer_ids": ["winback_1"],
            "updated_at": ms("2026-02-11T00:00:00Z"),
        }])
    );

    // 7. GET /customer_center: the SDK configuration, and the platform guard.
    let (status, body) = call(
        &router,
        "GET",
        &path("customers/user_paid/customer_center?locale=fr"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("customer_center_config"));
    assert!(body["customer_center"].is_object(), "{body}");
    let (status, body) = call(
        &router,
        "GET",
        &path("customers/user_paid/customer_center?platform=windows"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("platform must be ios, android, macos, web or amazon.")
    );

    // 8. GET /authenticated_management_url: the fixed store pages, the Play sku with its package.
    let (status, body) = call(
        &router,
        "GET",
        &path("subscriptions/sub_ios/authenticated_management_url"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"object": "authenticated_management_url", "management_url": "https://apps.apple.com/account/subscriptions"})
    );
    let (status, body) = call(
        &router,
        "GET",
        &path("subscriptions/sub_play/authenticated_management_url"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["management_url"],
        json!(
            "https://play.google.com/store/account/subscriptions?sku=pro_monthly&package=com.example.scanner"
        )
    );
    let (status, body) = call(
        &router,
        "GET",
        &path("subscriptions/sub_nope/authenticated_management_url"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Subscription not found."));

    // 9. GET /subscriptions/{id}: the subscription shape, its entitlements and its transactions.
    let (status, body) = call(&router, "GET", &path("subscriptions/sub_ios"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("subscription"));
    assert_eq!(body["id"], json!("sub_ios"));
    assert_eq!(body["customer_id"], json!("user_paid"));
    assert_eq!(body["store"], json!("app_store"));
    assert_eq!(body["status"], json!("active"));
    assert_eq!(body["gives_access"], json!(true));
    assert_eq!(body["product_id"], json!("prod_monthly"));
    let (status, body) = call(
        &router,
        "GET",
        &path("subscriptions/sub_ios/entitlements"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["id"], json!("entl_pro"));
    let (status, body) = call(
        &router,
        "GET",
        &path("subscriptions/sub_ios/transactions"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["id"], json!("ios_tx_1"));
    assert_eq!(
        body["items"][0]["object"],
        json!("subscription_transaction")
    );
    assert_eq!(body["items"][0]["revenue_in_usd"]["gross"], json!(4.99));
    let (status, body) = call(
        &router,
        "GET",
        &path("subscriptions/sub_ios/transactions?starting_after=nope"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // 10. GET /purchases/{id} and its entitlements.
    let (status, body) = call(&router, "GET", &path("purchases/pur_lifetime"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("purchase"));
    assert_eq!(body["id"], json!("pur_lifetime"));
    assert_eq!(body["product_id"], json!("prod_lifetime"));
    let (status, body) = call(
        &router,
        "GET",
        &path("purchases/pur_lifetime/entitlements"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["id"], json!("entl_premium"));

    // 11. POST /actions/grant_entitlement: a promotional chain, 201 with the customer; a second
    //     grant within two hours of the same expiry is the same chain.
    let expires = ms("2026-10-01T00:00:00Z");
    let grant = json!({"entitlement_id": "entl_premium", "expires_at": expires});
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/actions/grant_entitlement"),
        Some(&grant),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["id"], json!("user_free"));
    assert_eq!(
        body["active_entitlements"]["items"][0]["entitlement_id"],
        json!("entl_premium")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/actions/grant_entitlement"),
        Some(&grant),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let check = connect_ready(&url).await;
    let count: i64 = check
        .query_one(
            "select count(*) from subscriptions where customer_id = 'cust_free' and store = 'promotional'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(count, 1, "the duplicate grant reuses the chain");
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/actions/grant_entitlement"),
        Some(&json!({"entitlement_id": "entl_pro", "expires_at": ms("2026-08-01T00:00:00Z")})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["message"], json!("expires_at must be in the future."));
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/actions/grant_entitlement"),
        Some(&json!({"entitlement_id": "entl_nope", "expires_at": expires})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Entitlement not found."));

    // 12. POST /actions/revoke_granted_entitlement: the chain expires now; a second revoke is 404.
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/actions/revoke_granted_entitlement"),
        Some(&json!({"entitlement_id": "entl_premium"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["active_entitlements"]["items"], json!([]));
    let expires_at = scalar(&check, EXPIRES_AT_TEXT_SQL, &[]).await;
    assert_eq!(expires_at, json!("2026-09-01T12:00:00Z"));
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/actions/revoke_granted_entitlement"),
        Some(&json!({"entitlement_id": "entl_premium"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["param"], json!("entitlement_id"));

    // 13. POST /actions/assign_offering: `{}`, the override written, `null` clears it.
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/actions/assign_offering"),
        Some(&json!({"offering_id": "ofrng_default"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({}));
    let override_id = scalar(
        &check,
        "select offering_override_id from customers where id = 'cust_free'",
        &[],
    )
    .await;
    assert_eq!(override_id, json!("ofrng_default"));
    let (status, _) = call(
        &router,
        "POST",
        &path("customers/user_free/actions/assign_offering"),
        Some(&json!({"offering_id": null})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let override_id = scalar(
        &check,
        "select offering_override_id from customers where id = 'cust_free'",
        &[],
    )
    .await;
    assert_eq!(override_id, Value::Null);
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/actions/assign_offering"),
        Some(&json!({"offering_id": "ofrng_nope"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Offering not found."));

    // 14. POST /actions/transfer: rows and transactions move, a TRANSFER event is recorded (and
    //     queued to the project's webhooks), the target is created when it is new.
    let project_id: String = check
        .query_one(
            "select project_id from customers where id = 'cust_paid'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    check
        .execute(
            "insert into webhooks (id, project_id, name, url, signing_secret) \
             values ('wh_transfer', $1, 'Transfers', 'https://hooks.test/transfer', 'whsec_t')",
            &[&project_id],
        )
        .await
        .unwrap();
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_paid/actions/transfer"),
        Some(&json!({"target_customer_id": "user_target"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["source_customer"]["id"], json!("user_paid"));
    assert_eq!(body["target_customer"]["id"], json!("user_target"));
    assert_eq!(
        body["target_customer"]["active_entitlements"]["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let moved: i64 = check
        .query_one(
            "select count(*) from subscriptions where customer_id = 'cust_target'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(moved, 2);
    let moved: i64 = check
        .query_one(
            "select count(*) from non_subscriptions where customer_id = 'cust_target'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(moved, 2);
    let moved: i64 = check
        .query_one(
            "select count(*) from transactions where customer_id = 'cust_target'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(moved, 3);
    let transfer_event: Value = check
        .query_one(
            "select payload from events where type = 'TRANSFER' and customer_id = 'cust_target'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    // `recordEvent` stores `{api_version, event}`, the body webhooks receive.
    assert_eq!(transfer_event["api_version"], json!("1.0"));
    let transfer_event = &transfer_event["event"];
    assert_eq!(transfer_event["type"], json!("TRANSFER"));
    assert_eq!(
        transfer_event["transferred_from"],
        json!(["anon_paid", "user_paid"])
    );
    assert_eq!(transfer_event["transferred_to"], json!(["user_target"]));
    let queued: i64 = check
        .query_one(
            "select count(*) from webhook_deliveries d join events e on e.id = d.event_id \
             where d.webhook_id = 'wh_transfer' and e.type = 'TRANSFER' and d.status = 'pending'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(queued, 1);
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/actions/transfer"),
        Some(&json!({"target_customer_id": "user_target", "app_ids": ["app_play"]})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["message"],
        json!("The customer has no subscriptions or one-time purchases to transfer.")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_paid/actions/transfer"),
        Some(&json!({"target_customer_id": "user_paid"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("target_customer_id"));

    // 15. Store actions on the Google Play subscription: cancel, defer, refund, and the transaction
    //     refund's shape.
    let (status, body) = call(
        &router,
        "POST",
        &path("subscriptions/sub_play/actions/cancel"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["store"], json!("play_store"));
    assert!(
        play.urls().iter().any(|url| url.ends_with(":cancel")),
        "{:?}",
        play.urls()
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("subscriptions/sub_play/actions/extend"),
        Some(&json!({"extend_by_days": 30})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        play.urls().iter().any(|url| url.ends_with(":defer")),
        "{:?}",
        play.urls()
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("subscriptions/sub_play/actions/extend"),
        Some(&json!({"extend_by_days": 400})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("extend_by_days must be a whole number from 1 to 365.")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("subscriptions/sub_play/actions/refund"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        play.urls().iter().any(|url| url.ends_with(":revoke")),
        "{:?}",
        play.urls()
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("subscriptions/sub_play/transactions/GPA.1111-2222-3333-44444/actions/refund"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("subscription_transaction"));
    assert_eq!(body["id"], json!("GPA.1111-2222-3333-44444"));
    assert!(body["revenue_in_usd"]["gross"].is_number(), "{body}");
    assert!(
        play.urls().iter().any(|url| url.contains(":refund")),
        "{:?}",
        play.urls()
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("subscriptions/sub_play/transactions/nope/actions/refund"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Transaction not found."));

    // 16. An App Store action without the in-app purchase key is a 422 naming what is missing.
    let (status, body) = call(
        &router,
        "POST",
        &path("subscriptions/sub_ios/actions/extend"),
        Some(&json!({"extend_by_days": 7, "extend_reason_code": "customer_satisfaction"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["type"], json!("store_error"));
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("in-app purchase key"),
        "{body}"
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("subscriptions/sub_ios/actions/extend"),
        Some(&json!({"extend_by_days": 7})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("extend_reason_code is required for App Store subscriptions.")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("subscriptions/sub_ios/actions/cancel"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["type"], json!("unprocessable_entity_error"));

    // 17. POST /purchases/{id}/actions/refund: a Play one-time purchase is refunded and voided.
    let (status, body) = call(
        &router,
        "POST",
        &path("purchases/pur_play/actions/refund"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("purchase"));
    assert!(
        play.urls().iter().any(|url| url.contains(":refund")),
        "{:?}",
        play.urls()
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("purchases/pur_lifetime/actions/refund"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["type"], json!("unprocessable_entity_error"));

    // 18. POST /actions/restore_purchase_by_order_id: the Play order is found and applied; an
    //     unknown order is a 404 with the parameter.
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/actions/restore_purchase_by_order_id"),
        Some(&json!({"order_id": "GPA.1111-2222-3333-44444"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], json!("user_free"));
    assert!(
        play.urls()
            .iter()
            .any(|url| url.contains("orders:batchGet"))
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/actions/restore_purchase_by_order_id"),
        Some(&json!({"order_id": "WLKQ7VJ8Q7"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["param"], json!("order_id"));

    // 19. In-app currencies: the ledger route writes rows and the balance, update_balance only the
    //     cache, a negative balance is a 422, an unknown currency a 404 and an empty batch a 400.
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/virtual_currencies/transactions"),
        Some(&json!({"adjustments": {"credits": 10, "gems": 3}, "reference": "gift"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"],
        json!([
            {"object": "virtual_currency_balance", "currency_code": "credits", "balance": 10, "name": "Credits", "description": "Spend them in the app"},
            {"object": "virtual_currency_balance", "currency_code": "gems", "balance": 3, "name": "Gems"},
        ])
    );
    let ledger: i64 = check
        .query_one(
            "select count(*) from virtual_currency_transactions where customer_id = 'cust_free' and source = 'api' and reference = 'gift'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(ledger, 2);
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/virtual_currencies/update_balance"),
        Some(&json!({"adjustments": {"credits": -4}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["balance"], json!(6));
    let ledger: i64 = check
        .query_one(
            "select count(*) from virtual_currency_transactions where customer_id = 'cust_free'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(ledger, 2, "update_balance writes no ledger row");
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/virtual_currencies/transactions"),
        Some(&json!({"adjustments": {"credits": -100}})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["message"],
        json!("Balance of credits is 6; it cannot go below zero.")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/virtual_currencies/transactions"),
        Some(&json!({"adjustments": {"nope": 1}})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("In-app currency nope not found."));
    let (status, body) = call(
        &router,
        "POST",
        &path("customers/user_free/virtual_currencies/transactions"),
        Some(&json!({"adjustments": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("adjustments must name at least one currency.")
    );

    // 20. POST /test_purchases: a Test Store subscription goes through the purchase pipeline; the
    //     answer names the scenario, the token, the recorded event types and both shapes.
    let (status, body) = call(
        &router,
        "POST",
        &path("test_purchases"),
        Some(&json!({"app_user_id": "user_test", "product_id": "test_monthly", "price": 3.0, "currency": "EUR"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["object"], json!("test_purchase"));
    assert_eq!(body["scenario"], json!("purchase"));
    assert!(
        body["store_transaction_id"]
            .as_str()
            .unwrap()
            .starts_with("test_")
    );
    let recorded: Vec<String> = check
        .query(
            "select type from events where customer_id = (select id from customers where original_app_user_id = 'user_test') order by event_timestamp_ms, created_at",
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    let event_customer = scalar(
        &check,
        "select customer_id from events where customer_id = (select id from customers where original_app_user_id = 'user_test') limit 1",
        &[],
    )
    .await;
    let sub_customer = scalar(
        &check,
        "select customer_id from subscriptions where store_key = $1",
        &[&body["store_transaction_id"].as_str().unwrap()],
    )
    .await;
    assert_eq!(
        event_customer, sub_customer,
        "the events and the chain share an owner: {body}"
    );
    assert!(!recorded.is_empty(), "{body}");
    assert_eq!(
        body["event_types"],
        json!(recorded),
        "the answer lists every event the purchase recorded: {recorded:?} vs {body}"
    );
    assert_eq!(body["customer"]["id"], json!("user_test"));
    assert_eq!(body["subscription"]["store"], json!("test_store"));
    assert_eq!(body["purchase"], Value::Null);
    let (status, body) = call(
        &router,
        "POST",
        &path("test_purchases"),
        Some(&json!({"app_user_id": "user_test", "product_id": "test_gems"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["purchase"]["product_id"], json!("prod_test_one"));
    assert_eq!(body["subscription"], Value::Null);
    let (status, body) = call(
        &router,
        "POST",
        &path("test_purchases"),
        Some(&json!({"app_user_id": "user_test", "product_id": "nope"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("product_id does not match a product of the Test Store app.")
    );
    let (status, body) = call(
        &router,
        "POST",
        &path("test_purchases"),
        Some(
            &json!({"app_user_id": "user_test", "product_id": "test_gems", "scenario": "renewal"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        json!("The renewal scenario needs a subscription product.")
    );

    // 21. GET /events: the project log, newest first, paywall events hidden unless asked for.
    let (status, body) = call(&router, "GET", &path("events"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let types: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["type"].as_str().unwrap())
        .collect();
    assert!(!types.contains(&"PAYWALL_IMPRESSION"), "{types:?}");
    assert!(types.contains(&"TRANSFER"), "{types:?}");
    assert!(types.contains(&"INITIAL_PURCHASE"), "{types:?}");
    let (status, body) = call(
        &router,
        "GET",
        &path("events?include_paywall_events=true&type=PAYWALL_IMPRESSION"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["type"], json!("PAYWALL_IMPRESSION"));
    let (status, body) = call(&router, "GET", &path("events?environment=staging"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["param"], json!("environment"));

    // 22. DELETE /customers/{id}: the row, its aliases and its subscriber tokens are gone; the
    //     answer names the id the caller used.
    let (status, body) = call(&router, "DELETE", &path("customers/user_trial"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"object": "customer", "id": "user_trial", "deleted_at": ms(NOW)})
    );
    let gone: i64 = check
        .query_one(
            "select count(*) from customers where id = 'cust_trial'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(gone, 0);
    let (status, body) = call(&router, "GET", &path("customers/user_trial/aliases"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Customer not found."));
    let (status, body) = call(&router, "DELETE", &path("customers/user_paid"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tokens: i64 = check
        .query_one(
            "select count(*) from subscriber_tokens where app_user_id = 'user_paid'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(tokens, 0, "the customer's subscriber tokens are revoked");
}
