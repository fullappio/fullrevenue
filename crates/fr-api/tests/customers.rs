#![recursion_limit = "512"]

//! The read-only API v2 customer routes against a real database:
//! `GET /v2/projects/{project_id}/customers` (list, search, cursor pages), the customer detail with
//! `expand=attributes`, `customer_summaries`, the customer's subscriptions, purchases and events,
//! in-app currency balances, attribution, `customer_lists` (built-in lists, sort, search, summary
//! cards) and `customer_lists/export`.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`] (one project with 40
//! customers covering every list and status, plus a second project for the 404s and the auth
//! principals) and calls the axum router with `tower::ServiceExt::oneshot`, exactly like the Worker
//! adapter will.
//!
//! What it proves:
//! - the customer shape (no detail members on the list; `active_entitlements`, `experiment` and the
//!   embedded attribute list on the detail), `ms()` timestamps, nulls;
//! - RevenueCat's exact search (app user id, `$email` case-insensitively, a subscription store key,
//!   a one-time purchase id) and the `(first_seen, id)` keyset pages;
//! - the subscription shape (status, `gives_access`, revenue split with the store commission,
//!   embedded entitlements, environment, country), the purchase shape (consumable entitlements,
//!   refund status) and the event shape (`body` unwrapped from `payload.event`, paywall events
//!   hidden unless asked for);
//! - `customer_summaries` (revenue, stores, active and granted entitlements, prices, override);
//! - `customer_lists`: the five built-in lists, statuses, latest purchase, `spent_in_usd`, the exact
//!   summary cards, the sort keys and the `starting_after` cursor being the internal customer id;
//! - the CSV export (header, cells, `\r\n`, Content-Disposition);
//! - auth: 401 without a session, 403 for a role or key without the scope, 404 for another project,
//!   an unknown customer, an unknown cursor and a saved-audience list name.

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

/// The customer members every answer carries (the list shape, without detail members).
fn customer_row(id: &str, first_seen: &str, last_seen: &str, country: Value) -> Value {
    json!({
        "object": "customer",
        "id": id,
        "project_id": "proj_cust",
        "first_seen_at": ms(first_seen),
        "last_seen_at": ms(last_seen),
        "last_seen_app_version": Value::Null,
        "last_seen_country": country,
        "last_seen_platform": "android",
        "last_seen_platform_version": Value::Null,
    })
}

/// A simple `customer_list_row` with no purchase.
fn list_row(
    id: &str,
    customer_uuid: &str,
    first_seen: &str,
    last_seen: &str,
    country: Value,
) -> Value {
    json!({
        "object": "customer_list_row",
        "id": id,
        "customer_uuid": customer_uuid,
        "email": Value::Null,
        "subscription_status": "none",
        "auto_renewal_status": Value::Null,
        "first_seen_at": ms(first_seen),
        "last_seen_at": ms(last_seen),
        "spent_in_usd": 0.0,
        "latest_purchase": Value::Null,
        "country": country,
        "platform": "android",
    })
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

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn customer_reads_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the customers");
    drop(client);

    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // 1. The customer list: newest first, keyset pages, and the list envelope.
    let (status, body) = call(&router, &path("customers?limit=3"), ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                customer_row("user_040", "2026-01-01T00:40:00Z", "2026-01-02T00:40:00Z", json!("fr")),
                customer_row("user_039", "2026-01-01T00:39:00Z", "2026-01-02T00:39:00Z", Value::Null),
                customer_row("user_038", "2026-01-01T00:38:00Z", "2026-01-02T00:38:00Z", json!("DE")),
            ],
            "next_page": "/v2/projects/proj_cust/customers?limit=3&starting_after=user_038",
            "url": "/v2/projects/proj_cust/customers",
        })
    );
    assert_eq!(body["items"][2]["last_seen_country"], json!("DE"));
    assert_eq!(body["items"][1]["last_seen_country"], Value::Null);

    let (status, page) = call(
        &router,
        &path("customers?limit=3&starting_after=user_038"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let ids: Vec<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["user_037", "user_036", "user_035"]);
    assert_eq!(
        page["next_page"],
        json!("/v2/projects/proj_cust/customers?limit=3&starting_after=user_035")
    );

    // 2. RevenueCat's exact search: an alias, an email (any case), a one-time purchase id, a store
    //    key, and no match.
    for (search, expected) in [
        ("user_017", "user_017"),
        ("ONE@example.com", "user_001"),
        ("2100000001", "user_001"),
        ("txn_s1", "user_001"),
    ] {
        let (status, body) = call(
            &router,
            &path(&format!("customers?search={search}")),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{search}: {body}");
        let items = body["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "{search}: {body}");
        assert_eq!(items[0]["id"], json!(expected), "{search}");
        assert_eq!(body["next_page"], Value::Null);
    }
    let (status, body) = call(&router, &path("customers?search=nobody"), ADMIN, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"], json!([]));
    assert_eq!(body["next_page"], Value::Null);

    // An unknown cursor is a 400, never a silent restart.
    let (status, body) = call(
        &router,
        &path("customers?starting_after=nobody"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "starting_after does not match a customer in this project.",
                StatusCode::BAD_REQUEST
            ),
            "starting_after"
        )
    );

    // 3. The customer detail with attributes, active entitlements and the experiment.
    let (status, body) = call(
        &router,
        &path("customers/user_001?expand=attributes"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "customer",
            "id": "user_001",
            "project_id": "proj_cust",
            "first_seen_at": ms("2026-01-01T00:01:00Z"),
            "last_seen_at": ms("2026-01-02T00:01:00Z"),
            "last_seen_app_version": "1.2.0",
            "last_seen_country": "us",
            "last_seen_platform": "iOS",
            "last_seen_platform_version": Value::Null,
            "active_entitlements": {
                "object": "list",
                "items": [
                    {"object": "customer.active_entitlement", "entitlement_id": "entl_premium", "expires_at": Value::Null},
                    {"object": "customer.active_entitlement", "entitlement_id": "entl_pro", "expires_at": ms("2026-10-01T00:00:00Z")},
                ],
                "next_page": Value::Null,
                "url": "/v2/projects/proj_cust/customers/user_001/active_entitlements",
            },
            "experiment": {"object": "experiment_enrollment", "id": "exp_001", "name": "Checkout copy", "variant": "b"},
            "attributes": {
                "object": "list",
                "items": [
                    {"object": "customer.attribute", "name": "$email", "value": "one@example.com", "updated_at": 1767225660000i64},
                    {"object": "customer.attribute", "name": "plan", "value": "vip", "updated_at": 1767225660100i64},
                ],
                "next_page": Value::Null,
                "url": "/v2/projects/proj_cust/customers/user_001/attributes",
            },
        })
    );

    // The same customer by the anonymous alias: the `id` stays the original app user id.
    let (status, by_alias) = call(
        &router,
        &path("customers/%24RCAnonymousID%3Aaaa111"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{by_alias}");
    assert_eq!(by_alias["id"], json!("user_001"));
    assert_eq!(
        by_alias["active_entitlements"],
        json!(body["active_entitlements"])
    );

    // Without `expand=attributes` the attribute list is absent, like the TypeScript spread.
    let (status, plain) = call(&router, &path("customers/user_001"), ADMIN, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(plain.get("attributes").is_none(), "{plain}");

    // 4. customer_summaries: revenue, stores, entitlements, prices and the current offering.
    let (status, body) = call(
        &router,
        &path("customer_summaries?ids=user_001,missing,user_001"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(
        body["items"][0],
        json!({
            "object": "customer_summary",
            "id": "user_001",
            "original_app_user_id": "user_001",
            "aliases": ["$RCAnonymousID:aaa111", "user_001"],
            "total_revenue_in_usd": 69.97,
            "sandbox_revenue_in_usd": 9.98,
            "country": "US",
            "platform": "iOS",
            "stores": ["app_store", "test_store"],
            "offering_override": Value::Null,
            // `currentOfferingFor`: user_001 is enrolled in the running experiment (variant b).
            "current_offering": {"id": "ofrng_default", "lookup_key": "default", "display_name": "Standard", "source": "experiment",
                "experiment_id": "exp_001", "experiment_name": "Checkout copy", "variant": "b", "variant_name": "Short"},
            "blocked": false,
            "active_entitlements": [
                {
                    "entitlement_id": "entl_premium", "lookup_key": "premium", "display_name": "Premium forever",
                    "expires_at": Value::Null, "source": "purchase",
                    "product_identifier": "lifetime", "product_plan_identifier": Value::Null,
                },
                {
                    "entitlement_id": "entl_pro", "lookup_key": "pro", "display_name": "Pro access",
                    "expires_at": ms("2026-10-01T00:00:00Z"), "source": "purchase",
                    "product_identifier": "pro_monthly", "product_plan_identifier": Value::Null,
                },
            ],
            "granted_entitlements": [],
            "subscriptions": [
                {
                    "id": "sub_0001", "product_identifier": "pro_monthly", "product_plan_identifier": Value::Null,
                    "product_display_name": "Pro Monthly", "duration": "P1M", "period_type": "normal",
                    "price": {"amount": 9.99, "currency": "USD"}, "price_in_usd": 9.99,
                    "will_renew_product_identifier": Value::Null,
                },
                {
                    "id": "sub_0002", "product_identifier": "test_monthly", "product_plan_identifier": Value::Null,
                    "product_display_name": "Test Monthly", "duration": "P1M", "period_type": "normal",
                    "price": {"amount": 4.99, "currency": "USD"}, "price_in_usd": 4.99,
                    "will_renew_product_identifier": Value::Null,
                },
            ],
            "purchases": [
                {
                    "id": "pur_0001", "product_identifier": "lifetime", "product_display_name": "Lifetime",
                    "is_consumable": false, "price": {"amount": 49.99, "currency": "USD"},
                },
                {
                    "id": "pur_0002", "product_identifier": "coins_100", "product_display_name": "100 coins",
                    "is_consumable": true, "price": {"amount": 4.99, "currency": "USD"},
                },
            ],
        })
    );
    assert_eq!(
        body["url"],
        json!("/v2/projects/proj_cust/customer_summaries")
    );
    assert_eq!(body["next_page"], Value::Null);

    // A trial customer: no revenue, no country, one active entitlement and one subscription.
    let (status, body) = call(
        &router,
        &path("customer_summaries?ids=user_020"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"][0],
        json!({
            "object": "customer_summary",
            "id": "user_020",
            "original_app_user_id": "user_020",
            "aliases": ["user_020"],
            "total_revenue_in_usd": 0.0,
            "sandbox_revenue_in_usd": 0.0,
            "country": Value::Null,
            "platform": Value::Null,
            "stores": ["app_store"],
            "offering_override": Value::Null,
            // Not enrolled: the running experiment's assignment is computed without recording it.
            "current_offering": {"id": "ofrng_default", "lookup_key": "default", "display_name": "Standard", "source": "experiment",
                "experiment_id": "exp_001", "experiment_name": "Checkout copy", "variant": "a", "variant_name": "Control"},
            "blocked": false,
            "active_entitlements": [
                {
                    "entitlement_id": "entl_pro", "lookup_key": "pro", "display_name": "Pro access",
                    "expires_at": ms("2026-12-01T00:00:00Z"), "source": "purchase",
                    "product_identifier": "pro_monthly", "product_plan_identifier": Value::Null,
                },
            ],
            "granted_entitlements": [],
            "subscriptions": [
                {
                    "id": "sub_0120", "product_identifier": "pro_monthly", "product_plan_identifier": Value::Null,
                    "product_display_name": "Pro Monthly", "duration": "P1M", "period_type": "trial",
                    "price": Value::Null, "price_in_usd": Value::Null,
                    "will_renew_product_identifier": Value::Null,
                },
            ],
            "purchases": [],
        })
    );

    // 5. Subscriptions: status, access, revenue split and embedded entitlements.
    let (status, body) = call(
        &router,
        &path("customers/user_001/subscriptions?limit=2"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                {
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
                },
                {
                    "object": "subscription", "id": "sub_0002", "customer_id": "user_001",
                    "original_customer_id": "user_001", "product_id": "prod_test",
                    "starts_at": ms("2026-08-01T00:00:00Z"),
                    "current_period_starts_at": ms("2026-08-01T00:00:00Z"),
                    "current_period_ends_at": ms("2026-09-15T00:00:00Z"),
                    "ends_at": ms("2026-09-15T00:00:00Z"),
                    "gives_access": true, "pending_payment": false,
                    "auto_renewal_status": "will_renew", "status": "active",
                    "total_revenue_in_usd": {
                        "currency": "USD", "gross": 4.99, "commission": 0.0, "tax": 0.0, "proceeds": 4.99,
                    },
                    "presented_offering_id": Value::Null,
                    "entitlements": {
                        "object": "list",
                        "items": [{
                            "object": "entitlement", "id": "entl_pro", "project_id": "proj_cust",
                            "lookup_key": "pro", "display_name": "Pro access",
                            "created_at": ms("2026-01-03T00:00:00Z"), "state": "active",
                        }],
                        "next_page": Value::Null,
                        "url": "/v2/projects/proj_cust/subscriptions/sub_0002/entitlements",
                    },
                    "environment": "sandbox", "store": "test_store",
                    "store_subscription_identifier": "test_2000000002", "ownership": "purchased",
                    "country": "US", "management_url": Value::Null,
                },
            ],
            "next_page": Value::Null,
            "url": "/v2/projects/proj_cust/customers/user_001/subscriptions",
        })
    );

    // `environment=production` drops the sandbox chain; an invalid value is a 400.
    let (status, body) = call(
        &router,
        &path("customers/user_001/subscriptions?environment=production"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["id"], json!("sub_0001"));
    let (status, body) = call(
        &router,
        &path("customers/user_001/subscriptions?environment=test"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "environment must be sandbox or production.",
                StatusCode::BAD_REQUEST
            ),
            "environment"
        )
    );

    // 6. Purchases: the consumable has no entitlements, the non-consumable unlocks one.
    let (status, body) = call(
        &router,
        &path("customers/user_001/purchases?limit=2"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                {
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
                },
                {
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
                },
            ],
            "next_page": Value::Null,
            "url": "/v2/projects/proj_cust/customers/user_001/purchases",
        })
    );

    // 7. Events: newest first, the paywall impression behind `include_paywall_events`, and the
    //    `payload.event` body unwrapped.
    let (status, body) = call(
        &router,
        &path("customers/user_001/events?limit=2"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "customer.event", "id": "evt_004", "app_id": "app_ios", "type": "CANCELLATION",
                    "body": {
                        "id": "evt_004", "type": "CANCELLATION", "store": "APP_STORE",
                        "environment": "PRODUCTION", "product_id": "pro_monthly",
                    },
                    "created_at": ms("2026-08-10T00:00:04Z"),
                    "occurred_at": ms("2026-08-10T00:00:00Z"),
                },
                {
                    "object": "customer.event", "id": "evt_002", "app_id": "app_ios", "type": "RENEWAL",
                    "body": {
                        "id": "evt_002", "type": "RENEWAL", "store": "APP_STORE",
                        "environment": "PRODUCTION", "product_id": "pro_monthly", "period_type": "NORMAL",
                    },
                    "created_at": ms("2026-08-01T00:00:02Z"),
                    "occurred_at": ms("2026-08-01T00:00:00Z"),
                },
            ],
            "next_page": "/v2/projects/proj_cust/customers/user_001/events?limit=2&starting_after=evt_002",
            "url": "/v2/projects/proj_cust/customers/user_001/events",
        })
    );
    let (status, body) = call(
        &router,
        &path("customers/user_001/events?limit=2&include_paywall_events=true"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["evt_004", "evt_003"]);
    assert_eq!(
        body["next_page"],
        json!(
            "/v2/projects/proj_cust/customers/user_001/events?limit=2&include_paywall_events=true&starting_after=evt_003"
        )
    );
    let (status, body) = call(
        &router,
        &path("customers/user_001/events?include_paywall_events=yes"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "include_paywall_events must be true or false.",
                StatusCode::BAD_REQUEST
            ),
            "include_paywall_events"
        )
    );

    // 8. In-app currency balances: only non-zero unless asked for, and the description spread.
    let (status, body) = call(
        &router,
        &path("customers/user_001/virtual_currencies"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [{
                "object": "virtual_currency_balance", "currency_code": "credits", "balance": 120,
                "name": "Credits", "description": "Spend them in the app",
            }],
            "next_page": Value::Null,
            "url": "/v2/projects/proj_cust/customers/user_001/virtual_currencies",
        })
    );
    let (status, body) = call(
        &router,
        &path("customers/user_001/virtual_currencies?include_empty_balances=true"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"],
        json!([
            {
                "object": "virtual_currency_balance", "currency_code": "credits", "balance": 120,
                "name": "Credits", "description": "Spend them in the app",
            },
            {"object": "virtual_currency_balance", "currency_code": "gems", "balance": 0, "name": "Gems"},
        ])
    );

    // 9. Attribution.
    let (status, body) = call(
        &router,
        &path("customers/user_001/attribution"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "customer_attribution_result",
            "attribution": {
                "object": "customer_attribution",
                "media_source": "Apple Search Ads", "campaign": "Launch", "campaign_id": "camp_1",
                "ad_group": "Group A", "ad_group_id": "group_1", "ad": "Ad 1", "ad_id": "ad_1",
                "keyword": "scanner", "keyword_id": "kw_1", "creative": "creative_1",
                "claim_type": "click", "conversion_type": "download", "attribution_country": "US",
                "partner_ids": {"appsflyer_id": "af_1"},
                "updated_at": ms("2026-08-10T00:00:00Z"),
            },
        })
    );
    // A customer without one: `attribution` is null, the object is still there.
    let (status, body) = call(
        &router,
        &path("customers/user_002/attribution"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"object": "customer_attribution_result", "attribution": Value::Null})
    );

    // 10. customer_lists: the all list, page one and two (the cursor is the internal customer id).
    let (status, body) = call(&router, &path("customer_lists?limit=3"), ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                list_row("user_040", "cus_0040", "2026-01-01T00:40:00Z", "2026-01-02T00:40:00Z", json!("FR")),
                list_row("user_039", "cus_0039", "2026-01-01T00:39:00Z", "2026-01-02T00:39:00Z", Value::Null),
                list_row("user_038", "cus_0038", "2026-01-01T00:38:00Z", "2026-01-02T00:38:00Z", json!("DE")),
            ],
            "next_page": "/v2/projects/proj_cust/customer_lists?limit=3&starting_after=cus_0038",
            "url": "/v2/projects/proj_cust/customer_lists",
            "summary": summary(40, 5, 15, 499.62),
        })
    );
    let (status, page) = call(
        &router,
        &path("customer_lists?limit=3&starting_after=cus_0038"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let ids: Vec<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["user_037", "user_036", "user_035"]);
    assert_eq!(
        page["next_page"],
        json!("/v2/projects/proj_cust/customer_lists?limit=3&starting_after=cus_0035")
    );
    assert_eq!(page["summary"], summary(40, 5, 15, 499.62));

    // 11. The other built-in lists: rows and the exact summary cards.
    // list, customers, trialing, paid, revenue, (id, status, renewal, spent) of the first page.
    struct Case(
        &'static str,
        i64,
        i64,
        i64,
        f64,
        Vec<(&'static str, &'static str, &'static str, f64)>,
    );
    let cases = [
        Case(
            "active",
            20,
            5,
            15,
            349.69,
            vec![
                ("user_020", "trialing", "on", 0.0),
                ("user_019", "trialing", "on", 0.0),
                ("user_018", "trialing", "on", 0.0),
            ],
        ),
        Case(
            "expired",
            5,
            0,
            0,
            49.95,
            vec![
                ("user_025", "expired", "", 9.99),
                ("user_024", "expired", "", 9.99),
                ("user_023", "expired", "", 9.99),
            ],
        ),
        // user_001 is in this list too and has a production subscription: the cards count its
        // production subscription and revenue, like the TypeScript.
        Case(
            "sandbox",
            6,
            0,
            1,
            69.97,
            vec![
                ("user_032", "none", "", 0.0),
                ("user_031", "none", "", 0.0),
                ("user_028", "active", "on", 0.0),
            ],
        ),
        Case(
            "non_subscription",
            3,
            0,
            1,
            169.95,
            vec![
                ("user_030", "none", "", 49.99),
                ("user_029", "none", "", 49.99),
                ("user_001", "active", "on", 69.97),
            ],
        ),
    ];
    for Case(list, customers, trialing, paid, revenue, rows) in cases {
        let (status, body) = call(
            &router,
            &path(&format!("customer_lists?list={list}&limit=3")),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{list}: {body}");
        let items = body["items"].as_array().unwrap();
        assert_eq!(items.len(), 3, "{list}: {body}");
        for (index, (id, status, renewal, spent)) in rows.iter().enumerate() {
            assert_eq!(items[index]["id"], json!(id), "{list} row {index}");
            assert_eq!(
                items[index]["subscription_status"],
                json!(status),
                "{list} row {index}"
            );
            assert_eq!(
                items[index]["auto_renewal_status"],
                if renewal.is_empty() {
                    Value::Null
                } else {
                    json!(renewal)
                },
                "{list} row {index}"
            );
            assert_eq!(
                items[index]["spent_in_usd"],
                json!(spent),
                "{list} row {index}: {body}"
            );
            assert_eq!(
                items[index]["customer_uuid"],
                json!(format!("cus_{:04}", id[5..].parse::<u32>().unwrap())),
                "{list} row {index}"
            );
        }
        assert_eq!(
            body["summary"],
            summary(customers, trialing, paid, revenue),
            "{list}"
        );
    }

    // The sandbox list's rows carry their purchases and environments.
    let (status, body) = call(
        &router,
        &path("customer_lists?list=sandbox&limit=3"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["items"][0]["latest_purchase"],
        json!({
            "product_id": "coins_100", "store": "test_store",
            "purchased_at": ms("2026-08-02T00:00:00Z"), "environment": "sandbox",
        })
    );
    assert_eq!(
        body["items"][2]["latest_purchase"],
        json!({
            "product_id": "test_monthly", "store": "test_store",
            "purchased_at": ms("2026-08-01T00:00:00Z"), "environment": "sandbox",
        })
    );

    // 12. Sorting: `spent_in_usd` desc, ties keep the default (last seen, id) order.
    let (status, body) = call(
        &router,
        &path("customer_lists?sort=spent_in_usd&direction=desc&limit=3"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["user_001", "user_030", "user_029"]);
    assert_eq!(
        body["next_page"],
        json!(
            "/v2/projects/proj_cust/customer_lists?sort=spent_in_usd&direction=desc&limit=3&starting_after=cus_0029"
        )
    );
    let (status, body) = call(
        &router,
        &path("customer_lists?sort=subscription_status&limit=3"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["subscription_status"], json!("active"));

    // Sorting by the display id puts anonymous ids last and compares the shown id.
    let (status, body) = call(
        &router,
        &path("customer_lists?sort=id&direction=asc&limit=2"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["id"], json!("user_001"));
    assert_eq!(body["items"][1]["id"], json!("user_002"));

    // 13. Search: an app user id or email substring, and the exact summary over the matches.
    let (status, body) = call(
        &router,
        &path("customer_lists?search=example.com&limit=3"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["user_030", "user_002", "user_001"]);
    assert_eq!(body["next_page"], Value::Null);
    assert_eq!(body["summary"], summary(3, 0, 2, 139.94));

    // 14. The CSV export: header, cells, CRLF and the file name.
    let (status, bytes) = call_raw(
        &router,
        &path("customer_lists/export?list=non_subscription"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8(bytes).expect("UTF-8 CSV");
    assert_eq!(
        text,
        "app_user_id,email,subscription_status,auto_renewal_status,first_seen_at,last_seen_at,spent_in_usd,latest_product_id,latest_store,latest_purchase_at,country,platform\r\n\
user_030,thirty@example.com,none,,2026-01-01T00:30:00.000Z,2026-01-02T00:30:00.000Z,49.99,lifetime,app_store,2026-02-01T00:00:00.000Z,,\r\n\
user_029,,none,,2026-01-01T00:29:00.000Z,2026-01-02T00:29:00.000Z,49.99,lifetime,app_store,2026-02-01T00:00:00.000Z,,\r\n\
user_001,one@example.com,active,on,2026-01-01T00:01:00.000Z,2026-01-02T00:01:00.000Z,69.97,coins_100,test_store,2026-08-02T00:00:00.000Z,US,iOS\r\n"
    );

    // The response headers the dashboard's download reads.
    let request = Request::builder()
        .uri(path("customer_lists/export?list=non_subscription"))
        .header(http::header::COOKIE, "fr_session=sess_admin");
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[http::header::CONTENT_TYPE],
        "text/csv; charset=utf-8"
    );
    assert_eq!(
        response.headers()[http::header::CONTENT_DISPOSITION],
        "attachment; filename=\"customers-non_subscription-2026-09-01.csv\""
    );

    // 15. Errors: unknown cursor, unknown list (a saved audience), bad sort and direction.
    let (status, body) = call(
        &router,
        &path("customer_lists?starting_after=cus_9999"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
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
    let (status, body) = call(&router, &path("customer_lists?list=aud_1"), ADMIN, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Audience not found.",
            StatusCode::NOT_FOUND
        )
    );
    let (status, body) = call(&router, &path("customer_lists?sort=name"), ADMIN, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "sort must be one of id, subscription_status, auto_renewal_status, first_seen_at, last_seen_at, spent_in_usd.",
                StatusCode::BAD_REQUEST
            ),
            "sort"
        )
    );
    let (status, body) = call(&router, &path("customer_lists?direction=up"), ADMIN, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "direction must be asc or desc.",
                StatusCode::BAD_REQUEST
            ),
            "direction"
        )
    );
    // `rules={}` is `RulesIn`'s "groups: Required", like the TypeScript; the saved audiences and the
    // condition builder are covered by `audiences.rs`.
    let (status, body) = call(&router, &path("customer_lists?rules=%7B%7D"), ADMIN, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "rules: Required",
                StatusCode::BAD_REQUEST
            ),
            "rules"
        )
    );

    // 16. Auth and project scoping.
    let (status, body) = call(&router, &path("customers"), None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body,
        error_body(
            "authentication_error",
            "Missing API key. Send Authorization: Bearer <secret key>.",
            StatusCode::UNAUTHORIZED
        )
    );
    let (status, body) = call(
        &router,
        &path("customers"),
        Some("fr_session=sess_member"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Your role in this project (member) does not allow this. Ask a project admin.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, body) = call(
        &router,
        &path("customers"),
        Some("fr_session=sess_outsider"),
        None,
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
    let (status, body) = call(
        &router,
        &path("customers"),
        Some("fr_session=sess_expired"),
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
    // A secret key with only the customers scope can read customers, not subscriptions.
    let (status, _) = call(
        &router,
        &path("customers"),
        None,
        Some("Bearer sk_customers"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &router,
        &path("customers/user_001/subscriptions"),
        None,
        Some("Bearer sk_customers"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): customer_information:subscriptions:read.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, body) = call(&router, &path("customers"), None, Some("Bearer sk_none")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): customer_information:customers:read.",
            StatusCode::FORBIDDEN
        )
    );
    // Another project's id is a 404 before any lookup, so ids cannot be probed.
    let (status, body) = call(
        &router,
        "/v2/projects/proj_other/customers/user_001",
        ADMIN,
        None,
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
    // Its own admin finds no customer with that app user id.
    let (status, body) = call(
        &router,
        "/v2/projects/proj_other/customers/user_001",
        Some("fr_session=sess_outsider"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Customer not found.",
            StatusCode::NOT_FOUND
        )
    );
    let (status, body) = call(&router, &path("customers/nobody"), ADMIN, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Customer not found.",
            StatusCode::NOT_FOUND
        )
    );
    // Another project's admin sees its own (empty) list, not this one's customers.
    let (status, body) = call(
        &router,
        "/v2/projects/proj_other/customers",
        Some("fr_session=sess_outsider"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"], json!([]));
}
