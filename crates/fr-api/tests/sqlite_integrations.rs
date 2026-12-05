//! Block F on SQLite: integrations, webhooks, data exports, imports and moves.
//!
//! Every statement this block ported is exercised against an in-memory SQLite database created by
//! the generated schema (`fr_db::migrations_sqlite`), with the dialect layer rewriting `$n`, casts,
//! `= any(…)` and `not(…) = any(…)`. The module was ported under one rule: **no interactive
//! transaction**, because a D1 database rejects `BEGIN`. The claims are guarded updates that return
//! the row; the two export queue paths are guarded inserts.
//!
//! What it proves, statement by statement:
//! - webhook delivery: the due queue, the lease claim (a second claim loses), the attempt target,
//!   the attempt record (delivered resets the counter, a failure grows it), the retry and the
//!   30-day attempt-log prune;
//! - integrations: the queue fan-out (one delivery per event), the claim, the attempt log and the
//!   failure counters, the requeue/replay updates and the delivery log page;
//! - data exports: job CRUD, a queued run that refuses a second open run, the run claim, progress
//!   and requeue, success and failure, runs paging by keyset, the due-job queue and the email-file
//!   prune;
//! - imports: the token row, the import pages, the per-file merge (`files_done` and
//!   `report.skipped_files`, rewritten to `json_patch` on SQLite) and the finish;
//! - moves: the due list, the lease claim, the state save, cancellation and the latest-move order.
//!
//! Run it with `cargo test -p fr-api --test sqlite_integrations`.

use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};

use fr_db::Client;
use fr_db::Executor;

const NOW: i64 = 1_788_264_000_000; // 2026-09-01T12:00:00Z

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(NOW).expect("a valid timestamp")
}

/// An empty in-memory database with the generated schema applied.
async fn database() -> Client {
    let client = fr_db::open_sqlite_memory().expect("open an in-memory database");
    fr_db::migrations_sqlite::apply(&client, false)
        .await
        .expect("apply the SQLite schema");
    client
}

/// The project, its owner and one app: the rows every other seed hangs off.
async fn seed_project(client: &Client) {
    client
        .execute(
            "insert into users (id, email, name) values ('usr_owner', 'owner@example.com', 'Ona Owner')",
            &[],
        )
        .await
        .expect("insert the user");
    client
        .execute(
            "insert into projects (id, name, owner_user_id) values ('proj_1', 'One', 'usr_owner')",
            &[],
        )
        .await
        .expect("insert the project");
    client
        .execute(
            "insert into apps (id, project_id, name, type, public_key) \
             values ('app_1', 'proj_1', 'App', 'ios', 'pk_1')",
            &[],
        )
        .await
        .expect("insert the app");
}

/// One event of the project, as the fan-out and the test routes store it.
async fn seed_event(client: &Client, id: &str, kind: &str, at: DateTime<Utc>) {
    client
        .execute(
            "insert into events (id, project_id, type, environment, app_id, payload, \
             event_timestamp_ms, created_at) values ($1, 'proj_1', $2, 'production', 'app_1', $3, $4, $4)",
            &[
                &id,
                &kind,
                &json!({ "event": { "id": id, "type": kind, "app_user_id": "u1" } }),
                &at.timestamp_millis(),
            ],
        )
        .await
        .expect("insert the event");
}

// ---- Webhook delivery -----------------------------------------------------------------------

#[tokio::test]
async fn webhook_delivery_claim_send_fail_retry_and_prune() {
    use fr_db::webhook_delivery::{
        AttemptRecord, attempt_target, claim_delivery, due_deliveries, prune_attempt_logs,
        record_attempt,
    };

    let client = database().await;
    seed_project(&client).await;
    seed_event(
        &client,
        "evt_1",
        "INITIAL_PURCHASE",
        now() - Duration::minutes(5),
    )
    .await;
    client
        .execute(
            "insert into webhooks (id, project_id, name, url, signing_secret, created_at) \
             values ('wh_1', 'proj_1', 'Hook', 'https://example.com/hook', 'whsec_test', $1)",
            &[&(now() - Duration::minutes(5))],
        )
        .await
        .expect("insert the webhook");
    client
        .execute(
            "insert into webhook_deliveries (id, webhook_id, event_id, next_attempt_at, created_at) \
             values ('whd_1', 'wh_1', 'evt_1', $1, $1)",
            &[&(now() - Duration::minutes(5))],
        )
        .await
        .expect("insert the delivery");

    // The due queue sees it; the claim takes the lease and a second claim cannot.
    let due = due_deliveries(&client, now(), 10).await.expect("due");
    assert_eq!(due.len(), 1, "one delivery is due");
    assert_eq!(due[0].id, "whd_1");
    assert_eq!(due[0].webhook_id, "wh_1");
    assert!(
        claim_delivery(&client, "whd_1", now(), now() + Duration::seconds(60))
            .await
            .expect("claim"),
        "the first claim wins"
    );
    assert!(
        !claim_delivery(&client, "whd_1", now(), now() + Duration::seconds(60))
            .await
            .expect("second claim"),
        "the lease makes a second claim lose"
    );
    assert!(
        due_deliveries(&client, now(), 10)
            .await
            .expect("due")
            .is_empty(),
        "a lease in the future is not due"
    );

    // The attempt target joins the webhook, its secret and the event's stored payload.
    let target = attempt_target(&client, "whd_1")
        .await
        .expect("target read")
        .expect("the delivery exists");
    assert_eq!(target.webhook_id, "wh_1");
    assert_eq!(target.url, "https://example.com/hook");
    assert_eq!(target.signing_secret, "whsec_test");
    assert!(
        target.payload.contains("\"INITIAL_PURCHASE\""),
        "the payload is the stored event JSON: {}",
        target.payload
    );

    // A failed attempt schedules a retry and grows the webhook's failure count.
    let failed_at = json!([{ "at": now().timestamp_millis(), "status": 500 }]);
    record_attempt(
        &client,
        &AttemptRecord {
            delivery_id: "whd_1",
            webhook_id: "wh_1",
            attempts: 1,
            response_status: Some(500),
            response_ms: 12,
            last_error: Some("500 from partner"),
            attempt_log: &failed_at,
            status: "pending",
            next_attempt_at: now() + Duration::minutes(5),
            delivered: false,
        },
    )
    .await
    .expect("record the failure");
    let row = client
        .query_one(
            "select status, attempts, response_status, last_error, attempt_log from webhook_deliveries \
             where id = 'whd_1'",
            &[],
        )
        .await
        .expect("read the delivery");
    assert_eq!(row.get::<_, String>("status"), "pending");
    assert_eq!(row.get::<_, i32>("attempts"), 1);
    assert_eq!(row.get::<_, Option<i32>>("response_status"), Some(500));
    assert_eq!(
        row.get::<_, Option<String>>("last_error").as_deref(),
        Some("500 from partner")
    );
    let failures: i32 = client
        .query_one(
            "select consecutive_failures from webhooks where id = 'wh_1'",
            &[],
        )
        .await
        .expect("read the webhook")
        .get("consecutive_failures");
    assert_eq!(failures, 1, "the failure count grew");

    // The retry is due at its next attempt and a 200 resets the counter.
    let later = now() + Duration::minutes(6);
    assert_eq!(
        due_deliveries(&client, later, 10).await.expect("due").len(),
        1,
        "the retry is due again"
    );
    assert!(
        claim_delivery(&client, "whd_1", later, later + Duration::seconds(60))
            .await
            .expect("second claim"),
        "the retry is claimable"
    );
    let delivered_at = json!([
        { "at": now().timestamp_millis(), "status": 500 },
        { "at": later.timestamp_millis(), "status": 200 }
    ]);
    record_attempt(
        &client,
        &AttemptRecord {
            delivery_id: "whd_1",
            webhook_id: "wh_1",
            attempts: 2,
            response_status: Some(200),
            response_ms: 8,
            last_error: None,
            attempt_log: &delivered_at,
            status: "delivered",
            next_attempt_at: later,
            delivered: true,
        },
    )
    .await
    .expect("record the delivery");
    let row = client
        .query_one(
            "select status, consecutive_failures from webhook_deliveries d \
             join webhooks w on w.id = d.webhook_id where d.id = 'whd_1'",
            &[],
        )
        .await
        .expect("read the delivery");
    assert_eq!(row.get::<_, String>("status"), "delivered");
    assert_eq!(row.get::<_, i32>("consecutive_failures"), 0);

    // 31 days later the first attempt is pruned, the young one kept.
    client
        .execute(
            "update webhook_deliveries set created_at = $1 where id = 'whd_1'",
            &[&(later - Duration::days(40))],
        )
        .await
        .expect("age the delivery");
    // Thirty days after the second attempt: the first is past the retention, the second is not.
    let changed = prune_attempt_logs(&client, now() + Duration::days(30) + Duration::minutes(3))
        .await
        .expect("prune");
    assert!(changed >= 1, "the aged delivery's log is pruned");
    let log: Value = client
        .query_one(
            "select attempt_log from webhook_deliveries where id = 'whd_1'",
            &[],
        )
        .await
        .expect("read the log")
        .get("attempt_log");
    let kept = log.as_array().expect("a JSON array");
    assert_eq!(kept.len(), 1, "only the young attempt remains: {log}");
    assert_eq!(
        kept[0].get("status").and_then(Value::as_i64),
        Some(200),
        "the kept attempt is the delivered one"
    );
}

// ---- Integrations ---------------------------------------------------------------------------

#[tokio::test]
async fn integration_queue_claim_attempts_and_delivery_log() {
    use fr_db::integration_delivery::{
        AttemptRecord, attempt_target, claim, due, enabled_integrations, give_up, queue,
        record_attempt,
    };
    use fr_db::integrations::{
        NewIntegration, deliveries, delivery, insert, list, replay, requeue,
    };

    let client = database().await;
    seed_project(&client).await;
    seed_event(
        &client,
        "evt_1",
        "INITIAL_PURCHASE",
        now() - Duration::minutes(5),
    )
    .await;
    seed_event(&client, "evt_2", "RENEWAL", now() - Duration::minutes(4)).await;

    let integration = insert(
        &client,
        &NewIntegration {
            id: "int_1",
            project_id: "proj_1",
            kind: "slack",
            name: "Slack",
            enabled: true,
            environment: "production",
            app_id: None,
            event_types: None,
            settings: &json!({ "channel": "#revenue" }),
            secrets: None,
            secret_hints: &json!({}),
            event_names: &json!({}),
            created_at: now() - Duration::minutes(5),
            updated_at: now() - Duration::minutes(5),
        },
    )
    .await
    .expect("insert the integration");
    assert_eq!(integration.id, "int_1");
    assert!(integration.enabled, "SQLite reads 1 as true");
    assert_eq!(integration.settings["channel"], "#revenue");
    assert_eq!(list(&client, "proj_1").await.expect("list").len(), 1);

    let enabled = enabled_integrations(&client, "proj_1")
        .await
        .expect("enabled integrations");
    assert_eq!(enabled.len(), 1);
    assert_eq!(enabled[0].id, "int_1");
    assert_eq!(enabled[0].kind, "slack");
    assert_eq!(enabled[0].event_types, None, "no filter means every event");

    // The fan-out inserts one delivery per event; the unique key makes a repeat a no-op.
    queue(&client, "intdel_1", "int_1", "evt_1", now())
        .await
        .expect("queue 1");
    queue(&client, "intdel_1", "int_1", "evt_1", now())
        .await
        .expect("queue 1 again");
    queue(&client, "intdel_2", "int_1", "evt_2", now())
        .await
        .expect("queue 2");
    let queued_total: i64 = client
        .query_one(
            "select count(*) as n from integration_deliveries where integration_id = 'int_1'",
            &[],
        )
        .await
        .expect("count")
        .get("n");
    assert_eq!(
        queued_total, 2,
        "one delivery per event, the repeat ignored"
    );

    // The due queue and the claim: `sending` is the lease and counts one attempt.
    let due = due(&client, now(), 5, 10).await.expect("due");
    assert_eq!(due.len(), 2);
    assert_eq!(
        claim(&client, "intdel_1", now(), now() + Duration::seconds(60))
            .await
            .expect("claim"),
        Some(1),
        "the first claim counts the attempt"
    );
    assert_eq!(
        claim(&client, "intdel_1", now(), now() + Duration::seconds(60))
            .await
            .expect("second claim"),
        None,
        "the lease refuses a second claim"
    );

    let target = attempt_target(&client, "intdel_1")
        .await
        .expect("target")
        .expect("the delivery exists");
    assert_eq!(target.integration_id, "int_1");
    assert_eq!(target.project_id, "proj_1");
    assert_eq!(target.kind, "slack");
    assert_eq!(target.settings["channel"], "#revenue");
    assert_eq!(target.event_type, "INITIAL_PURCHASE");
    assert_eq!(target.attempts, 1);
    assert_eq!(target.payload["event"]["type"], "INITIAL_PURCHASE");

    // A delivered attempt resets the integration's counters and logs the attempt.
    let log = json!([{ "at": now().timestamp_millis(), "status": 200 }]);
    assert!(
        record_attempt(
            &client,
            &AttemptRecord {
                delivery_id: "intdel_1",
                integration_id: "int_1",
                attempts: 1,
                status: "delivered",
                next_attempt_at: now(),
                last_error: None,
                response_status: Some(200),
                response_ms: 5,
                attempt_log: &log,
                request: Some("POST /hook"),
                request_body: Some("{}"),
                response_body: Some("ok"),
                sent_as: Some("slack"),
                delivered: true,
                terminal_failure: false,
            },
            now(),
        )
        .await
        .expect("record the delivery")
    );
    let row = client
        .query_one(
            "select attempt_log from integration_deliveries where id = 'intdel_1'",
            &[],
        )
        .await
        .expect("read the delivery");
    assert_eq!(row.get::<_, String>("attempt_log"), log.to_string());
    let counters = client
        .query_one(
            "select consecutive_failures, failed_deliveries_in_row, last_delivered_at \
             from integrations where id = 'int_1'",
            &[],
        )
        .await
        .expect("read the integration");
    assert_eq!(counters.get::<_, i32>("consecutive_failures"), 0);
    assert_eq!(counters.get::<_, i32>("failed_deliveries_in_row"), 0);
    assert_eq!(
        counters.get::<_, Option<DateTime<Utc>>>("last_delivered_at"),
        Some(now())
    );

    // A retryable failure grows the counter without counting a failed delivery; a give-up does.
    assert_eq!(
        claim(&client, "intdel_2", now(), now() + Duration::seconds(60))
            .await
            .expect("claim 2"),
        Some(1)
    );
    assert!(
        record_attempt(
            &client,
            &AttemptRecord {
                delivery_id: "intdel_2",
                integration_id: "int_1",
                attempts: 1,
                status: "pending",
                next_attempt_at: now() + Duration::minutes(5),
                last_error: Some("500 from partner"),
                response_status: Some(500),
                response_ms: 9,
                attempt_log: &json!([{ "at": now().timestamp_millis(), "status": 500 }]),
                request: None,
                request_body: None,
                response_body: None,
                sent_as: None,
                delivered: false,
                terminal_failure: false,
            },
            now(),
        )
        .await
        .expect("record the failure")
    );
    let counters = client
        .query_one(
            "select consecutive_failures, failed_deliveries_in_row, last_error \
             from integrations where id = 'int_1'",
            &[],
        )
        .await
        .expect("read the integration");
    assert_eq!(counters.get::<_, i32>("consecutive_failures"), 1);
    assert_eq!(counters.get::<_, i32>("failed_deliveries_in_row"), 0);
    assert_eq!(
        counters.get::<_, Option<String>>("last_error").as_deref(),
        Some("500 from partner")
    );
    assert_eq!(
        give_up(&client, "intdel_2", "gave up", now())
            .await
            .expect("give up"),
        Some("int_1".to_owned())
    );
    let counters = client
        .query_one(
            "select failed_deliveries_in_row from integrations where id = 'int_1'",
            &[],
        )
        .await
        .expect("read the integration");
    assert_eq!(
        counters.get::<_, i32>("failed_deliveries_in_row"),
        1,
        "a give-up counts a failed delivery"
    );

    // The delivery log pages newest first, with the cursor row looked up first.
    let all = deliveries(
        &client,
        "int_1",
        fr_db::integrations::DeliveryFilter::default(),
        None,
        10,
    )
    .await
    .expect("log");
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].id, "intdel_2", "newest first");
    assert_eq!(all[0].event_type, "RENEWAL");
    let cursor = fr_db::integrations::delivery_cursor(&client, "int_1", "intdel_2")
        .await
        .expect("cursor")
        .expect("the cursor row exists");
    let page = deliveries(
        &client,
        "int_1",
        fr_db::integrations::DeliveryFilter::default(),
        Some(&cursor),
        10,
    )
    .await
    .expect("page");
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].id, "intdel_1");
    let pending = deliveries(
        &client,
        "int_1",
        fr_db::integrations::DeliveryFilter {
            status: Some("pending"),
        },
        None,
        10,
    )
    .await
    .expect("pending log");
    assert!(
        pending.is_empty(),
        "delivered and failed deliveries are not pending"
    );
    assert!(
        delivery(&client, "int_1", "intdel_2")
            .await
            .expect("detail")
            .is_some()
    );
    assert!(
        delivery(&client, "int_1", "nope")
            .await
            .expect("missing detail")
            .is_none()
    );

    // Requeue puts a delivery back with a fresh schedule; replay requeues by status.
    assert!(
        requeue(&client, "intdel_2", now() + Duration::minutes(10))
            .await
            .expect("requeue")
    );
    let replayed = replay(
        &client,
        "int_1",
        &["delivered"],
        Some(now() - Duration::days(1)),
        Some(now() + Duration::days(1)),
        now() + Duration::minutes(10),
    )
    .await
    .expect("replay");
    assert_eq!(replayed, 1, "the one delivered row is replayed");
    let statuses: Vec<String> = client
        .query(
            "select status from integration_deliveries where integration_id = 'int_1' order by id",
            &[],
        )
        .await
        .expect("statuses")
        .iter()
        .map(|row| row.get("status"))
        .collect();
    assert_eq!(statuses, vec!["pending".to_owned(), "pending".to_owned()]);
}

// ---- Data exports ---------------------------------------------------------------------------

#[tokio::test]
async fn export_job_crud_run_claim_paging_and_due_queue() {
    use fr_db::data_exports::{
        ExportJobUpdate, NewExportJob, claim_run, delete_job, find_job, find_run, insert_job,
        list_jobs, open_run, queue_due_exports, queue_run, requeue_run, runs_page,
        save_run_progress, succeed_run, update_job,
    };

    let mut client = database().await;
    seed_project(&client).await;
    let created = now() - Duration::hours(2);
    let tables = vec!["transactions".to_owned(), "customers".to_owned()];
    let columns = json!({});
    let job = insert_job(
        &client,
        &NewExportJob {
            id: "exp_1",
            project_id: "proj_1",
            name: "Nightly",
            enabled: true,
            destination: "email",
            destination_config: &json!({ "to": ["owner@example.com"] }),
            secrets: None,
            secret_hints: &json!({}),
            format: "csv",
            compression: "gzip",
            schedule: "daily",
            hour_utc: 3,
            weekday: None,
            interval_hours: None,
            mode: "incremental",
            split_files: false,
            tables: &tables,
            columns: &columns,
            environment: "both",
            next_run_at: Some(now() - Duration::minutes(1)),
            created_at: created,
        },
    )
    .await
    .expect("insert the job");
    assert_eq!(job.id, "exp_1");
    assert_eq!(job.tables, tables, "the JSON array round-trips");
    assert!(job.enabled);
    assert_eq!(job.next_run_at, Some(now() - Duration::minutes(1)));
    assert_eq!(job.destination_config["to"][0], "owner@example.com");

    assert_eq!(list_jobs(&client, "proj_1").await.expect("list").len(), 1);
    assert_eq!(
        find_job(&client, "proj_1", "exp_1")
            .await
            .expect("find")
            .expect("the job")
            .name,
        "Nightly"
    );
    assert!(
        find_job(&client, "proj_2", "exp_1")
            .await
            .expect("other project")
            .is_none(),
        "the project scopes the read"
    );

    let renamed = update_job(
        &client,
        "proj_1",
        "exp_1",
        &ExportJobUpdate {
            name: "Nightly (renamed)",
            enabled: true,
            destination: "email",
            destination_config: &json!({ "to": ["owner@example.com"] }),
            secrets: None,
            secret_hints: &json!({}),
            format: "csv",
            compression: "gzip",
            schedule: "daily",
            hour_utc: 3,
            weekday: None,
            interval_hours: None,
            mode: "incremental",
            split_files: false,
            tables: &tables,
            columns: &columns,
            environment: "both",
            next_run_at: Some(now() + Duration::days(1)),
            updated_at: now(),
        },
    )
    .await
    .expect("update")
    .expect("the job exists");
    assert_eq!(renamed.name, "Nightly (renamed)");

    // A manual run queues, and a second one is refused by the same guarded insert.
    let run = queue_run(
        &mut client,
        "exprun_1",
        "exp_1",
        "manual",
        "full",
        None,
        now(),
        now(),
    )
    .await
    .expect("queue the run")
    .expect("no open run");
    assert_eq!(run.id, "exprun_1");
    assert_eq!(run.status, "queued");
    assert_eq!(run.trigger, "manual");
    assert_eq!(
        open_run(&client, "exp_1").await.expect("open run"),
        Some("exprun_1".to_owned())
    );
    assert!(
        queue_run(
            &mut client,
            "exprun_2",
            "exp_1",
            "manual",
            "full",
            None,
            now(),
            now()
        )
        .await
        .expect("second queue")
        .is_none(),
        "a queued run refuses a second one"
    );

    // The claim moves it to `running` and counts the attempt; a second claim at the same instant
    // cannot (the lease is in the future).
    let claimed = claim_run(&client, "exprun_1", now())
        .await
        .expect("claim")
        .expect("the run is claimable");
    assert_eq!(claimed.run.status, "running");
    assert!(!claimed.died);
    assert_eq!(claimed.run.attempts, 0);
    assert!(
        claim_run(&client, "exprun_1", now())
            .await
            .expect("second claim")
            .is_none(),
        "the lease holds the run"
    );

    save_run_progress(
        &client,
        "exprun_1",
        &json!({ "transactions": 10 }),
        &json!([]),
    )
    .await
    .expect("save progress");
    requeue_run(
        &client,
        "exprun_1",
        &json!([]),
        now() + Duration::minutes(1),
    )
    .await
    .expect("requeue");
    let requeued = find_run(&client, "exp_1", "exprun_1")
        .await
        .expect("find")
        .expect("the run");
    assert_eq!(requeued.status, "queued");
    assert_eq!(requeued.progress, Some(json!({ "transactions": 10 })));

    succeed_run(
        &client,
        "exprun_1",
        "exp_1",
        &json!([{ "key": "2026-09-01/transactions.csv.gz", "bytes": 10 }]),
        42,
        128,
        &json!({ "transactions": 1_000 }),
        now() + Duration::minutes(2),
    )
    .await
    .expect("succeed");
    let finished = find_run(&client, "exp_1", "exprun_1")
        .await
        .expect("find")
        .expect("the run");
    assert_eq!(finished.status, "succeeded");
    assert_eq!(finished.rows, 42);
    assert_eq!(finished.bytes, 128);
    assert_eq!(finished.progress, None);
    let job_after = find_job(&client, "proj_1", "exp_1")
        .await
        .expect("find")
        .expect("the job");
    assert_eq!(job_after.cursor["transactions"], 1_000);
    assert_eq!(job_after.consecutive_failures, 0);

    // Runs page by keyset, newest first.
    client
        .execute(
            "insert into export_runs (id, job_id, status, trigger, mode, window_end, \
             next_attempt_at, created_at) values ('exprun_0', 'exp_1', 'succeeded', 'manual', \
             'full', $1, $1, $1)",
            &[&(now() - Duration::hours(1))],
        )
        .await
        .expect("insert an older run");
    let page = runs_page(&client, "exp_1", 1, None).await.expect("page");
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].id, "exprun_1", "newest first");
    let (at, id) = (page[0].created_at, page[0].id.clone());
    let next = runs_page(&client, "exp_1", 1, Some((at, id.as_str())))
        .await
        .expect("second page");
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].id, "exprun_0");
    assert_eq!(
        runs_page(&client, "exp_1", 1, Some((next[0].created_at, "exprun_0")))
            .await
            .expect("third page")
            .len(),
        0
    );

    // The due-job queue moves `next_run_at` forward and queues one run; an open run is skipped.
    client
        .execute(
            "update export_jobs set next_run_at = $1 where id = 'exp_1'",
            &[&(now() - Duration::seconds(1))],
        )
        .await
        .expect("make the job due");
    let queued = queue_due_exports(&mut client, now())
        .await
        .expect("queue due");
    assert_eq!(queued, 1, "one job was due");
    let job_due = find_job(&client, "proj_1", "exp_1")
        .await
        .expect("find")
        .expect("the job");
    assert!(
        job_due.next_run_at.expect("next run") > now(),
        "the schedule moved forward"
    );
    let open = open_run(&client, "exp_1").await.expect("open run");
    assert!(open.is_some(), "the scheduled run exists");

    assert!(
        delete_job(&client, "proj_1", "exp_1")
            .await
            .expect("delete")
    );
    assert!(
        find_job(&client, "proj_1", "exp_1")
            .await
            .expect("find")
            .is_none(),
        "the job is gone"
    );
    let runs_left: i64 = client
        .query_one("select count(*) as n from export_runs", &[])
        .await
        .expect("count")
        .get("n");
    assert_eq!(runs_left, 0, "the runs cascade with the job");
}

#[tokio::test]
async fn export_failure_retries_then_fails_and_the_email_files_prune() {
    use fr_db::data_exports::{
        NewExportJob, email_runs_to_prune, fail_run, insert_job, mark_notified,
        mark_run_files_deleted, queue_run,
    };

    let mut client = database().await;
    seed_project(&client).await;
    let tables = vec!["events".to_owned()];
    insert_job(
        &client,
        &NewExportJob {
            id: "exp_1",
            project_id: "proj_1",
            name: "Weekly",
            enabled: true,
            destination: "email",
            destination_config: &json!({ "to": ["owner@example.com"] }),
            secrets: None,
            secret_hints: &json!({}),
            format: "csv",
            compression: "gzip",
            schedule: "daily",
            hour_utc: 3,
            weekday: None,
            interval_hours: None,
            mode: "full",
            split_files: false,
            tables: &tables,
            columns: &json!({}),
            environment: "both",
            next_run_at: None,
            created_at: now() - Duration::days(8),
        },
    )
    .await
    .expect("insert the job");
    queue_run(
        &mut client,
        "exprun_1",
        "exp_1",
        "manual",
        "full",
        None,
        now(),
        now(),
    )
    .await
    .expect("queue")
    .expect("no open run");

    let first = fail_run(
        &client,
        "exprun_1",
        "exp_1",
        "bucket said 503",
        true,
        &json!([]),
        now(),
    )
    .await
    .expect("first failure");
    assert_eq!(first, "queued", "a transient failure retries");
    let second = fail_run(
        &client,
        "exprun_1",
        "exp_1",
        "bucket said 503",
        true,
        &json!([]),
        now() + Duration::minutes(10),
    )
    .await
    .expect("second failure");
    assert_eq!(second, "queued");
    let third = fail_run(
        &client,
        "exprun_1",
        "exp_1",
        "bucket said 503",
        true,
        &json!([]),
        now() + Duration::minutes(40),
    )
    .await
    .expect("third failure");
    assert_eq!(third, "failed", "the third attempt ends the run");
    let job = client
        .query_one(
            "select consecutive_failures, last_error from export_jobs where id = 'exp_1'",
            &[],
        )
        .await
        .expect("read the job");
    assert_eq!(job.get::<_, i32>("consecutive_failures"), 3);
    assert_eq!(
        job.get::<_, Option<String>>("last_error").as_deref(),
        Some("bucket said 503")
    );

    // A finished email run past its seven days is pruned, once.
    client
        .execute(
            "update export_runs set status = 'succeeded', finished_at = $1, \
             files = '[{\"key\":\"k\"}]' where id = 'exprun_1'",
            &[&(now() - Duration::days(8))],
        )
        .await
        .expect("age the run");
    let due = email_runs_to_prune(&client, now(), 10)
        .await
        .expect("prune list");
    assert_eq!(
        due,
        vec![(
            "exprun_1".to_owned(),
            "exp_1".to_owned(),
            "proj_1".to_owned()
        )]
    );
    mark_notified(&client, "exprun_1", now() - Duration::days(8))
        .await
        .expect("mark notified");
    mark_run_files_deleted(&client, "exprun_1", now())
        .await
        .expect("mark deleted");
    assert!(
        email_runs_to_prune(&client, now(), 10)
            .await
            .expect("prune list")
            .is_empty(),
        "a pruned run is not returned again"
    );
}

// ---- Imports --------------------------------------------------------------------------------

#[tokio::test]
async fn import_token_rows_files_and_finish() {
    use fr_db::imports::{
        create_import_token, finish_import, import_by_id_for_user, import_for_token,
        imports_for_user, merge_import_file, set_import_report, start_import,
    };

    let client = database().await;
    seed_project(&client).await;
    let token = format!("fri_{}", "a".repeat(64));
    let hash = fr_db::models::sha256_hex(&token);
    let import = create_import_token(&client, "imp_1", "usr_owner", &hash, now())
        .await
        .expect("create the token");
    assert_eq!(import.status, "open");
    assert_eq!(
        import.expires_at,
        now() + Duration::hours(24),
        "the token lasts a day"
    );
    assert_eq!(
        imports_for_user(&client, "usr_owner", now())
            .await
            .expect("list")
            .len(),
        1
    );
    assert!(
        import_by_id_for_user(&client, "imp_1", "usr_other")
            .await
            .expect("other user")
            .is_none(),
        "only the owner opens it"
    );

    // The manifest starts the import; `files_done` and `report` reset to `{}`.
    let started = start_import(
        &client,
        "imp_1",
        "proj_1",
        &json!({ "files": [] }),
        Some("https://example.com/a.rdarchive"),
        None,
        now(),
    )
    .await
    .expect("start");
    assert_eq!(started.status, "importing");
    assert_eq!(started.files_done, json!({}));

    // Two files merge: the digests accumulate and skipped files are patched, not replaced.
    let merged = merge_import_file(
        &client,
        "imp_1",
        "transactions.jsonl",
        "sha_a",
        Some(&json!({ "transactions.jsonl": 2 })),
        now(),
    )
    .await
    .expect("merge the first file");
    assert_eq!(merged.files_done, json!({ "transactions.jsonl": "sha_a" }));
    assert_eq!(
        merged.report["skipped_files"],
        json!({ "transactions.jsonl": 2 }),
        "json_patch put the skipped rows in"
    );
    let merged = merge_import_file(
        &client,
        "imp_1",
        "customers.jsonl",
        "sha_b",
        Some(&json!({ "customers.jsonl": 1 })),
        now(),
    )
    .await
    .expect("merge the second file");
    assert_eq!(
        merged.files_done,
        json!({ "transactions.jsonl": "sha_a", "customers.jsonl": "sha_b" }),
        "files merge instead of replacing"
    );
    assert_eq!(
        merged.report["skipped_files"],
        json!({ "transactions.jsonl": 2, "customers.jsonl": 1 }),
        "the skipped files merge too"
    );
    let merged = merge_import_file(&client, "imp_1", "events.jsonl", "sha_c", None, now())
        .await
        .expect("merge without skipped rows");
    assert_eq!(
        merged.report["skipped_files"],
        json!({ "transactions.jsonl": 2, "customers.jsonl": 1 }),
        "a file with no skipped rows leaves the report alone"
    );

    set_import_report(&client, "imp_1", &json!({ "members": 3 }), now())
        .await
        .expect("set the report");
    let finished = finish_import(&client, "imp_1", &json!({ "members": 3 }), now())
        .await
        .expect("finish");
    assert_eq!(finished.status, "finished");
    assert_eq!(finished.finished_at, Some(now()));

    // An unfinished import outlives its token; a fresh expired one does not.
    assert!(
        import_for_token(&client, &token, now() + Duration::days(30))
            .await
            .expect("lookup")
            .is_some(),
        "a finished import still answers its token"
    );
    let stale = format!("fri_{}", "b".repeat(64));
    let stale_hash = fr_db::models::sha256_hex(&stale);
    create_import_token(
        &client,
        "imp_2",
        "usr_owner",
        &stale_hash,
        now() - Duration::days(2),
    )
    .await
    .expect("create a stale token");
    assert!(
        import_for_token(&client, &stale, now())
            .await
            .expect("lookup")
            .is_none(),
        "an open token past its day is refused"
    );
    assert!(
        import_for_token(&client, "fri_bbbb", now())
            .await
            .expect("lookup")
            .is_none(),
        "a malformed token answers nothing"
    );
}

// ---- Moves ----------------------------------------------------------------------------------

#[tokio::test]
async fn move_claim_state_and_cancel() {
    use fr_db::imports::{
        cancel_open_moves, claim_move, create_move, due_moves, latest_move, move_by_id, save_move,
        save_move_state,
    };

    let client = database().await;
    seed_project(&client).await;
    let started_move = create_move(
        &client,
        "mov_1",
        "proj_1",
        "https://other.example.com",
        "sealed",
        "running",
        &json!({ "step": "start" }),
        Some("usr_owner"),
        now(),
    )
    .await
    .expect("create the move");
    assert_eq!(started_move.status, "running");
    assert_eq!(started_move.state["step"], "start");

    assert_eq!(
        due_moves(&client, now(), 10).await.expect("due"),
        vec!["mov_1".to_owned()]
    );
    let claimed = claim_move(&client, "mov_1", now())
        .await
        .expect("claim")
        .expect("the move exists");
    assert_eq!(claimed.id, "mov_1");
    let lease = claimed.lease_until.expect("the claim set a lease");
    assert!(lease > now());

    // The same instant cannot claim again; when the lease lapses the claim succeeds.
    let again = claim_move(&client, "mov_1", now() + Duration::seconds(1))
        .await
        .expect("second claim")
        .expect("the row still answers");
    assert_eq!(
        again.lease_until,
        Some(lease),
        "the live lease is returned unchanged"
    );
    let reclaimed = claim_move(&client, "mov_1", lease + Duration::seconds(1))
        .await
        .expect("reclaim")
        .expect("the move exists");
    assert!(
        reclaimed.lease_until.expect("lease") > lease,
        "an expired lease is taken again"
    );

    save_move_state(&client, "mov_1", &json!({ "step": "copied" }), now())
        .await
        .expect("save the state");
    let saved = move_by_id(&client, "mov_1")
        .await
        .expect("read")
        .expect("the move");
    assert_eq!(saved.state["step"], "copied");
    assert_eq!(
        saved.lease_until,
        Some(reclaimed.lease_until.expect("lease"))
    );

    // A second move cancels the first, and the latest move is the new one.
    let second = save_move(
        &client,
        "mov_1",
        "ready",
        &json!({ "step": "done" }),
        None,
        now(),
    )
    .await
    .expect("save the move");
    assert_eq!(second.status, "ready");
    cancel_open_moves(&client, "proj_1", now() + Duration::seconds(1))
        .await
        .expect("cancel");
    let cancelled = move_by_id(&client, "mov_1")
        .await
        .expect("read")
        .expect("the move");
    assert_eq!(cancelled.status, "cancelled");
    assert!(
        latest_move(&client, "proj_1")
            .await
            .expect("latest")
            .is_some(),
        "the latest move is the cancelled one"
    );
}
// ---- Applying an archive --------------------------------------------------------------------

#[tokio::test]
async fn archive_apply_upserts_in_scope_skips_orphans_and_reseals_secrets() {
    use fr_db::archive::{archive_columns, table_shapes};
    use fr_db::archive_apply::{apply_rows, apply_secrets, foreign_keys};
    use fr_importer::{ArchiveTable, SecretEntry, archive_table};

    let client = database().await;
    seed_project(&client).await;
    let shapes = table_shapes(&client).await.expect("the table shapes");

    // `blocked_customers` is project-scoped: a row of another project is ignored, and a repeat is an
    // upsert on the composite primary key.
    let table: &ArchiveTable = archive_table("blocked_customers").expect("an archive table");
    let shape = shapes.get("blocked_customers").expect("a shape");
    let columns = archive_columns(table, shape);
    let lines = vec![
        json!({
            "app_user_id": "u1",
            "project_id": "proj_1",
            "blocked_at": "2026-08-01T00:00:00.000Z",
            "note": "fraud"
        })
        .to_string(),
        json!({
            "app_user_id": "u2",
            "project_id": "proj_2",
            "blocked_at": "2026-08-01T00:00:00.000Z",
            "note": null
        })
        .to_string(),
    ];
    let applied = apply_rows(
        &client,
        "proj_1",
        table,
        shape,
        &shapes,
        &[],
        &columns,
        &lines,
        "usr_owner",
        now(),
        None,
    )
    .await
    .expect("apply the rows");
    assert_eq!(applied.rows, 1, "the other project's row is out of scope");
    assert!(applied.skipped.is_empty());
    let stored = client
        .query_one(
            "select note, blocked_at from blocked_customers where app_user_id = 'u1'",
            &[],
        )
        .await
        .expect("read the row");
    assert_eq!(
        stored.get::<_, Option<String>>("note").as_deref(),
        Some("fraud")
    );
    assert_eq!(
        stored.get::<_, DateTime<Utc>>("blocked_at"),
        DateTime::parse_from_rfc3339("2026-08-01T00:00:00.000Z")
            .expect("a timestamp")
            .with_timezone(&Utc)
    );
    let updated = vec![
        json!({
            "app_user_id": "u1",
            "project_id": "proj_1",
            "blocked_at": "2026-08-02T00:00:00.000Z",
            "note": "fraud, confirmed"
        })
        .to_string(),
    ];
    assert_eq!(
        apply_rows(
            &client,
            "proj_1",
            table,
            shape,
            &shapes,
            &[],
            &columns,
            &updated,
            "usr_owner",
            now(),
            None
        )
        .await
        .expect("apply the update")
        .rows,
        1,
        "the conflict updates the row"
    );
    let count: i64 = client
        .query_one("select count(*) as n from blocked_customers", &[])
        .await
        .expect("count")
        .get("n");
    assert_eq!(count, 1, "the upsert did not insert a second row");

    // A product whose app is not on this server is skipped, from the live foreign keys.
    let fks = foreign_keys(&client).await.expect("the foreign keys");
    let products = archive_table("products").expect("an archive table");
    let product_shape = shapes.get("products").expect("a shape");
    let product_columns = archive_columns(products, product_shape);
    let product_lines = vec![
        json!({
            "id": "prod_1",
            "project_id": "proj_1",
            "app_id": "app_missing",
            "store_identifier": "com.example.pro",
            "type": "subscription",
            "state": "active",
            "created_at": "2026-08-01T00:00:00.000Z"
        })
        .to_string(),
    ];
    let product_fks = fks.get("products").cloned().unwrap_or_default();
    assert!(
        product_fks.iter().any(|fk| fk.parent == "apps"),
        "the live foreign keys include products → apps: {product_fks:?}"
    );
    let skipped = apply_rows(
        &client,
        "proj_1",
        products,
        product_shape,
        &shapes,
        &product_fks,
        &product_columns,
        &product_lines,
        "usr_owner",
        now(),
        None,
    )
    .await
    .expect("apply the product");
    assert_eq!(skipped.rows, 0, "the orphan was not inserted");
    assert_eq!(skipped.skipped, product_lines, "the orphan line came back");

    // The imported webhook's open secrets are put back with this server's key (none here).
    let webhooks = archive_table("webhooks").expect("an archive table");
    let webhook_shape = shapes.get("webhooks").expect("a shape");
    let webhook_columns = archive_columns(webhooks, webhook_shape);
    apply_rows(
        &client,
        "proj_1",
        webhooks,
        webhook_shape,
        &shapes,
        &fks.get("webhooks").cloned().unwrap_or_default(),
        &webhook_columns,
        &[json!({
            "id": "wh_imp",
            "project_id": "proj_1",
            "name": "Imported",
            "url": "https://example.com/imported",
            "signing_secret": "",
            "environment": "both",
            "enabled": true,
            "consecutive_failures": 0,
            "created_at": "2026-08-01T00:00:00.000Z"
        })
        .to_string()],
        "usr_owner",
        now(),
        None,
    )
    .await
    .expect("apply the webhook");
    let mut values = serde_json::Map::new();
    values.insert("signing_secret".to_owned(), json!("whsec_imported"));
    values.insert("authorization_header".to_owned(), json!("Bearer imported"));
    let applied_secrets = apply_secrets(
        &client,
        "proj_1",
        webhooks,
        &shapes,
        &[SecretEntry {
            pk: vec![json!("wh_imp")],
            values,
        }],
        None,
    )
    .await
    .expect("apply the secrets");
    assert_eq!(applied_secrets, 1);
    // A table with `fill` expressions (written against Postgres: `r.` references and
    // `gen_random_uuid()`) gets a fresh token and a pending status on SQLite too.
    let domains = archive_table("web_domains").expect("an archive table");
    let domain_shape = shapes.get("web_domains").expect("a shape");
    let domain_columns = archive_columns(domains, domain_shape);
    apply_rows(
        &client,
        "proj_1",
        domains,
        domain_shape,
        &shapes,
        &fks.get("web_domains").cloned().unwrap_or_default(),
        &domain_columns,
        &[json!({
            "project_id": "proj_1",
            "slug": "one",
            "custom_domain": "one.example.com",
            "created_at": "2026-08-01T00:00:00.000Z"
        })
        .to_string()],
        "usr_owner",
        now(),
        None,
    )
    .await
    .expect("apply the domain");
    let domain = client
        .query_one(
            "select status, verification_token from web_domains where project_id = 'proj_1'",
            &[],
        )
        .await
        .expect("read the domain");
    assert_eq!(domain.get::<_, String>("status"), "pending");
    let token: String = domain.get("verification_token");
    assert_eq!(token.len(), 32, "the token is a dash-free UUID: {token}");
    assert!(token.chars().all(|c| c.is_ascii_hexdigit()));

    let webhook = client
        .query_one(
            "select signing_secret, authorization_header from webhooks where id = 'wh_imp'",
            &[],
        )
        .await
        .expect("read the webhook");
    assert_eq!(webhook.get::<_, String>("signing_secret"), "whsec_imported");
    assert_eq!(
        webhook
            .get::<_, Option<String>>("authorization_header")
            .as_deref(),
        Some("Bearer imported")
    );
}
