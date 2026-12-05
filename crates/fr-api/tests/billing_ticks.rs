#![recursion_limit = "512"]
#![allow(dead_code)]

//! The Cloud go-live gate and the billing tick, against a real database, a fake Stripe and a fake
//! mailer.
//!
//! Sources, ported literally: `apps/server/src/routes/v2/live-gate.ts` (the 402, the exemptions,
//! the sandbox reads), `apps/server/src/services/billing/gate.ts` (`markLive`, `holdAndRelease`,
//! `liveNotices`, `pausedMessage`) and `apps/server/src/services/billing/meter.ts` (`runBilling`,
//! `reportMeter`, `usageNotices`).
//!
//! What it proves: a gated read of a paused project answers 402 `plan_required` with the
//! TypeScript's message and `upgrade_url`, an exempt route still answers 200, a self-hosted server
//! never gates, the trial's days (`grace` until the end, `paused` at and after it), `standard`
//! accounts are Pro and `past_due` keeps Pro, a canceled plan is paused; the gate tick marks the
//! first live sale, sends each live notice once (and no pause email to an `unpaid` account), holds
//! production deliveries of a paused project and releases them when Pro starts; the billing tick
//! reports a changed bill once (a second run sends nothing), reconciles `active`/`past_due`/
//! `canceled` from Stripe, and both ticks refuse to run without a database.

use std::collections::HashMap;

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};

use fr_api::{
    AppState, BillingConfig, BillingTickDeps, BillingTickError, MailFuture, Mailer, OutgoingMail,
    StripeFuture, StripeGateway, run_billing_tick, run_gate_tick,
};
use fr_db::Client;
use fr_db::Executor;

use fr_stores::stripe::{StripeMethod, StripeRequest, StripeResponse};
use fr_test_support::{TestDb as TestDatabase, connect_ready};
use tower::ServiceExt;

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-11-01T12:00:00Z";

/// Postgres renders a `timestamptz` as text as `2026-11-01 12:00:00+00`. SQLite stores the ISO-8601
/// text the driver writes, so the same instant reads back as `2026-11-01T12:00:00.000Z`.
const LIVE_AT_TEXT: &str = "2026-11-01T12:00:00.000Z";
const GRACE_ENDS_AT_TEXT: &str = "2026-11-15T12:00:00.000Z";
/// The same for the meter's `bigint` cents: SQLite hands back an integer, so the read casts it.
const METER_CENTS_SQL: &str =
    "select cast(cents as text) from billing_meter_reports where user_id = $1";

const KEY_A: &str = "AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=";
const SIGNING_KEY: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- The fakes -------------------------------------------------------------------------------

/// Every Stripe request is recorded; subscriptions and invoices answer what the test set.
struct FakeStripe {
    requests: Mutex<Vec<StripeRequest>>,
    subscriptions: Mutex<Value>,
}

impl FakeStripe {
    fn new() -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            subscriptions: Mutex::new(json!({"data": [], "has_more": false})),
        }
    }

    /// The subscription statuses Stripe reports from now on.
    fn set_status(&self, status: &str) {
        *self.subscriptions.lock().unwrap() = json!({
            "data": [{
                "id": "sub_1",
                "status": status,
                "created": 1,
                "cancel_at_period_end": false,
                "items": {"data": [{"current_period_end": 1_790_000_000}]},
                "latest_invoice": null,
                "metadata": {"fullrevenue_user_id": "usr_pro"},
            }],
            "has_more": false,
        });
    }

    fn meter_events(&self) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| {
                request.method == StripeMethod::Post
                    && request.url.contains("/v1/billing/meter_events")
            })
            .count()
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
            let answer = if request.method == StripeMethod::Get && path == "/v1/subscriptions" {
                subscriptions
            } else if request.method == StripeMethod::Post && path == "/v1/billing/meter_events" {
                json!({"id": "mtr_1"})
            } else if request.method == StripeMethod::Get && path.starts_with("/v1/invoices/") {
                json!({
                    "id": "in_1",
                    "status": "paid",
                    "amount_due": 5000,
                    "amount_paid": 5000,
                    "currency": "usd",
                    "created": 1_788_264_000,
                })
            } else {
                json!({})
            };
            Ok(StripeResponse::json(200, answer.to_string()))
        })
    }
}

/// Every email is kept, so a test can count them and read the copy.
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

// ---- State and requests ----------------------------------------------------------------------

fn cloud_state(url: &str, stripe: Arc<FakeStripe>, mailer: Arc<FakeMailer>) -> AppState {
    let vars: HashMap<String, String> = HashMap::from([
        ("FULLREVENUE_EDITION".to_owned(), "cloud".to_owned()),
        (
            "FULLREVENUE_PUBLIC_URL".to_owned(),
            "https://app.example".to_owned(),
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

fn billing_config() -> BillingConfig {
    BillingConfig {
        secret_key: "sk_test_billing".to_owned(),
        webhook_secret: "whsec_billing".to_owned(),
        price_pro: "price_pro".to_owned(),
        meter_event: "fullrevenue_cloud_bill_cents".to_owned(),
        live: false,
        plans_json: None,
    }
}

fn cookie(session: &str) -> String {
    format!("fr_session={session}")
}

async fn get(router: &Router, path: &str, session: &str) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(path)
                .header(http::header::COOKIE, cookie(session))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn scalar(client: &Client, sql: &str, value: &str) -> String {
    let row = client.query_one(sql, &[&value]).await.expect(sql);
    row.get(0)
}

async fn count(client: &Client, sql: &str) -> i64 {
    let row = client.query_one(sql, &[]).await.expect(sql);
    row.get(0)
}

// ---- The seed --------------------------------------------------------------------------------

fn seed(now: DateTime<Utc>) -> String {
    // SQLite has no `interval` arithmetic: every offset `RAW_SEED` spells in Postgres syntax is
    // resolved here to the timestamp it computes.
    {
        let stamp = |days: i64| {
            format!(
                "'{}'",
                fr_db::db::format_timestamp(&(now + chrono::Duration::days(days)))
            )
        };
        RAW_SEED
            .replace("@NOW@::timestamptz - interval '15 days'", &stamp(-15))
            .replace("@NOW@::timestamptz - interval '20 days'", &stamp(-20))
            .replace("@NOW@::timestamptz - interval '40 days'", &stamp(-40))
            .replace("@NOW@::timestamptz - interval '10 days'", &stamp(-10))
            .replace("@NOW@::timestamptz - interval '6 days'", &stamp(-6))
            .replace("@NOW@::timestamptz - interval '1 day'", &stamp(-1))
            .replace("@NOW@::timestamptz + interval '14 days'", &stamp(14))
            .replace("@NOW@::timestamptz + interval '1 day'", &stamp(1))
            .replace(
                "@NOW@::timestamptz",
                &format!("'{}'", fr_db::db::format_timestamp(&now)),
            )
    }
}

const RAW_SEED: &str = r#"
begin;
insert into users (id, email, name, email_verified_at, plan) values
  ('usr_paused',  'paused@example.com',  'Paused Owner', '2026-01-01T00:00:00Z', 'none'),
  ('usr_viewer',  'viewer@example.com',  'Viewer',       '2026-01-01T00:00:00Z', 'none'),
  ('usr_grace',   'grace@example.com',   'Grace Owner',  '2026-01-01T00:00:00Z', 'none'),
  ('usr_pro',     'pro@example.com',     'Pro Owner',    '2026-01-01T00:00:00Z', 'pro'),
  ('usr_live',    'live@example.com',    'Live Owner',   '2026-01-01T00:00:00Z', 'none'),
  ('usr_remind',  'remind@example.com',  'Remind Owner', '2026-01-01T00:00:00Z', 'none'),
  ('usr_unpaid',  'unpaid@example.com',  'Unpaid Owner', '2026-01-01T00:00:00Z', 'none');
insert into projects (id, name, owner_user_id, auth_settings) values
  ('proj_paused',  'Paused',  'usr_paused', '{"enabled":true}'),
  ('proj_grace',   'Grace',   'usr_grace',  '{"enabled":true}'),
  ('proj_pro',     'Pro',     'usr_pro',    '{"enabled":true}'),
  ('proj_live',    'Live',    'usr_live',   '{"enabled":true}'),
  ('proj_remind',  'Remind',  'usr_remind', '{"enabled":true}'),
  ('proj_unpaid',  'Unpaid',  'usr_unpaid', '{"enabled":true}');
insert into memberships (user_id, project_id, role) values
  ('usr_paused', 'proj_paused', 'admin'),
  ('usr_viewer', 'proj_paused', 'viewer'),
  ('usr_grace',  'proj_grace',  'admin'),
  ('usr_pro',    'proj_pro',    'admin'),
  ('usr_live',   'proj_live',   'admin'),
  ('usr_remind', 'proj_remind', 'admin'),
  ('usr_unpaid', 'proj_unpaid', 'admin');
insert into sessions (id, user_id, expires_at) values
  ('sess_paused', 'usr_paused', '2027-09-30T00:00:00Z'),
  ('sess_viewer', 'usr_viewer', '2027-09-30T00:00:00Z'),
  ('sess_grace',  'usr_grace',  '2027-09-30T00:00:00Z'),
  ('sess_pro',    'usr_pro',    '2027-09-30T00:00:00Z');
insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_paused', 'proj_paused', 'Paused key', 'hash_paused', 'sk_paused', '["*"]');
insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) values
  ('cust_1', 'proj_paused', 'buyer', '2026-08-01T00:00:00Z', '2026-09-01T00:00:00Z'),
  ('cust_pro', 'proj_pro', 'buyer_pro', '2026-08-01T00:00:00Z', '2026-09-01T00:00:00Z'),
  ('cust_live', 'proj_live', 'buyer_live', '2026-08-01T00:00:00Z', '2026-09-01T00:00:00Z');
insert into billing_accounts (user_id, plan, status, stripe_customer_id, live_at, grace_ends_at) values
  ('usr_paused', 'none', 'none', null, @NOW@::timestamptz - interval '15 days', @NOW@::timestamptz - interval '1 day'),
  ('usr_grace',  'none', 'none', null, @NOW@::timestamptz, @NOW@::timestamptz + interval '14 days'),
  ('usr_pro',    'standard', 'active', 'cus_pro', @NOW@::timestamptz - interval '20 days', @NOW@::timestamptz - interval '6 days'),
  ('usr_remind', 'none', 'none', null, @NOW@::timestamptz - interval '10 days', @NOW@::timestamptz + interval '1 day'),
  ('usr_unpaid', 'none', 'unpaid', null, @NOW@::timestamptz - interval '20 days', @NOW@::timestamptz - interval '1 day');
-- The first live sale of usr_pro (billed this month) and of usr_live (no account row yet).
insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, product_identifier,
  kind, is_sandbox, purchased_at, revenue_usd, price_amount, price_currency, created_at) values
  ('txn_pro',  'proj_pro',  'cust_pro',  null, 'stripe', 'ch_pro',  'prod_1', 'purchase', false, @NOW@::timestamptz, 20000, 20000, 'usd', @NOW@::timestamptz),
  ('txn_live', 'proj_live', 'cust_live', null, 'stripe', 'ch_live', 'prod_1', 'purchase', false, @NOW@::timestamptz, 100, 100, 'usd', @NOW@::timestamptz);
insert into webhooks (id, project_id, name, url, signing_secret, environment) values
  ('wh_1', 'proj_paused', 'Hook', 'https://example.com/hook', 'whsec_hook', 'production');
insert into events (id, project_id, type, environment, payload, event_timestamp_ms) values
  ('ev_1', 'proj_paused', 'INITIAL_PURCHASE', 'production', '{}', 1788264000000),
  ('ev_test', 'proj_paused', 'TEST', 'production', '{}', 1788264000000),
  ('ev_2', 'proj_paused', 'INITIAL_PURCHASE', 'production', '{}', 1788264000000);
insert into webhook_deliveries (id, webhook_id, event_id, status, next_attempt_at, created_at) values
  ('wd_1', 'wh_1', 'ev_1', 'pending', @NOW@::timestamptz, @NOW@::timestamptz),
  ('wd_test', 'wh_1', 'ev_test', 'pending', @NOW@::timestamptz, @NOW@::timestamptz),
  ('wd_old', 'wh_1', 'ev_2', 'held', @NOW@::timestamptz - interval '40 days', @NOW@::timestamptz - interval '40 days');
insert into integrations (id, project_id, kind, name) values
  ('int_1', 'proj_paused', 'bigquery', 'BQ');
insert into integration_deliveries (id, integration_id, event_id, status, next_attempt_at, created_at) values
  ('id_1', 'int_1', 'ev_1', 'pending', @NOW@::timestamptz, @NOW@::timestamptz);
commit;
"#;

// ---- The test --------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_live_gate_and_the_billing_ticks_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client.batch_execute(&seed(ts(NOW))).await.expect("seed");

    let stripe = Arc::new(FakeStripe::new());
    let mailer = Arc::new(FakeMailer::new());
    let cloud = fr_api::router_with_state(cloud_state(&url, stripe.clone(), mailer.clone()));
    let local = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));

    // ---- 1. The gate: paused is 402 with the owner's words; grace, Pro and standard are open. --
    let (status, body) = get(
        &cloud,
        "/v2/projects/proj_paused/metrics/overview",
        "sess_viewer",
    )
    .await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");
    assert_eq!(body["object"], "error");
    assert_eq!(body["type"], "plan_required");
    assert_eq!(
        body["message"],
        "Live data is paused because the project owner, Paused Owner, has not started Pro. Ask \
         them to start it on their Billing page: it costs $0 until their apps make $10,000 a month."
    );
    assert_eq!(
        body["upgrade_url"],
        "https://up.vocostar.com/account/billing"
    );
    assert_eq!(
        body["doc_url"],
        "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#plan-required"
    );
    assert_eq!(body["retryable"], false);

    // The owner gets the "your account" words.
    let (status, body) = get(
        &cloud,
        "/v2/projects/proj_paused/metrics/overview",
        "sess_paused",
    )
    .await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
    assert_eq!(
        body["message"],
        "Live data is paused because this account has no plan. Start Pro on the Billing page: it \
         costs $0 until your apps make $10,000 a month."
    );

    // Setup and catalog are never gated: a paused account can always take its data elsewhere.
    let (status, body) = get(&cloud, "/v2/projects/proj_paused/products", "sess_paused").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "list");

    // A self-hosted server never gates, even with the same rows.
    let (status, body) = get(
        &local,
        "/v2/projects/proj_paused/metrics/overview",
        "sess_viewer",
    )
    .await;
    eprintln!("debug local viewer {status} {body}");
    let (status_owner, body_owner) = get(
        &local,
        "/v2/projects/proj_paused/metrics/overview",
        "sess_paused",
    )
    .await;
    eprintln!("debug local owner {status_owner} {body_owner}");
    let (status_products, body_products) =
        get(&local, "/v2/projects/proj_paused/products", "sess_paused").await;
    eprintln!("debug local products {status_products} {body_products}");
    assert_eq!(status, StatusCode::OK, "{body}");

    // Day 0 of the free trial: grace, so live data answers.
    let (status, body) = get(
        &cloud,
        "/v2/projects/proj_grace/metrics/overview",
        "sess_grace",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // "standard" is Pro's old id: the gate is active.
    let (status, body) = get(&cloud, "/v2/projects/proj_pro/metrics/overview", "sess_pro").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Past due keeps Pro; canceled is no plan and pauses (day 15).
    client
        .execute(
            "update billing_accounts set status = 'past_due' where user_id = 'usr_pro'",
            &[],
        )
        .await
        .expect("past due");
    let (status, _) = get(&cloud, "/v2/projects/proj_pro/metrics/overview", "sess_pro").await;
    assert_eq!(status, StatusCode::OK);
    // SQLite has no `interval` arithmetic: the two timestamps are computed here and bound.
    let canceled = client
        .execute(
            "update billing_accounts set status = 'canceled', plan = 'none', \
             live_at = $1, grace_ends_at = $2 where user_id = 'usr_pro'",
            &[
                &(ts(NOW) - chrono::Duration::days(15)),
                &(ts(NOW) - chrono::Duration::days(1)),
            ],
        )
        .await;
    canceled.expect("canceled");
    let (status, body) = get(&cloud, "/v2/projects/proj_pro/metrics/overview", "sess_pro").await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{body}");
    assert_eq!(body["type"], "plan_required");

    // ---- 2. The gate tick: hold, expire, mark live and one email per go-live. -----------------
    let config = billing_config();
    let deps = BillingTickDeps {
        config: Some(&config),
        stripe: Some(stripe.as_ref() as &dyn StripeGateway),
        mailer: Some(mailer.as_ref() as &dyn Mailer),
        public_url: Some("https://app.example"),
        force: true,
        hold_only: false,
    };
    let report = run_gate_tick(Some(&url), ts(NOW), &deps)
        .await
        .expect("gate tick");
    assert_eq!(
        report.held, 2,
        "the production delivery and the integration one"
    );
    assert_eq!(report.expired, 1, "the 40-day-old held delivery");
    assert_eq!(report.released, 0);
    assert_eq!(report.marked_live, 1, "usr_live's first sale");
    assert_eq!(
        report.notices, 5,
        "grace, reminder, two pauses (usr_paused and the canceled usr_pro) and usr_live's grace"
    );

    // A TEST event is never held.
    assert_eq!(
        scalar(
            &client,
            "select status from webhook_deliveries where id = $1",
            "wd_test"
        )
        .await,
        "pending"
    );
    assert_eq!(
        scalar(
            &client,
            "select status from webhook_deliveries where id = $1",
            "wd_1"
        )
        .await,
        "held"
    );
    assert_eq!(
        scalar(
            &client,
            "select last_error from webhook_deliveries where id = $1",
            "wd_1"
        )
        .await,
        "Held: the project owner has no plan. Start Pro to send it."
    );
    assert_eq!(
        scalar(
            &client,
            "select status from integration_deliveries where id = $1",
            "id_1"
        )
        .await,
        "held"
    );
    assert_eq!(
        scalar(
            &client,
            "select last_error from webhook_deliveries where id = $1",
            "wd_old"
        )
        .await,
        "Held for 30 days while the account had no plan, then dropped."
    );
    // markLive: live_at is now, 14 days of grace.
    assert_eq!(
        scalar(
            &client,
            "select live_at::text from billing_accounts where user_id = $1",
            "usr_live"
        )
        .await,
        LIVE_AT_TEXT
    );
    assert_eq!(
        scalar(
            &client,
            "select grace_ends_at::text from billing_accounts where user_id = $1",
            "usr_live"
        )
        .await,
        GRACE_ENDS_AT_TEXT
    );
    // One email each, with the TypeScript's subjects; no pause email to an unpaid account.
    let grace = mailer.to("grace@example.com");
    assert_eq!(grace.len(), 1);
    assert_eq!(
        grace[0].subject,
        "FullRevenue recorded your first live sale"
    );
    assert!(grace[0].text.contains("Start Pro by November 15"));
    assert!(
        grace[0]
            .text
            .contains("https://app.example/account/billing")
    );
    assert_eq!(
        mailer.to("remind@example.com")[0].subject,
        "Start Pro by November 2 to keep your live data"
    );
    assert_eq!(
        mailer.to("paused@example.com")[0].subject,
        "Your live data and webhooks are paused"
    );
    assert_eq!(
        mailer.to("live@example.com")[0].subject,
        "FullRevenue recorded your first live sale"
    );
    assert!(mailer.to("unpaid@example.com").is_empty());
    assert_eq!(
        mailer.to("pro@example.com")[0].subject,
        "Your live data and webhooks are paused"
    );
    assert_eq!(mailer.count(), 5);

    // The same tick again sends nothing: each notice is claimed once.
    let report = run_gate_tick(Some(&url), ts(NOW), &deps)
        .await
        .expect("second gate tick");
    assert_eq!(report.notices, 0);
    assert_eq!(mailer.count(), 5);

    // Pro starts: the held deliveries go back to the queue and are not paused away.
    client
        .execute(
            "update billing_accounts set plan = 'pro', status = 'active' where user_id = 'usr_paused'",
            &[],
        )
        .await
        .expect("upgrade");
    let report = run_gate_tick(Some(&url), ts(NOW), &deps)
        .await
        .expect("release tick");
    assert_eq!(report.released, 2);
    assert_eq!(
        scalar(
            &client,
            "select status from webhook_deliveries where id = $1",
            "wd_1"
        )
        .await,
        "pending"
    );
    assert_eq!(
        scalar(
            &client,
            "select status from integration_deliveries where id = $1",
            "id_1"
        )
        .await,
        "pending"
    );

    // A request-kicked run only holds: nothing is released.
    client
        .execute(
            "update billing_accounts set plan = 'none', status = 'none' where user_id = 'usr_paused'",
            &[],
        )
        .await
        .expect("downgrade");
    let hold_only = BillingTickDeps {
        hold_only: true,
        ..BillingTickDeps {
            config: Some(&config),
            stripe: Some(stripe.as_ref() as &dyn StripeGateway),
            mailer: Some(mailer.as_ref() as &dyn Mailer),
            public_url: Some("https://app.example"),
            force: true,
            hold_only: false,
        }
    };
    let report = run_gate_tick(Some(&url), ts(NOW), &hold_only)
        .await
        .expect("hold-only tick");
    assert_eq!(report.released, 0);

    // ---- 3. The billing tick: reconcile from Stripe, meter once, then never again. ------------
    stripe.set_status("active");
    let report = run_billing_tick(Some(&url), ts(NOW), &deps)
        .await
        .expect("billing tick");
    assert_eq!(report.reconciled, 1, "usr_pro is re-read from Stripe");
    assert_eq!(
        scalar(
            &client,
            "select plan from billing_accounts where user_id = $1",
            "usr_pro"
        )
        .await,
        "pro"
    );
    assert_eq!(
        scalar(
            &client,
            "select status from billing_accounts where user_id = $1",
            "usr_pro"
        )
        .await,
        "active"
    );
    assert_eq!(
        scalar(&client, "select plan from users where id = $1", "usr_pro").await,
        "pro"
    );
    assert_eq!(report.reported, 1, "the month's bill goes to the meter");
    assert_eq!(stripe.meter_events(), 1);
    assert_eq!(
        scalar(&client, METER_CENTS_SQL, "usr_pro").await,
        "5000",
        "0.5% of the $10,000 over the free $10,000"
    );
    let identifier = scalar(
        &client,
        "select identifier from billing_meter_reports where user_id = $1",
        "usr_pro",
    )
    .await;
    assert!(
        identifier.starts_with("fr-usr_pro-2026-11-5000-"),
        "{identifier}"
    );

    // A second pass with the same bill sends nothing.
    let report = run_billing_tick(Some(&url), ts(NOW), &deps)
        .await
        .expect("second billing tick");
    assert_eq!(report.reported, 0);
    assert_eq!(stripe.meter_events(), 1);

    // Stripe says past due: the account follows, and the unchanged bill is not re-reported.
    stripe.set_status("past_due");
    run_billing_tick(Some(&url), ts(NOW) + chrono::Duration::hours(1), &deps)
        .await
        .expect("past due tick");
    assert_eq!(
        scalar(
            &client,
            "select status from billing_accounts where user_id = $1",
            "usr_pro"
        )
        .await,
        "past_due"
    );
    assert_eq!(stripe.meter_events(), 1);

    // Stripe says canceled: no plan, and the gate pauses.
    stripe.set_status("canceled");
    run_billing_tick(Some(&url), ts(NOW) + chrono::Duration::hours(2), &deps)
        .await
        .expect("canceled tick");
    assert_eq!(
        scalar(
            &client,
            "select plan from billing_accounts where user_id = $1",
            "usr_pro"
        )
        .await,
        "none"
    );
    assert_eq!(
        scalar(
            &client,
            "select status from billing_accounts where user_id = $1",
            "usr_pro"
        )
        .await,
        "canceled"
    );
    assert_eq!(
        scalar(&client, "select plan from users where id = $1", "usr_pro").await,
        "none"
    );

    // The usage email: Pro's cap is reached at $999, once per account and month. A second live
    // sale ($3,000 this month) takes the bill from 5,000 cents to the 99,900 cap.
    client
        .execute(
            "insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id, \
             product_identifier, kind, is_sandbox, purchased_at, revenue_usd, price_amount, \
             price_currency, created_at) values ('txn_cap', 'proj_pro', 'cust_pro', null, 'stripe', 'ch_cap', \
             'prod_1', 'purchase', false, $1, 300000, 300000, 'usd', $1)",
            &[&ts(NOW)],
        )
        .await
        .expect("cap sale");
    stripe.set_status("active");
    client
        .execute(
            "update billing_accounts set plan = 'pro', status = 'active' where user_id = 'usr_pro'",
            &[],
        )
        .await
        .expect("pro again");
    let before = mailer.to("pro@example.com").len();
    run_billing_tick(Some(&url), ts(NOW) + chrono::Duration::hours(3), &deps)
        .await
        .expect("cap tick");
    let cap_mail = mailer.to("pro@example.com");
    assert_eq!(cap_mail.len(), before + 1, "the cap email goes out once");
    assert!(
        cap_mail
            .last()
            .unwrap()
            .subject
            .contains("reached the $999 cap")
    );
    let before = mailer.to("pro@example.com").len();
    run_billing_tick(Some(&url), ts(NOW) + chrono::Duration::hours(4), &deps)
        .await
        .expect("cap tick again");
    assert_eq!(
        mailer.to("pro@example.com").len(),
        before,
        "no second cap email"
    );

    // ---- 4. No database: both cron entries say so instead of panicking. ----------------------
    assert!(matches!(
        run_billing_tick(None, ts(NOW), &deps).await,
        Err(BillingTickError::NoDatabase)
    ));
    assert!(matches!(
        run_gate_tick(None, ts(NOW), &deps).await,
        Err(BillingTickError::NoDatabase)
    ));
    // Self-hosted: no billing config, so the gate tick does nothing at all (gateOn is false).
    let idle = BillingTickDeps::default();
    assert_eq!(
        run_gate_tick(Some(&url), ts(NOW), &idle)
            .await
            .expect("self-hosted gate tick"),
        fr_api::GateTickReport::default()
    );
}
