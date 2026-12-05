//! The store product listings, the import and the price refresh, against a real database:
//! `GET …/apps/{id}/store_products`, `POST …/apps/{id}/store_products/actions/import` and
//! `POST …/apps/{id}/store_prices/actions/refresh`.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`]
//! (`store_products_seed.sql`) and calls the axum router with `tower::ServiceExt::oneshot`.
//!
//! The store clients are fake transports that answer recorded App Store Connect, Play, Stripe and
//! Galaxy fixtures: two Play pages (`nextPageToken`), App Store price schedules with localizations,
//! Stripe products and prices, Samsung items.
//!
//! What it proves:
//! - the listing JSON of every store (App Store, Play, Stripe, Galaxy): identifiers, types, states,
//!   groups, prices, notes, `in_catalog` and the matched `product_id`;
//! - the unsupported and credential refusals of Amazon, Roku, Test Store, Paddle, RevenueCat
//!   Billing, an App Store app without its key and one without a bundle ID (Paddle's own listing
//!   has its suite in `paddle.rs`);
//! - the import: 201 with the created product (and its web product for a Stripe price), 200 when
//!   everything existed, `not_in_store`/`not_importable`, the entitlement attachment, and the 400s;
//! - the refresh: the `store_listings` rows and the `store_listing_syncs` row written for App Store
//!   and Play, and the failing sync row a refusal records;
//! - auth: 401 without a session, 403 for a key without the scope, 404 for another project.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::{
    AppState, AppleFuture, AppleGateway, GalaxyFuture, GalaxyGateway, PlayFuture, PlayGateway,
    PlayTokenFuture, PlayTokenSource, StripeFuture, StripeGateway,
};
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const SEED: &str = include_str!("sqlite/store_products_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn ms(value: &str) -> Value {
    json!(ts(value).timestamp_millis())
}

const HOST: &str = "api.example.test";
/// The cached listing row with its price count. SQLite spells `jsonb_array_length` as
/// `json_array_length`; both count a JSON array.
const LISTING_ROWS_SQL: &str = "select store_identifier, type, duration, store_ref, base_territory, \
     base_currency, base_price_micros, json_array_length(prices) as price_count, editable, \
     refreshed_at from store_listings where app_id = 'app_ios' order by store_identifier";
const ADMIN: Option<&str> = Some("fr_session=sess_admin");
const READ_KEY: Option<&str> = Some("Bearer sk_store_read_test");
const RW_KEY: Option<&str> = Some("Bearer sk_store_rw_test");
const IMPORT_KEY: Option<&str> = Some("Bearer sk_store_import_test");
const APPS_KEY: Option<&str> = Some("Bearer sk_store_apps_test");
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

fn unprocessable(message: &str) -> Value {
    error("unprocessable_entity_error", message, false)
}

fn store_error(message: &str) -> Value {
    error("store_error", message, true)
}

/// `v2StoreError`'s `invalid` (422 `store_error`, not retryable).
fn store_invalid(message: &str) -> Value {
    error("store_error", message, false)
}

fn param_error(message: &str, param: &str) -> Value {
    let mut body = error("parameter_error", message, false);
    body["param"] = json!(param);
    body
}

// ---- Fake App Store Connect -------------------------------------------------------------------

/// One recorded App Store Connect answer: Apple's app, its groups, subscriptions, in-app purchases
/// and both price schedules.
fn apple_answer(url: &str) -> (u16, Value) {
    let path = url
        .strip_prefix("https://api.appstoreconnect.apple.com")
        .unwrap_or(url);
    if path.starts_with("/v1/apps?") {
        return (
            200,
            json!({"data": [
                {"id": "asc_other", "type": "apps", "attributes": {"bundleId": "com.other"}},
                {"id": "asc_app", "type": "apps", "attributes": {"bundleId": "com.example.scanner"}}
            ]}),
        );
    }
    if path.starts_with("/v1/apps/asc_app/subscriptionGroups?") {
        return (
            200,
            json!({"data": [
                {"id": "grp_pro", "type": "subscriptionGroups", "attributes": {"referenceName": "Pro"}}
            ]}),
        );
    }
    if path.starts_with("/v1/subscriptionGroups/grp_pro/subscriptions?") {
        return (
            200,
            json!({"data": [
                {
                    "id": "asc_sub_year", "type": "subscriptions",
                    "attributes": {"productId": "pro_yearly", "name": "Pro Yearly", "subscriptionPeriod": "ONE_YEAR", "state": "APPROVED", "groupLevel": 2}
                },
                {
                    "id": "asc_sub_month", "type": "subscriptions",
                    "attributes": {"productId": "pro_monthly", "name": "Pro Monthly", "subscriptionPeriod": "ONE_MONTH", "state": "APPROVED", "groupLevel": 1}
                },
                {
                    "id": "asc_sub_odd", "type": "subscriptions",
                    "attributes": {"productId": "pro_odd", "name": "Pro Odd", "subscriptionPeriod": "ONE_DAY", "state": "READY_TO_SUBMIT", "groupLevel": 3}
                }
            ]}),
        );
    }
    if path.starts_with("/v1/apps/asc_app/inAppPurchasesV2?") {
        return (
            200,
            json!({"data": [
                {
                    "id": "asc_iap_lifetime", "type": "inAppPurchases",
                    "attributes": {"productId": "lifetime", "name": "Lifetime", "inAppPurchaseType": "NON_CONSUMABLE", "state": "APPROVED"}
                },
                {
                    "id": "asc_iap_coins", "type": "inAppPurchases",
                    "attributes": {"productId": "coins", "name": "Coins", "inAppPurchaseType": "CONSUMABLE", "state": "APPROVED"}
                }
            ]}),
        );
    }
    if path.starts_with("/v1/subscriptions/asc_sub_month/prices?") {
        let price = |territory: &str, point: &str, start: &str| {
            json!({
                "id": format!("p_{territory}_{start}"), "type": "subscriptionPrices",
                "attributes": {"startDate": start},
                "relationships": {
                    "territory": {"data": {"id": territory, "type": "territories"}},
                    "subscriptionPricePoint": {"data": {"id": point, "type": "subscriptionPricePoints"}}
                }
            })
        };
        return (
            200,
            json!({
                "data": [
                    price("USA", "pp_usd", "2026-01-01"),
                    price("GBR", "pp_gbp", "2026-01-01"),
                    price("JPN", "pp_jpy", "2026-12-01")
                ],
                "included": [
                    {"id": "pp_usd", "type": "subscriptionPricePoints", "attributes": {"customerPrice": "9.99"}},
                    {"id": "pp_gbp", "type": "subscriptionPricePoints", "attributes": {"customerPrice": "8.99"}},
                    {"id": "pp_jpy", "type": "subscriptionPricePoints", "attributes": {"customerPrice": "1500"}},
                    {"id": "USA", "type": "territories", "attributes": {"currency": "USD"}},
                    {"id": "GBR", "type": "territories", "attributes": {"currency": "GBP"}},
                    {"id": "JPN", "type": "territories", "attributes": {"currency": "JPY"}}
                ]
            }),
        );
    }
    if path.starts_with("/v1/subscriptions/asc_sub_year/prices?")
        || path.starts_with("/v1/subscriptions/asc_sub_odd/prices?")
    {
        return (200, json!({"data": [], "included": []}));
    }
    if path.starts_with("/v2/inAppPurchases/asc_iap_lifetime/iapPriceSchedule") {
        return (
            200,
            json!({"data": {"id": "sched_lifetime", "type": "inAppPurchasePriceSchedules"}}),
        );
    }
    if path.starts_with("/v2/inAppPurchases/asc_iap_coins/iapPriceSchedule") {
        return (404, json!({"errors": [{"title": "Not Found"}]}));
    }
    if path.starts_with("/v1/inAppPurchasePriceSchedules/sched_lifetime/baseTerritory") {
        return (
            200,
            json!({"data": {"id": "USA", "type": "territories", "attributes": {"currency": "USD"}}}),
        );
    }
    if path.starts_with("/v1/inAppPurchasePriceSchedules/sched_lifetime/manualPrices") {
        return (
            200,
            json!({
                "data": [{
                    "id": "manual_usa", "type": "inAppPurchasePrices",
                    "relationships": {
                        "territory": {"data": {"id": "USA", "type": "territories"}},
                        "inAppPurchasePricePoint": {"data": {"id": "pp_iap_usd", "type": "inAppPurchasePricePoints"}}
                    }
                }],
                "included": [
                    {"id": "pp_iap_usd", "type": "inAppPurchasePricePoints", "attributes": {"customerPrice": "99.99"}},
                    {"id": "USA", "type": "territories", "attributes": {"currency": "USD"}}
                ]
            }),
        );
    }
    if path.starts_with("/v1/inAppPurchasePriceSchedules/sched_lifetime/automaticPrices") {
        return (
            200,
            json!({
                "data": [{
                    "id": "auto_gbr", "type": "inAppPurchasePrices",
                    "relationships": {
                        "territory": {"data": {"id": "GBR", "type": "territories"}},
                        "inAppPurchasePricePoint": {"data": {"id": "pp_iap_gbp", "type": "inAppPurchasePricePoints"}}
                    }
                }],
                "included": [
                    {"id": "pp_iap_gbp", "type": "inAppPurchasePricePoints", "attributes": {"customerPrice": "79.99"}},
                    {"id": "GBR", "type": "territories", "attributes": {"currency": "GBP"}}
                ]
            }),
        );
    }
    (
        404,
        json!({"errors": [{"title": "Not Found", "detail": path}]}),
    )
}

struct AppleFake {
    answer: fn(&str) -> (u16, Value),
}

impl AppleGateway for AppleFake {
    fn send<'a>(&'a self, request: fr_stores::apple::AppleRequest) -> AppleFuture<'a> {
        let (status, body) = (self.answer)(&request.url);
        Box::pin(async move {
            Ok(fr_stores::apple::AppleResponse {
                status,
                body: body.to_string(),
                retry_after: None,
            })
        })
    }
}

fn refused_apple(_url: &str) -> (u16, Value) {
    (
        401,
        json!({"errors": [{"title": "Unauthorized", "detail": "The key is invalid.", "code": "NOT_AUTHORIZED"}]}),
    )
}

/// App Store Connect knows no app with this bundle id for that key.
fn unknown_bundle_apple(url: &str) -> (u16, Value) {
    if url.contains("/v1/apps?") {
        return (200, json!({"data": []}));
    }
    (404, json!({"errors": [{"title": "Not Found"}]}))
}

// ---- Fake Google Play -------------------------------------------------------------------------

/// Two `monetization.subscriptions.list` pages (the second has two subscriptions) and the one-time
/// products, as Play answers them.
fn play_answer(url: &str) -> (u16, Value) {
    let path = url
        .split_once("/applications/")
        .map(|(_, rest)| rest)
        .unwrap_or(url);
    let (_, path) = path.split_once('/').unwrap_or(("", path));
    let subscription = |product_id: &str, title: &str, base_plans: Value| {
        json!({
            "packageName": "com.example.scanner.android",
            "productId": product_id,
            "listings": [{"languageCode": "en-US", "title": title}],
            "basePlans": base_plans,
            "archived": false
        })
    };
    let base_plan = |base_plan_id: &str| {
        json!({
            "basePlanId": base_plan_id,
            "state": "ACTIVE",
            "autoRenewingBasePlanType": {"billingPeriodDuration": "P1M"},
            "regionalConfigs": [
                {"regionCode": "USA", "price": {"currencyCode": "USD", "units": "9", "nanos": 990000000}},
                {"regionCode": "GBR", "price": {"currencyCode": "GBP", "units": "8", "nanos": 990000000}}
            ]
        })
    };
    if path.starts_with("subscriptions?") {
        if path.contains("pageToken=second") {
            return (
                200,
                json!({"subscriptions": [
                    subscription("play_yearly", "Play Yearly", json!([base_plan("yearly")])),
                    subscription("prepaid", "Prepaid", json!([{
                        "basePlanId": "prepaid_month",
                        "state": "ACTIVE",
                        "prepaidBasePlanType": {"billingPeriodDuration": "P1M"},
                        "regionalConfigs": [{"regionCode": "FRA", "price": {"currencyCode": "EUR", "units": "7"}}]
                    }]))
                ]}),
            );
        }
        return (
            200,
            json!({
                "subscriptions": [subscription("play_monthly", "Play Monthly", json!([base_plan("monthly")]))],
                "nextPageToken": "second"
            }),
        );
    }
    if path.starts_with("oneTimeProducts?") {
        return (
            200,
            json!({"oneTimeProducts": [{
                "productId": "gems",
                "listings": [{"languageCode": "en-US", "title": "Gems"}],
                "purchaseOptions": [{
                    "purchaseOptionId": "buy",
                    "state": "ACTIVE",
                    "buyOption": {"legacyCompatible": true},
                    "regionalPricingAndAvailabilityConfigs": [
                        {"regionCode": "USA", "price": {"currencyCode": "USD", "units": "1", "nanos": 990000000}}
                    ]
                }]
            }]}),
        );
    }
    if path.starts_with("inappproducts?") {
        return (
            404,
            json!({"error": {"code": 404, "message": "The requested entity was not found.", "errors": [{"reason": "notFound", "message": "The requested entity was not found."}]}}),
        );
    }
    (
        404,
        json!({"error": {"code": 404, "message": path, "errors": [{"reason": "notFound", "message": path}]}}),
    )
}

struct PlayFake;

impl PlayGateway for PlayFake {
    fn send<'a>(&'a self, request: fr_stores::google::api::PlayRequest) -> PlayFuture<'a> {
        let (status, body) = play_answer(&request.url);
        Box::pin(async move {
            Ok(fr_stores::google::api::PlayResponse::json(
                status,
                body.to_string(),
            ))
        })
    }
}

struct PlayTokens;

impl PlayTokenSource for PlayTokens {
    fn access_token<'a>(
        &'a self,
        _account: &'a fr_stores::google::api::ServiceAccount,
    ) -> PlayTokenFuture<'a> {
        Box::pin(async { Ok("play-access-token".to_owned()) })
    }
}

// ---- Fake Stripe ------------------------------------------------------------------------------

fn stripe_answer(url: &str) -> (u16, Value) {
    if url.contains("/v1/products") {
        return (
            200,
            json!({"data": [
                {"id": "prod_web", "name": "Web Pro", "active": true, "default_price": "price_month"},
                {"id": "prod_new", "name": "New", "active": true},
                {"id": "prod_empty", "name": "Empty", "active": true}
            ], "has_more": false}),
        );
    }
    if url.contains("/v1/prices") {
        return (
            200,
            json!({"data": [
                {
                    "id": "price_month", "product": "prod_web", "active": true, "unit_amount": 999,
                    "currency": "usd", "nickname": "Monthly", "billing_scheme": "per_unit",
                    "recurring": {"interval": "month", "interval_count": 1}
                },
                {
                    "id": "price_life", "product": "prod_web", "active": true, "unit_amount": 4999,
                    "currency": "usd", "billing_scheme": "per_unit", "recurring": null
                },
                {
                    "id": "price_meter", "product": "prod_web", "active": true, "unit_amount": 100,
                    "currency": "usd", "billing_scheme": "per_unit",
                    "recurring": {"interval": "month", "interval_count": 1, "usage_type": "metered"}
                },
                {
                    "id": "price_new", "product": "prod_new", "active": true, "unit_amount": 1199,
                    "currency": "usd", "nickname": "New Monthly", "billing_scheme": "per_unit",
                    "recurring": {"interval": "month", "interval_count": 1, "trial_period_days": 7}
                }
            ], "has_more": false}),
        );
    }
    (
        404,
        json!({"error": {"type": "invalid_request_error", "message": url}}),
    )
}

struct StripeFake;

impl StripeGateway for StripeFake {
    fn send<'a>(&'a self, request: fr_stores::stripe::StripeRequest) -> StripeFuture<'a> {
        let (status, body) = stripe_answer(&request.url);
        Box::pin(async move {
            Ok(fr_stores::stripe::StripeResponse::json(
                status,
                body.to_string(),
            ))
        })
    }
}

// ---- Fake Galaxy Store ------------------------------------------------------------------------

struct GalaxyFake;

impl GalaxyGateway for GalaxyFake {
    fn send<'a>(&'a self, request: fr_stores::galaxy::GalaxyRequest) -> GalaxyFuture<'a> {
        let url = request.url.clone();
        Box::pin(async move {
            let body = if url.ends_with("/auth/accessToken") {
                json!({"ok": true, "createdItem": {"accessToken": "galaxy-access-token"}})
            } else if url.contains("/items?page=1") {
                json!({
                    "itemList": [
                        {"id": "gems", "title": "Gems", "status": "ON_SALE", "usdPrice": 0.99},
                        {"id": "no_price", "title": "No price", "status": "READY"}
                    ],
                    "totalCount": 2
                })
            } else {
                json!({"itemList": [], "totalCount": 0})
            };
            Ok(fr_stores::galaxy::GalaxyResponse {
                status: 200,
                body: body.to_string(),
            })
        })
    }
}

// ---- Seed -------------------------------------------------------------------------------------

/// A valid App Store Connect `.p8` for the App Store apps, and the Play and Galaxy private keys:
/// `plain:` sealed values, the form a server without an encryption key writes.
async fn seed_keys(client: &Client) {
    use base64::Engine as _;
    use p256::pkcs8::EncodePrivateKey;
    let secret = p256::SecretKey::random(&mut rand::rngs::OsRng);
    let pem = secret
        .to_pkcs8_pem(p256::pkcs8::LineEnding::LF)
        .expect("pkcs8")
        .to_string();
    let plain = |value: Value| {
        format!(
            "plain:{}",
            base64::engine::general_purpose::STANDARD.encode(value.to_string())
        )
    };
    let apple = plain(json!({ "app_store_connect_api_key": pem }));
    for app in ["app_ios", "app_nobundle"] {
        client
            .execute(
                "update apps set secrets = $2 where id = $1",
                &[&app, &apple],
            )
            .await
            .expect("save the App Store Connect key");
    }
    // The sealed map holds strings: the service account is its JSON text.
    let play = plain(json!({
        "play_service_account_credentials_json": json!({
            "client_email": "play-bot@example.iam.gserviceaccount.com",
            "private_key": "-----BEGIN PRIVATE KEY-----\nfake\n-----END PRIVATE KEY-----\n"
        })
        .to_string()
    }));
    client
        .execute(
            "update apps set secrets = $2 where id = $1",
            &[&"app_play", &play],
        )
        .await
        .expect("save the Play key");
    // The Galaxy client signs its access-token assertion: the key must be a real RSA key.
    let rsa = rsa::RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048).expect("an RSA key");
    let rsa_pem = {
        use rsa::pkcs8::EncodePrivateKey;
        rsa.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF)
            .expect("pkcs8")
            .to_string()
    };
    let galaxy = plain(json!({ "galaxy_service_account_private_key": rsa_pem }));
    client
        .execute(
            "update apps set secrets = $2 where id = $1",
            &[&"app_galaxy", &galaxy],
        )
        .await
        .expect("save the Galaxy key");
    let stripe = plain(json!({ "stripe_secret_key": "rk_test_store_products" }));
    client
        .execute(
            "update apps set secrets = $2 where id = $1",
            &[&"app_stripe", &stripe],
        )
        .await
        .expect("save the Stripe key");
}

fn state(url: &str) -> AppState {
    AppState::with_clock(url, ts(NOW))
        .with_apple_gateway(std::sync::Arc::new(AppleFake {
            answer: apple_answer,
        }))
        .with_play_gateway(std::sync::Arc::new(PlayFake))
        .with_play_tokens(std::sync::Arc::new(PlayTokens))
        .with_stripe_gateway(std::sync::Arc::new(StripeFake))
        .with_galaxy_gateway(std::sync::Arc::new(GalaxyFake))
}

// ---- Tests ------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_listings_imports_and_price_refreshes_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the store products fixture");
    seed_keys(&client).await;
    drop(client);
    let router = fr_api::router_with_state(state(&url));

    // ---- App Store listing ----------------------------------------------------------------
    let (status, body) = get(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("list"));
    assert_eq!(body["app_id"], json!("app_ios"));
    assert_eq!(body["store"], json!("app_store"));
    assert_eq!(body["warnings"], json!([]));
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 5, "{body}");
    // Subscriptions first, by group level, then the in-app purchases.
    assert_eq!(items[0]["store_identifier"], json!("pro_monthly"));
    assert_eq!(items[0]["type"], json!("subscription"));
    assert_eq!(items[0]["display_name"], json!("Pro Monthly"));
    assert_eq!(items[0]["duration"], json!("P1M"));
    assert_eq!(items[0]["store_state"], json!("APPROVED"));
    assert_eq!(items[0]["group"], json!({"id": "grp_pro", "name": "Pro"}));
    assert_eq!(items[0]["price"], Value::Null);
    assert_eq!(items[0]["importable"], json!(true));
    assert_eq!(items[0]["note"], Value::Null);
    assert_eq!(items[0]["in_catalog"], json!(true));
    assert_eq!(items[0]["product_id"], json!("prod_monthly"));
    assert_eq!(items[0]["object"], json!("store_product_listing"));
    assert_eq!(items[1]["store_identifier"], json!("pro_yearly"));
    assert_eq!(items[1]["in_catalog"], json!(false));
    assert_eq!(items[1]["product_id"], Value::Null);
    assert_eq!(items[2]["store_identifier"], json!("pro_odd"));
    assert_eq!(
        items[2]["note"],
        json!(
            "App Store Connect reports the period ONE_DAY, which FullRevenue does not know. Set the duration after importing."
        )
    );
    assert_eq!(items[3]["store_identifier"], json!("lifetime"));
    assert_eq!(items[3]["type"], json!("non_consumable"));
    assert_eq!(items[4]["store_identifier"], json!("coins"));
    assert_eq!(items[4]["type"], json!("consumable"));
    assert!(items.iter().all(|item| item.get("stripe").is_none()));
    assert!(items.iter().all(|item| item.get("ref").is_none()));

    // ---- Play listing (two pages) ---------------------------------------------------------
    let (status, body) = get(
        &router,
        "/v2/projects/proj_store/apps/app_play/store_products",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["store"], json!("play_store"));
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 4, "{body}");
    assert_eq!(items[0]["store_identifier"], json!("play_monthly:monthly"));
    assert_eq!(items[0]["display_name"], json!("Play Monthly"));
    assert_eq!(items[0]["duration"], json!("P1M"));
    assert_eq!(items[0]["store_state"], json!("ACTIVE"));
    assert_eq!(
        items[0]["group"],
        json!({"id": "play_monthly", "name": "Play Monthly"})
    );
    assert_eq!(items[0]["in_catalog"], json!(true));
    assert_eq!(items[0]["product_id"], json!("prod_play"));
    // The second page's subscriptions are listed too: paging followed `nextPageToken`.
    assert_eq!(items[1]["store_identifier"], json!("play_yearly:yearly"));
    assert_eq!(items[1]["type"], json!("subscription"));
    assert_eq!(items[1]["in_catalog"], json!(false));
    assert_eq!(items[2]["store_identifier"], json!("prepaid:prepaid_month"));
    assert_eq!(
        items[2]["note"],
        json!("Prepaid base plan: it does not renew by itself.")
    );
    assert_eq!(items[3]["store_identifier"], json!("gems"));
    assert_eq!(items[3]["type"], json!("one_time"));
    assert_eq!(items[3]["display_name"], json!("Gems"));
    assert_eq!(items[3]["store_state"], json!("ACTIVE"));

    // ---- Stripe listing -------------------------------------------------------------------
    let (status, body) = get(
        &router,
        "/v2/projects/proj_store/apps/app_stripe/store_products",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["store"], json!("stripe"));
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 5, "{body}");
    // The default price comes first.
    assert_eq!(items[0]["store_identifier"], json!("price_month"));
    assert_eq!(items[0]["type"], json!("subscription"));
    assert_eq!(items[0]["display_name"], json!("Web Pro (Monthly)"));
    assert_eq!(items[0]["duration"], json!("P1M"));
    assert_eq!(items[0]["store_state"], json!("ACTIVE"));
    assert_eq!(
        items[0]["price"],
        json!({"amount_micros": 9_990_000, "currency": "USD"})
    );
    assert_eq!(
        items[0]["group"],
        json!({"id": "prod_web", "name": "Web Pro"})
    );
    // A price whose Stripe product is already in the catalog matches through the product.
    assert_eq!(items[0]["in_catalog"], json!(true));
    assert_eq!(items[0]["product_id"], json!("prod_web"));
    assert_eq!(items[1]["store_identifier"], json!("price_life"));
    assert_eq!(items[1]["type"], json!("non_consumable"));
    assert_eq!(items[1]["display_name"], json!("Web Pro (one-time)"));
    assert_eq!(items[1]["duration"], Value::Null);
    assert_eq!(
        items[1]["note"],
        json!(
            "One-time price: imported as non-consumable. Change it to consumable after importing if it can be bought again."
        )
    );
    assert_eq!(items[2]["store_identifier"], json!("price_meter"));
    assert_eq!(items[2]["importable"], json!(false));
    assert_eq!(
        items[2]["note"],
        json!("Metered (usage-based) prices cannot be tracked as app purchases.")
    );
    assert_eq!(items[3]["store_identifier"], json!("price_new"));
    assert_eq!(items[3]["display_name"], json!("New"));
    assert_eq!(items[3]["in_catalog"], json!(false));
    assert_eq!(
        items[3]["price"],
        json!({"amount_micros": 11_990_000, "currency": "USD"})
    );
    assert_eq!(items[4]["store_identifier"], json!("prod_empty"));
    assert_eq!(items[4]["importable"], json!(false));
    assert_eq!(
        items[4]["note"],
        json!("This product has no active price in Stripe. Add a price, then import it.")
    );

    // ---- Galaxy listing -------------------------------------------------------------------
    let (status, body) = get(
        &router,
        "/v2/projects/proj_store/apps/app_galaxy/store_products",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["store"], json!("galaxy"));
    assert_eq!(
        body["warnings"],
        json!([
            "Samsung's API lists in-app items only. Add subscriptions with New product, by their item id."
        ])
    );
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 2, "{body}");
    assert_eq!(items[0]["store_identifier"], json!("gems"));
    assert_eq!(items[0]["type"], json!("consumable"));
    assert_eq!(items[0]["store_state"], json!("ON_SALE"));
    assert_eq!(
        items[0]["price"],
        json!({"amount_micros": 990_000, "currency": "USD"})
    );
    assert_eq!(
        items[0]["note"],
        json!(
            "Samsung does not say whether an item can be bought again: imported as consumable. Change it to non-consumable after importing if it unlocks something for good."
        )
    );
    assert_eq!(items[1]["price"], Value::Null);

    // ---- Refusals -------------------------------------------------------------------------
    for (app, message) in [
        (
            "app_amazon",
            "Amazon has no API that lists an app's in-app items, so they cannot be imported. Add each product with New product: a subscription by its term SKU, a one-time product by its SKU.",
        ),
        (
            "app_roku",
            "Roku has no API that lists a channel's products, so they cannot be imported. Add each product with New product, by its product code from the Roku developer dashboard.",
        ),
        (
            "app_test",
            "Test Store products exist only in FullRevenue. Create them with New product.",
        ),
        (
            "app_rc",
            "Products can be imported from App Store Connect, Google Play, Stripe, Paddle and the Galaxy Store; this is a rc_billing app.",
        ),
        (
            "app_paddle",
            "Importing from Paddle needs the app's API key with read access to Products and Prices. Add it in the app's settings.",
        ),
        (
            "app_nokey",
            "Importing from App Store Connect needs the app's App Store Connect API key (a team key with the App Manager role): add the .p8 file, its key ID and the issuer ID in the app's settings. The In-App Purchase key cannot read the product list.",
        ),
        (
            "app_nobundle",
            "The app has no bundle ID. Add it in the app's settings.",
        ),
    ] {
        let (status, body) = get(
            &router,
            &format!("/v2/projects/proj_store/apps/{app}/store_products"),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{app}: {body}");
        assert_eq!(body, unprocessable(message), "{app}");
    }
    // Paddle with a key configured but no transport injected: the read names the missing seam
    // instead of guessing. `paddle.rs` covers the listing with a recorded Paddle API.
    let (status, body) = get(
        &router,
        "/v2/projects/proj_store/apps/app_paddle_key/store_products",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        store_error("No Paddle transport is configured for this deployment.")
    );

    // A refused key carries Apple's own words and the App Manager hint.
    let refused_router = fr_api::router_with_state(
        AppState::with_clock(&url, ts(NOW)).with_apple_gateway(std::sync::Arc::new(AppleFake {
            answer: refused_apple,
        })),
    );
    let (status, body) = get(
        &refused_router,
        "/v2/projects/proj_store/apps/app_ios/store_products",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        unprocessable(
            "App Store Connect refused the API key (401). Reading in-app purchases and subscriptions needs a team key with the App Manager role (Users and Access → Integrations → App Store Connect API); a Developer or Finance key is not enough. An In-App Purchase key (a SubscriptionKey_….p8 file) only works with the App Store Server API and cannot read the product list. Apple said: Unauthorized: The key is invalid."
        )
    );

    // A key that cannot see the bundle id names the mismatch instead of an empty list.
    let unknown_bundle = fr_api::router_with_state(
        AppState::with_clock(&url, ts(NOW)).with_apple_gateway(std::sync::Arc::new(AppleFake {
            answer: unknown_bundle_apple,
        })),
    );
    let (status, body) = get(
        &unknown_bundle,
        "/v2/projects/proj_store/apps/app_ios/store_products",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        store_invalid(
            "App Store Connect has no app with bundle ID com.example.scanner that this API key can see. Check the bundle ID, or use a key from the team that owns the app."
        )
    );

    // Auth: 401 without a session, 403 for a key without the scope, 404 for another project.
    let (status, _) = get(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = get_as(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products",
        APPS_KEY,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = get_as(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products",
        OTHER_KEY,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = get(
        &router,
        "/v2/projects/proj_store/apps/app_missing/store_products",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["type"], json!("resource_missing"));

    // ---- Import ---------------------------------------------------------------------------
    let (status, body) = post(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products/actions/import",
        ADMIN,
        json!({
            "store_identifiers": ["pro_monthly", "lifetime", "coins", "nope"],
            "entitlement_ids": ["ent_store", "ent_store"]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["object"], json!("store_product_import"));
    assert_eq!(body["app_id"], json!("app_ios"));
    assert_eq!(body["entitlement_ids"], json!(["ent_store"]));
    let created = body["created"].as_array().expect("created");
    assert_eq!(created.len(), 2, "{body}");
    assert_eq!(created[0]["store_identifier"], json!("lifetime"));
    assert_eq!(created[0]["type"], json!("non_consumable"));
    assert_eq!(created[0]["display_name"], json!("Lifetime"));
    assert_eq!(created[0]["state"], json!("active"));
    assert_eq!(created[0]["app_id"], json!("app_ios"));
    assert_eq!(created[0]["one_time"], json!({"is_consumable": false}));
    assert_eq!(created[1]["store_identifier"], json!("coins"));
    assert_eq!(created[1]["one_time"], json!({"is_consumable": true}));
    let existing = body["existing"].as_array().expect("existing");
    assert_eq!(existing.len(), 1, "{body}");
    assert_eq!(existing[0]["id"], json!("prod_monthly"));
    let failed = body["failed"].as_array().expect("failed");
    assert_eq!(failed.len(), 1, "{body}");
    assert_eq!(
        failed[0],
        json!({
            "store_identifier": "nope",
            "reason": "not_in_store",
            "message": "nope was not found in the store for this app."
        })
    );

    // The rows: the products, the entitlement attachment, and the second import changing nothing.
    let client = connect_ready(&url).await;
    let rows = client
        .query(
            "select id, store_identifier, type, display_name, duration from products \
                 where app_id = 'app_ios' order by store_identifier",
            &[],
        )
        .await
        .expect("products");
    assert_eq!(rows.len(), 3, "pro_monthly, coins and lifetime");
    let lifetime = rows
        .iter()
        .find(|row| row.get::<_, String>("store_identifier") == "lifetime")
        .expect("lifetime");
    assert_eq!(lifetime.get::<_, String>("type"), "non_consumable");
    assert_eq!(
        lifetime.get::<_, Option<String>>("duration"),
        None,
        "a non-subscription has no duration"
    );
    let attached: i64 = client
        .query_one(
            "select count(*) as n from entitlement_products where entitlement_id = 'ent_store'",
            &[],
        )
        .await
        .expect("attachments")
        .get("n");
    assert_eq!(attached, 3, "pro_monthly, lifetime and coins");

    let (status, body) = post(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products/actions/import",
        ADMIN,
        json!({"store_identifiers": ["pro_monthly", "lifetime", "coins"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["created"], json!([]));
    assert_eq!(
        body["existing"].as_array().expect("existing").len(),
        3,
        "{body}"
    );

    // A Stripe price whose product the catalog already has is `existing` (RevenueCat maps a price
    // to its product); a product with no price cannot be imported.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_store/apps/app_stripe/store_products/actions/import",
        ADMIN,
        json!({"store_identifiers": ["price_new", "price_meter", "prod_empty"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let created = body["created"].as_array().expect("created");
    assert_eq!(created.len(), 1, "{body}");
    assert_eq!(created[0]["store_identifier"], json!("price_new"));
    assert_eq!(created[0]["type"], json!("subscription"));
    assert_eq!(
        created[0]["subscription"],
        json!({"duration": "P1M", "grace_period_duration": null, "trial_duration": null})
    );
    let existing = body["existing"].as_array().expect("existing");
    assert_eq!(existing.len(), 1, "{body}");
    assert_eq!(existing[0]["id"], json!("prod_web"));
    let failed = body["failed"].as_array().expect("failed");
    assert_eq!(failed.len(), 1, "{body}");
    assert_eq!(failed[0]["reason"], json!("not_importable"));
    assert_eq!(failed[0]["store_identifier"], json!("prod_empty"));
    // The flat-rate Stripe price also became a web product.
    let web = client
        .query_one(
            "select stripe_product_id, stripe_price_id, amount_minor, currency, interval, \
                 interval_count, trial_days from web_products where product_id = $1",
            &[&created[0]["id"].as_str().expect("product id")],
        )
        .await
        .expect("web product");
    assert_eq!(web.get::<_, String>("stripe_product_id"), "prod_new");
    assert_eq!(web.get::<_, String>("stripe_price_id"), "price_new");
    assert_eq!(web.get::<_, i64>("amount_minor"), 1199);
    assert_eq!(web.get::<_, String>("currency"), "usd");
    assert_eq!(
        web.get::<_, Option<String>>("interval").as_deref(),
        Some("month")
    );
    assert_eq!(web.get::<_, Option<i32>>("interval_count"), Some(1));
    assert_eq!(web.get::<_, Option<i32>>("trial_days"), Some(7));

    // The 400s: an empty selection, an unknown entitlement, a missing entitlement scope, and the
    // body's own checks.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products/actions/import",
        ADMIN,
        json!({"store_identifiers": []}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        param_error(
            "store_identifiers: Array must contain at least 1 element(s)",
            "store_identifiers"
        )
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products/actions/import",
        ADMIN,
        json!({"store_identifiers": ["lifetime"], "entitlement_ids": ["ent_missing"]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body,
        param_error(
            "entitlement_ids: ent_missing is not an entitlement in this project.",
            "entitlement_ids"
        )
    );
    let (status, body) = post_as(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products/actions/import",
        IMPORT_KEY,
        json!({"store_identifiers": ["lifetime"], "entitlement_ids": ["ent_store"]}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // The same key may import without attaching entitlements.
    let (status, body) = post_as(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products/actions/import",
        IMPORT_KEY,
        json!({"store_identifiers": ["lifetime"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = post_as(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products/actions/import",
        READ_KEY,
        json!({"store_identifiers": ["lifetime"]}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = post_as(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products/actions/import",
        APPS_KEY,
        json!({"store_identifiers": ["lifetime"]}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // A key with both scopes may attach, and the attachment is a row.
    let (status, body) = post_as(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_products/actions/import",
        RW_KEY,
        json!({"store_identifiers": ["pro_yearly"], "entitlement_ids": ["ent_other"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["created"][0]["store_identifier"], json!("pro_yearly"));
    let attached: i64 = client
        .query_one(
            "select count(*) as n from entitlement_products where entitlement_id = 'ent_other'",
            &[],
        )
        .await
        .expect("attachment")
        .get("n");
    assert_eq!(attached, 1);
    let (status, body) = post(
        &router,
        "/v2/projects/proj_store/apps/app_missing/store_products/actions/import",
        ADMIN,
        json!({"store_identifiers": ["lifetime"]}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = post(
        &router,
        "/v2/projects/proj_store/apps/app_amazon/store_products/actions/import",
        ADMIN,
        json!({"store_identifiers": ["sku"]}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["message"]
            .as_str()
            .expect("message")
            .starts_with("Amazon has no API"),
        "{body}"
    );

    // ---- Price refresh: App Store ---------------------------------------------------------
    let (status, body) = post(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_prices/actions/refresh",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], json!("store_price_refresh"));
    assert_eq!(body["app_id"], json!("app_ios"));
    assert_eq!(body["warnings"], json!([]));
    assert_eq!(body["sync"]["object"], json!("store_price_sync"));
    assert_eq!(body["sync"]["status"], json!("ok"));
    assert_eq!(body["sync"]["item_count"], json!(5));
    assert_eq!(body["sync"]["refreshed_at"], ms(NOW));
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 5, "{body}");
    // The rows are the cache's order: by app then store identifier.
    let by_id = |identifier: &str| {
        items
            .iter()
            .find(|item| item["store_identifier"] == json!(identifier))
            .unwrap_or_else(|| panic!("{identifier} in {body}"))
    };
    let monthly = by_id("pro_monthly");
    assert_eq!(monthly["object"], json!("store_listing"));
    assert_eq!(monthly["store_id"], json!("asc_sub_month"));
    assert_eq!(monthly["editable"], json!(true));
    assert_eq!(
        monthly["prices"],
        json!([
            {"territory": "GBR", "currency": "GBP", "amount_micros": 8_990_000},
            {"territory": "USA", "currency": "USD", "amount_micros": 9_990_000}
        ]),
        "the scheduled JPN price is not current"
    );
    assert_eq!(
        monthly["price"],
        json!({"amount_micros": 9_990_000, "currency": "USD", "territory": "USA"})
    );
    assert_eq!(monthly["refreshed_at"], ms(NOW));
    assert_eq!(monthly["product_id"], json!("prod_monthly"));
    assert_eq!(monthly["status"], json!("approved"));
    let lifetime = by_id("lifetime");
    assert_eq!(lifetime["store_id"], json!("asc_iap_lifetime"));
    assert_eq!(
        lifetime["prices"],
        json!([
            {"territory": "GBR", "currency": "GBP", "amount_micros": 79_990_000},
            {"territory": "USA", "currency": "USD", "amount_micros": 99_990_000}
        ]),
        "manual prices win over automatic ones in the same territory"
    );
    let coins = by_id("coins");
    assert_eq!(coins["prices"], json!([]));
    // App Store products stay editable even with no price: the product editor creates one.
    assert_eq!(coins["editable"], json!(true));

    // The cache rows are the same rows the product editor reads.
    let rows = client.query(LISTING_ROWS_SQL, &[]).await.expect("listings");
    assert_eq!(rows.len(), 5);
    let coins = rows
        .iter()
        .find(|row| row.get::<_, String>("store_identifier") == "coins")
        .expect("coins row");
    assert_eq!(coins.get::<_, Option<i64>>("base_price_micros"), None);
    assert_eq!(coins.get::<_, i32>("price_count"), 0);
    let monthly = rows
        .iter()
        .find(|row| row.get::<_, String>("store_identifier") == "pro_monthly")
        .expect("monthly row");
    assert_eq!(monthly.get::<_, String>("store_ref"), "asc_sub_month");
    assert_eq!(
        monthly
            .get::<_, Option<String>>("base_territory")
            .as_deref(),
        Some("USA")
    );
    assert_eq!(monthly.get::<_, i32>("price_count"), 2);
    let sync = client
        .query_one(
            "select status, error, item_count, refreshed_at from store_listing_syncs \
                 where app_id = 'app_ios'",
            &[],
        )
        .await
        .expect("sync row");
    assert_eq!(sync.get::<_, String>("status"), "ok");
    assert_eq!(sync.get::<_, Option<String>>("error"), None);
    assert_eq!(sync.get::<_, i32>("item_count"), 5);
    assert_eq!(sync.get::<_, DateTime<Utc>>("refreshed_at"), ts(NOW));

    // ---- Price refresh: Play --------------------------------------------------------------
    let (status, body) = post(
        &router,
        "/v2/projects/proj_store/apps/app_play/store_prices/actions/refresh",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().expect("items");
    assert_eq!(items.len(), 4, "{body}");
    let by_id = |identifier: &str| {
        items
            .iter()
            .find(|item| item["store_identifier"] == json!(identifier))
            .unwrap_or_else(|| panic!("{identifier} in {body}"))
    };
    let monthly = by_id("play_monthly:monthly");
    assert_eq!(monthly["store_id"], json!("play_monthly"));
    assert_eq!(monthly["editable"], json!(true));
    assert_eq!(
        monthly["prices"],
        json!([
            {"territory": "GBR", "currency": "GBP", "amount_micros": 8_990_000},
            {"territory": "USA", "currency": "USD", "amount_micros": 9_990_000}
        ])
    );
    assert_eq!(
        monthly["price"],
        json!({"amount_micros": 9_990_000, "currency": "USD", "territory": "USA"})
    );
    let gems = by_id("gems");
    assert_eq!(gems["store_id"], json!("gems"));
    assert_eq!(gems["editable"], json!(false));
    assert_eq!(
        gems["prices"],
        json!([{"territory": "USA", "currency": "USD", "amount_micros": 1_990_000}])
    );

    // ---- Price refresh refusals -----------------------------------------------------------
    let (status, body) = post(
        &router,
        "/v2/projects/proj_store/apps/app_nokey/store_prices/actions/refresh",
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
    // The refusal is recorded on the app's sync row, not thrown away.
    let sync = client
        .query_one(
            "select status, error, item_count from store_listing_syncs where app_id = 'app_nokey'",
            &[],
        )
        .await
        .expect("failing sync row");
    assert_eq!(sync.get::<_, String>("status"), "failing");
    assert!(
        sync.get::<_, Option<String>>("error")
            .expect("error")
            .starts_with("Reading prices from App Store Connect needs"),
        "the store's own message is kept"
    );
    assert_eq!(sync.get::<_, i32>("item_count"), 0);

    let (status, body) = post(
        &router,
        "/v2/projects/proj_store/apps/app_test/store_prices/actions/refresh",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        unprocessable(
            "Store prices are read from App Store Connect and Google Play; this is a test_store app."
        )
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_store/apps/app_missing/store_prices/actions/refresh",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = post_as(
        &router,
        "/v2/projects/proj_store/apps/app_ios/store_prices/actions/refresh",
        READ_KEY,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // Without a transport the read is retryable, never a made-up listing.
    let no_transport = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));
    let (status, body) = post(
        &no_transport,
        "/v2/projects/proj_store/apps/app_ios/store_prices/actions/refresh",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body,
        store_error("No App Store Connect transport is configured for this deployment.")
    );
}
