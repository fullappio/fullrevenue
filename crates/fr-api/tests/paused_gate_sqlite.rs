//! The Cloud go-live gate on SQLite: a paused project's scheduled exports and its SDK event
//! fan-out queue nothing, while a sandbox export and a project whose owner has Pro keep running.
//!
//! This is the Rust half of `pausedProject`/`pausedEvent` (`apps/server/src/services/billing/gate.ts`):
//! [`fr_db::data_exports::queue_due_exports_paused`] and
//! [`fr_api::webhook_delivery::integration_delivery::queue_deliveries`] start with the same
//! `billing_accounts` query the billing tick uses (`PAUSED_OWNERS`).
//!
//! Run it with `cargo test -p fr-api --test paused_gate_sqlite`.

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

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

/// Two owners, two projects: one owner paused (no plan, past grace), one on Pro.
async fn seed(client: &Client) {
    client
        .execute(
            "insert into users (id, email, name) values \
             ('usr_paused', 'paused@example.com', 'Pia Paused'), \
             ('usr_pro', 'pro@example.com', 'Pat Pro')",
            &[],
        )
        .await
        .expect("insert the users");
    client
        .execute(
            "insert into projects (id, name, owner_user_id) values \
             ('proj_paused', 'Paused', 'usr_paused'), ('proj_pro', 'Pro', 'usr_pro')",
            &[],
        )
        .await
        .expect("insert the projects");
    client
        .execute(
            "insert into billing_accounts (user_id, plan, status, live_at, grace_ends_at, \
             created_at, updated_at) values \
             ('usr_paused', 'none', 'none', '2026-08-01T00:00:00Z', '2026-08-15T00:00:00Z', \
              '2026-08-01T00:00:00Z', '2026-08-01T00:00:00Z'), \
             ('usr_pro', 'pro', 'active', '2026-08-01T00:00:00Z', null, \
              '2026-08-01T00:00:00Z', '2026-08-01T00:00:00Z')",
            &[],
        )
        .await
        .expect("insert the billing accounts");
}

/// One due export job: `environment` is `production`, `sandbox` or `both`.
async fn seed_job(client: &Client, id: &str, project_id: &str, environment: &str) {
    client
        .execute(
            "insert into export_jobs (id, project_id, name, enabled, destination, tables, \
             environment, next_run_at, created_at) values ($1, $2, $1, true, 'email', '[]', $3, $4, $4)",
            &[&id, &project_id, &environment, &now()],
        )
        .await
        .expect("insert the export job");
}

async fn seed_integration(client: &Client, id: &str, project_id: &str) {
    client
        .execute(
            "insert into integrations (id, project_id, kind, name, enabled, environment, \
             settings, secrets, secret_hints, created_at, updated_at) values \
             ($1, $2, 'bigquery', $1, true, 'both', '{}', null, '{}', $3, $3)",
            &[&id, &project_id, &now()],
        )
        .await
        .expect("insert the integration");
}

async fn seed_event(client: &Client, id: &str, project_id: &str, environment: &str) {
    client
        .execute(
            "insert into events (id, project_id, type, environment, payload, event_timestamp_ms, \
             created_at) values ($1, $2, 'INITIAL_PURCHASE', $3, '{}', $4, $4)",
            &[&id, &project_id, &environment, &now()],
        )
        .await
        .expect("insert the event");
}

/// The stored event's object (`Event` is the map the builders read).
fn event() -> Map<String, Value> {
    json!({ "type": "INITIAL_PURCHASE" })
        .as_object()
        .cloned()
        .expect("an object")
}

#[tokio::test]
async fn a_paused_project_queues_no_scheduled_export_of_live_data() {
    let client = database().await;
    seed(&client).await;
    seed_job(&client, "job_paused_live", "proj_paused", "production").await;
    seed_job(&client, "job_paused_sandbox", "proj_paused", "sandbox").await;
    seed_job(&client, "job_pro_live", "proj_pro", "production").await;

    let mut client = client;
    assert!(
        fr_db::billing::project_paused(&client, "proj_paused", now())
            .await
            .expect("the pause query"),
        "the paused owner's project is paused"
    );
    assert!(
        !fr_db::billing::project_paused(&client, "proj_pro", now())
            .await
            .expect("the pause query"),
        "the Pro owner's project is not paused"
    );
    let queued = fr_db::data_exports::queue_due_exports_paused(&mut client, now())
        .await
        .expect("queue the due jobs");
    // The paused project's live job waits; its sandbox job and the Pro project's job run.
    assert_eq!(queued, 2);
    let runs: Vec<String> = client
        .query("select job_id from export_runs order by job_id", &[])
        .await
        .expect("read the runs")
        .iter()
        .map(|row| row.get("job_id"))
        .collect();
    assert_eq!(runs, ["job_paused_sandbox", "job_pro_live"]);
    // The paused job stays due, from the cursor it stopped at: once Pro starts, it runs.
    let due: Option<String> = client
        .query_opt(
            "select next_run_at from export_jobs where id = 'job_paused_live'",
            &[],
        )
        .await
        .expect("read the paused job")
        .map(|row| row.get("next_run_at"));
    assert!(
        due.is_some(),
        "next_run_at is unchanged, so the job is still due"
    );
}

#[tokio::test]
async fn a_paused_project_queues_no_integration_delivery() {
    let client = database().await;
    seed(&client).await;
    seed_integration(&client, "int_paused", "proj_paused").await;
    seed_integration(&client, "int_pro", "proj_pro").await;
    seed_event(&client, "evt_1", "proj_pro", "production").await;
    seed_event(&client, "evt_2", "proj_paused", "sandbox").await;
    let event = event();

    let paused = fr_api::webhook_delivery::integration_delivery::queue_deliveries(
        &client,
        &fr_api::webhook_delivery::integration_delivery::QueueInput {
            project_id: "proj_paused",
            event_id: "evt_1",
            event_type: "INITIAL_PURCHASE",
            environment: "production",
            app_id: None,
            event: &event,
            now: now(),
        },
    )
    .await
    .expect("the fan-out runs");
    assert_eq!(paused, 0);

    let pro = fr_api::webhook_delivery::integration_delivery::queue_deliveries(
        &client,
        &fr_api::webhook_delivery::integration_delivery::QueueInput {
            project_id: "proj_pro",
            event_id: "evt_1",
            event_type: "INITIAL_PURCHASE",
            environment: "production",
            app_id: None,
            event: &event,
            now: now(),
        },
    )
    .await
    .expect("the fan-out runs");
    assert_eq!(pro, 1);

    // A sandbox event still fans out while the account is paused (`pausedEvent` only holds
    // production events).
    let sandbox = fr_api::webhook_delivery::integration_delivery::queue_deliveries(
        &client,
        &fr_api::webhook_delivery::integration_delivery::QueueInput {
            project_id: "proj_paused",
            event_id: "evt_2",
            event_type: "INITIAL_PURCHASE",
            environment: "sandbox",
            app_id: None,
            event: &event,
            now: now(),
        },
    )
    .await
    .expect("the fan-out runs");
    assert_eq!(sandbox, 1);

    let queued: i64 = client
        .query_one("select count(*) as n from integration_deliveries", &[])
        .await
        .expect("count the deliveries")
        .get("n");
    assert_eq!(queued, 2);
}
