#![recursion_limit = "512"]
#![allow(dead_code)]

//! The three dunning emails of FullRevenue's own Stripe account, through the signed webhook.
//!
//! Source, ported literally: `apps/server/src/services/billing/webhook.ts` (`notice`,
//! `upsertInvoice`, the `unpaid` branch of `syncLocked`) and `billingPaymentEmail` in
//! `apps/server/src/mail/templates.ts`.
//!
//! What it proves: an open invoice after a failed attempt sends the "payment failed" email once
//! (a redelivered event sends nothing); the status change to `unpaid` sends the pause copy once;
//! the invoice paid afterwards sends the recovery email once, and only because a failed one went
//! out first. Each mail carries the Billing page link and the invoice link when Stripe has one.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};

use fr_api::{AppState, MailFuture, Mailer, OutgoingMail, StripeFuture, StripeGateway};
use fr_db::Client;
use fr_db::Executor;
use fr_stores::stripe::{StripeMethod, StripeRequest, StripeResponse};
use fr_test_support::{TestDb, connect_ready};
use tower::ServiceExt;

/// The fixed request time (`2026-09-01T12:00:00Z`), which is also the webhook signature's clock.
const NOW: &str = "2026-09-01T12:00:00Z";
const SIGNING_KEY: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
const WEBHOOK_SECRET: &str = "whsec_billing";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- The fakes -------------------------------------------------------------------------------

/// Subscriptions answer what the test set; invoices come from a table by id.
struct FakeStripe {
    subscriptions: Mutex<Value>,
    invoices: Mutex<HashMap<String, Value>>,
}

impl FakeStripe {
    fn new() -> Self {
        Self {
            subscriptions: Mutex::new(json!({"data": [], "has_more": false})),
            invoices: Mutex::new(HashMap::new()),
        }
    }

    fn subscription(&self, status: &str, latest_invoice: &str) {
        *self.subscriptions.lock().unwrap() = json!({
            "data": [{
                "id": "sub_dun",
                "status": status,
                "created": 1,
                "cancel_at_period_end": false,
                "items": {"data": [{"current_period_end": 1_790_000_000}]},
                "latest_invoice": latest_invoice,
                "metadata": {"fullrevenue_user_id": "usr_dun"},
            }],
            "has_more": false,
        });
    }

    fn invoice(&self, id: &str, status: &str, amount_due: i64, amount_paid: i64, attempt: i64) {
        self.invoices.lock().unwrap().insert(
            id.to_owned(),
            json!({
                "id": id,
                "customer": "cus_dun",
                "number": format!("RD-{id}"),
                "status": status,
                "amount_due": amount_due,
                "amount_paid": amount_paid,
                "attempt_count": attempt,
                "currency": "usd",
                "created": 1_788_264_000,
                "hosted_invoice_url": format!("https://invoice.stripe.test/{id}"),
            }),
        );
    }
}

impl StripeGateway for FakeStripe {
    fn send<'a>(&'a self, request: StripeRequest) -> StripeFuture<'a> {
        let subscriptions = self.subscriptions.lock().unwrap().clone();
        let invoices = self.invoices.lock().unwrap().clone();
        Box::pin(async move {
            let url = request.url.clone();
            let path = url
                .strip_prefix("https://api.stripe.com")
                .unwrap_or(&url)
                .split('?')
                .next()
                .unwrap_or("")
                .to_owned();
            let answer = if request.method == StripeMethod::Get && path == "/v1/subscriptions" {
                subscriptions
            } else if request.method == StripeMethod::Get && path.starts_with("/v1/invoices/") {
                let id = path.trim_start_matches("/v1/invoices/").to_owned();
                invoices.get(&id).cloned().unwrap_or_else(|| json!({}))
            } else {
                json!({})
            };
            Ok(StripeResponse::json(200, answer.to_string()))
        })
    }
}

#[derive(Default)]
struct FakeMailer {
    mails: Mutex<Vec<OutgoingMail>>,
}

impl FakeMailer {
    fn new() -> Self {
        Self::default()
    }

    fn to(&self, address: &str) -> Vec<OutgoingMail> {
        self.mails
            .lock()
            .unwrap()
            .iter()
            .filter(|mail| mail.to == address)
            .cloned()
            .collect()
    }

    fn count(&self) -> usize {
        self.mails.lock().unwrap().len()
    }
}

impl Mailer for FakeMailer {
    fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
        self.mails.lock().unwrap().push(mail);
        Box::pin(async { Ok(true) })
    }
}

// ---- State and the seed ----------------------------------------------------------------------

fn cloud_state(url: &str, stripe: Arc<FakeStripe>, mailer: Arc<FakeMailer>) -> AppState {
    let vars: HashMap<String, String> = HashMap::from([
        ("FULLREVENUE_EDITION".to_owned(), "cloud".to_owned()),
        (
            "FULLREVENUE_PUBLIC_URL".to_owned(),
            "https://app.example".to_owned(),
        ),
        ("FULLREVENUE_SIGNING_KEY".to_owned(), SIGNING_KEY.to_owned()),
        (
            "FULLREVENUE_BILLING_STRIPE_SECRET_KEY".to_owned(),
            "sk_test_billing".to_owned(),
        ),
        (
            "FULLREVENUE_BILLING_STRIPE_WEBHOOK_SECRET".to_owned(),
            WEBHOOK_SECRET.to_owned(),
        ),
        (
            "FULLREVENUE_BILLING_PRICE_PRO".to_owned(),
            "price_pro".to_owned(),
        ),
        ("FULLREVENUE_BILLING_LIVE".to_owned(), "true".to_owned()),
    ]);
    AppState::from_vars(
        &|name| vars.get(name).cloned(),
        Some(url.to_owned()),
        || ts(NOW),
    )
    .expect("a valid signing key")
    .with_stripe_gateway(stripe)
    .with_mailer(mailer)
}

const SEED: &str = r#"
begin;
insert into users (id, email, name, email_verified_at, plan) values
  ('usr_dun',   'duner@example.com', 'Dun Owner',   '2026-01-01T00:00:00Z', 'pro'),
  ('usr_quiet', 'quiet@example.com', 'Quiet Owner', '2026-01-01T00:00:00Z', 'pro');
insert into billing_accounts (user_id, plan, status, stripe_customer_id) values
  ('usr_dun',   'pro', 'active', 'cus_dun'),
  ('usr_quiet', 'pro', 'active', 'cus_quiet');
commit;
"#;

// ---- Webhook posts ---------------------------------------------------------------------------

/// One signed Stripe event, exactly as Stripe delivers it.
async fn deliver(state: &AppState, kind: &str, object: Value) -> (StatusCode, Value) {
    let payload = json!({
        "id": format!("evt_{kind}"),
        "type": kind,
        "data": {"object": object},
    })
    .to_string();
    let signature = fr_stores::stripe::stripe_signature(WEBHOOK_SECRET, 1_788_264_000, &payload);
    let request = Request::builder()
        .method(Method::POST)
        .uri("/v2/billing/stripe/webhook")
        .header("content-type", "application/json")
        .header("stripe-signature", format!("t=1788264000,v1={signature}"))
        .body(Body::from(payload))
        .unwrap();
    let response = fr_api::router_with_state(state.clone())
        .oneshot(request)
        .await
        .expect("a response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn scalar_i64(client: &Client, sql: &str, value: &str) -> i64 {
    let row = client.query_one(sql, &[&value]).await.expect(sql);
    row.get(0)
}

// ---- The test --------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_dunning_emails_go_once_each_with_the_typescript_copy() {
    let database = TestDb::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    let stripe = Arc::new(FakeStripe::new());
    let mailer = Arc::new(FakeMailer::new());
    let state = cloud_state(&url, stripe.clone(), mailer.clone());

    // A failed charge: the invoice is open after one attempt and still owes $29.
    stripe.subscription("past_due", "in_dun");
    stripe.invoice("in_dun", "open", 2900, 0, 1);
    let (status, body) = deliver(
        &state,
        "invoice.payment_failed",
        json!({"id": "in_dun", "customer": "cus_dun", "status": "open"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["received"], true);
    let mails = mailer.to("duner@example.com");
    assert_eq!(mails.len(), 1, "one payment_failed email");
    assert_eq!(mails[0].subject, "Your FullRevenue payment failed");
    assert!(
        mails[0]
            .text
            .contains("The payment of $29 for FullRevenue Pro did not go through."),
        "{}",
        mails[0].text
    );
    assert!(
        mails[0]
            .text
            .contains("Update payment method: https://app.example/account/billing"),
        "{}",
        mails[0].text
    );
    assert!(
        mails[0]
            .text
            .contains("Invoice: https://invoice.stripe.test/in_dun"),
        "{}",
        mails[0].text
    );
    assert!(
        mails[0]
            .text
            .contains("You received this because you pay for FullRevenue Cloud.")
    );

    // Stripe delivers the same event again: the claim is already there, so no second email.
    let (status, _) = deliver(
        &state,
        "invoice.payment_failed",
        json!({"id": "in_dun", "customer": "cus_dun", "status": "open"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mailer.to("duner@example.com").len(), 1, "no repeat mail");

    // The retries are over: the subscription is unpaid, so Pro ended.
    stripe.subscription("unpaid", "in_dun");
    let (status, body) = deliver(
        &state,
        "customer.subscription.updated",
        json!({"id": "sub_dun", "customer": "cus_dun", "status": "unpaid"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"], "unpaid");
    let mails = mailer.to("duner@example.com");
    assert_eq!(mails.len(), 2, "the unpaid email follows the failed one");
    assert_eq!(mails[1].subject, "Your FullRevenue Pro plan ended");
    assert!(
        mails[1].text.contains(
            "We could not collect $29 after several tries, so your Pro plan ended. Live charts, \
             customer data and webhooks are paused; your apps keep working and every purchase \
             still unlocks."
        ),
        "{}",
        mails[1].text
    );
    assert!(
        mails[1]
            .text
            .contains("Open billing: https://app.example/account/billing")
    );
    assert_eq!(
        scalar_i64(
            &client,
            "select count(*) from billing_accounts where user_id = $1 and status = 'unpaid'",
            "usr_dun"
        )
        .await,
        1
    );

    // The status is already unpaid: a redelivered event sends nothing.
    let (status, _) = deliver(
        &state,
        "customer.subscription.updated",
        json!({"id": "sub_dun", "customer": "cus_dun", "status": "unpaid"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mailer.to("duner@example.com").len(), 2);

    // The card works again: the paid invoice recovers Pro and thanks the customer, once.
    stripe.subscription("active", "in_dun");
    stripe.invoice("in_dun", "paid", 2900, 2900, 1);
    let (status, body) = deliver(
        &state,
        "invoice.paid",
        json!({"id": "in_dun", "customer": "cus_dun", "status": "paid"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"], "paid");
    let mails = mailer.to("duner@example.com");
    assert_eq!(mails.len(), 3, "the recovery email follows the failure");
    assert_eq!(mails[2].subject, "Your FullRevenue payment went through");
    assert!(
        mails[2]
            .text
            .contains("We received your payment of $29. Your Pro plan is active."),
        "{}",
        mails[2].text
    );
    assert_eq!(
        scalar_i64(
            &client,
            "select count(*) from billing_accounts where user_id = $1 and plan = 'pro'",
            "usr_dun"
        )
        .await,
        1
    );

    // A paid invoice that never failed sends no "thank you": there is nothing to recover.
    stripe.invoice("in_quiet", "paid", 2900, 2900, 0);
    let (status, _) = deliver(
        &state,
        "invoice.paid",
        json!({"id": "in_quiet", "customer": "cus_quiet", "status": "paid"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        mailer.to("quiet@example.com").len(),
        0,
        "a card that worked all along gets no recovery email"
    );
    assert_eq!(mailer.count(), 3);

    // A second delivery of the paid invoice sends nothing either.
    let (status, _) = deliver(
        &state,
        "invoice.paid",
        json!({"id": "in_dun", "customer": "cus_dun", "status": "paid"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mailer.count(), 3);

    // The claims the TypeScript keeps, with its keys.
    assert_eq!(
        scalar_i64(
            &client,
            "select count(*) from billing_notices where user_id = $1 and key = 'payment_failed:in_dun'",
            "usr_dun"
        )
        .await,
        1
    );
    assert_eq!(
        scalar_i64(
            &client,
            "select count(*) from billing_notices where user_id = $1 and key = 'recovered:in_dun'",
            "usr_dun"
        )
        .await,
        1
    );
    assert_eq!(
        scalar_i64(
            &client,
            "select count(*) from billing_notices where user_id = $1 and key = 'unpaid:sub_dun:in_dun'",
            "usr_dun"
        )
        .await,
        1
    );
}
