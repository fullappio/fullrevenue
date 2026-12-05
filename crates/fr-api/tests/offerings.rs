//! SDK offerings and the offline entitlement mapping against a real database.
//!
//! It opens a temp SQLite file with the generated schema, seeds one catalog and calls the axum
//! router with `tower::ServiceExt::oneshot`, exactly like the Worker adapter will.
//!
//! What it proves:
//! - `GET /v1/offerings` and `GET /v1/subscribers/{id}/offerings` answer the full
//!   `offeringsJSON` document: active offerings only, packages in position order with the app's
//!   product (and billing plan), `metadata` present as `null`, `has_paywall_components` plus the
//!   published `paywall_components`, `placements`, and `ui_config` (brand colours, uploaded fonts,
//!   English localizations);
//! - an offering override changes `current_offering_id` and leaves `placements` alone, and an
//!   override naming an archived offering is still served, like the TypeScript;
//! - `GET /v1/product_entitlement_mapping` maps the App Store product, its plan keys and the
//!   Google Play bare/plan pair exactly like `productEntitlementMappingJSON`;
//! - a public key scopes the mapping to its app; a secret key is the whole project, or one app
//!   selected by `X-Platform`;
//! - every route answers the exact RevenueCat 401 body for an unknown key;
//! - every `resp-offerings*` fixture of `crates/fr-core/tests/fixtures/contract` deserializes into the response
//!   types, and the generated English words cover the fixture's keys.

// `json!` with the 45 English words nests deeper than serde_json's default recursion budget.
#![recursion_limit = "512"]

use std::path::Path;

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{HeaderMap, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;
use fr_api::offerings::{
    OfferingsResponse, PaywallComponentsJson, ProductEntitlementMappingResponse, UiConfigJson,
};
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

const PUBLIC_KEY_IOS: &str = "appl_offer_test";
const PUBLIC_KEY_PLAY: &str = "goog_offer_test";
const SECRET_KEY: &str = "sk_offer_secret_test";

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fr-core/tests/fixtures/contract")
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

/// One project (with brand colours), two apps, a secret key, an active and an archived offering,
/// packages, App Store and Play products with a billing plan, entitlements (one archived), a
/// published paywall and an uploaded font.
async fn seed(client: &Client) {
    client
        .execute(
            "insert into projects (id, name, brand) values ($1, $2, $3)",
            &[
                &"proj_offer",
                &"Offerings slice",
                &json!({
                    "color_presets": [
                        { "key": "primary", "name": "Primary", "light": "#FFCC00", "dark": "#001122" },
                        { "key": "plain", "name": "Plain", "light": "#123456" },
                    ],
                    "gradient_presets": [
                        { "key": "sky", "name": "Sky", "type": "linear", "degrees": 45,
                          "points": [{ "color": "#032400", "percent": 0 }, { "color": "#090979FF", "percent": 100 }],
                          "dark_points": null },
                        { "key": "sun", "name": "Sun", "type": "radial",
                          "points": [{ "color": "#FFFFFF", "percent": 0 }, { "color": "#000000", "percent": 100 }] },
                    ],
                }),
            ],
        )
        .await
        .expect("insert project");
    for (id, name, kind, key, created) in [
        (
            "app_ios",
            "Scanner iOS",
            "app_store",
            PUBLIC_KEY_IOS,
            "2026-01-01T00:00:00Z",
        ),
        (
            "app_play",
            "Scanner Play",
            "play_store",
            PUBLIC_KEY_PLAY,
            "2026-01-02T00:00:00Z",
        ),
    ] {
        client
            .execute(
                "insert into apps (id, project_id, name, type, public_key, created_at) \
                 values ($1, $2, $3, $4, $5, $6)",
                &[&id, &"proj_offer", &name, &kind, &key, &ts(created)],
            )
            .await
            .expect("insert app");
    }
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix) values ($1, $2, $3, $4, $5)",
            &[
                &"key_offer",
                &"proj_offer",
                &"Offerings secret",
                &fr_db::models::sha256_hex(SECRET_KEY),
                &"sk_offe",
            ],
        )
        .await
        .expect("insert secret key");

    for (id, lookup, display, current, metadata, state, created) in [
        (
            "off_old",
            "legacy",
            "Legacy",
            false,
            Value::Null,
            "archived",
            "2025-12-01T00:00:00Z",
        ),
        (
            "off_default",
            "default",
            "Standard plans",
            true,
            Value::Null,
            "active",
            "2026-01-01T00:00:00Z",
        ),
        (
            "off_alt",
            "alternate",
            "Alternate",
            false,
            json!({ "theme": "dark", "tier": 2 }),
            "active",
            "2026-01-02T00:00:00Z",
        ),
    ] {
        client
            .execute(
                "insert into offerings \
                 (id, project_id, lookup_key, display_name, is_current, metadata, state, created_at) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8)",
                &[
                    &id,
                    &"proj_offer",
                    &lookup,
                    &display,
                    &current,
                    &metadata,
                    &state,
                    &ts(created),
                ],
            )
            .await
            .expect("insert offering");
    }
    for (id, offering, lookup, position, created) in [
        (
            "pkg_old",
            "off_old",
            "$rc_monthly",
            0,
            "2025-12-01T00:00:00Z",
        ),
        (
            "pkg_annual",
            "off_default",
            "$rc_annual",
            0,
            "2026-01-01T01:00:00Z",
        ),
        (
            "pkg_monthly",
            "off_default",
            "$rc_monthly",
            1,
            "2026-01-01T02:00:00Z",
        ),
        (
            "pkg_coins",
            "off_default",
            "coins_pkg",
            2,
            "2026-01-01T03:00:00Z",
        ),
        (
            "pkg_empty",
            "off_default",
            "empty_pkg",
            3,
            "2026-01-01T04:00:00Z",
        ),
        ("pkg_custom", "off_alt", "custom", 0, "2026-01-01T05:00:00Z"),
    ] {
        client
            .execute(
                "insert into packages (id, offering_id, lookup_key, display_name, position, created_at) \
                 values ($1, $2, $3, $4, $5, $6)",
                &[
                    &id,
                    &offering,
                    &lookup,
                    &format!("Package {lookup}"),
                    &position,
                    &ts(created),
                ],
            )
            .await
            .expect("insert package");
    }

    for (id, app, store, kind, state, created) in [
        (
            "prod_archived",
            "app_ios",
            "com.app.old",
            "non_consumable",
            "archived",
            "2025-12-01T00:00:00Z",
        ),
        (
            "prod_monthly",
            "app_ios",
            "com.app.monthly",
            "subscription",
            "active",
            "2026-01-01T00:00:00Z",
        ),
        (
            "prod_annual",
            "app_ios",
            "com.app.annual",
            "subscription",
            "active",
            "2026-01-02T00:00:00Z",
        ),
        (
            "prod_plan",
            "app_ios",
            "com.app.sub:monthly",
            "subscription",
            "active",
            "2026-01-03T00:00:00Z",
        ),
        (
            "prod_coins",
            "app_ios",
            "coins_100",
            "consumable",
            "active",
            "2026-01-04T00:00:00Z",
        ),
        (
            "prod_lifetime",
            "app_ios",
            "com.app.lifetime",
            "non_consumable",
            "active",
            "2026-01-05T00:00:00Z",
        ),
        (
            "prod_play_sub",
            "app_play",
            "play_sub",
            "subscription",
            "active",
            "2026-01-06T00:00:00Z",
        ),
        (
            "prod_play_year",
            "app_play",
            "play_sub:yearly",
            "subscription",
            "active",
            "2026-01-07T00:00:00Z",
        ),
    ] {
        client
            .execute(
                "insert into products \
                 (id, project_id, app_id, store_identifier, type, state, created_at) \
                 values ($1, $2, $3, $4, $5, $6, $7)",
                &[
                    &id,
                    &"proj_offer",
                    &app,
                    &store,
                    &kind,
                    &state,
                    &ts(created),
                ],
            )
            .await
            .expect("insert product");
    }
    for (package, product) in [
        ("pkg_monthly", "prod_monthly"),
        // The same package also carries the Play subscription: only the requesting app's product
        // may appear in the packages.
        ("pkg_monthly", "prod_play_sub"),
        ("pkg_annual", "prod_annual"),
        ("pkg_coins", "prod_coins"),
        ("pkg_custom", "prod_plan"),
        ("pkg_old", "prod_archived"),
    ] {
        client
            .execute(
                "insert into package_products (package_id, product_id) values ($1, $2)",
                &[&package, &product],
            )
            .await
            .expect("insert package product");
    }

    for (id, lookup, display, state, created) in [
        ("ent_pro", "pro", "Pro", "active", "2026-01-01T00:00:00Z"),
        (
            "ent_ad_free",
            "ad_free",
            "No ads",
            "active",
            "2026-01-02T00:00:00Z",
        ),
        (
            "ent_legacy",
            "legacy_pro",
            "Legacy pro",
            "inactive",
            "2026-01-03T00:00:00Z",
        ),
    ] {
        client
            .execute(
                "insert into entitlements (id, project_id, lookup_key, display_name, state, created_at) \
                 values ($1, $2, $3, $4, $5, $6)",
                &[&id, &"proj_offer", &lookup, &display, &state, &ts(created)],
            )
            .await
            .expect("insert entitlement");
    }
    for (entitlement, product) in [
        ("ent_pro", "prod_monthly"),
        ("ent_pro", "prod_annual"),
        ("ent_pro", "prod_plan"),
        ("ent_pro", "prod_play_sub"),
        ("ent_pro", "prod_archived"),
        ("ent_pro", "prod_coins"),
        ("ent_ad_free", "prod_monthly"),
        ("ent_ad_free", "prod_annual"),
        ("ent_ad_free", "prod_lifetime"),
        ("ent_ad_free", "prod_play_year"),
        ("ent_legacy", "prod_monthly"),
    ] {
        client
            .execute(
                "insert into entitlement_products (entitlement_id, product_id) values ($1, $2)",
                &[&entitlement, &product],
            )
            .await
            .expect("insert entitlement product");
    }

    let published = json!({
        "components_config": {
            "base": {
                "background": { "type": "color", "value": { "light": { "type": "hex", "value": "#220000ff" } } },
                "stack": {
                    "id": "root", "type": "stack", "components": [],
                    "dimension": { "type": "vertical", "alignment": "center", "distribution": "center" },
                    "size": { "width": { "type": "fill" }, "height": { "type": "fill" } },
                    "spacing": 16, "margin": {}, "padding": {},
                },
            },
        },
        "components_localizations": { "en_US": { "title": "Go Pro", "call_to_action": "Start", "features": [] } },
        "default_locale": "en_US",
        "exit_offers": { "dismiss": { "offering_id": "alternate" } },
        "state_declarations": { "show_title": true },
        "automatically_scale_font_size": false,
        "revision": 4,
    });
    client
        .execute(
            "insert into paywalls (id, project_id, offering_id, published, created_at) \
             values ($1, $2, $3, $4, $5)",
            &[
                &"pw_default",
                &"proj_offer",
                &"off_default",
                &published,
                &ts("2026-02-01T00:00:00Z"),
            ],
        )
        .await
        .expect("insert paywall");
    client
        .execute(
            "insert into media_assets \
             (id, project_id, kind, object_name, original_name, content_type, size, meta, data_base64, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            &[
                &"asset_font_1",
                &"proj_offer",
                &"font",
                &"inter-bold.ttf",
                &"Inter-Bold.ttf",
                &"font/ttf",
                &12_i32,
                &json!({ "name": "Inter-Bold", "family_name": "Inter", "hash": "9f2c0d" }),
                &"AAECAwQFBgcICQoL",
                &ts("2026-03-01T00:00:00Z"),
            ],
        )
        .await
        .expect("insert font");

    for (id, user, override_id) in [
        ("cus_alt", "override_alt", Some("off_alt")),
        ("cus_old", "override_old", Some("off_old")),
    ] {
        client
            .execute(
                "insert into customers \
                 (id, project_id, original_app_user_id, first_seen, last_seen, offering_override_id) \
                 values ($1, $2, $3, $4, $5, $6)",
                &[
                    &id,
                    &"proj_offer",
                    &user,
                    &ts("2026-01-01T10:00:00Z"),
                    &ts("2026-01-01T10:00:00Z"),
                    &override_id,
                ],
            )
            .await
            .expect("insert customer");
        client
            .execute(
                "insert into customer_aliases (project_id, app_user_id, customer_id) values ($1, $2, $3)",
                &[&"proj_offer", &user, &id],
            )
            .await
            .expect("insert alias");
    }
}

/// The `ui_config.localizations.en_US` table, copied from
/// `packages/core/src/paywalls/locales.ts` (the TS `variableWords("en_US")`).
fn english_words() -> Value {
    json!({
        "annual": "annual", "annual_short": "yr", "annually": "annually", "daily": "daily",
        "day": "day", "day_short": "day", "free_price": "free", "month": "month",
        "month_short": "mo", "monthly": "monthly",
        "num_day_zero": "%d days", "num_day_one": "%d day", "num_day_two": "%d days",
        "num_day_few": "%d days", "num_day_many": "%d days", "num_day_other": "%d days",
        "num_month_zero": "%d months", "num_month_one": "%d month", "num_month_two": "%d months",
        "num_month_few": "%d months", "num_month_many": "%d months", "num_month_other": "%d months",
        "num_week_zero": "%d weeks", "num_week_one": "%d week", "num_week_two": "%d weeks",
        "num_week_few": "%d weeks", "num_week_many": "%d weeks", "num_week_other": "%d weeks",
        "num_year_zero": "%d years", "num_year_one": "%d year", "num_year_two": "%d years",
        "num_year_few": "%d years", "num_year_many": "%d years", "num_year_other": "%d years",
        "num_days_short": "%dd", "num_weeks_short": "%dwk", "num_months_short": "%dmo",
        "num_years_short": "%dyr", "percent": "%d%%", "week": "week", "week_short": "wk",
        "weekly": "weekly", "year": "year", "year_short": "yr", "yearly": "yearly",
    })
}

fn brand_colors() -> Value {
    json!({
        "primary": {
            "light": { "type": "hex", "value": "#ffcc00ff" },
            "dark": { "type": "hex", "value": "#001122ff" },
        },
        "plain": {
            "light": { "type": "hex", "value": "#123456ff" },
            "dark": { "type": "hex", "value": "#123456ff" },
        },
        "sky": {
            "light": { "type": "linear", "degrees": 45, "points": [
                { "color": "#032400ff", "percent": 0 }, { "color": "#090979ff", "percent": 100 },
            ] },
            "dark": { "type": "linear", "degrees": 45, "points": [
                { "color": "#032400ff", "percent": 0 }, { "color": "#090979ff", "percent": 100 },
            ] },
        },
        "sun": {
            "light": { "type": "radial", "points": [
                { "color": "#ffffffff", "percent": 0 }, { "color": "#000000ff", "percent": 100 },
            ] },
            "dark": { "type": "radial", "points": [
                { "color": "#ffffffff", "percent": 0 }, { "color": "#000000ff", "percent": 100 },
            ] },
        },
    })
}

fn font_info() -> Value {
    json!({
        "type": "name", "value": "Inter-Bold", "family": "Inter",
        "url": "https://api.test/assets/proj_offer/inter-bold.ttf", "hash": "9f2c0d",
    })
}

fn published_components_config() -> Value {
    json!({
        "base": {
            "background": { "type": "color", "value": { "light": { "type": "hex", "value": "#220000ff" } } },
            "stack": {
                "id": "root", "type": "stack", "components": [],
                "dimension": { "type": "vertical", "alignment": "center", "distribution": "center" },
                "size": { "width": { "type": "fill" }, "height": { "type": "fill" } },
                "spacing": 16, "margin": {}, "padding": {},
            },
        },
    })
}

/// The whole `offeringsJSON` document the TypeScript server answers for this catalog and app.
fn expected_offerings() -> Value {
    json!({
        "current_offering_id": "default",
        "offerings": [
            {
                "description": "Standard plans",
                "identifier": "default",
                "metadata": null,
                "has_paywall_components": true,
                "paywall_components": {
                    "id": "pw_default",
                    "template_name": "components",
                    "asset_base_url": "https://api.test/assets/proj_offer",
                    "revision": 4,
                    "zero_decimal_place_countries": {
                        "apple": ["TWN", "KAZ", "MEX", "PHL", "THA"],
                        "google": ["TW", "KZ", "MX", "PH", "TH"],
                    },
                    "components_config": published_components_config(),
                    "components_localizations": {
                        "en_US": { "title": "Go Pro", "call_to_action": "Start", "features": [] },
                    },
                    "default_locale": "en_US",
                    "exit_offers": { "dismiss": { "offering_id": "alternate" } },
                    "automatically_scale_font_size": false,
                    "state_declarations": { "show_title": true },
                },
                "packages": [
                    { "identifier": "$rc_annual", "platform_product_identifier": "com.app.annual" },
                    { "identifier": "$rc_monthly", "platform_product_identifier": "com.app.monthly" },
                    { "identifier": "coins_pkg", "platform_product_identifier": "coins_100" },
                ],
            },
            {
                "description": "Alternate",
                "identifier": "alternate",
                "metadata": { "theme": "dark", "tier": 2 },
                "has_paywall_components": false,
                "packages": [
                    {
                        "identifier": "custom",
                        "platform_product_identifier": "com.app.sub",
                        "platform_product_plan_identifier": "monthly",
                    },
                ],
            },
        ],
        "placements": { "fallback_offering_id": "default", "offering_ids_by_placement": {} },
        "ui_config": {
            "app": {
                "colors": brand_colors(),
                "fonts": {
                    "font_asset_font_1": {
                        "ios": font_info(), "android": font_info(), "web": font_info(),
                    },
                },
            },
            "custom_variables": {},
            "localizations": { "en_US": english_words() },
            "variable_config": {
                "function_compatibility_map": {},
                "variable_compatibility_map": {},
            },
        },
    })
}

/// `productEntitlementMappingJSON` for the App Store app only.
fn expected_ios_mapping() -> Value {
    json!({
        "product_entitlement_mapping": {
            "com.app.annual": {
                "product_identifier": "com.app.annual",
                "entitlements": ["pro", "ad_free"],
            },
            "com.app.annual:monthly": {
                "product_identifier": "com.app.annual",
                "base_plan_id": "monthly",
                "entitlements": ["pro", "ad_free"],
            },
            "com.app.lifetime": {
                "product_identifier": "com.app.lifetime",
                "entitlements": ["ad_free"],
            },
            "com.app.monthly": {
                "product_identifier": "com.app.monthly",
                "entitlements": ["pro", "ad_free"],
            },
            "com.app.monthly:monthly": {
                "product_identifier": "com.app.monthly",
                "base_plan_id": "monthly",
                "entitlements": ["pro", "ad_free"],
            },
            "com.app.old": {
                "product_identifier": "com.app.old",
                "entitlements": ["pro"],
            },
            "com.app.sub:monthly": {
                "product_identifier": "com.app.sub",
                "base_plan_id": "monthly",
                "entitlements": ["pro"],
            },
        },
    })
}

/// The Google Play app's entries, added to the App Store ones for a secret key (whole project).
fn expected_play_mapping() -> Value {
    json!({
        "product_entitlement_mapping": {
            "play_sub": { "product_identifier": "play_sub", "entitlements": ["pro", "ad_free"] },
            "play_sub:yearly": {
                "product_identifier": "play_sub",
                "base_plan_id": "yearly",
                "entitlements": ["ad_free"],
            },
        },
    })
}

fn merged_mapping(base: Value, extra: Value) -> Value {
    let mut mapping = base["product_entitlement_mapping"]
        .as_object()
        .expect("object")
        .clone();
    for (key, value) in extra["product_entitlement_mapping"]
        .as_object()
        .expect("object")
    {
        mapping.insert(key.clone(), value.clone());
    }
    json!({ "product_entitlement_mapping": mapping })
}

async fn call(
    router: &Router,
    path: &str,
    authorization: Option<&str>,
    headers: &[(&str, &str)],
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder().uri(path).header("host", "api.test");
    if let Some(value) = authorization {
        request = request.header("authorization", value);
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let response_headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, response_headers, body)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn offerings_and_entitlement_mapping_answer_from_the_database() {
    let database = TestDatabase::start("").await;
    let url = database.url();

    let client = connect_ready(&url).await;
    seed(&client).await;
    drop(client);

    let now = ts("2026-11-30T12:00:00.500Z");
    let request_time = now.timestamp_millis().to_string();
    let router = fr_api::router_with_state(AppState::with_clock(&url, now));
    let expected = expected_offerings();

    // 1. GET /v1/offerings, public App Store key: the full document.
    let (status, headers, body) = call(
        &router,
        "/v1/offerings",
        Some("Bearer appl_offer_test"),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        headers
            .get("x-revenuecat-request-time")
            .expect("x-revenuecat-request-time")
            .to_str()
            .unwrap(),
        request_time
    );
    assert_eq!(
        headers.get("content-type").unwrap().to_str().unwrap(),
        "application/json"
    );
    assert_eq!(body, expected);

    // 2. GET /v1/subscribers/{id}/offerings: same body; the customer is created on first sight.
    let (status, _, body) = call(
        &router,
        "/v1/subscribers/first_launch/offerings",
        Some("Bearer appl_offer_test"),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, expected);

    // 3. An offering override wins over the current offering, and `placements` keeps the
    //    project's current offering (the TypeScript returns before rewriting it).
    let (status, _, body) = call(
        &router,
        "/v1/subscribers/override_alt/offerings",
        Some("Bearer appl_offer_test"),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["current_offering_id"], json!("alternate"));
    assert_eq!(
        body["placements"],
        json!({ "fallback_offering_id": "default", "offering_ids_by_placement": {} })
    );
    // An archived offering can still be the override, even though the answer does not list it.
    let (status, _, body) = call(
        &router,
        "/v1/subscribers/override_old/offerings",
        Some("Bearer appl_offer_test"),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["current_offering_id"], json!("legacy"));

    // 4. A secret key with X-Platform: iOS picks the App Store app, so the same document.
    let (status, _, body) = call(
        &router,
        "/v1/offerings",
        Some("Bearer sk_offer_secret_test"),
        &[("x-platform", "iOS")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, expected);

    // 5. A secret key with X-Platform: Android picks the Play app; only its product appears.
    let (status, _, body) = call(
        &router,
        "/v1/offerings",
        Some("Bearer sk_offer_secret_test"),
        &[("x-platform", "android")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["offerings"][0]["packages"],
        json!([{ "identifier": "$rc_monthly", "platform_product_identifier": "play_sub" }])
    );
    assert_eq!(body["offerings"][1]["packages"], json!([]));
    // The paywall and the ui_config do not depend on the app.
    assert_eq!(
        body["offerings"][0]["paywall_components"],
        expected["offerings"][0]["paywall_components"]
    );
    assert_eq!(body["ui_config"], expected["ui_config"]);

    // 6. A secret key with no X-Platform: no app, so no package product matches.
    let (status, _, body) = call(
        &router,
        "/v1/offerings",
        Some("Bearer sk_offer_secret_test"),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["offerings"][0]["packages"], json!([]));
    assert_eq!(body["offerings"][1]["packages"], json!([]));

    // 7. GET /v1/product_entitlement_mapping: the public key scopes it to its app.
    let (status, headers, body) = call(
        &router,
        "/v1/product_entitlement_mapping",
        Some("Bearer appl_offer_test"),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        headers
            .get("x-revenuecat-request-time")
            .expect("x-revenuecat-request-time")
            .to_str()
            .unwrap(),
        request_time
    );
    assert_eq!(body, expected_ios_mapping());
    let parsed: ProductEntitlementMappingResponse =
        serde_json::from_value(body.clone()).expect("typed mapping");
    assert_eq!(parsed.product_entitlement_mapping.len(), 7);

    // 8. The Play app's mapping: only the Play products, bare and plan keys.
    let (status, _, body) = call(
        &router,
        "/v1/product_entitlement_mapping",
        Some(&format!("Bearer {PUBLIC_KEY_PLAY}")),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "product_entitlement_mapping": {
                "play_sub": { "product_identifier": "play_sub", "entitlements": ["pro", "ad_free"] },
                "play_sub:yearly": {
                    "product_identifier": "play_sub", "base_plan_id": "yearly",
                    "entitlements": ["ad_free"],
                },
            },
        })
    );

    // 9. A secret key without X-Platform maps the whole project; with X-Platform, one app.
    let (status, _, body) = call(
        &router,
        "/v1/product_entitlement_mapping",
        Some("Bearer sk_offer_secret_test"),
        &[],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        merged_mapping(expected_ios_mapping(), expected_play_mapping())
    );
    let (status, _, body) = call(
        &router,
        "/v1/product_entitlement_mapping",
        Some("Bearer sk_offer_secret_test"),
        &[("x-platform", "ios")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, expected_ios_mapping());
    let (status, _, body) = call(
        &router,
        "/v1/product_entitlement_mapping",
        Some("Bearer sk_offer_secret_test"),
        &[("x-platform", "android")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "product_entitlement_mapping": {
                "play_sub": { "product_identifier": "play_sub", "entitlements": ["pro", "ad_free"] },
                "play_sub:yearly": {
                    "product_identifier": "play_sub", "base_plan_id": "yearly",
                    "entitlements": ["ad_free"],
                },
            },
        })
    );

    // 10. An unknown key is the exact RevenueCat body on all three routes.
    for (path, key) in [
        ("/v1/offerings", "unknown"),
        ("/v1/subscribers/someone/offerings", "unknown"),
        ("/v1/product_entitlement_mapping", "unknown"),
    ] {
        let (status, headers, body) =
            call(&router, path, Some(&format!("Bearer {key}")), &[]).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(
            body,
            json!({ "code": 7225, "message": "Invalid API Key." }),
            "{path}"
        );
        assert_eq!(
            headers
                .get("x-revenuecat-request-time")
                .expect("x-revenuecat-request-time")
                .to_str()
                .unwrap(),
            request_time,
            "{path}"
        );
    }
}

#[test]
fn every_offerings_fixture_deserializes_into_the_response_types() {
    // Own server shape (this repository's contract fixtures).
    let signed: OfferingsResponse =
        serde_json::from_str(&fixture("ios/resp-offerings-real-signed.json")).expect("real signed");
    assert_eq!(signed.current_offering_id.as_deref(), Some("default"));
    assert_eq!(signed.offerings.len(), 1);
    assert_eq!(signed.offerings[0].description, "Default");
    assert_eq!(signed.offerings[0].identifier, "default");
    assert!(signed.offerings[0].metadata.is_null());
    assert_eq!(signed.offerings[0].has_paywall_components, None);
    assert_eq!(signed.offerings[0].paywall_components, None);
    assert_eq!(signed.offerings[0].packages.len(), 2);
    assert_eq!(signed.offerings[0].packages[0].identifier, "$rc_monthly");
    assert_eq!(
        signed.offerings[0].packages[0].platform_product_identifier,
        "ns_599_1m_1w0"
    );

    // A legacy full paywall object, metadata of every JSON type, and a null metadata.
    let paywalls: OfferingsResponse =
        serde_json::from_str(&fixture("ios/resp-offerings-with-paywall.json")).expect("paywall");
    assert_eq!(paywalls.offerings.len(), 8);
    let paywall = &paywalls.offerings[2];
    assert_eq!(paywall.identifier, "paywall");
    let legacy = paywall.paywall.as_ref().expect("legacy paywall");
    assert_eq!(legacy["template_name"], json!("1"));
    assert_eq!(
        legacy["localized_strings"]["en_US"]["title"],
        json!("Paywall")
    );
    assert_eq!(
        legacy["asset_base_url"],
        json!("https://rc-paywalls.s3.amazonaws.com")
    );
    let metadata = &paywalls.offerings[3];
    assert_eq!(metadata.identifier, "metadata");
    assert_eq!(metadata.metadata["double"], json!(5.5));
    assert_eq!(metadata.metadata["boolean"], json!(true));
    assert_eq!(metadata.metadata["array"], json!(["five"]));
    assert_eq!(paywalls.offerings[4].identifier, "nullmetadata");
    assert!(paywalls.offerings[4].metadata.is_null());

    // Paywall components (and a draft next to them).
    let components: OfferingsResponse =
        serde_json::from_str(&fixture("ios/resp-offerings-with-paywall-components.json"))
            .expect("components");
    assert_eq!(components.offerings.len(), 5);
    let served = components.offerings[0]
        .paywall_components
        .as_ref()
        .expect("paywall_components present")
        .as_ref()
        .expect("paywall_components object");
    assert_eq!(served.id, "pw_test_1");
    assert_eq!(served.template_name, "componentsTEST");
    assert_eq!(served.revision, Some(json!(3)));
    assert_eq!(
        served.zero_decimal_place_countries, None,
        "RevenueCat spells it zeroDecimalPlaceCountries; the field is optional"
    );
    assert_eq!(served.components_localizations, json!([]));
    assert!(components.offerings[2].paywall_components.is_none());
    assert!(components.offerings[2].draft_paywall_components.is_some());

    // Our own server's real answer (has_paywall_components, placements, ui_config).
    let reencoded: OfferingsResponse =
        serde_json::from_str(&fixture("ios/resp-offerings-real-server-reencoded.json"))
            .expect("reencoded");
    assert_eq!(reencoded.offerings.len(), 3);
    assert_eq!(reencoded.offerings[0].has_paywall_components, Some(true));
    // A `paywall: null` decodes as absent here (the TypeScript emits the legacy key only for
    // RevenueCat imports); this server never writes it.
    assert_eq!(reencoded.offerings[0].paywall, None);
    assert_eq!(reencoded.offerings[1].has_paywall_components, Some(false));
    assert_eq!(
        reencoded.offerings[2].paywall.as_ref().expect("paywall")["asset_base_url"],
        json!("https://assets.pawwalls.com")
    );
    assert_eq!(
        reencoded
            .placements
            .as_ref()
            .expect("placements")
            .fallback_offering_id
            .as_deref(),
        Some("default")
    );
    let ui_config = reencoded.ui_config.as_ref().expect("ui_config");
    assert!(ui_config.app.colors.is_object());
    let en_us = ui_config.localizations["en_US"].as_object().expect("en_US");
    assert_eq!(en_us.len(), 45);

    // Android fixtures: placements, targeting and a web checkout URL, all unknown to this slice
    // but decodable into the same types.
    let placements: OfferingsResponse =
        serde_json::from_str(&fixture("android/get_offerings_with_placements.json"))
            .expect("placements fixture");
    let placements = placements.placements.expect("placements");
    assert_eq!(placements.fallback_offering_id.as_deref(), Some("standard"));
    assert_eq!(placements.offering_ids_by_placement["onboarding"], None);
    assert_eq!(
        placements.offering_ids_by_placement["gate"].as_deref(),
        Some("big_feature")
    );

    let targeting_doc: OfferingsResponse = serde_json::from_str(&fixture(
        "android/get_offerings_with_targeting_and_web_checkout_url.json",
    ))
    .expect("targeting fixture");
    assert_eq!(
        targeting_doc.offerings[0].packages[0]
            .web_checkout_url
            .as_deref(),
        Some("http://revenuecat.com?package_id=$rc_monthly")
    );
    let targeting = targeting_doc.targeting.expect("targeting");
    assert_eq!(targeting.revision, 1);
    assert_eq!(targeting.rule_id, "abc123");

    let paywall_v1: OfferingsResponse =
        serde_json::from_str(&fixture("android/get_offerings_with_paywall_v1.json"))
            .expect("android paywall fixture");
    let legacy = paywall_v1.offerings[0].paywall.as_ref().expect("paywall");
    assert_eq!(legacy["revision"], json!(7));
    assert_eq!(
        legacy["zero_decimal_place_countries"]["google"],
        json!(["PH", "KZ", "TW", "MX", "TH"])
    );

    // Standalone shapes: ui_config and paywall components.
    let ui_config: UiConfigJson =
        serde_json::from_str(&fixture("android/offerings_ui_config.json")).expect("ui_config");
    assert_eq!(
        ui_config.app.fonts["primary"]["ios"]["value"],
        json!("SF Pro")
    );
    assert_eq!(
        ui_config.app.fonts["primary"]["android"]["hash"],
        json!("123abc")
    );
    assert_eq!(
        ui_config.app.colors["secondary"]["light"]["degrees"],
        json!(45)
    );
    assert_eq!(
        ui_config.localizations["es_ES"]["monthly"],
        json!("mensual")
    );
    assert_eq!(
        ui_config.variable_config["variable_compatibility_map"]["new var"],
        json!("guaranteed var")
    );

    let components: PaywallComponentsJson =
        serde_json::from_str(&fixture("android/offering_paywall_components.json"))
            .expect("components");
    assert_eq!(components.id, "paywall_id");
    assert_eq!(components.template_name, "components");
    assert_eq!(components.revision, None);
    assert_eq!(components.default_locale, "en_US");
    assert_eq!(
        components.components_localizations["en_US"]["ZvS4Ck5hGM"],
        json!("Hello")
    );
    assert_eq!(
        components.components_config["base"]["background"]["value"]["light"]["value"],
        json!("primary")
    );

    // Product → entitlement mapping fixtures.
    let ios_mapping: ProductEntitlementMappingResponse =
        serde_json::from_str(&fixture("ios/resp-product-entitlement-mapping.json"))
            .expect("ios mapping");
    assert_eq!(ios_mapping.product_entitlement_mapping.len(), 3);
    assert_eq!(
        ios_mapping.product_entitlement_mapping["com.revenuecat.foo_2"].entitlements,
        ["pro_1", "pro_2"]
    );
    assert_eq!(
        ios_mapping.product_entitlement_mapping["com.revenuecat.foo_1"].base_plan_id,
        None
    );
    let android_mapping: ProductEntitlementMappingResponse =
        serde_json::from_str(&fixture("android/product_entitlement_mapping.json"))
            .expect("android mapping");
    assert_eq!(android_mapping.product_entitlement_mapping.len(), 4);
    assert_eq!(
        android_mapping.product_entitlement_mapping["com.revenuecat.foo_1:p1y"]
            .base_plan_id
            .as_deref(),
        Some("p1y")
    );
    // The bare Google key keeps the plan of the row that created it.
    assert_eq!(
        android_mapping.product_entitlement_mapping["com.revenuecat.foo_1"]
            .base_plan_id
            .as_deref(),
        Some("p1m")
    );
}

#[test]
fn the_generated_english_words_cover_the_revenuecat_fixture_keys() {
    // The fixture is RevenueCat's own answer; this server's TypeScript (packages/core) differs on
    // the zero plural form ("%d day" there versus "%d days" here), so values are compared except
    // that one key shape, and the key sets must match exactly.
    let fixture_value: Value =
        serde_json::from_str(&fixture("ios/resp-offerings-real-server-reencoded.json"))
            .expect("reencoded");
    let fixture_words = fixture_value["ui_config"]["localizations"]["en_US"]
        .as_object()
        .expect("fixture en_US");
    let ours = english_words();
    let ours = ours.as_object().expect("our en_US");
    let mut fixture_keys: Vec<&String> = fixture_words.keys().collect();
    let mut our_keys: Vec<&String> = ours.keys().collect();
    fixture_keys.sort();
    our_keys.sort();
    assert_eq!(fixture_keys, our_keys);
    for (key, value) in fixture_words {
        if key.ends_with("_zero") {
            continue;
        }
        assert_eq!(value, &ours[key], "{key}");
    }
}
