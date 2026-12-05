//! `POST /v1/notifications/stripe/{app_id}` and `POST /v1/notifications/stripe-connect` against a
//! real database, with a fake Stripe API behind the injected gateway.
//!
//! The fake answers the re-reads the TypeScript makes: `GET /v1/subscriptions/{id}`,
//! `GET /v1/checkout/sessions/{id}`, `GET /v1/invoices/{id}` and `GET /v1/invoice_payments`. The
//! router is driven with `tower::ServiceExt::oneshot`, exactly like `apple_notifications`.
//!
//! What it proves:
//! - `app_stripe`'s key and webhook secret are only in `apps.secrets` (sealed with the TypeScript
//!   service): every signed event and Stripe re-read below proves the route opened them;
//! - a signed `checkout.session.completed` applies the subscription through the receipt pipeline
//!   (subscription, transaction, INITIAL_PURCHASE, customer info), records `store_notifications`
//!   with type/subtype/environment and moves `apps.last_notification_at`;
//! - the same event id again is `duplicate` and changes nothing;
//! - a full refund of the latest invoice is CANCELLATION(CUSTOMER_SUPPORT) with a negative
//!   transaction and the access end; a partial refund is ignored;
//! - a renewal invoice is RENEWAL at its amount; the same state from another event adds nothing;
//! - a one-time Checkout Session is a NON_RENEWING_PURCHASE keyed by its PaymentIntent, and its full
//!   refund is found through `invoice_payments`;
//! - an unknown purchase is `unknown_purchase` and creates nothing without tracking;
//! - a Stripe 500 is a 500 with the retry body; the retry is processed, then a redelivery is
//!   `duplicate`;
//! - a hosted checkout (`metadata.fr_checkout`) flips its `web_checkouts` row and applies to its
//!   buyer with the offering it presented;
//! - bad signatures, a missing signing secret, a sealed secret and a connected app's own endpoint
//!   answer 400/400/500/ignored, and an unknown or non-Stripe app is 404;
//! - Connect: `account.updated` and `account.application.deauthorized` update the connection row and
//!   record the event for the connected app; an unknown account is `unknown_account`, a platform
//!   event is `ignored`, a bad signature is 400 and a server without platform secrets is 404.

use std::collections::HashMap;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use fr_api::{AppState, StripeConnectConfig, StripeFuture, StripeGateway};
use fr_db::Client;
use fr_db::Executor;
use fr_stores::stripe::{
    StripeRequest, StripeResponse, sign_stripe_payload, verify_stripe_signature,
};
use fr_test_support::{TestDb as TestDatabase, connect_ready};
use http::{HeaderMap, Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

mod forward_common;
use forward_common::{FakeForward, forward_status, set_forward_url};

/// 2026-09-01T12:00:00Z.
const T0: i64 = 1_788_264_000_000;
const DAY: i64 = 86_400_000;
const PROJECT: &str = "proj_stripe";
/// The secret sealed in the TypeScript vector (`tests/vectors/app_secrets_ts.json`): its text predates the rename.
const WHSEC: &str = "whsec_testonlyrevenuedotsigningsecret0000";
const CONNECT_WHSEC: &str = "whsec_testonlyfullrevenueconnectsecret000";
const CONNECT_ACCOUNT: &str = "acct_1Abc123";

const SEED: &str = include_str!("sqlite/stripe_notifications_seed.sql");

fn t0() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(T0).expect("a valid timestamp")
}

fn at(days: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(T0 + days * DAY).expect("a valid timestamp")
}

fn iso(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn secs(value: DateTime<Utc>) -> i64 {
    value.timestamp()
}

// ---- The fake Stripe API -----------------------------------------------------------------------

struct FakeStripe {
    subscriptions: Mutex<HashMap<String, Value>>,
    sessions: Mutex<HashMap<String, Value>>,
    invoices: Mutex<HashMap<String, Value>>,
    /// PaymentIntent → the invoice it paid (the `invoice_payments` answer), or `None`.
    invoice_payments: Mutex<HashMap<String, Option<String>>>,
    calls: Mutex<Vec<String>>,
    fail: AtomicBool,
}

impl FakeStripe {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            subscriptions: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            invoices: Mutex::new(HashMap::new()),
            invoice_payments: Mutex::new(HashMap::new()),
            calls: Mutex::new(Vec::new()),
            fail: AtomicBool::new(false),
        })
    }

    fn put_subscription(&self, id: &str, subscription: Value) {
        self.subscriptions
            .lock()
            .unwrap()
            .insert(id.to_owned(), subscription);
    }

    fn put_session(&self, id: &str, session: Value) {
        self.sessions.lock().unwrap().insert(id.to_owned(), session);
    }

    fn put_invoice(&self, id: &str, invoice: Value) {
        self.invoices.lock().unwrap().insert(id.to_owned(), invoice);
    }

    fn put_invoice_payment(&self, payment_intent: &str, invoice: Option<&str>) {
        self.invoice_payments
            .lock()
            .unwrap()
            .insert(payment_intent.to_owned(), invoice.map(str::to_owned));
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl StripeGateway for FakeStripe {
    fn send<'a>(&'a self, request: StripeRequest) -> StripeFuture<'a> {
        Box::pin(async move {
            self.calls.lock().unwrap().push(request.url.clone());
            if self.fail.load(Ordering::SeqCst) {
                return Ok(StripeResponse::json(
                    500,
                    r#"{"error":{"type":"api_error","message":"busy"}}"#,
                ));
            }
            let path = request
                .url
                .trim_start_matches("https://api.stripe.com")
                .split('?')
                .next()
                .unwrap_or_default();
            let not_found = || -> Result<StripeResponse, String> {
                Ok(StripeResponse::json(
                    404,
                    r#"{"error":{"type":"invalid_request_error","code":"resource_missing","message":"No such object"}}"#,
                ))
            };
            if let Some(id) = path.strip_prefix("/v1/subscriptions/") {
                return Ok(match self.subscriptions.lock().unwrap().get(id) {
                    Some(subscription) => StripeResponse::json(200, subscription.to_string()),
                    None => not_found()?,
                });
            }
            if let Some(id) = path.strip_prefix("/v1/checkout/sessions/") {
                return Ok(match self.sessions.lock().unwrap().get(id) {
                    Some(session) => StripeResponse::json(200, session.to_string()),
                    None => not_found()?,
                });
            }
            if let Some(id) = path.strip_prefix("/v1/invoices/") {
                return Ok(match self.invoices.lock().unwrap().get(id) {
                    Some(invoice) => StripeResponse::json(200, invoice.to_string()),
                    None => not_found()?,
                });
            }
            if path == "/v1/invoice_payments" {
                let marker = "payment[payment_intent]=";
                let payment_intent = request
                    .url
                    .split(marker)
                    .nth(1)
                    .and_then(|rest| rest.split('&').next())
                    .unwrap_or_default()
                    .to_owned();
                let invoice = self
                    .invoice_payments
                    .lock()
                    .unwrap()
                    .get(&payment_intent)
                    .cloned()
                    .flatten();
                let data = invoice
                    .map(|invoice| vec![json!({ "id": "inpay_1", "invoice": invoice })])
                    .unwrap_or_default();
                return Ok(StripeResponse::json(
                    200,
                    json!({ "object": "list", "data": data, "has_more": false }).to_string(),
                ));
            }
            Ok::<StripeResponse, String>(StripeResponse::json(
                404,
                r#"{"error":{"type":"invalid_request_error","message":"No such route"}}"#,
            ))
        })
    }
}

// ---- Stripe objects ----------------------------------------------------------------------------

fn invoice(id: &str, start: DateTime<Utc>, end: DateTime<Utc>, amount: i64) -> Value {
    json!({
        "id": id,
        "object": "invoice",
        "status": "paid",
        "paid": true,
        "amount_paid": amount,
        "amount_due": amount,
        "total": amount,
        "currency": "usd",
        "billing_reason": "subscription_create",
        "subscription": "sub_1TestSubscription",
        "period_start": secs(start),
        "period_end": secs(end),
        "customer_address": { "country": "US" },
        "livemode": false
    })
}

fn subscription(
    id: &str,
    invoice_object: Value,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    status: &str,
    metadata: Value,
) -> Value {
    json!({
        "id": id,
        "object": "subscription",
        "status": status,
        "livemode": false,
        "customer": "cus_TestCustomer1",
        "created": secs(start),
        "start_date": secs(start),
        "current_period_start": secs(start),
        "current_period_end": secs(end),
        "cancel_at_period_end": false,
        "cancellation_details": { "reason": null },
        "items": { "data": [{
            "id": "si_Test1",
            "price": {
                "id": "price_1PmMonthly",
                "object": "price",
                "product": "prod_ProMonthly",
                "unit_amount": 999,
                "currency": "usd",
                "recurring": { "interval": "month", "interval_count": 1 },
                "type": "recurring",
                "active": true
            },
            "quantity": 1
        }] },
        "latest_invoice": invoice_object,
        "metadata": metadata
    })
}

fn paid_subscription(
    id: &str,
    invoice_id: &str,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    amount: i64,
    metadata: Value,
) -> Value {
    let inv = invoice(invoice_id, start, end, amount);
    let mut inv = inv.clone();
    inv["subscription"] = json!(id);
    subscription(id, inv, start, end, "active", metadata)
}

fn subscription_session(id: &str, subscription_id: &str, metadata: Value) -> Value {
    json!({
        "id": id,
        "object": "checkout.session",
        "mode": "subscription",
        "status": "complete",
        "payment_status": "paid",
        "livemode": false,
        "customer": "cus_TestCustomer1",
        "subscription": subscription_id,
        "metadata": metadata
    })
}

fn payment_session(id: &str, payment_intent: &str, metadata: Value) -> Value {
    json!({
        "id": id,
        "object": "checkout.session",
        "mode": "payment",
        "status": "complete",
        "payment_status": "paid",
        "livemode": false,
        "customer": "cus_TestCustomer1",
        "payment_intent": payment_intent,
        "amount_total": 4999,
        "currency": "usd",
        "metadata": metadata,
        "line_items": { "data": [{
            "id": "li_1",
            "price": {
                "id": "price_1Lifetime",
                "object": "price",
                "product": "prod_Lifetime",
                "unit_amount": 4999,
                "currency": "usd",
                "type": "one_time",
                "active": true
            },
            "quantity": 1,
            "amount_total": 4999,
            "amount_tax": 0,
            "currency": "usd"
        }] }
    })
}

fn event(
    id: &str,
    event_type: &str,
    object: Value,
    created: DateTime<Utc>,
    livemode: bool,
) -> Value {
    json!({
        "id": id,
        "object": "event",
        "type": event_type,
        "created": secs(created),
        "livemode": livemode,
        "data": { "object": object }
    })
}

fn charge(
    invoice_id: Option<&str>,
    payment_intent: Option<&str>,
    amount: i64,
    refunded: i64,
    refunded_at: DateTime<Utc>,
) -> Value {
    json!({
        "id": "ch_1Test",
        "object": "charge",
        "amount": amount,
        "amount_refunded": refunded,
        "refunded": refunded >= amount,
        "currency": "usd",
        "livemode": false,
        "invoice": invoice_id,
        "payment_intent": payment_intent,
        "refunds": { "data": [{
            "id": "re_1Test",
            "amount": refunded,
            "created": secs(refunded_at),
            "status": "succeeded"
        }] }
    })
}

// ---- Requests ----------------------------------------------------------------------------------

/// Key A of `fr-secrets/vectors/vectors.json`: `apps.secrets` of `app_stripe` is sealed with it.
const SECRETS_KEY: &str = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";

fn router(url: &str, now: DateTime<Utc>, fake: &Arc<FakeStripe>, connect: bool) -> Router {
    let mut state = AppState::with_clock(url, now)
        .with_encryption_key(Some(SECRETS_KEY.to_owned()))
        .with_stripe_gateway(fake.clone());
    if connect {
        state = state.with_stripe_connect(Some(StripeConnectConfig {
            client_id: Some("ca_OurClient".to_owned()),
            secret_key: Some("sk_live_platform".to_owned()),
            test_secret_key: Some("sk_test_platform".to_owned()),
            webhook_secrets: vec![CONNECT_WHSEC.to_owned()],
        }));
    }
    fr_api::router_with_state(state)
}

async fn post(
    router: &Router,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (StatusCode, HeaderMap, Value) {
    let mut request = Request::builder().method(Method::POST).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut response = router
        .clone()
        .oneshot(
            request
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    // The forwards queued for after the answer (`flushStoreForwards()`).
    for job in fr_api::take_deferred(&mut response) {
        job.await;
    }
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, headers, body)
}

async fn notify(
    router: &Router,
    app: &str,
    event: &Value,
    secret: &str,
    now: DateTime<Utc>,
) -> (StatusCode, Value) {
    let raw = serde_json::to_string(event).expect("an event");
    let header = sign_stripe_payload(secret, &raw, now.timestamp());
    let (status, _, body) = post(
        router,
        &format!("/v1/notifications/stripe/{app}"),
        &[("stripe-signature", &header)],
        &raw,
    )
    .await;
    (status, body)
}

async fn notify_connect(
    router: &Router,
    event: &Value,
    secret: &str,
    now: DateTime<Utc>,
) -> (StatusCode, Value) {
    let raw = serde_json::to_string(event).expect("an event");
    let header = sign_stripe_payload(secret, &raw, now.timestamp());
    let (status, _, body) = post(
        router,
        "/v1/notifications/stripe-connect",
        &[("stripe-signature", &header)],
        &raw,
    )
    .await;
    (status, body)
}

async fn get(router: &Router, path: &str, headers: &[(&str, &str)]) -> (StatusCode, Value) {
    let mut request = Request::builder().method(Method::GET).uri(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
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

// ---- Database assertions -----------------------------------------------------------------------

async fn notification(
    client: &Client,
    id: &str,
) -> Option<(
    Option<DateTime<Utc>>,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
)> {
    client
        .query_opt(
            "select processed_at, type, subtype, environment, rejected from store_notifications where id = $1",
            &[&id],
        )
        .await
        .expect("a notification row")
        .map(|row| {
            (
                row.get("processed_at"),
                row.get("type"),
                row.get("subtype"),
                row.get("environment"),
                row.get("rejected"),
            )
        })
}

async fn event_types(client: &Client, customer: &str) -> Vec<String> {
    let mut types: Vec<String> = client
        .query(
            "select payload -> 'event' as event from events \
             where project_id = $1 and customer_id = $2 order by event_timestamp_ms, id",
            &[&PROJECT, &customer],
        )
        .await
        .expect("events")
        .iter()
        .map(|row| row.get::<_, Value>("event"))
        .filter_map(|event| event.get("type").and_then(Value::as_str).map(str::to_owned))
        .collect();
    types.sort();
    types
}

async fn transactions(client: &Client, customer: &str) -> Vec<(String, f64)> {
    client
        .query(
            "select kind, coalesce(revenue_usd, 0) as revenue from transactions \
             where project_id = $1 and customer_id = $2 order by created_at, id",
            &[&PROJECT, &customer],
        )
        .await
        .expect("transactions")
        .iter()
        .map(|row| (row.get("kind"), row.get("revenue")))
        .collect()
}

async fn subscription_row(
    client: &Client,
    store_key: &str,
) -> Option<(
    String,
    String,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    Option<String>,
)> {
    client
        .query_opt(
            "select product_identifier, store_transaction_id, expires_date, refunded_at, presented_offering_id \
             from subscriptions where project_id = $1 and store = 'stripe' and store_key = $2",
            &[&PROJECT, &store_key],
        )
        .await
        .expect("a subscription row")
        .map(|row| {
            (
                row.get("product_identifier"),
                row.get("store_transaction_id"),
                row.get("expires_date"),
                row.get("refunded_at"),
                row.get("presented_offering_id"),
            )
        })
}

async fn last_notification(client: &Client, app: &str) -> Option<DateTime<Utc>> {
    client
        .query_one(
            "select last_notification_at from apps where id = $1",
            &[&app],
        )
        .await
        .expect("last_notification_at")
        .get(0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stripe_notifications_follow_the_typescript_routes() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("apply the Stripe notification seed");

    let fake = FakeStripe::new();
    fake.put_invoice("in_1First", {
        let mut inv = invoice("in_1First", t0(), at(30), 999);
        inv["subscription"] = json!("sub_1TestSubscription");
        inv
    });
    fake.put_subscription(
        "sub_1TestSubscription",
        paid_subscription(
            "sub_1TestSubscription",
            "in_1First",
            t0(),
            at(30),
            999,
            json!({ "app_user_id": "web_user_1" }),
        ),
    );
    fake.put_session(
        "cs_sub",
        subscription_session("cs_sub", "sub_1TestSubscription", json!({})),
    );

    // 1. A first subscription through a completed Checkout Session.
    let now = t0();
    let app = router(&url, now, &fake, true);
    let first = event(
        "evt_cs_sub",
        "checkout.session.completed",
        fake.sessions.lock().unwrap()["cs_sub"].clone(),
        now,
        false,
    );
    let (status, body) = notify(&app, "app_stripe", &first, WHSEC, now).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "status": "processed" }));
    let row = notification(&client, "stripe_app_stripe_evt_cs_sub")
        .await
        .expect("the notification row");
    assert!(row.0.is_some());
    assert_eq!(row.1.as_deref(), Some("checkout.session.completed"));
    assert_eq!(row.2.as_deref(), Some("cs_sub"));
    assert_eq!(row.3.as_deref(), Some("sandbox"));
    assert!(!row.4);
    assert_eq!(last_notification(&client, "app_stripe").await, Some(now));
    let subscription = subscription_row(&client, "sub_1TestSubscription")
        .await
        .expect("the subscription");
    assert_eq!(subscription.0, "prod_ProMonthly");
    assert_eq!(subscription.1, "in_1First");
    assert_eq!(subscription.2, Some(at(30)));
    assert_eq!(subscription.3, None);
    assert_eq!(
        event_types(&client, "cus_web").await,
        vec!["INITIAL_PURCHASE"]
    );
    assert_eq!(
        transactions(&client, "cus_web").await,
        vec![("purchase".to_owned(), 9.99)]
    );
    let (status, info) = get(
        &app,
        "/v1/subscribers/web_user_1",
        &[("authorization", "Bearer strp_stripe_key")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{info}");
    assert_eq!(
        info["subscriber"]["subscriptions"]["prod_ProMonthly"]["expires_date"],
        json!(iso(at(30)))
    );
    assert_eq!(
        info["subscriber"]["entitlements"]["pro"]["product_identifier"],
        json!("prod_ProMonthly")
    );

    // The same event again is a duplicate: one row, one transaction, one event.
    let (status, body) = notify(&app, "app_stripe", &first, WHSEC, now).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "status": "duplicate" }));
    assert_eq!(
        event_types(&client, "cus_web").await,
        vec!["INITIAL_PURCHASE"]
    );
    assert_eq!(transactions(&client, "cus_web").await.len(), 1);
    let rows: i64 = client
        .query_one(
            "select count(*) from store_notifications where app_id = 'app_stripe' and rejected = false",
            &[],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(rows, 1);

    // 2. A partial refund leaves the purchase alone; a full one ends access at its moment.
    let early = at(2);
    let early_router = router(&url, early, &fake, true);
    let partial = event(
        "evt_partial",
        "charge.refunded",
        charge(Some("in_1First"), None, 999, 500, early),
        early,
        false,
    );
    assert_eq!(
        notify(&early_router, "app_stripe", &partial, WHSEC, early)
            .await
            .1,
        json!({ "status": "ignored" })
    );
    let refund = event(
        "evt_refund",
        "charge.refunded",
        charge(Some("in_1First"), None, 999, 999, early),
        early,
        false,
    );
    let (status, body) = notify(&early_router, "app_stripe", &refund, WHSEC, early).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "status": "processed" }));
    let subscription = subscription_row(&client, "sub_1TestSubscription")
        .await
        .expect("the subscription");
    assert_eq!(subscription.2, Some(early));
    assert_eq!(subscription.3, Some(early));
    let types = event_types(&client, "cus_web").await;
    assert!(types.contains(&"CANCELLATION".to_owned()), "{types:?}");
    assert_eq!(
        transactions(&client, "cus_web").await,
        vec![("purchase".to_owned(), 9.99), ("refund".to_owned(), -9.99)]
    );
    assert!(
        fake.calls()
            .iter()
            .any(|call| call.contains("/v1/invoices/in_1First"))
    );

    // 3. A renewal invoice is RENEWAL at its amount; the same state again adds nothing.
    let renewal = at(30);
    fake.put_invoice("in_2", {
        let mut inv = invoice("in_2", renewal, at(60), 899);
        inv["subscription"] = json!("sub_1TestSubscription");
        inv["billing_reason"] = json!("subscription_cycle");
        inv
    });
    fake.put_subscription(
        "sub_1TestSubscription",
        paid_subscription(
            "sub_1TestSubscription",
            "in_2",
            renewal,
            at(60),
            899,
            json!({ "app_user_id": "web_user_1" }),
        ),
    );
    let renewal_router = router(&url, renewal, &fake, true);
    let paid = event(
        "evt_paid_2",
        "invoice.paid",
        json!({ "id": "in_2", "object": "invoice", "subscription": "sub_1TestSubscription" }),
        renewal,
        false,
    );
    let (status, body) = notify(&renewal_router, "app_stripe", &paid, WHSEC, renewal).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "status": "processed" }));
    let types = event_types(&client, "cus_web").await;
    assert!(types.contains(&"RENEWAL".to_owned()), "{types:?}");
    assert_eq!(
        transactions(&client, "cus_web").await.last().cloned(),
        Some(("renewal".to_owned(), 8.99))
    );
    let same_state = event(
        "evt_updated_same",
        "customer.subscription.updated",
        fake.subscriptions.lock().unwrap()["sub_1TestSubscription"].clone(),
        renewal,
        false,
    );
    assert_eq!(
        notify(&renewal_router, "app_stripe", &same_state, WHSEC, renewal)
            .await
            .1,
        json!({ "status": "processed" })
    );
    assert_eq!(
        event_types(&client, "cus_web")
            .await
            .iter()
            .filter(|event| *event == "RENEWAL")
            .count(),
        1
    );

    // 4. A one-time Checkout Session, then its refund found through `invoice_payments`.
    fake.put_session(
        "cs_life",
        payment_session(
            "cs_life",
            "pi_1Life",
            json!({ "app_user_id": "web_user_1" }),
        ),
    );
    fake.put_invoice_payment("pi_1Life", None);
    let life = at(31);
    let life_router = router(&url, life, &fake, true);
    let purchase = event(
        "evt_life",
        "checkout.session.completed",
        fake.sessions.lock().unwrap()["cs_life"].clone(),
        life,
        false,
    );
    assert_eq!(
        notify(&life_router, "app_stripe", &purchase, WHSEC, life)
            .await
            .1,
        json!({ "status": "processed" })
    );
    let one_time: (String, String, bool) = {
        let row = client
            .query_one(
                "select product_identifier, store_transaction_id, is_sandbox from non_subscriptions \
                 where project_id = $1 and store = 'stripe' and store_transaction_id = 'pi_1Life'",
                &[&PROJECT],
            )
            .await
            .expect("the one-time purchase");
        (row.get(0), row.get(1), row.get(2))
    };
    assert_eq!(
        one_time,
        ("prod_Lifetime".to_owned(), "pi_1Life".to_owned(), true)
    );
    assert!(
        event_types(&client, "cus_web")
            .await
            .contains(&"NON_RENEWING_PURCHASE".to_owned())
    );
    let life_refund = event(
        "evt_life_refund",
        "charge.refunded",
        charge(None, Some("pi_1Life"), 4999, 4999, at(32)),
        at(32),
        false,
    );
    assert_eq!(
        notify(&life_router, "app_stripe", &life_refund, WHSEC, life)
            .await
            .1,
        json!({ "status": "processed" })
    );
    assert!(
        fake.calls()
            .iter()
            .any(|call| call.contains("/v1/invoice_payments"))
    );

    // 5. Unknown purchases are ignored unless the app tracks new purchases.
    fake.put_invoice("in_unknown", {
        let mut inv = invoice("in_unknown", t0(), at(30), 999);
        inv["subscription"] = json!("sub_unknown");
        inv
    });
    fake.put_subscription(
        "sub_unknown",
        paid_subscription("sub_unknown", "in_unknown", t0(), at(30), 999, json!({})),
    );
    fake.put_session(
        "cs_unknown",
        subscription_session("cs_unknown", "sub_unknown", json!({})),
    );
    let unknown = event(
        "evt_unknown",
        "checkout.session.completed",
        fake.sessions.lock().unwrap()["cs_unknown"].clone(),
        t0(),
        false,
    );
    assert_eq!(
        notify(&app, "app_notrack", &unknown, WHSEC, t0()).await.1,
        json!({ "status": "unknown_purchase" })
    );
    let created: i64 = client
        .query_one(
            "select count(*) from subscriptions where store_key = 'sub_unknown'",
            &[],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(created, 0);
    assert_eq!(last_notification(&client, "app_notrack").await, None);

    // 6. A Stripe outage is a 500 so Stripe retries; the retry is processed.
    fake.put_invoice("in_3", {
        let mut inv = invoice("in_3", at(60), at(90), 999);
        inv["subscription"] = json!("sub_1TestSubscription");
        inv["billing_reason"] = json!("subscription_cycle");
        inv
    });
    fake.put_subscription(
        "sub_1TestSubscription",
        paid_subscription(
            "sub_1TestSubscription",
            "in_3",
            at(60),
            at(90),
            999,
            json!({ "app_user_id": "web_user_1" }),
        ),
    );
    let outage = at(60);
    let outage_router = router(&url, outage, &fake, true);
    fake.fail.store(true, Ordering::SeqCst);
    let retry = event(
        "evt_retry",
        "invoice.paid",
        json!({ "id": "in_3", "object": "invoice", "subscription": "sub_1TestSubscription" }),
        outage,
        false,
    );
    let (status, body) = notify(&outage_router, "app_stripe", &retry, WHSEC, outage).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["code"], json!(7101));
    let row = notification(&client, "stripe_app_stripe_evt_retry")
        .await
        .expect("the failed row");
    assert!(row.0.is_none());
    fake.fail.store(false, Ordering::SeqCst);
    assert_eq!(
        notify(&outage_router, "app_stripe", &retry, WHSEC, outage)
            .await
            .1,
        json!({ "status": "processed" })
    );
    assert_eq!(
        notify(&outage_router, "app_stripe", &retry, WHSEC, outage)
            .await
            .1,
        json!({ "status": "duplicate" })
    );

    // 7. A FullRevenue hosted checkout completes its web_checkouts row through the store path.
    fake.put_invoice("in_web", {
        let mut inv = invoice("in_web", t0(), at(30), 999);
        inv["subscription"] = json!("sub_web");
        inv
    });
    fake.put_subscription(
        "sub_web",
        paid_subscription("sub_web", "in_web", t0(), at(30), 999, json!({})),
    );
    fake.put_session(
        "cs_web",
        subscription_session("cs_web", "sub_web", json!({ "fr_checkout": "wco_1" })),
    );
    let web = event(
        "evt_web",
        "checkout.session.completed",
        fake.sessions.lock().unwrap()["cs_web"].clone(),
        t0(),
        false,
    );
    assert_eq!(
        notify(&app, "app_stripe", &web, WHSEC, t0()).await.1,
        json!({ "status": "processed" })
    );
    let checkout: (String, Option<DateTime<Utc>>, Option<String>) = {
        let row = client
            .query_one(
                "select status, completed_at, email from web_checkouts where id = 'wco_1'",
                &[],
            )
            .await
            .expect("the checkout");
        (row.get(0), row.get(1), row.get(2))
    };
    assert_eq!(checkout.0, "completed");
    assert_eq!(checkout.1, Some(t0()));
    assert_eq!(checkout.2.as_deref(), Some("buyer@example.com"));
    let web_subscription = subscription_row(&client, "sub_web")
        .await
        .expect("the web subscription");
    assert_eq!(web_subscription.4.as_deref(), Some("pro"));
    let (status, info) = get(
        &app,
        "/v1/subscribers/web_user_7",
        &[("authorization", "Bearer strp_stripe_key")],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{info}");
    assert_eq!(
        info["subscriber"]["entitlements"]["pro"]["expires_date"],
        json!(iso(at(30)))
    );

    // 8. Signature and app checks.
    let unsigned = post(
        &app,
        "/v1/notifications/stripe/app_stripe",
        &[],
        &serde_json::to_string(&first).unwrap(),
    )
    .await;
    assert_eq!(unsigned.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        unsigned.2["message"],
        json!("The Stripe-Signature header is missing.")
    );
    let rejected: (bool, Option<String>, Option<DateTime<Utc>>) = {
        let row = client
            .query_one(
                "select rejected, error, processed_at from store_notifications \
                 where app_id = 'app_stripe' and rejected = true order by created_at desc limit 1",
                &[],
            )
            .await
            .expect("the rejected row");
        (row.get(0), row.get(1), row.get(2))
    };
    assert!(rejected.0);
    assert!(
        rejected
            .1
            .as_deref()
            .is_some_and(|error| error.starts_with("rejected: "))
    );
    assert!(rejected.2.is_some());

    // A wrong secret is a rejected request and never takes the event id it claims.
    let forged = event(
        "evt_wrong_secret",
        "customer.subscription.updated",
        json!({ "id": "sub_1TestSubscription" }),
        t0(),
        false,
    );
    let (status, body) = notify(&app, "app_stripe", &forged, "whsec_wrong", t0()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], json!(7000));
    assert!(
        body["message"]
            .as_str()
            .expect("a message")
            .contains("No signature")
    );
    let claimed: i64 = client
        .query_one(
            "select count(*) from store_notifications where id = 'stripe_app_stripe_evt_wrong_secret'",
            &[],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(claimed, 0);

    // Signed with the app's secret but not an event: its own invalid row and 400.
    let raw = r#"{"hello":"world"}"#;
    let header = sign_stripe_payload(WHSEC, raw, t0().timestamp());
    let (status, _, body) = post(
        &app,
        "/v1/notifications/stripe/app_stripe",
        &[("stripe-signature", &header)],
        raw,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["message"], json!("The body is not a Stripe event."));
    let invalid: (Option<String>, Option<DateTime<Utc>>) = {
        let row = client
            .query_one(
                "select error, processed_at from store_notifications \
                 where app_id = 'app_stripe' and id like 'stripe_app_stripe_invalid_%' limit 1",
                &[],
            )
            .await
            .expect("the invalid row");
        (row.get(0), row.get(1))
    };
    assert_eq!(
        invalid.0.as_deref(),
        Some("The body is not a Stripe event.")
    );
    assert!(invalid.1.is_none());

    fake.put_session(
        "cs_no_secret",
        subscription_session("cs_no_secret", "sub_1TestSubscription", json!({})),
    );
    let no_secret = event(
        "evt_no_secret",
        "checkout.session.completed",
        fake.sessions.lock().unwrap()["cs_no_secret"].clone(),
        t0(),
        false,
    );
    let (status, body) = notify(&app, "app_nosecret", &no_secret, WHSEC, t0()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["message"],
        json!("Add the webhook signing secret (whsec_…) in the app's settings.")
    );
    let (status, body) = notify(&app, "app_sealed", &no_secret, WHSEC, t0()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["code"], json!(7101));
    let (status, body) = notify(&app, "app_flag", &no_secret, WHSEC, t0()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], json!("ignored"));
    assert!(
        body["message"]
            .as_str()
            .expect("message")
            .contains("Connect endpoint")
    );
    let (status, body) = notify(&app, "app_test", &no_secret, WHSEC, t0()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        json!({ "code": 7259, "message": "No Stripe app with this id." })
    );
    let (status, body) = notify(&app, "app_missing", &no_secret, WHSEC, t0()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // 9. Connect: account.updated, deauthorization, unknown account and a platform event.
    let connect_now = t0();
    let connect_router = router(&url, connect_now, &fake, true);
    let updated = {
        let mut value = event(
            "evt_account_updated",
            "account.updated",
            json!({
                "id": CONNECT_ACCOUNT,
                "object": "account",
                "charges_enabled": true,
                "details_submitted": true,
                "email": "owner@scanner.example"
            }),
            connect_now,
            true,
        );
        value["account"] = json!(CONNECT_ACCOUNT);
        value
    };
    let (status, body) =
        notify_connect(&connect_router, &updated, CONNECT_WHSEC, connect_now).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "status": "processed" }));
    let connection: (bool, bool, String) = {
        let row = client
            .query_one(
                "select charges_enabled, details_submitted, status from stripe_connections where app_id = 'app_connect'",
                &[],
            )
            .await
            .expect("the connection");
        (row.get(0), row.get(1), row.get(2))
    };
    assert_eq!(connection, (true, true, "connected".to_owned()));
    let row = notification(&client, "stripe_app_connect_evt_account_updated")
        .await
        .expect("the Connect row");
    assert!(row.0.is_some());
    assert_eq!(row.1.as_deref(), Some("account.updated"));
    assert_eq!(row.2, None);
    assert_eq!(row.3.as_deref(), Some("production"));

    let deauth = {
        let mut value = event(
            "evt_deauth",
            "account.application.deauthorized",
            json!({ "id": "ca_OurClient", "object": "application" }),
            connect_now,
            true,
        );
        value["account"] = json!(CONNECT_ACCOUNT);
        value
    };
    let (status, body) = notify_connect(&connect_router, &deauth, CONNECT_WHSEC, connect_now).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "status": "disconnected" }));
    let connection: (String, Option<String>, Option<DateTime<Utc>>) = {
        let row = client
            .query_one(
                "select status, account_hash, disconnected_at from stripe_connections where app_id = 'app_connect'",
                &[],
            )
            .await
            .expect("the connection");
        (row.get(0), row.get(1), row.get(2))
    };
    assert_eq!(connection.0, "disconnected");
    assert_eq!(connection.1, None);
    assert_eq!(connection.2, Some(connect_now));
    let credentials: Value = client
        .query_one("select credentials from apps where id = 'app_connect'", &[])
        .await
        .expect("credentials")
        .get(0);
    assert_eq!(credentials.get("stripe_connect_mode"), None);

    let unknown_account = {
        let mut value = event(
            "evt_unknown_account",
            "invoice.paid",
            json!({ "id": "in_1", "subscription": "sub_1" }),
            connect_now,
            true,
        );
        value["account"] = json!("acct_9Unknown");
        value
    };
    assert_eq!(
        notify_connect(
            &connect_router,
            &unknown_account,
            CONNECT_WHSEC,
            connect_now
        )
        .await
        .1,
        json!({ "status": "unknown_account" })
    );
    let platform_event = event(
        "evt_platform",
        "invoice.paid",
        json!({ "id": "in_1" }),
        connect_now,
        true,
    );
    assert_eq!(
        notify_connect(&connect_router, &platform_event, CONNECT_WHSEC, connect_now)
            .await
            .1,
        json!({ "status": "ignored" })
    );
    let raw = serde_json::to_string(&updated).expect("an event");
    let (status, _, body) = post(
        &connect_router,
        "/v1/notifications/stripe-connect",
        &[("stripe-signature", "t=1,v1=deadbeef")],
        &raw,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], json!(7000));

    // 10. A server without Connect platform secrets answers 404.
    let no_connect = router(&url, connect_now, &fake, false);
    let (status, body) = notify_connect(&no_connect, &updated, CONNECT_WHSEC, connect_now).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        json!({ "code": 7259, "message": "Stripe Connect is not set up on this server." })
    );

    // The signatures this test produced verify with the same helper the route uses.
    let raw = serde_json::to_string(&first).expect("an event");
    assert!(
        verify_stripe_signature(
            &raw,
            Some(&sign_stripe_payload(WHSEC, &raw, t0().timestamp())),
            WHSEC,
            t0().timestamp(),
            300
        )
        .is_ok()
    );
}

// ---- Forwarding (`apps.notification_forward_url`) -------------------------------------------------

async fn forwarding_setup(
    edition: fr_api::Edition,
    forward_url: &str,
) -> (TestDatabase, Client, Router, Arc<FakeForward>) {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(SEED)
        .await
        .expect("apply the Stripe notification seed");
    set_forward_url(&client, "app_stripe", forward_url).await;
    let forward = FakeForward::answering(200);
    let state = AppState::with_clock(&url, t0())
        .with_edition(edition)
        .with_encryption_key(Some(SECRETS_KEY.to_owned()))
        .with_stripe_gateway(FakeStripe::new())
        .with_export_transport(forward.clone());
    (database, client, fr_api::router_with_state(state), forward)
}

/// `forwardStoreNotification`: a new event's raw body goes to the forward URL with the JSON content
/// type and its `stripe-signature`; the answer is recorded and a redelivery is not forwarded again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_stripe_event_is_forwarded_once_with_its_signature() {
    let (_database, client, app, forward) = forwarding_setup(
        fr_api::Edition::SelfHosted,
        "https://forward.example.com/stripe",
    )
    .await;
    let created = event(
        "evt_fwd_1",
        "customer.created",
        json!({ "id": "cus_fwd" }),
        t0(),
        false,
    );
    let raw = serde_json::to_string(&created).unwrap();
    let signature = sign_stripe_payload(WHSEC, &raw, t0().timestamp());
    let (status, _, body) = post(
        &app,
        "/v1/notifications/stripe/app_stripe",
        &[("stripe-signature", &signature)],
        &raw,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let requests = forward.requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].url, "https://forward.example.com/stripe");
    assert_eq!(requests[0].body, raw);
    assert_eq!(
        requests[0].headers,
        vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            ("stripe-signature".to_owned(), signature.clone()),
        ]
    );
    assert_eq!(
        forward_status(&client, "stripe_app_stripe_evt_fwd_1").await,
        Some(200)
    );

    let (status, _, body) = post(
        &app,
        "/v1/notifications/stripe/app_stripe",
        &[("stripe-signature", &signature)],
        &raw,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "status": "duplicate" }));
    assert_eq!(forward.requests().len(), 1, "a duplicate is not forwarded");

    // An unsigned body is a rejected request: never forwarded.
    let (status, body) = notify(&app, "app_stripe", &created, "whsec_wrong", t0()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(forward.requests().len(), 1);
}

/// A row left failed is processed again in place; only the insert forwarded, and its answer stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retried_stripe_event_is_not_forwarded_again() {
    let (_database, client, app, forward) = forwarding_setup(
        fr_api::Edition::SelfHosted,
        "https://forward.example.com/stripe",
    )
    .await;
    client
        .execute(
            "insert into store_notifications (id, project_id, app_id, store, body, error, \
             forward_status, created_at) values ($1, $2, 'app_stripe', 'stripe', '{}', 'boom', 504, $3)",
            &[&"stripe_app_stripe_evt_fwd_2", &PROJECT, &t0()],
        )
        .await
        .unwrap();
    let created = event(
        "evt_fwd_2",
        "customer.created",
        json!({ "id": "cus_fwd" }),
        t0(),
        false,
    );
    let (status, body) = notify(&app, "app_stripe", &created, WHSEC, t0()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(forward.requests().is_empty());
    assert_eq!(
        forward_status(&client, "stripe_app_stripe_evt_fwd_2").await,
        Some(504)
    );
    let row = notification(&client, "stripe_app_stripe_evt_fwd_2")
        .await
        .expect("the row");
    assert!(row.0.is_some(), "processed this time");
}

/// On Cloud, a private forward URL is refused by the outbound guard: 0, and no request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_stripe_forward_url_records_no_answer() {
    let (_database, client, app, forward) =
        forwarding_setup(fr_api::Edition::Cloud, "https://192.168.1.20/stripe").await;
    let created = event(
        "evt_fwd_3",
        "customer.created",
        json!({ "id": "cus_fwd" }),
        t0(),
        false,
    );
    let (status, body) = notify(&app, "app_stripe", &created, WHSEC, t0()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(forward.requests().is_empty());
    assert_eq!(
        forward_status(&client, "stripe_app_stripe_evt_fwd_3").await,
        Some(0)
    );
}
