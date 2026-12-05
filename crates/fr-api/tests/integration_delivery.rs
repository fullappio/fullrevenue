#![recursion_limit = "512"]

//! The partner integration delivery worker against a real database:
//! `deliver_due` / `deliver_due_with` (`apps/server/src/services/integrations/deliver.ts`), the
//! claim lease, the retry schedule, the skip path, the delivery log's scrubbing, the BigQuery
//! table creation, and the fan-out (`queue.ts`).
//!
//! It opens a temp SQLite file with the generated schema, seeds projects, integrations and events,
//! and drives the worker with a fake [`HttpTransport`] that records every request and answers from
//! a script. No network: the transport is a fake and the BigQuery token is a fake too.
//!
//! What it proves:
//! - a delivered Slack message is the stored event's payload, the delivery row keeps the request,
//!   the body and the partner's answer, and the integration's counters reset;
//! - a 500 retries after 5 minutes, then the success delivers: the schedule and `last_error`;
//! - a 400 ends `failed` at once and counts one failed delivery against the integration;
//! - a transport error is an attempt with no status, retried on the same schedule;
//! - a builder with nothing to send marks the delivery `skipped`, with no attempt counted;
//! - a sealed secret map is unsealed for the request, never appears in the delivery log, and an
//!   unreadable one retries instead of failing;
//! - a delivery whose lease is live is not selected, and one whose lease ran out is due again;
//! - a paused integration and a project being moved get nothing;
//! - BigQuery creates its table on the first 404 `not found: table`, then inserts;
//! - the fan-out queues each event to the integrations whose environment, app and event filters
//!   match (paywall types add to the filter, opt-in types need naming), once per event;
//! - `run_delivery_tick` is the scheduler entry (opens its own connection).

use std::collections::VecDeque;

use std::sync::Mutex;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use fr_api::webhook_delivery::integration_delivery::{
    BigQueryAuthError, BigQueryToken, BigQueryTokenFuture, IntegrationRuntime, QueueInput,
    deliver_due, deliver_due_with, queue_deliveries, run_delivery_tick,
};
use fr_api::webhook_delivery::{HttpError, HttpFuture, HttpRequest, HttpResponse, HttpTransport};
use fr_db::Client;

use fr_secrets::{SecretKey, seal_secrets};

use fr_db::Executor;
use fr_db::Row;
use fr_test_support::{TestDb as TestDatabase, connect_ready};
fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-09-01T12:00:00Z")
        .expect("fixed time")
        .with_timezone(&Utc)
}

fn minutes(count: i64) -> chrono::Duration {
    chrono::Duration::minutes(count)
}

// ---- Fixtures -------------------------------------------------------------------------------

fn test_key() -> SecretKey {
    SecretKey::from_raw([7u8; 32])
}

fn seal(map: &[(&str, &str)]) -> String {
    let secrets: std::collections::BTreeMap<String, String> = map
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect();
    // A sealed map, exactly what the routes write with the deployment's key.
    let key = test_key();
    seal_secrets(&secrets, Some(&key))
        .expect("seal")
        .expect("a non-empty map")
}

/// The event the integration tests send: an App Store purchase (the same shape as the TypeScript
/// worker's fixtures).
fn event_json(id: &str) -> Value {
    json!({
        "api_version": "1.0",
        "event": {
            "id": id,
            "type": "INITIAL_PURCHASE",
            "event_timestamp_ms": 1_790_000_000_000i64,
            "app_id": "app_ios",
            "app_user_id": "user_42",
            "original_app_user_id": "$RCAnonymousID:abc",
            "aliases": ["$RCAnonymousID:abc", "user_42"],
            "product_id": "pro_monthly",
            "period_type": "NORMAL",
            "purchased_at_ms": 1_790_000_000_000i64,
            "expiration_at_ms": 1_792_592_000_000i64,
            "environment": "PRODUCTION",
            "entitlement_id": null,
            "entitlement_ids": ["pro"],
            "presented_offering_id": "default",
            "transaction_id": "2000000111",
            "original_transaction_id": "2000000111",
            "country_code": "DE",
            "currency": "EUR",
            "price": 10.79,
            "price_in_purchased_currency": 9.99,
            "store": "APP_STORE",
            "takehome_percentage": 0.7,
            "tax_percentage": 0,
            "commission_percentage": 0.3,
            "subscriber_attributes": {
                "$appsflyerId": { "value": "1700000000000-1234567", "updated_at_ms": 1i64 },
            },
        },
    })
}

#[allow(clippy::too_many_arguments)]
async fn add_integration(
    client: &Client,
    id: &str,
    project: &str,
    kind: &str,
    enabled: bool,
    environment: &str,
    app_id: Option<&str>,
    event_types: Option<Value>,
    settings: Value,
    secrets: Option<&str>,
) {
    client
        .execute(
            "insert into integrations (id, project_id, kind, name, enabled, environment, app_id, \
             event_types, settings, secrets, secret_hints, event_names, created_at) \
             values ($1, $2, $3, $3, $4, $5, $6, $7, $8, $9, '{}'::jsonb, '{}'::jsonb, $10)",
            &[
                &id,
                &project,
                &kind,
                &enabled,
                &environment,
                &app_id,
                &event_types,
                &settings,
                &secrets,
                &now(),
            ],
        )
        .await
        .expect("insert integration");
}

async fn add_event(client: &Client, project: &str, id: &str, at: DateTime<Utc>) {
    client
        .execute(
            "insert into events (id, project_id, customer_id, type, environment, app_id, payload, \
             event_timestamp_ms, created_at) \
             values ($1, $2, null, 'INITIAL_PURCHASE', 'production', 'app_ios', $3, $4, $5)",
            &[&id, &project, &event_json(id), &at.timestamp_millis(), &at],
        )
        .await
        .expect("insert event");
}

#[allow(clippy::too_many_arguments)]
async fn add_delivery(
    client: &Client,
    id: &str,
    integration: &str,
    event: &str,
    status: &str,
    attempts: i32,
    next_attempt_at: DateTime<Utc>,
    attempt_log: Value,
) {
    client
        .execute(
            "insert into integration_deliveries (id, integration_id, event_id, status, attempts, \
             next_attempt_at, attempt_log, created_at) values ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[
                &id,
                &integration,
                &event,
                &status,
                &attempts,
                &next_attempt_at,
                &attempt_log,
                &(now() - chrono::Duration::seconds(5)),
            ],
        )
        .await
        .expect("insert delivery");
}

async fn delivery_row(client: &Client, id: &str) -> Row {
    client
        .query_one(
            "select status, attempts, next_attempt_at, response_status, response_ms, last_error, \
             attempt_log, sent_as, request, request_body, response_body \
             from integration_deliveries where id = $1",
            &[&id],
        )
        .await
        .expect("read delivery")
}

async fn integration_row(client: &Client, id: &str) -> Row {
    client
        .query_one(
            "select consecutive_failures, failed_deliveries_in_row, last_error, last_delivered_at \
             from integrations where id = $1",
            &[&id],
        )
        .await
        .expect("read integration")
}

// ---- The fake transport ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    Status(u16, String),
    Failure(String),
}

struct FakeTransport {
    answers: Mutex<VecDeque<Answer>>,
    default: Answer,
    sent: Mutex<Vec<HttpRequest>>,
}

impl FakeTransport {
    fn new(answers: Vec<Answer>) -> Self {
        Self {
            answers: Mutex::new(answers.into()),
            default: Answer::Status(200, "ok".to_owned()),
            sent: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.sent.lock().expect("the sent lock").clone()
    }
}

impl HttpTransport for FakeTransport {
    fn send<'a>(&'a self, request: HttpRequest) -> HttpFuture<'a> {
        self.sent.lock().expect("the sent lock").push(request);
        let answer = self
            .answers
            .lock()
            .expect("the answers lock")
            .pop_front()
            .unwrap_or_else(|| self.default.clone());
        Box::pin(async move {
            match answer {
                Answer::Status(status, body) => Ok(HttpResponse {
                    status,
                    body,
                    ms: 5,
                }),
                Answer::Failure(message) => Err(HttpError { message, ms: 5 }),
            }
        })
    }
}

struct FakeBigQuery {
    token: Result<String, BigQueryAuthError>,
}

impl BigQueryToken for FakeBigQuery {
    fn access_token<'a>(
        &'a self,
        _service_account_json: &'a str,
        _now: DateTime<Utc>,
    ) -> BigQueryTokenFuture<'a> {
        let token = self.token.clone();
        Box::pin(async move { token })
    }
}

// ---- The base seed --------------------------------------------------------------------------

async fn seed(client: &Client) {
    client
        .batch_execute(
            "insert into projects (id, name) values ('proj_int', 'Integrations'), ('proj_moved', 'Moving');",
        )
        .await
        .expect("seed projects");
    let slack_secrets = seal(&[("webhook_url", "https://hooks.slack.test/services/T/B/X")]);
    let segment_secrets = seal(&[("write_key", "wk_live_123")]);
    add_integration(
        client,
        "intg_slack",
        "proj_int",
        "slack",
        true,
        "both",
        None,
        None,
        json!({}),
        Some(&slack_secrets),
    )
    .await;
    add_integration(
        client,
        "intg_segment",
        "proj_int",
        "segment",
        true,
        "both",
        None,
        None,
        json!({ "region": "us" }),
        Some(&segment_secrets),
    )
    .await;
    add_integration(
        client,
        "intg_retry",
        "proj_int",
        "segment",
        true,
        "both",
        None,
        None,
        json!({ "region": "us" }),
        Some(&segment_secrets),
    )
    .await;
    add_integration(
        client,
        "intg_4xx",
        "proj_int",
        "segment",
        true,
        "both",
        None,
        None,
        json!({ "region": "us" }),
        Some(&segment_secrets),
    )
    .await;
    add_integration(
        client,
        "intg_skip",
        "proj_int",
        "firebase",
        true,
        "both",
        None,
        None,
        json!({}),
        None,
    )
    .await;
    add_integration(
        client,
        "intg_paused",
        "proj_int",
        "segment",
        false,
        "both",
        None,
        None,
        json!({ "region": "us" }),
        Some(&segment_secrets),
    )
    .await;
    add_integration(
        client,
        "intg_broken_secret",
        "proj_int",
        "segment",
        true,
        "both",
        None,
        None,
        json!({ "region": "us" }),
        Some("v1:00000000:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
    )
    .await;
    add_integration(
        client,
        "intg_moved",
        "proj_moved",
        "segment",
        true,
        "both",
        None,
        None,
        json!({ "region": "us" }),
        Some(&segment_secrets),
    )
    .await;
    add_integration(
        client,
        "intg_private_url",
        "proj_int",
        "segment",
        true,
        "both",
        None,
        None,
        json!({ "region": "us" }),
        Some(&seal(&[("write_key", "wk_live_123")])),
    )
    .await;
    add_integration(
        client,
        "intg_bigquery",
        "proj_int",
        "bigquery",
        true,
        "both",
        None,
        None,
        json!({ "project_id": "acme-data", "dataset_id": "revenue" }),
        Some(&seal(&[(
            "service_account_json",
            r#"{"project_id":"acme-data"}"#,
        )])),
    )
    .await;
}

fn test_runtime<'a>(
    key: &'a SecretKey,
    bigquery: Option<&'a dyn BigQueryToken>,
) -> IntegrationRuntime<'a> {
    IntegrationRuntime {
        secret_key: Some(key),
        dashboard_url: Some("https://up.vocostar.com".to_owned()),
        strict_urls: false,
        bigquery,
    }
}

// ---- The tests ------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn integration_deliveries_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    seed(&client).await;
    let key = test_key();
    let now = now();
    let at = now - chrono::Duration::seconds(3);

    // 1. Slack: the exact request, the delivered row and the integration's counters.
    {
        add_event(&client, "proj_int", "evt_slack", at).await;
        add_delivery(
            &client,
            "dlv_slack",
            "intg_slack",
            "evt_slack",
            "pending",
            0,
            now,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![Answer::Status(200, "ok".to_owned())]);
        let runtime = test_runtime(&key, None);
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("tick"),
            1
        );
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.method, "POST");
        assert_eq!(request.url, "https://hooks.slack.test/services/T/B/X");
        assert_eq!(
            request.headers,
            vec![("content-type".to_owned(), "application/json".to_owned())]
        );
        let body: Value = serde_json::from_str(&request.body).expect("body JSON");
        assert_eq!(
            body["text"],
            json!("Customer user_42 started a subscription: pro_monthly ($10.79).")
        );
        assert_eq!(
            body["attachments"][0]["fields"][0]["value"],
            json!(
                "Customer <https://up.vocostar.com/projects/proj_int/customers/user_42|user_42> started a subscription."
            )
        );

        let row = delivery_row(&client, "dlv_slack").await;
        assert_eq!(row.get::<_, String>("status"), "delivered");
        assert_eq!(row.get::<_, i32>("attempts"), 1);
        assert_eq!(row.get::<_, Option<i32>>("response_status"), Some(200));
        assert_eq!(row.get::<_, Option<String>>("last_error"), None);
        assert_eq!(
            row.get::<_, Option<String>>("sent_as").as_deref(),
            Some("initial_purchase")
        );
        // The URL is the delivery's secret: the log keeps `[redacted]` in its place.
        let request_line = row
            .get::<_, Option<String>>("request")
            .expect("the request");
        assert!(request_line.starts_with("POST "), "{request_line}");
        assert!(!request_line.contains("hooks.slack.test"), "{request_line}");
        let request_body = row
            .get::<_, Option<String>>("request_body")
            .expect("the body");
        assert!(!request_body.contains("hooks.slack.test"), "{request_body}");
        let log: Value = row.get("attempt_log");
        assert_eq!(log.as_array().expect("log").len(), 1);
        assert_eq!(log[0]["status"], json!(200));
        assert_eq!(log[0]["error"], json!(null));
        let integration = integration_row(&client, "intg_slack").await;
        assert_eq!(integration.get::<_, i32>("consecutive_failures"), 0);
        assert_eq!(integration.get::<_, Option<String>>("last_error"), None);
        assert!(
            integration
                .get::<_, Option<DateTime<Utc>>>("last_delivered_at")
                .is_some()
        );
    }

    // 2. A 500 retries after 5 minutes, then the success delivers.
    {
        add_event(&client, "proj_int", "evt_retry", at).await;
        add_delivery(
            &client,
            "dlv_retry",
            "intg_retry",
            "evt_retry",
            "pending",
            0,
            now,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![
            Answer::Status(500, "boom".to_owned()),
            Answer::Status(200, "ok".to_owned()),
        ]);
        let runtime = test_runtime(&key, None);
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("first"),
            1
        );
        let row = delivery_row(&client, "dlv_retry").await;
        assert_eq!(row.get::<_, String>("status"), "pending");
        assert_eq!(row.get::<_, i32>("attempts"), 1);
        assert_eq!(
            row.get::<_, DateTime<Utc>>("next_attempt_at"),
            now + minutes(5)
        );
        assert_eq!(
            row.get::<_, Option<String>>("last_error").as_deref(),
            Some("HTTP 500: boom")
        );
        let integration = integration_row(&client, "intg_retry").await;
        assert_eq!(integration.get::<_, i32>("consecutive_failures"), 1);
        assert_eq!(integration.get::<_, i32>("failed_deliveries_in_row"), 0);

        // Not due yet: nothing is sent.
        assert_eq!(
            deliver_due(&client, &fake, now + minutes(4), &runtime)
                .await
                .expect("early"),
            0
        );
        assert_eq!(
            deliver_due(&client, &fake, now + minutes(5), &runtime)
                .await
                .expect("second"),
            1
        );
        let row = delivery_row(&client, "dlv_retry").await;
        assert_eq!(row.get::<_, String>("status"), "delivered");
        assert_eq!(row.get::<_, i32>("attempts"), 2);
        let log: Value = row.get("attempt_log");
        assert_eq!(log.as_array().expect("log").len(), 2);
        assert_eq!(log[0]["status"], json!(500));
        assert_eq!(log[1]["status"], json!(200));
        let integration = integration_row(&client, "intg_retry").await;
        assert_eq!(integration.get::<_, i32>("consecutive_failures"), 0);
    }

    // 3. A 400 ends `failed` at once and counts one failed delivery.
    {
        add_event(&client, "proj_int", "evt_4xx", at).await;
        add_delivery(
            &client,
            "dlv_4xx",
            "intg_4xx",
            "evt_4xx",
            "pending",
            0,
            now,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![Answer::Status(400, "bad key".to_owned())]);
        let runtime = test_runtime(&key, None);
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("first"),
            1
        );
        let row = delivery_row(&client, "dlv_4xx").await;
        assert_eq!(row.get::<_, String>("status"), "failed");
        assert_eq!(row.get::<_, DateTime<Utc>>("next_attempt_at"), now);
        assert_eq!(
            row.get::<_, Option<String>>("last_error").as_deref(),
            Some("HTTP 400: bad key")
        );
        let integration = integration_row(&client, "intg_4xx").await;
        assert_eq!(integration.get::<_, i32>("consecutive_failures"), 1);
        assert_eq!(integration.get::<_, i32>("failed_deliveries_in_row"), 1);
        // A failed delivery is never selected again.
        assert_eq!(
            deliver_due(&client, &fake, now + minutes(1), &runtime)
                .await
                .expect("again"),
            0
        );
    }

    // 4. A timeout is an attempt with no status, retried on the schedule.
    {
        add_event(&client, "proj_int", "evt_timeout", at).await;
        add_delivery(
            &client,
            "dlv_timeout",
            "intg_retry",
            "evt_timeout",
            "pending",
            0,
            now,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![Answer::Failure("The request timed out.".to_owned())]);
        let runtime = test_runtime(&key, None);
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("first"),
            1
        );
        let row = delivery_row(&client, "dlv_timeout").await;
        assert_eq!(row.get::<_, String>("status"), "pending");
        assert_eq!(row.get::<_, Option<i32>>("response_status"), None);
        assert_eq!(
            row.get::<_, Option<String>>("last_error").as_deref(),
            Some("The request timed out.")
        );
        assert_eq!(
            row.get::<_, DateTime<Utc>>("next_attempt_at"),
            now + minutes(5)
        );
    }

    // 5. A builder with nothing to send skips, and the claim does not count as an attempt.
    {
        add_event(&client, "proj_int", "evt_skip", at).await;
        add_delivery(
            &client,
            "dlv_skip",
            "intg_skip",
            "evt_skip",
            "pending",
            0,
            now,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![]);
        let runtime = test_runtime(&key, None);
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("tick"),
            1
        );
        assert!(fake.requests().is_empty());
        let row = delivery_row(&client, "dlv_skip").await;
        assert_eq!(row.get::<_, String>("status"), "skipped");
        assert_eq!(row.get::<_, i32>("attempts"), 0);
        let reason = row
            .get::<_, Option<String>>("last_error")
            .expect("a reason");
        assert_eq!(
            reason,
            "No Firebase app ID and API secret are saved for iOS."
        );
    }

    // 6. A sealed map the key cannot open retries instead of failing at once.
    {
        add_event(&client, "proj_int", "evt_broken", at).await;
        add_delivery(
            &client,
            "dlv_broken",
            "intg_broken_secret",
            "evt_broken",
            "pending",
            0,
            now,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![]);
        let runtime = test_runtime(&key, None);
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("tick"),
            1
        );
        assert!(fake.requests().is_empty());
        let row = delivery_row(&client, "dlv_broken").await;
        assert_eq!(row.get::<_, String>("status"), "pending");
        assert_eq!(
            row.get::<_, DateTime<Utc>>("next_attempt_at"),
            now + minutes(5)
        );
        let error = row
            .get::<_, Option<String>>("last_error")
            .expect("an error");
        assert!(error.contains("credentials could not be read"), "{error}");
    }

    // 7. A live lease is not selected; a lapsed one is due again.
    {
        add_event(&client, "proj_int", "evt_lease", at).await;
        add_delivery(
            &client,
            "dlv_lease",
            "intg_segment",
            "evt_lease",
            "sending",
            1,
            now + minutes(10),
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![Answer::Status(200, "ok".to_owned())]);
        let runtime = test_runtime(&key, None);
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("leased"),
            0
        );
        // The lapsed lease is due again; the two retries scheduled for +5 minutes are due too.
        assert_eq!(
            deliver_due(&client, &fake, now + minutes(10), &runtime)
                .await
                .expect("lapsed"),
            3
        );
        let row = delivery_row(&client, "dlv_lease").await;
        assert_eq!(row.get::<_, String>("status"), "delivered");
    }

    // 8. A paused integration and a project being moved get nothing.
    {
        add_event(&client, "proj_int", "evt_paused", at).await;
        add_delivery(
            &client,
            "dlv_paused",
            "intg_paused",
            "evt_paused",
            "pending",
            0,
            now,
            json!([]),
        )
        .await;
        add_event(&client, "proj_moved", "evt_moved", at).await;
        add_delivery(
            &client,
            "dlv_moved",
            "intg_moved",
            "evt_moved",
            "pending",
            0,
            now,
            json!([]),
        )
        .await;
        client
            .execute(
                "update projects set move_state = 'paused' where id = 'proj_moved'",
                &[],
            )
            .await
            .expect("mark the project moving");
        let fake = FakeTransport::new(vec![]);
        let runtime = test_runtime(&key, None);
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("nothing"),
            0
        );
        // Enabling the paused integration and finishing the move make both deliveries due.
        client
            .execute(
                "update integrations set enabled = true where id = 'intg_paused'",
                &[],
            )
            .await
            .expect("enable");
        client
            .execute(
                "update projects set move_state = null where id = 'proj_moved'",
                &[],
            )
            .await
            .expect("finish the move");
        assert_eq!(
            deliver_due_with(&client, &fake, now, &runtime, 50)
                .await
                .expect("resumed"),
            2
        );
    }

    // 9. BigQuery creates its table on the first 404 `not found: table`, then inserts.
    {
        add_event(&client, "proj_int", "evt_bq", at).await;
        add_delivery(
            &client,
            "dlv_bq",
            "intg_bigquery",
            "evt_bq",
            "pending",
            0,
            now,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![
            Answer::Status(
                404,
                "Not found: Table acme-data:revenue.fullrevenue_events".to_owned(),
            ),
            Answer::Status(200, "{}".to_owned()),
            Answer::Status(200, "{}".to_owned()),
        ]);
        let bigquery = FakeBigQuery {
            token: Ok("ya29.token".to_owned()),
        };
        let runtime = test_runtime(&key, Some(&bigquery));
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("tick"),
            1
        );
        let requests = fake.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(
            requests[0].url,
            "https://bigquery.googleapis.com/bigquery/v2/projects/acme-data/datasets/revenue/tables/fullrevenue_events/insertAll"
        );
        assert_eq!(
            requests[0].headers[1],
            ("authorization".to_owned(), "Bearer ya29.token".to_owned())
        );
        assert_eq!(
            requests[1].url,
            "https://bigquery.googleapis.com/bigquery/v2/projects/acme-data/datasets/revenue/tables"
        );
        assert!(requests[1].body.contains("timePartitioning"));
        assert_eq!(requests[2].url, requests[0].url);
        let row = delivery_row(&client, "dlv_bq").await;
        assert_eq!(row.get::<_, String>("status"), "delivered");
        assert_eq!(
            row.get::<_, Option<String>>("sent_as").as_deref(),
            Some("INITIAL_PURCHASE")
        );
        // The request line is method and URL; the bearer token never reaches the log.
        let request_line = row
            .get::<_, Option<String>>("request")
            .expect("the request");
        assert!(!request_line.contains("ya29.token"), "{request_line}");
        assert_eq!(
            request_line,
            "POST https://bigquery.googleapis.com/bigquery/v2/projects/acme-data/datasets/revenue/tables/fullrevenue_events/insertAll"
        );
    }

    // 10. BigQuery without a token provider fails without a retry.
    {
        add_event(&client, "proj_int", "evt_bq_none", at).await;
        add_delivery(
            &client,
            "dlv_bq_none",
            "intg_bigquery",
            "evt_bq_none",
            "pending",
            0,
            now,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![]);
        let runtime = test_runtime(&key, None);
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("tick"),
            1
        );
        let row = delivery_row(&client, "dlv_bq_none").await;
        assert_eq!(row.get::<_, String>("status"), "failed");
        let error = row
            .get::<_, Option<String>>("last_error")
            .expect("an error");
        assert!(error.contains("no Google OAuth adapter"), "{error}");
    }

    // 11. The outbound URL guard refuses a private address when the deployment is strict.
    {
        add_event(&client, "proj_int", "evt_private", at).await;
        // The integration's settings point at a private address through a second integration row;
        // the worker builds a Segment request to the public API, so the guard is proved with a
        // webhook URL instead: reuse the webhook adapter and a localhost URL.
        client
            .execute(
                "update integrations set kind = 'appstack', settings = \
                 '{\"webhook_url\":\"http://127.0.0.1/hook\"}'::jsonb, \
                 secrets = $1 where id = 'intg_private_url'",
                &[&seal(&[("authorization", "Bearer token-123")])],
            )
            .await
            .expect("point the integration at a private address");
        add_delivery(
            &client,
            "dlv_private",
            "intg_private_url",
            "evt_private",
            "pending",
            0,
            now,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![]);
        let mut runtime = test_runtime(&key, None);
        runtime.strict_urls = true;
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("tick"),
            1
        );
        assert!(fake.requests().is_empty());
        let row = delivery_row(&client, "dlv_private").await;
        assert_eq!(row.get::<_, String>("status"), "failed");
        let error = row
            .get::<_, Option<String>>("last_error")
            .expect("an error");
        assert!(
            error.contains("Fix the integration's settings, then replay."),
            "{error}"
        );
        // Without the Cloud guard the same private URL is sent (self-hosted).
        client
            .execute(
                "update integration_deliveries set status = 'pending', attempts = 0, \
                 next_attempt_at = $1, last_error = null where id = 'dlv_private'",
                &[&now],
            )
            .await
            .expect("requeue");
        let runtime = test_runtime(&key, None);
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("tick"),
            1
        );
        assert_eq!(fake.requests().len(), 1);
        assert_eq!(fake.requests()[0].url, "http://127.0.0.1/hook");
    }

    // 12. A delivery that keeps killing the sender is given up after the normal attempts.
    {
        add_event(&client, "proj_int", "evt_give_up", at).await;
        add_delivery(
            &client,
            "dlv_give_up",
            "intg_segment",
            "evt_give_up",
            "pending",
            6,
            now,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![]);
        let runtime = test_runtime(&key, None);
        assert_eq!(
            deliver_due(&client, &fake, now, &runtime)
                .await
                .expect("tick"),
            1
        );
        assert!(fake.requests().is_empty());
        let row = delivery_row(&client, "dlv_give_up").await;
        assert_eq!(row.get::<_, String>("status"), "failed");
        assert_eq!(row.get::<_, i32>("attempts"), 7);
        assert_eq!(
            row.get::<_, Option<String>>("last_error").as_deref(),
            Some("Gave up: the delivery stopped the sender on every attempt.")
        );
    }

    // 13. `run_delivery_tick` opens its own connection.
    {
        add_event(&client, "proj_int", "evt_tick", at).await;
        add_delivery(
            &client,
            "dlv_tick",
            "intg_segment",
            "evt_tick",
            "pending",
            0,
            now,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![Answer::Status(200, "ok".to_owned())]);
        let runtime = test_runtime(&key, None);
        assert_eq!(
            run_delivery_tick(Some(&url), &fake, now, &runtime)
                .await
                .expect("tick"),
            1
        );
        let row = delivery_row(&client, "dlv_tick").await;
        assert_eq!(row.get::<_, String>("status"), "delivered");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_fan_out_queues_each_event_once_per_matching_integration() {
    let database = TestDatabase::start("").await;
    let client = connect_ready(&database.url()).await;
    client
        .batch_execute("insert into projects (id, name) values ('proj_q', 'Queued');")
        .await
        .expect("seed project");
    let now = now();
    add_integration(
        &client,
        "intg_q_both",
        "proj_q",
        "segment",
        true,
        "both",
        None,
        None,
        json!({}),
        None,
    )
    .await;
    add_integration(
        &client,
        "intg_q_prod",
        "proj_q",
        "segment",
        true,
        "production",
        None,
        None,
        json!({}),
        None,
    )
    .await;
    add_integration(
        &client,
        "intg_q_sandbox",
        "proj_q",
        "segment",
        true,
        "sandbox",
        None,
        None,
        json!({}),
        None,
    )
    .await;
    add_integration(
        &client,
        "intg_q_app",
        "proj_q",
        "segment",
        true,
        "both",
        Some("app_other"),
        None,
        json!({}),
        None,
    )
    .await;
    add_integration(
        &client,
        "intg_q_purchases",
        "proj_q",
        "segment",
        true,
        "both",
        None,
        Some(json!(["INITIAL_PURCHASE"])),
        json!({}),
        None,
    )
    .await;
    add_integration(
        &client,
        "intg_q_paywall_filter",
        "proj_q",
        "segment",
        true,
        "both",
        None,
        Some(json!(["INITIAL_PURCHASE", "PAYWALL_IMPRESSION"])),
        json!({}),
        None,
    )
    .await;
    add_integration(
        &client,
        "intg_q_meta",
        "proj_q",
        "meta",
        true,
        "both",
        None,
        Some(json!(["EXPIRATION"])),
        json!({}),
        None,
    )
    .await;
    add_integration(
        &client,
        "intg_q_off",
        "proj_q",
        "segment",
        false,
        "both",
        None,
        None,
        json!({}),
        None,
    )
    .await;

    add_event(&client, "proj_q", "evt_q_purchase", now).await;
    add_event(&client, "proj_q", "evt_q_impression", now).await;
    add_event(&client, "proj_q", "evt_q_sandbox", now).await;
    let purchase = event_json("evt_q_purchase");
    let event = purchase["event"].as_object().expect("the event").clone();
    let queued = queue_deliveries(
        &client,
        &QueueInput {
            project_id: "proj_q",
            event_id: "evt_q_purchase",
            event_type: "INITIAL_PURCHASE",
            environment: "production",
            app_id: Some("app_ios"),
            event: &event,
            now,
        },
    )
    .await
    .expect("queue");
    // `both`, `production` and the two integrations whose filter names the purchase: the
    // sandbox-only one, the other app's, the disabled one and Meta (which does not take a
    // purchase) get nothing.
    assert_eq!(queued, 4);
    let rows = client
        .query(
            "select integration_id from integration_deliveries where event_id = 'evt_q_purchase' \
             order by integration_id",
            &[],
        )
        .await
        .expect("read queued");
    let integrations: Vec<String> = rows
        .iter()
        .map(|row| row.get::<_, String>("integration_id"))
        .collect();
    assert_eq!(
        integrations,
        vec![
            "intg_q_both",
            "intg_q_paywall_filter",
            "intg_q_prod",
            "intg_q_purchases",
        ]
    );
    // Queueing the same event again inserts nothing (the unique index on integration and event).
    let again = queue_deliveries(
        &client,
        &QueueInput {
            project_id: "proj_q",
            event_id: "evt_q_purchase",
            event_type: "INITIAL_PURCHASE",
            environment: "production",
            app_id: Some("app_ios"),
            event: &event,
            now,
        },
    )
    .await
    .expect("queue again");
    assert_eq!(again, 4);
    let count: i64 = client
        .query_one(
            "select count(*) from integration_deliveries where event_id = 'evt_q_purchase'",
            &[],
        )
        .await
        .expect("count")
        .get(0);
    assert_eq!(count, 4);

    // A paywall event is opt-in: only the integration that names it.
    let mut impression = event.clone();
    impression.insert("type".to_owned(), json!("PAYWALL_IMPRESSION"));
    let queued = queue_deliveries(
        &client,
        &QueueInput {
            project_id: "proj_q",
            event_id: "evt_q_impression",
            event_type: "PAYWALL_IMPRESSION",
            environment: "production",
            app_id: Some("app_ios"),
            event: &impression,
            now,
        },
    )
    .await
    .expect("queue");
    assert_eq!(queued, 1);
    let row = client
        .query_one(
            "select integration_id from integration_deliveries where event_id = 'evt_q_impression'",
            &[],
        )
        .await
        .expect("the paywall delivery");
    assert_eq!(
        row.get::<_, String>("integration_id"),
        "intg_q_paywall_filter"
    );

    // A sandbox event reaches the `both` and `sandbox` integrations only.
    let mut sandbox = event.clone();
    sandbox.insert("environment".to_owned(), json!("SANDBOX"));
    let queued = queue_deliveries(
        &client,
        &QueueInput {
            project_id: "proj_q",
            event_id: "evt_q_sandbox",
            event_type: "INITIAL_PURCHASE",
            environment: "sandbox",
            app_id: Some("app_ios"),
            event: &sandbox,
            now,
        },
    )
    .await
    .expect("queue");
    assert_eq!(queued, 4);
    let rows = client
        .query(
            "select integration_id from integration_deliveries where event_id = 'evt_q_sandbox' \
             order by integration_id",
            &[],
        )
        .await
        .expect("sandbox rows");
    let integrations: Vec<String> = rows
        .iter()
        .map(|row| row.get::<_, String>("integration_id"))
        .collect();
    assert_eq!(
        integrations,
        vec![
            "intg_q_both",
            "intg_q_paywall_filter",
            "intg_q_purchases",
            "intg_q_sandbox",
        ]
    );
}
