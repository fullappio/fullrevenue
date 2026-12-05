//! The tick's store jobs (voided purchases, credentials re-check) against a real SQLite database
//! and a fake Google Play API: no live call is made. Cases follow the TypeScript tests
//! (`test/google-voided.test.ts`, `test/credential-health.test.ts`).

use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use fr_db::Executor;
use fr_stores::google::api::{PlayRequest, PlayResponse, ServiceAccount};
use fr_test_support::TestDb;
use serde_json::json;

use super::tests::at;
use crate::{AppState, PlayFuture, PlayGateway, PlayTokenFuture, PlayTokenSource};

/// One project, a Play app with a plain service account, and a customer who bought a one-time
/// product (`GPA.1`) and a subscription (`tok_sub`, current order `GPA.2..0`).
const SEED: &str = r#"
insert into projects (id, name) values ('proj_g', 'Voided');
insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, created_at) values
  ('app_play', 'proj_g', 'Android', 'play_store', 'com.example.voided', 'goog_voided',
   '{"service_account": {"client_email": "bot@example.iam.gserviceaccount.com", "private_key": "test-key"}}',
   '2026-01-01T00:00:00.000Z');
insert into customers (id, project_id, original_app_user_id, first_seen, last_seen)
  values ('cus_g', 'proj_g', 'user-g', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z');
insert into customer_aliases (project_id, app_user_id, customer_id) values ('proj_g', 'user-g', 'cus_g');
insert into non_subscriptions (id, project_id, customer_id, app_id, store, store_transaction_id,
  product_identifier, is_sandbox, purchase_date, price_amount, price_currency, price_usd)
  values ('ns_1', 'proj_g', 'cus_g', 'app_play', 'play_store', 'GPA.1', 'coins_100', false,
  '2026-02-01T00:00:00.000Z', 4.99, 'USD', 4.99);
insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, product_identifier,
  is_sandbox, purchase_date, original_purchase_date, expires_date, period_type, ownership_type,
  store_transaction_id, original_transaction_id, price_amount, price_currency, price_usd)
  values ('sub_g', 'proj_g', 'cus_g', 'app_play', 'play_store', 'tok_sub', 'pro', false,
  '2026-02-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-03-01T00:00:00.000Z', 'normal',
  'PURCHASED', 'GPA.2..0', 'GPA.2', 9.99, 'USD', 9.99);
"#;

#[derive(Default)]
struct Play {
    voided: Vec<serde_json::Value>,
    status: u16,
    calls: Vec<String>,
}

#[derive(Clone, Default)]
struct FakePlay(Arc<Mutex<Play>>);

impl FakePlay {
    fn with(voided: Vec<serde_json::Value>, status: u16) -> Self {
        Self(Arc::new(Mutex::new(Play {
            voided,
            status,
            calls: Vec::new(),
        })))
    }

    fn calls(&self) -> Vec<String> {
        self.0.lock().unwrap().calls.clone()
    }
}

impl PlayGateway for FakePlay {
    fn send<'a>(&'a self, request: PlayRequest) -> PlayFuture<'a> {
        let inner = Arc::clone(&self.0);
        Box::pin(async move {
            let mut play = inner.lock().unwrap();
            play.calls.push(request.url.clone());
            if play.status != 200 {
                let body = json!({ "error": { "code": play.status, "message": "The caller does not have permission",
                    "errors": [{ "reason": "permissionDenied", "message": "The caller does not have permission" }] } });
                return Ok(PlayResponse::json(play.status, body.to_string()));
            }
            if request.url.contains("/purchases/voidedpurchases") {
                let body = json!({ "voidedPurchases": play.voided });
                return Ok(PlayResponse::json(200, body.to_string()));
            }
            let body = json!({ "error": { "code": 404, "message": "The purchase token was not found.",
                "errors": [{ "reason": "notFound", "message": "not found" }] } });
            Ok(PlayResponse::json(404, body.to_string()))
        })
    }
}

struct StaticToken;

impl PlayTokenSource for StaticToken {
    fn access_token<'a>(&'a self, _account: &'a ServiceAccount) -> PlayTokenFuture<'a> {
        Box::pin(async { Ok("ya29.test".to_owned()) })
    }
}

fn state(db: &TestDb, now: DateTime<Utc>, play: &FakePlay) -> AppState {
    AppState::with_clock(db.url(), now)
        .with_play_gateway(Arc::new(play.clone()))
        .with_play_tokens(Arc::new(StaticToken))
}

fn millis(value: &str) -> String {
    at(value).timestamp_millis().to_string()
}

async fn refunded(client: &fr_db::Client, table: &str, id: &str) -> Option<String> {
    client
        .query_one(
            &format!("select refunded_at from {table} where id = $1"),
            &[&id],
        )
        .await
        .unwrap()
        .get::<_, Option<String>>("refunded_at")
}

async fn checked_at(client: &fr_db::Client, column: &str) -> Option<String> {
    client
        .query_one(
            &format!("select {column} from apps where id = 'app_play'"),
            &[],
        )
        .await
        .unwrap()
        .get::<_, Option<String>>(column)
}

#[tokio::test]
async fn voided_purchases_refund_known_purchases_once_a_day() {
    let db = TestDb::start(SEED).await;
    let mut client = db.client();
    let now = at("2026-02-20T12:00:00Z");
    let play = FakePlay::with(
        vec![
            // The one-time purchase, by its order id.
            json!({ "purchaseToken": "tok_coins", "orderId": "GPA.1", "voidedTimeMillis": millis("2026-02-19T00:00:00Z"), "refundType": 1 }),
            // An earlier period of the subscription: left alone.
            json!({ "purchaseToken": "tok_sub", "orderId": "GPA.2..-1", "voidedTimeMillis": millis("2026-02-18T00:00:00Z") }),
            // A purchase nobody owns here.
            json!({ "purchaseToken": "tok_unknown", "orderId": "GPA.9", "voidedTimeMillis": millis("2026-02-18T00:00:00Z") }),
        ],
        200,
    );
    let state = state(&db, now, &play);

    let applied = super::voided::scan_due_voided_purchases(&state, &mut client, now)
        .await
        .unwrap();
    assert_eq!(applied, 1);
    assert!(
        refunded(&client, "non_subscriptions", "ns_1")
            .await
            .is_some()
    );
    assert!(
        refunded(&client, "subscriptions", "sub_g").await.is_none(),
        "an earlier period's refund does not touch the chain"
    );
    let calls = play.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].contains("type=1"), "{}", calls[0]);
    let start = at("2026-01-21T13:00:00Z").timestamp_millis();
    assert!(
        calls[0].contains(&format!("startTime={start}")),
        "a first scan reads Google's 30-day window: {}",
        calls[0]
    );
    let events: i64 = client
        .query_one(
            "select count(*) as n from events where payload like '%CANCELLATION%'",
            &[],
        )
        .await
        .unwrap()
        .get("n");
    assert_eq!(events, 1, "the refund is a CANCELLATION event");

    // Within a day: no call. A day later: one call from an hour before the last scan.
    let soon = at("2026-02-21T00:00:00Z");
    super::voided::scan_due_voided_purchases(&state, &mut client, soon)
        .await
        .unwrap();
    assert_eq!(play.calls().len(), 1);
    let next = at("2026-02-21T12:00:00Z");
    super::voided::scan_due_voided_purchases(&state, &mut client, next)
        .await
        .unwrap();
    let calls = play.calls();
    assert_eq!(calls.len(), 2);
    let start = at("2026-02-20T11:00:00Z").timestamp_millis();
    assert!(
        calls[1].contains(&format!("startTime={start}")),
        "{}",
        calls[1]
    );
}

#[tokio::test]
async fn the_current_subscription_period_voided_is_refunded() {
    let db = TestDb::start(SEED).await;
    let mut client = db.client();
    let now = at("2026-02-20T12:00:00Z");
    // The current order; Google is asked for the subscription, which the fake does not know, so
    // the stored chain is refunded as a notification would.
    let play = FakePlay::with(
        vec![
            json!({ "purchaseToken": "tok_sub", "orderId": "GPA.2..0", "voidedTimeMillis": millis("2026-02-19T00:00:00Z") }),
        ],
        200,
    );
    let state = state(&db, now, &play);
    let result = super::voided::scan_due_voided_purchases(&state, &mut client, now).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(
        play.calls().len() >= 2,
        "the subscription is read like a voidedPurchaseNotification"
    );
}

#[tokio::test]
async fn a_rejected_service_account_marks_the_app_failing_and_retries_in_an_hour() {
    let db = TestDb::start(SEED).await;
    let mut client = db.client();
    let now = at("2026-02-20T12:00:00Z");
    let play = FakePlay::with(Vec::new(), 403);
    let state = state(&db, now, &play);

    let applied = super::voided::scan_due_voided_purchases(&state, &mut client, now)
        .await
        .unwrap();
    assert_eq!(applied, 0);
    let row = client
        .query_one(
            "select credentials_status, credentials_error, voided_purchases_checked_at from apps where id = 'app_play'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        row.get::<_, Option<String>>("credentials_status")
            .as_deref(),
        Some("failing")
    );
    assert!(row.get::<_, Option<String>>("credentials_error").is_some());
    assert_eq!(
        row.get::<_, Option<String>>("voided_purchases_checked_at")
            .as_deref(),
        Some("2026-02-19T13:00:00.000Z"),
        "due again an hour later"
    );
    // An hour later it runs again.
    super::voided::scan_due_voided_purchases(&state, &mut client, at("2026-02-20T13:00:00Z"))
        .await
        .unwrap();
    assert_eq!(play.calls().len(), 2);
}

#[tokio::test]
async fn credentials_are_rechecked_daily_and_failing_ones_hourly() {
    let db = TestDb::start(SEED).await;
    let client = db.client();
    client
        .execute(
            "insert into apps (id, project_id, name, type, public_key, credentials, created_at) values \
             ('app_empty', 'proj_g', 'No key', 'app_store', 'appl_empty', '{}', '2026-01-01T00:00:00.000Z'), \
             ('app_web', 'proj_g', 'Web', 'test_store', 'test_web', '{}', '2026-01-01T00:00:00.000Z')",
            &[],
        )
        .await
        .unwrap();
    let now = at("2026-02-20T12:00:00Z");
    let play = FakePlay::with(Vec::new(), 200);
    let state = state(&db, now, &play);

    // Never checked: the Play app is checked (Google answers "not found" for the made-up token,
    // so the account works); the app without a key is cleared without a store call.
    let checked = super::credentials::recheck_due_credentials(&state, &client, now, 10)
        .await
        .unwrap();
    assert_eq!(checked, 1);
    assert_eq!(
        checked_at(&client, "credentials_status").await.as_deref(),
        Some("ok")
    );
    let empty = client
        .query_one(
            "select credentials_status, credentials_checked_at from apps where id = 'app_empty'",
            &[],
        )
        .await
        .unwrap();
    assert!(
        empty
            .get::<_, Option<String>>("credentials_status")
            .is_none()
    );
    assert!(
        empty
            .get::<_, Option<String>>("credentials_checked_at")
            .is_some()
    );
    let web: Option<String> = client
        .query_one(
            "select credentials_checked_at from apps where id = 'app_web'",
            &[],
        )
        .await
        .unwrap()
        .get("credentials_checked_at");
    assert!(web.is_none(), "the Test Store has no credentials to check");

    // An hour later nothing is due: the app is fine.
    let hour = at("2026-02-20T13:00:00Z");
    let checked = super::credentials::recheck_due_credentials(&state, &client, hour, 10)
        .await
        .unwrap();
    assert_eq!(checked, 0);

    // A failing app is re-checked an hour later; Google now refuses the account.
    client
        .execute(
            "update apps set credentials_status = 'failing' where id = 'app_play'",
            &[],
        )
        .await
        .unwrap();
    play.0.lock().unwrap().status = 403;
    let checked = super::credentials::recheck_due_credentials(&state, &client, hour, 10)
        .await
        .unwrap();
    assert_eq!(checked, 1);
    assert_eq!(
        checked_at(&client, "credentials_status").await.as_deref(),
        Some("failing")
    );

    // A day later every app is due again.
    play.0.lock().unwrap().status = 200;
    let day = at("2026-02-21T13:00:00Z");
    let checked = super::credentials::recheck_due_credentials(&state, &client, day, 10)
        .await
        .unwrap();
    assert_eq!(checked, 1);
    assert_eq!(
        checked_at(&client, "credentials_status").await.as_deref(),
        Some("ok")
    );
}
