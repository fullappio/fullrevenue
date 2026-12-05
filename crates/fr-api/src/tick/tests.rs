//! The maintenance tick's jobs against a real SQLite database (`fr-test-support`), with the cases of
//! the TypeScript tests next to each source (`test/tick.test.ts`, `test/apple-notifications.test.ts`,
//! `test/funnels.test.ts`).

use std::collections::BTreeMap;
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};
use fr_db::Executor;
use fr_test_support::TestDb;
use serde_json::Value;

use super::*;
use crate::webhook_delivery::{
    ExportFuture, ExportTransport, HttpError, HttpRequest, HttpResponse,
};

pub(super) fn at(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .expect("a test date")
        .with_timezone(&Utc)
}

/// A project, an iOS app (forwarding to `forward_url` when given) and one customer `cus_1` known as
/// `user-1` (and an anonymous alias).
pub(super) const BASE_SEED: &str = "
insert into projects (id, name) values ('proj_t', 'Tick');
insert into apps (id, project_id, name, type, public_key, bundle_id)
  values ('app_ios', 'proj_t', 'iOS', 'app_store', 'appl_tick', 'com.example.tick');
insert into customers (id, project_id, original_app_user_id, first_seen, last_seen)
  values ('cus_1', 'proj_t', '$RCAnonymousID:abc', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z');
insert into customer_aliases (project_id, app_user_id, customer_id)
  values ('proj_t', '$RCAnonymousID:abc', 'cus_1'), ('proj_t', 'user-1', 'cus_1');
";

async fn subscription(client: &fr_db::Client, id: &str, expires: &str, grace: Option<&str>) {
    client
        .execute(
            "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
             product_identifier, is_sandbox, purchase_date, original_purchase_date, expires_date, \
             grace_period_expires_date, period_type, ownership_type, store_transaction_id, \
             original_transaction_id, price_amount, price_currency, price_usd, \
             unsubscribe_detected_at) \
             values ($1, 'proj_t', 'cus_1', 'app_ios', 'app_store', $1, 'monthly', false, \
             '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', $2, $3, 'normal', \
             'PURCHASED', $1 || '_tx', $1, 9.99, 'USD', 9.99, '2026-01-15T00:00:00.000Z')",
            &[&id, &at(expires), &grace.map(at)],
        )
        .await
        .expect("insert subscription");
}

async fn events(client: &fr_db::Client) -> Vec<Value> {
    client
        .query(
            "select payload from events order by event_timestamp_ms, id",
            &[],
        )
        .await
        .expect("events read")
        .iter()
        .map(|row| row.get::<_, Value>("payload")["event"].clone())
        .collect()
}

#[tokio::test]
async fn expiration_is_recorded_once_after_access_and_grace_end() {
    let db = TestDb::start(BASE_SEED).await;
    let client = db.client();
    subscription(&client, "sub_ended", "2026-02-01T00:00:00Z", None).await;
    subscription(
        &client,
        "sub_grace",
        "2026-02-01T00:00:00Z",
        Some("2026-02-10T00:00:00Z"),
    )
    .await;
    subscription(&client, "sub_live", "2026-03-01T00:00:00Z", None).await;
    let now = at("2026-02-05T00:00:00Z");

    let first = crate::receipts::record_due_expirations(&client, now, None)
        .await
        .unwrap();
    assert_eq!(first, 1);
    let recorded = events(&client).await;
    assert_eq!(recorded.len(), 1);
    let event = &recorded[0];
    assert_eq!(event["type"], "EXPIRATION");
    assert_eq!(
        event["app_user_id"], "user-1",
        "the first non-anonymous alias"
    );
    assert_eq!(event["expiration_reason"], "UNSUBSCRIBE");
    assert_eq!(event["original_transaction_id"], "sub_ended");
    assert_eq!(event["product_id"], "monthly");
    assert_eq!(event["price"], 0, "EXPIRATION moves no money");
    // A second run finds nothing: the chain is marked.
    let again = crate::receipts::record_due_expirations(&client, now, None)
        .await
        .unwrap();
    assert_eq!(again, 0);
    // The grace period ends: that chain expires too.
    let later = crate::receipts::record_due_expirations(&client, at("2026-02-11T00:00:00Z"), None)
        .await
        .unwrap();
    assert_eq!(later, 1);
    assert_eq!(events(&client).await.len(), 2);
}

#[tokio::test]
async fn refunded_and_moving_chains_get_no_event() {
    let db = TestDb::start(BASE_SEED).await;
    let client = db.client();
    subscription(&client, "sub_refunded", "2026-02-01T00:00:00Z", None).await;
    client
        .execute(
            "update subscriptions set refunded_at = '2026-01-20T00:00:00.000Z' where id = 'sub_refunded'",
            &[],
        )
        .await
        .unwrap();
    let now = at("2026-02-05T00:00:00Z");
    assert_eq!(
        crate::receipts::record_due_expirations(&client, now, None)
            .await
            .unwrap(),
        1,
        "the refunded chain is marked"
    );
    assert!(events(&client).await.is_empty(), "but no event is recorded");

    subscription(&client, "sub_moving", "2026-02-01T00:00:00Z", None).await;
    client
        .execute("update projects set move_state = 'incoming'", &[])
        .await
        .unwrap();
    assert_eq!(
        crate::receipts::record_due_expirations(&client, now, None)
            .await
            .unwrap(),
        0,
        "a moving project is left to its server"
    );
    // One chain only (the move's end) still works.
    assert_eq!(
        crate::receipts::record_due_expirations(
            &client,
            now,
            Some(("proj_t", "app_store", "sub_moving"))
        )
        .await
        .unwrap(),
        1
    );
}

/// A transport that records each request and answers with `status`, or fails when `status` is 0.
pub(super) struct FakeTransport {
    pub status: u16,
    pub sent: Mutex<Vec<HttpRequest>>,
}

impl FakeTransport {
    pub fn new(status: u16) -> Self {
        Self {
            status,
            sent: Mutex::new(Vec::new()),
        }
    }

    pub fn count(&self) -> usize {
        self.sent.lock().unwrap().len()
    }
}

impl ExportTransport for FakeTransport {
    fn send<'a>(&'a self, request: HttpRequest) -> ExportFuture<'a> {
        Box::pin(async move {
            self.sent.lock().unwrap().push(request);
            if self.status == 0 {
                return Err(HttpError {
                    message: "fetch failed".to_owned(),
                    ms: 0,
                });
            }
            Ok(HttpResponse {
                status: self.status,
                body: "ok".to_owned(),
                ms: 0,
            })
        })
    }
}

async fn forwarded_notification(client: &fr_db::Client, created: &str) {
    client
        .execute(
            "update apps set notification_forward_url = 'https://example.test/apple-forward'",
            &[],
        )
        .await
        .unwrap();
    client
        .execute(
            "insert into store_notifications (id, project_id, app_id, store, body, created_at, \
             forward_status) values ('ntf_1', 'proj_t', 'app_ios', 'app_store', \
             '{\"signedPayload\":\"x\"}', $1, 0)",
            &[&at(created)],
        )
        .await
        .unwrap();
}

async fn forward_status(client: &fr_db::Client) -> Option<i32> {
    client
        .query_one(
            "select forward_status from store_notifications where id = 'ntf_1'",
            &[],
        )
        .await
        .unwrap()
        .get("forward_status")
}

#[tokio::test]
async fn a_forward_with_no_answer_is_retried_once_after_two_minutes() {
    let db = TestDb::start(BASE_SEED).await;
    let client = db.client();
    let t = at("2026-02-05T12:00:00Z");
    forwarded_notification(&client, "2026-02-05T12:00:00Z").await;
    let ok = FakeTransport::new(200);
    let retry = |now| forwards::retry_apple_forwards(&client, &ok, now, false, 20);
    assert_eq!(
        retry(t + Duration::minutes(1)).await.unwrap(),
        0,
        "too soon"
    );
    // Two overlapping runs: the row is claimed by one, so the target gets it once.
    let (a, b) = tokio::join!(
        retry(t + Duration::minutes(3)),
        retry(t + Duration::minutes(3))
    );
    let mut runs = [a.unwrap(), b.unwrap()];
    runs.sort();
    assert_eq!(runs, [0, 1]);
    assert_eq!(ok.count(), 1);
    assert_eq!(ok.sent.lock().unwrap()[0].body, "{\"signedPayload\":\"x\"}");
    assert_eq!(forward_status(&client).await, Some(200));
    assert_eq!(retry(t + Duration::minutes(4)).await.unwrap(), 0);
}

#[tokio::test]
async fn a_failed_retry_is_marked_and_old_forwards_are_left_alone() {
    let db = TestDb::start(BASE_SEED).await;
    let client = db.client();
    let t = at("2026-02-05T12:00:00Z");
    forwarded_notification(&client, "2026-02-05T12:00:00Z").await;
    let down = FakeTransport::new(0);
    assert_eq!(
        forwards::retry_apple_forwards(&client, &down, t + Duration::hours(7), false, 20)
            .await
            .unwrap(),
        0
    );
    assert_eq!(down.count(), 0, "older than six hours: never retried");
    assert_eq!(
        forwards::retry_apple_forwards(&client, &down, t + Duration::minutes(3), false, 20)
            .await
            .unwrap(),
        0
    );
    assert_eq!(down.count(), 1);
    assert_eq!(forward_status(&client).await, Some(FORWARD_RETRY_FAILED));
    forwards::retry_apple_forwards(&client, &down, t + Duration::minutes(4), false, 20)
        .await
        .unwrap();
    assert_eq!(down.count(), 1, "a failed retry is not sent again");
}

#[tokio::test]
async fn pruning_removes_old_rejected_requests_windows_and_streams() {
    let db = TestDb::start(BASE_SEED).await;
    let client = db.client();
    client
        .batch_execute(
            "insert into store_notifications (id, project_id, app_id, store, body, rejected, created_at) values
               ('ntf_old', 'proj_t', 'app_ios', 'app_store', '{}', 1, '2026-01-01T00:00:00.000Z'),
               ('ntf_new', 'proj_t', 'app_ios', 'app_store', '{}', 1, '2026-02-04T00:00:00.000Z'),
               ('ntf_ok', 'proj_t', 'app_ios', 'app_store', '{}', 0, '2026-01-01T00:00:00.000Z');
             insert into rate_limits (key, window_start, count) values
               ('old', '2026-02-01T00:00:00.000Z', 1), ('new', '2026-02-04T12:00:00.000Z', 1);",
        )
        .await
        .unwrap();
    let pruned = pruning::prune(&client, at("2026-02-05T00:00:00Z"))
        .await
        .unwrap();
    assert_eq!(pruned, 2);
    let left: Vec<String> = client
        .query("select id from store_notifications order by id", &[])
        .await
        .unwrap()
        .iter()
        .map(|row| row.get("id"))
        .collect();
    assert_eq!(left, ["ntf_new", "ntf_ok"]);
}

#[tokio::test]
async fn funnel_visitor_ip_and_user_agent_go_after_seven_days() {
    let db = TestDb::start(BASE_SEED).await;
    let client = db.client();
    client
        .batch_execute(
            "insert into funnels (id, project_id, name, slug, draft) values ('fun_1', 'proj_t', 'F', 'f', '{}');
             insert into funnel_events (id, project_id, funnel_id, session_id, type, properties, created_at) values
               ('fe_old', 'proj_t', 'fun_1', 's', 'funnel_viewed', '{\"client_ip\":\"1.2.3.4\",\"client_user_agent\":\"UA\",\"page\":\"/\"}', '2026-01-25T00:00:00.000Z'),
               ('fe_new', 'proj_t', 'fun_1', 's', 'funnel_viewed', '{\"client_ip\":\"1.2.3.4\"}', '2026-02-03T00:00:00.000Z');
             insert into events (id, project_id, type, environment, payload, event_timestamp_ms, created_at) values
               ('ev_old', 'proj_t', 'FUNNEL_VIEWED', 'production', '{\"event\":{\"client_ip\":\"1.2.3.4\",\"client_user_agent\":\"UA\",\"id\":\"ev_old\"}}', 0, '2026-01-25T00:00:00.000Z'),
               ('ev_other', 'proj_t', 'INITIAL_PURCHASE', 'production', '{\"event\":{\"client_ip\":\"1.2.3.4\"}}', 0, '2026-01-25T00:00:00.000Z');",
        )
        .await
        .unwrap();
    let changed = pruning::purge_funnel_client_context(&client, at("2026-02-05T00:00:00Z"))
        .await
        .unwrap();
    assert_eq!(changed, 2);
    let properties = |id: &'static str| {
        let client = client.clone();
        async move {
            client
                .query_one("select properties from funnel_events where id = $1", &[&id])
                .await
                .unwrap()
                .get::<_, Value>("properties")
        }
    };
    assert_eq!(
        properties("fe_old").await,
        serde_json::json!({ "page": "/" })
    );
    assert_eq!(properties("fe_new").await["client_ip"], "1.2.3.4");
    let payload: Value = client
        .query_one("select payload from events where id = 'ev_old'", &[])
        .await
        .unwrap()
        .get("payload");
    assert_eq!(payload, serde_json::json!({ "event": { "id": "ev_old" } }));
    let other: Value = client
        .query_one("select payload from events where id = 'ev_other'", &[])
        .await
        .unwrap()
        .get("payload");
    assert_eq!(
        other["event"]["client_ip"], "1.2.3.4",
        "only FUNNEL_* events"
    );
}

#[test]
fn hourly_jobs_run_at_minute_seven_once_an_hour() {
    let last = AtomicI64::new(-1);
    assert!(!hourly_due(at("2026-02-05T12:06:00Z"), &last));
    assert!(hourly_due(at("2026-02-05T12:07:00Z"), &last));
    assert!(!hourly_due(at("2026-02-05T12:07:30Z"), &last));
    assert!(hourly_due(at("2026-02-05T13:07:00Z"), &last));
}

// ── Daily chart rollups (revenuedot/revenuedot#146) ────────────────────────────────────────────

/// Seven customers with purchases and renewals on the App Store and Google Play, one refund, one
/// ad revenue event of no known customer.
async fn rollup_seed(client: &fr_db::Client) {
    client
        .batch_execute(
            "insert into apps (id, project_id, name, type, public_key)
               values ('app_play', 'proj_t', 'Android', 'play_store', 'goog_tick');",
        )
        .await
        .unwrap();
    for i in 0..7 {
        let customer = format!("c{i}");
        let day = 1 + i * 3;
        let first = format!("2026-03-{day:02}T08:00:00.000Z");
        client
            .execute(
                "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) \
                 values ($1, 'proj_t', $1, $2, $2)",
                &[&customer, &first],
            )
            .await
            .unwrap();
        let (store, app) = if i % 2 == 0 {
            ("app_store", "app_ios")
        } else {
            ("play_store", "app_play")
        };
        for (n, kind) in ["purchase", "renewal", "renewal"].iter().enumerate() {
            let purchased = format!("2026-{:02}-{day:02}T09:00:00.000Z", 3 + n);
            let expires = format!("2026-{:02}-{day:02}T09:00:00.000Z", 4 + n);
            client
                .execute(
                    "insert into transactions (id, project_id, customer_id, app_id, store, \
                     store_transaction_id, product_identifier, kind, purchased_at, expires_at, \
                     revenue_usd, price_amount, price_currency, country_code) \
                     values ($1, 'proj_t', $2, $3, $4, $1, 'monthly', $5, $6, $7, 9.99, 9.99, \
                     'USD', 'US')",
                    &[
                        &format!("tx_{customer}_{n}"),
                        &customer,
                        &app,
                        &store,
                        kind,
                        &purchased,
                        &expires,
                    ],
                )
                .await
                .unwrap();
        }
        client
            .execute(
                "insert into subscriptions (id, project_id, customer_id, app_id, store, store_key, \
                 product_identifier, purchase_date, original_purchase_date, expires_date, \
                 period_type, ownership_type) \
                 values ($1, 'proj_t', $2, $3, $4, $1, 'monthly', $5, $5, $6, 'normal', 'PURCHASED')",
                &[
                    &format!("sub_{customer}"),
                    &customer,
                    &app,
                    &store,
                    &format!("2026-03-{day:02}T09:00:00.000Z"),
                    &format!("2026-06-{day:02}T09:00:00.000Z"),
                ],
            )
            .await
            .unwrap();
    }
    client
        .batch_execute(
            "insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id,
               product_identifier, kind, purchased_at, revenue_usd, price_amount, price_currency)
               values ('tx_refund', 'proj_t', 'c2', 'app_ios', 'app_store', 'tx_c2_1', 'monthly',
               'refund', '2026-04-20T00:00:00.000Z', -9.99, -9.99, 'USD');
             insert into sdk_events (id, project_id, app_id, app_user_id, type, is_sandbox, payload, occurred_at)
               values ('sdk_1', 'proj_t', 'app_ios', 'nobody', 'rc_ads_ad_revenue', 0,
               '{\"revenue_micros\": 1500000, \"currency\": \"USD\"}', '2026-04-02T00:00:00.000Z');",
        )
        .await
        .unwrap();
}

async fn stored_days(client: &fr_db::Client) -> BTreeMap<i64, Value> {
    let generation: Option<i64> = client
        .query_one(
            "select generation from chart_rollup_state where project_id = 'proj_t' and is_sandbox = 0",
            &[],
        )
        .await
        .unwrap()
        .get("generation");
    client
        .query(
            "select day_ms, data from chart_rollups where project_id = 'proj_t' \
             and is_sandbox = 0 and generation = $1 order by day_ms",
            &[&generation],
        )
        .await
        .unwrap()
        .iter()
        .map(|row| (row.get::<_, i64>("day_ms"), row.get::<_, Value>("data")))
        .collect()
}

/// The days of one computation over every customer, as a build in one batch stores them.
async fn live_days(client: &fr_db::Client, now: DateTime<Utc>) -> BTreeMap<i64, Value> {
    let input = fr_db::charts::load(
        client,
        &fr_db::charts::ChartLoadOptions {
            project_id: "proj_t".to_owned(),
            sandbox: false,
            now,
            currency: "USD".to_owned(),
            as_of: None,
            sources: fr_db::charts::ChartSources {
                sdk_types: fr_db::charts::AD_TYPES
                    .iter()
                    .map(|t| (*t).to_owned())
                    .collect(),
                ..Default::default()
            },
        },
    )
    .await
    .unwrap();
    let from = fr_charts::first_data_day(&input).unwrap();
    let end = fr_charts::day_start(now.timestamp_millis()) + 86_400_000;
    let mut acc = BTreeMap::new();
    fr_charts::add_rollup_days(&mut acc, fr_charts::compute_rollup_days(&input, from, end));
    fr_charts::finish_rollup_days(&mut acc);
    acc.into_iter()
        .map(|(day, data)| (day, serde_json::to_value(data).unwrap()))
        .collect()
}

fn assert_days_close(got: &BTreeMap<i64, Value>, want: &BTreeMap<i64, Value>) {
    assert_eq!(
        got.keys().collect::<Vec<_>>(),
        want.keys().collect::<Vec<_>>(),
        "the same days"
    );
    for (day, w) in want {
        let g = &got[day];
        for (key, values) in w.as_object().unwrap() {
            let have = g[key].as_array().unwrap_or_else(|| panic!("{day} {key}"));
            for (i, v) in values.as_array().unwrap().iter().enumerate() {
                let (a, b) = (v.as_f64(), have.get(i).and_then(Value::as_f64));
                let same = match (a, b) {
                    (Some(a), Some(b)) => (a - b).abs() < 1e-6,
                    (a, b) => a.unwrap_or(0.0) == b.unwrap_or(0.0),
                };
                assert!(same, "{day} {key}[{i}]: {v} != {:?}", have.get(i));
            }
        }
    }
}

async fn viewed(client: &fr_db::Client, now: DateTime<Utc>) {
    client
        .execute(
            "insert into chart_rollup_state (project_id, is_sandbox, viewed_at, updated_at) \
             values ('proj_t', 0, $1, '1970-01-01T00:00:00.000Z') \
             on conflict (project_id, is_sandbox) do update set viewed_at = excluded.viewed_at",
            &[&now],
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_build_in_batches_over_several_runs_equals_one_computation() {
    let db = TestDb::start(BASE_SEED).await;
    let client = db.client();
    rollup_seed(&client).await;
    let now = at("2026-06-10T12:00:00Z");
    viewed(&client, now).await;
    // A deadline already past: each run adds one batch of two customers and pauses.
    let mut runs = 0;
    loop {
        runs += 1;
        let result = rollups::refresh_rollups(
            &client,
            "proj_t",
            false,
            now,
            rollups::wall_ms() - 1,
            false,
            Some(2),
        )
        .await
        .unwrap();
        assert_eq!(result.batches, 1);
        assert_eq!(result.started, runs == 1);
        if result.done {
            assert_eq!(result.runs, runs);
            break;
        }
        let cursor: Option<String> = client
            .query_one("select build_cursor from chart_rollup_state", &[])
            .await
            .unwrap()
            .get("build_cursor");
        assert!(cursor.is_some(), "a paused build keeps its place");
        assert!(runs < 10);
    }
    // c0..c6 and the base seed's `cus_1` (no rows) in batches of two: (·, c1], (c1, c3],
    // (c3, c5], (c5, cus_1], then the empty (cus_1, ·) finds fewer than two left and ends.
    assert_eq!(runs, 5);
    assert_days_close(&stored_days(&client).await, &live_days(&client, now).await);
    let state = client
        .query_one(
            "select build_cursor, build_partial, lease_token, version from chart_rollup_state",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(state.get::<_, Option<String>>("build_cursor"), None);
    assert_eq!(state.get::<_, Option<String>>("lease_token"), None);
    assert_eq!(
        state.get::<_, Option<String>>("version").as_deref(),
        Some(fr_charts::ROLLUP_VERSION)
    );
    // Served and not viewed since: nothing is due.
    let again = rollups::refresh_rollups(
        &client,
        "proj_t",
        false,
        now + Duration::minutes(30),
        rollups::wall_ms() + 60_000,
        false,
        None,
    )
    .await
    .unwrap();
    assert!(again.skipped && again.done && !again.busy);
}

#[tokio::test]
async fn the_job_builds_viewed_projects_and_forgets_unviewed_ones() {
    let db = TestDb::start(BASE_SEED).await;
    let client = db.client();
    rollup_seed(&client).await;
    let now = at("2026-06-10T12:00:00Z");
    // Never viewed: nothing is built.
    let run = rollups::run_rollup_job(&client, now, 60_000, None)
        .await
        .unwrap();
    assert_eq!(run, rollups::RollupRun::default());
    viewed(&client, now).await;
    let run = rollups::run_rollup_job(&client, now, 60_000, Some(3))
        .await
        .unwrap();
    assert_eq!(run.builds, 1);
    assert!(run.days > 0);
    assert_days_close(&stored_days(&client).await, &live_days(&client, now).await);
    // A lease another run holds: the project is busy.
    client
        .execute(
            "update chart_rollup_state set lease_until = $1, viewed_at = $2",
            &[&at("2100-01-01T00:00:00Z"), &(now + Duration::minutes(20))],
        )
        .await
        .unwrap();
    let held = rollups::refresh_rollups(
        &client,
        "proj_t",
        false,
        now + Duration::minutes(20),
        rollups::wall_ms() + 60_000,
        false,
        None,
    )
    .await
    .unwrap();
    assert!(held.busy);
    // A week without a view: the state and its days are deleted.
    let run = rollups::run_rollup_job(&client, now + Duration::days(8), 60_000, None)
        .await
        .unwrap();
    assert_eq!(run.forgotten, 1);
    let left: i64 = client
        .query_one("select count(*) as n from chart_rollups", &[])
        .await
        .unwrap()
        .get("n");
    assert_eq!(left, 0);
}

#[tokio::test]
async fn play_tier_crossings_in_sql_match_the_core() {
    let db = TestDb::start(BASE_SEED).await;
    let client = db.client();
    rollup_seed(&client).await;
    // Two big Google Play sales take app_play's 2026 past $1M at the second one.
    client
        .batch_execute(
            "insert into transactions (id, project_id, customer_id, app_id, store, store_transaction_id,
               product_identifier, kind, purchased_at, revenue_usd) values
               ('big_a', 'proj_t', 'c1', 'app_play', 'play_store', 'big_a', 'lifetime', 'one_time', '2026-05-01T00:00:00.000Z', 600000),
               ('big_b', 'proj_t', 'c3', 'app_play', 'play_store', 'big_b', 'lifetime', 'one_time', '2026-05-02T00:00:00.000Z', 600000);",
        )
        .await
        .unwrap();
    let crossings = fr_db::charts::play_tier_crossings_of(&client, "proj_t", false, None)
        .await
        .unwrap();
    let rows = client
        .query(
            "select id, store, app_id, purchased_at, revenue_usd, kind from transactions",
            &[],
        )
        .await
        .unwrap();
    let txs: Vec<fr_core::commission::CommissionTx> = rows
        .iter()
        .map(|row| fr_core::commission::CommissionTx {
            id: row.get("id"),
            store: row.get("store"),
            app_id: row.get("app_id"),
            at: row
                .get::<_, DateTime<Utc>>("purchased_at")
                .timestamp_millis(),
            usd: row.get("revenue_usd"),
            kind: row.get("kind"),
            country: None,
            first_seen: None,
        })
        .collect();
    assert_eq!(crossings, fr_core::commission::play_tier_crossings(&txs));
    assert_eq!(
        crossings.get("app_play|2026").map(|(_, id)| id.as_str()),
        Some("big_b")
    );
}
