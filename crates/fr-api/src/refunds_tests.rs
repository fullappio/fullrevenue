//! Refund Control against a real SQLite database and a fake App Store Server API, with the cases
//! of the TypeScript tests (`test/refunds.test.ts`, `test/refund-control.test.ts`): the payload
//! rules, the answer, its retries inside Apple's window, and the outcomes every store records.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use fr_db::Executor;
use fr_stores::apple::{AppleRequest, AppleResponse, AppleTransaction};
use fr_test_support::TestDb;
use serde_json::{Value, json};

use super::*;
use crate::{AppState, AppleFuture, AppleGateway};

/// A valid P-256 PKCS#8 key, so the App Store JWT signs.
const P8: &str = "-----BEGIN PRIVATE KEY-----\\nMIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQggZRkW9wHWIYGL10R\\ntfgrN4yXO+HlW66eGThmYfVytGChRANCAAT9sMacZbhmMfBagdKTmAAwGdnhjTkw\\nbRMhEJB9tQSQ4hiLmO5AQW2/U50x9TQ/PxKTAYp+bKpch7iJtfhsRqx6\\n-----END PRIVATE KEY-----";

fn seed() -> String {
    format!(
        r#"
insert into projects (id, name, refund_settings) values
  ('proj_r', 'Refunds', '{{"default_preference": "prefer_no_refund", "customer_consented": true}}');
insert into apps (id, project_id, name, type, public_key, bundle_id, credentials) values
  ('app_ios', 'proj_r', 'iOS', 'app_store', 'appl_refunds', 'com.example.refunds',
   '{{"subscription_private_key": "{P8}", "subscription_key_id": "ABC1234567", "subscription_key_issuer": "69a6de70-79a7-47e3-e053-5b8c7c11a4d1"}}');
insert into customers (id, project_id, original_app_user_id, first_seen, last_seen, last_seen_platform)
  values ('cus_1', 'proj_r', '$RCAnonymousID:abc', '2026-01-01T00:00:00.000Z', '2026-03-01T00:00:00.000Z', 'iOS');
insert into customer_aliases (project_id, app_user_id, customer_id)
  values ('proj_r', '$RCAnonymousID:abc', 'cus_1'), ('proj_r', 'user-1', 'cus_1');
insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier,
  is_sandbox, purchase_date, original_purchase_date, expires_date, period_type, ownership_type,
  store_transaction_id, original_transaction_id, price_amount, price_currency, price_usd)
  values ('sub_1', 'proj_r', 'cus_1', 'app_ios', 'app_store', '1000', 'monthly', false,
  '2026-02-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-03-01T00:00:00.000Z', 'normal',
  'PURCHASED', '1001', '1000', 9.99, 'USD', 9.99);
insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id,
  product_identifier, kind, is_sandbox, purchased_at, revenue_usd)
  values ('txn_1', 'proj_r', 'cus_1', 'app_ios', 'app_store', '1000', 'monthly', 'purchase', false,
  '2026-01-01T00:00:00.000Z', 9.99),
  ('txn_2', 'proj_r', 'cus_1', 'app_ios', 'app_store', '1001', 'monthly', 'renewal', false,
  '2026-02-01T00:00:00.000Z', 9.99);
"#
    )
}

fn at(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .expect("a test date")
        .with_timezone(&Utc)
}

/// The Apple seam: answers queued statuses (202 once the queue is empty) and records requests.
#[derive(Default)]
struct FakeApple {
    answers: Mutex<VecDeque<(u16, String)>>,
    requests: Mutex<Vec<AppleRequest>>,
}

impl FakeApple {
    fn answering(answers: &[(u16, &str)]) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(
                answers
                    .iter()
                    .map(|(status, body)| (*status, (*body).to_owned()))
                    .collect(),
            ),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<AppleRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl AppleGateway for FakeApple {
    fn send<'a>(&'a self, request: AppleRequest) -> AppleFuture<'a> {
        self.requests.lock().unwrap().push(request);
        let (status, body) = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or((202, String::new()));
        Box::pin(async move {
            Ok(AppleResponse {
                status,
                body,
                retry_after: None,
            })
        })
    }
}

fn transaction(id: &str, kind: &str, environment: &str) -> AppleTransaction {
    serde_json::from_value(json!({
        "transactionId": id,
        "originalTransactionId": "1000",
        "bundleId": "com.example.refunds",
        "productId": "monthly",
        "purchaseDate": at("2026-02-01T00:00:00Z").timestamp_millis(),
        "type": kind,
        "environment": environment,
        "price": 9990,
        "currency": "USD",
        "appAccountToken": "6f0c6b8e-0000-4000-8000-000000000001",
    }))
    .expect("an Apple transaction")
}

async fn app(client: &fr_db::Client) -> fr_db::notifications::NotificationAppRow {
    fr_db::notifications::notification_app(client, "app_ios")
        .await
        .unwrap()
        .expect("the app")
}

async fn request(client: &fr_db::Client, transaction_id: &str) -> Value {
    let row = client
        .query_one(
            "select consumption_status, consumption, attempts, last_error, next_attempt_at, \
             outcome, policy_name, preference, app_user_id, amount_usd, customer_id, reason, \
             deadline_at from refund_requests where transaction_id = $1",
            &[&transaction_id],
        )
        .await
        .expect("the refund request");
    json!({
        "consumption_status": row.get::<_, String>("consumption_status"),
        "consumption": row.get::<_, Option<Value>>("consumption"),
        "attempts": row.get::<_, i32>("attempts"),
        "last_error": row.get::<_, Option<String>>("last_error"),
        "next_attempt_at": row.get::<_, Option<String>>("next_attempt_at"),
        "outcome": row.get::<_, String>("outcome"),
        "policy_name": row.get::<_, Option<String>>("policy_name"),
        "preference": row.get::<_, Option<String>>("preference"),
        "app_user_id": row.get::<_, Option<String>>("app_user_id"),
        "amount_usd": row.get::<_, Option<f64>>("amount_usd"),
        "customer_id": row.get::<_, Option<String>>("customer_id"),
        "reason": row.get::<_, Option<String>>("reason"),
        "deadline_at": row.get::<_, Option<String>>("deadline_at"),
    })
}

fn input(product_type: ProductType, preference: &str) -> ConsumptionInput {
    ConsumptionInput {
        now: at("2026-02-15T00:00:00Z").timestamp_millis(),
        customer_consented: true,
        preference: preference.to_owned(),
        app_account_token: None,
        product_type,
        purchased_at: at("2026-02-01T00:00:00Z").timestamp_millis(),
        expires_at: None,
        customer: Some(CustomerFacts {
            first_seen_at: at("2026-01-01T00:00:00Z").timestamp_millis(),
            last_seen_at: at("2026-02-01T00:00:30Z").timestamp_millis(),
            platform: Some("iOS".to_owned()),
            lifetime_purchased_usd: 59.0,
            lifetime_refunded_usd: 0.0,
            had_free_trial: false,
            currency: None,
            attributes: Default::default(),
        }),
    }
}

#[test]
fn apple_buckets_follow_the_documented_ranges() {
    let day = 86_400_000;
    assert_eq!(tenure_bucket(2 * day), 1);
    assert_eq!(tenure_bucket(3 * day), 2);
    assert_eq!(tenure_bucket(400 * day), 7);
    assert_eq!(dollars_bucket(0.0), 1);
    assert_eq!(dollars_bucket(49.99), 2);
    assert_eq!(dollars_bucket(50.0), 3);
    assert_eq!(dollars_bucket(2500.0), 7);
    assert_eq!(play_time_bucket(4.0), 1);
    assert_eq!(play_time_bucket(60.0), 3);
    assert_eq!(play_time_bucket(20.0 * 1440.0), 7);
}

#[test]
fn v1_reads_the_customer_and_the_reserved_attributes() {
    let mut i = input(ProductType::NonConsumable, "prefer_prorated_refund");
    let c = i.customer.as_mut().unwrap();
    c.attributes
        .insert("rd_play_time_minutes".into(), Some("90".into()));
    c.attributes
        .insert("rd_user_status".into(), Some("Suspended".into()));
    let body = serde_json::to_value(build_consumption_request_v1(&i)).unwrap();
    assert_eq!(body["accountTenure"], 4, "45 days");
    assert_eq!(body["platform"], 1);
    assert_eq!(body["playTime"], 3);
    assert_eq!(body["userStatus"], 2);
    assert_eq!(body["lifetimeDollarsPurchased"], 3);
    assert_eq!(body["consumptionStatus"], 1, "not used after the purchase");
    assert_eq!(
        body["refundPreference"], 1,
        "V1 has no prorated refund: it asks to grant"
    );
    assert_eq!(body["appAccountToken"], "");
    // An unknown customer: every customer field is 0.
    i.customer = None;
    let body = serde_json::to_value(build_consumption_request_v1(&i)).unwrap();
    assert_eq!(body["accountTenure"], 0);
    assert_eq!(body["userStatus"], 0);
    assert_eq!(body["consumptionStatus"], 0);
}

#[test]
fn v2_prorated_preferences_follow_apples_rules() {
    let pref =
        |i: &ConsumptionInput| serde_json::to_value(build_consumption_request_v2(i)).unwrap();
    // Auto-renewable: GRANT_PRORATED without a percentage.
    let body = pref(&input(ProductType::Subscription, "prefer_prorated_refund"));
    assert_eq!(body["refundPreference"], "GRANT_PRORATED");
    assert!(body.get("consumptionPercentage").is_none());
    assert_eq!(body["deliveryStatus"], "DELIVERED");
    // A non-consumable never used after the purchase: 0 % used, so a full refund.
    let body = pref(&input(ProductType::NonConsumable, "prefer_prorated_refund"));
    assert_eq!(body["consumptionPercentage"], 0);
    assert_eq!(body["refundPreference"], "GRANT_FULL");
    // A consumable fully spent: 100 %, nothing left to refund.
    let mut spent = input(ProductType::Consumable, "prefer_prorated_refund");
    spent.customer.as_mut().unwrap().currency = Some(CurrencyFacts {
        granted: 100,
        balance: 0,
        spent: Some((100, 100)),
    });
    let body = pref(&spent);
    assert_eq!(body["consumptionPercentage"], 100_000);
    assert_eq!(body["refundPreference"], "DECLINE");
    // Half spent: GRANT_PRORATED with 50 %.
    spent
        .customer
        .as_mut()
        .unwrap()
        .currency
        .as_mut()
        .unwrap()
        .spent = Some((50, 100));
    let body = pref(&spent);
    assert_eq!(body["consumptionPercentage"], 50_000);
    assert_eq!(body["refundPreference"], "GRANT_PRORATED");
    // A consumable the ledger cannot place: consumption data only.
    let body = pref(&input(ProductType::Consumable, "prefer_prorated_refund"));
    assert!(body.get("refundPreference").is_none());
    assert!(body.get("consumptionPercentage").is_none());
    // A non-renewing subscription halfway through its period.
    let mut period = input(ProductType::NonRenewingSubscription, "prefer_no_refund");
    period.expires_at = Some(at("2026-03-01T00:00:00Z").timestamp_millis());
    let body = pref(&period);
    assert_eq!(body["consumptionPercentage"], 50_000);
    assert_eq!(body["refundPreference"], "DECLINE");
}

#[tokio::test]
async fn a_consumption_request_is_answered_once_with_the_matching_policy() {
    let db = TestDb::start(&seed()).await;
    let client = db.client();
    client
        .execute(
            "insert into refund_policies (id, project_id, name, rules, preference, position) values \
             ('rpol_ios', 'proj_r', 'iOS customers', \
              '{\"groups\": [{\"conditions\": [{\"field\": \"platform\", \"operator\": \"isAnyOf\", \"value\": \"ios\"}]}]}', \
              'prefer_refund', 0)",
            &[],
        )
        .await
        .unwrap();
    let now = at("2026-02-15T00:00:00Z");
    let apple = FakeApple::answering(&[]);
    let state = AppState::with_clock(db.url(), now).with_apple_gateway(apple.clone());
    let app = app(&client).await;
    let tx = transaction("1001", "Auto-Renewable Subscription", "Production");

    let row = handle_consumption_request(
        &state,
        &client,
        &app,
        &tx,
        Some(now.timestamp_millis()),
        Some("UNINTENDED_PURCHASE"),
        now,
    )
    .await
    .unwrap();
    assert_eq!(row.consumption_status, "sent");
    let calls = apple.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].method, fr_stores::apple::AppleMethod::Put);
    assert!(
        calls[0]
            .url
            .ends_with("/inApps/v2/transactions/consumption/1001"),
        "{}",
        calls[0].url
    );
    let sent: Value = serde_json::from_str(calls[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(sent["refundPreference"], "GRANT_FULL");
    assert_eq!(sent["customerConsented"], true);
    let stored = request(&client, "1001").await;
    assert_eq!(stored["policy_name"], "iOS customers");
    assert_eq!(stored["preference"], "prefer_refund");
    assert_eq!(stored["app_user_id"], "user-1");
    assert_eq!(stored["customer_id"], "cus_1");
    assert_eq!(stored["amount_usd"], 9.99);
    assert_eq!(stored["reason"], "UNINTENDED_PURCHASE");
    assert_eq!(stored["deadline_at"], "2026-02-15T12:00:00.000Z");
    assert_eq!(stored["consumption"]["refundPreference"], "GRANT_FULL");
    assert_eq!(stored["attempts"], 1);

    // Apple repeats the notification: no second answer.
    handle_consumption_request(&state, &client, &app, &tx, None, None, now)
        .await
        .unwrap();
    assert_eq!(apple.calls().len(), 1);

    // Apple refunds it: the request is approved.
    note_apple_refund(&client, "proj_r", "app_store", "1001", now)
        .await
        .unwrap();
    assert_eq!(request(&client, "1001").await["outcome"], "approved");
}

#[tokio::test]
async fn no_consent_or_do_not_respond_sends_nothing() {
    let db = TestDb::start(&seed()).await;
    let client = db.client();
    let now = at("2026-02-15T00:00:00Z");
    let apple = FakeApple::answering(&[]);
    let state = AppState::with_clock(db.url(), now).with_apple_gateway(apple.clone());
    let app = app(&client).await;
    client
        .execute(
            "update projects set refund_settings = '{\"default_preference\": \"prefer_refund\", \"customer_consented\": false}'",
            &[],
        )
        .await
        .unwrap();
    let tx = transaction("1001", "Auto-Renewable Subscription", "Production");
    let row = handle_consumption_request(&state, &client, &app, &tx, None, None, now)
        .await
        .unwrap();
    assert_eq!(row.consumption_status, "skipped");
    assert!(
        request(&client, "1001").await["last_error"]
            .as_str()
            .unwrap()
            .contains("consent")
    );

    client
        .execute(
            "update projects set refund_settings = '{\"customer_consented\": true}'",
            &[],
        )
        .await
        .unwrap();
    let tx = transaction("2001", "Consumable", "Production");
    let row = handle_consumption_request(&state, &client, &app, &tx, None, None, now)
        .await
        .unwrap();
    assert_eq!(
        row.consumption_status, "skipped",
        "the default does not respond"
    );
    let stored = request(&client, "2001").await;
    assert_eq!(stored["policy_name"], "Default policy");
    assert_eq!(stored["preference"], "do_not_respond");
    assert!(apple.calls().is_empty());
}

#[tokio::test]
async fn a_passing_failure_backs_off_and_the_tick_retries_inside_the_window() {
    let db = TestDb::start(&seed()).await;
    let client = db.client();
    let now = at("2026-02-15T00:00:00Z");
    let apple = FakeApple::answering(&[(500, ""), (503, "")]);
    let state = AppState::with_clock(db.url(), now).with_apple_gateway(apple.clone());
    let app = app(&client).await;
    let tx = transaction("1001", "Auto-Renewable Subscription", "Sandbox");

    let row = handle_consumption_request(
        &state,
        &client,
        &app,
        &tx,
        Some(now.timestamp_millis()),
        None,
        now,
    )
    .await
    .unwrap();
    assert_eq!(row.consumption_status, "pending");
    assert_eq!(row.attempts, 1);
    assert_eq!(row.next_attempt_at, Some(now + Duration::minutes(5)));
    assert!(
        apple.calls()[0].url.contains("sandbox"),
        "{}",
        apple.calls()[0].url
    );
    assert_eq!(
        request(&client, "1001").await["preference"],
        "prefer_no_refund"
    );

    // Not due yet.
    assert_eq!(
        retry_due_consumption(&state, &client, now + Duration::minutes(4))
            .await
            .unwrap(),
        0
    );
    // Due: a second failure waits 15 minutes.
    let second = now + Duration::minutes(5);
    assert_eq!(
        retry_due_consumption(&state, &client, second)
            .await
            .unwrap(),
        1
    );
    let stored = request(&client, "1001").await;
    assert_eq!(stored["attempts"], 2);
    assert_eq!(stored["next_attempt_at"], "2026-02-15T00:20:00.000Z");
    // The third attempt goes through.
    let third = second + Duration::minutes(15);
    assert_eq!(
        retry_due_consumption(&state, &client, third).await.unwrap(),
        1
    );
    let stored = request(&client, "1001").await;
    assert_eq!(stored["consumption_status"], "sent");
    assert_eq!(stored["attempts"], 3);
    assert!(stored["last_error"].is_null());
    assert_eq!(apple.calls().len(), 3);
    // Nothing else is due.
    assert_eq!(
        retry_due_consumption(&state, &client, third + Duration::hours(1))
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn the_window_closes_and_apple_refusals_are_final() {
    let db = TestDb::start(&seed()).await;
    let client = db.client();
    let now = at("2026-02-15T00:00:00Z");
    let apple = FakeApple::answering(&[(
        400,
        r#"{"errorCode":4000210,"errorMessage":"This transaction is an Advanced Commerce transaction."}"#,
    )]);
    let state = AppState::with_clock(db.url(), now).with_apple_gateway(apple.clone());
    let app = app(&client).await;

    // Asked 12 hours ago (minus a minute): inside the deadline's margin, nothing is sent.
    let asked = now - Duration::hours(12) + Duration::minutes(1);
    let tx = transaction("1001", "Auto-Renewable Subscription", "Production");
    handle_consumption_request(
        &state,
        &client,
        &app,
        &tx,
        Some(asked.timestamp_millis()),
        None,
        now,
    )
    .await
    .unwrap();
    let stored = request(&client, "1001").await;
    assert_eq!(
        stored["consumption_status"], "expired",
        "the window closes before an answer: {stored}"
    );
    assert!(apple.calls().is_empty());

    // Apple refuses the body itself: no retry, with the Advanced Commerce explanation.
    let tx = transaction("3001", "Consumable", "Production");
    handle_consumption_request(&state, &client, &app, &tx, None, None, now)
        .await
        .unwrap();
    let stored = request(&client, "3001").await;
    assert_eq!(stored["consumption_status"], "failed");
    assert!(
        stored["last_error"]
            .as_str()
            .unwrap()
            .starts_with("Apple says this is an Advanced Commerce API transaction"),
        "{stored}"
    );
}

#[tokio::test]
async fn refunds_from_every_store_are_recorded_once() {
    let db = TestDb::start(&seed()).await;
    let client = db.client();
    let now = at("2026-02-15T00:00:00Z");
    let seen = SeenRefund {
        project_id: "proj_r",
        app_id: None,
        customer_id: "cus_1",
        store: "play_store",
        transaction_id: "GPA.1",
        original_transaction_id: None,
        product_id: "coins",
        sandbox: false,
        amount_usd: Some(4.99),
        at: now,
        now,
    };
    note_refund(&client, &seen).await.unwrap();
    note_refund(&client, &seen).await.unwrap();
    let count: i64 = client
        .query_one("select count(*) as n from refund_requests", &[])
        .await
        .unwrap()
        .get("n");
    assert_eq!(count, 1);
    let stored = request(&client, "GPA.1").await;
    assert_eq!(stored["consumption_status"], "not_applicable");
    assert_eq!(stored["outcome"], "approved");
    assert_eq!(stored["reason"], "Voided purchase or chargeback");
    assert_eq!(stored["preference"], "prefer_no_refund");

    // Apple declines a refund it never asked us about: recorded as declined.
    let app = app(&client).await;
    let tx = transaction("1001", "Auto-Renewable Subscription", "Production");
    note_refund_declined(&client, &app, &tx, now, now)
        .await
        .unwrap();
    let stored = request(&client, "1001").await;
    assert_eq!(stored["consumption_status"], "not_requested");
    assert_eq!(stored["outcome"], "declined");
    assert_eq!(stored["customer_id"], "cus_1");
}
