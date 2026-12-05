#![recursion_limit = "512"]

//! The outbound webhook delivery worker against a real database:
//! `deliver_due` / `deliver_due_with` (`apps/server/src/services/webhooks.ts`), the claim lease, the
//! retry schedule, the attempt log, scrubbing and the 30-day retention.
//!
//! It opens a temp SQLite file with the generated schema, seeds one project and the webhooks each
//! section uses, and drives the worker with a fake [`HttpTransport`] that records every request,
//! tracks in-flight requests per webhook and answers from a script.
//!
//! What it proves:
//! - HTTP 200 is delivered: the exact request (method, URL, headers, the compact jsonb body), the
//!   re-signed `X-RevenueCat-Webhook-Signature`, status/response/attempt log/signature, and the
//!   webhook's failure counter reset;
//! - a 500 retries after 5 minutes, then 10, then the success delivers: the schedule, `last_error`,
//!   `response_status`, every attempt's signature and the failure counter;
//! - a sixth attempt (`attempts` already 5) ends `failed` and is never selected again;
//! - a transport error (timeout) is an attempt with no status, scrubbed, retried on the same schedule;
//! - an answer is capped at 4,096 UTF-16 units and scrubbed of the webhook's secrets;
//! - a paused webhook and a project being moved get nothing; enabling or finishing the move resumes;
//! - deliveries of one webhook go out one at a time, oldest event first, and a lapsed claim whose run
//!   died goes first; a live lease blocks every other delivery to the same webhook;
//! - two runs racing for the same delivery send it once (the row lease), and runs split different
//!   deliveries without a duplicate;
//! - the parallel limit is respected and different webhooks are sent concurrently;
//! - attempt details older than 30 days are pruned, the delivery row stays;
//! - `run_delivery_tick` is the scheduler entry (opens its own connection).

use std::collections::{HashMap, VecDeque};

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use fr_api::webhook_delivery::{
    DeliveryOptions, HttpError, HttpFuture, HttpRequest, HttpResponse, HttpTransport, deliver_due,
    deliver_due_with, run_delivery_tick, signature_header, verify_signature,
};
use fr_db::Client;

use fr_db::Executor;
use fr_db::Row;
use fr_test_support::{TestDb as TestDatabase, connect_ready};
/// The request time of every section: `2026-09-01T12:00:00.000Z`.
fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-09-01T12:00:00Z")
        .expect("fixed time")
        .with_timezone(&Utc)
}

fn minutes(count: i64) -> chrono::Duration {
    chrono::Duration::minutes(count)
}

// ---- Fixtures -------------------------------------------------------------------------------

const BASE_SEED: &str = r#"
insert into projects (id, name) values
  ('proj_deliver', 'Deliveries'),
  ('proj_moved', 'Moving');

insert into webhooks (id, project_id, name, url, authorization_header, signing_secret, environment, app_id, event_types, enabled, created_at) values
  ('wh_ok', 'proj_deliver', 'OK', 'https://hooks.test/ok', 'Bearer supersecret-token-123', 'whsec_ok_secret', 'both', null, null, true, '2026-01-01T00:00:00Z'),
  ('wh_retry', 'proj_deliver', 'Retry', 'https://hooks.test/retry', null, 'whsec_retry_secret', 'both', null, null, true, '2026-01-01T00:00:01Z'),
  ('wh_max', 'proj_deliver', 'Max', 'https://hooks.test/max', null, 'whsec_max_secret', 'both', null, null, true, '2026-01-01T00:00:02Z'),
  ('wh_timeout', 'proj_deliver', 'Timeout', 'https://hooks.test/timeout', 'Bearer supersecret-token-123', 'whsec_timeout_secret', 'both', null, null, true, '2026-01-01T00:00:03Z'),
  ('wh_cap', 'proj_deliver', 'Cap', 'https://hooks.test/cap', 'Bearer supersecret-token-123', 'whsec_cap_secret', 'both', null, null, true, '2026-01-01T00:00:04Z'),
  ('wh_paused', 'proj_deliver', 'Paused', 'https://hooks.test/paused', null, 'whsec_paused_secret', 'both', null, null, false, '2026-01-01T00:00:05Z'),
  ('wh_moved', 'proj_moved', 'Moved', 'https://hooks.test/moved', null, 'whsec_moved_secret', 'both', null, null, true, '2026-01-01T00:00:06Z'),
  ('wh_order', 'proj_deliver', 'Order', 'https://hooks.test/order', null, 'whsec_order_secret', 'both', null, null, true, '2026-01-01T00:00:07Z'),
  ('wh_sending', 'proj_deliver', 'Sending', 'https://hooks.test/sending', null, 'whsec_sending_secret', 'both', null, null, true, '2026-01-01T00:00:08Z'),
  ('wh_lease', 'proj_deliver', 'Lease', 'https://hooks.test/lease', null, 'whsec_lease_secret', 'both', null, null, true, '2026-01-01T00:00:09Z'),
  ('wh_race', 'proj_deliver', 'Race', 'https://hooks.test/race', null, 'whsec_race_secret', 'both', null, null, true, '2026-01-01T00:00:10Z'),
  ('wh_prune', 'proj_deliver', 'Prune', 'https://hooks.test/prune', null, 'whsec_prune_secret', 'both', null, null, true, '2026-01-01T00:00:11Z');
"#;

async fn add_event(client: &Client, project: &str, id: &str, at: DateTime<Utc>) -> Value {
    let payload = json!({
        "api_version": "1.0",
        "event": {
            "id": id,
            "type": "INITIAL_PURCHASE",
            "event_timestamp_ms": at.timestamp_millis(),
            "app_user_id": "user_1",
            "product_id": "pro_monthly",
            "store": "APP_STORE",
            "price": 9.99,
            "currency": "USD",
            "environment": "PRODUCTION",
        }
    });
    client
        .execute(
            "insert into events (id, project_id, customer_id, type, environment, payload, event_timestamp_ms, created_at) \
             values ($1, $2, null, 'INITIAL_PURCHASE', 'production', $3, $4, $5)",
            &[&id, &project, &payload, &at.timestamp_millis(), &at],
        )
        .await
        .expect("insert event");
    payload
}

#[allow(clippy::too_many_arguments)]
async fn add_delivery(
    client: &Client,
    id: &str,
    webhook: &str,
    event: &str,
    status: &str,
    attempts: i32,
    next_attempt_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
    attempt_log: Value,
) {
    client
        .execute(
            "insert into webhook_deliveries (id, webhook_id, event_id, status, attempts, next_attempt_at, attempt_log, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[&id, &webhook, &event, &status, &attempts, &next_attempt_at, &attempt_log, &created_at],
        )
        .await
        .expect("insert delivery");
}

async fn delivery_row(client: &Client, id: &str) -> Row {
    client
        .query_one(
            "select status, attempts, next_attempt_at, response_status, response_ms, last_error, attempt_log \
             from webhook_deliveries where id = $1",
            &[&id],
        )
        .await
        .expect("read delivery")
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
    delay_ms: u64,
    ms: i64,
    active: AtomicUsize,
    max_active: AtomicUsize,
    by_webhook_active: Mutex<HashMap<String, usize>>,
    by_webhook_max: Mutex<HashMap<String, usize>>,
}

impl FakeTransport {
    fn new(answers: Vec<Answer>) -> Self {
        Self {
            answers: Mutex::new(answers.into()),
            default: Answer::Status(200, "ok".to_owned()),
            sent: Mutex::new(Vec::new()),
            delay_ms: 0,
            ms: 5,
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
            by_webhook_active: Mutex::new(HashMap::new()),
            by_webhook_max: Mutex::new(HashMap::new()),
        }
    }

    fn slow(mut self, delay_ms: u64, ms: i64) -> Self {
        self.delay_ms = delay_ms;
        self.ms = ms;
        self
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.sent.lock().expect("sent lock").clone()
    }

    fn event_ids(&self) -> Vec<String> {
        self.requests().iter().map(event_of).collect()
    }
}

impl HttpTransport for FakeTransport {
    fn send<'a>(&'a self, request: HttpRequest) -> HttpFuture<'a> {
        Box::pin(async move {
            self.sent.lock().expect("sent lock").push(request.clone());
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            {
                let mut by_webhook = self.by_webhook_active.lock().expect("webhook lock");
                let count = by_webhook.entry(request.url.clone()).or_insert(0);
                *count += 1;
                let mut maxima = self.by_webhook_max.lock().expect("webhook max lock");
                let max = maxima.entry(request.url.clone()).or_insert(0);
                *max = (*max).max(*count);
            }
            if self.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            }
            self.active.fetch_sub(1, Ordering::SeqCst);
            {
                let mut by_webhook = self.by_webhook_active.lock().expect("webhook lock");
                if let Some(count) = by_webhook.get_mut(&request.url) {
                    *count -= 1;
                }
            }
            let answer = self
                .answers
                .lock()
                .expect("answers lock")
                .pop_front()
                .unwrap_or_else(|| self.default.clone());
            match answer {
                Answer::Status(status, body) => Ok(HttpResponse {
                    status,
                    body,
                    ms: self.ms,
                }),
                Answer::Failure(message) => Err(HttpError {
                    message,
                    ms: self.ms,
                }),
            }
        })
    }
}

fn event_of(request: &HttpRequest) -> String {
    let body: Value = serde_json::from_str(&request.body).expect("JSON body");
    body["event"]["id"]
        .as_str()
        .expect("event id in the body")
        .to_owned()
}

fn signature_of(request: &HttpRequest) -> &str {
    request
        .headers
        .iter()
        .find(|(name, _)| name == "X-RevenueCat-Webhook-Signature")
        .map(|(_, value)| value.as_str())
        .expect("signature header")
}

// ---- The tests ------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn webhook_deliveries_match_the_typescript() {
    let database = TestDatabase::start("").await;
    let url = database.url();
    let client = connect_ready(&url).await;
    client
        .batch_execute(BASE_SEED)
        .await
        .expect("seed the delivery fixtures");
    let now = now();

    // 1. HTTP 200: the exact request, the signature, and the delivered row.
    {
        let at = now - chrono::Duration::seconds(3);
        let payload = add_event(&client, "proj_deliver", "evt_ok", at).await;
        add_delivery(
            &client,
            "dlv_ok",
            "wh_ok",
            "evt_ok",
            "pending",
            0,
            now,
            at,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![Answer::Status(200, "ok".to_owned())]);
        assert_eq!(
            run_delivery_tick(Some(&url), &fake, now)
                .await
                .expect("tick"),
            1
        );
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.method, "POST");
        assert_eq!(request.url, "https://hooks.test/ok");
        assert_eq!(
            request
                .headers
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            vec![
                "content-type",
                "user-agent",
                "authorization",
                "X-RevenueCat-Webhook-Signature"
            ]
        );
        assert_eq!(request.headers[0].1, "application/json");
        assert_eq!(request.headers[1].1, "FullRevenue-Webhooks/1.0");
        assert_eq!(request.headers[2].1, "Bearer supersecret-token-123");
        // The body is `JSON.stringify(payload)`: compact and the event is the stored one.
        assert!(!request.body.contains(": "), "{}", request.body);
        let body: Value = serde_json::from_str(&request.body).expect("body JSON");
        assert_eq!(body, payload);
        let expected = signature_header("whsec_ok_secret", &request.body, now);
        assert_eq!(signature_of(request), expected);
        assert!(verify_signature(
            "whsec_ok_secret",
            &request.body,
            signature_of(request),
            300,
            now
        ));

        let row = delivery_row(&client, "dlv_ok").await;
        assert_eq!(row.get::<_, String>("status"), "delivered");
        assert_eq!(row.get::<_, i32>("attempts"), 1);
        assert_eq!(row.get::<_, Option<i32>>("response_status"), Some(200));
        assert_eq!(row.get::<_, Option<i32>>("response_ms"), Some(5));
        assert_eq!(row.get::<_, Option<String>>("last_error"), None);
        assert_eq!(row.get::<_, DateTime<Utc>>("next_attempt_at"), now);
        let log: Value = row.get("attempt_log");
        let entries = log.as_array().expect("attempt log array");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["at"], json!(now.timestamp_millis()));
        assert_eq!(entries[0]["status"], json!(200));
        assert_eq!(entries[0]["ms"], json!(5));
        assert_eq!(entries[0]["error"], json!(null));
        assert_eq!(entries[0]["response_body"], json!("ok"));
        assert_eq!(entries[0]["signature"], json!(expected));

        let hook = client
            .query_one(
                "select consecutive_failures, last_error from webhooks where id = 'wh_ok'",
                &[],
            )
            .await
            .expect("webhook row");
        assert_eq!(hook.get::<_, i32>("consecutive_failures"), 0);
        assert_eq!(hook.get::<_, Option<String>>("last_error"), None);
    }

    // 2. A 500 retries after 5 then 10 minutes; the success resets the webhook and keeps every
    //    attempt with the signature that attempt sent.
    {
        let at = now - chrono::Duration::seconds(3);
        add_event(&client, "proj_deliver", "evt_retry", at).await;
        add_delivery(
            &client,
            "dlv_retry",
            "wh_retry",
            "evt_retry",
            "pending",
            0,
            now,
            at,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![
            Answer::Status(500, "boom".to_owned()),
            Answer::Status(502, "upstream".to_owned()),
            Answer::Status(200, "ok".to_owned()),
        ]);
        assert_eq!(deliver_due(&client, &fake, now).await.expect("first"), 1);
        let row = delivery_row(&client, "dlv_retry").await;
        assert_eq!(row.get::<_, String>("status"), "pending");
        assert_eq!(row.get::<_, i32>("attempts"), 1);
        assert_eq!(row.get::<_, Option<i32>>("response_status"), Some(500));
        assert_eq!(
            row.get::<_, Option<String>>("last_error").as_deref(),
            Some("HTTP 500")
        );
        assert_eq!(
            row.get::<_, DateTime<Utc>>("next_attempt_at"),
            now + minutes(5)
        );
        let log: Value = row.get("attempt_log");
        assert_eq!(log[0]["response_body"], json!("boom"));
        assert_eq!(log[0]["error"], json!("HTTP 500"));
        let hook = client
            .query_one(
                "select consecutive_failures, last_error from webhooks where id = 'wh_retry'",
                &[],
            )
            .await
            .expect("webhook row");
        assert_eq!(hook.get::<_, i32>("consecutive_failures"), 1);
        assert_eq!(
            hook.get::<_, Option<String>>("last_error").as_deref(),
            Some("HTTP 500")
        );

        // Not due yet: nothing is sent, and the answer stays queued.
        assert_eq!(deliver_due(&client, &fake, now).await.expect("early"), 0);
        assert_eq!(fake.requests().len(), 1);

        let second_now = now + minutes(5);
        assert_eq!(
            deliver_due(&client, &fake, second_now)
                .await
                .expect("second"),
            1
        );
        let row = delivery_row(&client, "dlv_retry").await;
        assert_eq!(row.get::<_, String>("status"), "pending");
        assert_eq!(row.get::<_, i32>("attempts"), 2);
        assert_eq!(row.get::<_, Option<i32>>("response_status"), Some(502));
        assert_eq!(
            row.get::<_, DateTime<Utc>>("next_attempt_at"),
            second_now + minutes(10)
        );

        let third_now = now + minutes(15);
        assert_eq!(
            deliver_due(&client, &fake, third_now).await.expect("third"),
            1
        );
        let row = delivery_row(&client, "dlv_retry").await;
        assert_eq!(row.get::<_, String>("status"), "delivered");
        assert_eq!(row.get::<_, i32>("attempts"), 3);
        assert_eq!(row.get::<_, Option<i32>>("response_status"), Some(200));
        assert_eq!(row.get::<_, Option<String>>("last_error"), None);
        assert_eq!(row.get::<_, DateTime<Utc>>("next_attempt_at"), third_now);
        let log: Value = row.get("attempt_log");
        let entries = log.as_array().expect("attempt log");
        assert_eq!(entries.len(), 3);
        let requests = fake.requests();
        for (entry, request) in entries.iter().zip(requests.iter()) {
            assert_eq!(entry["signature"], json!(signature_of(request)));
        }
        // Every attempt was re-signed with its own timestamp.
        assert_ne!(entries[0]["signature"], entries[1]["signature"]);
        assert_ne!(entries[1]["signature"], entries[2]["signature"]);
        let hook = client
            .query_one(
                "select consecutive_failures, last_error from webhooks where id = 'wh_retry'",
                &[],
            )
            .await
            .expect("webhook row");
        assert_eq!(hook.get::<_, i32>("consecutive_failures"), 0);
        assert_eq!(hook.get::<_, Option<String>>("last_error"), None);
    }

    // 3. The sixth attempt ends `failed` and is never selected again.
    {
        let at = now - chrono::Duration::seconds(3);
        add_event(&client, "proj_deliver", "evt_max", at).await;
        add_delivery(
            &client,
            "dlv_max",
            "wh_max",
            "evt_max",
            "pending",
            5,
            now,
            at,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![Answer::Status(500, "boom".to_owned())]);
        assert_eq!(deliver_due(&client, &fake, now).await.expect("sixth"), 1);
        let row = delivery_row(&client, "dlv_max").await;
        assert_eq!(row.get::<_, String>("status"), "failed");
        assert_eq!(row.get::<_, i32>("attempts"), 6);
        assert_eq!(row.get::<_, DateTime<Utc>>("next_attempt_at"), now);
        assert_eq!(
            row.get::<_, Option<String>>("last_error").as_deref(),
            Some("HTTP 500")
        );
        assert_eq!(deliver_due(&client, &fake, now).await.expect("again"), 0);
        assert_eq!(fake.requests().len(), 1);
    }

    // 4. A transport error is an attempt with no status, scrubbed and retried.
    {
        let at = now - chrono::Duration::seconds(3);
        add_event(&client, "proj_deliver", "evt_timeout", at).await;
        add_delivery(
            &client,
            "dlv_timeout",
            "wh_timeout",
            "evt_timeout",
            "pending",
            0,
            now,
            at,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(vec![Answer::Failure(
            "The request timed out while sending Bearer supersecret-token-123 and \
             whsec_timeout_secret"
                .to_owned(),
        )])
        .slow(0, 60_000);
        assert_eq!(deliver_due(&client, &fake, now).await.expect("timeout"), 1);
        let row = delivery_row(&client, "dlv_timeout").await;
        assert_eq!(row.get::<_, String>("status"), "pending");
        assert_eq!(row.get::<_, i32>("attempts"), 1);
        assert_eq!(row.get::<_, Option<i32>>("response_status"), None);
        assert_eq!(row.get::<_, Option<i32>>("response_ms"), Some(60_000));
        assert_eq!(
            row.get::<_, DateTime<Utc>>("next_attempt_at"),
            now + minutes(5)
        );
        let last_error = row
            .get::<_, Option<String>>("last_error")
            .expect("an error is kept");
        assert!(
            !last_error.contains("supersecret-token-123"),
            "{last_error}"
        );
        assert!(!last_error.contains("whsec_timeout_secret"), "{last_error}");
        assert!(last_error.contains("[redacted]"), "{last_error}");
        let log: Value = row.get("attempt_log");
        assert_eq!(log[0]["status"], json!(null));
        assert_eq!(log[0]["response_body"], json!(null));
        assert_eq!(log[0]["ms"], json!(60_000));
    }

    // 5. The answer is capped at 4,096 UTF-16 units and scrubbed.
    {
        let at = now - chrono::Duration::seconds(3);
        add_event(&client, "proj_deliver", "evt_cap", at).await;
        add_delivery(
            &client,
            "dlv_cap",
            "wh_cap",
            "evt_cap",
            "pending",
            0,
            now,
            at,
            json!([]),
        )
        .await;
        let leak = format!(
            "error: got Bearer supersecret-token-123 and sk_live_abcdefghijkl whsec_cap_secret, \
             bare supersecret-token-123 {{\"access_token\":\"tok-9f8e7d6c5b\"}} \
             https://hooks.test/cap?token=qs-secret-1 {}",
            "x".repeat(6000)
        );
        let fake = FakeTransport::new(vec![Answer::Status(500, leak)]);
        assert_eq!(deliver_due(&client, &fake, now).await.expect("cap"), 1);
        let row = delivery_row(&client, "dlv_cap").await;
        let log: Value = row.get("attempt_log");
        let body = log[0]["response_body"]
            .as_str()
            .expect("a response body is kept");
        assert!(body.encode_utf16().count() <= 4096, "{}", body.len());
        assert!(body.contains("[redacted]"), "{body}");
        assert!(body.contains("sk_[redacted]"), "{body}");
        assert!(!body.contains("supersecret"), "{body}");
        assert!(!body.contains("whsec_cap_secret"), "{body}");
        assert!(!body.contains("tok-9f8e7d6c5b"), "{body}");
        assert!(!body.contains("qs-secret-1"), "{body}");
    }

    // 6. A paused webhook and a project being moved get nothing; each resumes when it may.
    {
        let at = now - chrono::Duration::seconds(3);
        add_event(&client, "proj_deliver", "evt_paused", at).await;
        add_delivery(
            &client,
            "dlv_paused",
            "wh_paused",
            "evt_paused",
            "pending",
            0,
            now,
            at,
            json!([]),
        )
        .await;
        add_event(&client, "proj_moved", "evt_moved", at).await;
        add_delivery(
            &client,
            "dlv_moved",
            "wh_moved",
            "evt_moved",
            "pending",
            0,
            now,
            at,
            json!([]),
        )
        .await;
        client
            .execute(
                "update projects set move_state = 'exporting' where id = 'proj_moved'",
                &[],
            )
            .await
            .expect("mark the project as moving");
        let fake = FakeTransport::new(Vec::new());
        assert_eq!(deliver_due(&client, &fake, now).await.expect("blocked"), 0);
        assert!(fake.requests().is_empty());

        client
            .execute(
                "update webhooks set enabled = true where id = 'wh_paused'",
                &[],
            )
            .await
            .expect("enable the webhook");
        assert_eq!(deliver_due(&client, &fake, now).await.expect("resume"), 1);
        assert_eq!(fake.event_ids(), vec!["evt_paused"]);

        client
            .execute(
                "update projects set move_state = null where id = 'proj_moved'",
                &[],
            )
            .await
            .expect("finish the move");
        assert_eq!(deliver_due(&client, &fake, now).await.expect("moved"), 1);
        assert_eq!(fake.event_ids(), vec!["evt_paused", "evt_moved"]);
    }

    // 7. One webhook's deliveries go out one at a time, oldest event first.
    {
        for (index, id) in ["evt_order_old", "evt_order_mid", "evt_order_new"]
            .iter()
            .enumerate()
        {
            let at = now - chrono::Duration::seconds(3 - index as i64);
            add_event(&client, "proj_deliver", id, at).await;
        }
        // Inserted newest first: the worker orders by the event's `created_at`, not row insertion.
        add_delivery(
            &client,
            "dlv_order_new",
            "wh_order",
            "evt_order_new",
            "pending",
            0,
            now,
            now - chrono::Duration::seconds(1),
            json!([]),
        )
        .await;
        add_delivery(
            &client,
            "dlv_order_mid",
            "wh_order",
            "evt_order_mid",
            "pending",
            0,
            now,
            now - chrono::Duration::seconds(2),
            json!([]),
        )
        .await;
        add_delivery(
            &client,
            "dlv_order_old",
            "wh_order",
            "evt_order_old",
            "pending",
            0,
            now,
            now - chrono::Duration::seconds(3),
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(Vec::new()).slow(10, 3);
        assert_eq!(deliver_due(&client, &fake, now).await.expect("order"), 3);
        assert_eq!(
            fake.event_ids(),
            vec!["evt_order_old", "evt_order_mid", "evt_order_new"]
        );
        assert_eq!(
            fake.by_webhook_max.lock().expect("max lock")["https://hooks.test/order"],
            1,
            "one delivery in flight per webhook"
        );
    }

    // 8. A claim whose run died goes first; a live lease blocks the webhook's other deliveries.
    {
        let old = now - chrono::Duration::seconds(10);
        add_event(&client, "proj_deliver", "evt_lease_pending", old).await;
        add_delivery(
            &client,
            "dlv_lease_pending",
            "wh_lease",
            "evt_lease_pending",
            "pending",
            1,
            now - chrono::Duration::seconds(1),
            old,
            json!([{"at": (now - minutes(5)).timestamp_millis(), "status": 500, "ms": 10, "error": "HTTP 500", "response_body": null, "signature": "t=1,v1=aa"}]),
        )
        .await;
        let newer = now - chrono::Duration::seconds(5);
        add_event(&client, "proj_deliver", "evt_lease_sending", newer).await;
        add_delivery(
            &client,
            "dlv_lease_sending",
            "wh_lease",
            "evt_lease_sending",
            "sending",
            1,
            now + chrono::Duration::seconds(90),
            newer,
            json!([]),
        )
        .await;
        let fake = FakeTransport::new(Vec::new());
        assert_eq!(deliver_due(&client, &fake, now).await.expect("leased"), 0);
        assert!(fake.requests().is_empty());
        let pending = delivery_row(&client, "dlv_lease_pending").await;
        assert_eq!(pending.get::<_, String>("status"), "pending");

        // The lease lapses: both are due and the lapsed claim goes first, ahead of the older event.
        let later = now + minutes(2);
        assert_eq!(deliver_due(&client, &fake, later).await.expect("lapsed"), 2);
        assert_eq!(
            fake.event_ids(),
            vec!["evt_lease_sending", "evt_lease_pending"]
        );
        assert_eq!(
            delivery_row(&client, "dlv_lease_sending")
                .await
                .get::<_, String>("status"),
            "delivered"
        );
        assert_eq!(
            delivery_row(&client, "dlv_lease_pending")
                .await
                .get::<_, String>("status"),
            "delivered"
        );
    }

    // 9. Two runs racing for one delivery send it once: the row lease.
    {
        let at = now - chrono::Duration::seconds(3);
        add_event(&client, "proj_deliver", "evt_race", at).await;
        add_delivery(
            &client,
            "dlv_race",
            "wh_race",
            "evt_race",
            "pending",
            0,
            now,
            at,
            json!([]),
        )
        .await;
        let second = connect_ready(&url).await;
        let fake = Arc::new(FakeTransport::new(Vec::new()).slow(50, 20));
        let (first, other) = tokio::join!(
            deliver_due(&client, fake.as_ref(), now),
            deliver_due(&second, fake.as_ref(), now),
        );
        assert_eq!(first.expect("run 1") + other.expect("run 2"), 1);
        assert_eq!(fake.requests().len(), 1);
        assert_eq!(
            delivery_row(&client, "dlv_race")
                .await
                .get::<_, i32>("attempts"),
            1
        );
    }

    // 10. Two runs split different webhooks without a duplicate.
    {
        for index in 0..4 {
            let name = format!("wh_split_{index}");
            client
                .execute(
                    "insert into webhooks (id, project_id, name, url, signing_secret, environment, enabled, created_at) \
                     values ($1, 'proj_deliver', $1, $2, $3, 'both', true, '2026-01-01T00:01:00Z')",
                    &[
                        &name,
                        &format!("https://hooks.test/split/{index}"),
                        &format!("whsec_split_{index}"),
                    ],
                )
                .await
                .expect("insert split webhook");
            let event = format!("evt_split_{index}");
            let delivery = format!("dlv_split_{index}");
            let at = now - chrono::Duration::seconds(5);
            add_event(&client, "proj_deliver", &event, at).await;
            add_delivery(
                &client,
                &delivery,
                &name,
                &event,
                "pending",
                0,
                now,
                at,
                json!([]),
            )
            .await;
        }
        let second = connect_ready(&url).await;
        let fake = Arc::new(FakeTransport::new(Vec::new()).slow(30, 20));
        let (first, other) = tokio::join!(
            deliver_due(&client, fake.as_ref(), now),
            deliver_due(&second, fake.as_ref(), now),
        );
        let total = first.expect("run 1") + other.expect("run 2");
        assert_eq!(total, 4, "each delivery is attempted exactly once");
        let mut events = fake.event_ids();
        events.sort();
        assert_eq!(
            events,
            vec!["evt_split_0", "evt_split_1", "evt_split_2", "evt_split_3"]
        );
        for index in 0..4 {
            let row = delivery_row(&client, &format!("dlv_split_{index}")).await;
            assert_eq!(row.get::<_, i32>("attempts"), 1);
            assert_eq!(row.get::<_, String>("status"), "delivered");
        }
    }

    // 11. The parallel limit: 12 webhooks, 3 at once.
    {
        for index in 0..12 {
            let name = format!("wh_par_{index}");
            client
                .execute(
                    "insert into webhooks (id, project_id, name, url, signing_secret, environment, enabled, created_at) \
                     values ($1, 'proj_deliver', $1, $2, $3, 'both', true, '2026-01-01T00:02:00Z')",
                    &[
                        &name,
                        &format!("https://hooks.test/par/{index}"),
                        &format!("whsec_par_{index}"),
                    ],
                )
                .await
                .expect("insert parallel webhook");
            let event = format!("evt_par_{index}");
            let delivery = format!("dlv_par_{index}");
            let at = now - chrono::Duration::seconds(5);
            add_event(&client, "proj_deliver", &event, at).await;
            add_delivery(
                &client,
                &delivery,
                &name,
                &event,
                "pending",
                0,
                now,
                at,
                json!([]),
            )
            .await;
        }
        let fake = FakeTransport::new(Vec::new()).slow(35, 30);
        assert_eq!(
            deliver_due_with(
                &client,
                &fake,
                now,
                DeliveryOptions {
                    limit: 50,
                    concurrency: 3,
                    ..DeliveryOptions::default()
                },
            )
            .await
            .expect("parallel"),
            12
        );
        let max = fake.max_active.load(Ordering::SeqCst);
        assert!(max <= 3, "the parallel limit was {max}");
        assert!(max >= 2, "webhooks were sent sequentially ({max})");
    }

    // 12. Attempt details older than 30 days are pruned, the delivery row stays.
    {
        let at = now - chrono::Duration::days(40);
        let old_attempt = now - chrono::Duration::days(31);
        let new_attempt = now - chrono::Duration::days(1);
        add_event(&client, "proj_deliver", "evt_prune", at).await;
        add_delivery(
            &client,
            "dlv_prune",
            "wh_prune",
            "evt_prune",
            "delivered",
            2,
            at,
            at,
            json!([
                {"at": old_attempt.timestamp_millis(), "status": 500, "ms": 10, "error": "HTTP 500", "response_body": "old", "signature": "t=1,v1=aa"},
                {"at": new_attempt.timestamp_millis(), "status": 200, "ms": 12, "error": null, "response_body": "new", "signature": "t=2,v1=bb"}
            ]),
        )
        .await;
        // Every attempt of this one is older than the cutoff: its log is emptied.
        add_event(&client, "proj_deliver", "evt_prune_empty", at).await;
        add_delivery(
            &client,
            "dlv_prune_empty",
            "wh_prune",
            "evt_prune_empty",
            "failed",
            6,
            at,
            at,
            json!([{"at": old_attempt.timestamp_millis(), "status": 500, "ms": 10, "error": "HTTP 500", "response_body": "old", "signature": "t=1,v1=aa"}]),
        )
        .await;
        assert_eq!(
            fr_db::webhook_delivery::prune_attempt_logs(&client, now)
                .await
                .expect("prune"),
            2
        );
        let row = delivery_row(&client, "dlv_prune").await;
        assert_eq!(row.get::<_, String>("status"), "delivered");
        assert_eq!(row.get::<_, i32>("attempts"), 2);
        let log: Value = row.get("attempt_log");
        assert_eq!(log.as_array().expect("array").len(), 1);
        assert_eq!(log[0]["response_body"], json!("new"));
        let emptied = delivery_row(&client, "dlv_prune_empty").await;
        assert_eq!(emptied.get::<_, String>("status"), "failed");
        assert_eq!(emptied.get::<_, i32>("attempts"), 6);
        assert_eq!(emptied.get::<_, Value>("attempt_log"), json!([]));
        assert_eq!(
            fr_db::webhook_delivery::prune_attempt_logs(&client, now)
                .await
                .expect("prune again"),
            0
        );
    }
}
