//! `POST /v1/receipts` with a Stripe app's key against a real database, with a fake Stripe API
//! behind the injected gateway.
//!
//! Mirrors `apps/server/test/stripe.test.ts` ("POST /v1/receipts with X-Platform: stripe", and the
//! two re-post-after-refund cases):
//! - a subscription is read with the app's key and recorded under the Stripe product id, test mode
//!   as sandbox; posting it again records nothing;
//! - a catalog product with the price id wins over the product id;
//! - a Checkout Session in subscription mode records its subscription, in payment mode its one-time
//!   items keyed by the PaymentIntent;
//! - what can never succeed is 400 `7103`, what can is 503 `7101`; a refused key is 500 `7101` and
//!   marks the app's credentials failing; an app without a key is 500 `7101`;
//! - a subscription or a one-time purchase posted again after a refund keeps the refund.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use fr_api::{AppState, StripeFuture, StripeGateway};
use fr_db::{Client, Executor};
use fr_stores::stripe::{StripeRequest, StripeResponse};
use fr_test_support::{TestDb as Database, connect_ready};
use http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

const T0: i64 = 1_788_264_000_000;
const DAY: i64 = 86_400_000;
const PROJECT: &str = "proj_stripe_rcpt";
const KEY: &str = "strp_rcpt_key";
const SUB: &str = "sub_1TestSubscription";

const SEED: &str = include_str!("sqlite/stripe_receipts_seed.sql");

fn at(days: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(T0 + days * DAY).expect("a valid timestamp")
}

fn iso(value: DateTime<Utc>) -> String {
    value.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn secs(value: DateTime<Utc>) -> i64 {
    value.timestamp()
}

// ---- The fake Stripe API -----------------------------------------------------------------------

/// One recorded call: the URL, the authorization header and the `Stripe-Account` header.
type Call = (String, Option<String>, Option<String>);

#[derive(Default)]
struct FakeStripe {
    subscriptions: Mutex<HashMap<String, Value>>,
    sessions: Mutex<HashMap<String, Value>>,
    /// (URL, authorization header, `Stripe-Account` header) of each call.
    calls: Mutex<Vec<Call>>,
    /// Answer every call with this status.
    fail_with: Mutex<Option<u16>>,
}

impl FakeStripe {
    fn put_subscription(&self, subscription: Value) {
        let id = subscription["id"].as_str().expect("an id").to_owned();
        self.subscriptions.lock().unwrap().insert(id, subscription);
    }

    fn put_session(&self, session: Value) {
        let id = session["id"].as_str().expect("an id").to_owned();
        self.sessions.lock().unwrap().insert(id, session);
    }

    fn fail_with(&self, status: Option<u16>) {
        *self.fail_with.lock().unwrap() = status;
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }
}

impl StripeGateway for FakeStripe {
    fn send<'a>(&'a self, request: StripeRequest) -> StripeFuture<'a> {
        Box::pin(async move {
            let header_of = |name: &str| {
                request
                    .headers()
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(name))
                    .map(|(_, value)| value.clone())
            };
            self.calls.lock().unwrap().push((
                request.url.clone(),
                header_of("authorization"),
                header_of("stripe-account"),
            ));
            if let Some(status) = *self.fail_with.lock().unwrap() {
                let kind = if status == 401 {
                    "invalid_request_error"
                } else {
                    "api_error"
                };
                return Ok(StripeResponse::json(
                    status,
                    json!({"error": {"type": kind, "message": "Invalid API Key provided: rk_test_****"}})
                        .to_string(),
                ));
            }
            let path = request
                .url
                .trim_start_matches("https://api.stripe.com")
                .split('?')
                .next()
                .unwrap_or_default()
                .to_owned();
            let found = if let Some(id) = path.strip_prefix("/v1/subscriptions/") {
                self.subscriptions.lock().unwrap().get(id).cloned()
            } else if let Some(id) = path.strip_prefix("/v1/checkout/sessions/") {
                self.sessions.lock().unwrap().get(id).cloned()
            } else {
                None
            };
            Ok(match found {
                Some(object) => StripeResponse::json(200, object.to_string()),
                None => StripeResponse::json(
                    404,
                    r#"{"error":{"type":"invalid_request_error","code":"resource_missing","message":"No such object"}}"#,
                ),
            })
        })
    }
}

// ---- Stripe objects ----------------------------------------------------------------------------

fn invoice(id: &str, subscription: &str, end: DateTime<Utc>, amount: i64, status: &str) -> Value {
    let paid = status == "paid";
    json!({
        "id": id, "object": "invoice", "status": status, "paid": paid,
        "amount_paid": if paid { amount } else { 0 }, "amount_due": amount, "total": amount,
        "currency": "usd", "billing_reason": "subscription_create", "subscription": subscription,
        "period_start": secs(at(0)), "period_end": secs(end),
        "customer_address": { "country": "US" }, "livemode": false,
    })
}

fn price(id: &str, product: &str, amount: i64, interval: &str) -> Value {
    json!({
        "id": id, "object": "price", "product": product, "unit_amount": amount, "currency": "usd",
        "recurring": { "interval": interval, "interval_count": 1 }, "type": "recurring",
        "active": true,
    })
}

fn subscription(id: &str, invoice: Value, end: DateTime<Utc>, status: &str, price: Value) -> Value {
    json!({
        "id": id, "object": "subscription", "status": status, "livemode": false,
        "customer": "cus_TestCustomer1", "created": secs(at(0)), "start_date": secs(at(0)),
        "current_period_start": secs(at(0)), "current_period_end": secs(end),
        "cancel_at_period_end": false, "cancellation_details": { "reason": null },
        "items": { "data": [{ "id": "si_Test1", "price": price, "quantity": 1 }] },
        "latest_invoice": invoice, "metadata": {},
    })
}

/// `bought()`: an active monthly subscription paid at T0.
fn monthly() -> Value {
    subscription(
        SUB,
        invoice("in_1First", SUB, at(30), 999, "paid"),
        at(30),
        "active",
        price("price_1PmMonthly", "prod_ProMonthly", 999, "month"),
    )
}

fn session(id: &str, mode: &str, status: &str, payment_status: &str) -> Value {
    json!({
        "id": id, "object": "checkout.session", "mode": mode, "status": status,
        "payment_status": payment_status, "livemode": false, "customer": "cus_TestCustomer1",
        "metadata": {},
    })
}

fn payment_session(
    id: &str,
    payment_intent: &str,
    price_id: &str,
    product: &str,
    amount: i64,
    currency: &str,
) -> Value {
    let mut value = session(id, "payment", "complete", "paid");
    value["payment_intent"] = json!(payment_intent);
    value["amount_total"] = json!(amount);
    value["currency"] = json!(currency);
    value["line_items"] = json!({ "data": [{
        "id": "li_1",
        "price": { "id": price_id, "object": "price", "product": product, "unit_amount": amount,
                   "currency": currency, "type": "one_time", "active": true },
        "quantity": 1, "amount_total": amount, "amount_tax": 0, "currency": currency,
    }] });
    value
}

// ---- The harness -------------------------------------------------------------------------------

struct Harness {
    db: Database,
    fake: Arc<FakeStripe>,
    now: DateTime<Utc>,
}

impl Harness {
    async fn start() -> Self {
        Self {
            db: Database::start(SEED).await,
            fake: Arc::new(FakeStripe::default()),
            now: at(0),
        }
    }

    fn router(&self) -> Router {
        fr_api::router_with_state(
            AppState::with_clock(self.db.url(), self.now).with_stripe_gateway(self.fake.clone()),
        )
    }

    async fn client(&self) -> Client {
        connect_ready(&self.db.url()).await
    }

    async fn set_credentials(&self, credentials: Value) {
        self.client()
            .await
            .execute(
                "update apps set credentials = $1 where id = 'app_stripe'",
                &[&credentials],
            )
            .await
            .expect("credentials");
    }

    async fn receipt(&self, app_user_id: &str, token: Option<&str>) -> (StatusCode, Value) {
        let mut body = json!({ "app_user_id": app_user_id });
        if let Some(token) = token {
            body["fetch_token"] = json!(token);
        }
        let response = self
            .router()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/receipts")
                    .header("authorization", format!("Bearer {KEY}"))
                    .header("x-platform", "stripe")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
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

    async fn code(&self, token: Option<&str>) -> (StatusCode, Value) {
        let (status, body) = self.receipt("u", token).await;
        (status, body["code"].clone())
    }

    /// The event payloads of one type, oldest first.
    async fn events(&self, kind: &str) -> Vec<Value> {
        self.client()
            .await
            .query(
                "select payload -> 'event' as event from events where project_id = $1 \
                 order by created_at, id",
                &[&PROJECT],
            )
            .await
            .expect("events")
            .iter()
            .map(|row| row.get::<_, Value>("event"))
            .filter(|event| event["type"] == json!(kind))
            .collect()
    }
}

// ---- Subscriptions -----------------------------------------------------------------------------

#[tokio::test]
async fn a_subscription_is_read_with_the_app_key_under_its_product_id_and_test_mode_is_sandbox() {
    let h = Harness::start().await;
    h.fake.put_subscription(monthly());
    let (status, body) = h.receipt("web_user_1", Some(SUB)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let chain = &body["subscriber"]["subscriptions"]["prod_ProMonthly"];
    assert_eq!(chain["store"], json!("stripe"), "{body}");
    assert_eq!(chain["period_type"], json!("normal"));
    assert_eq!(chain["is_sandbox"], json!(true));
    assert_eq!(chain["purchase_date"], json!("2026-09-01T12:00:00Z"));
    assert_eq!(chain["expires_date"], json!("2026-10-01T12:00:00Z"));
    assert_eq!(chain["store_transaction_id"], json!("in_1First"));
    let entitlement = &body["subscriber"]["entitlements"]["pro"];
    assert_eq!(entitlement["product_identifier"], json!("prod_ProMonthly"));
    assert_eq!(entitlement["expires_date"], json!("2026-10-01T12:00:00Z"));
    let initial = h.events("INITIAL_PURCHASE").await;
    assert_eq!(initial.len(), 1);
    let event = &initial[0];
    assert_eq!(event["store"], json!("STRIPE"));
    assert_eq!(event["product_id"], json!("prod_ProMonthly"));
    assert_eq!(event["price"], json!(9.99));
    assert_eq!(event["currency"], json!("USD"));
    assert_eq!(event["environment"], json!("SANDBOX"));
    assert_eq!(event["transaction_id"], json!("in_1First"));
    assert_eq!(event["original_transaction_id"], json!(SUB));
    assert_eq!(event["country_code"], json!("US"));
    assert_eq!(event["app_user_id"], json!("web_user_1"));
    assert_eq!(event["entitlement_ids"], json!(["pro"]));
    let (url, auth, account) = h.fake.calls()[0].clone();
    assert_eq!(
        url,
        format!(
            "https://api.stripe.com/v1/subscriptions/{SUB}?expand%5B%5D=latest_invoice&expand%5B%5D=latest_invoice.discounts&expand%5B%5D=items.data.price.currency_options"
        )
    );
    assert_eq!(auth.as_deref(), Some("Bearer rk_test_receiptsfixturekey"));
    assert_eq!(account, None);

    // Posting it again changes nothing.
    assert_eq!(h.receipt("web_user_1", Some(SUB)).await.0, StatusCode::OK);
    assert_eq!(h.events("INITIAL_PURCHASE").await.len(), 1);
}

#[tokio::test]
async fn a_catalog_price_id_wins_and_a_connected_account_is_sent() {
    let h = Harness::start().await;
    h.set_credentials(json!({"stripe_secret_key": "rk_test_receiptsfixturekey",
                             "stripe_account_id": "acct_1Connected"}))
        .await;
    h.fake.put_subscription(subscription(
        SUB,
        invoice("in_A", SUB, at(365), 7999, "paid"),
        at(365),
        "active",
        price("price_1PyAnnual", "prod_ProAnnual", 7999, "year"),
    ));
    let (status, body) = h.receipt("web_user_1", Some(SUB)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let ids: Vec<&String> = body["subscriber"]["subscriptions"]
        .as_object()
        .expect("subscriptions")
        .keys()
        .collect();
    assert_eq!(ids, vec!["price_1PyAnnual"]);
    assert_eq!(h.fake.calls()[0].2.as_deref(), Some("acct_1Connected"));
}

#[tokio::test]
async fn checkout_sessions_record_their_subscription_or_their_one_time_items() {
    let h = Harness::start().await;
    h.fake.put_subscription(monthly());
    let mut sub_session = session("cs_test_sub", "subscription", "complete", "paid");
    sub_session["subscription"] = json!(SUB);
    h.fake.put_session(sub_session);
    let (status, body) = h.receipt("web_user_1", Some("cs_test_sub")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["subscriber"]["subscriptions"]["prod_ProMonthly"].is_object(),
        "{body}"
    );

    h.fake.put_session(payment_session(
        "cs_test_pay",
        "pi_1Coins",
        "price_1Coins",
        "prod_Coins",
        1200,
        "jpy",
    ));
    let (status, body) = h.receipt("web_user_1", Some("cs_test_pay")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let coins = &body["subscriber"]["non_subscriptions"]["prod_Coins"][0];
    assert_eq!(coins["store"], json!("stripe"), "{body}");
    assert_eq!(coins["store_transaction_id"], json!("pi_1Coins"));
    assert_eq!(coins["is_sandbox"], json!(true));
    assert_eq!(
        body["purchased_products"]["prod_Coins"],
        json!({"should_consume": true})
    );
    // JPY is a zero-decimal currency: 1200 is 1,200 yen.
    let purchase = &h.events("NON_RENEWING_PURCHASE").await[0];
    assert_eq!(purchase["price_in_purchased_currency"], json!(1200));
    assert_eq!(purchase["currency"], json!("JPY"));
    assert!(h.fake.calls().iter().any(|(url, _, _)| {
        url.contains("/v1/checkout/sessions/cs_test_pay?expand%5B%5D=line_items")
    }));
}

#[tokio::test]
async fn what_can_never_succeed_is_400_and_what_can_is_5xx() {
    let h = Harness::start().await;
    let bad = (StatusCode::BAD_REQUEST, json!(7103));
    let later = (StatusCode::SERVICE_UNAVAILABLE, json!(7101));
    assert_eq!(h.code(Some("sub_missing")).await, bad);
    assert_eq!(h.code(Some("pi_123")).await, bad);
    assert_eq!(h.code(None).await, bad);
    h.fake
        .put_session(session("cs_open", "payment", "open", "unpaid"));
    assert_eq!(h.code(Some("cs_open")).await, later);
    h.fake
        .put_session(session("cs_exp", "payment", "expired", "unpaid"));
    assert_eq!(h.code(Some("cs_exp")).await, bad);
    let monthly_price = price("price_1PmMonthly", "prod_ProMonthly", 999, "month");
    h.fake.put_subscription(subscription(
        "sub_inc",
        invoice("in_inc", "sub_inc", at(30), 999, "open"),
        at(30),
        "incomplete",
        monthly_price.clone(),
    ));
    assert_eq!(h.code(Some("sub_inc")).await, later);
    h.fake.put_subscription(subscription(
        "sub_dead",
        invoice("in_dead", "sub_dead", at(30), 999, "void"),
        at(30),
        "incomplete_expired",
        monthly_price,
    ));
    assert_eq!(h.code(Some("sub_dead")).await, bad);
    h.fake.put_subscription(monthly());
    for status in [429, 500, 503] {
        h.fake.fail_with(Some(status));
        assert_eq!(h.code(Some(SUB)).await, later, "Stripe answered {status}");
    }
    h.fake.fail_with(None);
    assert!(h.events("INITIAL_PURCHASE").await.is_empty());
}

#[tokio::test]
async fn a_refused_key_marks_the_credentials_failing_and_a_missing_key_is_500() {
    let h = Harness::start().await;
    h.fake.put_subscription(monthly());
    h.fake.fail_with(Some(401));
    let (status, body) = h.receipt("u", Some(SUB)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], json!(7101));
    let row = h
        .client()
        .await
        .query_one(
            "select credentials_status, credentials_error from apps where id = 'app_stripe'",
            &[],
        )
        .await
        .expect("the app");
    assert_eq!(row.get::<_, Option<String>>(0).as_deref(), Some("failing"));
    assert!(
        row.get::<_, Option<String>>(1)
            .unwrap_or_default()
            .starts_with("Stripe credentials problem")
    );

    h.fake.fail_with(None);
    h.set_credentials(json!({})).await;
    let (status, body) = h.receipt("u", Some(SUB)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], json!(7101));
    assert_eq!(
        body["message"],
        json!("This Stripe app has no API key yet. Add a restricted key in the app's settings.")
    );
}

#[tokio::test]
async fn register_on_invoice_created_counts_a_first_invoice_still_open() {
    let h = Harness::start().await;
    h.set_credentials(json!({"stripe_secret_key": "rk_test_receiptsfixturekey",
                             "register_on": "invoice_created"}))
        .await;
    h.fake.put_subscription(subscription(
        SUB,
        invoice("in_open", SUB, at(30), 999, "open"),
        at(30),
        "incomplete",
        price("price_1PmMonthly", "prod_ProMonthly", 999, "month"),
    ));
    let (status, body) = h.receipt("web_user_1", Some(SUB)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["subscriber"]["entitlements"]["pro"].is_object(),
        "{body}"
    );
}

// ---- Re-posts keep what notifications recorded -------------------------------------------------

#[tokio::test]
async fn a_subscription_posted_again_after_a_refund_keeps_the_refund() {
    let mut h = Harness::start().await;
    h.fake.put_subscription(monthly());
    assert_eq!(h.receipt("web_user_1", Some(SUB)).await.0, StatusCode::OK);
    // What `charge.refunded` recorded.
    let refund_at = at(2);
    h.client()
        .await
        .execute(
            "update subscriptions set refunded_at = $1, expires_date = $1 where store_key = $2",
            &[&refund_at, &SUB],
        )
        .await
        .expect("refund the chain");
    h.now = at(2);
    let (status, body) = h.receipt("web_user_1", Some(SUB)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(h.events("REFUND_REVERSED").await.is_empty());
    let chain = &body["subscriber"]["subscriptions"]["prod_ProMonthly"];
    assert_eq!(chain["refunded_at"], json!(iso(refund_at)), "{body}");
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["expires_date"],
        json!(iso(refund_at))
    );
}

#[tokio::test]
async fn a_one_time_purchase_posted_again_after_a_refund_stays_refunded() {
    let mut h = Harness::start().await;
    h.fake.put_session(payment_session(
        "cs_life",
        "pi_1Life",
        "price_1Lifetime",
        "prod_Lifetime",
        4999,
        "usd",
    ));
    assert_eq!(
        h.receipt("web_user_1", Some("cs_life")).await.0,
        StatusCode::OK
    );
    let refund_at = at(1);
    h.client()
        .await
        .execute(
            "update non_subscriptions set refunded_at = $1 where store_transaction_id = 'pi_1Life'",
            &[&refund_at],
        )
        .await
        .expect("refund the purchase");
    h.now = at(1);
    let (status, body) = h.receipt("web_user_1", Some("cs_life")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(h.events("REFUND_REVERSED").await.is_empty());
    // The lifetime entitlement ended at the refund.
    assert_eq!(
        body["subscriber"]["entitlements"]["pro"]["expires_date"],
        json!(iso(refund_at)),
        "{body}"
    );
}
