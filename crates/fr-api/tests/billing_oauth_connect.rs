#![recursion_limit = "512"]
#![allow(dead_code)]

//! FullRevenue Cloud billing, Stripe Connect, the OAuth authorization server, the Auth token routes
//! and the remaining v2 stragglers (metrics revenue, invoices, the integrations exports alias),
//! against a real database and a fake Stripe.
//!
//! The fake implements [`fr_api::StripeGateway`], so every request is recorded and answered like
//! Stripe: customers, Checkout Sessions, the Billing Portal, subscriptions (active), the meter,
//! Connect accounts and Account Links, and the Connect OAuth token exchange.
//!
//! What it proves: the exact billing bodies and flags, self-hosted 404s, 401/403/409/400 answers,
//! checkout/portal/meter/webhook, Connect start/finish/disconnect (single-use state, nonce, sealed
//! `acct_`), OAuth registration/consent/token (PKCE, single-use code, permissions), revenue metrics,
//! invoices, the exports alias and the Auth refresh/revoke rotation with reuse detection.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};

use fr_api::{
    SsoFuture, SsoHttpRequest, SsoHttpResponse, SsoTransport, StripeFuture, StripeGateway,
};
use fr_stores::stripe::{StripeMethod, StripeRequest, StripeResponse};
use tower::ServiceExt;

use fr_api::AppState;
use fr_db::Client;

use fr_db::Executor;

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";

const SEED: &str = include_str!("sqlite/billing_oauth_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn ms(value: &str) -> i64 {
    ts(value).timestamp_millis()
}

// ---- HTTP helpers ---------------------------------------------------------------------------

/// One request; a body is sent as JSON. Returns the status and the decoded JSON document.
async fn call(
    router: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<&Value>,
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
            Body::from(serde_json::to_vec(body).unwrap())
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
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, parsed)
}

async fn get(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    call(router, Method::GET, path, cookie, None, None).await
}

async fn get_with_key(router: &Router, path: &str, key: &str) -> (StatusCode, Value) {
    call(
        router,
        Method::GET,
        path,
        None,
        Some(&format!("Bearer {key}")),
        None,
    )
    .await
}

async fn post(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    call(router, Method::POST, path, cookie, None, Some(&body)).await
}

async fn post_raw(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: &str,
) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(path)
                .header(http::header::CONTENT_TYPE, "application/json")
                .header(http::header::COOKIE, cookie.unwrap_or(""))
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).expect("JSON body"))
}

async fn delete(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    call(router, Method::DELETE, path, cookie, None, None).await
}
// ---- The fake Stripe ------------------------------------------------------------------------

use fr_test_support::{TestDb as TestDatabase, connect_ready};
use std::collections::HashMap;
use std::sync::Mutex;

struct FakeStripe {
    requests: Mutex<Vec<StripeRequest>>,
    subscriptions: Mutex<Value>,
}

impl FakeStripe {
    fn new() -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            subscriptions: Mutex::new(json!({
                "data": [{
                    "id": "sub_1",
                    "status": "active",
                    "created": 1,
                    "cancel_at_period_end": false,
                    "items": {"data": [{"current_period_end": 1_790_000_000}]},
                    "latest_invoice": "in_1",
                }],
                "has_more": false,
            })),
        }
    }

    fn requests(&self) -> Vec<StripeRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn posts(&self, path: &str) -> Vec<StripeRequest> {
        self.requests()
            .into_iter()
            .filter(|request| request.method == StripeMethod::Post && request.url.contains(path))
            .collect()
    }
}

impl StripeGateway for FakeStripe {
    fn send<'a>(&'a self, request: StripeRequest) -> StripeFuture<'a> {
        self.requests.lock().unwrap().push(request.clone());
        let subscriptions = self.subscriptions.lock().unwrap().clone();
        Box::pin(async move {
            let url = request.url.clone();
            let path = url
                .strip_prefix("https://api.stripe.com")
                .unwrap_or(&url)
                .split('?')
                .next()
                .unwrap_or("")
                .to_owned();
            let answer = if request.method == StripeMethod::Post && path == "/v1/customers" {
                json!({"id": "cus_1", "object": "customer"})
            } else if request.method == StripeMethod::Post && path == "/v1/checkout/sessions" {
                json!({"id": "cs_1", "url": "https://checkout.stripe.com/c/pay/cs_1"})
            } else if request.method == StripeMethod::Post && path == "/v1/billing_portal/sessions"
            {
                json!({"id": "bps_1", "url": "https://billing.stripe.com/p/session"})
            } else if request.method == StripeMethod::Post && path == "/v1/billing/meter_events" {
                json!({"id": "mtr_1"})
            } else if request.method == StripeMethod::Get && path == "/v1/subscriptions" {
                subscriptions.clone()
            } else if request.method == StripeMethod::Get && path == "/v1/checkout/sessions" {
                json!({"data": []})
            } else if request.method == StripeMethod::Get && path.starts_with("/v1/invoices/") {
                json!({
                    "id": path.rsplit('/').next().unwrap_or("in_1"),
                    "status": "paid",
                    "amount_due": 5000,
                    "amount_paid": 5000,
                    "currency": "usd",
                    "created": 1_788_264_000,
                    "period_start": 1_788_000_000,
                    "period_end": 1_790_000_000,
                    "hosted_invoice_url": "https://invoice.stripe.com/i/1",
                    "invoice_pdf": "https://invoice.stripe.com/i/1.pdf",
                })
            } else if request.method == StripeMethod::Get && path.starts_with("/v1/accounts/") {
                json!({"id": "acct_x", "charges_enabled": true, "details_submitted": true})
            } else if request.method == StripeMethod::Post && path == "/v1/accounts" {
                json!({"id": "acct_NEW1234"})
            } else if request.method == StripeMethod::Post && path == "/v1/account_links" {
                json!({"url": "https://connect.stripe.com/setup/onboarding"})
            } else if request.method == StripeMethod::Post
                && url == "https://connect.stripe.com/oauth/token"
            {
                json!({"stripe_user_id": "acct_OAUTH1234", "livemode": false})
            } else {
                json!({})
            };
            Ok(StripeResponse::json(200, answer.to_string()))
        })
    }
}

/// A fake identity-provider/metadata transport: it records every URL and answers one document.
struct FakeSso {
    calls: Mutex<Vec<String>>,
    body: Value,
}

impl FakeSso {
    fn new(body: Value) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            body,
        }
    }

    fn calls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl SsoTransport for FakeSso {
    fn send<'a>(&'a self, request: SsoHttpRequest) -> SsoFuture<'a> {
        self.calls.lock().unwrap().push(request.url.clone());
        let body = self.body.clone();
        Box::pin(async move { Ok(SsoHttpResponse::json(200, &body)) })
    }
}

const KEY_A: &str = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";
const SIGNING_KEY: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";

fn cloud_state(url: &str, fake: std::sync::Arc<FakeStripe>) -> AppState {
    let vars: HashMap<String, String> = HashMap::from([
        ("FULLREVENUE_EDITION".to_owned(), "cloud".to_owned()),
        (
            "FULLREVENUE_PUBLIC_URL".to_owned(),
            "http://localhost:8787".to_owned(),
        ),
        ("FULLREVENUE_ENCRYPTION_KEY".to_owned(), KEY_A.to_owned()),
        ("FULLREVENUE_SIGNING_KEY".to_owned(), SIGNING_KEY.to_owned()),
        (
            "FULLREVENUE_BILLING_STRIPE_SECRET_KEY".to_owned(),
            "sk_test_billing".to_owned(),
        ),
        (
            "FULLREVENUE_BILLING_STRIPE_WEBHOOK_SECRET".to_owned(),
            "whsec_billing".to_owned(),
        ),
        (
            "FULLREVENUE_BILLING_PRICE_PRO".to_owned(),
            "price_pro".to_owned(),
        ),
        ("FULLREVENUE_BILLING_LIVE".to_owned(), "true".to_owned()),
        (
            "FULLREVENUE_STRIPE_CONNECT_CLIENT_ID".to_owned(),
            "ca_platform".to_owned(),
        ),
        (
            "FULLREVENUE_STRIPE_CONNECT_SECRET_KEY".to_owned(),
            "sk_live_platform".to_owned(),
        ),
        (
            "FULLREVENUE_STRIPE_CONNECT_TEST_SECRET_KEY".to_owned(),
            "sk_test_platform".to_owned(),
        ),
        (
            "FULLREVENUE_STRIPE_CONNECT_WEBHOOK_SECRET".to_owned(),
            "whsec_connect".to_owned(),
        ),
    ]);
    AppState::from_vars(
        &|name| vars.get(name).cloned(),
        Some(url.to_owned()),
        || ts(NOW),
    )
    .expect("a valid signing key")
    .with_stripe_gateway(fake)
}

fn cookie(session: &str) -> String {
    format!("fr_session={session}")
}

async fn raw(
    router: &Router,
    method: Method,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> (StatusCode, http::HeaderMap, String) {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = router
        .clone()
        .oneshot(
            request
                .body(Body::from(body.unwrap_or("").to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

fn form(pairs: &[(&str, String)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in pairs {
        serializer.append_pair(name, value);
    }
    serializer.finish()
}

async fn scalar(client: &Client, sql: &str, value: Option<&str>) -> i64 {
    let row = match value {
        Some(value) => client.query_one(sql, &[&value]).await,
        None => client.query_one(sql, &[]).await,
    };
    row.expect("scalar").get(0)
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn billing_connect_oauth_and_the_stragglers_match_the_typescript() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;

    let fake = std::sync::Arc::new(FakeStripe::new());
    let router = fr_api::router_with_state(cloud_state(&url, fake.clone()));
    let local = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // ---- 0. Self-hosted servers have no billing (404), Cloud requires a session (401). --------
    let (status, body) = get(&local, "/v2/billing", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["type"], "resource_missing");
    assert_eq!(body["message"], "Billing is only on FullRevenue Cloud.");

    let (status, body) = get(&router, "/v2/billing", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["message"], "Sign in to see billing.");

    // Cloud without FullRevenue's Stripe: the page says why, checkout and the webhook are 503.
    let bare_vars: HashMap<String, String> = HashMap::from([
        ("FULLREVENUE_EDITION".to_owned(), "cloud".to_owned()),
        ("FULLREVENUE_SIGNING_KEY".to_owned(), SIGNING_KEY.to_owned()),
    ]);
    let bare = fr_api::router_with_state(
        AppState::from_vars(
            &|name| bare_vars.get(name).cloned(),
            Some(url.clone()),
            || ts(NOW),
        )
        .expect("a valid signing key"),
    );
    let (status, body) = get(&bare, "/v2/billing", Some(&cookie("sess_billing"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["stripe_ready"], false);
    assert_eq!(
        body["stripe_problem"],
        "Billing is not set up on this server yet (no Stripe key)."
    );
    assert_eq!(body["gate"]["stage"], "off", "no Stripe, no gate");
    let (status, _) = post(
        &bare,
        "/v2/billing/checkout",
        Some(&cookie("sess_checkout")),
        json!({"plan": "pro"}),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let (status, _, body) = raw(
        &bare,
        Method::POST,
        "/v2/billing/stripe/webhook",
        &[("content-type", "application/json")],
        Some("{}"),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");

    // ---- 1. The Billing page: plan, usage, bill, gate, invoices, flags. -----------------------
    client
        .execute(
            "insert into billing_accounts (user_id, plan, status, stripe_customer_id) \
             values ('usr_billing', 'pro', 'active', 'cus_seed')",
            &[],
        )
        .await
        .expect("billing account");
    client
        .execute(
            "insert into billing_usage (project_id, month, owner_user_id, project_name, \
             tracked_revenue_usd, transactions, computed_at) \
             values ('proj_1', '2026-09', 'usr_billing', 'Project One', 15000, 4, $1)",
            &[&ts(NOW)],
        )
        .await
        .expect("usage");
    client
        .execute(
            "insert into billing_invoices (id, user_id, number, status, amount_due, amount_paid, \
             currency, created_at) values ('in_1', 'usr_billing', 'RD-1', 'paid', 2500, 2500, \
             'usd', $1)",
            &[&ts(NOW)],
        )
        .await
        .expect("invoice");
    let (status, body) = get(&router, "/v2/billing", Some(&cookie("sess_billing"))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "billing");
    assert_eq!(body["edition"], "cloud");
    assert_eq!(body["account"]["plan"], "pro");
    assert_eq!(body["account"]["status"], "active");
    assert_eq!(body["account"]["has_payment_method"], true);
    assert_eq!(body["gate"]["stage"], "active");
    assert_eq!(body["gate"]["grace_days"], 14);
    assert_eq!(body["usage"]["tracked_revenue_usd"], 15000.0);
    assert_eq!(body["usage"]["bill_usd"], 25.0);
    assert_eq!(body["usage"]["pro_bill_usd"], 25.0);
    assert_eq!(body["usage"]["free_up_to_usd"], 10000.0);
    assert_eq!(body["usage"]["cap_usd"], 999.0);
    assert!(body["invoices"].as_array().unwrap().len() == 1);
    assert_eq!(body["invoices"][0]["amount_due"], 25.0);
    assert_eq!(body["stripe_ready"], true);
    assert_eq!(body["stripe_problem"], Value::Null);
    assert_eq!(body["flags"], json!([]));
    assert!(body["plans"].as_array().unwrap().len() == 2);

    // Back from Checkout (?sync=1): the customer is read from Stripe at most once every 5 s.
    let (status, body) = get(&router, "/v2/billing?sync=1", Some(&cookie("sess_billing"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["account"]["current_period_end"], 1_790_000_000_000i64);
    assert_eq!(
        scalar(
            &client,
            "select count(*) from billing_notices where user_id = '__billing__' \
             and key like 'sync:usr_billing:%'",
            None,
        )
        .await,
        1
    );

    // Paused: no plan, live, past the grace window -> gate paused and the flag.
    client
        .execute(
            "insert into billing_accounts (user_id, plan, status, live_at, grace_ends_at) \
             values ('usr_paused', 'none', 'none', '2026-08-01T00:00:00Z', \
             '2026-08-15T00:00:00Z')",
            &[],
        )
        .await
        .expect("paused account");
    let (status, body) = get(&router, "/v2/billing", Some(&cookie("sess_paused"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["gate"]["stage"], "paused");
    assert_eq!(body["flags"], json!(["live_paused"]));

    // ---- 2. Checkout: 400, 403, 409, 503, 502, then the real session. -------------------------
    let (status, body) = post(
        &router,
        "/v2/billing/checkout",
        Some(&cookie("sess_checkout")),
        json!({"plan": "free"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["message"].as_str().unwrap().contains("Only Pro"));

    let (status, _, _) = raw(
        &router,
        Method::POST,
        "/v2/billing/checkout",
        &[
            ("content-type", "application/json"),
            ("cookie", "fr_session=sess_checkout"),
            ("sec-fetch-site", "cross-site"),
        ],
        Some(r#"{"plan":"pro"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    client
        .execute(
            "insert into billing_accounts (user_id, plan, status) values \
             ('usr_enterprise', 'enterprise', 'active')",
            &[],
        )
        .await
        .expect("enterprise");
    let (status, body) = post(
        &router,
        "/v2/billing/checkout",
        Some(&cookie("sess_enterprise")),
        json!({"plan": "pro"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["message"].as_str().unwrap().contains("Enterprise"));

    let (status, body) = post(
        &router,
        "/v2/billing/checkout",
        Some(&cookie("sess_checkout")),
        json!({"plan": "pro"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "checkout");
    assert_eq!(body["url"], "https://checkout.stripe.com/c/pay/cs_1");
    let created = fake.posts("/v1/checkout/sessions");
    assert_eq!(created.len(), 1);
    let checkout_form = created[0].body.clone().unwrap_or_default();
    assert!(
        checkout_form.contains("subscription_data%5Bbilling_cycle_anchor%5D="),
        "{checkout_form}"
    );
    assert!(
        checkout_form.contains("client_reference_id=usr_checkout"),
        "{checkout_form}"
    );
    assert!(checkout_form.contains("price_pro"), "{checkout_form}");
    assert_eq!(
        scalar(
            &client,
            "select count(*) from billing_accounts where user_id = 'usr_checkout' \
         and stripe_customer_id = 'cus_1'",
            None
        )
        .await,
        1
    );

    // Already on Pro: the fake answers an active subscription, so a second checkout is a 409.
    let (status, _) = post(
        &router,
        "/v2/billing/checkout",
        Some(&cookie("sess_checkout")),
        json!({"plan": "standard"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    // The webhook that made it Pro has not run yet, but the Stripe read did.

    // ---- 3. Portal: 409 without a customer, then the session. --------------------------------
    let (status, body) = post(
        &router,
        "/v2/billing/portal",
        Some(&cookie("sess_paused")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body["message"],
        "There is no payment method yet. Start Pro first."
    );
    let (status, body) = post(
        &router,
        "/v2/billing/portal",
        Some(&cookie("sess_checkout")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["url"], "https://billing.stripe.com/p/session");
    let portal = fake.posts("/v1/billing_portal/sessions");
    assert!(
        portal[0]
            .body
            .as_deref()
            .unwrap_or("")
            .contains("return_url=")
    );

    // ---- 4. The billing webhook: signature, sync, meter. --------------------------------------
    let payload = json!({
        "id": "evt_1",
        "type": "checkout.session.completed",
        "data": {"object": {
            "mode": "subscription",
            "customer": "cus_1",
            "client_reference_id": "usr_checkout",
        }},
    })
    .to_string();
    let (status, _, _) = raw(
        &router,
        Method::POST,
        "/v2/billing/stripe/webhook",
        &[
            ("content-type", "application/json"),
            ("stripe-signature", "t=1788264000,v1=deadbeef"),
        ],
        Some(&payload),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let signature = fr_stores::stripe::stripe_signature("whsec_billing", 1_788_264_000, &payload);
    let header = format!("t=1788264000,v1={signature}");
    let (status, _, body) = raw(
        &router,
        Method::POST,
        "/v2/billing/stripe/webhook",
        &[
            ("content-type", "application/json"),
            ("stripe-signature", header.as_str()),
        ],
        Some(&payload),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["received"], true);
    assert_eq!(body["result"], "subscribed");
    assert_eq!(
        scalar(
            &client,
            "select count(*) from billing_accounts where user_id = 'usr_checkout' \
         and plan = 'pro' and status = 'active'",
            None
        )
        .await,
        1
    );
    let meter = fake.posts("/v1/billing/meter_events");
    assert_eq!(meter.len(), 1, "the month's bill goes to the meter at once");
    let meter_body = meter[0].body.clone().unwrap_or_default();
    assert!(
        meter_body.contains("payload%5Bvalue%5D=5000"),
        "{meter_body}"
    );
    assert!(
        meter_body.contains("fullrevenue_cloud_bill_cents"),
        "{meter_body}"
    );
    assert_eq!(
        scalar(
            &client,
            "select count(*) from billing_meter_reports where user_id = 'usr_checkout' \
             and month = '2026-09' and cents = 5000",
            None,
        )
        .await,
        1
    );
    // A redelivery with the same bill does not send a second meter event.
    let (status, _, _) = raw(
        &router,
        Method::POST,
        "/v2/billing/stripe/webhook",
        &[
            ("content-type", "application/json"),
            ("stripe-signature", header.as_str()),
        ],
        Some(&payload),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fake.posts("/v1/billing/meter_events").len(), 1);
    let (status, body) = get(&router, "/v2/billing", Some(&cookie("sess_checkout"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["usage"]["tracked_revenue_usd"], 20000.0);
    assert_eq!(body["usage"]["bill_usd"], 50.0);
    assert_eq!(body["account"]["plan"], "pro");

    // ---- 5. Connect with Stripe: availability, start, finish (single use), disconnect. -------
    let path = "/v2/projects/proj_1/apps/app_connect/stripe_connect";
    let (status, body) = get(&router, path, Some(&cookie("sess_viewer"))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "stripe_connect");
    assert_eq!(body["available"], true);
    assert_eq!(body["status"], "not_connected");
    assert_eq!(body["modes"], json!(["live", "test"]));
    assert!(
        body["webhook_url"]
            .as_str()
            .unwrap()
            .ends_with("/v1/notifications/stripe-connect")
    );

    let noapps = fr_db::models::sha256_hex("sk_noapps");
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix, permissions) values \
             ('key_noapps', 'proj_1', 'No apps', $1, 'sk_noap', '[]')",
            &[&noapps],
        )
        .await
        .expect("key");
    let (status, _) = get_with_key(&router, path, "sk_noapps").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let start_path = format!("{path}/actions/start");
    let (status, _body) = post(
        &router,
        &start_path,
        Some(&cookie("sess_viewer")),
        json!({"method": "oauth", "mode": "live"}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "viewers cannot hand out write access"
    );

    let (status, body) = post(
        &router,
        &start_path,
        Some(&cookie("sess_admin")),
        json!({"method": "oauth", "mode": "live"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "stripe_connect_start");
    assert_eq!(body["expires_in"], 600);
    let state = body["state"].as_str().unwrap().to_owned();
    assert!(
        body["url"]
            .as_str()
            .unwrap()
            .starts_with("https://connect.stripe.com/oauth/authorize")
    );
    assert_eq!(
        scalar(
            &client,
            "select count(*) from stripe_connections where app_id = 'app_connect' \
         and pending_state_hash = $1",
            Some(fr_db::models::sha256_hex(&state).as_str())
        )
        .await,
        1
    );

    let finish_path = format!("{path}/actions/finish");
    // A nonce from another browser consumes the pending state (single use) and is refused.
    let (status, body) = post(
        &router,
        &finish_path,
        Some(&cookie("sess_admin")),
        json!({"state": state, "nonce": "wrong-browser-nonce-123", "code": "ac_1"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("another browser")
    );
    let (status, body) = post(
        &router,
        &start_path,
        Some(&cookie("sess_admin")),
        json!({"method": "oauth", "mode": "live"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let state = body["state"].as_str().unwrap().to_owned();
    let nonce = body["nonce"].as_str().unwrap().to_owned();
    let (status, body) = post(
        &router,
        &finish_path,
        Some(&cookie("sess_admin")),
        json!({"state": "proj_1.app_connect.bad", "nonce": nonce, "code": "ac_1"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let (status, body) = post(
        &router,
        &finish_path,
        Some(&cookie("sess_admin")),
        json!({"state": state, "nonce": nonce, "code": "ac_1"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "connected");
    assert_eq!(body["method"], "oauth");
    assert_eq!(body["mode"], "live");
    assert_eq!(body["account"], "acct_…1234");
    assert_eq!(body["charges_enabled"], true);
    assert_eq!(body["details_submitted"], true);

    let row = client
        .query_one(
            "select secrets, secret_hints, credentials from apps where id = 'app_connect'",
            &[],
        )
        .await
        .expect("app row");
    let secrets: Option<String> = row.get("secrets");
    let secrets = secrets.expect("the account id is sealed");
    assert!(
        !secrets.contains("acct_OAUTH1234"),
        "never plaintext: {secrets}"
    );
    let hints: Value = row.get("secret_hints");
    assert_eq!(hints["stripe_connect_account_id"], "acct_…1234");
    let credentials: Value = row.get("credentials");
    assert_eq!(credentials["stripe_connect_mode"], "live");
    assert!(credentials.get("stripe_connect_account_id").is_none());

    // The same state is consumed: a second finish is refused.
    let (status, body) = post(
        &router,
        &finish_path,
        Some(&cookie("sess_admin")),
        json!({"state": state, "nonce": nonce, "code": "ac_1"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    // Already connected: another account needs a disconnect first.
    let (status, body) = post(
        &router,
        &start_path,
        Some(&cookie("sess_admin")),
        json!({"method": "oauth", "mode": "live"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["type"], "resource_already_exists");

    let disconnect_path = format!("{path}/actions/disconnect");
    let (status, body) = post(
        &router,
        &disconnect_path,
        Some(&cookie("sess_admin")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "disconnected");
    assert_eq!(body["deauthorized"], true);
    assert_eq!(body["warning"], Value::Null);
    assert_eq!(
        scalar(
            &client,
            "select count(*) from stripe_connections where app_id = 'app_connect' \
         and status = 'disconnected' and account_hash is null",
            None
        )
        .await,
        1
    );
    let (status, body) = post(
        &router,
        &disconnect_path,
        Some(&cookie("sess_admin")),
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // Account Links: a platform account, onboarded on Stripe, then the return re-reads the status.
    let link_path = "/v2/projects/proj_1/apps/app_link/stripe_connect";
    let (status, body) = post(
        &router,
        &format!("{link_path}/actions/start"),
        Some(&cookie("sess_admin")),
        json!({"method": "account_link", "mode": "live", "email": "dev@example.com"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["url"], "https://connect.stripe.com/setup/onboarding");
    let link_state = body["state"].as_str().unwrap().to_owned();
    let link_nonce = body["nonce"].as_str().unwrap().to_owned();
    assert_eq!(fake.posts("/v1/accounts").len(), 1);
    assert_eq!(fake.posts("/v1/account_links").len(), 1);
    let (status, body) = post(
        &router,
        &format!("{link_path}/actions/finish"),
        Some(&cookie("sess_admin")),
        json!({"state": link_state, "nonce": link_nonce}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "connected");
    assert_eq!(body["method"], "account_link");
    assert_eq!(body["account"], "acct_…1234");

    // A non-Stripe app and an unknown app.
    let (status, _) = get(
        &router,
        "/v2/projects/proj_1/apps/app_apple/stripe_connect",
        Some(&cookie("sess_admin")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = get(
        &router,
        "/v2/projects/proj_1/apps/app_missing/stripe_connect",
        Some(&cookie("sess_admin")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ---- 6. OAuth: metadata, registration, consent, token (PKCE, single use), deny. -----------
    let (status, headers, body) = raw(
        &router,
        Method::GET,
        "/.well-known/oauth-authorization-server",
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers.get("access-control-allow-origin").unwrap(), "*");
    let metadata: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(metadata["response_types_supported"], json!(["code"]));
    assert_eq!(
        metadata["code_challenge_methods_supported"],
        json!(["S256"])
    );
    assert_eq!(
        metadata["token_endpoint_auth_methods_supported"],
        json!(["none"])
    );

    let (status, _, body) = raw(
        &router,
        Method::POST,
        "/oauth/register",
        &[("content-type", "application/json")],
        Some(r#"{"redirect_uris":["cursor://app/cb"],"client_name":"Cursor"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let registered: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(registered["token_endpoint_auth_method"], "none");
    assert!(
        registered["client_id"]
            .as_str()
            .unwrap()
            .starts_with("oac_")
    );
    let (status, _, body) = raw(
        &router,
        Method::POST,
        "/oauth/register",
        &[("content-type", "application/json")],
        Some(r#"{"redirect_uris":["http://example.com/cb"]}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("invalid_redirect_uri"));

    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let challenge = base64_url(sha256_bytes(verifier.as_bytes()));
    let redirect_uri = "https://claude.ai/api/mcp/auth_callback";
    let authorize = format!(
        "/oauth/authorize?{}",
        form(&[
            ("response_type", "code".to_owned()),
            ("client_id", "oac_test".to_owned()),
            ("redirect_uri", redirect_uri.to_owned()),
            ("state", "st_1".to_owned()),
            ("scope", "project:read".to_owned()),
            ("code_challenge", challenge.clone()),
            ("code_challenge_method", "S256".to_owned()),
        ])
    );
    let (status, _, body) = raw(&router, Method::GET, &authorize, &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Sign in or create a FullRevenue account"));

    let (status, _, body) = raw(
        &router,
        Method::GET,
        &authorize,
        &[
            ("cookie", "fr_session=sess_admin"),
            ("x-forwarded-host", "localhost:8787"),
        ],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("Connect Claude to FullRevenue"), "{body}");
    assert!(body.contains("Project One"), "{body}");
    let csrf = fr_db::models::sha256_hex("sess_admin:oauth-consent:oac_test");
    assert!(body.contains(&format!("name=\"csrf\" value=\"{csrf}\"")));

    let consent = form(&[
        ("client_id", "oac_test".to_owned()),
        ("redirect_uri", redirect_uri.to_owned()),
        ("state", "st_1".to_owned()),
        ("scope", "project:read".to_owned()),
        ("code_challenge", challenge.clone()),
        ("code_challenge_method", "S256".to_owned()),
        ("response_type", "code".to_owned()),
        ("csrf", csrf.clone()),
        ("project_id", "proj_1".to_owned()),
        ("access", "project:read".to_owned()),
        ("decision", "allow".to_owned()),
    ]);
    let (status, headers, _) = raw(
        &router,
        Method::POST,
        "/oauth/authorize",
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("cookie", "fr_session=sess_admin"),
            ("x-forwarded-host", "localhost:8787"),
        ],
        Some(&consent),
    )
    .await;
    assert_eq!(status, StatusCode::FOUND);
    let location = headers.get("location").unwrap().to_str().unwrap();
    let location = url::Url::parse(location).unwrap();
    let params: HashMap<String, String> = location.query_pairs().into_owned().collect();
    assert_eq!(params["state"], "st_1");
    assert_eq!(params["iss"], "http://localhost:8787");
    let code = params["code"].clone();

    let token_body = json!({
        "grant_type": "authorization_code",
        "code": code,
        "code_verifier": verifier,
        "redirect_uri": redirect_uri,
        "client_id": "oac_test",
    })
    .to_string();
    let (status, _, body) = raw(
        &router,
        Method::POST,
        "/oauth/token",
        &[("content-type", "application/json")],
        Some(&token_body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let tokens: Value = serde_json::from_str(&body).unwrap();
    assert!(tokens["access_token"].as_str().unwrap().starts_with("sk_"));
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["scope"], "project:read");
    assert_eq!(tokens["project_id"], "proj_1");
    let key_rows = client
        .query(
            "select oauth_client_id, permissions from api_keys where project_id = 'proj_1' \
             and oauth_client_id = 'oac_test'",
            &[],
        )
        .await
        .expect("key rows");
    assert_eq!(key_rows.len(), 1);
    let permissions: Value = key_rows[0].get("permissions");
    assert!(
        permissions
            .as_array()
            .unwrap()
            .contains(&json!("customer_information:customers:read"))
    );
    assert!(
        !permissions
            .as_array()
            .unwrap()
            .contains(&json!("project_configuration:apps:read_write"))
    );
    assert_eq!(
        scalar(
            &client,
            "select count(*) from oauth_codes where client_id = 'oac_test'",
            None
        )
        .await,
        0,
        "the code is single use"
    );

    let (status, _, body) = raw(
        &router,
        Method::POST,
        "/oauth/token",
        &[("content-type", "application/json")],
        Some(&token_body),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("invalid_grant"));

    let deny = form(&[
        ("client_id", "oac_test".to_owned()),
        ("redirect_uri", redirect_uri.to_owned()),
        ("state", "st_2".to_owned()),
        ("scope", "project:read".to_owned()),
        ("code_challenge", challenge.clone()),
        ("code_challenge_method", "S256".to_owned()),
        ("response_type", "code".to_owned()),
        ("csrf", csrf),
        ("project_id", "proj_1".to_owned()),
        ("decision", "deny".to_owned()),
    ]);
    let (status, headers, _) = raw(
        &router,
        Method::POST,
        "/oauth/authorize",
        &[
            ("content-type", "application/x-www-form-urlencoded"),
            ("cookie", "fr_session=sess_admin"),
        ],
        Some(&deny),
    )
    .await;
    assert_eq!(status, StatusCode::FOUND);
    let location = headers.get("location").unwrap().to_str().unwrap();
    assert!(location.contains("error=access_denied"), "{location}");

    let (status, _, body) = raw(
        &router,
        Method::POST,
        "/oauth/token",
        &[("content-type", "application/json")],
        Some(r#"{"grant_type":"client_credentials"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("unsupported_grant_type"));

    // A client_id that is an https URL names a client metadata document, fetched once an hour and
    // saved; a non-public URL is refused without a fetch.
    let client_url = "https://chatgpt.example.com/oauth/client.json";
    let sso = std::sync::Arc::new(FakeSso::new(json!({
        "client_id": client_url,
        "client_name": "ChatGPT",
        "redirect_uris": ["https://chatgpt.example.com/connector/oauth/cb"],
        "token_endpoint_auth_method": "none",
        "grant_types": ["authorization_code"],
    })));
    let sso_router =
        fr_api::router_with_state(cloud_state(&url, fake.clone()).with_sso_transport(sso.clone()));
    let url_authorize = format!(
        "/oauth/authorize?{}",
        form(&[
            ("response_type", "code".to_owned()),
            ("client_id", client_url.to_owned()),
            (
                "redirect_uri",
                "https://chatgpt.example.com/connector/oauth/cb".to_owned()
            ),
            ("state", "s_url".to_owned()),
            ("code_challenge", challenge.clone()),
            ("code_challenge_method", "S256".to_owned()),
        ])
    );
    let (status, _, body) = raw(
        &sso_router,
        Method::GET,
        &url_authorize,
        &[("cookie", "fr_session=sess_admin")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Connect ChatGPT to FullRevenue"), "{body}");
    assert!(body.contains("chatgpt.example.com"));
    assert_eq!(sso.calls(), 1);
    // The saved copy is fresh for an hour: the next consent screen fetches nothing.
    let (status, _, _) = raw(
        &sso_router,
        Method::GET,
        &url_authorize,
        &[("cookie", "fr_session=sess_admin")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(sso.calls(), 1);
    // A non-public client_id is refused before any fetch (the metadata address is never contacted).
    let private_authorize = format!(
        "/oauth/authorize?{}",
        form(&[
            ("response_type", "code".to_owned()),
            (
                "client_id",
                "https://169.254.169.254/latest/meta".to_owned()
            ),
            ("redirect_uri", "https://x.example.com/cb".to_owned()),
            ("code_challenge", challenge.clone()),
            ("code_challenge_method", "S256".to_owned()),
        ])
    );
    let (status, _, _) = raw(
        &sso_router,
        Method::GET,
        &private_authorize,
        &[("cookie", "fr_session=sess_admin")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(sso.calls(), 1);

    // ---- 7. Metrics revenue, invoices, the integrations exports alias. -----------------------
    let (status, body) = get(
        &router,
        "/v2/projects/proj_1/metrics/revenue?start_date=2026-08-01&end_date=2026-08-31",
        Some(&cookie("sess_admin")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "revenue_metric");
    assert_eq!(body["currency"], "USD");
    assert_eq!(body["revenue_type"], "revenue");
    assert_eq!(
        body["value"], 100.0,
        "the sandbox and July rows are left out"
    );
    let (status, body) = get(
        &router,
        "/v2/projects/proj_1/metrics/revenue?start_date=2026-09-01&end_date=2026-08-01",
        Some(&cookie("sess_admin")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], "end_date");
    let (status, body) = get(
        &router,
        "/v2/projects/proj_1/metrics/revenue?start_date=2026-13-01&end_date=2026-12-31",
        Some(&cookie("sess_admin")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["param"], "start_date");
    let (status, _) = get(
        &router,
        "/v2/projects/proj_1/metrics/revenue?start_date=2026-08-01&end_date=2026-08-31&currency=EUR",
        Some(&cookie("sess_admin")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, body) = get(
        &router,
        "/v2/projects/proj_1/customers/buyer/invoices",
        Some(&cookie("sess_admin")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], "list");
    assert_eq!(body["items"], json!([]));
    let (status, body) = get(
        &router,
        "/v2/projects/proj_1/customers/buyer/invoices/in_1/file",
        Some(&cookie("sess_admin")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("RevenueCat Billing")
    );
    assert_eq!(body["param"], "invoice_id");
    let (status, _) = get(
        &router,
        "/v2/projects/proj_1/customers/missing/invoices",
        Some(&cookie("sess_admin")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, plain) = get(
        &router,
        "/v2/projects/proj_1/exports",
        Some(&cookie("sess_admin")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, alias) = get(
        &router,
        "/v2/projects/proj_1/integrations/exports",
        Some(&cookie("sess_admin")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(alias["object"], plain["object"]);
    assert_eq!(alias["items"], plain["items"]);

    // ---- 8. Auth tokens: refresh rotation, reuse detection, revoke, JWKS. --------------------
    let seeded = fr_db::models::sha256_hex("frrf_seeded");
    client
        .execute(
            "update identity_sessions set refresh_hash = $1 where id = 'ses_refresh'",
            &[&seeded],
        )
        .await
        .expect("refresh hash");
    // A dashboard request has no Authorization header: Hono falls through to a plain 404.
    let (status, _, _) = raw(
        &router,
        Method::POST,
        "/auth/token",
        &[("content-type", "application/json")],
        Some("{}"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let token_request =
        json!({"grant_type": "refresh_token", "refresh_token": "frrf_seeded"}).to_string();
    let (status, headers, body) = raw(
        &router,
        Method::POST,
        "/auth/token",
        &[
            ("content-type", "application/json"),
            ("authorization", "Bearer rc_pub_connect"),
        ],
        Some(&token_request),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers.get("cache-control").unwrap(), "no-store");
    assert!(headers.get("x-revenuecat-request-time").is_some());
    let tokens: Value = serde_json::from_str(&body).unwrap();
    assert!(tokens["access_token"].as_str().unwrap().starts_with("eyJ"));
    assert!(tokens["id_token"].as_str().unwrap().starts_with("eyJ"));
    let rotated = tokens["refresh_token"].as_str().unwrap().to_owned();
    assert!(rotated.starts_with("frrf_"));
    assert_ne!(rotated, "frrf_seeded");
    assert_eq!(tokens["token_type"], "Bearer");
    assert_eq!(tokens["expires_in"], 3600);
    assert_eq!(
        scalar(
            &client,
            "select count(*) from identity_sessions where id = 'ses_refresh' \
         and refresh_hash = $1",
            Some(fr_db::models::sha256_hex(&rotated).as_str())
        )
        .await,
        1
    );

    // The rotated-away token is a replay: the session ends.
    let (status, _, body) = raw(
        &router,
        Method::POST,
        "/auth/token",
        &[
            ("content-type", "application/json"),
            ("authorization", "Bearer rc_pub_connect"),
        ],
        Some(&token_request),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(body.contains("already used"), "{body}");
    assert_eq!(
        scalar(
            &client,
            "select count(*) from identity_sessions where id = 'ses_refresh' \
         and revoked_at is not null",
            None
        )
        .await,
        1
    );

    let revoke_body = json!({"token": rotated, "token_type_hint": "refresh_token"}).to_string();
    let (status, _, _body) = raw(
        &router,
        Method::POST,
        "/auth/revoke",
        &[
            ("content-type", "application/json"),
            ("authorization", "Bearer rc_pub_connect"),
        ],
        Some(&revoke_body),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, body) = raw(&router, Method::GET, "/.well-known/jwks.json", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    let jwks: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(jwks["keys"][0]["kty"], "OKP");
    assert_eq!(jwks["keys"][0]["crv"], "Ed25519");
    assert_eq!(jwks["keys"][0]["alg"], "EdDSA");
    assert_eq!(jwks["keys"][0]["x"].as_str().unwrap().len(), 43);

    let (status, _, body) = raw(
        &router,
        Method::POST,
        "/auth/token",
        &[
            ("content-type", "application/json"),
            ("authorization", "Bearer sk_not_a_public_key"),
        ],
        Some(&token_request),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("\"code\":7225"), "{body}");

    // ---- 9. The remaining statuses: 401 on a v2 list without a session, 404 elsewhere. -------
    let (status, _) = get(
        &router,
        "/v2/projects/proj_1/metrics/revenue?start_date=2026-08-01&end_date=2026-08-31",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = get(
        &router,
        "/v2/projects/proj_missing/metrics/revenue?start_date=2026-08-01&end_date=2026-08-31",
        Some(&cookie("sess_admin")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

fn sha256_bytes(bytes: &[u8]) -> Vec<u8> {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).to_vec()
}

fn base64_url(bytes: Vec<u8>) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}
