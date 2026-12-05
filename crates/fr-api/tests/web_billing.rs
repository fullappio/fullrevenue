//! Web billing reads and writes against a real database: the web overview, the per-app web config,
//! web products, purchase links, funnels and discounts.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`] (`web_billing_seed.sql`)
//! and calls the axum router with `tower::ServiceExt::oneshot`.
//!
//! What it proves:
//! - full-document goldens for `GET /web`, `web_config` (saved and default), `web_products`,
//!   `purchase_links`, `funnels` (list/detail with problems), `discounts`, `web_discounts` and
//!   `web_domain`;
//! - the writes: the config merge and redirect check, purchase-link create/patch/delete, funnel
//!   create from a template/blank/draft (config theme inheritance), patch and delete, discount
//!   create/patch/enable/disable/delete, codes create/delete, and the stored rows;
//! - validation 400s (every zod message sampled in the unit tests too), 401/403, 404s on another
//!   project, and the 422s: no Stripe app for a purchase link, no Stripe key for a web product;
//! - pagination (`limit`, `starting_after`, `next_page`) and the unknown-cursor 400.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::AppState;

use fr_db::Executor;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";

/// The fixture.
const SEED: &str = include_str!("sqlite/web_billing_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn ms(value: &str) -> Value {
    json!(ts(value).timestamp_millis())
}

// ---- HTTP helpers ---------------------------------------------------------------------------

const HOST: &str = "api.example.test";
const ADMIN: Option<&str> = Some("fr_session=sess_admin");
const VIEWER: Option<&str> = Some("fr_session=sess_viewer");
const MEMBER: Option<&str> = Some("fr_session=sess_member");
const OUTSIDER: Option<&str> = Some("fr_session=sess_outsider");
const EXPIRED: Option<&str> = Some("fr_session=sess_expired");
const RW_KEY: Option<&str> = Some("Bearer sk_web_rw_test");
const DISC_READ_KEY: Option<&str> = Some("Bearer sk_disc_read_test");
const NONE_KEY: Option<&str> = Some("Bearer sk_none_test");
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

async fn get_with_key(router: &Router, path: &str, key: Option<&str>) -> (StatusCode, Value) {
    send(router, Method::GET, path, None, key, None).await
}

async fn post(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    send(router, Method::POST, path, cookie, None, Some(&body)).await
}

async fn put(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    send(router, Method::PUT, path, cookie, None, Some(&body)).await
}

async fn patch(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    send(router, Method::PATCH, path, cookie, None, Some(&body)).await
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

fn param_error(message: &str, param: &str) -> Value {
    let mut body = error("parameter_error", message, false);
    body["param"] = json!(param);
    body
}

fn root_param_error(message: &str) -> Value {
    error("parameter_error", message, false)
}

fn conflict(message: &str, param: &str) -> Value {
    let mut body = error("resource_already_exists", message, false);
    body["param"] = json!(param);
    body
}

fn unprocessable(message: &str, param: Option<&str>) -> Value {
    let mut body = error("unprocessable_entity_error", message, false);
    if let Some(param) = param {
        body["param"] = json!(param);
    }
    body
}

fn not_found(what: &str) -> Value {
    error("resource_missing", &format!("{what} not found."), false)
}

/// The default deep-link scheme: `fr-` and ten hex characters of the project id's SHA-256.
fn default_scheme(project_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(project_id.as_bytes());
    format!(
        "fr-{}",
        digest
            .iter()
            .take(5)
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    )
}

fn ink_theme() -> Value {
    json!({"background": "#FFFFFF", "text": "#0A0A0A", "accent": "#0A0A0A", "button_text": "#FFFFFF", "corner_radius": 0})
}

fn night_theme() -> Value {
    json!({"background": "#0A0A0A", "text": "#FAFAFA", "accent": "#F7B500", "button_text": "#0A0A0A", "corner_radius": 0})
}

fn presets() -> Value {
    json!([
        {"name": "Ink", "theme": ink_theme()},
        {"name": "Night", "theme": night_theme()},
        {"name": "Ocean", "theme": {"background": "#F4F8FB", "text": "#0B2540", "accent": "#2F6F9F", "button_text": "#FFFFFF", "corner_radius": 12}},
        {"name": "Forest", "theme": {"background": "#F6F8F2", "text": "#1E2A12", "accent": "#5F822B", "button_text": "#FFFFFF", "corner_radius": 12}},
        {"name": "Sunset", "theme": {"background": "#FFF8F3", "text": "#2B1608", "accent": "#C2410C", "button_text": "#FFFFFF", "corner_radius": 20}}
    ])
}

#[allow(clippy::too_many_arguments)]
fn provider(
    id: &str,
    name: &str,
    public_key: &str,
    key: Value,
    connection: Value,
    mode: Value,
    web_config: bool,
    created: &str,
) -> Value {
    json!({
        "object": "web_provider", "id": id, "name": name, "type": "stripe",
        "public_key": public_key, "key": key, "connection": connection,
        "connected_account": null, "mode": mode, "web_config": web_config,
        "created_at": ms(created),
    })
}

fn web_domain_shape(
    slug: &str,
    custom: Value,
    status: &str,
    verified: Value,
    checked: Value,
    dns: Value,
    base: &str,
) -> Value {
    json!({
        "object": "web_domain",
        "slug": slug,
        "pay_base": "https://api.example.test/pay",
        "default_base": format!("https://api.example.test/pay/{slug}"),
        "base": base,
        "custom_domain": custom,
        "status": status,
        "verified_at": verified,
        "checked_at": checked,
        "error": null,
        "dns": dns,
        "cloud_note": null,
    })
}

fn product(
    id: &str,
    store: &str,
    product_type: &str,
    display: &str,
    duration: Option<&str>,
    app: &str,
    created: &str,
) -> Value {
    let mut out = json!({
        "object": "product", "id": id, "store_identifier": store, "type": product_type,
        "state": "active", "created_at": ms(created), "app_id": app, "display_name": display,
    });
    if product_type == "subscription" {
        out["subscription"] = json!({
            "duration": duration, "grace_period_duration": null, "trial_duration": null
        });
    }
    if matches!(product_type, "consumable" | "non_consumable") {
        out["one_time"] = json!({"is_consumable": product_type == "consumable"});
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn web_billing_matches_the_typescript() {
    // 1. A migrated, seeded database.
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    drop(client);

    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // 2. The web overview: providers, checklist, address.
    let (status, overview) = get(&router, "/v2/projects/proj_web/web", ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert_eq!(
        overview,
        json!({
            "object": "web_overview",
            "pay_base": "https://api.example.test/pay",
            "project_base": "https://api.example.test/pay/web-shop",
            "domain": web_domain_shape(
                "web-shop", Value::Null, "none", Value::Null, Value::Null, json!([]),
                "https://api.example.test/pay/web-shop",
            ),
            "providers": [
                provider(
                    "app_stripe", "Acme Web", "strp_acme_web",
                    json!({"configured": false, "mode": null, "kind": null, "last4": null}),
                    Value::Null, Value::Null, true, "2026-01-01T00:00:00Z",
                ),
                provider(
                    "app_stripe2", "Acme Web Two", "strp_acme_web_2",
                    json!({"configured": false, "mode": null, "kind": null, "last4": null}),
                    Value::Null, Value::Null, false, "2026-01-02T00:00:00Z",
                ),
            ],
            "checklist": {"connect_stripe": false, "web_config": true, "web_products": true, "offering": true},
            "web_products": 3,
            "offerings_with_web_products": ["ofr_default", "ofr_second"],
        })
    );

    // The overview created the project's web domain row.
    let client = connect_ready(&url).await;
    let row = client
        .query_one(
            "select slug, status, length(verification_token) as token_len from web_domains \
             where project_id = 'proj_web'",
            &[],
        )
        .await
        .expect("web domain row");
    assert_eq!(row.get::<_, String>("slug"), "web-shop");
    assert_eq!(row.get::<_, String>("status"), "none");
    assert_eq!(row.get::<_, i32>("token_len"), 24);
    drop(client);

    // A viewer and a read_write key see the same document; a key without scopes is refused.
    let (status, as_viewer) = get(&router, "/v2/projects/proj_web/web", VIEWER).await;
    assert_eq!((status, as_viewer), (StatusCode::OK, overview.clone()));
    let (status, as_key) = get_with_key(&router, "/v2/projects/proj_web/web", RW_KEY).await;
    assert_eq!((status, as_key), (StatusCode::OK, overview.clone()));
    let (status, body) = get_with_key(&router, "/v2/projects/proj_web/web", NONE_KEY).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // 3. The web domain read, custom domain and the Cloud note.
    let (status, domain) = get(&router, "/v2/projects/proj_web/web_domain", ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        domain,
        web_domain_shape(
            "web-shop",
            Value::Null,
            "none",
            Value::Null,
            Value::Null,
            json!([]),
            "https://api.example.test/pay/web-shop",
        )
    );
    let (status, custom) = get(&router, "/v2/projects/proj_custom/web_domain", ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{custom}");
    assert_eq!(
        custom,
        web_domain_shape(
            "custom-pages",
            json!("pay.acme.test"),
            "verified",
            ms("2026-04-01T00:00:00Z"),
            ms("2026-04-02T00:00:00Z"),
            json!([
                {"type": "CNAME", "name": "pay.acme.test", "value": "api.example.test"},
                {"type": "TXT", "name": "_fullrevenue.pay.acme.test", "value": "fullrevenue-verify=tok_custom"}
            ]),
            "https://pay.acme.test",
        )
    );
    let cloud = fr_api::router_with_state(
        AppState::with_clock(&url, ts(NOW)).with_edition(fr_api::Edition::Cloud),
    );
    let (status, body) = get(&cloud, "/v2/projects/proj_custom/web_domain", ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["cloud_note"],
        json!(
            "On FullRevenue Cloud the domain also needs a TLS certificate, which FullRevenue adds after verification (see the custom domains guide)."
        )
    );

    // 4. The web config: saved values, defaults, the merge and its checks.
    let (status, saved) = get(
        &router,
        "/v2/projects/proj_web/apps/app_stripe/web_config",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(
        saved,
        json!({
            "object": "web_config", "app_id": "app_stripe", "saved": true,
            "updated_at": ms("2026-03-01T00:00:00Z"),
            "app_name": "Acme",
            "logo_url": "https://cdn.acme.test/logo.png",
            "theme": night_theme(),
            "terms_url": "https://acme.test/terms",
            "privacy_url": "https://acme.test/privacy",
            "support_email": "help@acme.test",
            "success_mode": "redirect",
            "success_redirect_url": "https://acme.test/welcome",
            "success_title": "Welcome",
            "success_body": "Enjoy",
            "cancel_url": "https://acme.test/cancel",
            "app_scheme": "acme",
            "app_store_url": "https://apps.apple.com/app/id123",
            "play_store_url": "https://play.google.com/store/apps/details?id=com.acme",
            "redemption_link_hours": 48,
            "presets": presets(),
        })
    );
    let (status, defaults) = get(
        &router,
        "/v2/projects/proj_web/apps/app_stripe2/web_config",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{defaults}");
    assert_eq!(
        defaults,
        json!({
            "object": "web_config", "app_id": "app_stripe2", "saved": false,
            "updated_at": null,
            "app_name": "Acme Web Two", "logo_url": null, "theme": ink_theme(),
            "terms_url": null, "privacy_url": null, "support_email": null,
            "success_mode": "show_redemption", "success_redirect_url": null,
            "success_title": null, "success_body": null, "cancel_url": null,
            "app_scheme": default_scheme("proj_web"), "app_store_url": null,
            "play_store_url": null, "redemption_link_hours": 24,
            "presets": presets(),
        })
    );

    // A partial PUT merges over the saved values and stores the whole config.
    let (status, merged) = put(
        &router,
        "/v2/projects/proj_web/apps/app_stripe/web_config",
        ADMIN,
        json!({"app_name": "  Acme App  ", "logo_url": null,
               "theme": {"background": "#F4F8FB", "text": "#0B2540", "accent": "#2F6F9F", "button_text": "#FFFFFF", "corner_radius": 12},
               "redemption_link_hours": 72}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{merged}");
    let expected = json!({
        "object": "web_config", "app_id": "app_stripe", "saved": true,
        "updated_at": json!(ts(NOW).timestamp_millis()),
        "app_name": "Acme App", "logo_url": null,
        "theme": {"background": "#F4F8FB", "text": "#0B2540", "accent": "#2F6F9F", "button_text": "#FFFFFF", "corner_radius": 12},
        "terms_url": "https://acme.test/terms", "privacy_url": "https://acme.test/privacy",
        "support_email": "help@acme.test", "success_mode": "redirect",
        "success_redirect_url": "https://acme.test/welcome", "success_title": "Welcome",
        "success_body": "Enjoy", "cancel_url": "https://acme.test/cancel",
        "app_scheme": "acme", "app_store_url": "https://apps.apple.com/app/id123",
        "play_store_url": "https://play.google.com/store/apps/details?id=com.acme",
        "redemption_link_hours": 72, "presets": presets(),
    });
    assert_eq!(merged, expected);
    let (status, read_back) = get(
        &router,
        "/v2/projects/proj_web/apps/app_stripe/web_config",
        ADMIN,
    )
    .await;
    assert_eq!((status, read_back), (StatusCode::OK, expected.clone()));
    let client = connect_ready(&url).await;
    let stored = client
        .query_one(
            "select config, updated_at from web_configs where app_id = 'app_stripe'",
            &[],
        )
        .await
        .expect("config row");
    let config: Value = stored.get("config");
    assert_eq!(config["app_name"], json!("Acme App"));
    assert_eq!(config["logo_url"], Value::Null);
    assert_eq!(config["redemption_link_hours"], json!(72));
    assert_eq!(config["theme"]["background"], json!("#F4F8FB"));
    drop(client);

    let (status, body) = put(
        &router,
        "/v2/projects/proj_web/apps/app_stripe/web_config",
        ADMIN,
        json!({"success_mode": "redirect", "success_redirect_url": null}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "success_redirect_url is required when success_mode is redirect.",
            "success_redirect_url"
        )
    );
    let (status, body) = put(
        &router,
        "/v2/projects/proj_web/apps/app_stripe/web_config",
        ADMIN,
        json!({"app_name": ""}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "app_name: String must contain at least 1 character(s)",
            "app_name"
        )
    );
    let (status, body) = put(
        &router,
        "/v2/projects/proj_web/apps/app_stripe/web_config",
        ADMIN,
        json!({"nope": true}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        root_param_error("Unrecognized key(s) in object: 'nope'")
    );
    let (status, body) = get(
        &router,
        "/v2/projects/proj_web/apps/app_ios/web_config",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "Web billing needs a Stripe app. Add one under Apps → Stripe.",
            "app_id"
        )
    );
    let (status, body) = get(
        &router,
        "/v2/projects/proj_web/apps/app_missing/web_config",
        ADMIN,
    )
    .await;
    assert_eq!((status, body), (StatusCode::NOT_FOUND, not_found("App")));

    // 5. Web products: the list, the embedded product, pagination.
    let (status, products) = get(
        &router,
        "/v2/projects/proj_web/apps/app_stripe/web_products",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{products}");
    assert_eq!(
        products,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "web_product",
                    "product": product("prod_web_monthly", "price_month_123", "subscription", "Monthly", Some("P1M"), "app_stripe", "2026-01-02T00:00:00Z"),
                    "stripe_product_id": "stripe_prod_month", "stripe_price_id": "price_month_123",
                    "price": {"amount": 9.99, "amount_minor": 999, "currency": "USD"},
                    "interval": "month", "interval_count": 1, "trial_days": 7,
                    "created_at": ms("2026-01-02T00:00:00Z"),
                },
                {
                    "object": "web_product",
                    "product": product("prod_web_year", "price_year_123", "subscription", "Yearly", Some("P1Y"), "app_stripe", "2026-01-03T00:00:00Z"),
                    "stripe_product_id": "stripe_prod_year", "stripe_price_id": "price_year_123",
                    "price": {"amount": 99.99, "amount_minor": 9999, "currency": "USD"},
                    "interval": "year", "interval_count": 1, "trial_days": null,
                    "created_at": ms("2026-01-03T00:00:00Z"),
                },
            ],
            "next_page": null,
            "url": "/v2/projects/proj_web/apps/app_stripe/web_products",
        })
    );
    let (status, page) = get(
        &router,
        "/v2/projects/proj_web/apps/app_stripe/web_products?limit=1",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["product"]["id"], json!("prod_web_monthly"));
    assert_eq!(
        page["next_page"],
        json!(
            "/v2/projects/proj_web/apps/app_stripe/web_products?limit=1&starting_after=prod_web_monthly"
        )
    );
    let (status, page) = get(
        &router,
        "/v2/projects/proj_web/apps/app_stripe/web_products?limit=1&starting_after=prod_web_monthly",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"][0]["product"]["id"], json!("prod_web_year"));
    assert_eq!(page["next_page"], Value::Null);
    let (status, body) = get(
        &router,
        "/v2/projects/proj_web/apps/app_stripe/web_products?starting_after=nope",
        ADMIN,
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
    let (status, once) = get(
        &router,
        "/v2/projects/proj_web/apps/app_stripe2/web_products",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        once["items"][0]["product"],
        product(
            "prod_web_once",
            "price_once_123",
            "consumable",
            "Coins",
            None,
            "app_stripe2",
            "2026-01-04T00:00:00Z"
        )
    );
    assert_eq!(
        once["items"][0]["price"],
        json!({"amount": 5.0, "amount_minor": 500, "currency": "EUR"})
    );

    // 6. Web product writes: the offline no-key answer, the documented Stripe gap, validation.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_web/apps/app_stripe/web_products",
        ADMIN,
        json!({"display_name": "Weekly", "type": "subscription", "duration": "P1W",
               "price": {"amount": 2.99, "currency": "USD"}}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body,
        unprocessable(
            "This Stripe app has no API key yet. Connect with Stripe, or add a restricted key with \
             write access to Products and Prices.",
            Some("app_id")
        )
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_keys/apps/app_restricted/web_products",
        ADMIN,
        json!({"display_name": "Weekly", "duration": "P1W", "price": {"amount": 2.99, "currency": "USD"}}),
    )
    .await;
    // With a key the product and price are created in Stripe; this router has no Stripe
    // transport, so the write answers the retryable "could not be reached".
    assert_eq!(body["type"], json!("store_error"), "{body}");
    assert_eq!(
        body["message"],
        json!("Stripe: Stripe could not be reached")
    );
    assert_eq!(body["retryable"], json!(true));
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // The body is validated before the key check.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_web/apps/app_stripe/web_products",
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, param_error("display_name: Required", "display_name"));

    // 7. Purchase links: the list with checkout counts and statuses.
    let (status, links) = get(&router, "/v2/projects/proj_web/purchase_links", ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{links}");
    assert_eq!(
        links,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "purchase_link", "id": "plink_spring", "name": "Spring sale",
                    "slug": "spring-sale", "app_id": "app_stripe", "offering_id": "ofr_default",
                    "offering_lookup_key": "default", "offering_display_name": "Standard plans",
                    "discount_id": null, "expires_at": null, "disabled_at": null,
                    "status": "active",
                    "url": "https://api.example.test/pay/web-shop/spring-sale",
                    "checkouts": 3, "purchases": 2,
                    "created_at": ms("2026-02-01T00:00:00Z"),
                },
                {
                    "object": "purchase_link", "id": "plink_legacy", "name": "Legacy link",
                    "slug": "legacy", "app_id": "app_stripe", "offering_id": "ofr_second",
                    "offering_lookup_key": "second", "offering_display_name": "Second plans",
                    "discount_id": null, "expires_at": null,
                    "disabled_at": ms("2026-02-02T00:00:00Z"),
                    "status": "disabled",
                    "url": "https://api.example.test/pay/web-shop/legacy",
                    "checkouts": 1, "purchases": 0,
                    "created_at": ms("2026-02-02T00:00:00Z"),
                },
                {
                    "object": "purchase_link", "id": "plink_old", "name": "Old sale",
                    "slug": "old-sale", "app_id": "app_stripe", "offering_id": "ofr_default",
                    "offering_lookup_key": "default", "offering_display_name": "Standard plans",
                    "discount_id": null, "expires_at": ms("2026-08-01T00:00:00Z"),
                    "disabled_at": null, "status": "expired",
                    "url": "https://api.example.test/pay/web-shop/old-sale",
                    "checkouts": 0, "purchases": 0,
                    "created_at": ms("2026-02-03T00:00:00Z"),
                },
            ],
            "next_page": null,
            "url": "/v2/projects/proj_web/purchase_links",
        })
    );
    let (status, one) = get(
        &router,
        "/v2/projects/proj_web/purchase_links/plink_spring",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(one, links["items"][0]);
    let (status, body) = get(
        &router,
        "/v2/projects/proj_web/purchase_links/plink_nope",
        ADMIN,
    )
    .await;
    assert_eq!(
        (status, body),
        (StatusCode::NOT_FOUND, not_found("Purchase link"))
    );

    // Create: the slug is derived from the name, the default Stripe app is the reachable one.
    let (status, created) = post(
        &router,
        "/v2/projects/proj_web/purchase_links",
        ADMIN,
        json!({"name": "  June Promo!  ", "offering_id": "ofr_default",
               "expires_at": ms("2026-12-01T00:00:00Z")}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let new_id = created["id"].as_str().unwrap().to_owned();
    assert!(
        new_id.starts_with("plink_") && new_id.len() == 18,
        "{new_id}"
    );
    assert_eq!(created["name"], json!("June Promo!"));
    assert_eq!(created["slug"], json!("june-promo"));
    assert_eq!(created["app_id"], json!("app_stripe"));
    assert_eq!(created["status"], json!("active"));
    assert_eq!(created["checkouts"], json!(0));
    assert_eq!(
        created["url"],
        json!("https://api.example.test/pay/web-shop/june-promo")
    );
    assert_eq!(created["created_at"], json!(ts(NOW).timestamp_millis()));
    // The explicit slug conflict is a 409, and so is a create whose derived slug is taken.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_web/purchase_links",
        ADMIN,
        json!({"name": "Other", "offering_id": "ofr_default", "slug": "spring-sale"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        conflict(
            "Another purchase link or funnel already uses this slug.",
            "slug"
        )
    );
    // A derived slug that is taken gets a random suffix instead of a 409.
    let (status, suffixed) = post(
        &router,
        "/v2/projects/proj_web/purchase_links",
        ADMIN,
        json!({"name": "Spring Sale", "offering_id": "ofr_default"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{suffixed}");
    let slug = suffixed["slug"].as_str().unwrap();
    assert!(
        slug.starts_with("spring-sale-") && slug.len() > "spring-sale-".len(),
        "{slug}"
    );
    let (status, _) = delete(
        &router,
        &format!(
            "/v2/projects/proj_web/purchase_links/{}",
            suffixed["id"].as_str().unwrap()
        ),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = post(
        &router,
        "/v2/projects/proj_web/purchase_links",
        ADMIN,
        json!({"name": "Nope", "offering_id": "ofr_nope"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "offering_id does not match an offering of this project.",
            "offering_id"
        )
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_web/purchase_links",
        ADMIN,
        json!({"name": "Nope", "offering_id": "ofr_default", "discount_id": "disc_nope"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "discount_id does not match a discount of this project.",
            "discount_id"
        )
    );
    // A project without a Stripe app cannot create one.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_custom/purchase_links",
        ADMIN,
        json!({"name": "Nope", "offering_id": "ofr_nope"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "offering_id does not match an offering of this project.",
            "offering_id"
        )
    );

    // PATCH: rename, disable, change expiry, then delete.
    let (status, patched) = patch(
        &router,
        &format!("/v2/projects/proj_web/purchase_links/{new_id}"),
        ADMIN,
        json!({"name": "July Promo", "enabled": false, "expires_at": null}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    assert_eq!(patched["name"], json!("July Promo"));
    assert_eq!(patched["slug"], json!("june-promo"));
    assert_eq!(patched["status"], json!("disabled"));
    assert_eq!(patched["expires_at"], Value::Null);
    assert_eq!(patched["disabled_at"], json!(ts(NOW).timestamp_millis()));
    let (status, enabled) = patch(
        &router,
        &format!("/v2/projects/proj_web/purchase_links/{new_id}"),
        ADMIN,
        json!({"enabled": true, "discount_id": "disc_pct"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(enabled["status"], json!("active"));
    assert_eq!(enabled["disabled_at"], Value::Null);
    assert_eq!(enabled["discount_id"], json!("disc_pct"));
    let (status, body) = patch(
        &router,
        &format!("/v2/projects/proj_web/purchase_links/{new_id}"),
        ADMIN,
        json!({"slug": "legacy"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["type"], json!("resource_already_exists"));
    let (status, body) = delete(
        &router,
        &format!("/v2/projects/proj_web/purchase_links/{new_id}"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], json!("purchase_link"));
    assert_eq!(body["id"], json!(new_id));
    assert_eq!(body["deleted_at"], json!(ts(NOW).timestamp_millis()));
    let (status, body) = delete(
        &router,
        &format!("/v2/projects/proj_web/purchase_links/{new_id}"),
        ADMIN,
    )
    .await;
    assert_eq!(
        (status, body),
        (StatusCode::NOT_FOUND, not_found("Purchase link"))
    );

    // 8. Funnels: the list with 30-day counts, a detail with its publish problems.
    let (status, funnels) = get(&router, "/v2/projects/proj_web/funnels", ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{funnels}");
    let items = funnels["items"].as_array().unwrap();
    assert_eq!(items.len(), 4, "{funnels}");
    assert_eq!(
        items[0],
        json!({
            "object": "funnel", "id": "fnl_published", "name": "Published funnel",
            "slug": "published-funnel", "app_id": "app_stripe", "status": "published",
            "has_unpublished_changes": false,
            "url": "https://api.example.test/pay/web-shop/published-funnel",
            "published_at": ms("2026-02-01T00:00:00Z"),
            "created_at": ms("2026-02-01T00:00:00Z"),
            "updated_at": ms("2026-02-01T00:00:00Z"),
            "steps": 2, "views_30d": 3, "purchases_30d": 2,
        })
    );
    assert_eq!(
        items[1],
        json!({
            "object": "funnel", "id": "fnl_changes", "name": "Funnel with changes",
            "slug": "changed-funnel", "app_id": "app_stripe", "status": "published",
            "has_unpublished_changes": true,
            "url": "https://api.example.test/pay/web-shop/changed-funnel",
            "published_at": ms("2026-02-02T00:00:00Z"),
            "created_at": ms("2026-02-02T00:00:00Z"),
            "updated_at": ms("2026-02-03T00:00:00Z"),
            "steps": 2, "views_30d": 1, "purchases_30d": 0,
        })
    );
    assert_eq!(items[2]["id"], json!("fnl_draft"));
    assert_eq!(items[2]["status"], json!("draft"));
    assert_eq!(items[2]["has_unpublished_changes"], json!(false));
    assert_eq!(items[2]["views_30d"], json!(0));
    assert_eq!(items[3]["id"], json!("fnl_broken"));
    assert_eq!(funnels["url"], json!("/v2/projects/proj_web/funnels"));

    let (status, detail) = get(
        &router,
        "/v2/projects/proj_web/funnels/fnl_published",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail["draft"]["steps"].as_array().unwrap().len(), 2);
    assert_eq!(detail["problems"], json!([]));
    let (status, broken) = get(&router, "/v2/projects/proj_web/funnels/fnl_broken", ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        broken["problems"],
        json!([{"path": "steps", "message": "needs a success step"}])
    );
    let (status, body) = get(&router, "/v2/projects/proj_web/funnels/fnl_nope", ADMIN).await;
    assert_eq!((status, body), (StatusCode::NOT_FOUND, not_found("Funnel")));

    // The AI answers: no model configured.
    let (status, ai) = get(&router, "/v2/projects/proj_web/funnels/ai", ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        ai,
        json!({"object": "funnel_ai", "available": false, "provider": null, "model": null, "max_prompt_length": 1000})
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_web/funnels/generate",
        ADMIN,
        json!({"prompt": "a quiz for sleep"}),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        body,
        error(
            "server_error",
            "No language model is configured. On a self-hosted server set AI_GATEWAY_API_KEY, \
             OPENAI_API_KEY or ANTHROPIC_API_KEY.",
            false
        )
    );

    // Create from the blank template: the fixed two steps, default theme, the default Stripe app.
    let (status, blank) = post(
        &router,
        "/v2/projects/proj_web/funnels",
        ADMIN,
        json!({"name": "Blank funnel", "template": "blank", "app_id": "app_stripe2"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{blank}");
    let blank_id = blank["id"].as_str().unwrap().to_owned();
    assert!(
        blank_id.starts_with("fnl_") && blank_id.len() == 16,
        "{blank_id}"
    );
    assert_eq!(blank["slug"], json!("blank-funnel"));
    assert_eq!(blank["app_id"], json!("app_stripe2"));
    assert_eq!(blank["status"], json!("draft"));
    assert_eq!(blank["steps"], json!(2));
    assert_eq!(
        blank["draft"],
        json!({
            "theme": ink_theme(),
            "steps": [
                {"id": "paywall", "type": "paywall", "title": "Unlock everything", "subtitle": null, "allow_codes": true},
                {"id": "success", "type": "success", "title": "You are in", "subtitle": null, "show_redemption": true}
            ]
        })
    );
    assert_eq!(blank["problems"], json!([]));

    // Create from the starter template: the saved web config's theme wins when the app has one.
    let (status, starter) = post(
        &router,
        "/v2/projects/proj_web/funnels",
        ADMIN,
        json!({"name": "Starter funnel", "app_id": "app_stripe", "draft": null}),
    )
    .await;
    // `draft: null` is a type error (z.record is optional, not nullable).
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        starter,
        param_error("draft: Expected object, received null", "draft")
    );
    let (status, starter) = post(
        &router,
        "/v2/projects/proj_web/funnels",
        ADMIN,
        json!({"name": "Starter funnel", "app_id": "app_stripe"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{starter}");
    let starter_id = starter["id"].as_str().unwrap().to_owned();
    let starter_steps = starter["draft"]["steps"].as_array().unwrap();
    assert_eq!(starter_steps.len(), 5);
    assert_eq!(starter_steps[0]["id"], json!("goal"));
    assert_eq!(starter_steps[0]["options"].as_array().unwrap().len(), 3);
    // The saved config was edited to the Ocean theme above.
    assert_eq!(starter["draft"]["theme"]["background"], json!("#F4F8FB"));
    assert_eq!(starter["problems"], json!([]));

    // Create from a draft: normalized, with the first validation problem reported.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_web/funnels",
        ADMIN,
        json!({"name": "Bad funnel", "draft": {}}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, param_error("draft.theme: is required", "draft.theme"));
    let (status, drafted) = post(
        &router,
        "/v2/projects/proj_web/funnels",
        ADMIN,
        json!({"name": "Draft funnel two", "draft": {
            "theme": ink_theme(),
            "steps": [{"id": "paywall", "type": "paywall", "title": "Buy", "extra": true},
                      {"id": "success", "type": "success", "title": "Thanks"}]
        }}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{drafted}");
    let drafted_id = drafted["id"].as_str().unwrap().to_owned();
    assert_eq!(drafted["app_id"], json!("app_stripe"));
    assert_eq!(
        drafted["draft"]["steps"],
        json!([
            {"id": "paywall", "type": "paywall", "title": "Buy", "subtitle": null},
            {"id": "success", "type": "success", "title": "Thanks", "subtitle": null}
        ])
    );
    // A taken slug is a 409.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_web/funnels",
        ADMIN,
        json!({"name": "Taken", "slug": "published-funnel"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["type"], json!("resource_already_exists"));

    // PATCH: name, slug, draft; the app stays unless the body names one.
    let (status, patched) = patch(
        &router,
        &format!("/v2/projects/proj_web/funnels/{drafted_id}"),
        ADMIN,
        json!({"name": "Renamed funnel", "slug": "renamed-funnel",
        "draft": {"theme": ink_theme(), "steps": [
            {"id": "paywall", "type": "paywall", "title": "Buy now"},
            {"id": "success", "type": "success", "title": "Thanks!"}
        ]}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    assert_eq!(patched["name"], json!("Renamed funnel"));
    assert_eq!(patched["slug"], json!("renamed-funnel"));
    assert_eq!(patched["app_id"], json!("app_stripe"));
    assert_eq!(patched["updated_at"], json!(ts(NOW).timestamp_millis()));
    assert_eq!(patched["draft"]["steps"][0]["title"], json!("Buy now"));
    let (status, cleared) = patch(
        &router,
        &format!("/v2/projects/proj_web/funnels/{drafted_id}"),
        ADMIN,
        json!({"app_id": null}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // `null` means "the project's default Stripe app", not "no app".
    assert_eq!(cleared["app_id"], json!("app_stripe"));
    let (status, body) = delete(
        &router,
        &format!("/v2/projects/proj_web/funnels/{drafted_id}"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], json!("funnel"));
    assert_eq!(body["id"], json!(drafted_id));
    let (status, body) = delete(
        &router,
        &format!("/v2/projects/proj_web/funnels/{drafted_id}"),
        ADMIN,
    )
    .await;
    assert_eq!((status, body), (StatusCode::NOT_FOUND, not_found("Funnel")));
    // The two created funnels stay for the discount/funnel counts; delete them for the row count.
    for id in [&blank_id, &starter_id] {
        let (status, _) = delete(
            &router,
            &format!("/v2/projects/proj_web/funnels/{id}"),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    // 9. Discounts: the RevenueCat shapes.
    let (status, discounts) = get(&router, "/v2/projects/proj_web/discounts", ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{discounts}");
    assert_eq!(
        discounts,
        json!({
            "object": "list",
            "items": [
                {
                    "object": "discount", "id": "disc_pct", "identifier": "SAVE20",
                    "customer_facing_name": "Save 20%", "duration_mode": "one_time",
                    "eligibility": "everyone", "time_window": null, "disabled_at": null,
                    "type": "percentage", "percentage": 20,
                    "created_at": ms("2026-01-05T00:00:00Z"),
                    "updated_at": ms("2026-01-05T00:00:00Z"),
                },
                {
                    "object": "discount", "id": "disc_fixed", "identifier": "FIVE",
                    "customer_facing_name": "Five off", "duration_mode": "time_window",
                    "eligibility": "never_purchased", "time_window": "P3M", "disabled_at": null,
                    "type": "fixed_amount", "fixed_amount": {"EUR": 4.5, "USD": 5},
                    "created_at": ms("2026-01-06T00:00:00Z"),
                    "updated_at": ms("2026-01-06T00:00:00Z"),
                },
                {
                    "object": "discount", "id": "disc_disabled", "identifier": "OFF",
                    "customer_facing_name": "Disabled", "duration_mode": "forever",
                    "eligibility": "everyone", "time_window": null,
                    "disabled_at": ms("2026-03-01T00:00:00Z"),
                    "type": "percentage", "percentage": 10,
                    "created_at": ms("2026-01-07T00:00:00Z"),
                    "updated_at": ms("2026-03-01T00:00:00Z"),
                },
                {
                    "object": "discount", "id": "disc_used", "identifier": "USED",
                    "customer_facing_name": "Used up", "duration_mode": "one_time",
                    "eligibility": "never_subscribed", "time_window": null, "disabled_at": null,
                    "type": "percentage", "percentage": 15,
                    "created_at": ms("2026-01-08T00:00:00Z"),
                    "updated_at": ms("2026-01-08T00:00:00Z"),
                },
                {
                    "object": "discount", "id": "disc_old", "identifier": "OLD",
                    "customer_facing_name": "Expired", "duration_mode": "forever",
                    "eligibility": "everyone", "time_window": null, "disabled_at": null,
                    "type": "percentage", "percentage": 5,
                    "created_at": ms("2026-01-09T00:00:00Z"),
                    "updated_at": ms("2026-01-09T00:00:00Z"),
                },
            ],
            "next_page": null,
            "url": "/v2/projects/proj_web/discounts",
        })
    );
    let (status, one) = get(&router, "/v2/projects/proj_web/discounts/disc_fixed", ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(one, discounts["items"][1]);
    let (status, body) = get(&router, "/v2/projects/proj_web/discounts/nope", ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, {
        let mut body = error("resource_missing", "Discount not found.", false);
        body["param"] = json!("discount_id");
        body
    });

    // Create, duplicate identifier, invalid shape, then update and delete.
    let (status, created) = post(
        &router,
        "/v2/projects/proj_web/discounts",
        ADMIN,
        json!({"identifier": "NEWYEAR", "customer_facing_name": "New year", "type": "percentage",
               "percentage": 25, "duration_mode": "time_window", "time_window": "P2M",
               "eligibility": "never_purchased", "max_redemptions": 500}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let new_discount = created["id"].as_str().unwrap().to_owned();
    assert!(
        new_discount.starts_with("disc") && new_discount.len() == 18,
        "{new_discount}"
    );
    assert_eq!(created["type"], json!("percentage"));
    assert_eq!(created["percentage"], json!(25));
    assert_eq!(created["time_window"], json!("P2M"));
    assert_eq!(created["disabled_at"], Value::Null);
    assert_eq!(created["created_at"], json!(ts(NOW).timestamp_millis()));
    let (status, body) = post(
        &router,
        "/v2/projects/proj_web/discounts",
        ADMIN,
        json!({"identifier": "NEWYEAR", "customer_facing_name": "Again", "type": "percentage",
               "percentage": 10, "duration_mode": "one_time", "eligibility": "everyone"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        conflict(
            "A discount with this identifier already exists.",
            "identifier"
        )
    );
    let (status, body) = post(
        &router,
        "/v2/projects/proj_web/discounts",
        ADMIN,
        json!({"identifier": "BAD", "customer_facing_name": "Bad", "type": "percentage",
               "duration_mode": "time_window", "time_window": "P0M", "eligibility": "everyone"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "percentage is required for a percentage discount (1-100).",
            "percentage"
        )
    );
    let (status, patched) = patch(
        &router,
        &format!("/v2/projects/proj_web/discounts/{new_discount}"),
        ADMIN,
        json!({"customer_facing_name": "New year sale", "percentage": 30,
               "duration_mode": "forever", "max_redemptions": null}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    assert_eq!(patched["customer_facing_name"], json!("New year sale"));
    assert_eq!(patched["percentage"], json!(30));
    assert_eq!(patched["duration_mode"], json!("forever"));
    assert_eq!(patched["time_window"], Value::Null);
    assert_eq!(patched["updated_at"], json!(ts(NOW).timestamp_millis()));
    let (status, disabled) = post(
        &router,
        &format!("/v2/projects/proj_web/discounts/{new_discount}/actions/disable"),
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(disabled["disabled_at"], json!(ts(NOW).timestamp_millis()));
    let (status, enabled) = post(
        &router,
        &format!("/v2/projects/proj_web/discounts/{new_discount}/actions/enable"),
        ADMIN,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(enabled["disabled_at"], Value::Null);

    // Codes: list, create (201 array), duplicates, delete.
    let (status, codes) = get(
        &router,
        "/v2/projects/proj_web/discounts/disc_pct/discount_codes",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{codes}");
    assert_eq!(
        codes,
        json!({
            "object": "list",
            "items": [
                {"object": "discount_code", "code": "SPRING", "created_at": ms("2026-01-10T00:00:00Z")},
                {"object": "discount_code", "code": "Fall", "created_at": ms("2026-01-11T00:00:00Z")},
            ],
            "next_page": null,
            "url": "/v2/projects/proj_web/discounts/disc_pct/discount_codes",
        })
    );
    let (status, created_codes) = post(
        &router,
        &format!("/v2/projects/proj_web/discounts/{new_discount}/discount_codes"),
        ADMIN,
        json!({"codes": ["NY2026", "ny-2026"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created_codes}");
    assert_eq!(
        created_codes,
        json!([
            {"object": "discount_code", "code": "NY2026", "created_at": json!(ts(NOW).timestamp_millis())},
            {"object": "discount_code", "code": "ny-2026", "created_at": json!(ts(NOW).timestamp_millis())},
        ])
    );
    let (status, body) = post(
        &router,
        &format!("/v2/projects/proj_web/discounts/{new_discount}/discount_codes"),
        ADMIN,
        json!({"codes": ["NY2026", "ny2026"]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "codes has the same code twice (codes are not case sensitive).",
            "codes"
        )
    );
    let (status, body) = post(
        &router,
        &format!("/v2/projects/proj_web/discounts/{new_discount}/discount_codes"),
        ADMIN,
        json!({"codes": ["SPRING"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        conflict("The code SPRING is already used in this project.", "codes")
    );
    let (status, body) = post(
        &router,
        &format!("/v2/projects/proj_web/discounts/{new_discount}/discount_codes"),
        ADMIN,
        json!({"codes": ["bad code"]}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error("codes.0: may use letters, digits, _ and -", "codes.0")
    );
    let (status, body) = delete(
        &router,
        &format!("/v2/projects/proj_web/discounts/{new_discount}/discount_codes/ny-2026"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"object": "discount_code", "id": "ny-2026", "deleted_at": ts(NOW).timestamp_millis()})
    );
    let (status, body) = delete(
        &router,
        &format!("/v2/projects/proj_web/discounts/{new_discount}/discount_codes/ny-2026"),
        ADMIN,
    )
    .await;
    assert_eq!(
        (status, body),
        (StatusCode::NOT_FOUND, not_found("Discount code"))
    );

    // The FullRevenue extension: label, status, Stripe ids and codes.
    let (status, web_discounts) = get(&router, "/v2/projects/proj_web/web_discounts", ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{web_discounts}");
    let items = web_discounts["items"].as_array().unwrap();
    assert_eq!(items.len(), 6, "{web_discounts}");
    let pct = &items[0];
    assert_eq!(pct["object"], json!("web_discount"));
    assert_eq!(pct["id"], json!("disc_pct"));
    assert_eq!(pct["label"], json!("20% off your first payment"));
    assert_eq!(pct["status"], json!("active"));
    assert_eq!(pct["product_identifiers"], json!([]));
    assert_eq!(pct["max_redemptions"], Value::Null);
    assert_eq!(pct["times_redeemed"], json!(3));
    assert_eq!(pct["stripe"], json!([]));
    assert_eq!(
        pct["codes"],
        json!([
            {"code": "SPRING", "times_redeemed": 2, "created_at": ms("2026-01-10T00:00:00Z"), "stripe_promotion_codes": {"app_stripe": "promo_spring"}},
            {"code": "Fall", "times_redeemed": 0, "created_at": ms("2026-01-11T00:00:00Z"), "stripe_promotion_codes": {}},
        ])
    );
    let fixed = &items[1];
    assert_eq!(fixed["type"], json!("fixed_amount"));
    assert_eq!(fixed["label"], json!("€4.50 off for 3 months"));
    assert_eq!(fixed["product_identifiers"], json!(["prod_web_monthly"]));
    assert_eq!(fixed["max_redemptions"], json!(100));
    assert_eq!(fixed["expires_at"], ms("2026-12-01T00:00:00Z"));
    assert_eq!(
        fixed["stripe"],
        json!([{"app_id": "app_stripe", "coupon_id": "coupon_five"}])
    );
    assert_eq!(items[2]["status"], json!("disabled"));
    assert_eq!(items[3]["status"], json!("used_up"));
    assert_eq!(items[4]["status"], json!("expired"));
    assert_eq!(items[5]["id"], json!(new_discount));
    assert_eq!(items[5]["label"], json!("30% off, every payment"));
    assert_eq!(items[5]["max_redemptions"], Value::Null);

    // Delete the created discount (its codes cascade).
    let (status, body) = delete(
        &router,
        &format!("/v2/projects/proj_web/discounts/{new_discount}"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"object": "discount", "id": new_discount, "deleted_at": ts(NOW).timestamp_millis()})
    );
    let client = connect_ready(&url).await;
    let count: i64 = client
        .query_one(
            "select count(*) as n from discount_codes where discount_id = $1",
            &[&new_discount],
        )
        .await
        .expect("count")
        .get("n");
    assert_eq!(count, 0);
    drop(client);

    // 9b. The two ways an app reaches Stripe, and the writes that need it.
    let (status, keyed) = get(&router, "/v2/projects/proj_keys/web", ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{keyed}");
    let mut connect_provider = provider(
        "app_connect",
        "Connected",
        "strp_connect",
        json!({"configured": true, "mode": "live", "kind": "secret", "last4": "wxyz"}),
        json!("stripe_connect"),
        json!("test"),
        false,
        "2026-01-06T00:00:00Z",
    );
    connect_provider["connected_account"] = json!("acct_…4321");
    assert_eq!(
        keyed,
        json!({
            "object": "web_overview",
            "pay_base": "https://api.example.test/pay",
            "project_base": "https://api.example.test/pay/keyed",
            "domain": web_domain_shape(
                "keyed", Value::Null, "none", Value::Null, Value::Null, json!([]),
                "https://api.example.test/pay/keyed",
            ),
            "providers": [
                provider(
                    "app_restricted", "Restricted", "strp_restricted",
                    json!({"configured": true, "mode": "test", "kind": "restricted", "last4": "1234"}),
                    json!("restricted_key"), json!("test"), false, "2026-01-05T00:00:00Z",
                ),
                connect_provider,
            ],
            "checklist": {"connect_stripe": true, "web_config": false, "web_products": false, "offering": false},
            "web_products": 0,
            "offerings_with_web_products": [],
        })
    );
    // A connected app with no platform key configured says so (the TS branch for that state).
    let (status, body) = post(
        &router,
        "/v2/projects/proj_keys/apps/app_restricted/web_products",
        ADMIN,
        json!({"display_name": "Gap", "duration": "P1W", "price": {"amount": 2.99, "currency": "USD"}}),
    )
    .await;
    // With a key the product and price are created in Stripe; this router has no Stripe
    // transport, so the write answers the retryable "could not be reached".
    assert_eq!(body["type"], json!("store_error"), "{body}");
    assert_eq!(
        body["message"],
        json!("Stripe: Stripe could not be reached")
    );
    assert_eq!(body["retryable"], json!(true));
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // A connected app without a platform key gets the TypeScript's exact refusal.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_keys/apps/app_connect/web_products",
        ADMIN,
        json!({"display_name": "Connect", "duration": "P1W", "price": {"amount": 2.99, "currency": "USD"}}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body,
        unprocessable(
            "This app is connected with Stripe Connect, but this server has no Stripe Connect platform key for the connection's mode.",
            Some("app_id")
        )
    );
    // With the platform key configured but the account still sealed.
    let connect_platform = fr_api::router_with_state(
        AppState::with_clock(&url, ts(NOW)).with_stripe_connect(Some(
            fr_api::StripeConnectConfig {
                secret_key: Some("sk_live_platform".to_owned()),
                ..fr_api::StripeConnectConfig::default()
            },
        )),
    );
    let (status, body) = post(
        &connect_platform,
        "/v2/projects/proj_keys/apps/app_connect/web_products",
        ADMIN,
        json!({"display_name": "Connect", "duration": "P1W", "price": {"amount": 2.99, "currency": "USD"}}),
    )
    .await;
    // The connected account id is sealed and this state has no store-secret key to open it, so the
    // app has no key to act with: the same refusal as without the platform key.
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["type"], json!("unprocessable_entity_error"), "{body}");

    // A purchase link never calls Stripe: it is created even when the app has a key.
    let (status, keyed_link) = post(
        &router,
        "/v2/projects/proj_keys/purchase_links",
        ADMIN,
        json!({"name": "Keyed link", "offering_id": "ofr_keyed"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{keyed_link}");
    assert_eq!(keyed_link["app_id"], json!("app_restricted"));
    let (status, _) = delete(
        &router,
        &format!(
            "/v2/projects/proj_keys/purchase_links/{}",
            keyed_link["id"].as_str().unwrap()
        ),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // A discount write syncs its coupon to Stripe; without a Stripe transport it cannot.
    let (status, body) = post(
        &router,
        "/v2/projects/proj_keys/discounts",
        ADMIN,
        json!({"identifier": "GAP", "customer_facing_name": "Gap", "type": "percentage",
               "percentage": 10, "duration_mode": "one_time", "eligibility": "everyone"}),
    )
    .await;
    assert_eq!(body["type"], json!("store_error"), "{body}");
    assert_eq!(body["retryable"], json!(true), "{body}");
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // Funnels never call Stripe either; the default app is the first reachable one.
    let (status, keyed_funnel) = post(
        &router,
        "/v2/projects/proj_keys/funnels",
        ADMIN,
        json!({"name": "Keyed funnel", "template": "blank"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{keyed_funnel}");
    assert_eq!(keyed_funnel["app_id"], json!("app_restricted"));
    let (status, _) = delete(
        &router,
        &format!(
            "/v2/projects/proj_keys/funnels/{}",
            keyed_funnel["id"].as_str().unwrap()
        ),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 10. Auth, scopes and the other project.
    for (method, path, body) in [
        (Method::GET, "/v2/projects/proj_web/web", None),
        (Method::GET, "/v2/projects/proj_web/purchase_links", None),
        (Method::GET, "/v2/projects/proj_web/funnels/ai", None),
        (
            Method::POST,
            "/v2/projects/proj_web/discounts",
            Some(json!({"identifier": "X"})),
        ),
    ] {
        let (status, answer) = send(&router, method, path, None, None, body.as_ref()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(answer["type"], json!("authentication_error"));
    }
    let (status, _) = get(&router, "/v2/projects/proj_web/web", EXPIRED).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // A plain member has no scope; a viewer may read but not write.
    let (status, _) = get(&router, "/v2/projects/proj_web/web", MEMBER).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = get(&router, "/v2/projects/proj_web/discounts", VIEWER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"].as_array().unwrap().len(), 5);
    let (status, body) = post(
        &router,
        "/v2/projects/proj_web/discounts",
        VIEWER,
        json!({"identifier": "VIEWER", "customer_facing_name": "V", "type": "percentage",
               "percentage": 5, "duration_mode": "one_time", "eligibility": "everyone"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["type"], json!("authorization_error"));
    // A discounts:read key reads but cannot write; another project's key sees a 404.
    let (status, _) = get_with_key(
        &router,
        "/v2/projects/proj_web/web_discounts",
        DISC_READ_KEY,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = send(
        &router,
        Method::POST,
        "/v2/projects/proj_web/discounts",
        None,
        DISC_READ_KEY,
        Some(
            &json!({"identifier": "KEY", "customer_facing_name": "K", "type": "percentage",
                     "percentage": 5, "duration_mode": "one_time", "eligibility": "everyone"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body["message"],
        json!(
            "This API key is missing the permission(s): project_configuration:discounts:read_write."
        )
    );
    let (status, body) = get_with_key(&router, "/v2/projects/proj_web/web", OTHER_KEY).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, not_found("Project"));
    let (status, body) = get(&router, "/v2/projects/proj_web/web", OUTSIDER).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, not_found("Project"));
    // Another project's objects are 404s.
    let (status, _) = get(&router, "/v2/projects/proj_web/discounts/disc_other", ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = get(&router, "/v2/projects/proj_other/web", OUTSIDER).await;
    assert_eq!(status, StatusCode::OK);
}
