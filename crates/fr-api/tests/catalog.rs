#![recursion_limit = "512"]

//! The read-only API v2 catalog routes against a real database:
//! `GET /v2/projects/{project_id}/{apps,products,entitlements,offerings}` and their detail routes.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`] (two projects, every
//! app/product/offering shape, cached store listings, a Stripe web product, a paywall and the auth
//! principals) and calls the axum router with `tower::ServiceExt::oneshot`, exactly like the Worker
//! adapter will.
//!
//! What it proves, against full-document golden JSON:
//! - `apps`: `appShape` for the App Store, Test Store and Play Store branches, `custom_url_scheme`,
//!   the `*_configured` booleans from `secret_hints`, pagination;
//! - `products`: all types (`subscription`, `non_consumable`, `consumable`,
//!   `non_renewing_subscription`), `subscription`/`one_time` spreads, `display_name: null`,
//!   `indicative_price` (Test Store price, cached store base price, Stripe web price, null),
//!   `store_details` (listing and null), `app` expansion, `app_id` filter, pagination;
//! - `entitlements`: `project_id` in the shape, `expand=items.product` on the list and
//!   `expand=product` on the detail, embedded list url and empty products;
//! - `offerings`: `paywall_id`, `metadata`, packages in `position` order with
//!   `eligibility_criteria`, archived offerings, `expand=items.package` without products and
//!   `expand=package.product` on the detail;
//! - the list envelope (`url`, `next_page` keeping the other parameters and appending
//!   `starting_after`), `limit` clamping (`Number()` rules), an unknown cursor (400);
//! - auth: `fr_session` → session row → membership, viewer/developer/admin roles, a role outside
//!   them (403), a non-member or another project (404), an expired session (401), secret keys with
//!   and without the scope, another project's key (404), a public app key (403), an unknown key
//!   (401), and ids of another project answering 404 on every detail.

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

/// The catalog fixture; also applied by hand to compare against the TypeScript server.
const SEED: &str = include_str!("sqlite/catalog_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- HTTP helpers ---------------------------------------------------------------------------

async fn call(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
) -> (StatusCode, Value) {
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

const ADMIN: Option<&str> = Some("fr_session=sess_admin");

fn path(project: &str, route: &str) -> String {
    format!("/v2/projects/{project}/{route}")
}

/// `201/200` bodies that a route answers with an error: the v2 error document.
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

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalog_reads_match_the_typescript() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();

    let client = connect_ready(&url).await;
    drop(client);

    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // 1. Apps: the three shapes, in creation order, with the list envelope.
    let (status, body) = call(&router, &path("proj_cat", "apps"), ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "app", "id": "app_ios", "name": "Scanner iOS", "created_at": 1_767_225_600_000i64,
                    "type": "app_store", "project_id": "proj_cat", "custom_url_scheme": "rc-0123456789",
                    "app_store": {
                        "bundle_id": "com.example.scanner",
                        "app_store_connect_api_key_configured": true,
                        "subscription_key_configured": true,
                        "app_store_connect_vendor_number": "VENDOR1"
                    }
                },
                {
                    "object": "app", "id": "app_test", "name": "Test Store", "created_at": 1_767_225_601_000i64,
                    "type": "test_store", "project_id": "proj_cat", "custom_url_scheme": "rc-abc123def4"
                },
                {
                    "object": "app", "id": "app_play", "name": "Scanner Android", "created_at": 1_767_225_602_000i64,
                    "type": "play_store", "project_id": "proj_cat", "custom_url_scheme": "rc-9876543210",
                    "play_store": {
                        "package_name": "com.example.scanner.android",
                        "play_service_account_credentials_configured": true
                    }
                }
            ],
            "next_page": null,
            "url": "/v2/projects/proj_cat/apps"
        })
    );

    // Pagination keeps the other parameters and appends `starting_after` last.
    let (status, page) = call(&router, &path("proj_cat", "apps?limit=1"), ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], json!("app_ios"));
    assert_eq!(
        page["next_page"],
        json!("/v2/projects/proj_cat/apps?limit=1&starting_after=app_ios")
    );
    let (status, page) = call(
        &router,
        &path("proj_cat", "apps?limit=1&starting_after=app_ios"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"][0]["id"], json!("app_test"));
    assert_eq!(
        page["next_page"],
        json!("/v2/projects/proj_cat/apps?limit=1&starting_after=app_test")
    );
    let (status, page) = call(
        &router,
        &path("proj_cat", "apps?limit=1&starting_after=app_play"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"], json!([]));
    assert_eq!(page["next_page"], json!(null));

    // 2. Products without an expand: every type and the `subscription`/`one_time` spreads.
    let (status, body) = call(&router, &path("proj_cat", "products"), ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "product", "id": "prod_monthly", "store_identifier": "pro_monthly",
                    "type": "subscription", "state": "active",
                    "subscription": {"duration": "P1M", "grace_period_duration": null, "trial_duration": null},
                    "created_at": 1_767_312_000_000i64, "app_id": "app_ios", "display_name": "Pro Monthly"
                },
                {
                    "object": "product", "id": "prod_annual", "store_identifier": "pro_annual",
                    "type": "subscription", "state": "active",
                    "subscription": {"duration": "P1Y", "grace_period_duration": null, "trial_duration": null},
                    "created_at": 1_767_312_001_000i64, "app_id": "app_ios", "display_name": null
                },
                {
                    "object": "product", "id": "prod_lifetime", "store_identifier": "lifetime",
                    "type": "non_consumable", "state": "active", "one_time": {"is_consumable": false},
                    "created_at": 1_767_312_002_000i64, "app_id": "app_ios", "display_name": "Lifetime"
                },
                {
                    "object": "product", "id": "prod_coins", "store_identifier": "coins_100",
                    "type": "consumable", "state": "active", "one_time": {"is_consumable": true},
                    "created_at": 1_767_312_003_000i64, "app_id": "app_ios", "display_name": "100 coins"
                },
                {
                    "object": "product", "id": "prod_legacy", "store_identifier": "pro_legacy",
                    "type": "non_renewing_subscription", "state": "inactive",
                    "one_time": {"is_consumable": null},
                    "created_at": 1_767_312_004_000i64, "app_id": "app_ios", "display_name": "Legacy"
                },
                {
                    "object": "product", "id": "prod_web", "store_identifier": "web_monthly",
                    "type": "subscription", "state": "active",
                    "subscription": {"duration": "P1M", "grace_period_duration": null, "trial_duration": null},
                    "created_at": 1_767_312_005_000i64, "app_id": "app_ios", "display_name": "Web Monthly"
                },
                {
                    "object": "product", "id": "prod_test", "store_identifier": "test_monthly",
                    "type": "subscription", "state": "active",
                    "subscription": {"duration": "P6M", "grace_period_duration": null, "trial_duration": null},
                    "created_at": 1_767_312_006_000i64, "app_id": "app_test", "display_name": "Test Monthly"
                },
                {
                    "object": "product", "id": "prod_play", "store_identifier": "play_monthly:monthly-base",
                    "type": "subscription", "state": "active",
                    "subscription": {"duration": "P1M", "grace_period_duration": null, "trial_duration": null},
                    "created_at": 1_767_312_007_000i64, "app_id": "app_play", "display_name": "Play Monthly"
                }
            ],
            "next_page": null,
            "url": "/v2/projects/proj_cat/products"
        })
    );

    // 3. The dashboard's product list: price, store details and app expansion, one page, and a
    //    `next_page` that keeps the repeated `expand` parameters.
    let dashboard = path(
        "proj_cat",
        "products?limit=2&expand=items.indicative_price&expand=items.store_details&expand=items.app",
    );
    let (status, body) = call(&router, &dashboard, ADMIN, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let app_ios = json!({
        "object": "app", "id": "app_ios", "name": "Scanner iOS", "created_at": 1_767_225_600_000i64,
        "type": "app_store", "project_id": "proj_cat", "custom_url_scheme": "rc-0123456789",
        "app_store": {
            "bundle_id": "com.example.scanner",
            "app_store_connect_api_key_configured": true,
            "subscription_key_configured": true,
            "app_store_connect_vendor_number": "VENDOR1"
        }
    });
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "product", "id": "prod_monthly", "store_identifier": "pro_monthly",
                    "type": "subscription", "state": "active",
                    "subscription": {"duration": "P1M", "grace_period_duration": null, "trial_duration": null},
                    "created_at": 1_767_312_000_000i64, "app_id": "app_ios", "display_name": "Pro Monthly",
                    "indicative_price": {
                        "object": "indicative_price", "currency": "USD", "country": "US",
                        "amount_micros": 9_990_000i64
                    },
                    "store_details": {
                        "object": "store_details", "status": "approved", "store_state": "APPROVED",
                        "price": {"amount_micros": 9_990_000i64, "currency": "USD", "territory": "USA"},
                        "territories": 2, "duration": "P1M", "display_name": "Pro Monthly",
                        "editable": true, "refreshed_at": 1_767_398_400_000i64, "refresh_status": "ok"
                    },
                    "app": app_ios
                },
                {
                    "object": "product", "id": "prod_annual", "store_identifier": "pro_annual",
                    "type": "subscription", "state": "active",
                    "subscription": {"duration": "P1Y", "grace_period_duration": null, "trial_duration": null},
                    "created_at": 1_767_312_001_000i64, "app_id": "app_ios", "display_name": null,
                    "indicative_price": null,
                    "store_details": null,
                    "app": app_ios
                }
            ],
            "next_page": format!(
                "/v2/projects/proj_cat/products?limit=2&expand=items.indicative_price&expand=items.store_details&expand=items.app&starting_after=prod_annual"
            ),
            "url": "/v2/projects/proj_cat/products"
        })
    );

    // The second page continues after the cursor.
    let (status, page) = call(
        &router,
        &path(
            "proj_cat",
            "products?limit=2&expand=items.indicative_price&starting_after=prod_annual",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"][0]["id"], json!("prod_lifetime"));
    assert_eq!(
        page["next_page"],
        json!(
            "/v2/projects/proj_cat/products?limit=2&expand=items.indicative_price&starting_after=prod_coins"
        )
    );

    // 4. A product priced by the Test Store (the currency is served as stored, lowercase included).
    let (status, body) = call(
        &router,
        &path(
            "proj_cat",
            "products/prod_test?expand=indicative_price&expand=store_details&expand=app",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["indicative_price"],
        json!({
            "object": "indicative_price", "currency": "eur", "country": null, "amount_micros": 4_990_000i64
        })
    );
    assert_eq!(body["store_details"], json!(null));
    assert_eq!(
        body["app"],
        json!({
            "object": "app", "id": "app_test", "name": "Test Store",
            "created_at": 1_767_225_601_000i64, "type": "test_store", "project_id": "proj_cat",
            "custom_url_scheme": "rc-abc123def4"
        })
    );
    assert_eq!(body["app_id"], json!("app_test"));

    // 5. A product priced by its Stripe web product (no country).
    let (status, body) = call(
        &router,
        &path(
            "proj_cat",
            "products/prod_web?expand=indicative_price&expand=store_details",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["indicative_price"],
        json!({
            "object": "indicative_price", "currency": "USD", "country": null, "amount_micros": 12_990_000i64
        })
    );
    assert_eq!(body["store_details"], json!(null));

    // 6. A product priced by Google Play's cached base price: the region is the country.
    let (status, body) = call(
        &router,
        &path(
            "proj_cat",
            "products/prod_play?expand=indicative_price&expand=store_details",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["indicative_price"],
        json!({
            "object": "indicative_price", "currency": "EUR", "country": "FR", "amount_micros": 8_990_000i64
        })
    );
    assert_eq!(
        body["store_details"],
        json!({
            "object": "store_details", "status": "active", "store_state": "ACTIVE",
            "price": {"amount_micros": 8_990_000i64, "currency": "EUR", "territory": "FR"},
            "territories": 1, "duration": "P1M", "display_name": "Play Monthly",
            "editable": true, "refreshed_at": 1_767_398_401_000i64, "refresh_status": "failing"
        })
    );

    // 7. `app_id` filters the list; `limit` clamps like `Number()`.
    let (status, body) = call(
        &router,
        &path("proj_cat", "products?app_id=app_test"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["id"], json!("prod_test"));
    for (query, expected) in [
        ("limit=0", 1),
        ("limit=-3", 1),
        ("limit=2.9", 2),
        ("limit=abc", 8),
        ("limit=Infinity", 8),
        ("limit=1000", 8),
        ("limit=", 1),
    ] {
        let (status, body) = call(
            &router,
            &path("proj_cat", &format!("products?{query}")),
            ADMIN,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        assert_eq!(body["items"].as_array().unwrap().len(), expected, "{query}");
    }

    // 8. Entitlements with their products, embedded in creation order.
    let (status, body) = call(
        &router,
        &path("proj_cat", "entitlements?expand=items.product"),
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
                    "object": "entitlement", "id": "entl_pro", "project_id": "proj_cat",
                    "lookup_key": "pro", "display_name": "Pro access",
                    "created_at": 1_767_398_400_000i64, "state": "active",
                    "products": {
                        "object": "list",
                        "items": [
                            {
                                "object": "product", "id": "prod_monthly", "store_identifier": "pro_monthly",
                                "type": "subscription", "state": "active",
                                "subscription": {"duration": "P1M", "grace_period_duration": null, "trial_duration": null},
                                "created_at": 1_767_312_000_000i64, "app_id": "app_ios", "display_name": "Pro Monthly"
                            },
                            {
                                "object": "product", "id": "prod_annual", "store_identifier": "pro_annual",
                                "type": "subscription", "state": "active",
                                "subscription": {"duration": "P1Y", "grace_period_duration": null, "trial_duration": null},
                                "created_at": 1_767_312_001_000i64, "app_id": "app_ios", "display_name": null
                            },
                            {
                                "object": "product", "id": "prod_lifetime", "store_identifier": "lifetime",
                                "type": "non_consumable", "state": "active", "one_time": {"is_consumable": false},
                                "created_at": 1_767_312_002_000i64, "app_id": "app_ios", "display_name": "Lifetime"
                            }
                        ],
                        "next_page": null,
                        "url": "/v2/projects/proj_cat/entitlements/entl_pro/products"
                    }
                },
                {
                    "object": "entitlement", "id": "entl_ads", "project_id": "proj_cat",
                    "lookup_key": "ad_free", "display_name": "No ads",
                    "created_at": 1_767_398_401_000i64, "state": "inactive",
                    "products": {
                        "object": "list",
                        "items": [
                            {
                                "object": "product", "id": "prod_coins", "store_identifier": "coins_100",
                                "type": "consumable", "state": "active", "one_time": {"is_consumable": true},
                                "created_at": 1_767_312_003_000i64, "app_id": "app_ios", "display_name": "100 coins"
                            }
                        ],
                        "next_page": null,
                        "url": "/v2/projects/proj_cat/entitlements/entl_ads/products"
                    }
                },
                {
                    "object": "entitlement", "id": "entl_empty", "project_id": "proj_cat",
                    "lookup_key": "empty", "display_name": "Nothing yet",
                    "created_at": 1_767_398_402_000i64, "state": "active",
                    "products": {
                        "object": "list", "items": [], "next_page": null,
                        "url": "/v2/projects/proj_cat/entitlements/entl_empty/products"
                    }
                }
            ],
            "next_page": null,
            "url": "/v2/projects/proj_cat/entitlements"
        })
    );

    // Without the expand the key is absent, not null.
    let (status, body) = call(
        &router,
        &path("proj_cat", "entitlements/entl_pro"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "entitlement", "id": "entl_pro", "project_id": "proj_cat",
            "lookup_key": "pro", "display_name": "Pro access",
            "created_at": 1_767_398_400_000i64, "state": "active"
        })
    );
    // The detail's expand is `product`, not `items.product`.
    let (status, body) = call(
        &router,
        &path("proj_cat", "entitlements/entl_ads?expand=product"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["products"]["items"][0]["id"],
        json!("prod_coins"),
        "{body}"
    );

    // 9. Offerings with packages and products: paywall id, metadata, position order, eligibility.
    let app_ios_product = |id: &str,
                           store_identifier: &str,
                           kind: &str,
                           created: i64,
                           display: Value,
                           extra: Value| {
        let mut product = json!({
            "object": "product", "id": id, "store_identifier": store_identifier,
            "type": kind, "state": "active",
            "created_at": created, "app_id": "app_ios", "display_name": display
        });
        if let Some(map) = product.as_object_mut() {
            for (key, value) in extra.as_object().unwrap() {
                map.insert(key.clone(), value.clone());
            }
        }
        product
    };
    let monthly = app_ios_product(
        "prod_monthly",
        "pro_monthly",
        "subscription",
        1_767_312_000_000,
        json!("Pro Monthly"),
        json!({"subscription": {"duration": "P1M", "grace_period_duration": null, "trial_duration": null}}),
    );
    let annual = app_ios_product(
        "prod_annual",
        "pro_annual",
        "subscription",
        1_767_312_001_000,
        json!(null),
        json!({"subscription": {"duration": "P1Y", "grace_period_duration": null, "trial_duration": null}}),
    );
    let lifetime = app_ios_product(
        "prod_lifetime",
        "lifetime",
        "non_consumable",
        1_767_312_002_000,
        json!("Lifetime"),
        json!({"one_time": {"is_consumable": false}}),
    );
    let (status, body) = call(
        &router,
        &path("proj_cat", "offerings?expand=items.package.product"),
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
                    "object": "offering", "id": "ofrng_legacy", "lookup_key": "legacy",
                    "display_name": "Legacy plans", "is_current": false,
                    "created_at": 1_767_484_800_000i64, "project_id": "proj_cat", "state": "inactive",
                    "paywall_id": null, "metadata": null,
                    "packages": {
                        "object": "list", "items": [], "next_page": null,
                        "url": "/v2/projects/proj_cat/offerings/ofrng_legacy/packages"
                    }
                },
                {
                    "object": "offering", "id": "ofrng_default", "lookup_key": "default",
                    "display_name": "Standard plans", "is_current": true,
                    "created_at": 1_767_484_801_000i64, "project_id": "proj_cat", "state": "active",
                    "paywall_id": "pw_default", "metadata": null,
                    "packages": {
                        "object": "list",
                        "items": [
                            {
                                "object": "package", "id": "pkge_monthly", "lookup_key": "$rc_monthly",
                                "display_name": "Monthly", "position": 0,
                                "created_at": 1_767_484_801_000i64,
                                "products": {
                                    "object": "list",
                                    "items": [{"product": monthly, "eligibility_criteria": "all"}],
                                    "next_page": null,
                                    "url": "/v2/projects/proj_cat/packages/pkge_monthly/products"
                                }
                            },
                            {
                                "object": "package", "id": "pkge_annual", "lookup_key": "$rc_annual",
                                "display_name": "Annual", "position": 1,
                                "created_at": 1_767_484_802_000i64,
                                "products": {
                                    "object": "list",
                                    "items": [
                                        {"product": annual, "eligibility_criteria": "all"},
                                        {"product": lifetime, "eligibility_criteria": "google_sdk_lt_6"},
                                        {
                                            "product": {
                                                "object": "product", "id": "prod_play",
                                                "store_identifier": "play_monthly:monthly-base",
                                                "type": "subscription", "state": "active",
                                                "subscription": {"duration": "P1M", "grace_period_duration": null, "trial_duration": null},
                                                "created_at": 1_767_312_007_000i64, "app_id": "app_play",
                                                "display_name": "Play Monthly"
                                            },
                                            "eligibility_criteria": "google_sdk_ge_6"
                                        }
                                    ],
                                    "next_page": null,
                                    "url": "/v2/projects/proj_cat/packages/pkge_annual/products"
                                }
                            }
                        ],
                        "next_page": null,
                        "url": "/v2/projects/proj_cat/offerings/ofrng_default/packages"
                    }
                },
                {
                    "object": "offering", "id": "ofrng_winback", "lookup_key": "winback",
                    "display_name": "Win-back", "is_current": false,
                    "created_at": 1_767_484_802_000i64, "project_id": "proj_cat", "state": "active",
                    "paywall_id": null,
                    "metadata": {"tag": "winback", "discount_percent": 50},
                    "packages": {
                        "object": "list",
                        "items": [
                            {
                                "object": "package", "id": "pkge_winback", "lookup_key": "$rc_lifetime",
                                "display_name": "Lifetime", "position": 0,
                                "created_at": 1_767_484_803_000i64,
                                "products": {
                                    "object": "list",
                                    "items": [{"product": lifetime, "eligibility_criteria": "all"}],
                                    "next_page": null,
                                    "url": "/v2/projects/proj_cat/packages/pkge_winback/products"
                                }
                            }
                        ],
                        "next_page": null,
                        "url": "/v2/projects/proj_cat/offerings/ofrng_winback/packages"
                    }
                }
            ],
            "next_page": null,
            "url": "/v2/projects/proj_cat/offerings"
        })
    );

    // `items.package` expands packages but not their products.
    let (status, body) = call(
        &router,
        &path("proj_cat", "offerings?expand=items.package"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let default = &body["items"][1];
    assert_eq!(default["id"], json!("ofrng_default"));
    assert_eq!(default["packages"]["items"][0]["id"], json!("pkge_monthly"));
    assert!(
        default["packages"]["items"][0].get("products").is_none(),
        "{body}"
    );

    // An offering detail without the expand has no `packages` key; `package` alone has packages.
    let (status, body) = call(
        &router,
        &path("proj_cat", "offerings/ofrng_winback"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "offering", "id": "ofrng_winback", "lookup_key": "winback",
            "display_name": "Win-back", "is_current": false,
            "created_at": 1_767_484_802_000i64, "project_id": "proj_cat", "state": "active",
            "paywall_id": null,
            "metadata": {"tag": "winback", "discount_percent": 50}
        })
    );
    let (status, body) = call(
        &router,
        &path("proj_cat", "offerings/ofrng_default?expand=package"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["packages"]["items"].as_array().unwrap().len(), 2);
    assert!(
        body["packages"]["items"][0].get("products").is_none(),
        "{body}"
    );
    // `package.product` alone still expands the packages, like the TypeScript condition.
    let (status, body) = call(
        &router,
        &path("proj_cat", "offerings/ofrng_default?expand=package.product"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["packages"]["items"][1]["products"]["items"][0]["product"]["id"],
        json!("prod_annual")
    );

    // Offering pagination: creation order, cursor and next page.
    let (status, page) = call(
        &router,
        &path("proj_cat", "offerings?limit=2&expand=items.package.product"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    assert_eq!(page["items"][1]["id"], json!("ofrng_default"));
    assert_eq!(
        page["next_page"],
        json!(
            "/v2/projects/proj_cat/offerings?limit=2&expand=items.package.product&starting_after=ofrng_default"
        )
    );
    let (status, page) = call(
        &router,
        &path(
            "proj_cat",
            "offerings?limit=2&expand=items.package.product&starting_after=ofrng_default",
        ),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["id"], json!("ofrng_winback"));
    assert_eq!(page["next_page"], json!(null));

    // 10. An unknown cursor is a 400, not a silent restart.
    let (status, body) = call(
        &router,
        &path("proj_cat", "products?starting_after=nope"),
        ADMIN,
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
    // A cursor from a sibling list is not a member of this one.
    let (status, _) = call(
        &router,
        &path("proj_cat", "entitlements?starting_after=prod_monthly"),
        ADMIN,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 11. Details of another project are 404s, whichever id is asked for.
    for (route, what) in [
        ("products/prod_other", "Product"),
        ("entitlements/entl_other", "Entitlement"),
        ("offerings/ofrng_other", "Offering"),
        ("apps/app_other", "App"),
    ] {
        let (status, body) = call(&router, &path("proj_cat", route), ADMIN, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{route}: {body}");
        assert_eq!(
            body,
            error_body(
                "resource_missing",
                &format!("{what} not found."),
                StatusCode::NOT_FOUND
            ),
            "{route}"
        );
    }
    // A project the admin is not a member of is a 404 too.
    let (status, body) = call(&router, &path("proj_other", "products"), ADMIN, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Project not found."));

    // 12. Session auth: viewer and developer read; a role outside the three is refused; an expired
    //     or unknown session is the missing-key 401.
    for cookie in [
        "fr_session=sess_admin",
        "fr_session=sess_viewer",
        "fr_session=sess_dev",
    ] {
        let (status, _) = call(&router, &path("proj_cat", "products"), Some(cookie), None).await;
        assert_eq!(status, StatusCode::OK, "{cookie}");
    }
    let (status, body) = call(
        &router,
        &path("proj_cat", "products"),
        Some("fr_session=sess_member"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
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
        &path("proj_cat", "products"),
        Some("fr_session=sess_outsider"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Project not found."));
    for cookie in ["", "fr_session=sess_expired", "fr_session=unknown"] {
        let (status, body) = call(
            &router,
            &path("proj_cat", "products"),
            (!cookie.is_empty()).then_some(cookie),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{cookie}");
        assert_eq!(
            body["message"],
            json!("Missing API key. Send Authorization: Bearer <secret key>.")
        );
    }

    // 13. Secret keys: each route needs its own scope; another project's key and public key answer
    //     the TypeScript's 404 / 403.
    let (status, _) = call(
        &router,
        &path("proj_cat", "products"),
        None,
        Some("Bearer sk_products_test"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for (route, scope) in [
        ("apps", "project_configuration:apps:read"),
        ("entitlements", "project_configuration:entitlements:read"),
        ("offerings", "project_configuration:offerings:read"),
    ] {
        let (status, body) = call(
            &router,
            &path("proj_cat", route),
            None,
            Some("Bearer sk_products_test"),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{route}: {body}");
        assert_eq!(
            body["message"],
            json!(format!(
                "This API key is missing the permission(s): {scope}."
            ))
        );
    }
    for route in ["apps", "products", "entitlements", "offerings"] {
        let (status, _) = call(
            &router,
            &path("proj_cat", route),
            None,
            Some("Bearer sk_all_test"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{route}");
    }
    let (status, body) = call(
        &router,
        &path("proj_cat", "products"),
        None,
        Some("Bearer sk_none_test"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // An Authorization header wins over the session cookie, like the middleware order.
    let (status, _) = call(
        &router,
        &path("proj_cat", "products"),
        ADMIN,
        Some("Bearer sk_none_test"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = call(
        &router,
        &path("proj_cat", "products"),
        None,
        Some("Bearer sk_other_test"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], json!("Project not found."));
    let (status, body) = call(
        &router,
        &path("proj_cat", "products"),
        None,
        Some("Bearer appl_0123456789abcdee"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        json!(
            "API v2 requires a secret API key (sk_...). Public app keys only work with the SDK \
             endpoints."
        )
    );
    let (status, body) = call(
        &router,
        &path("proj_cat", "products"),
        None,
        Some("Bearer sk_unknown"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["message"], json!("Invalid API key."));
}
