#![recursion_limit = "512"]

//! Scheduled data exports and the Intercom inbox app against a real database.
//!
//! It opens a temp SQLite file with the generated schema, seeds the projects, the auth principals
//! and one `intercom_inbox` connection, then calls the axum router with
//! `tower::ServiceExt::oneshot`. The bucket check's network is a fake [`HttpTransport`] that
//! records every request and answers from a script; the email files live in the database's
//! `archive_blobs` fallback, as they do for a self-hosted server without a bucket.
//!
//! What it proves, against `routes/v2/data-exports.ts` and `routes/support-apps.ts`:
//! - the column catalog, the list/detail envelopes and the exact `data_export` document (defaults,
//!   `config` with every key, `credentials` as `{configured, hint}`, `environment: null`);
//! - validation: unknown keys, a bad enum, a bad bucket, a missing `config`, a bad hour, an empty
//!   table list and a bad column are 400 `parameter_error` with the zod wording and path;
//! - 401 without a principal, 403 for a viewer and for a read-only key, 404 for another project's
//!   export;
//! - a manual run answers 201 with the run document, a second run is 409 `resource_locked_error`,
//!   and changing a job with an open run is 409 too; the run history pages newest first and an
//!   unknown cursor is 400;
//! - `actions/check` answers 200 `ok: true` for a reachable bucket (with a signed HEAD request),
//!   `ok: false` with the 403/404 hint otherwise, and a reachable answer for an email export;
//! - an email export needs member recipients (400 for an outsider), and its signed download link
//!   serves the kept file, refuses another key and an expired token;
//! - the Intercom canvas: valid signature, the support summary as Canvas Kit components, the
//!   "no customer" card, 401 for a missing or wrong signature, 404 when not connected, 400 for a
//!   body that is not JSON and 413 above 64 KB, and the connection's `last_delivered_at` set.

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use http::{Request, StatusCode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

use fr_api::AppState;
use fr_api::webhook_delivery::{ExportFuture, ExportTransport, HttpRequest, HttpResponse};

use fr_db::Executor;
use fr_db::archive::{ArchiveBlobs, DbArchiveStore};
use fr_db::connect;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW: &str = "2026-09-01T12:00:00Z";
const ENCRYPTION_KEY: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
const SEED: &str = include_str!("sqlite/imports_exports_seed.sql");

const ADMIN: &str = "fr_session=sess_admin";
const VIEWER: &str = "fr_session=sess_viewer";
const WRITE_KEY: &str = "Bearer sk_integrations_write_test";
const READ_KEY: &str = "Bearer sk_integrations_read_test";
const OTHER_KEY: &str = "Bearer sk_other_test";
const INTERCOM_SECRET: &str = "intercom-client-secret";

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn ms(value: DateTime<Utc>) -> i64 {
    value.timestamp_millis()
}

async fn call(
    router: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<&[u8]>,
) -> (StatusCode, http::HeaderMap, Vec<u8>) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
    }
    let body = match body {
        Some(body) => {
            request = request.header(http::header::CONTENT_TYPE, "application/json");
            Body::from(body.to_vec())
        }
        None => Body::empty(),
    };
    let response = router
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, headers, bytes)
}

async fn json_call(
    router: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let encoded = body.map(|body| serde_json::to_vec(body).unwrap());
    let (status, _, bytes) = call(
        router,
        method,
        path,
        cookie,
        authorization,
        encoded.as_deref(),
    )
    .await;
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{path}: not JSON ({error}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, value)
}

// ---- The fake bucket ------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum Answer {
    Status(u16, String),
}

#[derive(Debug, Default)]
struct FakeBucket {
    requests: Mutex<Vec<HttpRequest>>,
    answers: Mutex<Vec<Answer>>,
}

impl FakeBucket {
    fn new(answers: Vec<Answer>) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            answers: Mutex::new(answers),
        }
    }

    fn requests(&self) -> Vec<HttpRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl ExportTransport for FakeBucket {
    fn send<'a>(&'a self, request: HttpRequest) -> ExportFuture<'a> {
        self.requests.lock().unwrap().push(request);
        let answer = {
            let mut answers = self.answers.lock().unwrap();
            if answers.is_empty() {
                Answer::Status(200, String::new())
            } else {
                answers.remove(0)
            }
        };
        Box::pin(async move {
            match answer {
                Answer::Status(status, body) => Ok(HttpResponse {
                    status,
                    body,
                    ms: 1,
                }),
            }
        }) as ExportFuture<'a>
    }
}

// ---- Linking --------------------------------------------------------------------------------

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC key");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn file_token(run_id: &str, index: usize, expires_at_ms: i64, material: &str) -> String {
    let digest =
        Sha256::digest(format!("fullrevenue data export download v1|{material}").as_bytes());
    let message = format!("{run_id}.{index}.{}", expires_at_ms / 1000);
    let signature = BASE64
        .encode(hmac_sha256(&digest, message.as_bytes()))
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_owned();
    format!("{message}.{signature}")
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn scheduled_exports_and_the_intercom_canvas_match_the_typescript() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();
    let client = connect_ready(&url).await;
    // The integration scopes the export routes use, an enabled Intercom inbox connection with its
    // client secret, and one open support ticket for the canvas.
    client
        .batch_execute(
            r#"
insert into api_keys (id, project_id, name, hash, prefix, permissions) values
  ('key_intg_write', 'proj_mover', 'intg write', '3d00c57d0b6dd78a36c96d7c9da032fedf15e5bb79117f5415f6cf94199d2bef', 'sk_integ', '["project_configuration:integrations:read_write"]'),
  ('key_intg_read', 'proj_mover', 'intg read', '75f504bf2114b1dd930a631ac39ae6b03e2f5e78822e5cbffe731d8034e0b511', 'sk_intg', '["project_configuration:integrations:read"]'),
  ('key_other_test', 'proj_other', 'other', 'e3f9a8967bb609b715cb37ea2bdde04ed8b9f94a1111a166f900b625898bfecc', 'sk_other', '["*"]');

insert into integrations (id, project_id, kind, name, enabled, environment, settings, secrets, secret_hints, event_names, created_at, updated_at) values
  ('intg_intercom', 'proj_mover', 'intercom_inbox', 'Intercom inbox', true, 'both', '{}',
   'plain:eyJjbGllbnRfc2VjcmV0IjoiaW50ZXJjb20tY2xpZW50LXNlY3JldCJ9', '{}', '{}', '2026-01-08T00:00:00Z', '2026-01-08T00:00:00Z');

insert into support_tickets (id, project_id, app_id, customer_id, app_user_id, customer_email, description, status, emailed_to, emailed, created_at) values
  ('tkt_1', 'proj_mover', 'app_ios', 'cust_1', 'u1', 'ada@example.com', 'It broke.', 'open', null, false, '2026-08-01T00:00:00Z');
"#,
        )
        .await
        .expect("seed integrations");
    drop(client);

    let now = ts(NOW);
    let bucket = Arc::new(FakeBucket::new(vec![
        Answer::Status(200, String::new()),
        Answer::Status(403, "<Error><Code>AccessDenied</Code></Error>".to_owned()),
        Answer::Status(404, "<Error><Code>NoSuchBucket</Code></Error>".to_owned()),
    ]));
    let router = fr_api::router_with_state(
        AppState::with_clock(&url, now)
            .with_api_url(Some("http://api.test".to_owned()))
            .with_public_url(Some("http://api.test".to_owned()))
            .with_encryption_key(Some(ENCRYPTION_KEY.to_owned()))
            .with_export_transport(bucket.clone()),
    );
    let client = connect(&url).await.expect("second connection");
    let base = "/v2/projects/proj_mover/integrations/exports";

    // ---- The column catalog ------------------------------------------------------------------

    let (status, body) = json_call(
        &router,
        "GET",
        &format!("{base}/columns"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "list");
    assert_eq!(body["url"], format!("{base}/columns"));
    assert_eq!(body["next_page"], Value::Null);
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 6);
    assert_eq!(items[0]["object"], "data_export_table");
    assert_eq!(items[0]["table"], "transactions");
    assert_eq!(items[0]["columns"].as_array().unwrap().len(), 43);
    assert_eq!(
        items[0]["columns"][0],
        json!({ "name": "rc_original_app_user_id", "type": "string" })
    );
    assert_eq!(items[5]["table"], "virtual_currency");

    // No principal: the middleware's 401. A viewer may read but not write.
    let (status, body) = json_call(&router, "GET", base, None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["type"], "authentication_error");

    // ---- Create ------------------------------------------------------------------------------

    let create = json!({
        "destination": "s3",
        "config": {
            "bucket": "my-exports",
            "region": "eu-west-1",
            "prefix": "/daily/",
            "access_key_id": "AKIAEXAMPLE",
        },
        "credentials": { "secret_access_key": "super-secret-value" },
        "tables": ["transactions", "customers"],
        "columns": { "customers": ["updated_at", "country"] },
    });
    let (status, body) = json_call(&router, "POST", base, Some(VIEWER), None, Some(&create)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["type"], "authorization_error");

    let (status, body) =
        json_call(&router, "POST", base, None, Some(READ_KEY), Some(&create)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body["message"],
        "This API key is missing the permission(s): project_configuration:integrations:read_write."
    );

    let (status, body) = json_call(&router, "POST", base, Some(ADMIN), None, Some(&create)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let export_id = body["id"].as_str().unwrap().to_owned();
    assert!(export_id.starts_with("export_"), "{export_id}");
    assert_eq!(body["object"], "data_export");
    assert_eq!(body["project_id"], "proj_mover");
    assert_eq!(body["name"], "S3 export");
    assert_eq!(body["enabled"], true);
    assert_eq!(body["format"], "csv");
    assert_eq!(body["compression"], "gzip");
    assert_eq!(body["schedule"], "daily");
    assert_eq!(body["hour_utc"], 3);
    assert_eq!(body["weekday"], Value::Null);
    assert_eq!(body["interval_hours"], Value::Null);
    assert_eq!(body["mode"], "incremental");
    assert_eq!(body["split_files"], false);
    assert_eq!(body["tables"], json!(["transactions", "customers"]));
    assert_eq!(
        body["columns"],
        json!({ "customers": ["country", "updated_at"] })
    );
    assert_eq!(body["environment"], Value::Null);
    assert_eq!(body["next_run_at"], json!(ms(ts("2026-09-02T03:00:00Z"))));
    assert_eq!(body["last_run_at"], Value::Null);
    assert_eq!(body["consecutive_failures"], 0);
    assert_eq!(body["last_error"], Value::Null);
    assert_eq!(body["created_at"], json!(ms(now)));
    assert_eq!(body["updated_at"], json!(ms(now)));
    assert_eq!(body["config"]["bucket"], "my-exports");
    assert_eq!(body["config"]["region"], "eu-west-1");
    assert_eq!(body["config"]["prefix"], "/daily/");
    assert_eq!(body["config"]["endpoint"], Value::Null);
    assert_eq!(body["config"]["account_id"], Value::Null);
    assert_eq!(body["config"]["credential_type"], Value::Null);
    assert_eq!(body["config"]["recipients"], Value::Null);
    assert_eq!(body["config"]["subject_prefix"], Value::Null);
    assert_eq!(body["credentials"]["secret_access_key"]["configured"], true);
    assert_eq!(
        body["credentials"]["secret_access_key"]["hint"],
        fr_secrets::hint_of("secret_access_key", "super-secret-value")
    );
    assert!(
        !serde_json::to_string(&body)
            .unwrap()
            .contains("super-secret-value")
    );

    // ---- Validation --------------------------------------------------------------------------

    for (payload, message, param) in [
        (
            json!({ "destination": "s3", "config": {}, "nope": 1 }),
            "Unrecognized key(s) in object: 'nope'".to_owned(),
            None,
        ),
        (
            json!({ "destination": "ftp", "config": {} }),
            "destination: Invalid enum value. Expected 's3' | 'r2' | 'gcs' | 'azure' | 'email', received 'ftp'".to_owned(),
            Some("destination"),
        ),
        (
            json!({ "destination": "s3" }),
            "config: Required".to_owned(),
            Some("config"),
        ),
        (
            json!({ "destination": "s3", "config": { "bucket": "Bad_Bucket" }, "credentials": { "secret_access_key": "k" }, "tables": ["transactions"] }),
            "config.bucket: must be a valid bucket name (lower case letters, digits, dots, dashes)".to_owned(),
            Some("config.bucket"),
        ),
        (
            json!({ "destination": "s3", "config": {}, "hour_utc": 24 }),
            "hour_utc: Number must be less than or equal to 23".to_owned(),
            Some("hour_utc"),
        ),
        (
            json!({ "destination": "s3", "config": {}, "tables": [] }),
            "tables: Array must contain at least 1 element(s)".to_owned(),
            Some("tables"),
        ),
        (
            json!({ "destination": "s3", "config": {}, "columns": { "nope": [] } }),
            "columns.nope: there is no table nope. Tables: transactions, customers, subscriptions, events, paywall_events, virtual_currency.".to_owned(),
            Some("columns.nope"),
        ),
        (
            json!({ "destination": "s3", "config": {}, "interval_hours": 5 }),
            "interval_hours: must be one of 4, 6, 8, 12".to_owned(),
            Some("interval_hours"),
        ),
    ] {
        let (status, body) = json_call(&router, "POST", base, Some(ADMIN), None, Some(&payload)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload} {body}");
        assert_eq!(body["type"], "parameter_error");
        assert_eq!(body["message"], message, "{payload}");
        assert_eq!(body["param"], param.map_or(Value::Null, |p| json!(p)));
    }

    // A create whose endpoint is a private address is refused (Cloud) or allowed (self-hosted);
    // this server is self-hosted, so only the link-local metadata address is always refused.
    let (status, body) = json_call(
        &router,
        "POST",
        base,
        Some(ADMIN),
        None,
        Some(&json!({
            "destination": "s3",
            "config": { "bucket": "my-exports", "endpoint": "http://169.254.169.254/", "access_key_id": "AK", "region": "us-east-1" },
            "credentials": { "secret_access_key": "k" },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        "config.endpoint: points at an address the server must not call."
    );

    // ---- List, detail, 404s ------------------------------------------------------------------

    let (status, body) = json_call(&router, "GET", base, None, Some(WRITE_KEY), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["next_page"], Value::Null);

    let detail = format!("{base}/{export_id}");
    let (status, body) = json_call(&router, "GET", &detail, Some(VIEWER), None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], export_id);

    let (status, body) = json_call(
        &router,
        "GET",
        "/v2/projects/proj_mover/integrations/exports/export_missing",
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], "Data export not found.");

    let (status, body) = json_call(&router, "GET", &detail, None, Some(OTHER_KEY), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["message"], "Project not found.");

    // ---- Check -------------------------------------------------------------------------------

    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{detail}/actions/check"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "storage_check");
    assert_eq!(body["export_id"], export_id);
    assert_eq!(body["ok"], true);
    assert_eq!(
        body["message"],
        "FullRevenue can reach the bucket my-exports."
    );
    assert_eq!(body["checked_at"], json!(ms(now)));
    let sent = bucket.requests();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].method, "HEAD");
    assert_eq!(
        sent[0].url,
        "https://my-exports.s3.eu-west-1.amazonaws.com/"
    );
    let authorization = sent[0]
        .headers
        .iter()
        .find(|(name, _)| name == "authorization")
        .map(|(_, value)| value.as_str())
        .unwrap();
    assert!(
        authorization.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIAEXAMPLE/20260901/eu-west-1/s3/aws4_request"
        ),
        "{authorization}"
    );

    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{detail}/actions/check"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], false);
    assert_eq!(
        body["message"],
        "S3 answered HTTP 403 (AccessDenied). Check that the credentials can list and write to the bucket."
    );

    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{detail}/actions/check"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], false);
    assert_eq!(
        body["message"],
        "S3 answered HTTP 404 (NoSuchBucket). The bucket does not exist or is in another region."
    );

    // ---- Runs --------------------------------------------------------------------------------

    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{detail}/actions/run"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let run_id = body["id"].as_str().unwrap().to_owned();
    assert!(run_id.starts_with("exprun_"), "{run_id}");
    assert_eq!(body["object"], "data_export_run");
    assert_eq!(body["export_id"], export_id);
    assert_eq!(body["status"], "queued");
    assert_eq!(body["trigger"], "manual");
    assert_eq!(body["mode"], "incremental");
    assert_eq!(body["window_start"], Value::Null);
    assert_eq!(body["window_end"], json!(ms(now)));
    assert_eq!(body["attempts"], 0);
    assert_eq!(body["next_attempt_at"], json!(ms(now)));
    assert_eq!(body["files"], json!([]));
    assert_eq!(body["rows"], 0);
    assert_eq!(body["bytes"], 0);
    assert_eq!(body["error"], Value::Null);
    assert_eq!(body["started_at"], Value::Null);
    assert_eq!(body["finished_at"], Value::Null);
    assert_eq!(body["created_at"], json!(ms(now)));

    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{detail}/actions/run"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["type"], "resource_locked_error");
    assert_eq!(body["retryable"], true);
    assert_eq!(
        body["message"],
        "A run of this export is already queued or running."
    );

    let (status, body) = json_call(
        &router,
        "POST",
        &detail,
        Some(ADMIN),
        None,
        Some(&json!({ "name": "Renamed" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["message"],
        "A run of this export is queued or running. Change it after the run finishes."
    );

    // An older run, inserted directly, proves the paging order and the cursor check.
    client
        .execute(
            "insert into export_runs (id, job_id, status, trigger, mode, window_end, created_at) \
             values ('exprun_older', $1, 'succeeded', 'schedule', 'full', $2, $3)",
            &[
                &export_id,
                &ts("2026-08-31T03:00:00Z"),
                &ts("2026-08-31T03:00:01Z"),
            ],
        )
        .await
        .unwrap();

    let (status, body) = json_call(
        &router,
        "GET",
        &format!("{detail}/runs"),
        Some(VIEWER),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["url"], format!("{detail}/runs"));
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], run_id);
    assert_eq!(items[1]["id"], "exprun_older");
    assert_eq!(items[1]["status"], "succeeded");
    assert_eq!(items[1]["trigger"], "schedule");
    assert_eq!(items[1]["mode"], "full");

    let (status, body) = json_call(
        &router,
        "GET",
        &format!("{detail}/runs?limit=1"),
        Some(VIEWER),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        body["next_page"],
        format!("{detail}/runs?limit=1&starting_after={run_id}")
    );

    let (status, body) = json_call(
        &router,
        "GET",
        &format!("{detail}/runs?starting_after=exprun_nope"),
        Some(VIEWER),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        "starting_after does not match a run of this export."
    );

    // ---- Update, then an email export with its download --------------------------------------

    let (status, body) = json_call(
        &router,
        "POST",
        &detail,
        Some(ADMIN),
        None,
        Some(&json!({ "name": "S3 daily", "enabled": false, "hour_utc": 5 })),
    )
    .await;
    // Still locked by the queued run.
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // A separate job can be changed freely.
    let (status, body) = json_call(
        &router,
        "POST",
        base,
        Some(ADMIN),
        None,
        Some(&json!({
            "name": "Email me",
            "destination": "email",
            "config": { "recipients": ["admin@example.com"] },
            "schedule": "weekly",
            "weekday": 5,
            "mode": "full",
            "format": "csv",
            "tables": ["events"],
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let email_id = body["id"].as_str().unwrap().to_owned();
    assert_eq!(body["weekday"], 5);
    assert_eq!(body["next_run_at"], json!(ms(ts("2026-09-04T03:00:00Z"))));
    assert_eq!(body["credentials"], json!({}));
    assert_eq!(body["config"]["recipients"], json!(["admin@example.com"]));

    let email_detail = format!("{base}/{email_id}");
    let (status, body) = json_call(
        &router,
        "POST",
        &email_detail,
        Some(ADMIN),
        None,
        Some(&json!({ "name": "Email them", "enabled": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["name"], "Email them");
    assert_eq!(body["enabled"], false);
    // A paused job keeps its next scheduled time.
    assert_eq!(body["next_run_at"], json!(ms(ts("2026-09-04T03:00:00Z"))));

    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{email_detail}/actions/check"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(
        body["message"],
        "Email exports need no bucket: FullRevenue keeps the files and emails the links."
    );

    // An outsider cannot be a recipient; a member can.
    let (status, body) = json_call(
        &router,
        "POST",
        base,
        Some(ADMIN),
        None,
        Some(&json!({
            "destination": "email",
            "config": { "recipients": ["stranger@example.com"] },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        "config.recipients: stranger@example.com is not a member of this project. Invite them first."
    );

    // Leaving the email destination deletes the kept files; switching to it drops the old secret.
    let (status, body) = json_call(
        &router,
        "POST",
        base,
        Some(ADMIN),
        None,
        Some(&json!({
            "destination": "email",
            "config": { "recipients": ["admin@example.com"] },
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let switching = body["id"].as_str().unwrap().to_owned();
    let switching_detail = format!("{base}/{switching}");
    let (status, body) = json_call(
        &router,
        "POST",
        &switching_detail,
        Some(ADMIN),
        None,
        Some(&json!({ "destination": "s3", "config": { "bucket": "other-bucket", "access_key_id": "AK2" } })),
    )
    .await;
    // The old email secret was not set, so the S3 destination needs its own credentials.
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["message"],
        "credentials.secret_access_key: set the secret access key."
    );

    // ---- The signed download of a kept email file --------------------------------------------

    let (status, body) = json_call(
        &router,
        "POST",
        &format!("{email_detail}/actions/run"),
        Some(ADMIN),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let email_run = body["id"].as_str().unwrap().to_owned();
    let key = "2026-09-01/events_20260901T120000Z.csv.gz";
    client
        .execute(
            "update export_runs set status = 'succeeded', files = $1, rows = 1, bytes = 3, \
             finished_at = $2 where id = $3",
            &[
                &json!([{ "table": "events", "key": key, "rows": 1, "bytes": 3 }]),
                &ts("2026-09-01T12:01:00Z"),
                &email_run,
            ],
        )
        .await
        .unwrap();
    let file_key = format!("data-exports/proj_mover/{email_id}/{email_run}/{key}");
    let store = DbArchiveStore::new(&client);
    store
        .put(&file_key, b"a,b\r\n1,2\r\n")
        .await
        .expect("store the kept file");

    let token = file_token(
        &email_run,
        0,
        ms(now + chrono::Duration::days(7)),
        ENCRYPTION_KEY,
    );
    let (status, headers, bytes) = call(
        &router,
        "GET",
        &format!("/v2/data-exports/download/{token}"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "application/gzip");
    assert_eq!(
        headers["content-disposition"],
        "attachment; filename=\"events_20260901T120000Z.csv.gz\""
    );
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(bytes, b"a,b\r\n1,2\r\n");

    let wrong = file_token(&email_run, 0, ms(now + chrono::Duration::days(7)), "other");
    let (status, body) = json_call(
        &router,
        "GET",
        &format!("/v2/data-exports/download/{wrong}"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        body["message"],
        "This download link has expired or is not valid. Files of email exports are kept for 7 days."
    );

    let expired = file_token(
        &email_run,
        0,
        ms(now - chrono::Duration::seconds(1)),
        ENCRYPTION_KEY,
    );
    let (status, _) = json_call(
        &router,
        "GET",
        &format!("/v2/data-exports/download/{expired}"),
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ---- Delete ------------------------------------------------------------------------------

    let (status, body) = json_call(&router, "DELETE", &email_detail, Some(ADMIN), None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["object"], "data_export");
    assert_eq!(body["id"], email_id);
    assert_eq!(body["deleted_at"], json!(ms(now)));
    assert!(store.get(&file_key).await.unwrap().is_none());
    let (status, _) = json_call(&router, "GET", &email_detail, Some(ADMIN), None, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ---- The Intercom canvas -----------------------------------------------------------------

    let canvas = "/v1/support/intercom/proj_mover/canvas";
    let body = serde_json::to_vec(&json!({
        "contact": { "external_id": "u1", "email": "ada@example.com" }
    }))
    .unwrap();
    let signature = hex(&hmac_sha256(INTERCOM_SECRET.as_bytes(), &body));
    let (status, _, bytes) = call_with_signature(&router, canvas, &signature, &body).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let answer: Value = serde_json::from_slice(&bytes).unwrap();
    let components = &answer["canvas"]["content"]["components"];
    assert_eq!(components[0]["text"], "FullRevenue");
    let items = components[1]["items"].as_array().unwrap();
    assert_eq!(items[0]["field"], "Status");
    assert_eq!(items[0]["value"], "Active");
    assert_eq!(items[1]["value"], "pro");
    assert_eq!(items[2]["field"], "Plan");
    assert_eq!(items[2]["value"], "pro_monthly");
    assert_eq!(items[3]["value"], "app_store");
    let renews = items
        .iter()
        .find(|item| item["field"] == "Renews")
        .expect("Renews row");
    assert_eq!(renews["value"], "2026-10-01");
    let spent = items
        .iter()
        .find(|item| item["field"] == "Total spent")
        .expect("Total spent row");
    assert_eq!(spent["value"], "$9.99");
    let since = items
        .iter()
        .find(|item| item["field"] == "Customer since")
        .expect("Customer since row");
    assert_eq!(since["value"], "2026-01-03");
    let tickets = items
        .iter()
        .find(|item| item["field"] == "Open tickets")
        .expect("Open tickets row");
    assert_eq!(tickets["value"], "1");
    assert_eq!(components[3]["label"], "Open in FullRevenue");
    assert_eq!(
        components[3]["action"]["url"],
        "http://api.test/projects/proj_mover/customers/u1"
    );
    let delivered: Option<DateTime<Utc>> = client
        .query_one(
            "select last_delivered_at from integrations where id = 'intg_intercom'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(delivered, Some(now));

    // A contact found by email only.
    let body = serde_json::to_vec(&json!({ "contact": { "email": "ada@example.com" } })).unwrap();
    let signature = hex(&hmac_sha256(INTERCOM_SECRET.as_bytes(), &body));
    let (status, _, bytes) = call_with_signature(&router, canvas, &signature, &body).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let answer: Value = serde_json::from_slice(&bytes).unwrap();
    let items = answer["canvas"]["content"]["components"][1]["items"]
        .as_array()
        .unwrap();
    let id = items
        .iter()
        .find(|item| item["field"] == "App user ID")
        .expect("App user ID row");
    assert_eq!(id["value"], "u1");

    // No customer: the "no customer" card.
    let body = serde_json::to_vec(&json!({ "contact": { "external_id": "nobody" } })).unwrap();
    let signature = hex(&hmac_sha256(INTERCOM_SECRET.as_bytes(), &body));
    let (status, _, bytes) = call_with_signature(&router, canvas, &signature, &body).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    let answer: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        answer["canvas"]["content"]["components"][1]["text"],
        "No customer with nobody in FullRevenue."
    );

    // 401 missing and wrong signatures, 400 a body that is not JSON, 404 another project.
    let body = br#"{"contact":{}}"#.to_vec();
    let (status, _, bytes) = call_with_signature(&router, canvas, "", &body).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["error"],
        "Missing signature."
    );
    let (status, _, bytes) = call_with_signature(&router, canvas, &"0".repeat(64), &body).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["error"],
        "The signature is not valid."
    );
    let body = b"not json".to_vec();
    let signature = hex(&hmac_sha256(INTERCOM_SECRET.as_bytes(), &body));
    let (status, _, bytes) = call_with_signature(&router, canvas, &signature, &body).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["error"],
        "The body is not JSON."
    );
    let body = b"{}".to_vec();
    let signature = hex(&hmac_sha256(INTERCOM_SECRET.as_bytes(), &body));
    let (status, _, bytes) = call_with_signature(
        &router,
        "/v1/support/intercom/proj_other/canvas",
        &signature,
        &body,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["error"],
        "Intercom is not connected to this project."
    );
    let big = vec![b' '; 64_001];
    let signature = hex(&hmac_sha256(INTERCOM_SECRET.as_bytes(), &big));
    let (status, _, bytes) = call_with_signature(&router, canvas, &signature, &big).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap()["error"],
        "The request is too large."
    );

    drop(client);
}

async fn call_with_signature(
    router: &Router,
    path: &str,
    signature: &str,
    body: &[u8],
) -> (StatusCode, http::HeaderMap, Vec<u8>) {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header(http::header::CONTENT_TYPE, "application/json");
    if !signature.is_empty() {
        request = request.header("x-body-signature", signature);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::from(body.to_vec())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, headers, bytes)
}
