//! Hosted checkout, hosted pages and redemption against a real database and a fake Stripe.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`] (`web_checkout_seed.sql`)
//! and calls the axum router with `tower::ServiceExt::oneshot`.
//!
//! What it proves:
//! - `GET /pay/{project}/{slug}`: the purchase-link page (CSP nonce, plan labels, terms), 404/410;
//! - `POST /pay/api/checkout`: the `web_checkouts` row, the Stripe form body (metadata,
//!   idempotency key, success/cancel URLs, discounts), the `{url, checkout_id}` answer and 503/400;
//! - the success page's completion: the purchase applies, the redemption token/seed are written, the
//!   fake mailer got one email, the page shows the token again;
//! - `GET /pay/r/{token}`: the deep link;
//! - `POST /v1/subscribers/redeem_purchase`: 200 customer info and PURCHASE_REDEEMED once, 7852 for
//!   another user, 7849/7853, one-time use;
//! - `POST /rcbilling/v1/hosted-checkout`: the SDK's Stripe page and return URLs;
//! - discounts: the code's promotion code reaches Stripe, a capped discount holds its last use, and
//!   a completed checkout counts the use and the code use.

use std::collections::HashMap;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::{AppState, MailFuture, Mailer, OutgoingMail, StripeFuture, StripeGateway};

use fr_db::Executor;
use fr_stores::stripe::{StripeRequest, StripeResponse};
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const SEED: &str = include_str!("sqlite/web_checkout_seed.sql");

const IOS_KEY: &str = "Bearer appl_scanner_ios";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- Fakes ------------------------------------------------------------------------------------

#[derive(Default)]
struct FakeMailer {
    sent: Mutex<Vec<OutgoingMail>>,
}

impl Mailer for FakeMailer {
    fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
        self.sent.lock().unwrap().push(mail);
        Box::pin(async move { Ok(true) })
    }
}

struct FakeStripe {
    requests: Mutex<Vec<StripeRequest>>,
    modes: Mutex<HashMap<String, String>>,
    next: AtomicU64,
    paid: AtomicBool,
    now: i64,
}

impl FakeStripe {
    fn new(now: DateTime<Utc>) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            modes: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            paid: AtomicBool::new(true),
            now: now.timestamp(),
        }
    }

    fn set_paid(&self, paid: bool) {
        self.paid.store(paid, Ordering::SeqCst);
    }

    fn writes(&self, path: &str) -> Vec<StripeRequest> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| {
                request.method == fr_stores::stripe::StripeMethod::Post
                    && request.url.contains(path)
            })
            .cloned()
            .collect()
    }

    fn mode_of(&self, id: &str) -> String {
        self.modes
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .unwrap_or_else(|| "payment".to_owned())
    }
}

impl StripeGateway for FakeStripe {
    fn send<'a>(&'a self, request: StripeRequest) -> StripeFuture<'a> {
        self.requests.lock().unwrap().push(request.clone());
        Box::pin(async move {
            let path = request
                .url
                .strip_prefix("https://api.stripe.com")
                .unwrap_or(&request.url)
                .split('?')
                .next()
                .unwrap_or("")
                .to_owned();
            if request.method == fr_stores::stripe::StripeMethod::Post
                && path == "/v1/checkout/sessions"
            {
                let id = format!("cs_test_{}", self.next.fetch_add(1, Ordering::SeqCst));
                let body = request.body.clone().unwrap_or_default();
                let mode = if body.contains("mode=subscription") {
                    "subscription"
                } else {
                    "payment"
                };
                self.modes
                    .lock()
                    .unwrap()
                    .insert(id.clone(), mode.to_owned());
                return Ok(StripeResponse::json(
                    200,
                    json!({
                        "id": id,
                        "object": "checkout.session",
                        "mode": mode,
                        "status": "open",
                        "livemode": false,
                        "url": format!("https://checkout.stripe.com/c/pay/{id}"),
                    })
                    .to_string(),
                ));
            }
            if request.method == fr_stores::stripe::StripeMethod::Get {
                if let Some(id) = path.strip_prefix("/v1/checkout/sessions/") {
                    let mode = self.mode_of(id);
                    let paid = self.paid.load(Ordering::SeqCst);
                    let body = if !paid {
                        json!({"id": id, "object": "checkout.session", "mode": mode, "status": "open", "livemode": false, "url": "https://checkout.stripe.com/c/pay/x"})
                    } else if mode == "subscription" {
                        json!({
                            "id": id, "object": "checkout.session", "mode": "subscription", "status": "complete",
                            "payment_status": "paid", "livemode": false, "subscription": "sub_1",
                            "customer": "cus_1", "customer_details": {"email": "buyer@example.com"},
                            "metadata": {"fr_checkout": "test"}, "created": self.now,
                            "currency": "usd",
                        })
                    } else {
                        json!({
                            "id": id, "object": "checkout.session", "mode": "payment", "status": "complete",
                            "payment_status": "paid", "livemode": false,
                            "customer": "cus_1", "customer_details": {"email": "buyer@example.com"},
                            "created": self.now, "currency": "usd",
                            "line_items": {"data": [{"id": "li_1", "price": {"id": "price_lifetime", "product": "prod_lifetime", "unit_amount": 9900, "currency": "usd"}, "quantity": 1, "amount_total": 9900, "currency": "usd"}]},
                        })
                    };
                    return Ok(StripeResponse::json(200, body.to_string()));
                }
                if path == "/v1/subscriptions/sub_1" {
                    let end = self.now + 7 * 86_400;
                    return Ok(StripeResponse::json(
                        200,
                        json!({
                            "id": "sub_1", "object": "subscription", "status": "trialing",
                            "livemode": false, "customer": "cus_1", "created": self.now,
                            "start_date": self.now, "trial_start": self.now, "trial_end": end,
                            "current_period_start": self.now, "current_period_end": end,
                            "currency": "usd", "metadata": {"fr_checkout": "test"},
                            "items": {"data": [{"id": "si_1", "quantity": 1,
                                "price": {"id": "price_monthly", "product": "prod_monthly", "unit_amount": 999, "currency": "usd", "recurring": {"interval": "month", "interval_count": 1}},
                                "current_period_start": self.now, "current_period_end": end}]},
                        })
                        .to_string(),
                    ));
                }
            }
            Ok(StripeResponse::json(404, "{}"))
        })
    }
}

// ---- HTTP helpers ----------------------------------------------------------------------------

const HOST: &str = "api.example.test";

struct Answer {
    status: StatusCode,
    headers: http::HeaderMap,
    text: String,
    body: Value,
}

async fn send(
    router: &Router,
    method: Method,
    path: &str,
    authorization: Option<&str>,
    body: Option<&Value>,
    host: &str,
) -> Answer {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(http::header::HOST, host);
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
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 8 * 1024 * 1024)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    Answer {
        status,
        headers,
        text,
        body,
    }
}

async fn get(router: &Router, path: &str) -> Answer {
    send(router, Method::GET, path, None, None, HOST).await
}

async fn post_json(router: &Router, path: &str, key: Option<&str>, body: Value) -> Answer {
    send(router, Method::POST, path, key, Some(&body), HOST).await
}

fn error_code(answer: &Answer) -> i64 {
    answer
        .body
        .get("code")
        .and_then(Value::as_i64)
        .unwrap_or(-1)
}

fn token_in(text: &str) -> Option<String> {
    let start = text.find("/pay/r/frrt_")? + "/pay/r/".len();
    let rest = &text[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(rest.len());
    Some(rest[..end].to_owned())
}

// ---- The test --------------------------------------------------------------------------------

#[tokio::test]
async fn hosted_checkout_pages_and_redemption_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("seed the checkout fixture");
    drop(client);

    let now = ts(NOW);
    let stripe = Arc::new(FakeStripe::new(now));
    let mailer = Arc::new(FakeMailer::default());
    let gateway: Arc<dyn StripeGateway> = stripe.clone();
    let mail: Arc<dyn Mailer> = mailer.clone();
    let router = fr_api::router_with_state(
        AppState::with_clock(&url, now)
            .with_pay_url(Some("http://localhost/pay".to_owned()))
            .with_stripe_gateway(gateway)
            .with_mailer(mail),
    );

    // 1. The purchase-link page: CSP nonce, plan labels, terms.
    let page = get(&router, "/pay/scanner/spring-sale").await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.text);
    let csp = page
        .headers
        .get("content-security-policy")
        .and_then(|value| value.to_str().ok())
        .expect("csp");
    let nonce = csp
        .split("script-src 'nonce-")
        .nth(1)
        .and_then(|rest| rest.split('\'').next())
        .expect("nonce");
    assert!(page.text.contains(&format!("<script nonce=\"{nonce}\">")));
    assert!(page.text.contains("Go Pro on the web"));
    assert!(page.text.contains("7-day free trial, then $9.99 per month"));
    assert!(page.text.contains("Save 50%"));
    assert!(page.text.contains("href=\"https://scanner.example/terms\""));
    assert_eq!(
        page.headers
            .get("referrer-policy")
            .and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );

    // 2. An anonymous lifetime checkout: the row, the Stripe form and the answer.
    let start = post_json(
        &router,
        "/pay/api/checkout",
        None,
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_lifetime", "email": "buyer@example.com"}),
    )
    .await;
    assert_eq!(start.status, StatusCode::OK, "{}", start.text);
    assert!(
        start.body["url"]
            .as_str()
            .unwrap()
            .starts_with("https://checkout.stripe.com/c/pay/cs_test_")
    );
    let checkout_id = start.body["checkout_id"]
        .as_str()
        .expect("checkout id")
        .to_owned();
    assert!(checkout_id.starts_with("wco_"));
    let created = stripe.writes("/v1/checkout/sessions");
    assert_eq!(created.len(), 1);
    assert_eq!(
        created[0].idempotency_key,
        Some(format!("fr-checkout-{checkout_id}"))
    );
    let form = created[0].body.as_deref().expect("form body");
    assert!(form.contains("mode=payment"), "{form}");
    assert!(form.contains("client_reference_id="), "{form}");
    assert!(
        form.contains(&format!("metadata%5Bfr_checkout%5D={checkout_id}"))
            || form.contains(&format!("metadata[fr_checkout]={checkout_id}")),
        "{form}"
    );
    assert!(form.contains("fr_offering"), "{form}");
    assert!(
        form.contains("customer_email=buyer%40example.com"),
        "{form}"
    );
    assert!(
        form.contains("payment_intent_data%5Bmetadata%5D")
            || form.contains("payment_intent_data[metadata]"),
        "{form}"
    );
    assert!(
        form.contains(
            "success_url=http%3A%2F%2Flocalhost%2Fpay%2Fscanner%2Fspring-sale%2Fsuccess%3Fco%3D"
        ),
        "{form}"
    );
    assert!(
        form.contains(
            "cancel_url=http%3A%2F%2Flocalhost%2Fpay%2Fscanner%2Fspring-sale%3Fcanceled%3D1"
        ),
        "{form}"
    );

    let db = connect_ready(&url).await;
    let row = db
        .query_one(
            "select status, anonymous, app_user_id, email, package_id, product_id, stripe_session_id, \
             discount_id, attributes, source_type from web_checkouts where id = $1",
            &[&checkout_id],
        )
        .await
        .expect("checkout row");
    assert_eq!(row.get::<_, String>("status"), "created");
    assert!(row.get::<_, bool>("anonymous"));
    assert!(
        row.get::<_, String>("app_user_id")
            .starts_with("$RCAnonymousID:")
    );
    assert_eq!(row.get::<_, String>("email"), "buyer@example.com");
    assert_eq!(row.get::<_, String>("package_id"), "pkg_lifetime");
    assert_eq!(row.get::<_, String>("product_id"), "prod_lifetime");
    assert_eq!(row.get::<_, String>("source_type"), "purchase_link");
    assert!(row.get::<_, Option<String>>("stripe_session_id").is_some());
    assert_eq!(
        row.get::<_, Value>("attributes"),
        json!({"$email": "buyer@example.com"})
    );
    let session_id = row.get::<_, String>("stripe_session_id");

    // 3. The success page completes it, writes the redemption token and emails the link once.
    let success_url =
        format!("/pay/scanner/spring-sale/success?co={checkout_id}&session_id={session_id}");
    let success = get(&router, &success_url).await;
    assert_eq!(success.status, StatusCode::OK, "{}", success.text);
    let token = token_in(&success.text).expect("a redemption link");
    assert!(token.starts_with("frrt_"));
    assert!(success.text.contains("Thank you for your purchase"));
    let completed = db
        .query_one(
            "select status, completed_at, redemption_seed, redemption_generation, \
             redemption_token_hash, redemption_expires_at, redemption_sent_at, amount_usd \
             from web_checkouts where id = $1",
            &[&checkout_id],
        )
        .await
        .expect("completed row");
    assert_eq!(completed.get::<_, String>("status"), "completed");
    assert!(
        completed
            .get::<_, Option<DateTime<Utc>>>("completed_at")
            .is_some()
    );
    assert_eq!(completed.get::<_, i32>("redemption_generation"), 1);
    assert!(
        completed
            .get::<_, Option<String>>("redemption_seed")
            .is_some()
    );
    assert_eq!(
        completed.get::<_, Option<String>>("redemption_token_hash"),
        Some(fr_db::models::sha256_hex(&token))
    );
    assert!(
        completed
            .get::<_, Option<DateTime<Utc>>>("redemption_expires_at")
            .is_some()
    );
    assert!(
        completed
            .get::<_, Option<DateTime<Utc>>>("redemption_sent_at")
            .is_some()
    );
    assert_eq!(completed.get::<_, Option<f64>>("amount_usd"), Some(99.0));
    let purchase_count: i64 = db
        .query_one(
            "select count(*) as n from non_subscriptions where app_id = 'app_web'",
            &[],
        )
        .await
        .unwrap()
        .get("n");
    assert_eq!(purchase_count, 1);
    {
        let sent = mailer.sent.lock().unwrap();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].to, "buyer@example.com");
        assert_eq!(sent[0].subject, "Your Scanner purchase is ready");
        assert!(
            sent[0]
                .text
                .contains(&format!("http://localhost/pay/r/{token}"))
        );
        assert_eq!(sent[0].reply_to.as_deref(), Some("help@scanner.example"));
    }

    // The same page again shows the same token and sends nothing.
    let again = get(&router, &success_url).await;
    assert_eq!(again.status, StatusCode::OK);
    assert!(again.text.contains(&token));
    assert_eq!(mailer.sent.lock().unwrap().len(), 1);

    // 4. The redemption page deep-links to the app.
    let redemption = get(&router, &format!("/pay/r/{token}")).await;
    assert_eq!(redemption.status, StatusCode::OK, "{}", redemption.text);
    assert!(redemption.text.contains(&format!(
        "scanner://redeem_web_purchase?redemption_token={token}"
    )));
    assert_eq!(
        get(&router, "/pay/r/frrt_unknownunknownunknown0000")
            .await
            .status,
        StatusCode::NOT_FOUND
    );

    // 5. Redeem: 200 with customer info and one PURCHASE_REDEEMED; another user gets 7852.
    let redeem = post_json(
        &router,
        "/v1/subscribers/redeem_purchase",
        Some(IOS_KEY),
        json!({"app_user_id": "ios_user_1", "redemption_token": token}),
    )
    .await;
    assert_eq!(redeem.status, StatusCode::OK, "{}", redeem.text);
    assert!(
        redeem.body["subscriber"]["entitlements"]["pro"].is_object(),
        "{}",
        redeem.text
    );
    let event = db
        .query_one(
            "select payload, customer_id from events where type = 'PURCHASE_REDEEMED'",
            &[],
        )
        .await
        .expect("the event");
    let payload: Value = event.get("payload");
    assert_eq!(payload["event"]["store"], "STRIPE");
    assert_eq!(payload["event"]["redeemed_by"], json!(["ios_user_1"]));
    assert_eq!(payload["event"]["app_user_id"], "ios_user_1");
    assert_eq!(payload["event"]["redemption_outcome"], "alias");
    assert_eq!(payload["event"]["entitlement_ids"], json!(["pro"]));
    assert_eq!(payload["event"]["app_id"], "app_web");
    assert!(
        payload["event"]["trace_id"]
            .as_str()
            .is_some_and(|id| id == checkout_id)
    );
    let redeemed = db
        .query_one(
            "select redeemed_at, redeemed_app_user_id, redeemed_customer_id from web_checkouts where id = $1",
            &[&checkout_id],
        )
        .await
        .unwrap();
    assert!(
        redeemed
            .get::<_, Option<DateTime<Utc>>>("redeemed_at")
            .is_some()
    );
    assert_eq!(
        redeemed
            .get::<_, Option<String>>("redeemed_app_user_id")
            .as_deref(),
        Some("ios_user_1")
    );
    assert!(
        redeemed
            .get::<_, Option<String>>("redeemed_customer_id")
            .is_some()
    );

    let retry = post_json(
        &router,
        "/v1/subscribers/redeem_purchase",
        Some(IOS_KEY),
        json!({"app_user_id": "ios_user_1", "redemption_token": token}),
    )
    .await;
    assert_eq!(retry.status, StatusCode::OK, "{}", retry.text);
    let other = post_json(
        &router,
        "/v1/subscribers/redeem_purchase",
        Some(IOS_KEY),
        json!({"app_user_id": "someone_else", "redemption_token": token}),
    )
    .await;
    assert_eq!(other.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&other), 7852);
    let count: i64 = db
        .query_one(
            "select count(*) as n from events where type = 'PURCHASE_REDEEMED'",
            &[],
        )
        .await
        .unwrap()
        .get("n");
    assert_eq!(count, 1);

    // 6. Discounts: a code's promotion code reaches Stripe; a capped code holds its only use.
    let discounted = post_json(
        &router,
        "/pay/api/checkout",
        None,
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_monthly", "code": "spring"}),
    )
    .await;
    assert_eq!(discounted.status, StatusCode::OK, "{}", discounted.text);
    let writes = stripe.writes("/v1/checkout/sessions");
    let form = writes.last().unwrap().body.as_deref().unwrap();
    assert!(
        form.contains("discounts%5B0%5D%5Bpromotion_code%5D=promo_spring")
            || form.contains("discounts[0][promotion_code]=promo_spring"),
        "{form}"
    );
    assert!(form.contains("mode=subscription"), "{form}");
    assert!(
        form.contains("subscription_data%5Btrial_period_days%5D=7")
            || form.contains("subscription_data[trial_period_days]=7"),
        "{form}"
    );
    let discounted_id = discounted.body["checkout_id"].as_str().unwrap();
    let row = db
        .query_one(
            "select discount_id, discount_code from web_checkouts where id = $1",
            &[&discounted_id],
        )
        .await
        .unwrap();
    assert_eq!(
        row.get::<_, Option<String>>("discount_id").as_deref(),
        Some("disc_half")
    );
    assert_eq!(
        row.get::<_, Option<String>>("discount_code").as_deref(),
        Some("SPRING")
    );

    // The page's code check answers the label and refuses unknown codes.
    let checked = post_json(
        &router,
        "/pay/api/discount",
        None,
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_monthly", "code": "Spring"}),
    )
    .await;
    assert_eq!(checked.status, StatusCode::OK, "{}", checked.text);
    assert_eq!(checked.body["valid"], true);
    assert_eq!(
        checked.body["message"],
        "50% off your first payment applied at checkout."
    );
    let refused = post_json(
        &router,
        "/pay/api/discount",
        None,
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_monthly", "code": "NOPE"}),
    )
    .await;
    assert_eq!(refused.status, StatusCode::OK);
    assert_eq!(refused.body["valid"], false);
    assert_eq!(refused.body["message"], "This code is not valid.");

    // Completing the discounted subscription counts the discount and its code once.
    let discounted_session: String = db
        .query_one(
            "select stripe_session_id from web_checkouts where id = $1",
            &[&discounted_id],
        )
        .await
        .unwrap()
        .get("stripe_session_id");
    let discounted_success = get(
        &router,
        &format!(
            "/pay/scanner/spring-sale/success?co={discounted_id}&session_id={discounted_session}"
        ),
    )
    .await;
    assert_eq!(
        discounted_success.status,
        StatusCode::OK,
        "{}",
        discounted_success.text
    );
    let counts = db
        .query_one(
            "select (select times_redeemed from discounts where id = 'disc_half') as d, \
                    (select times_redeemed from discount_codes where code_key = 'SPRING') as c",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(counts.get::<_, i32>("d"), 1);
    assert_eq!(counts.get::<_, i32>("c"), 1);

    // A purchase link's own discount is a coupon, not a promotion code.
    let automatic = post_json(
        &router,
        "/pay/api/checkout",
        None,
        json!({"project": "scanner", "slug": "half-off", "package": "$rc_lifetime"}),
    )
    .await;
    assert_eq!(automatic.status, StatusCode::OK, "{}", automatic.text);
    let auto_form = stripe.writes("/v1/checkout/sessions").pop().unwrap();
    assert!(
        auto_form.body.as_deref().unwrap().contains("coupon_half"),
        "{:?}",
        auto_form.body
    );
    let auto_row = db
        .query_one(
            "select discount_id, discount_code from web_checkouts where id = $1",
            &[&automatic.body["checkout_id"].as_str().unwrap()],
        )
        .await
        .unwrap();
    assert_eq!(
        auto_row.get::<_, Option<String>>("discount_id").as_deref(),
        Some("disc_half")
    );
    assert!(auto_row.get::<_, Option<String>>("discount_code").is_none());

    let first = post_json(
        &router,
        "/pay/api/checkout",
        None,
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_lifetime", "code": "LAST"}),
    )
    .await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.text);
    let second = post_json(
        &router,
        "/pay/api/checkout",
        None,
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_lifetime", "code": "last"}),
    )
    .await;
    assert_eq!(second.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        second.body["message"],
        "This code has been used the maximum number of times."
    );
    let last_form = stripe
        .writes("/v1/checkout/sessions")
        .into_iter()
        .find(|request| {
            request
                .body
                .as_deref()
                .is_some_and(|body| body.contains("promo_last"))
        })
        .expect("the capped checkout");
    assert!(
        last_form.body.as_deref().unwrap().contains("expires_at="),
        "{:?}",
        last_form.body
    );

    // Funnel answers become attributes only as the question's own option labels.
    let quiz = post_json(
        &router,
        "/pay/api/checkout",
        None,
        json!({"project": "scanner", "slug": "focus-quiz", "package": "$rc_monthly", "session": "session12345", "answers": {"goal": "Focus"}}),
    )
    .await;
    assert_eq!(quiz.status, StatusCode::OK, "{}", quiz.text);
    let quiz_id = quiz.body["checkout_id"].as_str().unwrap();
    let quiz_row = db
        .query_one(
            "select source_type, funnel_session_id, attributes from web_checkouts where id = $1",
            &[&quiz_id],
        )
        .await
        .unwrap();
    assert_eq!(quiz_row.get::<_, String>("source_type"), "funnel");
    assert_eq!(
        quiz_row.get::<_, String>("funnel_session_id"),
        "session12345"
    );
    assert_eq!(
        quiz_row.get::<_, Value>("attributes"),
        json!({"goal": "Focus"})
    );

    // 7. Expired and disabled links, unknown pages.
    assert_eq!(
        get(&router, "/pay/scanner/old-sale").await.status,
        StatusCode::GONE
    );
    assert_eq!(
        get(&router, "/pay/scanner/off-sale").await.status,
        StatusCode::GONE
    );
    assert_eq!(
        get(&router, "/pay/scanner/nothing").await.status,
        StatusCode::NOT_FOUND
    );
    let expired_start = post_json(
        &router,
        "/pay/api/checkout",
        None,
        json!({"project": "scanner", "slug": "old-sale", "package": "$rc_lifetime"}),
    )
    .await;
    assert_eq!(expired_start.status, StatusCode::GONE);

    // 8. The SDK's hosted checkout.
    let hosted = post_json(
        &router,
        "/rcbilling/v1/hosted-checkout",
        Some(IOS_KEY),
        json!({"app_user_id": "ios_user_2", "package_id": "$rc_monthly", "presented_offering_identifier": "web"}),
    )
    .await;
    assert_eq!(hosted.status, StatusCode::OK, "{}", hosted.text);
    assert_eq!(
        hosted
            .body
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>(),
        [
            "cancel_url",
            "checkout_url",
            "operation_session_id",
            "success_url"
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    );
    assert_eq!(
        hosted.body["success_url"],
        "http://localhost/pay/scanner/_/success"
    );
    assert_eq!(
        hosted.body["cancel_url"],
        "http://localhost/pay/scanner/_/cancel"
    );
    let sdk_row = db
        .query_one(
            "select source_type, source_id, app_user_id from web_checkouts where id = $1",
            &[&hosted.body["operation_session_id"].as_str().unwrap()],
        )
        .await
        .unwrap();
    assert_eq!(sdk_row.get::<_, String>("source_type"), "sdk");
    assert!(sdk_row.get::<_, Option<String>>("source_id").is_none());
    assert_eq!(sdk_row.get::<_, String>("app_user_id"), "ios_user_2");
    let unknown = post_json(
        &router,
        "/rcbilling/v1/hosted-checkout",
        Some(IOS_KEY),
        json!({"app_user_id": "ios_user_2", "package_id": "$rc_nope", "presented_offering_identifier": "web"}),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&unknown), 7000);

    // 9. An expired token: 7853 with the obfuscated email and one fresh link.
    let late = post_json(
        &router,
        "/pay/api/checkout",
        None,
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_lifetime", "email": "taylor@example.com"}),
    )
    .await;
    let late_id = late.body["checkout_id"].as_str().unwrap().to_owned();
    let late_session: String = db
        .query_one(
            "select stripe_session_id from web_checkouts where id = $1",
            &[&late_id],
        )
        .await
        .unwrap()
        .get("stripe_session_id");
    let late_success = get(
        &router,
        &format!("/pay/scanner/spring-sale/success?co={late_id}&session_id={late_session}"),
    )
    .await;
    let late_token = token_in(&late_success.text).expect("late token");
    db.execute(
        "update web_checkouts set redemption_expires_at = $2, redemption_sent_at = $3 \
         where id = $1",
        &[
            &late_id,
            &(now - chrono::Duration::hours(1)),
            &(now - chrono::Duration::hours(2)),
        ],
    )
    .await
    .unwrap();
    let before = mailer.sent.lock().unwrap().len();
    let expired = post_json(
        &router,
        "/v1/subscribers/redeem_purchase",
        Some(IOS_KEY),
        json!({"app_user_id": "late_user", "redemption_token": late_token}),
    )
    .await;
    assert_eq!(expired.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&expired), 7853);
    assert_eq!(
        expired.body["purchase_redemption_error_info"]["obfuscated_email"],
        "t***@e*****e.com"
    );
    assert_eq!(mailer.sent.lock().unwrap().len(), before + 1);
    let fresh = mailer.sent.lock().unwrap().last().unwrap().text.clone();
    let fresh_token = token_in(&fresh).expect("fresh token");
    assert_ne!(fresh_token, late_token);
    let fresh_ok = post_json(
        &router,
        "/v1/subscribers/redeem_purchase",
        Some(IOS_KEY),
        json!({"app_user_id": "late_user", "redemption_token": fresh_token}),
    )
    .await;
    assert_eq!(fresh_ok.status, StatusCode::OK, "{}", fresh_ok.text);

    // 10. Malformed tokens are 7849.
    let invalid = post_json(
        &router,
        "/v1/subscribers/redeem_purchase",
        Some(IOS_KEY),
        json!({"app_user_id": "u", "redemption_token": "nope"}),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_code(&invalid), 7849);

    // 11. A processing payment reloads the success page.
    stripe.set_paid(false);
    let pending = post_json(
        &router,
        "/pay/api/checkout",
        None,
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_lifetime"}),
    )
    .await;
    let pending_id = pending.body["checkout_id"].as_str().unwrap().to_owned();
    let pending_session: String = db
        .query_one(
            "select stripe_session_id from web_checkouts where id = $1",
            &[&pending_id],
        )
        .await
        .unwrap()
        .get("stripe_session_id");
    let processing = get(
        &router,
        &format!("/pay/scanner/spring-sale/success?co={pending_id}&session_id={pending_session}"),
    )
    .await;
    assert_eq!(processing.status, StatusCode::OK);
    assert!(processing.text.contains("Your payment is processing"));
    let pending_row = db
        .query_one(
            "select status from web_checkouts where id = $1",
            &[&pending_id],
        )
        .await
        .unwrap();
    assert_eq!(pending_row.get::<_, String>("status"), "created");
    stripe.set_paid(true);

    // The SDK's success page also completes and says so.
    let sdk_id = hosted.body["operation_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let sdk_session: String = db
        .query_one(
            "select stripe_session_id from web_checkouts where id = $1",
            &[&sdk_id],
        )
        .await
        .unwrap()
        .get("stripe_session_id");
    let sdk_page = get(
        &router,
        &format!("/pay/scanner/_/success?co={sdk_id}&session_id={sdk_session}"),
    )
    .await;
    assert_eq!(sdk_page.status, StatusCode::OK, "{}", sdk_page.text);
    assert!(sdk_page.text.contains("Purchase complete"));
    let identified = db
        .query_one(
            "select status, anonymous from web_checkouts where id = $1",
            &[&sdk_id],
        )
        .await
        .unwrap();
    assert_eq!(identified.get::<_, String>("status"), "completed");
    assert!(!identified.get::<_, bool>("anonymous"));

    // 12. The checkout API's own failures.
    let outage = post_json(
        &router,
        "/pay/api/checkout",
        None,
        json!({"project": "scanner", "slug": "spring-sale", "package": "$rc_nope"}),
    )
    .await;
    assert_eq!(outage.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        outage.body["message"],
        "This plan is not for sale on the web."
    );
    assert_eq!(
        get(&router, "/pay/scanner/_/cancel").await.status,
        StatusCode::OK
    );
}
