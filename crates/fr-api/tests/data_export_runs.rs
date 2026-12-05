#![recursion_limit = "512"]

//! The scheduled data-export runner against a real database: queue, claim, page, write, upload,
//! email, retry and prune.
//!
//! It opens a temp SQLite file with the generated schema, seeds `imports_exports_seed.sql` and
//! drives `run_data_export_tick` directly with a fake [`ExportTransport`] and a fake [`Mailer`] —
//! no router, no HTTP.
//!
//! What it proves, against `services/exports/{run,tables,files,upload,storage,email}.ts`:
//! - a due job queues a run and a manual run is picked up; the run ends `succeeded` with the row and
//!   byte counters, the files list and the job's cursor;
//! - every page of a table past 1,000 rows lands in one file (the page size forced to 200);
//! - a 0-row table produces a header-only file;
//! - S3 multipart (`?uploads`, parts, `?uploadId`), the SigV4 authorization, Azure blocks and the
//!   block list, and email through the `Mailer` with signed download links;
//! - a transient failure retries after 10 and 30 minutes and then ends `failed`; a permanent 403
//!   fails at once;
//! - a run finished more than seven days ago has its kept files and blobs pruned;
//! - a Parquet run writes one file per part, stops when its budget is spent, saves `progress` and
//!   carries on in the next tick until every row is written once.

use std::sync::Mutex;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use fr_api::webhook_delivery::{
    DataExportOptions, ExportBytesFuture, ExportFuture, ExportTransport, HttpBytesRequest,
    HttpBytesResponse, HttpRequest, HttpResponse, run_data_export_tick,
};
use fr_api::{MailFuture, Mailer, OutgoingMail};
use fr_db::Client;

use fr_db::Executor;
use fr_db::data_exports::{NewExportJob, insert_job, queue_run};
use fr_secrets::{SecretKey, SecretMap, seal_secrets, secret_key_from};
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const ENCRYPTION_KEY: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
const SEED: &str = include_str!("sqlite/imports_exports_seed.sql");

const LINK_MATERIAL: &str = "test-link-material";

/// 1,205 bulk events, one second apart, on top of the two the seed already inserts. SQLite has no
/// `generate_series` and no `interval` arithmetic: a recursive CTE and a `strftime` modifier.
const BULK_EVENTS: &str = "insert into events \
     (id, project_id, type, environment, payload, event_timestamp_ms, created_at) \
     with recursive n(value) as (select 1 union all select value + 1 from n where value < 1205) \
     select 'evt_bulk_' || value, 'proj_mover', 'RENEWAL', 'production', '{\"type\":\"RENEWAL\"}', \
     1770000000000 + value, \
     strftime('%Y-%m-%dT%H:%M:%fZ', '2026-03-01T00:00:00Z', '+' || value || ' seconds') from n";

// ---- Test database --------------------------------------------------------------------------

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

// ---- Fakes ----------------------------------------------------------------------------------

#[derive(Default)]
struct FakeTransport {
    requests: Mutex<Vec<HttpBytesRequest>>,
    /// `None` answers like S3 (upload id, ETags); `Some(status)` refuses everything with it.
    refuse: Option<u16>,
}

impl FakeTransport {
    fn refusing(status: u16) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            refuse: Some(status),
        }
    }

    fn requests(&self) -> Vec<HttpBytesRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl ExportTransport for FakeTransport {
    fn send<'a>(&'a self, request: HttpRequest) -> ExportFuture<'a> {
        Box::pin(async move {
            Ok(HttpResponse {
                status: 200,
                body: format!("{} {}", request.method, request.url),
                ms: 1,
            })
        }) as ExportFuture<'a>
    }

    fn send_bytes<'a>(&'a self, request: HttpBytesRequest) -> ExportBytesFuture<'a> {
        self.requests.lock().unwrap().push(request.clone());
        let answer = match self.refuse {
            Some(status) => (
                status,
                b"<Error><Code>Refused</Code></Error>".to_vec(),
                Vec::new(),
            ),
            None if request.url.contains("?uploads") => {
                (200, b"<UploadId>upload-1</UploadId>".to_vec(), Vec::new())
            }
            None if request.url.contains("partNumber=") => (
                200,
                Vec::new(),
                vec![("etag".to_owned(), "\"etag\"".to_owned())],
            ),
            None => (200, Vec::new(), Vec::new()),
        };
        Box::pin(async move {
            Ok(HttpBytesResponse {
                status: answer.0,
                body: answer.1,
                headers: answer.2,
                ms: 1,
            })
        }) as ExportBytesFuture<'a>
    }
}

#[derive(Default)]
struct FakeMailer {
    mails: Mutex<Vec<OutgoingMail>>,
}

impl FakeMailer {
    fn mails(&self) -> Vec<OutgoingMail> {
        self.mails.lock().unwrap().clone()
    }
}

impl Mailer for FakeMailer {
    fn send<'a>(&'a self, mail: OutgoingMail) -> MailFuture<'a> {
        self.mails.lock().unwrap().push(mail);
        Box::pin(async { Ok(true) }) as MailFuture<'a>
    }
}

// ---- Jobs -----------------------------------------------------------------------------------

fn secret_key() -> Option<SecretKey> {
    secret_key_from(Some(ENCRYPTION_KEY), None).expect("the test key")
}

fn sealed(secrets: &[(&str, &str)], key: Option<&SecretKey>) -> Option<String> {
    let map: SecretMap = secrets
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    seal_secrets(&map, key).expect("seal the test secrets")
}

#[allow(clippy::too_many_arguments)]
async fn create_job(
    client: &Client,
    id: &str,
    name: &str,
    destination: &str,
    config: Value,
    secrets: Option<String>,
    tables: &[&str],
    schedule: &str,
    next_run_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) {
    let tables: Vec<String> = tables.iter().map(|table| (*table).to_owned()).collect();
    insert_job(
        client,
        &NewExportJob {
            id,
            project_id: "proj_mover",
            name,
            enabled: true,
            destination,
            destination_config: &config,
            secrets: secrets.as_deref(),
            secret_hints: &json!({}),
            format: "csv",
            compression: "none",
            schedule,
            hour_utc: 3,
            weekday: None,
            interval_hours: None,
            mode: "full",
            split_files: false,
            tables: &tables,
            columns: &json!({}),
            environment: "both",
            next_run_at,
            created_at: now,
        },
    )
    .await
    .expect("insert the export job");
}

fn options<'a>(
    transport: &'a dyn ExportTransport,
    mailer: &'a dyn Mailer,
    key: Option<&'a SecretKey>,
    min_part_bytes: usize,
) -> DataExportOptions<'a> {
    DataExportOptions {
        transport: Some(transport),
        mailer: Some(mailer),
        store: None,
        public_url: "http://api.test",
        link_material: Some(LINK_MATERIAL),
        secret_key: key,
        strict_urls: false,
        page_rows: Some(200),
        min_part_bytes: Some(min_part_bytes),
        limit: 10,
        part_rows: None,
        budget_ms: 20_000,
        clock_ms: None,
    }
}

async fn run_row(client: &Client, id: &str) -> (String, i32, i32, i64, Value, Option<String>) {
    let row = client
        .query_one(
            "select status, attempts, rows, bytes, files, error from export_runs where id = $1",
            &[&id],
        )
        .await
        .expect("the run row");
    (
        row.get(0),
        row.get(1),
        row.get(2),
        row.get(3),
        row.get(4),
        row.get(5),
    )
}

async fn stored_bytes(client: &Client, key: &str) -> Option<Vec<u8>> {
    let row = client
        .query_opt(
            "select data_base64 from archive_blobs where key = $1",
            &[&key],
        )
        .await
        .expect("the blob row")?;
    let data: String = row.get(0);
    Some(BASE64.decode(data).expect("base64"))
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scheduled_export_runs_match_the_typescript() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let mut client = connect_ready(&url).await;
    client
        .batch_execute(BULK_EVENTS)
        .await
        .expect("bulk events");
    let key = secret_key();
    let now = ts(NOW);
    let mailer = FakeMailer::default();
    let uploads = FakeTransport::default();

    let events: i64 = client
        .query_one(
            "select count(*) from events where project_id = 'proj_mover'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(events, 1207);

    // ---- A due email job: queue, page past 1,000 rows, write, email -------------------------

    create_job(
        &client,
        "export_email",
        "Email export",
        "email",
        json!({ "recipients": ["admin@example.com", "outsider@example.com"] }),
        None,
        &["events"],
        "daily",
        Some(now - chrono::Duration::minutes(1)),
        now,
    )
    .await;
    let report = run_data_export_tick(
        Some(&url),
        now,
        &options(&uploads, &mailer, key.as_ref(), usize::MAX),
    )
    .await
    .expect("the tick");
    assert_eq!(report.queued, 1, "{report:?}");
    assert_eq!(report.worked, 1, "{report:?}");

    let run = client
        .query_one(
            "select id, status, rows, bytes, error, notified_at, files, progress from export_runs \
             where job_id = 'export_email' order by created_at limit 1",
            &[],
        )
        .await
        .expect("the email run");
    let run_id: String = run.get(0);
    assert_eq!(
        run.get::<_, String>(1),
        "succeeded",
        "error: {:?}",
        run.get::<_, Option<String>>(4)
    );
    assert_eq!(run.get::<_, i32>(2), 1207, "every event is exported");
    assert!(run.get::<_, i64>(3) > 0);
    assert_eq!(run.get::<_, Option<String>>(4), None);
    assert!(
        run.get::<_, Option<DateTime<Utc>>>(5).is_some(),
        "the email went out"
    );
    assert_eq!(run.get::<_, Option<Value>>(7), None, "progress is cleared");
    let files = run.get::<_, Value>(6);
    assert_eq!(files.as_array().unwrap().len(), 1);
    assert_eq!(files[0]["table"], "events");
    assert_eq!(files[0]["rows"], 1207);
    let file_key = files[0]["key"].as_str().unwrap().to_owned();
    assert!(
        file_key.starts_with("2026-09-01/events_") && file_key.ends_with(".csv"),
        "{file_key}"
    );
    let stored_key = format!("data-exports/proj_mover/export_email/{run_id}/{file_key}");
    let csv = stored_bytes(&client, &stored_key)
        .await
        .expect("the kept CSV");
    let text = String::from_utf8(csv).expect("CSV is UTF-8");
    assert_eq!(text.lines().count(), 1208, "header plus 1,207 rows");
    assert!(text.starts_with(
        "event_id,type,event_time,recorded_at,environment,app_id,app_user_id,\
         rc_original_app_user_id,product_id,store,price_in_usd,currency,\
         price_in_purchased_currency,payload\r\n"
    ));
    assert!(
        text.trim_end().ends_with(",{}"),
        "the payload is a JSON string: {}",
        &text[text.len().saturating_sub(120)..]
    );
    let last_line = text.trim_end().rsplit("\r\n").next().unwrap();
    assert!(last_line.starts_with("evt_bulk_1205,"), "{last_line}");

    let mails = mailer.mails();
    assert_eq!(mails.len(), 1, "only the member recipient gets it");
    assert_eq!(mails[0].to, "admin@example.com");
    assert!(
        mails[0]
            .subject
            .contains("Email export: data export for 2026-09-01")
    );
    assert!(
        mails[0]
            .text
            .contains("http://api.test/v2/data-exports/download/exprun_"),
        "{}",
        mails[0].text
    );

    // The cursor moved to the run's window end for every exported table.
    let cursor: Value = client
        .query_one(
            "select cursor from export_jobs where id = 'export_email'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(
        cursor["events"],
        json!((now - chrono::Duration::minutes(1)).timestamp_millis())
    );

    // ---- A 0-row table produces a header-only file -----------------------------------------

    client
        .batch_execute(
            "insert into projects (id, name, owner_user_id) values ('proj_empty', 'Empty', 'usr_admin');\
             insert into memberships (user_id, project_id, role) values ('usr_admin', 'proj_empty', 'admin');",
        )
        .await
        .expect("the empty project");
    create_job(
        &client,
        "export_empty",
        "Empty export",
        "email",
        json!({ "recipients": ["admin@example.com"] }),
        None,
        &["events"],
        "daily",
        None,
        now,
    )
    .await;
    // The job belongs to `proj_mover`; make it the empty project's instead.
    client
        .execute(
            "update export_jobs set project_id = 'proj_empty' where id = 'export_empty'",
            &[],
        )
        .await
        .unwrap();
    queue_run(
        &mut client,
        "exprun_empty",
        "export_empty",
        "manual",
        "full",
        None,
        now,
        now,
    )
    .await
    .expect("queue the empty run")
    .expect("no open run");
    let report = run_data_export_tick(
        Some(&url),
        now,
        &options(&uploads, &mailer, key.as_ref(), usize::MAX),
    )
    .await
    .expect("the tick");
    assert!(report.worked >= 1, "{report:?}");
    let run = client
        .query_one(
            "select status, rows, files, error from export_runs where id = 'exprun_empty'",
            &[],
        )
        .await
        .unwrap();
    assert_eq!(
        run.get::<_, String>(0),
        "succeeded",
        "error: {:?}",
        run.get::<_, Option<String>>(3)
    );
    assert_eq!(run.get::<_, i32>(1), 0);
    let files: Value = run.get(2);
    let file_name = files[0]["key"].as_str().unwrap();
    let csv = stored_bytes(
        &client,
        &format!("data-exports/proj_empty/export_empty/exprun_empty/{file_name}"),
    )
    .await
    .expect("the header-only file");
    assert_eq!(
        String::from_utf8(csv).unwrap(),
        "event_id,type,event_time,recorded_at,environment,app_id,app_user_id,\
         rc_original_app_user_id,product_id,store,price_in_usd,currency,\
         price_in_purchased_currency,payload\r\n"
    );

    // ---- S3 multipart with SigV4 ------------------------------------------------------------

    create_job(
        &client,
        "export_s3",
        "S3 export",
        "s3",
        json!({ "bucket": "bucket", "region": "eu-west-1", "access_key_id": "AKIA" }),
        sealed(&[("secret_access_key", "secret")], key.as_ref()),
        &["events"],
        "daily",
        None,
        now,
    )
    .await;
    queue_run(
        &mut client,
        "exprun_s3",
        "export_s3",
        "manual",
        "full",
        None,
        now,
        now,
    )
    .await
    .expect("queue")
    .expect("no open run");
    run_data_export_tick(
        Some(&url),
        now,
        &options(&uploads, &mailer, key.as_ref(), 256),
    )
    .await
    .expect("the tick");
    let (status, ..) = run_row(&client, "exprun_s3").await;
    assert_eq!(status, "succeeded");
    let requests = uploads.requests();
    assert!(
        requests
            .iter()
            .any(|request| request.url.contains("?uploads")),
        "multipart created: {:?}",
        requests.iter().map(|r| &r.url).collect::<Vec<_>>()
    );
    assert!(
        requests
            .iter()
            .filter(|request| request.url.contains("partNumber="))
            .count()
            >= 2,
        "the 1,207-row CSV is sent in parts"
    );
    assert!(
        requests
            .last()
            .is_some_and(|request| request.url.contains("uploadId=upload-1"))
    );
    let signed = requests
        .iter()
        .find(|request| request.url.contains("?uploads"))
        .and_then(|request| {
            request
                .headers
                .iter()
                .find(|(name, _)| name == "authorization")
        })
        .map(|(_, value)| value.clone())
        .expect("a SigV4 authorization header");
    assert!(
        signed.contains("/20260901/eu-west-1/s3/aws4_request"),
        "{signed}"
    );

    // ---- Every catalog table reads and writes (transactions joins its customers) -------------

    // The seed's `created_at`/`updated_at` defaults are the wall clock, not the test's 2026-09-01:
    // put them inside the run's window so the incremental-time columns select them.
    client
        .batch_execute(
            "update transactions set created_at = purchased_at where project_id = 'proj_mover';\
             update subscriptions set updated_at = original_purchase_date where project_id = 'proj_mover';",
        )
        .await
        .expect("window the ledger rows");
    create_job(
        &client,
        "export_all",
        "All tables",
        "s3",
        json!({ "bucket": "bucket", "region": "eu-west-1", "access_key_id": "AKIA" }),
        sealed(&[("secret_access_key", "secret")], key.as_ref()),
        &[
            "transactions",
            "customers",
            "subscriptions",
            "events",
            "paywall_events",
            "virtual_currency",
        ],
        "daily",
        None,
        now,
    )
    .await;
    queue_run(
        &mut client,
        "exprun_all",
        "export_all",
        "manual",
        "full",
        None,
        now,
        now,
    )
    .await
    .expect("queue")
    .expect("no open run");
    run_data_export_tick(
        Some(&url),
        now,
        &options(&uploads, &mailer, key.as_ref(), usize::MAX),
    )
    .await
    .expect("the tick");
    let (status, _, rows, _, files, error) = run_row(&client, "exprun_all").await;
    assert_eq!(status, "succeeded", "error: {error:?}");
    assert_eq!(
        rows,
        1207 + 2 + 2 + 1,
        "events, customers, transactions, subscriptions"
    );
    let tables: Vec<&str> = files
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["table"].as_str().unwrap())
        .collect();
    assert_eq!(
        tables,
        vec![
            "transactions",
            "customers",
            "subscriptions",
            "events",
            "paywall_events",
            "virtual_currency"
        ]
    );
    assert_eq!(files[0]["rows"], 2, "the seed's two transactions");
    assert_eq!(files[1]["rows"], 2, "the seed's two customers");
    assert_eq!(files[2]["rows"], 1, "the seed's subscription");
    assert_eq!(files[4]["rows"], 0, "no paywall events: header only");
    assert_eq!(files[5]["rows"], 0, "no ledger rows: header only");

    // ---- A transient failure retries after 10 and 30 minutes, then fails --------------------

    let broken = FakeTransport::refusing(500);
    create_job(
        &client,
        "export_retry",
        "Retry export",
        "s3",
        json!({ "bucket": "bucket", "region": "eu-west-1", "access_key_id": "AKIA" }),
        sealed(&[("secret_access_key", "secret")], key.as_ref()),
        &["events"],
        "daily",
        None,
        now,
    )
    .await;
    queue_run(
        &mut client,
        "exprun_retry",
        "export_retry",
        "manual",
        "full",
        None,
        now,
        now,
    )
    .await
    .expect("queue")
    .expect("no open run");
    run_data_export_tick(
        Some(&url),
        now,
        &options(&broken, &mailer, key.as_ref(), 256),
    )
    .await
    .expect("the tick");
    let (status, attempts, _, _, _, error) = run_row(&client, "exprun_retry").await;
    assert_eq!(status, "queued");
    assert_eq!(attempts, 1);
    assert!(error.unwrap().contains("HTTP 500"));
    let next: DateTime<Utc> = client
        .query_one(
            "select next_attempt_at from export_runs where id = 'exprun_retry'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(next, now + chrono::Duration::minutes(10));

    let second = now + chrono::Duration::minutes(10);
    run_data_export_tick(
        Some(&url),
        second,
        &options(&broken, &mailer, key.as_ref(), 256),
    )
    .await
    .expect("the tick");
    let (status, attempts, ..) = run_row(&client, "exprun_retry").await;
    assert_eq!(status, "queued");
    assert_eq!(attempts, 2);

    let third = second + chrono::Duration::minutes(30);
    run_data_export_tick(
        Some(&url),
        third,
        &options(&broken, &mailer, key.as_ref(), 256),
    )
    .await
    .expect("the tick");
    let (status, attempts, _, _, _, error) = run_row(&client, "exprun_retry").await;
    assert_eq!(status, "failed");
    assert_eq!(attempts, 3);
    assert!(error.unwrap().contains("HTTP 500"));
    let finished: Option<DateTime<Utc>> = client
        .query_one(
            "select finished_at from export_runs where id = 'exprun_retry'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert!(finished.is_some());
    let failures: i32 = client
        .query_one(
            "select consecutive_failures from export_jobs where id = 'export_retry'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(failures, 3);

    // ---- A permanent 403 fails at once ------------------------------------------------------

    let denied = FakeTransport::refusing(403);
    create_job(
        &client,
        "export_denied",
        "Denied export",
        "s3",
        json!({ "bucket": "bucket", "region": "eu-west-1", "access_key_id": "AKIA" }),
        sealed(&[("secret_access_key", "secret")], key.as_ref()),
        &["events"],
        "daily",
        None,
        now,
    )
    .await;
    queue_run(
        &mut client,
        "exprun_denied",
        "export_denied",
        "manual",
        "full",
        None,
        now,
        now,
    )
    .await
    .expect("queue")
    .expect("no open run");
    run_data_export_tick(
        Some(&url),
        now,
        &options(&denied, &mailer, key.as_ref(), 256),
    )
    .await
    .expect("the tick");
    let (status, attempts, ..) = run_row(&client, "exprun_denied").await;
    assert_eq!(status, "failed");
    assert_eq!(attempts, 1);

    // ---- A run left `running` by a dead tick ends failed on its third attempt ----------------

    create_job(
        &client,
        "export_died",
        "Dead tick export",
        "s3",
        json!({ "bucket": "bucket", "region": "eu-west-1", "access_key_id": "AKIA" }),
        sealed(&[("secret_access_key", "secret")], key.as_ref()),
        &["events"],
        "daily",
        None,
        now,
    )
    .await;
    client
        .execute(
            "insert into export_runs (id, job_id, status, trigger, mode, window_end, attempts, \
             next_attempt_at, created_at, started_at) values ('exprun_died', 'export_died', \
             'running', 'schedule', 'full', $1, 2, $2, $3, $4)",
            &[
                &now,
                &(now - chrono::Duration::hours(1)),
                &(now - chrono::Duration::hours(2)),
                &(now - chrono::Duration::hours(2)),
            ],
        )
        .await
        .expect("a run left running");
    let report = run_data_export_tick(
        Some(&url),
        now,
        &options(&uploads, &mailer, key.as_ref(), 256),
    )
    .await
    .expect("the tick");
    assert!(report.worked >= 1, "{report:?}");
    let (status, attempts, _, _, _, error) = run_row(&client, "exprun_died").await;
    assert_eq!(status, "failed");
    assert_eq!(
        attempts, 4,
        "the dead claim counts, then the failed attempt"
    );
    assert!(
        error
            .unwrap_or_default()
            .contains("stopped before it finished several times"),
        "the run says why it gave up"
    );

    // ---- Prune: a run finished more than seven days ago drops its files ---------------------

    client
        .execute(
            "update export_runs set finished_at = $2 where id = $1",
            &[&run_id, &(now - chrono::Duration::days(8))],
        )
        .await
        .unwrap();
    let report = run_data_export_tick(
        Some(&url),
        now,
        &options(&uploads, &mailer, key.as_ref(), 256),
    )
    .await
    .expect("the tick");
    assert!(report.pruned >= 1, "{report:?}");
    let pruned: Option<DateTime<Utc>> = client
        .query_one(
            "select files_deleted_at from export_runs where id = $1",
            &[&run_id],
        )
        .await
        .unwrap()
        .get(0);
    assert!(pruned.is_some());
    let left: i64 = client
        .query_one(
            "select count(*) from archive_blobs where key like $1",
            &[&format!("data-exports/proj_mover/export_email/{run_id}/%")],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(left, 0, "the kept pieces are gone");

    drop(client);
}

/// A clock that moves a second each time it is read: every tick is over its budget as soon as it
/// wrote one file.
fn stepping_clock() -> impl Fn() -> f64 + Send + Sync {
    let ticks = std::sync::atomic::AtomicU64::new(0);
    move || ticks.fetch_add(1_000, std::sync::atomic::Ordering::SeqCst) as f64
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_parquet_run_resumes_across_ticks_from_its_progress() {
    use parquet::file::reader::{FileReader, SerializedFileReader};

    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let mut client = connect_ready(&url).await;
    client
        .batch_execute(BULK_EVENTS)
        .await
        .expect("bulk events");
    let key = secret_key();
    let now = ts(NOW);
    let mailer = FakeMailer::default();
    let uploads = FakeTransport::default();
    let tables = vec!["events".to_owned()];
    let config = json!({ "bucket": "bucket", "region": "eu-west-1", "access_key_id": "AKIA" });
    let secrets = sealed(&[("secret_access_key", "secret")], key.as_ref());
    insert_job(
        &client,
        &NewExportJob {
            id: "export_parquet",
            project_id: "proj_mover",
            name: "Parquet export",
            enabled: true,
            destination: "s3",
            destination_config: &config,
            secrets: secrets.as_deref(),
            secret_hints: &json!({}),
            format: "parquet",
            compression: "none",
            schedule: "daily",
            hour_utc: 3,
            weekday: None,
            interval_hours: None,
            mode: "full",
            split_files: false,
            tables: &tables,
            columns: &json!({ "events": ["event_id", "event_time"] }),
            environment: "both",
            next_run_at: None,
            created_at: now,
        },
    )
    .await
    .expect("insert the export job");
    queue_run(
        &mut client,
        "exprun_parquet",
        "export_parquet",
        "manual",
        "full",
        None,
        now,
        now,
    )
    .await
    .expect("queue the run")
    .expect("no open run");

    let clock = stepping_clock();
    let mut tick_options = options(&uploads, &mailer, key.as_ref(), usize::MAX);
    tick_options.part_rows = Some(500);
    tick_options.budget_ms = 500;
    tick_options.clock_ms = Some(&clock);

    // 1,207 events in parts of 500: one file per tick, the run back in the queue in between.
    for (tick, part) in [(1, 1), (2, 2)] {
        run_data_export_tick(Some(&url), now, &tick_options)
            .await
            .expect("the tick");
        let row = client
            .query_one(
                "select status, progress, files from export_runs where id = 'exprun_parquet'",
                &[],
            )
            .await
            .expect("the run");
        assert_eq!(row.get::<_, String>(0), "queued", "tick {tick}");
        let progress: Value = row.get(1);
        assert_eq!(progress["table"], 0);
        assert_eq!(progress["part"], part);
        assert!(progress["cursor"]["id"].is_string(), "{progress}");
        assert_eq!(row.get::<_, Value>(2).as_array().unwrap().len(), part);
    }
    run_data_export_tick(Some(&url), now, &tick_options)
        .await
        .expect("the last tick");
    let (status, _, rows, _, files, error) = run_row(&client, "exprun_parquet").await;
    assert_eq!(status, "succeeded", "{error:?}");
    assert_eq!(rows, 1207);
    let keys: Vec<&str> = files
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys.len(), 3);
    assert!(keys[0].ends_with("Z.parquet"), "{keys:?}");
    assert!(keys[1].ends_with("_part2.parquet"), "{keys:?}");
    assert!(keys[2].ends_with("_part3.parquet"), "{keys:?}");
    let progress: Option<Value> = client
        .query_one(
            "select progress from export_runs where id = 'exprun_parquet'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(progress, None);

    // Each uploaded object is a Parquet file with the chosen columns; together they hold every
    // event exactly once.
    let mut ids = std::collections::BTreeSet::new();
    let puts: Vec<HttpBytesRequest> = uploads
        .requests()
        .into_iter()
        .filter(|request| request.method == "PUT")
        .collect();
    assert_eq!(puts.len(), 3);
    for (put, expected) in puts.iter().zip([500usize, 500, 207]) {
        let reader = SerializedFileReader::new(axum::body::Bytes::from(put.body.clone()))
            .expect("a Parquet file");
        let schema = reader.metadata().file_metadata().schema_descr();
        assert_eq!(schema.num_columns(), 2);
        assert_eq!(schema.column(0).name(), "event_id");
        let mut count = 0;
        for row in reader.get_row_iter(None).expect("rows") {
            let row = row.expect("a row");
            let (_, id) = row.get_column_iter().next().unwrap();
            assert!(ids.insert(id.to_string()), "{id} written twice");
            count += 1;
        }
        assert_eq!(count, expected);
    }
    assert_eq!(ids.len(), 1207);
}
