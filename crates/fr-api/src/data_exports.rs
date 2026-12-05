//! Scheduled data exports: CSV files of transactions, customers, subscriptions, events, paywall
//! events and the virtual-currency ledger, written on a schedule to Amazon S3, Cloudflare R2,
//! Google Cloud Storage or Azure Blob Storage, or emailed to the project's members.
//!
//! Sources, ported literally: `apps/server/src/routes/v2/data-exports.ts` (the routes, the zod
//! schemas, `exportShape`, `runShape`, `checkDestination`, `normalizeColumns`),
//! `apps/server/src/routes/data-export-download.ts` (the signed email download),
//! `apps/server/src/services/exports/{tables,run,storage,sigv4,azure,email}.ts` (the catalog,
//! `nextRunAt`, the bucket URLs and signing, the email token).
//!
//! Wire rules kept exactly:
//! - `GET …/integrations/exports/columns` is the table catalog before `{export_id}`, so `columns`
//!   is never read as an id;
//! - `credentials` (`secret_access_key`, `service_account_json`, `connection_string`) are sealed
//!   and come back only as `{ configured, hint }`;
//! - `config` comes back with every key (absent ones null), and a create drops null and empty
//!   values before storing;
//! - `columns` maps a table to the columns to write, in catalog order, duplicates dropped; a table
//!   left out (or given an empty list) writes every column;
//! - a job with a queued or running run cannot be changed (409) and a second `actions/run` is a 409;
//! - `actions/check` answers 200 with `ok: false` and the reason, never an error status;
//! - `runs` pages newest first on `(created_at, id)`, an unknown cursor being a 400.
//!
//! The network is a seam: bucket checks and uploads go through [`ExportTransport`], implemented by
//! the Worker and self-host adapters and by a fake in tests. [`run_data_export_tick`] queues the
//! due jobs, claims and works the due runs, emails the links and prunes the seven-day-old email
//! files.
//!
//! Known gaps, recorded for the block report:
//! - **Parquet** (`format: "parquet"`) is written by [`crate::parquet`], a small pure-Rust writer
//!   (no compression where `hyparquet-writer` uses Snappy; same column types and nulls).
//! - **GCS service accounts** are supported now (`apps/server/src/services/exports/storage.ts`
//!   parity): a `service_account_json` key is exchanged for a `devstorage.read_write` token by
//!   [`fr_stores::http::GoogleServiceAccount`], a small file goes up as one JSON-API multipart
//!   request and a large one as a resumable session (init, then one PUT); the bucket check is
//!   `buckets.get`. An HMAC key keeps using the XML API's SigV4.
//! - **Budgets and resume**: like the TypeScript, a tick starts no new file after its budget (20
//!   seconds, [`DataExportOptions::budget_ms`]) and saves where it stopped after every file
//!   (`progress`: `{ table, cursor, part }`), so the next tick carries on from there. A file is
//!   the unit: a split file (Parquet, `split_files`) is at most 10,000 rows, and a single-file CSV
//!   table is still read and sent in one tick (the TypeScript also splits that file into pieces
//!   staged across ticks, and keeps a part-read chunk's rows; neither is ported).
//! - **Per-project commission settings**: transaction proceeds use the store's base rate (Play
//!   15%, others 30%, Roku 20%, Paddle 5%) rather than each app's Small Business Program dates and
//!   Google Play's yearly tier, which `services/commission.ts` computes (ported separately).
//! - **Cloud go-live gate**: `queueDueExports`'s `skip` predicate is applied to a paused project's
//!   live-data jobs (`queue_due_exports_paused`); sandbox-only jobs keep running, and an export
//!   that was already queued when the account paused is still worked.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use regex::Regex;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use fr_db::archive::ArchiveBlobs;
use fr_db::data_exports::{
    EXPORT_TABLES, ExportJobRow, ExportJobUpdate, ExportRunRow, INTERVAL_HOURS, NewExportJob,
    columns, columns_for, next_run_at,
};
use fr_secrets::{SecretMap, SecretUpdate};
use fr_stores::http::{
    GCS_SCOPE, GoogleServiceAccount, GoogleTokenError, TokenRequest, TokenResponse, TokenTransport,
    service_account_from_json,
};

use crate::AppState;
use crate::v2::{
    self, V2Error, authorize, database, first, list_of, page_limit, paginate, read_json,
    request_now, utf16_len, zod_issue, zod_type,
};
use crate::webhook_delivery::{
    ExportTransport, HttpBytesRequest, HttpBytesResponse, HttpRequest, HttpResponse,
};

use fr_db::Executor;
/// The routes this module owns (merged by [`crate::exports::routes`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/integrations/exports",
            get(list).post(create),
        )
        .route(
            "/v2/projects/{project_id}/integrations/exports/columns",
            get(columns_route),
        )
        .route(
            "/v2/projects/{project_id}/integrations/exports/{export_id}",
            get(detail).post(update).delete(delete),
        )
        .route(
            "/v2/projects/{project_id}/integrations/exports/{export_id}/actions/run",
            post(run_now),
        )
        .route(
            "/v2/projects/{project_id}/integrations/exports/{export_id}/actions/check",
            post(check),
        )
        .route(
            "/v2/projects/{project_id}/integrations/exports/{export_id}/runs",
            get(runs),
        )
        .route("/v2/data-exports/download/{token}", get(download))
}

const READ_SCOPE: &str = "project_configuration:integrations:read";
const WRITE_SCOPE: &str = "project_configuration:integrations:read_write";

/// The destinations, in the zod enum's order.
const DESTINATIONS: [&str; 5] = ["s3", "r2", "gcs", "azure", "email"];
const FORMATS: [&str; 2] = ["csv", "parquet"];
const COMPRESSIONS: [&str; 2] = ["gzip", "none"];
const SCHEDULES: [&str; 3] = ["daily", "weekly", "interval"];
const MODES: [&str; 2] = ["incremental", "full"];
const ENVIRONMENTS: [&str; 2] = ["production", "sandbox"];
const CREDENTIAL_TYPES: [&str; 2] = ["service_account", "hmac"];

/// `MAX_RECIPIENTS` (`services/exports/email.ts`).
const MAX_RECIPIENTS: usize = 25;
/// `EMAIL_FILE_DAYS`: the email links and the kept files last seven days.
const EMAIL_FILE_DAYS: i64 = 7;

// ---- Shapes ---------------------------------------------------------------------------------

/// `exportShape`: the wire document of one job.
pub(crate) fn export_shape(job: &ExportJobRow) -> Value {
    let field = secret_field(&job.destination, &job.destination_config);
    let mut config = Map::new();
    for key in [
        "bucket",
        "prefix",
        "region",
        "endpoint",
        "account_id",
        "access_key_id",
        "credential_type",
        "recipients",
        "subject_prefix",
    ] {
        config.insert(key.to_owned(), Value::Null);
    }
    if let Some(stored) = job.destination_config.as_object() {
        for (key, value) in stored {
            config.insert(key.clone(), value.clone());
        }
    }
    let mut credentials = Map::new();
    if let Some(field) = field {
        let hints = job.secret_hints.as_object();
        let configured = hints.is_some_and(|hints| hints.contains_key(field));
        let hint = hints
            .and_then(|hints| hints.get(field))
            .cloned()
            .unwrap_or(Value::Null);
        credentials.insert(
            field.to_owned(),
            json!({ "configured": configured, "hint": hint }),
        );
    }
    let environment = if job.environment == "both" {
        Value::Null
    } else {
        json!(job.environment)
    };
    json!({
        "object": "data_export",
        "id": job.id,
        "project_id": job.project_id,
        "name": job.name,
        "enabled": job.enabled,
        "destination": job.destination,
        "config": Value::Object(config),
        "credentials": Value::Object(credentials),
        "format": job.format,
        "compression": job.compression,
        "schedule": job.schedule,
        "hour_utc": job.hour_utc,
        "weekday": job.weekday,
        "interval_hours": job.interval_hours,
        "mode": job.mode,
        "split_files": job.split_files,
        "tables": job.tables,
        "columns": job.columns,
        "environment": environment,
        "next_run_at": job.next_run_at.map(|at| at.timestamp_millis()),
        "last_run_at": job.last_run_at.map(|at| at.timestamp_millis()),
        "last_error": job.last_error,
        "consecutive_failures": job.consecutive_failures,
        "created_at": job.created_at.timestamp_millis(),
        "updated_at": job.updated_at.map(|at| at.timestamp_millis()),
    })
}

/// `runShape`: the wire document of one run.
pub(crate) fn run_shape(run: &ExportRunRow) -> Value {
    json!({
        "object": "data_export_run",
        "id": run.id,
        "export_id": run.job_id,
        "status": run.status,
        "trigger": run.trigger,
        "mode": run.mode,
        "window_start": run.window_start.map(|at| at.timestamp_millis()),
        "window_end": run.window_end.timestamp_millis(),
        "attempts": run.attempts,
        "next_attempt_at": if run.status == "queued" { json!(run.next_attempt_at.timestamp_millis()) } else { Value::Null },
        "files": run.files,
        "rows": run.rows,
        "bytes": run.bytes,
        "error": run.error,
        "started_at": run.started_at.map(|at| at.timestamp_millis()),
        "finished_at": run.finished_at.map(|at| at.timestamp_millis()),
        "created_at": run.created_at.timestamp_millis(),
    })
}

// ---- Validation -----------------------------------------------------------------------------

/// Zod's strict object: a non-object body is `Expected object, received X`.
fn object_body(body: &Value) -> Result<&Map<String, Value>, V2Error> {
    body.as_object()
        .ok_or_else(|| zod_issue("", format!("Expected object, received {}", zod_type(body))))
}

/// Zod's `.strict()`: unknown keys are reported before any member is parsed.
fn strict_keys(object: &Map<String, Value>, known: &[&str]) -> Result<(), V2Error> {
    let extra: Vec<&str> = object
        .keys()
        .filter(|key| !known.contains(&key.as_str()))
        .map(String::as_str)
        .collect();
    if extra.is_empty() {
        return Ok(());
    }
    let listed = extra
        .iter()
        .map(|key| format!("'{key}'"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(V2Error::new(
        StatusCode::BAD_REQUEST,
        "parameter_error",
        format!("Unrecognized key(s) in object: {listed}"),
    ))
}

fn enum_message(values: &[&str], value: &Value) -> String {
    let expected = values
        .iter()
        .map(|value| format!("'{value}'"))
        .collect::<Vec<_>>()
        .join(" | ");
    match value {
        Value::String(text) => {
            format!("Invalid enum value. Expected {expected}, received '{text}'")
        }
        other => format!("Expected {expected}, received {}", zod_type(other)),
    }
}

/// `z.number().int()`.
fn number_int(value: &Value, path: &str) -> Result<i64, V2Error> {
    let Value::Number(number) = value else {
        return Err(zod_issue(
            path,
            format!("Expected number, received {}", zod_type(value)),
        ));
    };
    let Some(float) = number.as_f64() else {
        return Err(zod_issue(path, "Expected number, received nan"));
    };
    if !float.is_finite() || float.fract() != 0.0 {
        return Err(zod_issue(path, "Expected integer, received float"));
    }
    if float < i64::MIN as f64 || float > i64::MAX as f64 {
        return Err(zod_issue(path, "Number must be a safe integer"));
    }
    Ok(float as i64)
}

fn expect_string<'a>(value: &'a Value, path: &str) -> Result<&'a str, V2Error> {
    match value {
        Value::String(text) => Ok(text),
        other => Err(zod_issue(
            path,
            format!("Expected string, received {}", zod_type(other)),
        )),
    }
}

fn string_bounds(text: &str, path: &str, min: usize, max: usize) -> Result<(), V2Error> {
    if utf16_len(text) < min {
        return Err(zod_issue(
            path,
            format!("String must contain at least {min} character(s)"),
        ));
    }
    if utf16_len(text) > max {
        return Err(zod_issue(
            path,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(())
}

fn regex_field(
    text: &str,
    path: &str,
    pattern: &Regex,
    message: Option<&str>,
) -> Result<(), V2Error> {
    if pattern.is_match(text) {
        return Ok(());
    }
    Err(zod_issue(path, message.unwrap_or("Invalid")))
}

/// `isEmailAddress` from `apps/server/src/mail/index.ts`.
fn is_email(value: &str) -> bool {
    if value.len() > 254 {
        return false;
    }
    static EMAIL: OnceLock<Regex> = OnceLock::new();
    EMAIL
        .get_or_init(|| {
            Regex::new(
                r"^[A-Za-z0-9.!#$%&'*+/=?^_`{|}~-]{1,64}@[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)+$",
            )
            .expect("the email regex compiles")
        })
        .is_match(value)
}

/// The fields of one create or update body, already checked. A field absent from the request stays
/// `None`; a nullable field the request set to null is `Some(None)`.
#[derive(Debug, Default)]
struct Parsed {
    name: Option<String>,
    enabled: Option<bool>,
    destination: Option<String>,
    config: Option<Map<String, Value>>,
    credentials: Option<BTreeMap<String, SecretUpdate>>,
    format: Option<String>,
    compression: Option<String>,
    schedule: Option<String>,
    hour_utc: Option<i64>,
    weekday: Option<Option<i64>>,
    interval_hours: Option<Option<i64>>,
    mode: Option<String>,
    split_files: Option<bool>,
    tables: Option<Vec<String>>,
    columns: Option<Value>,
    environment: Option<Option<String>>,
}

const CONFIG_KEYS: [&str; 9] = [
    "bucket",
    "prefix",
    "region",
    "endpoint",
    "account_id",
    "access_key_id",
    "credential_type",
    "recipients",
    "subject_prefix",
];
const CREDENTIAL_KEYS: [&str; 3] = [
    "secret_access_key",
    "service_account_json",
    "connection_string",
];
const FIELD_KEYS: [&str; 16] = [
    "name",
    "enabled",
    "destination",
    "config",
    "credentials",
    "format",
    "compression",
    "schedule",
    "hour_utc",
    "weekday",
    "interval_hours",
    "mode",
    "split_files",
    "tables",
    "columns",
    "environment",
];

fn optional_bool(value: Option<&Value>, path: &str) -> Result<Option<bool>, V2Error> {
    match value {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(other) => Err(zod_issue(
            path,
            format!("Expected boolean, received {}", zod_type(other)),
        )),
    }
}

fn optional_text(
    value: Option<&Value>,
    path: &str,
    min: usize,
    max: usize,
) -> Result<Option<String>, V2Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    let text = expect_string(value, path)?.trim().to_owned();
    string_bounds(&text, path, min, max)?;
    Ok(Some(text))
}

fn optional_enum(
    value: Option<&Value>,
    path: &str,
    values: &[&str],
) -> Result<Option<String>, V2Error> {
    match value {
        None => Ok(None),
        Some(Value::String(text)) if values.contains(&text.as_str()) => Ok(Some(text.clone())),
        Some(other) => Err(zod_issue(path, enum_message(values, other))),
    }
}

fn optional_nullable_enum(
    value: Option<&Value>,
    path: &str,
    values: &[&str],
) -> Result<Option<Option<String>>, V2Error> {
    match value {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) if values.contains(&text.as_str()) => {
            Ok(Some(Some(text.clone())))
        }
        Some(other) => Err(zod_issue(path, enum_message(values, other))),
    }
}

fn optional_nullable_int(
    value: Option<&Value>,
    path: &str,
    min: i64,
    max: i64,
) -> Result<Option<Option<i64>>, V2Error> {
    match value {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(value) => {
            let number = number_int(value, path)?;
            if number < min {
                return Err(zod_issue(
                    path,
                    format!("Number must be greater than or equal to {min}"),
                ));
            }
            if number > max {
                return Err(zod_issue(
                    path,
                    format!("Number must be less than or equal to {max}"),
                ));
            }
            Ok(Some(Some(number)))
        }
    }
}

/// `config`: the destination's settings, every key optional and nullable, strict.
fn parse_config(value: &Value) -> Result<Map<String, Value>, V2Error> {
    let object = object_body(value).map_err(|error| {
        zod_issue(
            "config",
            error.message.trim_start_matches("config: ").to_owned(),
        )
    })?;
    for key in object.keys() {
        if !CONFIG_KEYS.contains(&key.as_str()) {
            let listed = format!("'{key}'");
            return Err(zod_issue(
                "config",
                format!("Unrecognized key(s) in object: {listed}"),
            ));
        }
    }
    let mut out = Map::new();
    let bucket = optional_text(object.get("bucket"), "config.bucket", 3, 222)?;
    if let Some(bucket) = &bucket {
        static BUCKET: OnceLock<Regex> = OnceLock::new();
        regex_field(
            bucket,
            "config.bucket",
            BUCKET.get_or_init(|| {
                Regex::new(r"^[a-z0-9][a-z0-9._-]*[a-z0-9]$").expect("the bucket pattern")
            }),
            Some("must be a valid bucket name (lower case letters, digits, dots, dashes)"),
        )?;
    }
    if let Some(bucket) = bucket {
        out.insert("bucket".to_owned(), json!(bucket));
    }

    let prefix = match object.get("prefix") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => {
            let text = expect_string(value, "config.prefix")?.trim().to_owned();
            string_bounds(&text, "config.prefix", 0, 512)?;
            static NO_BACKSLASH: OnceLock<Regex> = OnceLock::new();
            regex_field(
                &text,
                "config.prefix",
                NO_BACKSLASH.get_or_init(|| Regex::new(r"^[^\\]*$").expect("the prefix pattern")),
                None,
            )?;
            if text
                .split('/')
                .any(|segment| segment == "." || segment == "..")
            {
                return Err(zod_issue(
                    "config.prefix",
                    "must not contain . or .. folders",
                ));
            }
            Some(Some(text))
        }
    };
    if let Some(prefix) = prefix {
        out.insert(
            "prefix".to_owned(),
            prefix.map_or(Value::Null, Value::String),
        );
    }

    let region = match object.get("region") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => {
            let text = expect_string(value, "config.region")?.trim().to_owned();
            static REGION: OnceLock<Regex> = OnceLock::new();
            regex_field(
                &text,
                "config.region",
                REGION
                    .get_or_init(|| Regex::new(r"^[a-z0-9-]{2,32}$").expect("the region pattern")),
                None,
            )?;
            Some(Some(text))
        }
    };
    if let Some(region) = region {
        out.insert(
            "region".to_owned(),
            region.map_or(Value::Null, Value::String),
        );
    }

    let endpoint = match object.get("endpoint") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => {
            let text = expect_string(value, "config.endpoint")?.trim().to_owned();
            if url::Url::parse(&text).is_err() {
                return Err(zod_issue("config.endpoint", "Invalid url"));
            }
            if !(text.starts_with("http://") || text.starts_with("https://")) {
                return Err(zod_issue("config.endpoint", "must be an http(s) URL"));
            }
            Some(Some(text))
        }
    };
    if let Some(endpoint) = endpoint {
        out.insert(
            "endpoint".to_owned(),
            endpoint.map_or(Value::Null, Value::String),
        );
    }

    let account_id = match object.get("account_id") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => {
            let text = expect_string(value, "config.account_id")?.trim().to_owned();
            static ACCOUNT: OnceLock<Regex> = OnceLock::new();
            regex_field(
                &text,
                "config.account_id",
                ACCOUNT.get_or_init(|| Regex::new(r"^[a-f0-9]{32}$").expect("the account pattern")),
                Some("must be the 32-character Cloudflare account ID"),
            )?;
            Some(Some(text))
        }
    };
    if let Some(account_id) = account_id {
        out.insert(
            "account_id".to_owned(),
            account_id.map_or(Value::Null, Value::String),
        );
    }

    let access_key_id = optional_text(object.get("access_key_id"), "config.access_key_id", 1, 256)?;
    if let Some(access_key_id) = access_key_id {
        out.insert("access_key_id".to_owned(), json!(access_key_id));
    }

    let credential_type = optional_nullable_enum(
        object.get("credential_type"),
        "config.credential_type",
        &CREDENTIAL_TYPES,
    )?;
    if let Some(credential_type) = credential_type {
        out.insert(
            "credential_type".to_owned(),
            credential_type.map_or(Value::Null, Value::String),
        );
    }

    let recipients = match object.get("recipients") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => {
            let Value::Array(items) = value else {
                return Err(zod_issue(
                    "config.recipients",
                    format!("Expected array, received {}", zod_type(value)),
                ));
            };
            if items.len() > MAX_RECIPIENTS {
                return Err(zod_issue(
                    "config.recipients",
                    format!("can have at most {MAX_RECIPIENTS} addresses"),
                ));
            }
            let mut seen = BTreeSet::new();
            let mut out = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let path = format!("config.recipients.{index}");
                let text = expect_string(item, &path)?.trim().to_lowercase();
                string_bounds(&text, &path, 0, 254)?;
                if !is_email(&text) {
                    return Err(zod_issue(&path, "must be an email address"));
                }
                if seen.insert(text.clone()) {
                    out.push(Value::String(text));
                }
            }
            Some(Some(Value::Array(out)))
        }
    };
    if let Some(recipients) = recipients {
        out.insert("recipients".to_owned(), recipients.unwrap_or(Value::Null));
    }

    let subject_prefix = match object.get("subject_prefix") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => {
            let text = expect_string(value, "config.subject_prefix")?
                .trim()
                .to_owned();
            string_bounds(&text, "config.subject_prefix", 0, 200)?;
            static ONE_LINE: OnceLock<Regex> = OnceLock::new();
            regex_field(
                &text,
                "config.subject_prefix",
                ONE_LINE.get_or_init(|| {
                    Regex::new(r"^[^\x00-\x1f\x7f]*$").expect("the one-line pattern")
                }),
                Some("must be one line of text"),
            )?;
            Some(Some(text))
        }
    };
    if let Some(subject_prefix) = subject_prefix {
        out.insert(
            "subject_prefix".to_owned(),
            subject_prefix.map_or(Value::Null, Value::String),
        );
    }

    Ok(out)
}

/// `credentials`: strict, every field optional and nullable. A null or empty string clears it.
fn parse_credentials(value: &Value) -> Result<BTreeMap<String, SecretUpdate>, V2Error> {
    let object = object_body(value).map_err(|error| {
        zod_issue(
            "credentials",
            error.message.trim_start_matches("credentials: ").to_owned(),
        )
    })?;
    for key in object.keys() {
        if !CREDENTIAL_KEYS.contains(&key.as_str()) {
            return Err(zod_issue(
                "credentials",
                format!("Unrecognized key(s) in object: '{key}'"),
            ));
        }
    }
    let mut out = BTreeMap::new();
    for (key, max) in [
        ("secret_access_key", 1024),
        ("service_account_json", 20_000),
        ("connection_string", 4096),
    ] {
        match object.get(key) {
            None => {}
            Some(Value::Null) => {
                out.insert(key.to_owned(), SecretUpdate::Clear);
            }
            Some(value) => {
                let path = format!("credentials.{key}");
                let text = expect_string(value, &path)?;
                string_bounds(text, &path, 0, max)?;
                out.insert(key.to_owned(), SecretUpdate::Set(text.to_owned()));
            }
        }
    }
    Ok(out)
}

/// `normalizeColumns`: every name must be a column of its table; the result keeps catalog order and
/// drops duplicates. An empty list (or a table left out) means every column.
fn normalize_columns(value: &Value) -> Result<Value, V2Error> {
    let object = object_body(value)?;
    let mut out = Map::new();
    for (table, names) in object {
        if !fr_db::data_exports::is_export_table(table) {
            return Err(V2Error::param(
                format!(
                    "columns.{table}: there is no table {table}. Tables: {}.",
                    EXPORT_TABLES.join(", ")
                ),
                &format!("columns.{table}"),
            ));
        }
        let Value::Array(names) = names else {
            return Err(zod_issue(
                &format!("columns.{table}"),
                format!("Expected array, received {}", zod_type(names)),
            ));
        };
        if names.len() > 200 {
            return Err(zod_issue(
                &format!("columns.{table}"),
                "Array must contain at most 200 element(s)",
            ));
        }
        let mut selected = Vec::new();
        for (index, name) in names.iter().enumerate() {
            let path = format!("columns.{table}.{index}");
            let name = expect_string(name, &path)?;
            string_bounds(name, &path, 0, 100)?;
            selected.push(name.to_owned());
        }
        let known: Vec<&str> = columns(table)
            .unwrap_or(&[])
            .iter()
            .map(|(name, _)| *name)
            .collect();
        let bad: Vec<&str> = selected
            .iter()
            .filter(|name| !known.contains(&name.as_str()))
            .map(String::as_str)
            .collect();
        if !bad.is_empty() {
            let listed = bad
                .iter()
                .map(|name| format!("\"{name}\""))
                .collect::<Vec<_>>()
                .join(", ");
            let phrase = if bad.len() == 1 {
                format!("{listed} is not a column")
            } else {
                format!("{listed} are not columns")
            };
            return Err(V2Error::param(
                format!("columns.{table}: {phrase} of {table}."),
                &format!("columns.{table}"),
            ));
        }
        let ordered: Vec<Value> = known
            .iter()
            .filter(|name| selected.iter().any(|wanted| wanted == *name))
            .map(|name| json!(name))
            .collect();
        if !ordered.is_empty() {
            out.insert(table.clone(), Value::Array(ordered));
        }
    }
    Ok(Value::Object(out))
}

/// The zod body of a create (`Create`) or an update (`Update`, every field partial).
fn parse_input(body: &Value, create: bool) -> Result<Parsed, V2Error> {
    let object = object_body(body)?;
    strict_keys(object, &FIELD_KEYS)?;
    let mut parsed = Parsed {
        name: optional_text(object.get("name"), "name", 1, 255)?,
        enabled: optional_bool(object.get("enabled"), "enabled")?,
        ..Parsed::default()
    };
    parsed.destination = optional_enum(object.get("destination"), "destination", &DESTINATIONS)?;
    if create && parsed.destination.is_none() && object.get("destination").is_none() {
        return Err(zod_issue("destination", "Required"));
    }
    if create && matches!(object.get("destination"), Some(Value::Null)) {
        return Err(zod_issue("destination", "Required"));
    }
    parsed.config = match object.get("config") {
        None => None,
        Some(value) => Some(parse_config(value)?),
    };
    if create && object.get("config").is_none() {
        return Err(zod_issue("config", "Required"));
    }
    parsed.credentials = match object.get("credentials") {
        None => None,
        Some(value) => Some(parse_credentials(value)?),
    };
    parsed.format = optional_enum(object.get("format"), "format", &FORMATS)?;
    parsed.compression = optional_enum(object.get("compression"), "compression", &COMPRESSIONS)?;
    parsed.schedule = optional_enum(object.get("schedule"), "schedule", &SCHEDULES)?;
    parsed.hour_utc = match object.get("hour_utc") {
        None => None,
        Some(value) => Some(number_int(value, "hour_utc").and_then(|hour| {
            if hour < 0 {
                Err(zod_issue(
                    "hour_utc",
                    "Number must be greater than or equal to 0",
                ))
            } else if hour > 23 {
                Err(zod_issue(
                    "hour_utc",
                    "Number must be less than or equal to 23",
                ))
            } else {
                Ok(hour)
            }
        })?),
    };
    parsed.weekday = optional_nullable_int(object.get("weekday"), "weekday", 0, 6)?;
    parsed.interval_hours = match object.get("interval_hours") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(value) => {
            let hours = number_int(value, "interval_hours")?;
            if !INTERVAL_HOURS
                .iter()
                .any(|allowed| i64::from(*allowed) == hours)
            {
                return Err(zod_issue(
                    "interval_hours",
                    format!(
                        "must be one of {}",
                        INTERVAL_HOURS.map(|h| h.to_string()).join(", ")
                    ),
                ));
            }
            Some(Some(hours))
        }
    };
    parsed.mode = optional_enum(object.get("mode"), "mode", &MODES)?;
    parsed.split_files = optional_bool(object.get("split_files"), "split_files")?;
    parsed.tables = match object.get("tables") {
        None => None,
        Some(value) => {
            let Value::Array(items) = value else {
                return Err(zod_issue(
                    "tables",
                    format!("Expected array, received {}", zod_type(value)),
                ));
            };
            if items.is_empty() {
                return Err(zod_issue(
                    "tables",
                    "Array must contain at least 1 element(s)",
                ));
            }
            if items.len() > EXPORT_TABLES.len() {
                return Err(zod_issue(
                    "tables",
                    format!(
                        "Array must contain at most {} element(s)",
                        EXPORT_TABLES.len()
                    ),
                ));
            }
            let mut tables = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let path = format!("tables.{index}");
                let Value::String(table) = item else {
                    return Err(zod_issue(
                        &path,
                        format!(
                            "Expected 'transactions' | 'customers' | 'subscriptions' | 'events' | 'paywall_events' | 'virtual_currency', received {}",
                            zod_type(item)
                        ),
                    ));
                };
                if !EXPORT_TABLES.contains(&table.as_str()) {
                    return Err(zod_issue(&path, enum_message(&EXPORT_TABLES, item)));
                }
                tables.push(table.clone());
            }
            Some(tables)
        }
    };
    parsed.columns = match object.get("columns") {
        None => None,
        Some(value) => Some(normalize_columns(value)?),
    };
    parsed.environment =
        optional_nullable_enum(object.get("environment"), "environment", &ENVIRONMENTS)?;
    Ok(parsed)
}

// ---- Destination checks ---------------------------------------------------------------------

/// The secret a destination needs (`secretField`).
pub(crate) fn secret_field(destination: &str, config: &Value) -> Option<&'static str> {
    match destination {
        "email" => None,
        "azure" => Some("connection_string"),
        "gcs" => {
            if config.get("credential_type").and_then(Value::as_str) == Some("hmac") {
                Some("secret_access_key")
            } else {
                Some("service_account_json")
            }
        }
        _ => Some("secret_access_key"),
    }
}

fn config_str<'a>(config: &'a Value, key: &str) -> Option<&'a str> {
    config.get(key).and_then(Value::as_str)
}

/// An Azure container name: 3 to 63 lower case letters, digits and single dashes, starting and
/// ending alphanumeric (Microsoft's rule; the TypeScript writes it as a regex with a lookahead,
/// which Rust's regex engine does not support).
pub(crate) fn valid_azure_container(name: &str) -> bool {
    let bytes = name.as_bytes();
    if !(3..=63).contains(&bytes.len()) {
        return false;
    }
    let alnum = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    if !alnum(bytes[0]) || !alnum(bytes[bytes.len() - 1]) {
        return false;
    }
    !name.contains("--") && bytes.iter().all(|byte| alnum(*byte) || *byte == b'-')
}

/// `cleanConfig`: drop null and empty values before storing.
fn clean_config(config: &Map<String, Value>) -> Map<String, Value> {
    config
        .iter()
        .filter(|(_, value)| match value {
            Value::Null => false,
            Value::String(text) => !text.is_empty(),
            _ => true,
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn edition_strict(state: &AppState) -> bool {
    state.edition() == crate::Edition::Cloud
}

/// `checkDestination`: the settings and credentials a run would need, refused before saving.
async fn check_destination(
    client: &fr_db::Client,
    state: &AppState,
    project_id: &str,
    destination: &str,
    config: &Value,
    secrets: &SecretMap,
    check_members: bool,
) -> Result<(), V2Error> {
    let strict = edition_strict(state);
    if destination == "email" {
        let recipients: Vec<String> = config
            .get("recipients")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if recipients.is_empty() {
            return Err(V2Error::param(
                "config.recipients: add at least one recipient.",
                "config.recipients",
            ));
        }
        // On an update that keeps the recipients, a member who left must not block pausing or
        // renaming: the send skips them.
        if !check_members {
            return Ok(());
        }
        let members = fr_db::data_exports::project_member_emails(client, project_id).await?;
        let outside: Vec<&str> = recipients
            .iter()
            .map(String::as_str)
            .filter(|email| !members.iter().any(|member| member == &email.to_lowercase()))
            .collect();
        if !outside.is_empty() {
            return Err(V2Error::param(
                format!(
                    "config.recipients: {} {} of this project. Invite them first.",
                    outside.join(", "),
                    if outside.len() == 1 {
                        "is not a member"
                    } else {
                        "are not members"
                    },
                ),
                "config.recipients",
            ));
        }
        return Ok(());
    }
    let bucket = config_str(config, "bucket").filter(|bucket| !bucket.is_empty());
    let Some(bucket) = bucket else {
        return Err(V2Error::param(
            if destination == "azure" {
                "config.bucket: set the container name."
            } else {
                "config.bucket: set the bucket name."
            },
            "config.bucket",
        ));
    };
    if let Some(endpoint) = config_str(config, "endpoint")
        && let Some(problem) = crate::moves::outbound_url_problem(endpoint, strict)
    {
        return Err(V2Error::param(
            format!("config.endpoint: {problem}."),
            "config.endpoint",
        ));
    }
    if destination == "azure" {
        if !valid_azure_container(bucket) {
            return Err(V2Error::param(
                "config.bucket: an Azure container name has 3 to 63 lower case letters, digits and single dashes.",
                "config.bucket",
            ));
        }
        let Some(connection_string) = secrets.get("connection_string") else {
            return Err(V2Error::param(
                "credentials.connection_string: paste the storage account's connection string.",
                "credentials.connection_string",
            ));
        };
        match parse_connection_string(connection_string) {
            Ok(account) => {
                if let Some(problem) =
                    crate::moves::outbound_url_problem(&account.blob_endpoint, strict)
                {
                    return Err(V2Error::param(
                        format!("credentials.connection_string: the BlobEndpoint {problem}."),
                        "credentials.connection_string",
                    ));
                }
            }
            Err(message) => {
                return Err(V2Error::param(
                    format!("credentials.connection_string: {message}"),
                    "credentials.connection_string",
                ));
            }
        }
        return Ok(());
    }
    if destination == "gcs" && config.get("credential_type").and_then(Value::as_str) != Some("hmac")
    {
        let parsed: Option<Value> = secrets
            .get("service_account_json")
            .and_then(|text| serde_json::from_str(text).ok());
        let valid = parsed
            .as_ref()
            .and_then(Value::as_object)
            .is_some_and(|object| {
                object.get("client_email").is_some_and(Value::is_string)
                    && object.get("private_key").is_some_and(Value::is_string)
            });
        if !valid {
            return Err(V2Error::param(
                "credentials.service_account_json: paste the service account's JSON key (with client_email and private_key).",
                "credentials.service_account_json",
            ));
        }
        return Ok(());
    }
    if destination == "r2"
        && config_str(config, "account_id").is_none()
        && config_str(config, "endpoint").is_none()
    {
        return Err(V2Error::param(
            "config.account_id: set your Cloudflare account ID.",
            "config.account_id",
        ));
    }
    if config_str(config, "access_key_id").is_none() {
        return Err(V2Error::param(
            "config.access_key_id: set the access key ID.",
            "config.access_key_id",
        ));
    }
    if !secrets.contains_key("secret_access_key") {
        return Err(V2Error::param(
            "credentials.secret_access_key: set the secret access key.",
            "credentials.secret_access_key",
        ));
    }
    Ok(())
}

// ---- Storage --------------------------------------------------------------------------------

/// A refused storage call (`StorageError` in `services/exports/storage.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StorageError {
    pub(crate) message: String,
    pub(crate) transient: bool,
    pub(crate) status: Option<u16>,
}

impl StorageError {
    fn permanent(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            transient: false,
            status: None,
        }
    }
}

/// What to reach: the destination, its saved config and its opened secrets.
struct StorageTarget<'a> {
    destination: &'a str,
    config: &'a Value,
    secrets: &'a SecretMap,
    strict_urls: bool,
}

/// `GCS_XML_ENDPOINT`: the XML API, which accepts SigV4 with an HMAC key.
const GCS_XML_ENDPOINT: &str = "https://storage.googleapis.com";

fn is_gcs_hmac(target: &StorageTarget<'_>) -> bool {
    target.destination == "gcs" && config_str(target.config, "credential_type") == Some("hmac")
}

struct S3Base {
    bucket_url: String,
    region: String,
}

/// `s3Base`: the bucket URL and the object URL for S3, R2 and GCS's XML API.
fn s3_base(target: &StorageTarget<'_>) -> Result<S3Base, StorageError> {
    let bucket = config_str(target.config, "bucket").unwrap_or("");
    if bucket.is_empty() {
        return Err(StorageError::permanent("Set the bucket name."));
    }
    if is_gcs_hmac(target) {
        return Ok(S3Base {
            bucket_url: format!("{GCS_XML_ENDPOINT}/{bucket}"),
            region: "auto".to_owned(),
        });
    }
    if target.destination == "r2" {
        let account = config_str(target.config, "account_id").unwrap_or("").trim();
        if account.is_empty() && config_str(target.config, "endpoint").is_none() {
            return Err(StorageError::permanent("Set the Cloudflare account ID."));
        }
        let endpoint = config_str(target.config, "endpoint")
            .map(str::to_owned)
            .unwrap_or_else(|| format!("https://{account}.r2.cloudflarestorage.com"));
        let endpoint = endpoint.trim_end_matches('/');
        return Ok(S3Base {
            bucket_url: format!("{endpoint}/{bucket}"),
            region: "auto".to_owned(),
        });
    }
    let region = config_str(target.config, "region").unwrap_or("us-east-1");
    if let Some(endpoint) = config_str(target.config, "endpoint") {
        let endpoint = endpoint.trim_end_matches('/');
        return Ok(S3Base {
            bucket_url: format!("{endpoint}/{bucket}"),
            region: region.to_owned(),
        });
    }
    let host = format!("{bucket}.s3.{region}.amazonaws.com");
    Ok(S3Base {
        bucket_url: format!("https://{host}/"),
        region: region.to_owned(),
    })
}

fn s3_name(target: &StorageTarget<'_>) -> &'static str {
    match target.destination {
        "r2" => "R2",
        "gcs" => "Google Cloud Storage",
        _ => "S3",
    }
}

fn send_err(what: &str, response: &HttpResponse) -> StorageError {
    let code = Regex::new(r"<Code>([^<]+)</Code>")
        .ok()
        .and_then(|pattern| pattern.captures(&response.body))
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().to_owned())
        .or_else(|| {
            serde_json::from_str::<Value>(&response.body)
                .ok()
                .and_then(|body| {
                    body.get("error")?
                        .get("message")?
                        .as_str()
                        .map(str::to_owned)
                })
        });
    let status = response.status;
    StorageError {
        message: format!(
            "{what} answered HTTP {status}{}.",
            code.map(|code| format!(" ({code})")).unwrap_or_default()
        ),
        transient: status >= 500 || status == 429 || status == 408,
        status: Some(status),
    }
}

async fn call(
    transport: &dyn ExportTransport,
    target: &StorageTarget<'_>,
    what: &str,
    method: &str,
    url: &str,
    headers: Vec<(String, String)>,
) -> Result<HttpResponse, StorageError> {
    if let Some(problem) = crate::moves::outbound_url_problem(url, target.strict_urls) {
        return Err(StorageError::permanent(format!(
            "The {what} endpoint {problem}."
        )));
    }
    let response = transport
        .send(HttpRequest {
            method: method.to_owned(),
            url: url.to_owned(),
            headers,
            body: String::new(),
        })
        .await
        .map_err(|error| StorageError {
            message: format!("{what} did not answer: {}", error.message),
            transient: true,
            status: None,
        })?;
    if (300..400).contains(&response.status) {
        return Err(StorageError {
            message: format!(
                "{what} answered with a redirect, which is not followed. Use the bucket's own endpoint."
            ),
            transient: false,
            status: Some(response.status),
        });
    }
    Ok(response)
}

// ---- SigV4 ----------------------------------------------------------------------------------

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex_lower(&Sha256::digest(bytes))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC-SHA256 accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// `rfc3986`: RFC 3986 percent-encoding, as SigV4 requires (`encodeURIComponent` leaves `!'()*`
/// alone).
fn encode_uri_component_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn amz_date(at: DateTime<Utc>) -> String {
    at.format("%Y%m%dT%H%M%SZ").to_string()
}

/// One signed request's headers (without `host`, which the adapter sets).
struct Signed {
    headers: Vec<(String, String)>,
}

#[allow(clippy::too_many_arguments)]
fn sign_v4(
    method: &str,
    url: &str,
    extra_headers: &[(&str, String)],
    payload_hash: &str,
    access_key_id: &str,
    secret_access_key: &str,
    region: &str,
    service: &str,
    now: DateTime<Utc>,
) -> Result<Signed, StorageError> {
    let parsed = url::Url::parse(url)
        .map_err(|_| StorageError::permanent(format!("The bucket URL {url} is not valid.")))?;
    let date = amz_date(now);
    let day = &date[..8];
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in extra_headers {
        headers.insert(name.to_ascii_lowercase(), value.clone());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| StorageError::permanent("The bucket URL has no host."))?;
    let host = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    headers.insert("host".to_owned(), host);
    headers.insert("x-amz-date".to_owned(), date.clone());
    headers.insert("x-amz-content-sha256".to_owned(), payload_hash.to_owned());
    let names: Vec<&str> = headers.keys().map(String::as_str).collect();
    let canonical_headers: String = names
        .iter()
        .map(|name| {
            let value = headers
                .get(*name)
                .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
                .unwrap_or_default();
            format!("{name}:{value}\n")
        })
        .collect();
    let signed_headers = names.join(";");

    let mut query: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(key, value)| {
            (
                encode_uri_component_segment(&key),
                encode_uri_component_segment(&value),
            )
        })
        .collect();
    query.sort();
    let query: String = query
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    let path = if parsed.path().is_empty() {
        "/"
    } else {
        parsed.path()
    };
    let canonical_request = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        method.to_uppercase(),
        path,
        query,
        canonical_headers,
        signed_headers,
        payload_hash
    );
    let scope = format!("{day}/{region}/{service}/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let k_date = hmac_sha256(
        format!("AWS4{secret_access_key}").as_bytes(),
        day.as_bytes(),
    );
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, service.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
    let mut out: Vec<(String, String)> = headers
        .into_iter()
        .filter(|(name, _)| name != "host")
        .collect();
    out.push((
        "authorization".to_owned(),
        format!(
            "AWS4-HMAC-SHA256 Credential={access_key_id}/{scope}, SignedHeaders={signed_headers}, Signature={signature}"
        ),
    ));
    Ok(Signed { headers: out })
}

// ---- Azure ----------------------------------------------------------------------------------

/// `AZURE_VERSION`.
const AZURE_VERSION: &str = "2021-08-06";

/// A storage account from its connection string (`parseConnectionString`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AzureAccount {
    pub(crate) blob_endpoint: String,
    pub(crate) account_name: Option<String>,
    pub(crate) account_key: Option<String>,
    pub(crate) sas: Option<String>,
}

/// `parseConnectionString`: `Key=Value;…`, `UseDevelopmentStorage=true` for Azurite.
pub(crate) fn parse_connection_string(raw: &str) -> Result<AzureAccount, String> {
    let mut parts: BTreeMap<String, String> = BTreeMap::new();
    for segment in raw.trim().split(';') {
        if let Some((key, value)) = segment.split_once('=')
            && !key.trim().is_empty()
        {
            parts.insert(key.trim().to_lowercase(), value.trim().to_owned());
        }
    }
    if parts
        .get("usedevelopmentstorage")
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
    {
        let proxy = parts
            .get("developmentstorageproxyuri")
            .map(|value| value.trim_end_matches('/').to_owned())
            .unwrap_or_else(|| "http://127.0.0.1:10000".to_owned());
        return Ok(AzureAccount {
            blob_endpoint: format!("{proxy}/devstoreaccount1"),
            account_name: Some("devstoreaccount1".to_owned()),
            account_key: Some("Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==".to_owned()),
            sas: None,
        });
    }
    let account_name = parts.get("accountname").filter(|v| !v.is_empty()).cloned();
    let account_key = parts.get("accountkey").filter(|v| !v.is_empty()).cloned();
    let sas = parts
        .get("sharedaccesssignature")
        .map(|value| value.trim_start_matches('?').to_owned())
        .filter(|value| !value.is_empty());
    let mut blob_endpoint = parts
        .get("blobendpoint")
        .map(|value| value.trim_end_matches('/').to_owned());
    if blob_endpoint.is_none() {
        let Some(account_name) = &account_name else {
            return Err("The connection string has no AccountName or BlobEndpoint.".to_owned());
        };
        let protocol = parts
            .get("defaultendpointsprotocol")
            .map(|value| value.to_lowercase())
            .unwrap_or_else(|| "https".to_owned());
        let suffix = parts
            .get("endpointsuffix")
            .cloned()
            .unwrap_or_else(|| "core.windows.net".to_owned());
        blob_endpoint = Some(format!("{protocol}://{account_name}.blob.{suffix}"));
    }
    let blob_endpoint = blob_endpoint.expect("set above");
    if !(blob_endpoint.starts_with("http://") || blob_endpoint.starts_with("https://")) {
        return Err("The connection string's BlobEndpoint is not an http(s) URL.".to_owned());
    }
    if let Some(key) = &account_key {
        if account_name.is_none() {
            return Err("The connection string has an AccountKey but no AccountName.".to_owned());
        }
        match BASE64.decode(key) {
            Ok(bytes) if bytes.len() >= 16 => {}
            _ => {
                return Err(
                    "The connection string's AccountKey is not a base64 storage account key."
                        .to_owned(),
                );
            }
        }
    } else if sas.is_none() {
        return Err(
            "The connection string needs an AccountKey or a SharedAccessSignature.".to_owned(),
        );
    }
    Ok(AzureAccount {
        blob_endpoint,
        account_name,
        account_key,
        sas,
    })
}

/// `azureUrl`: the container's URL, or one blob's; the SAS is appended when there is no key.
fn azure_url(account: &AzureAccount, container: &str, blob: Option<&str>) -> String {
    let path = match blob {
        None => encode_uri_component_segment(container),
        Some(blob) => {
            let segments: Vec<String> = blob.split('/').map(encode_uri_component_segment).collect();
            format!(
                "{}/{}",
                encode_uri_component_segment(container),
                segments.join("/")
            )
        }
    };
    let query = match (&account.account_key, &account.sas) {
        (Some(_), _) | (None, None) => String::new(),
        (None, Some(sas)) => sas.clone(),
    };
    if query.is_empty() {
        format!("{}/{path}", account.blob_endpoint)
    } else {
        format!("{}/{path}?{query}", account.blob_endpoint)
    }
}

/// `sharedKeyAuthorization`'s string to sign, then the `SharedKey` header.
fn azure_headers(
    account: &AzureAccount,
    method: &str,
    url: &str,
    headers: &[(&str, String)],
    now: DateTime<Utc>,
) -> Result<Vec<(String, String)>, StorageError> {
    let mut out: Vec<(String, String)> = headers
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect();
    out.push((
        "x-ms-date".to_owned(),
        now.format("%a, %d %b %Y %H:%M:%S GMT").to_string(),
    ));
    out.push(("x-ms-version".to_owned(), AZURE_VERSION.to_owned()));
    let (Some(name), Some(key)) = (&account.account_name, &account.account_key) else {
        return Ok(out);
    };
    let parsed = url::Url::parse(url)
        .map_err(|_| StorageError::permanent("The container URL is not valid."))?;
    let lower: BTreeMap<String, String> = out
        .iter()
        .map(|(name, value)| (name.to_lowercase(), value.clone()))
        .collect();
    let canonical_headers: String = lower
        .iter()
        .filter(|(name, _)| name.starts_with("x-ms-"))
        .map(|(name, value)| {
            format!(
                "{name}:{}\n",
                value.split_whitespace().collect::<Vec<_>>().join(" ")
            )
        })
        .collect();
    let mut params: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (key, value) in parsed.query_pairs() {
        params
            .entry(key.to_lowercase())
            .or_default()
            .push(value.to_string());
    }
    let mut canonical_resource = format!("/{name}{}", parsed.path());
    for (key, values) in &mut params {
        values.sort();
        canonical_resource.push_str(&format!("\n{key}:{}", values.join(",")));
    }
    let get = |name: &str| lower.get(name).cloned().unwrap_or_default();
    let length = get("content-length");
    let string_to_sign = [
        method.to_uppercase(),
        get("content-encoding"),
        get("content-language"),
        if length.is_empty() || length == "0" {
            String::new()
        } else {
            length
        },
        get("content-md5"),
        get("content-type"),
        get("date"),
        get("if-modified-since"),
        get("if-match"),
        get("if-none-match"),
        get("if-unmodified-since"),
        get("range"),
    ]
    .join("\n")
        + "\n"
        + &canonical_headers
        + &canonical_resource;
    let key = BASE64.decode(key).map_err(|_| {
        StorageError::permanent("The connection string's AccountKey is not base64.")
    })?;
    let signature = BASE64.encode(hmac_sha256(&key, string_to_sign.as_bytes()));
    out.push((
        "authorization".to_owned(),
        format!("SharedKey {name}:{signature}"),
    ));
    Ok(out)
}

// ---- The bucket check -----------------------------------------------------------------------

/// `checkBucket`: the bucket exists and the stored credentials can reach it.
///
/// The service-account source caches tokens in a `RefCell` on a Worker (single-threaded), so its
/// future is not `Send`; the route awaits it through `SendFuture` like the other wasm seams.
async fn check_bucket(
    target: &StorageTarget<'_>,
    transport: &dyn ExportTransport,
    now: DateTime<Utc>,
) -> Result<(), StorageError> {
    #[cfg(target_arch = "wasm32")]
    {
        worker::send::SendFuture::new(check_bucket_inner(target, transport, now)).await
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        check_bucket_inner(target, transport, now).await
    }
}

async fn check_bucket_inner(
    target: &StorageTarget<'_>,
    transport: &dyn ExportTransport,
    now: DateTime<Utc>,
) -> Result<(), StorageError> {
    if target.destination == "email" {
        return Ok(());
    }
    if target.destination == "azure" {
        let connection_string = target
            .secrets
            .get("connection_string")
            .ok_or_else(|| StorageError::permanent("Set the storage account connection string."))?;
        let account =
            parse_connection_string(connection_string).map_err(StorageError::permanent)?;
        let container = config_str(target.config, "bucket").unwrap_or("");
        if container.is_empty() {
            return Err(StorageError::permanent("Set the container name."));
        }
        let url = azure_url(&account, container, None);
        let headers = azure_headers(&account, "GET", &url, &[], now)?;
        let response = call(
            transport,
            target,
            "Azure Blob Storage",
            "GET",
            &url,
            headers,
        )
        .await?;
        if !(200..300).contains(&response.status) {
            return Err(send_err("Azure Blob Storage", &response));
        }
        return Ok(());
    }
    if target.destination == "gcs" && !is_gcs_hmac(target) {
        // `buckets.get`: the JSON API answers only when the token may read the bucket.
        let bucket = gcs_bucket(target)?;
        let token = gcs_token(target, transport, now).await?;
        let url = format!(
            "{GCS_JSON_API}/storage/v1/b/{}",
            encode_uri_component_segment(&bucket)
        );
        let response = call(
            transport,
            target,
            "Google Cloud Storage",
            "GET",
            &url,
            gcs_headers(&token),
        )
        .await?;
        if !(200..300).contains(&response.status) {
            return Err(gcs_error(response.status, response.body.as_bytes()));
        }
        return Ok(());
    }
    let base = s3_base(target)?;
    let key_id = config_str(target.config, "access_key_id").unwrap_or("");
    let secret = target
        .secrets
        .get("secret_access_key")
        .ok_or_else(|| StorageError::permanent("Set the access key ID and secret access key."))?;
    if key_id.is_empty() {
        return Err(StorageError::permanent(
            "Set the access key ID and secret access key.",
        ));
    }
    let signed = sign_v4(
        "HEAD",
        &base.bucket_url,
        &[],
        &sha256_hex(b""),
        key_id,
        secret,
        &base.region,
        "s3",
        now,
    )?;
    let response = call(
        transport,
        target,
        s3_name(target),
        "HEAD",
        &base.bucket_url,
        signed.headers,
    )
    .await?;
    if !(200..300).contains(&response.status) {
        return Err(send_err(s3_name(target), &response));
    }
    Ok(())
}

// ---- Handlers -------------------------------------------------------------------------------

async fn list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn list_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_SCOPE).await?;
    let rows = fr_db::data_exports::list_jobs(&client, project_id).await?;
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        export_shape,
    )?;
    drop(client);
    Ok(body)
}

async fn columns_route(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match columns_answer(&state, &project_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn columns_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_SCOPE).await?;
    drop(client);
    let items = EXPORT_TABLES
        .iter()
        .map(|table| {
            let columns: Vec<Value> = columns(table)
                .unwrap_or(&[])
                .iter()
                .map(|(name, kind)| json!({ "name": name, "type": kind.as_str() }))
                .collect();
            json!({ "object": "data_export_table", "table": table, "columns": columns })
        })
        .collect();
    Ok(list_of(uri, &[], items, None))
}

async fn create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match create_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, WRITE_SCOPE).await?;
    let input = parse_input(&read_json(body)?, true)?;
    let destination = input
        .destination
        .clone()
        .ok_or_else(|| zod_issue("destination", "Required"))?;
    let config = clean_config(&input.config.clone().unwrap_or_default());
    let config = Value::Object(config);
    let key = state.store_secret_key().map_err(V2Error::internal)?;
    let merged = fr_secrets::merge_secrets(
        None,
        &input.credentials.clone().unwrap_or_default(),
        key.as_ref(),
    )
    .map_err(V2Error::internal)?;
    check_destination(
        &client,
        state,
        project_id,
        &destination,
        &config,
        &merged.values,
        true,
    )
    .await?;

    let columns = input
        .columns
        .clone()
        .unwrap_or_else(|| Value::Object(Map::new()));
    let schedule = input.schedule.clone().unwrap_or_else(|| "daily".to_owned());
    let hour_utc = input.hour_utc.unwrap_or(3) as i32;
    let weekday = if schedule == "weekly" {
        Some(input.weekday.flatten().unwrap_or(1) as i32)
    } else {
        None
    };
    let interval_hours = if schedule == "interval" {
        Some(input.interval_hours.flatten().unwrap_or(6) as i32)
    } else {
        None
    };
    let now = request_now(state);
    let hints = serde_json::to_value(&merged.hints).map_err(V2Error::internal)?;
    let default_name = match destination.as_str() {
        "s3" => "S3 export",
        "r2" => "R2 export",
        "gcs" => "GCS export",
        "azure" => "Azure export",
        _ => "Email export",
    };
    let name = input
        .name
        .clone()
        .unwrap_or_else(|| default_name.to_owned());
    let tables = input
        .tables
        .clone()
        .unwrap_or_else(|| vec!["transactions".to_owned()]);
    let environment = match &input.environment {
        None => "both".to_owned(),
        Some(None) => "both".to_owned(),
        Some(Some(environment)) => environment.clone(),
    };
    let id = fr_core::ids::new_id("export_", 14, &crate::apps::random_bytes()?);
    let job = fr_db::data_exports::insert_job(
        &client,
        &NewExportJob {
            id: &id,
            project_id,
            name: &name,
            enabled: input.enabled.unwrap_or(true),
            destination: &destination,
            destination_config: &config,
            secrets: merged.sealed.as_deref(),
            secret_hints: &hints,
            format: input.format.as_deref().unwrap_or("csv"),
            compression: input.compression.as_deref().unwrap_or("gzip"),
            schedule: &schedule,
            hour_utc,
            weekday,
            interval_hours,
            mode: input.mode.as_deref().unwrap_or("incremental"),
            split_files: input.split_files.unwrap_or(false),
            tables: &tables,
            columns: &columns,
            environment: &environment,
            next_run_at: Some(next_run_at(
                &schedule,
                hour_utc,
                weekday,
                interval_hours,
                now,
            )),
            created_at: now,
        },
    )
    .await?;
    drop(client);
    Ok(export_shape(&job))
}

async fn detail(
    State(state): State<AppState>,
    Path((project_id, export_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match detail_answer(&state, &project_id, &export_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn detail_answer(
    state: &AppState,
    project_id: &str,
    export_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_SCOPE).await?;
    let job = fr_db::data_exports::find_job(&client, project_id, export_id)
        .await?
        .ok_or_else(|| v2::not_found("Data export"))?;
    drop(client);
    Ok(export_shape(&job))
}

async fn update(
    State(state): State<AppState>,
    Path((project_id, export_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match update_answer(&state, &project_id, &export_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn update_answer(
    state: &AppState,
    project_id: &str,
    export_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, WRITE_SCOPE).await?;
    let current = fr_db::data_exports::find_job(&client, project_id, export_id)
        .await?
        .ok_or_else(|| v2::not_found("Data export"))?;
    let input = parse_input(&read_json(body)?, false)?;
    // A run reads the job's tables, format and destination on every slice; changing them mid-run
    // would mix them.
    if fr_db::data_exports::open_run(&client, &current.id)
        .await?
        .is_some()
    {
        return Err(V2Error::locked(
            "A run of this export is queued or running. Change it after the run finishes.",
        ));
    }
    let destination = input
        .destination
        .clone()
        .unwrap_or_else(|| current.destination.clone());
    let mut config: Map<String, Value> = current
        .destination_config
        .as_object()
        .cloned()
        .unwrap_or_default();
    if let Some(changes) = &input.config {
        for (key, value) in changes {
            match value {
                Value::Null => {
                    config.remove(key);
                }
                Value::String(text) if text.is_empty() => {
                    config.remove(key);
                }
                other => {
                    config.insert(key.clone(), other.clone());
                }
            }
        }
    }
    let config_value = Value::Object(config.clone());
    // Switching to a destination or credential type with another secret drops the old secret.
    let mut credentials = input.credentials.clone().unwrap_or_default();
    let old_field = secret_field(&current.destination, &signed_config(&current));
    let new_field = secret_field(&destination, &config_value);
    if old_field != new_field
        && let Some(field) = old_field
    {
        credentials.insert(field.to_owned(), SecretUpdate::Clear);
    }
    let key = state.store_secret_key().map_err(V2Error::internal)?;
    let merged = fr_secrets::merge_secrets(current.secrets.as_deref(), &credentials, key.as_ref())
        .map_err(V2Error::internal)?;
    let recipients_changed = destination != current.destination
        || input
            .config
            .as_ref()
            .is_some_and(|config| config.contains_key("recipients"));
    check_destination(
        &client,
        state,
        &current.project_id,
        &destination,
        &config_value,
        &merged.values,
        recipients_changed,
    )
    .await?;
    let schedule = input
        .schedule
        .clone()
        .unwrap_or_else(|| current.schedule.clone());
    let hour_utc = input.hour_utc.unwrap_or(i64::from(current.hour_utc)) as i32;
    let weekday = if schedule == "weekly" {
        Some(match input.weekday {
            Some(value) => value.unwrap_or(1),
            None => i64::from(current.weekday.unwrap_or(1)),
        } as i32)
    } else {
        None
    };
    let interval_hours = if schedule == "interval" {
        Some(match input.interval_hours {
            Some(value) => value.unwrap_or(6),
            None => i64::from(current.interval_hours.unwrap_or(6)),
        } as i32)
    } else {
        None
    };
    let timing = input.schedule.is_some()
        || input.hour_utc.is_some()
        || input.weekday.is_some()
        || input.interval_hours.is_some()
        || input.enabled == Some(true);
    let now = request_now(state);
    let hints = serde_json::to_value(&merged.hints).map_err(V2Error::internal)?;
    let name = input.name.clone().unwrap_or_else(|| current.name.clone());
    let format = input
        .format
        .clone()
        .unwrap_or_else(|| current.format.clone());
    let compression = input
        .compression
        .clone()
        .unwrap_or_else(|| current.compression.clone());
    let mode = input.mode.clone().unwrap_or_else(|| current.mode.clone());
    let split_files = input.split_files.unwrap_or(current.split_files);
    let tables = input
        .tables
        .clone()
        .unwrap_or_else(|| current.tables.clone());
    let columns = input
        .columns
        .clone()
        .unwrap_or_else(|| current.columns.clone());
    let environment = match &input.environment {
        None => current.environment.clone(),
        Some(None) => "both".to_owned(),
        Some(Some(environment)) => environment.clone(),
    };
    let next = if timing {
        Some(next_run_at(
            &schedule,
            hour_utc,
            weekday,
            interval_hours,
            now,
        ))
    } else {
        current.next_run_at
    };
    let row = fr_db::data_exports::update_job(
        &client,
        project_id,
        &current.id,
        &ExportJobUpdate {
            name: &name,
            enabled: input.enabled.unwrap_or(current.enabled),
            destination: &destination,
            destination_config: &config_value,
            secrets: merged.sealed.as_deref(),
            secret_hints: &hints,
            format: &format,
            compression: &compression,
            schedule: &schedule,
            hour_utc,
            weekday,
            interval_hours,
            mode: &mode,
            split_files,
            tables: &tables,
            columns: &columns,
            environment: &environment,
            next_run_at: next,
            updated_at: now,
        },
    )
    .await?
    .ok_or_else(|| V2Error::internal("the data export update matched no row"))?;
    // Leaving the email destination: the files kept for its links go now (the 7-day cleanup only
    // looks at email exports).
    if current.destination == "email" && destination != "email" {
        let store = crate::exports::archive_store(state, &client);
        store
            .delete_prefix(&email_job_prefix(&current.project_id, &current.id))
            .await?;
        fr_db::data_exports::mark_files_deleted(&client, &current.id, now).await?;
    }
    drop(client);
    Ok(export_shape(&row))
}

/// The job's config as an object (a stored jsonb is already one).
fn signed_config(job: &ExportJobRow) -> Value {
    job.destination_config.clone()
}

async fn delete(
    State(state): State<AppState>,
    Path((project_id, export_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match delete_answer(&state, &project_id, &export_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn delete_answer(
    state: &AppState,
    project_id: &str,
    export_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, WRITE_SCOPE).await?;
    let job = fr_db::data_exports::find_job(&client, project_id, export_id)
        .await?
        .ok_or_else(|| v2::not_found("Data export"))?;
    let now = request_now(state);
    // Email files, and for every destination the bytes an unfinished run kept between ticks.
    let store = crate::exports::archive_store(state, &client);
    store
        .delete_prefix(&email_job_prefix(&job.project_id, &job.id))
        .await?;
    fr_db::data_exports::delete_job(&client, project_id, &job.id).await?;
    drop(client);
    Ok(json!({
        "object": "data_export",
        "id": job.id,
        "deleted_at": now.timestamp_millis(),
    }))
}

async fn run_now(
    State(state): State<AppState>,
    Path((project_id, export_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match run_now_answer(&state, &project_id, &export_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn run_now_answer(
    state: &AppState,
    project_id: &str,
    export_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let mut client = database(state).await?;
    authorize(&client, state, headers, project_id, WRITE_SCOPE).await?;
    let job = fr_db::data_exports::find_job(&client, project_id, export_id)
        .await?
        .ok_or_else(|| v2::not_found("Data export"))?;
    let body = read_json(body)?;
    let object = object_body(&body)?;
    strict_keys(object, &["mode"])?;
    let mode =
        optional_enum(object.get("mode"), "mode", &MODES)?.unwrap_or_else(|| job.mode.clone());
    let now = request_now(state);
    let starts: Vec<Option<i64>> = job
        .tables
        .iter()
        .map(|table| job.cursor.get(table).and_then(Value::as_i64))
        .collect();
    let window_start = if mode == "full" || starts.iter().any(Option::is_none) {
        None
    } else {
        let min = starts.iter().flatten().min().copied().unwrap_or(0);
        DateTime::from_timestamp_millis(min)
    };
    let id = fr_core::ids::new_id("exprun_", 14, &crate::apps::random_bytes()?);
    let run = fr_db::data_exports::queue_run(
        &mut client,
        &id,
        &job.id,
        "manual",
        &mode,
        window_start,
        now,
        now,
    )
    .await?
    .ok_or_else(|| V2Error::locked("A run of this export is already queued or running."))?;
    drop(client);
    Ok(run_shape(&run))
}

async fn check(
    State(state): State<AppState>,
    Path((project_id, export_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match check_answer(&state, &project_id, &export_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn check_answer(
    state: &AppState,
    project_id: &str,
    export_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, WRITE_SCOPE).await?;
    let job = fr_db::data_exports::find_job(&client, project_id, export_id)
        .await?
        .ok_or_else(|| v2::not_found("Data export"))?;
    let now = request_now(state);
    let key = state.store_secret_key().map_err(V2Error::internal)?;
    let secrets =
        fr_secrets::unseal(job.secrets.as_deref(), key.as_ref()).map_err(V2Error::internal)?;
    let target = StorageTarget {
        destination: &job.destination,
        config: &job.destination_config,
        secrets: &secrets,
        strict_urls: edition_strict(state),
    };
    let result = match state.export_transport() {
        Some(transport) => check_bucket(&target, transport.as_ref(), now).await,
        None => Err(StorageError::permanent(
            "This server has no network transport configured for storage checks.",
        )),
    };
    let body = match result {
        Ok(()) => {
            let message = if job.destination == "email" {
                "Email exports need no bucket: FullRevenue keeps the files and emails the links."
                    .to_owned()
            } else {
                format!(
                    "FullRevenue can reach the {} {}.",
                    if job.destination == "azure" {
                        "container"
                    } else {
                        "bucket"
                    },
                    config_str(&job.destination_config, "bucket").unwrap_or("")
                )
            };
            json!({
                "object": "storage_check",
                "export_id": job.id,
                "ok": true,
                "message": message,
                "checked_at": now.timestamp_millis(),
            })
        }
        Err(error) => {
            let message = match error.status {
                Some(403) => format!(
                    "{} Check that the credentials can list and write to the bucket.",
                    error.message
                ),
                Some(404) => format!(
                    "{} The bucket does not exist or is in another region.",
                    error.message
                ),
                _ => error.message,
            };
            json!({
                "object": "storage_check",
                "export_id": job.id,
                "ok": false,
                "message": message,
                "checked_at": now.timestamp_millis(),
            })
        }
    };
    drop(client);
    Ok(body)
}

async fn runs(
    State(state): State<AppState>,
    Path((project_id, export_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match runs_answer(&state, &project_id, &export_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn runs_answer(
    state: &AppState,
    project_id: &str,
    export_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, READ_SCOPE).await?;
    let job = fr_db::data_exports::find_job(&client, project_id, export_id)
        .await?
        .ok_or_else(|| v2::not_found("Data export"))?;
    let limit = page_limit(query);
    let after = match first(query, "starting_after").filter(|value| !value.is_empty()) {
        None => None,
        Some(cursor) => {
            let found = fr_db::data_exports::run_cursor(&client, &job.id, cursor)
                .await?
                .ok_or_else(|| {
                    V2Error::param(
                        "starting_after does not match a run of this export.",
                        "starting_after",
                    )
                })?;
            Some(found)
        }
    };
    let rows = fr_db::data_exports::runs_page(
        &client,
        &job.id,
        limit + 1,
        after.as_ref().map(|(at, id)| (*at, id.as_str())),
    )
    .await?;
    let more = rows.len() > limit;
    let page: Vec<&ExportRunRow> = rows.iter().take(limit).collect();
    let next = if more {
        page.last().map(|run| run.id.clone())
    } else {
        None
    };
    let items = page.iter().map(|run| run_shape(run)).collect();
    drop(client);
    Ok(list_of(uri, query, items, next))
}

// ---- Email files and their download ---------------------------------------------------------

/// `emailJobPrefix`: where one job's kept files live.
pub(crate) fn email_job_prefix(project_id: &str, job_id: &str) -> String {
    format!("data-exports/{project_id}/{job_id}/")
}

/// `emailFileKey`: one run's file inside the job's prefix.
pub(crate) fn email_file_key(project_id: &str, job_id: &str, run_id: &str, key: &str) -> String {
    format!("{}{run_id}/{key}", email_job_prefix(project_id, job_id))
}

/// `emailPieceKey`: one piece of a single-file CSV kept in pieces.
pub(crate) fn email_piece_key(file_key: &str, n: usize) -> String {
    format!("{file_key}.piece{n:05}")
}

/// `b64url`: base64url without padding.
fn b64url(bytes: &[u8]) -> String {
    BASE64
        .encode(bytes)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_owned()
}

/// The HMAC key of a download link: SHA-256 of `fullrevenue data export download v1|<material>`.
fn link_key(material: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(format!("fullrevenue data export download v1|{material}").as_bytes());
    hasher.finalize().into()
}

/// `fileToken`: `<run id>.<file index>.<expiry, unix seconds>.<HMAC>`.
pub(crate) fn file_token(run_id: &str, index: usize, expires_at_ms: i64, material: &str) -> String {
    let message = format!("{run_id}.{index}.{}", expires_at_ms / 1000);
    let mut mac = Hmac::<Sha256>::new_from_slice(&link_key(material))
        .expect("HMAC-SHA256 accepts any key length");
    mac.update(message.as_bytes());
    let signature = b64url(&mac.finalize().into_bytes());
    format!("{message}.{signature}")
}

/// `checkFileToken`: the run id and file index of a valid, unexpired link.
pub(crate) fn check_file_token(
    token: &str,
    now: DateTime<Utc>,
    material: &str,
) -> Option<(String, usize)> {
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    let pattern = TOKEN.get_or_init(|| {
        Regex::new(r"^(exprun_[a-z0-9]+)\.(\d{1,5})\.(\d{1,12})\.([A-Za-z0-9_-]+)$")
            .expect("the token pattern")
    });
    let captures = pattern.captures(token)?;
    let run_id = captures.get(1)?.as_str();
    let index = captures.get(2)?.as_str();
    let expiry: i64 = captures.get(3)?.as_str().parse().ok()?;
    if expiry * 1000 < now.timestamp_millis() {
        return None;
    }
    let want = file_token(run_id, index.parse().ok()?, expiry * 1000, material);
    if want.len() != token.len() {
        return None;
    }
    let diff = want
        .as_bytes()
        .iter()
        .zip(token.as_bytes())
        .fold(0u8, |diff, (left, right)| diff | (left ^ right));
    (diff == 0).then(|| (run_id.to_owned(), index.parse().unwrap_or(0)))
}

async fn download(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    match download_answer(&state, &token).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn download_answer(state: &AppState, token: &str) -> Result<Response, V2Error> {
    let now = request_now(state);
    let gone = || {
        V2Error::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            format!(
                "This download link has expired or is not valid. Files of email exports are kept for {EMAIL_FILE_DAYS} days."
            ),
        )
    };
    let material = state.link_material().ok_or_else(gone)?;
    let (run_id, index) = check_file_token(token, now, material).ok_or_else(gone)?;
    let client = database(state).await?;
    let Some(found) = fr_db::data_exports::run_with_job(&client, &run_id).await? else {
        return Err(gone());
    };
    if found.destination != "email" || found.run.files_deleted_at.is_some() {
        return Err(gone());
    }
    let Some(file) = found
        .run
        .files
        .as_array()
        .and_then(|files| files.get(index))
    else {
        return Err(gone());
    };
    let Some(key) = file.get("key").and_then(Value::as_str) else {
        return Err(gone());
    };
    let name = key.rsplit('/').next().unwrap_or(key).to_owned();
    let file_key = email_file_key(&found.project_id, &found.run.job_id, &found.run.id, key);
    let store = crate::exports::archive_store(state, &client);
    let content_type = if name.ends_with(".parquet") {
        "application/vnd.apache.parquet"
    } else if name.ends_with(".gz") {
        "application/gzip"
    } else {
        "text/csv"
    };
    let bytes = match file.get("chunks").and_then(Value::as_u64) {
        Some(chunks) if chunks > 0 => {
            // Kept in pieces: served in order as one file.
            let mut bytes = Vec::new();
            for n in 1..=chunks {
                let Some(piece) = store.get(&email_piece_key(&file_key, n as usize)).await? else {
                    return Err(gone());
                };
                bytes.extend_from_slice(&piece);
            }
            bytes
        }
        _ => store.get(&file_key).await?.ok_or_else(gone)?,
    };
    drop(client);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{name}\""),
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(bytes))
        .map_err(V2Error::internal)
}

// ---- Executing a run: files, destinations, the tick -----------------------------------------

/// `PART_ROWS`: rows per file when a job splits its output (`split_files`, Parquet).
const PART_ROWS: usize = 10_000;
/// `MIN_PART_BYTES`: the smallest multipart part S3 and GCS accept.
const MIN_PART_BYTES: usize = 5 * 1024 * 1024;
/// `MAX_ATTEMPTS`: failed uploads plus ticks that died on a run.
const MAX_ATTEMPTS: i32 = 3;
/// `csvTime`: `YYYY-MM-DD HH:MM:SS` in UTC, the format of RevenueCat's exports.
pub(crate) fn csv_time(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M:%S").to_string()
}

/// JavaScript's `String(number)`: shortest round-trip decimal, exponent form outside `1e-6 … 1e21`.
fn js_number(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    let abs = value.abs();
    if !(1e-6..1e21).contains(&abs)
        && let Some((mantissa, exponent)) = format!("{value:e}").split_once('e')
    {
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        return format!(
            "{mantissa}e{}{}",
            if exponent.starts_with('-') { "-" } else { "+" },
            exponent.trim_start_matches(['-', '+'])
        );
    }
    format!("{value}")
}

/// `csvCell`: `null` (and text without a comma, quote or newline) unquoted; a field with `"`, `,`,
/// `\r` or `\n` wrapped in quotes with its quotes doubled.
fn csv_cell(value: &fr_db::data_exports::ExportValue) -> String {
    use fr_db::data_exports::ExportValue;
    let text = match value {
        ExportValue::Null => String::new(),
        ExportValue::Text(text) => text.clone(),
        ExportValue::Bool(true) => "true".to_owned(),
        ExportValue::Bool(false) => "false".to_owned(),
        ExportValue::Int(number) => number.to_string(),
        ExportValue::Float(number) => js_number(*number),
        ExportValue::Timestamp(at) => csv_time(*at),
        ExportValue::Json(text) => text.clone(),
    };
    if text.contains(['"', ',', '\r', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

/// `toCsv`: CRLF lines, a header row when `header`, one trailing CRLF per file.
pub(crate) fn to_csv(
    columns: &[(&'static str, fr_db::data_exports::ColumnType)],
    rows: &[fr_db::data_exports::ExportRow],
    header: bool,
) -> String {
    let mut lines: Vec<String> = Vec::with_capacity(rows.len() + 1);
    if header {
        lines.push(
            columns
                .iter()
                .map(|(name, _)| {
                    csv_cell(&fr_db::data_exports::ExportValue::Text((*name).to_owned()))
                })
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    for row in rows {
        lines.push(
            columns
                .iter()
                .map(|(name, _)| {
                    csv_cell(
                        row.values
                            .get(name)
                            .unwrap_or(&fr_db::data_exports::ExportValue::Null),
                    )
                })
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    if lines.is_empty() {
        return String::new();
    }
    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    out
}

fn gzip_bytes(bytes: &[u8]) -> Result<Vec<u8>, StorageError> {
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(bytes)
        .and_then(|()| encoder.finish())
        .map_err(|error| StorageError::permanent(format!("The file could not be gzipped: {error}")))
}

/// One encoded export file.
struct EncodedFile {
    bytes: Vec<u8>,
    content_type: &'static str,
    extension: &'static str,
}

fn encode_csv(
    compression: &str,
    columns: &[(&'static str, fr_db::data_exports::ColumnType)],
    rows: &[fr_db::data_exports::ExportRow],
    header: bool,
) -> Result<EncodedFile, StorageError> {
    let text = to_csv(columns, rows, header);
    if compression == "gzip" {
        return Ok(EncodedFile {
            bytes: gzip_bytes(text.as_bytes())?,
            content_type: "application/gzip",
            extension: "csv.gz",
        });
    }
    Ok(EncodedFile {
        bytes: text.into_bytes(),
        content_type: "text/csv",
        extension: "csv",
    })
}

/// `encodeFile` for Parquet (`toParquet`).
fn encode_parquet(
    columns: &[(&'static str, fr_db::data_exports::ColumnType)],
    rows: &[fr_db::data_exports::ExportRow],
) -> EncodedFile {
    EncodedFile {
        bytes: crate::parquet::to_parquet(columns, rows),
        content_type: "application/vnd.apache.parquet",
        extension: "parquet",
    }
}

fn encode_path(key: &str) -> String {
    key.split('/')
        .map(encode_uri_component_segment)
        .collect::<Vec<_>>()
        .join("/")
}

/// `s3Base`'s object URL: the bucket URL and one key, each segment encoded once.
fn object_url(target: &StorageTarget<'_>, key: &str) -> Result<String, StorageError> {
    let base = s3_base(target)?;
    Ok(format!(
        "{}/{}",
        base.bucket_url.trim_end_matches('/'),
        encode_path(key)
    ))
}

/// Sends one binary request (an upload, a part, a block) through the transport.
#[allow(clippy::too_many_arguments)]
async fn send_bytes(
    transport: &dyn ExportTransport,
    target: &StorageTarget<'_>,
    what: &str,
    method: &str,
    url: &str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
) -> Result<HttpBytesResponse, StorageError> {
    if let Some(problem) = crate::moves::outbound_url_problem(url, target.strict_urls) {
        return Err(StorageError::permanent(format!(
            "The {what} endpoint {problem}."
        )));
    }
    let response = transport
        .send_bytes(HttpBytesRequest {
            method: method.to_owned(),
            url: url.to_owned(),
            headers,
            body,
        })
        .await
        .map_err(|error| StorageError {
            message: format!("{what} did not answer: {}", error.message),
            transient: true,
            status: None,
        })?;
    if (300..400).contains(&response.status) {
        return Err(StorageError::permanent(format!(
            "{what} answered with a redirect, which is not followed. Use the bucket's own endpoint."
        )));
    }
    Ok(response)
}

fn bytes_err(what: &str, response: &HttpBytesResponse) -> StorageError {
    let text = String::from_utf8_lossy(&response.body);
    let code = Regex::new(r"<Code>([^<]+)</Code>")
        .ok()
        .and_then(|pattern| pattern.captures(&text))
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().to_owned())
        .or_else(|| {
            serde_json::from_str::<Value>(&text).ok().and_then(|body| {
                body.get("error")?
                    .get("message")?
                    .as_str()
                    .map(str::to_owned)
            })
        });
    StorageError {
        message: format!(
            "{what} answered HTTP {}{}.",
            response.status,
            code.map(|code| format!(" ({code})")).unwrap_or_default()
        ),
        transient: response.status >= 500 || response.status == 429 || response.status == 408,
        status: Some(response.status),
    }
}

// ---- Google Cloud Storage (JSON API, service account) --------------------------------------

/// The JSON API root: bucket metadata and uploads for a service account.
const GCS_JSON_API: &str = "https://storage.googleapis.com";

/// The token exchange over the deployment's [`ExportTransport`], so the Worker, the self-hosted
/// server and a test fake take one code path. Google's endpoint is fixed by the assertion
/// ([`fr_stores::http::token_request`]); the SSRF guard still checks it.
struct ExportTokenTransport<'a> {
    transport: &'a dyn ExportTransport,
    target: &'a StorageTarget<'a>,
}

impl TokenTransport for ExportTokenTransport<'_> {
    async fn send(&self, request: TokenRequest) -> Result<TokenResponse, String> {
        if let Some(problem) =
            crate::moves::outbound_url_problem(&request.url, self.target.strict_urls)
        {
            return Err(format!("the endpoint {problem}"));
        }
        let content_type = request.content_type();
        let response = self
            .transport
            .send(HttpRequest {
                method: "POST".to_owned(),
                url: request.url,
                headers: vec![
                    ("content-type".to_owned(), content_type.to_owned()),
                    ("accept".to_owned(), "application/json".to_owned()),
                ],
                body: request.body,
            })
            .await
            .map_err(|error| error.message)?;
        Ok(TokenResponse {
            status: response.status,
            body: response.body,
        })
    }
}

fn gcs_bucket(target: &StorageTarget<'_>) -> Result<String, StorageError> {
    let bucket = config_str(target.config, "bucket").unwrap_or("");
    if bucket.is_empty() {
        return Err(StorageError::permanent("Set the bucket name."));
    }
    Ok(bucket.to_owned())
}

fn gcs_headers(token: &str) -> Vec<(String, String)> {
    vec![
        ("authorization".to_owned(), format!("Bearer {token}")),
        ("accept".to_owned(), "application/json".to_owned()),
    ]
}

/// A refused token: a credentials problem is final until the key is fixed, an unreachable or 5xx
/// answer is worth retrying. The message is Google's (or the key parser's) and never the key.
fn gcs_token_error(what: &str, error: &GoogleTokenError) -> StorageError {
    StorageError {
        message: format!("{what} could not issue an access token: {error}"),
        transient: error.is_transient(),
        status: Some(error.status()),
    }
}

/// Google Cloud Storage tokens by key fingerprint (`tokens` in `services/google-sa.ts`): one token
/// serves every upload of a run and the runs after it until it nears expiry, where each file used
/// to exchange its own. Process-wide, like the TypeScript module map; unit tests get one per
/// thread so parallel tests never see each other's tokens.
#[cfg(not(test))]
static GCS_TOKENS: std::sync::Mutex<BTreeMap<String, (String, i64)>> =
    std::sync::Mutex::new(BTreeMap::new());
#[cfg(test)]
thread_local! {
    static GCS_TOKENS: std::sync::Mutex<BTreeMap<String, (String, i64)>> =
        const { std::sync::Mutex::new(BTreeMap::new()) };
}

fn with_gcs_tokens<R>(f: impl FnOnce(&mut BTreeMap<String, (String, i64)>) -> R) -> R {
    #[cfg(not(test))]
    {
        let mut tokens = GCS_TOKENS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        f(&mut tokens)
    }
    #[cfg(test)]
    {
        GCS_TOKENS.with(|tokens| {
            let mut tokens = tokens
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            f(&mut tokens)
        })
    }
}

/// The cache key: the account, a fingerprint of its private key and the scope, so a replaced key
/// never reuses the old key's token.
fn gcs_token_key(account: &fr_stores::google::api::ServiceAccount) -> String {
    format!(
        "{}|{}|{GCS_SCOPE}",
        account.client_email,
        sha256_hex(account.private_key.as_bytes())
    )
}

/// Exchanges the destination's JSON key for a `devstorage.read_write` token (`gcsToken` in the
/// TypeScript), or reuses the cached one while it is fresh.
async fn gcs_token(
    target: &StorageTarget<'_>,
    transport: &dyn ExportTransport,
    now: DateTime<Utc>,
) -> Result<String, StorageError> {
    let raw = target
        .secrets
        .get("service_account_json")
        .ok_or_else(|| StorageError::permanent("Paste the service account's JSON key."))?;
    let account = service_account_from_json(raw)
        .map_err(|error| gcs_token_error("The service account key", &error))?;
    let key = gcs_token_key(&account);
    let now_secs = now.timestamp();
    if let Some(token) = with_gcs_tokens(|tokens| {
        tokens
            .get(&key)
            .filter(|(_, until)| *until > now_secs)
            .map(|(token, _)| token.clone())
    }) {
        return Ok(token);
    }
    let source = GoogleServiceAccount::new(ExportTokenTransport { transport, target });
    let (token, until) = source
        .fresh_token_for(&account, GCS_SCOPE, now)
        .await
        .map_err(|error| gcs_token_error("Google Cloud Storage", &error))?;
    if until > now_secs {
        with_gcs_tokens(|tokens| {
            tokens.retain(|_, (_, kept_until)| *kept_until > now_secs);
            tokens.insert(key, (token.clone(), until));
        });
    }
    Ok(token)
}

/// Google's JSON error body: the top-level message and the first `errors[].reason`.
fn gcs_error_parts(body: &[u8]) -> (Option<String>, Option<String>) {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return (None, None);
    };
    let error = value.get("error");
    let message = error
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let reason = error
        .and_then(|error| error.get("errors"))
        .and_then(Value::as_array)
        .and_then(|errors| errors.first())
        .and_then(|error| error.get("reason"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    (reason, message)
}

/// `sendErr` for the JSON API: 401 is a bad token, 403 a missing permission (final until the IAM
/// changes), 408/429/5xx transient, everything else a rejected request.
fn gcs_error(status: u16, body: &[u8]) -> StorageError {
    let (reason, message) = gcs_error_parts(body);
    let hint = match status {
        401 => " The service account's token was rejected; paste its JSON key again.",
        403 => {
            " The service account cannot write to this bucket; grant it Storage Object Admin on it."
        }
        _ => "",
    };
    StorageError {
        message: format!(
            "Google Cloud Storage answered HTTP {status}{}{}.{hint}",
            reason
                .map(|reason| format!(" ({reason})"))
                .unwrap_or_default(),
            message
                .map(|message| format!(": {message}"))
                .unwrap_or_default(),
        ),
        transient: status == 408 || status == 429 || status >= 500,
        status: Some(status),
    }
}

/// A multipart boundary derived from the file, so two runs of the same file write the same bytes
/// (deterministic tests) without any risk of appearing in a CSV.
fn gcs_boundary(bytes: &[u8]) -> String {
    format!("fr-export-{}", &sha256_hex(bytes)[..32])
}

/// `uploadType=multipart` (the JSON API's simple upload): one POST carrying the object's metadata
/// and then the file, separated by a boundary (RFC 2387). Used up to one resumable part.
async fn gcs_multipart_put(
    transport: &dyn ExportTransport,
    target: &StorageTarget<'_>,
    key: &str,
    bytes: &[u8],
    content_type: &str,
    now: DateTime<Utc>,
) -> Result<(), StorageError> {
    let bucket = gcs_bucket(target)?;
    let token = gcs_token(target, transport, now).await?;
    let boundary = gcs_boundary(bytes);
    let metadata = json!({ "name": key, "contentType": content_type });
    let mut body = Vec::with_capacity(bytes.len() + 512);
    body.extend_from_slice(
        format!("--{boundary}\r\ncontent-type: application/json; charset=UTF-8\r\n\r\n").as_bytes(),
    );
    body.extend_from_slice(metadata.to_string().as_bytes());
    body.extend_from_slice(
        format!("\r\n--{boundary}\r\ncontent-type: {content_type}\r\n\r\n").as_bytes(),
    );
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let url = format!(
        "{GCS_JSON_API}/upload/storage/v1/b/{}/o?uploadType=multipart",
        encode_uri_component_segment(&bucket)
    );
    let mut headers = gcs_headers(&token);
    headers.push((
        "content-type".to_owned(),
        format!("multipart/related; boundary={boundary}"),
    ));
    headers.push(("content-length".to_owned(), body.len().to_string()));
    let response = send_bytes(
        transport,
        target,
        "Google Cloud Storage",
        "POST",
        &url,
        headers,
        body,
    )
    .await?;
    if !(200..300).contains(&response.status) {
        return Err(gcs_error(response.status, &response.body));
    }
    Ok(())
}

/// `uploadType=resumable` for a file larger than one part: init returns the session URL, then one
/// PUT sends the whole file (Google accepts a single request for any length).
async fn gcs_resumable_put(
    transport: &dyn ExportTransport,
    target: &StorageTarget<'_>,
    key: &str,
    bytes: &[u8],
    content_type: &str,
    now: DateTime<Utc>,
) -> Result<(), StorageError> {
    let bucket = gcs_bucket(target)?;
    let token = gcs_token(target, transport, now).await?;
    let url = format!(
        "{GCS_JSON_API}/upload/storage/v1/b/{}/o?uploadType=resumable",
        encode_uri_component_segment(&bucket)
    );
    let metadata = json!({ "name": key, "contentType": content_type }).to_string();
    let mut headers = gcs_headers(&token);
    headers.push((
        "content-type".to_owned(),
        "application/json; charset=UTF-8".to_owned(),
    ));
    headers.push(("x-upload-content-type".to_owned(), content_type.to_owned()));
    headers.push((
        "x-upload-content-length".to_owned(),
        bytes.len().to_string(),
    ));
    let response = send_bytes(
        transport,
        target,
        "Google Cloud Storage",
        "POST",
        &url,
        headers,
        metadata.into_bytes(),
    )
    .await?;
    if !(200..300).contains(&response.status) {
        return Err(gcs_error(response.status, &response.body));
    }
    let location = response
        .header("location")
        .map(str::to_owned)
        .ok_or_else(|| StorageError {
            message: "Google Cloud Storage did not return an upload URL.".to_owned(),
            transient: true,
            status: Some(response.status),
        })?;
    let mut headers = gcs_headers(&token);
    headers.push(("content-type".to_owned(), content_type.to_owned()));
    headers.push(("content-length".to_owned(), bytes.len().to_string()));
    let response = send_bytes(
        transport,
        target,
        "Google Cloud Storage",
        "PUT",
        &location,
        headers,
        bytes.to_vec(),
    )
    .await?;
    if !(200..300).contains(&response.status) {
        return Err(gcs_error(response.status, &response.body));
    }
    Ok(())
}

/// `putObject`: one file with one request.
async fn put_object(
    transport: &dyn ExportTransport,
    target: &StorageTarget<'_>,
    key: &str,
    bytes: &[u8],
    content_type: &str,
    now: DateTime<Utc>,
) -> Result<(), StorageError> {
    if target.destination == "email" {
        return Err(StorageError::permanent(
            "Email exports are kept by FullRevenue, not uploaded.",
        ));
    }
    if target.destination == "azure" {
        let connection_string = target
            .secrets
            .get("connection_string")
            .ok_or_else(|| StorageError::permanent("Set the storage account connection string."))?;
        let account =
            parse_connection_string(connection_string).map_err(StorageError::permanent)?;
        let container = config_str(target.config, "bucket").unwrap_or("");
        if container.is_empty() {
            return Err(StorageError::permanent("Set the container name."));
        }
        let url = azure_url(&account, container, Some(key));
        let headers = azure_headers(
            &account,
            "PUT",
            &url,
            &[
                ("content-length", bytes.len().to_string()),
                ("content-type", content_type.to_owned()),
                ("x-ms-blob-content-type", content_type.to_owned()),
                ("x-ms-blob-type", "BlockBlob".to_owned()),
            ],
            now,
        )?;
        let response = send_bytes(
            transport,
            target,
            "Azure Blob Storage",
            "PUT",
            &url,
            headers,
            bytes.to_vec(),
        )
        .await?;
        if !(200..300).contains(&response.status) {
            return Err(bytes_err("Azure Blob Storage", &response));
        }
        return Ok(());
    }
    if target.destination == "gcs" && !is_gcs_hmac(target) {
        return gcs_multipart_put(transport, target, key, bytes, content_type, now).await;
    }
    let base = s3_base(target)?;
    let key_id = config_str(target.config, "access_key_id").unwrap_or("");
    let secret = target
        .secrets
        .get("secret_access_key")
        .ok_or_else(|| StorageError::permanent("Set the access key ID and secret access key."))?;
    if key_id.is_empty() {
        return Err(StorageError::permanent(
            "Set the access key ID and secret access key.",
        ));
    }
    let url = object_url(target, key)?;
    let signed = sign_v4(
        "PUT",
        &url,
        &[("content-type", content_type.to_owned())],
        &sha256_hex(bytes),
        key_id,
        secret,
        &base.region,
        "s3",
        now,
    )?;
    let response = send_bytes(
        transport,
        target,
        s3_name(target),
        "PUT",
        &url,
        signed.headers,
        bytes.to_vec(),
    )
    .await?;
    if !(200..300).contains(&response.status) {
        return Err(bytes_err(s3_name(target), &response));
    }
    Ok(())
}

/// One XML-API request for multipart uploads (S3, R2, GCS with an HMAC key).
#[allow(clippy::too_many_arguments)]
async fn multipart_request(
    transport: &dyn ExportTransport,
    target: &StorageTarget<'_>,
    method: &str,
    key: &str,
    query: &str,
    body: Vec<u8>,
    extra_headers: Vec<(String, String)>,
    now: DateTime<Utc>,
) -> Result<HttpBytesResponse, StorageError> {
    if target.destination == "gcs" && !is_gcs_hmac(target) {
        // A service account uploads through the JSON API (a multipart request or a resumable
        // session), never this XML-API signature.
        return Err(StorageError::permanent(
            "Google Cloud Storage service-account uploads use the JSON API, not the XML API.",
        ));
    }
    let base = s3_base(target)?;
    let key_id = config_str(target.config, "access_key_id").unwrap_or("");
    let secret = target
        .secrets
        .get("secret_access_key")
        .ok_or_else(|| StorageError::permanent("Set the access key ID and secret access key."))?;
    if key_id.is_empty() {
        return Err(StorageError::permanent(
            "Set the access key ID and secret access key.",
        ));
    }
    let url = format!("{}{query}", object_url(target, key)?);
    let mut headers: Vec<(&str, String)> = extra_headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.clone()))
        .collect();
    if method == "PUT" || method == "POST" {
        headers.push(("content-length", body.len().to_string()));
    }
    let signed = sign_v4(
        method,
        &url,
        &headers,
        &sha256_hex(&body),
        key_id,
        secret,
        &base.region,
        "s3",
        now,
    )?;
    let response = send_bytes(
        transport,
        target,
        s3_name(target),
        method,
        &url,
        signed.headers,
        body,
    )
    .await?;
    if !(200..300).contains(&response.status) {
        return Err(bytes_err(s3_name(target), &response));
    }
    Ok(response)
}

/// `createMultipart`: the upload id.
async fn create_multipart(
    transport: &dyn ExportTransport,
    target: &StorageTarget<'_>,
    key: &str,
    content_type: &str,
    now: DateTime<Utc>,
) -> Result<String, StorageError> {
    let response = multipart_request(
        transport,
        target,
        "POST",
        key,
        "?uploads",
        Vec::new(),
        vec![("content-type".to_owned(), content_type.to_owned())],
        now,
    )
    .await?;
    let text = String::from_utf8_lossy(&response.body);
    let id = Regex::new(r"<UploadId>([^<]+)</UploadId>")
        .ok()
        .and_then(|pattern| pattern.captures(&text))
        .and_then(|captures| captures.get(1))
        .map(|matched| matched.as_str().to_owned());
    id.ok_or_else(|| StorageError {
        message: format!("{} did not return an upload ID.", s3_name(target)),
        transient: true,
        status: None,
    })
}

/// `uploadPart`: sends one part and returns its ETag.
async fn upload_part(
    transport: &dyn ExportTransport,
    target: &StorageTarget<'_>,
    key: &str,
    upload_id: &str,
    n: usize,
    bytes: &[u8],
    now: DateTime<Utc>,
) -> Result<String, StorageError> {
    let query = format!(
        "?partNumber={n}&uploadId={}",
        encode_uri_component_segment(upload_id)
    );
    let response = multipart_request(
        transport,
        target,
        "PUT",
        key,
        &query,
        bytes.to_vec(),
        Vec::new(),
        now,
    )
    .await?;
    response
        .header("etag")
        .map(str::to_owned)
        .ok_or_else(|| StorageError {
            message: format!("{} did not return an ETag for part {n}.", s3_name(target)),
            transient: true,
            status: None,
        })
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `completeMultipart`: the parts, in order.
async fn complete_multipart(
    transport: &dyn ExportTransport,
    target: &StorageTarget<'_>,
    key: &str,
    upload_id: &str,
    etags: &[String],
    now: DateTime<Utc>,
) -> Result<(), StorageError> {
    let body = format!(
        "<CompleteMultipartUpload>{}</CompleteMultipartUpload>",
        etags
            .iter()
            .enumerate()
            .map(|(index, etag)| format!(
                "<Part><PartNumber>{}</PartNumber><ETag>{}</ETag></Part>",
                index + 1,
                xml_escape(etag)
            ))
            .collect::<Vec<_>>()
            .join("")
    );
    let query = format!("?uploadId={}", encode_uri_component_segment(upload_id));
    let response = multipart_request(
        transport,
        target,
        "POST",
        key,
        &query,
        body.into_bytes(),
        vec![("content-type".to_owned(), "application/xml".to_owned())],
        now,
    )
    .await?;
    let text = String::from_utf8_lossy(&response.body);
    if let Some(captures) = Regex::new(r"<Error>[\s\S]*?<Code>([^<]+)</Code>")
        .ok()
        .and_then(|pattern| pattern.captures(&text))
    {
        let code = captures
            .get(1)
            .map(|matched| matched.as_str())
            .unwrap_or("Unknown");
        return Err(StorageError {
            message: format!("{} could not finish the upload ({code}).", s3_name(target)),
            transient: code == "InternalError" || code == "SlowDown",
            status: None,
        });
    }
    Ok(())
}

/// `abortMultipart`: best effort, so a failed run leaves no half-written upload behind.
async fn abort_multipart(
    transport: &dyn ExportTransport,
    target: &StorageTarget<'_>,
    key: &str,
    upload_id: &str,
    now: DateTime<Utc>,
) {
    let query = format!("?uploadId={}", encode_uri_component_segment(upload_id));
    let _ = multipart_request(
        transport,
        target,
        "DELETE",
        key,
        &query,
        Vec::new(),
        Vec::new(),
        now,
    )
    .await;
}

/// `azureBlockId`: base64 of `fr-block-NNNNNN`, all ids the same length.
fn azure_block_id(n: usize) -> String {
    BASE64.encode(format!("fr-block-{n:06}"))
}

/// `putBlock`: one uncommitted Azure block.
async fn put_block(
    transport: &dyn ExportTransport,
    target: &StorageTarget<'_>,
    key: &str,
    n: usize,
    bytes: &[u8],
    now: DateTime<Utc>,
) -> Result<(), StorageError> {
    let connection_string = target
        .secrets
        .get("connection_string")
        .ok_or_else(|| StorageError::permanent("Set the storage account connection string."))?;
    let account = parse_connection_string(connection_string).map_err(StorageError::permanent)?;
    let container = config_str(target.config, "bucket").unwrap_or("");
    if container.is_empty() {
        return Err(StorageError::permanent("Set the container name."));
    }
    let url = format!(
        "{}?comp=block&blockid={}",
        azure_url(&account, container, Some(key)),
        encode_uri_component_segment(&azure_block_id(n))
    );
    let headers = azure_headers(
        &account,
        "PUT",
        &url,
        &[("content-length", bytes.len().to_string())],
        now,
    )?;
    let response = send_bytes(
        transport,
        target,
        "Azure Blob Storage",
        "PUT",
        &url,
        headers,
        bytes.to_vec(),
    )
    .await?;
    if !(200..300).contains(&response.status) {
        return Err(bytes_err("Azure Blob Storage", &response));
    }
    Ok(())
}

/// `putBlockList`: commits the blocks as one blob.
async fn put_block_list(
    transport: &dyn ExportTransport,
    target: &StorageTarget<'_>,
    key: &str,
    count: usize,
    content_type: &str,
    now: DateTime<Utc>,
) -> Result<(), StorageError> {
    let connection_string = target
        .secrets
        .get("connection_string")
        .ok_or_else(|| StorageError::permanent("Set the storage account connection string."))?;
    let account = parse_connection_string(connection_string).map_err(StorageError::permanent)?;
    let container = config_str(target.config, "bucket").unwrap_or("");
    if container.is_empty() {
        return Err(StorageError::permanent("Set the container name."));
    }
    let url = format!(
        "{}?comp=blocklist",
        azure_url(&account, container, Some(key))
    );
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><BlockList>{}</BlockList>",
        (1..=count)
            .map(|n| format!("<Latest>{}</Latest>", azure_block_id(n)))
            .collect::<Vec<_>>()
            .join("")
    )
    .into_bytes();
    let headers = azure_headers(
        &account,
        "PUT",
        &url,
        &[
            ("content-length", body.len().to_string()),
            ("content-type", "application/xml".to_owned()),
            ("x-ms-blob-content-type", content_type.to_owned()),
        ],
        now,
    )?;
    let response = send_bytes(
        transport,
        target,
        "Azure Blob Storage",
        "PUT",
        &url,
        headers,
        body,
    )
    .await?;
    if !(200..300).contains(&response.status) {
        return Err(bytes_err("Azure Blob Storage", &response));
    }
    Ok(())
}

// ---- The run --------------------------------------------------------------------------------

/// One run's files, as `export_runs.files` stores them.
fn file_entry(table: &str, key: &str, rows: usize, bytes: usize, chunks: Option<usize>) -> Value {
    let mut entry = json!({ "table": table, "key": key, "rows": rows, "bytes": bytes });
    if let Some(chunks) = chunks {
        entry["chunks"] = json!(chunks);
    }
    entry
}

/// What a data export tick may use. Tests pass fakes; the adapters pass the deployment's seams.
pub struct DataExportOptions<'a> {
    pub transport: Option<&'a dyn ExportTransport>,
    pub mailer: Option<&'a dyn crate::state::Mailer>,
    /// Where email exports keep their files. `None` uses the database's `archive_blobs` fallback.
    pub store: Option<&'a dyn fr_db::archive::ArchiveBlobs>,
    pub public_url: &'a str,
    pub link_material: Option<&'a str>,
    pub secret_key: Option<&'a fr_secrets::SecretKey>,
    pub strict_urls: bool,
    /// Rows per page (tests); `None` uses [`fr_db::data_exports::PAGE`].
    pub page_rows: Option<usize>,
    /// The smallest multipart part (tests); `None` uses 5 MiB.
    pub min_part_bytes: Option<usize>,
    /// Runs worked per tick (`processExportRuns`'s limit).
    pub limit: usize,
    /// Rows per split file (tests); `None` uses 10,000 (`PART_ROWS`).
    pub part_rows: Option<usize>,
    /// No new file starts after this many milliseconds of the tick (`budgetMs`, 20 s by default).
    pub budget_ms: u64,
    /// Milliseconds on a monotonic clock, to measure the budget (`Date.now()` in a Worker,
    /// `Instant` natively). `None` never stops a run early.
    pub clock_ms: Option<&'a (dyn Fn() -> f64 + Send + Sync)>,
}

impl Default for DataExportOptions<'_> {
    fn default() -> Self {
        Self {
            transport: None,
            mailer: None,
            store: None,
            public_url: "http://localhost:8787",
            link_material: None,
            secret_key: None,
            strict_urls: false,
            page_rows: None,
            min_part_bytes: None,
            limit: 5,
            part_rows: None,
            budget_ms: 20_000,
            clock_ms: None,
        }
    }
}

/// What one tick did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DataExportTickReport {
    pub queued: usize,
    pub worked: usize,
    pub pruned: usize,
}

/// The archive store a tick writes email files to.
enum TickStore<'a> {
    Shared(&'a dyn fr_db::archive::ArchiveBlobs),
    Db(fr_db::archive::DbArchiveStore<'a>),
}

impl TickStore<'_> {
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), fr_db::models::QueryError> {
        match self {
            Self::Shared(store) => store.put(key, bytes).await,
            Self::Db(store) => store.put(key, bytes).await,
        }
    }

    async fn delete_prefix(&self, prefix: &str) -> Result<u64, fr_db::models::QueryError> {
        match self {
            Self::Shared(store) => store.delete_prefix(prefix).await,
            Self::Db(store) => store.delete_prefix(prefix).await,
        }
    }
}

/// The job's `columns` selection for one table, in the shape [`columns_for`] takes.
fn selected_columns(job: &ExportJobRow, table: &str) -> Vec<String> {
    job.columns
        .get(table)
        .and_then(Value::as_array)
        .map(|names| {
            names
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Reads every page of one table for the run's window.
async fn read_table(
    client: &fr_db::Client,
    project_id: &str,
    table: &str,
    window: &fr_db::data_exports::ExportWindow,
    page_rows: usize,
) -> Result<Vec<fr_db::data_exports::ExportRow>, String> {
    let mut out = Vec::new();
    let mut cursor: Option<fr_db::data_exports::ExportCursor> = None;
    loop {
        let page = fr_db::data_exports::read_page(
            client,
            project_id,
            table,
            window,
            cursor.as_ref(),
            page_rows,
        )
        .await
        .map_err(|error| error.to_string())?;
        out.extend(page.rows);
        match page.next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(out)
}

/// Reads up to `max_rows` rows of one table from `cursor`: the rows and where the next read starts
/// (`None` at the end of the table).
async fn read_chunk(
    client: &fr_db::Client,
    project_id: &str,
    table: &str,
    window: &fr_db::data_exports::ExportWindow,
    mut cursor: Option<fr_db::data_exports::ExportCursor>,
    page_rows: usize,
    max_rows: usize,
) -> Result<
    (
        Vec<fr_db::data_exports::ExportRow>,
        Option<fr_db::data_exports::ExportCursor>,
    ),
    String,
> {
    let mut out = Vec::new();
    loop {
        let limit = page_rows.min(max_rows - out.len()).max(1);
        let page = fr_db::data_exports::read_page(
            client,
            project_id,
            table,
            window,
            cursor.as_ref(),
            limit,
        )
        .await
        .map_err(|error| error.to_string())?;
        out.extend(page.rows);
        cursor = page.next;
        if cursor.is_none() || out.len() >= max_rows {
            return Ok((out, cursor));
        }
    }
}

/// Where a run stopped (`ExportProgress`): the table index, the page cursor inside it and the last
/// part written. Saved after every file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct RunProgress {
    table: usize,
    cursor: Option<fr_db::data_exports::ExportCursor>,
    part: usize,
}

impl RunProgress {
    fn from_json(value: Option<&Value>) -> Self {
        let Some(value) = value.filter(|value| value.is_object()) else {
            return Self::default();
        };
        let cursor = value.get("cursor").and_then(|cursor| {
            Some(fr_db::data_exports::ExportCursor {
                t: cursor.get("t")?.as_str()?.to_owned(),
                id: cursor.get("id")?.as_str()?.to_owned(),
            })
        });
        Self {
            table: value.get("table").and_then(Value::as_u64).unwrap_or(0) as usize,
            cursor,
            part: value.get("part").and_then(Value::as_u64).unwrap_or(0) as usize,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "table": self.table,
            "cursor": self.cursor.as_ref().map(|cursor| json!({ "t": cursor.t, "id": cursor.id })),
            "part": self.part,
        })
    }

    fn next_table(&self) -> Self {
        Self {
            table: self.table + 1,
            cursor: None,
            part: 0,
        }
    }
}

/// Adds file entries, replacing one with the same key (a file a retried tick wrote again).
fn upsert_files(files: &mut Vec<Value>, written: Vec<Value>) {
    for entry in written {
        let key = entry.get("key").cloned();
        match files
            .iter_mut()
            .find(|file| file.get("key") == key.as_ref())
        {
            Some(file) => *file = entry,
            None => files.push(entry),
        }
    }
}

/// Writes one table's rows as files and uploads them. Returns the file entries.
#[allow(clippy::too_many_arguments)]
async fn write_table(
    transport: Option<&dyn ExportTransport>,
    target: Option<&StorageTarget<'_>>,
    store: Option<&TickStore<'_>>,
    job: &ExportJobRow,
    run: &ExportRunRow,
    table: &str,
    rows: &[fr_db::data_exports::ExportRow],
    first_part: usize,
    min_part: usize,
    now: DateTime<Utc>,
) -> Result<Vec<Value>, StorageError> {
    let selected = selected_columns(job, table);
    let columns = columns_for(table, Some(&selected));
    let prefix = config_str(&job.destination_config, "prefix");
    let mut files = Vec::new();
    let split = job.split_files || job.format == "parquet";
    let chunks: Vec<&[fr_db::data_exports::ExportRow]> = if split {
        if rows.is_empty() {
            vec![&rows[..0]]
        } else {
            rows.chunks(PART_ROWS).collect()
        }
    } else {
        vec![rows]
    };
    for (index, chunk) in chunks.into_iter().enumerate() {
        let part = first_part + index;
        let encoded = if job.format == "parquet" {
            encode_parquet(&columns, chunk)
        } else {
            encode_csv(&job.compression, &columns, chunk, true)?
        };
        let key = fr_db::data_exports::object_key(
            prefix,
            table,
            run.window_end,
            if split { part } else { 1 },
            encoded.extension,
        );
        let row_count = chunk.len();
        let byte_count = encoded.bytes.len();
        if job.destination == "email" {
            let store = store.ok_or_else(|| {
                StorageError::permanent("No file store is configured for email exports.")
            })?;
            let file_key = email_file_key(&job.project_id, &job.id, &run.id, &key);
            if encoded.bytes.len() <= min_part {
                store
                    .put(&file_key, &encoded.bytes)
                    .await
                    .map_err(|error| StorageError::permanent(error.to_string()))?;
                files.push(file_entry(table, &key, row_count, byte_count, None));
            } else {
                let pieces: Vec<&[u8]> = encoded.bytes.chunks(min_part).collect();
                for (index, piece) in pieces.iter().enumerate() {
                    store
                        .put(&email_piece_key(&file_key, index + 1), piece)
                        .await
                        .map_err(|error| StorageError::permanent(error.to_string()))?;
                }
                files.push(file_entry(
                    table,
                    &key,
                    row_count,
                    byte_count,
                    Some(pieces.len()),
                ));
            }
            continue;
        }
        let transport = transport.ok_or_else(|| {
            StorageError::permanent(
                "This server has no network transport configured for data exports.",
            )
        })?;
        let target = target.expect("a non-email destination has a storage target");
        match job.destination.as_str() {
            "azure" if encoded.bytes.len() > min_part => {
                let pieces: Vec<&[u8]> = encoded.bytes.chunks(min_part).collect();
                for (index, piece) in pieces.iter().enumerate() {
                    put_block(transport, target, &key, index + 1, piece, now).await?;
                }
                put_block_list(
                    transport,
                    target,
                    &key,
                    pieces.len(),
                    encoded.content_type,
                    now,
                )
                .await?;
            }
            "gcs" if encoded.bytes.len() > min_part && !is_gcs_hmac(target) => {
                gcs_resumable_put(
                    transport,
                    target,
                    &key,
                    &encoded.bytes,
                    encoded.content_type,
                    now,
                )
                .await?;
            }
            "s3" | "r2" | "gcs" if encoded.bytes.len() > min_part => {
                let upload_id =
                    create_multipart(transport, target, &key, encoded.content_type, now).await?;
                let mut etags = Vec::new();
                for (index, piece) in encoded.bytes.chunks(min_part).enumerate() {
                    match upload_part(transport, target, &key, &upload_id, index + 1, piece, now)
                        .await
                    {
                        Ok(etag) => etags.push(etag),
                        Err(error) => {
                            // A failed run leaves no half-written upload behind.
                            abort_multipart(transport, target, &key, &upload_id, now).await;
                            return Err(error);
                        }
                    }
                }
                if let Err(error) =
                    complete_multipart(transport, target, &key, &upload_id, &etags, now).await
                {
                    // A tick that died after completing left the object there.
                    if error.status != Some(404) {
                        abort_multipart(transport, target, &key, &upload_id, now).await;
                        return Err(error);
                    }
                }
            }
            _ => {
                put_object(
                    transport,
                    target,
                    &key,
                    &encoded.bytes,
                    encoded.content_type,
                    now,
                )
                .await?;
            }
        }
        files.push(file_entry(table, &key, row_count, byte_count, None));
    }
    Ok(files)
}

/// `sendExportEmail`: the links to every recipient who is still a project member.
async fn send_export_email(
    client: &fr_db::Client,
    options: &DataExportOptions<'_>,
    job: &ExportJobRow,
    run: &ExportRunRow,
    files: &[Value],
    now: DateTime<Utc>,
) -> Result<(usize, usize), StorageError> {
    let members: std::collections::BTreeSet<String> =
        fr_db::data_exports::project_member_emails(client, &job.project_id)
            .await
            .map_err(|error| StorageError::transient(error.to_string()))?
            .into_iter()
            .collect();
    let recipients: Vec<String> = job
        .destination_config
        .get("recipients")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(|value| value.to_lowercase())
                .filter(|value| members.contains(value))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect()
        })
        .unwrap_or_default();
    if recipients.is_empty() {
        return Ok((0, 0));
    }
    let Some(material) = options.link_material else {
        return Err(StorageError::permanent(
            "Set FULLREVENUE_ENCRYPTION_KEY or FULLREVENUE_SIGNING_KEY so download links can be signed.",
        ));
    };
    let Some(mailer) = options.mailer else {
        return Ok((recipients.len(), 0));
    };
    let project_name: String = client
        .query_opt(
            "select name from projects where id = $1",
            &[&job.project_id],
        )
        .await
        .map_err(|error| StorageError::transient(error.to_string()))?
        .map(|row| row.get("name"))
        .unwrap_or_else(|| job.project_id.clone());
    let base = options.public_url.trim_end_matches('/');
    let expires_ms = now.timestamp_millis() + EMAIL_FILE_DAYS * 86_400_000;
    let until = DateTime::from_timestamp_millis(expires_ms)
        .map(|at| at.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default();
    let day = now.format("%Y-%m-%d").to_string();
    let mut lines = Vec::new();
    let mut blocks = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let key = file.get("key").and_then(Value::as_str).unwrap_or("");
        let name = key.rsplit('/').next().unwrap_or(key);
        let rows = file.get("rows").and_then(Value::as_u64).unwrap_or(0);
        let bytes = file.get("bytes").and_then(Value::as_u64).unwrap_or(0);
        let url = format!(
            "{base}/v2/data-exports/download/{}",
            file_token(&run.id, index, expires_ms, material)
        );
        lines.push(format!("{name}: {rows} rows, {bytes} bytes\n{url}"));
        blocks.push(format!(
            "<p><strong>{name}</strong><br>{rows} rows, {bytes} bytes<br><a href=\"{url}\">Download</a></p>"
        ));
    }
    let prefix = config_str(&job.destination_config, "subject_prefix").unwrap_or("");
    let subject = format!(
        "{}{}: data export for {day} ({} {})",
        if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix} ")
        },
        job.name,
        files.len(),
        if files.len() == 1 { "file" } else { "files" }
    );
    let text = format!(
        "FullRevenue finished the scheduled data export {} of {project_name}. Download each file below. The links work until {until} UTC; after that the files are deleted.\n\n{}\n\nOpen the export: {base}/projects/{}/integrations/exports/{}\n\nAnyone with these links can download the files until they expire, so do not forward this email.",
        job.name,
        lines.join("\n\n"),
        job.project_id,
        job.id
    );
    let html = format!(
        "<p>FullRevenue finished the scheduled data export {} of {project_name}. The links work until {until} UTC; after that the files are deleted.</p>{}<p><a href=\"{base}/projects/{}/integrations/exports/{}\">Open the export</a></p><p>Anyone with these links can download the files until they expire, so do not forward this email.</p>",
        job.name,
        blocks.join(""),
        job.project_id,
        job.id
    );
    let mut sent = 0usize;
    for to in &recipients {
        let accepted = mailer
            .send(crate::state::OutgoingMail {
                to: to.clone(),
                subject: subject.clone(),
                text: text.clone(),
                html: html.clone(),
                reply_to: None,
                headers: Vec::new(),
                from_name: None,
                from: None,
            })
            .await
            .unwrap_or(false);
        if accepted {
            sent += 1;
        }
    }
    Ok((recipients.len(), sent))
}

/// Records one failed attempt of a run (`fail` in `run.ts`).
async fn record_failure(
    client: &fr_db::Client,
    run: &ExportRunRow,
    job: &ExportJobRow,
    message: String,
    transient: bool,
    now: DateTime<Utc>,
) {
    let _ = fr_db::data_exports::fail_run(
        client, &run.id, &job.id, &message, transient, &run.files, now,
    )
    .await;
}

/// [`record_failure`] with the files written so far.
#[allow(clippy::too_many_arguments)]
async fn record_failure_with(
    client: &fr_db::Client,
    run: &ExportRunRow,
    job: &ExportJobRow,
    files: &[Value],
    message: String,
    transient: bool,
    now: DateTime<Utc>,
) {
    let _ = fr_db::data_exports::fail_run(
        client,
        &run.id,
        &job.id,
        &message,
        transient,
        &Value::Array(files.to_vec()),
        now,
    )
    .await;
}

/// Works one claimed run: every table, every file, the email, then `succeeded`; a failure records
/// the attempt and lets it retry or end.
async fn work_run(
    client: &fr_db::Client,
    claimed: &fr_db::data_exports::ClaimedRun,
    options: &DataExportOptions<'_>,
    store: &TickStore<'_>,
    now: DateTime<Utc>,
) -> bool {
    let run = &claimed.run;
    let job = &claimed.job;
    if claimed.died && run.attempts >= MAX_ATTEMPTS {
        record_failure(
            client,
            run,
            job,
            "The export stopped before it finished several times (the server ran out of time or memory). Export fewer tables, or contact support.".to_owned(),
            false,
            now,
        )
        .await;
        return true;
    }
    let secrets = match fr_secrets::unseal(job.secrets.as_deref(), options.secret_key) {
        Ok(secrets) => secrets,
        Err(error) => {
            record_failure(client, run, job, error.to_string(), false, now).await;
            return true;
        }
    };
    let target = StorageTarget {
        destination: &job.destination,
        config: &job.destination_config,
        secrets: &secrets,
        strict_urls: options.strict_urls,
    };
    let page_rows = options.page_rows.unwrap_or(fr_db::data_exports::PAGE);
    let min_part = options.min_part_bytes.unwrap_or(MIN_PART_BYTES);
    let part_rows = options.part_rows.unwrap_or(PART_ROWS).max(1);
    let mut files: Vec<Value> = run.files.as_array().cloned().unwrap_or_default();
    let mut progress = RunProgress::from_json(run.progress.as_ref());
    let clock = options.clock_ms;
    let started = clock.map(|clock| clock());
    let over_budget = || match (clock, started) {
        (Some(clock), Some(started)) => clock() - started >= options.budget_ms as f64,
        _ => false,
    };
    // Whether this tick moved the run forward: a tick always writes something before it stops.
    let mut moved = false;
    while progress.table < job.tables.len() {
        if moved && over_budget() {
            // Out of time: carry on from here in the next tick, behind runs already waiting.
            let files = Value::Array(files);
            let _ = fr_db::data_exports::save_run_progress(
                client,
                &run.id,
                &progress.to_json(),
                &files,
            )
            .await;
            let _ = fr_db::data_exports::requeue_run(client, &run.id, &files, now).await;
            return true;
        }
        let table = &job.tables[progress.table];
        let since = if run.mode == "full" {
            None
        } else {
            job.cursor
                .get(table)
                .and_then(Value::as_i64)
                .and_then(DateTime::from_timestamp_millis)
        };
        let window = fr_db::data_exports::ExportWindow {
            since,
            until: run.window_end,
            environment: job.environment.clone(),
        };
        // Parquet and split CSV: one file of at most PART_ROWS rows per step; a single CSV file
        // per table otherwise (a run that started split stays split).
        let split = job.split_files || job.format == "parquet" || progress.part > 0;
        let read = if split {
            read_chunk(
                client,
                &job.project_id,
                table,
                &window,
                progress.cursor.clone(),
                page_rows,
                part_rows,
            )
            .await
        } else {
            read_table(client, &job.project_id, table, &window, page_rows)
                .await
                .map(|rows| (rows, None))
        };
        let (rows, next) = match read {
            Ok(read) => read,
            Err(error) => {
                record_failure_with(client, run, job, &files, error, true, now).await;
                return true;
            }
        };
        // An empty table still gets one file; a table that ends on a file boundary no other.
        if !rows.is_empty() || progress.part == 0 {
            match write_table(
                options.transport,
                if job.destination == "email" {
                    None
                } else {
                    Some(&target)
                },
                Some(store),
                job,
                run,
                table,
                &rows,
                progress.part + 1,
                min_part,
                now,
            )
            .await
            {
                Ok(written) => upsert_files(&mut files, written),
                Err(error) => {
                    record_failure_with(
                        client,
                        run,
                        job,
                        &files,
                        error.message,
                        error.transient,
                        now,
                    )
                    .await;
                    return true;
                }
            }
        }
        progress = match next {
            Some(cursor) if split => RunProgress {
                table: progress.table,
                cursor: Some(cursor),
                part: progress.part + 1,
            },
            _ => progress.next_table(),
        };
        let _ = fr_db::data_exports::save_run_progress(
            client,
            &run.id,
            &progress.to_json(),
            &Value::Array(files.clone()),
        )
        .await;
        moved = true;
    }
    if job.destination == "email" && run.notified_at.is_none() {
        match send_export_email(client, options, job, run, &files, now).await {
            Ok((0, _)) => {
                record_failure_with(
                    client,
                    run,
                    job,
                    &files,
                    "None of the export's recipients is a member of the project any more. Add a recipient who is."
                        .to_owned(),
                    false,
                    now,
                )
                .await;
                return true;
            }
            Ok((_, 0)) => {
                record_failure_with(
                    client,
                    run,
                    job,
                    &files,
                    "The email with the download links could not be sent.".to_owned(),
                    true,
                    now,
                )
                .await;
                return true;
            }
            Ok((_, _)) => {
                let _ = fr_db::data_exports::mark_notified(client, &run.id, now).await;
            }
            Err(error) => {
                record_failure_with(
                    client,
                    run,
                    job,
                    &files,
                    error.message,
                    error.transient,
                    now,
                )
                .await;
                return true;
            }
        }
    }
    let rows: i64 = files
        .iter()
        .filter_map(|file| file.get("rows").and_then(Value::as_u64))
        .map(|rows| rows as i64)
        .sum();
    let bytes: i64 = files
        .iter()
        .filter_map(|file| file.get("bytes").and_then(Value::as_u64))
        .map(|bytes| bytes as i64)
        .sum();
    let mut cursor = job.cursor.as_object().cloned().unwrap_or_default();
    for table in &job.tables {
        cursor.insert(table.clone(), json!(run.window_end.timestamp_millis()));
    }
    let _ = fr_db::data_exports::succeed_run(
        client,
        &run.id,
        &job.id,
        &Value::Array(files),
        rows,
        bytes,
        &Value::Object(cursor),
        now,
    )
    .await;
    true
}

/// `pruneEmailExportFiles`: delete the kept files of email runs finished more than seven days ago.
async fn prune_email_files(
    client: &fr_db::Client,
    store: &TickStore<'_>,
    now: DateTime<Utc>,
) -> usize {
    let Ok(runs) = fr_db::data_exports::email_runs_to_prune(client, now, 20).await else {
        return 0;
    };
    let mut pruned = 0;
    for (run_id, job_id, project_id) in runs {
        let prefix = format!("{}{run_id}/", email_job_prefix(&project_id, &job_id));
        if store.delete_prefix(&prefix).await.is_err() {
            continue;
        }
        if fr_db::data_exports::mark_run_files_deleted(client, &run_id, now)
            .await
            .is_ok()
        {
            pruned += 1;
        }
    }
    pruned
}

/// The scheduled data-export tick: queue the due jobs, work the due runs, prune the expired email
/// files. The Worker cron and the self-hosted interval call this.
pub async fn run_data_export_tick(
    database_url: Option<&str>,
    now: DateTime<Utc>,
    options: &DataExportOptions<'_>,
) -> Result<DataExportTickReport, String> {
    let database_url = database_url.ok_or("no database URL is configured")?;
    let mut client = fr_db::connect(database_url)
        .await
        .map_err(|error| error.to_string())?;
    let queued = fr_db::data_exports::queue_due_exports_paused(&mut client, now)
        .await
        .map_err(|error| error.to_string())?;
    let store = match options.store {
        Some(store) => TickStore::Shared(store),
        None => TickStore::Db(fr_db::archive::DbArchiveStore::new(&client)),
    };
    let due = fr_db::data_exports::due_runs(&client, now, options.limit)
        .await
        .map_err(|error| error.to_string())?;
    let mut worked = 0usize;
    for (run, _) in due {
        let Some(claimed) = fr_db::data_exports::claim_run(&client, &run.id, now)
            .await
            .map_err(|error| error.to_string())?
        else {
            continue;
        };
        if work_run(&client, &claimed, options, &store, now).await {
            worked += 1;
        }
    }
    let pruned = prune_email_files(&client, &store, now).await;
    drop(client);
    Ok(DataExportTickReport {
        queued,
        worked,
        pruned,
    })
}

/// `StorageError::transient`: a storage failure worth another attempt.
impl StorageError {
    fn transient(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            transient: true,
            status: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};
    use fr_db::data_exports::{columns_for, object_key};

    #[test]
    fn the_sigv4_vector_matches_awss_published_example() {
        // AWS's "Example: GET Object" (SigV4 test suite): the canonical request and signature.
        let now = DateTime::parse_from_rfc3339("2013-05-24T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let signed = sign_v4(
            "GET",
            "https://examplebucket.s3.amazonaws.com/test.txt",
            &[("range", "bytes=0-9".to_owned())],
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "AKIAIOSFODNN7EXAMPLE",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            "us-east-1",
            "s3",
            now,
        )
        .unwrap();
        let auth = signed
            .headers
            .iter()
            .find(|(name, _)| name == "authorization")
            .map(|(_, value)| value.clone())
            .unwrap();
        assert_eq!(
            auth,
            "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, \
             SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, \
             Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"
        );
    }

    #[test]
    fn sign_v4_keys_are_percent_encoded_once_per_segment() {
        assert_eq!(
            encode_uri_component_segment("2024-01-02/a b+c.csv.gz"),
            "2024-01-02%2Fa%20b%2Bc.csv.gz"
        );
        assert_eq!(encode_uri_component_segment("a!b(c)"), "a%21b%28c%29");
    }

    #[test]
    fn connection_strings_parse_like_the_typescript() {
        let account = parse_connection_string(
            "DefaultEndpointsProtocol=https;AccountName=acct;AccountKey=Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==;EndpointSuffix=core.windows.net",
        )
        .unwrap();
        assert_eq!(account.blob_endpoint, "https://acct.blob.core.windows.net");
        assert_eq!(account.account_name.as_deref(), Some("acct"));
        assert!(account.account_key.is_some());
        assert!(account.sas.is_none());
        assert_eq!(
            azure_url(&account, "container", Some("2026-09-01/file.csv.gz")),
            "https://acct.blob.core.windows.net/container/2026-09-01/file.csv.gz"
        );

        let sas = parse_connection_string(
            "BlobEndpoint=https://acct.blob.core.windows.net;SharedAccessSignature=?sv=2021&sig=abc",
        )
        .unwrap();
        assert_eq!(sas.sas.as_deref(), Some("sv=2021&sig=abc"));
        assert_eq!(
            azure_url(&sas, "container", None),
            "https://acct.blob.core.windows.net/container?sv=2021&sig=abc"
        );

        assert!(parse_connection_string("BlobEndpoint=ftp://x;AccountName=a").is_err());
        assert!(parse_connection_string("AccountName=acct").is_err());
        assert!(parse_connection_string("AccountName=acct;AccountKey=not-base64").is_err());
        let dev = parse_connection_string("UseDevelopmentStorage=true").unwrap();
        assert_eq!(dev.blob_endpoint, "http://127.0.0.1:10000/devstoreaccount1");
    }

    #[test]
    fn email_tokens_round_trip_and_expire() {
        let now = DateTime::parse_from_rfc3339("2026-09-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let expiry = now.timestamp_millis() + 60_000;
        let token = file_token("exprun_abc123", 2, expiry, "material");
        assert_eq!(
            check_file_token(&token, now, "material"),
            Some(("exprun_abc123".to_owned(), 2))
        );
        assert_eq!(check_file_token(&token, now, "other"), None);
        assert_eq!(
            check_file_token(&token, now + Duration::minutes(10), "material"),
            None
        );
        assert_eq!(check_file_token("nope", now, "material"), None);
    }

    #[test]
    fn column_selections_are_checked_against_the_catalog() {
        let bad = json!({ "transactions": ["nope"] });
        let error = normalize_columns(&bad).unwrap_err();
        assert_eq!(
            error.message,
            "columns.transactions: \"nope\" is not a column of transactions."
        );
        assert_eq!(error.param.as_deref(), Some("columns.transactions"));

        let unknown = json!({ "nope": [] });
        let error = normalize_columns(&unknown).unwrap_err();
        assert!(
            error
                .message
                .starts_with("columns.nope: there is no table nope. Tables: transactions"),
            "{}",
            error.message
        );

        let ordered = normalize_columns(&json!({
            "customers": ["updated_at", "country", "country"],
            "events": []
        }))
        .unwrap();
        assert_eq!(ordered, json!({ "customers": ["country", "updated_at"] }));
    }

    #[test]
    fn create_defaults_and_export_shape_follow_the_typescript() {
        let job = ExportJobRow {
            id: "export_abc".to_owned(),
            project_id: "proj_1".to_owned(),
            name: "S3 export".to_owned(),
            enabled: true,
            destination: "s3".to_owned(),
            destination_config: json!({ "bucket": "b", "region": "eu-west-1" }),
            secrets: Some("v1:x".to_owned()),
            secret_hints: json!({ "secret_access_key": "…abcd" }),
            format: "csv".to_owned(),
            compression: "gzip".to_owned(),
            schedule: "daily".to_owned(),
            hour_utc: 3,
            weekday: None,
            interval_hours: None,
            mode: "incremental".to_owned(),
            split_files: false,
            tables: vec!["transactions".to_owned()],
            columns: json!({}),
            environment: "both".to_owned(),
            cursor: json!({}),
            next_run_at: Some(Utc.with_ymd_and_hms(2026, 9, 2, 3, 0, 0).unwrap()),
            last_run_at: None,
            consecutive_failures: 0,
            last_error: None,
            created_at: Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap(),
            updated_at: Some(Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap()),
        };
        let shape = export_shape(&job);
        assert_eq!(shape["object"], "data_export");
        assert_eq!(shape["environment"], Value::Null);
        assert_eq!(shape["config"]["bucket"], "b");
        assert_eq!(shape["config"]["prefix"], Value::Null);
        assert_eq!(
            shape["credentials"]["secret_access_key"]["configured"],
            true
        );
        assert_eq!(shape["credentials"]["secret_access_key"]["hint"], "…abcd");
        assert_eq!(
            shape["next_run_at"],
            json!(
                Utc.with_ymd_and_hms(2026, 9, 2, 3, 0, 0)
                    .unwrap()
                    .timestamp_millis()
            )
        );
    }

    #[test]
    fn the_column_catalog_answers_every_table_and_column() {
        let items = EXPORT_TABLES.len();
        assert_eq!(items, 6);
        assert_eq!(
            columns("paywall_events").unwrap()[0],
            ("id", fr_db::data_exports::ColumnType::String)
        );
        let names: Vec<&str> = columns_for("customers", None)
            .iter()
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(names.first(), Some(&"rc_original_app_user_id"));
        assert_eq!(names.last(), Some(&"updated_at"));
    }

    #[test]
    fn object_keys_are_shared_with_the_runner() {
        let end = Utc.with_ymd_and_hms(2026, 9, 1, 3, 0, 0).unwrap();
        assert_eq!(
            object_key(Some("exports"), "events", end, 1, "csv.gz"),
            "exports/2026-09-01/events_20260901T030000Z.csv.gz"
        );
    }
    // ---- The execution half ----------------------------------------------------------------

    use crate::webhook_delivery::{
        ExportBytesFuture, ExportFuture, HttpBytesRequest, HttpBytesResponse, HttpResponse,
    };
    use fr_db::data_exports::{ColumnType, ExportRow, ExportValue};
    use std::collections::VecDeque;
    use std::sync::Mutex;

    fn row(values: &[(&'static str, ExportValue)]) -> ExportRow {
        let mut row = ExportRow::new();
        for (name, value) in values {
            row.set(name, value.clone());
        }
        row
    }

    #[test]
    fn csv_golden_bytes_quote_commas_newlines_nulls_json_and_times() {
        let columns: &[(&'static str, ColumnType)] = &[
            ("text", ColumnType::String),
            ("empty", ColumnType::String),
            ("flag", ColumnType::Bool),
            ("count", ColumnType::Int),
            ("ratio", ColumnType::Float),
            ("at", ColumnType::Timestamp),
            ("payload", ColumnType::Json),
        ];
        let at = Utc.with_ymd_and_hms(2026, 9, 1, 3, 4, 5).unwrap();
        let rows = vec![row(&[
            (
                "text",
                ExportValue::Text("he said \"hi\", ok\nnext".to_owned()),
            ),
            ("empty", ExportValue::Null),
            ("flag", ExportValue::Bool(true)),
            ("count", ExportValue::Int(7)),
            ("ratio", ExportValue::Float(1.5)),
            ("at", ExportValue::Timestamp(at)),
            ("payload", ExportValue::Json("{\"k\":\"v,1\"}".to_owned())),
        ])];
        assert_eq!(
            to_csv(columns, &rows, true),
            "text,empty,flag,count,ratio,at,payload\r\n\
             \"he said \"\"hi\"\", ok\nnext\",,true,7,1.5,2026-09-01 03:04:05,\"{\"\"k\"\":\"\"v,1\"\"}\"\r\n"
        );
    }

    #[test]
    fn an_empty_table_is_a_header_only_file() {
        let columns: &[(&'static str, ColumnType)] =
            &[("id", ColumnType::String), ("at", ColumnType::Timestamp)];
        assert_eq!(to_csv(columns, &[], true), "id,at\r\n");
    }

    #[test]
    fn javascript_numbers_print_without_a_trailing_zero() {
        assert_eq!(js_number(0.0), "0");
        assert_eq!(js_number(-0.0), "0");
        assert_eq!(js_number(12.0), "12");
        assert_eq!(js_number(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(js_number(1e21), "1e+21");
        assert_eq!(js_number(1.0 / 3.0), "0.3333333333333333");
    }

    fn export_job(destination: &str, config: Value) -> ExportJobRow {
        ExportJobRow {
            id: "export_test".to_owned(),
            project_id: "proj_test".to_owned(),
            name: "Test export".to_owned(),
            enabled: true,
            destination: destination.to_owned(),
            destination_config: config,
            secrets: None,
            secret_hints: json!({}),
            format: "csv".to_owned(),
            compression: "none".to_owned(),
            schedule: "daily".to_owned(),
            hour_utc: 3,
            weekday: None,
            interval_hours: None,
            mode: "full".to_owned(),
            split_files: false,
            tables: vec!["events".to_owned()],
            columns: json!({}),
            environment: "both".to_owned(),
            cursor: json!({}),
            next_run_at: None,
            last_run_at: None,
            consecutive_failures: 0,
            last_error: None,
            created_at: Utc.with_ymd_and_hms(2026, 9, 1, 0, 0, 0).unwrap(),
            updated_at: None,
        }
    }

    fn export_run() -> ExportRunRow {
        ExportRunRow {
            id: "exprun_test".to_owned(),
            job_id: "export_test".to_owned(),
            status: "running".to_owned(),
            trigger: "manual".to_owned(),
            mode: "full".to_owned(),
            window_start: None,
            window_end: Utc.with_ymd_and_hms(2026, 9, 1, 3, 0, 0).unwrap(),
            attempts: 0,
            next_attempt_at: Utc.with_ymd_and_hms(2026, 9, 1, 3, 0, 0).unwrap(),
            files: json!([]),
            progress: None,
            rows: 0,
            bytes: 0,
            error: None,
            started_at: None,
            finished_at: None,
            notified_at: None,
            files_deleted_at: None,
            created_at: Utc.with_ymd_and_hms(2026, 9, 1, 3, 0, 0).unwrap(),
        }
    }

    type UploadAnswer = (u16, Vec<u8>, Vec<(String, String)>);

    #[derive(Default)]
    struct FakeUploads {
        requests: Mutex<Vec<HttpBytesRequest>>,
        answers: Mutex<VecDeque<UploadAnswer>>,
    }

    impl FakeUploads {
        fn with_answers(answers: Vec<UploadAnswer>) -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
                answers: Mutex::new(answers.into()),
            }
        }

        fn requests(&self) -> Vec<HttpBytesRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl ExportTransport for FakeUploads {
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
            let answer = self.answers.lock().unwrap().pop_front().unwrap_or_else(|| {
                if request.url.contains("?uploads") {
                    (200, b"<UploadId>upload-1</UploadId>".to_vec(), Vec::new())
                } else if request.url.contains("partNumber=") {
                    (
                        200,
                        Vec::new(),
                        vec![("etag".to_owned(), "\"etag\"".to_owned())],
                    )
                } else {
                    (200, Vec::new(), Vec::new())
                }
            });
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

    fn target_config(destination: &str) -> Value {
        match destination {
            "s3" => json!({ "bucket": "bucket", "region": "eu-west-1", "access_key_id": "AKIA" }),
            "r2" => {
                json!({ "bucket": "bucket", "account_id": "0123456789abcdef0123456789abcdef", "access_key_id": "AKIA" })
            }
            "gcs" => {
                json!({ "bucket": "bucket", "credential_type": "hmac", "access_key_id": "AKIA" })
            }
            "azure" => json!({ "bucket": "container" }),
            _ => json!({}),
        }
    }

    fn target_secrets(destination: &str) -> SecretMap {
        let mut secrets = SecretMap::new();
        if destination == "azure" {
            secrets.insert(
                "connection_string".to_owned(),
                "DefaultEndpointsProtocol=https;AccountName=acct;AccountKey=Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==;EndpointSuffix=core.windows.net".to_owned(),
            );
        } else {
            secrets.insert("secret_access_key".to_owned(), "secret".to_owned());
        }
        secrets
    }

    fn sample_rows() -> Vec<ExportRow> {
        (0..4)
            .map(|n| {
                row(&[
                    ("event_id", ExportValue::Text(format!("evt_{n}"))),
                    ("payload", ExportValue::Json(format!("{{\"n\":{n}}}"))),
                ])
            })
            .collect()
    }

    #[tokio::test]
    async fn s3_uploads_in_multipart_parts_with_a_sigv4_signature() {
        let fake = FakeUploads::default();
        let secrets = target_secrets("s3");
        let config = target_config("s3");
        let job = export_job("s3", config.clone());
        let run = export_run();
        let target = StorageTarget {
            destination: "s3",
            config: &config,
            secrets: &secrets,
            strict_urls: false,
        };
        let files = write_table(
            Some(&fake),
            Some(&target),
            None,
            &job,
            &run,
            "events",
            &sample_rows(),
            1,
            10,
            run.window_end,
        )
        .await
        .expect("the upload succeeds");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["rows"], 4);
        assert!(files[0]["bytes"].as_u64().unwrap() > 10);

        let requests = fake.requests();
        assert_eq!(requests[0].method, "POST");
        assert!(
            requests[0]
                .url
                .ends_with("/2026-09-01/events_20260901T030000Z.csv?uploads")
        );
        assert!(
            requests[0]
                .url
                .starts_with("https://bucket.s3.eu-west-1.amazonaws.com/")
        );
        let authorization = requests[0]
            .headers
            .iter()
            .find(|(name, _)| name == "authorization")
            .map(|(_, value)| value.clone())
            .unwrap();
        assert!(
            authorization.starts_with(
                "AWS4-HMAC-SHA256 Credential=AKIA/20260901/eu-west-1/s3/aws4_request,"
            )
        );
        assert!(requests[1].url.contains("partNumber=1&uploadId=upload-1"));
        assert!(requests[2].url.contains("partNumber=2&uploadId=upload-1"));
        let complete = requests.last().unwrap();
        assert!(complete.url.ends_with("?uploadId=upload-1"));
        let body = String::from_utf8(complete.body.clone()).unwrap();
        assert!(body.contains("<PartNumber>1</PartNumber><ETag>&quot;etag&quot;</ETag>"));
        assert!(body.contains("<PartNumber>2</PartNumber>"));
    }

    #[tokio::test]
    async fn gcs_hmac_signs_the_xml_api_with_the_auto_region() {
        let fake = FakeUploads::default();
        let secrets = target_secrets("gcs");
        let config = target_config("gcs");
        let job = export_job("gcs", config.clone());
        let run = export_run();
        let target = StorageTarget {
            destination: "gcs",
            config: &config,
            secrets: &secrets,
            strict_urls: false,
        };
        write_table(
            Some(&fake),
            Some(&target),
            None,
            &job,
            &run,
            "events",
            &sample_rows(),
            1,
            10,
            run.window_end,
        )
        .await
        .expect("the upload succeeds");
        let requests = fake.requests();
        assert!(requests.iter().any(|request| {
            request
                .url
                .starts_with("https://storage.googleapis.com/bucket/")
        }));
        let authorization = requests[0]
            .headers
            .iter()
            .find(|(name, _)| name == "authorization")
            .map(|(_, value)| value.clone())
            .unwrap();
        assert!(authorization.contains("/20260901/auto/s3/aws4_request"));
    }

    #[tokio::test]
    async fn azure_uploads_blocks_then_commits_the_block_list() {
        let fake = FakeUploads::default();
        let secrets = target_secrets("azure");
        let config = target_config("azure");
        let job = export_job("azure", config.clone());
        let run = export_run();
        let target = StorageTarget {
            destination: "azure",
            config: &config,
            secrets: &secrets,
            strict_urls: false,
        };
        write_table(
            Some(&fake),
            Some(&target),
            None,
            &job,
            &run,
            "events",
            &sample_rows(),
            1,
            10,
            run.window_end,
        )
        .await
        .expect("the upload succeeds");
        let requests = fake.requests();
        assert!(requests[0].url.contains("?comp=block&blockid="));
        assert!(
            requests[0]
                .url
                .contains("https://acct.blob.core.windows.net/container/")
        );
        assert!(
            requests[0]
                .headers
                .iter()
                .any(|(name, _)| name == "x-ms-blob-type" || name == "x-ms-date")
        );
        let last = requests.last().unwrap();
        assert!(last.url.ends_with("?comp=blocklist"));
        let body = String::from_utf8(last.body.clone()).unwrap();
        assert!(body.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?><BlockList>"));
        assert!(body.contains("<Latest>ZnItYmxvY2stMDAwMDAx</Latest>"));
    }

    #[tokio::test]
    async fn a_refused_upload_is_a_permanent_failure() {
        let fake = FakeUploads::with_answers(vec![(
            403,
            b"<Error><Code>AccessDenied</Code></Error>".to_vec(),
            Vec::new(),
        )]);
        let secrets = target_secrets("s3");
        let config = target_config("s3");
        let job = export_job("s3", config.clone());
        let run = export_run();
        let target = StorageTarget {
            destination: "s3",
            config: &config,
            secrets: &secrets,
            strict_urls: false,
        };
        let error = write_table(
            Some(&fake),
            Some(&target),
            None,
            &job,
            &run,
            "events",
            &sample_rows(),
            1,
            usize::MAX,
            run.window_end,
        )
        .await
        .expect_err("403 is a failure");
        assert!(!error.transient);
        assert_eq!(error.status, Some(403));
        assert!(error.message.contains("AccessDenied"));
    }

    // ---- GCS service-account exports -------------------------------------------------------------

    /// A throwaway RSA key, generated for these tests only: the assertion signature needs a real
    /// PKCS#8 key, and no test key belongs in the shared fixtures.
    const TEST_RSA_PRIVATE_KEY: &str = r#"-----BEGIN PRIVATE KEY-----
MIIEvAIBADANBgkqhkiG9w0BAQEFAASCBKYwggSiAgEAAoIBAQCyEBA4CLA7EnaO
WyNjOtEzNqyxz6IUcRFxpKIe5H+wrcUxS8u0lEAa7CM5sWzqbL029t9k73uaHy6h
aDPS+PzEIuDdpp1m1KIJm07I4SYq9doj1EHqWfkCv4rkxvJk/Z25eGrbrzlhzIqs
8G3XXYITZL1ULkaD1b1OTmK5I5taLqaJYWN+lxJydKLwlmJNQrPSZJ5mdEA+al4g
hnCRDHZ56gHk6v66nMmUbghmeZEaMidIUL1XY61oLv/NoVZx5J/VeEt+OyZWDy/M
NqtXkfo86Lm+qFqbvIQ9Zvy76NKyPt/7nsgFHOlSqQbEyQLMuiaw7Q/tWSzWIrc/
dIqBcqD1AgMBAAECggEABKHoWhzXwOGtFe0HEajREn0EpyeYtuFuK7+1vAoDzGvo
6mxnY05MEKc+D10vUTX9AjYP/8c/NvZCt05HsuBpawzhPsL761Xy1T8mIJHC9XEp
+K6n/FnU4Z5sFaGbYsc6WD3qwcZgPswce31Rzj2PicOgLVV63iksYKInbVugygrL
asZ7t37u0pYe81Stluaj+46SsPdqL1BPfg8Doe1VfiTHfLbzO8IpimWOo7o0riFO
RqddXM9BBf9E9ZIlmxyQb+wUAK/ZAB1Wb4fdDm3IF318q8Za92UzYphwkr8b+LFc
iSbfAMpXdNqQ2lkKbCAUD/mPFT/oPyK+3p7MKWXlTQKBgQD4+DEqYmRCB2Lz3uLm
BYMivoSwN7Q3uwmeF/xbRLKoH+T9J91jl4AjNGDXfd9R6WAD0ac7U+Zlwyj66vDR
IJ+O9KQo53A1fPVri72g7luu9obPFM+oUzkRSkBBduwjKxJFChLvNUOfrzf8XN5m
ZMgBT7An11x5r7C0E3NJbL0b6wKBgQC3F0jF82lFARL0XntXtSuwlCqqiR9aiLV2
QYTf2thRDsFbmWcZ55gs+QlII3u0tIBl1ZvXki+t21UnJJaE1AWfJOr3+5BHyeKU
hmVu9x/+glqvd2SsA7iiRs8rs4rqtyvR+GRVyOPpNwhIR4AxBrnQFqwBo7ocPxIR
YYHP/bpenwKBgEvhKOroDfJp2ejFt5WvfGYsdrhWYeDSan36hXkzmNfQ0LOvYLQn
ym/wWMuUm2mVnSPM1BEq4v+E2YqP7FFwhfDF8vpcf0BuE0Zx0punyd2rWS7oAtok
czIn1Smemx2k1O6hwV+SdkfG2WNa0pWWhbaQmPmrk42q1Eot22c3cvN9AoGAN+yi
y+QHuY4UbhQV9Lpf9/Wp+qEbtJmhY9ercHz2Kfwpz4LR3TXCY6pFzYUZGh8wQOq4
SWZbre0a23Pvje79MJkkNE7gySy/SsKqZPSTDzhd3s7HL0uLr/WU/jI/MmZ0uhP3
AcT06J1oqDs+yrrVMtxZ+b468LnLGQgBkLhdnt0CgYBV+ebThtjuu9cZbuMnfwmt
RH3CbJTmQiT777vcjjIHmAYG9mnQB3U7UKeLKOVEruuF5s8XRNFXJg2W0lXkWkqP
pbb2iAnaCuW9yY9Q03sQAQGRE2I/AeFWnLdTq9Uk8wQIO9/d/MtvF7LSx0Gzmn21
KPenUdf8GnxQ7rhoxhSoaA==
-----END PRIVATE KEY-----"#;

    const TOKEN_JSON: &str =
        r#"{"access_token":"ya29.test","expires_in":3600,"token_type":"Bearer"}"#;

    fn service_account_json() -> String {
        serde_json::json!({
            "type": "service_account",
            "project_id": "fullrevenue-test",
            "private_key_id": "key-1",
            "private_key": TEST_RSA_PRIVATE_KEY,
            "client_email": "exports@fullrevenue-test.iam.gserviceaccount.com",
            "token_uri": "https://oauth2.googleapis.com/token",
        })
        .to_string()
    }

    fn gcs_service_account_secrets() -> SecretMap {
        let mut secrets = SecretMap::new();
        secrets.insert("service_account_json".to_owned(), service_account_json());
        secrets
    }

    type GcsUpload = (u16, Vec<u8>, Vec<(String, String)>);

    /// Records every call and answers from two queues: a token exchange (text) and uploads (bytes).
    #[derive(Default)]
    struct FakeGcs {
        text: Mutex<VecDeque<(u16, String)>>,
        bytes: Mutex<VecDeque<GcsUpload>>,
        text_requests: Mutex<Vec<HttpRequest>>,
        byte_requests: Mutex<Vec<HttpBytesRequest>>,
    }

    impl FakeGcs {
        /// A token answer first, then the queued answers for the storage calls.
        fn new(answers: Vec<GcsUpload>) -> Self {
            let mut text = VecDeque::new();
            text.push_back((200, TOKEN_JSON.to_owned()));
            Self {
                text: Mutex::new(text),
                bytes: Mutex::new(answers.into()),
                text_requests: Mutex::new(Vec::new()),
                byte_requests: Mutex::new(Vec::new()),
            }
        }

        fn with_text(answers: Vec<(u16, String)>) -> Self {
            Self {
                text: Mutex::new(answers.into()),
                ..Self::default()
            }
        }

        fn text(&self) -> Vec<HttpRequest> {
            self.text_requests.lock().unwrap().clone()
        }

        fn uploads(&self) -> Vec<HttpBytesRequest> {
            self.byte_requests.lock().unwrap().clone()
        }
    }

    impl ExportTransport for FakeGcs {
        fn send<'a>(&'a self, request: HttpRequest) -> ExportFuture<'a> {
            self.text_requests.lock().unwrap().push(request.clone());
            let answer = self
                .text
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or((200, "{}".to_owned()));
            Box::pin(async move {
                Ok(HttpResponse {
                    status: answer.0,
                    body: answer.1,
                    ms: 1,
                })
            }) as ExportFuture<'a>
        }

        fn send_bytes<'a>(&'a self, request: HttpBytesRequest) -> ExportBytesFuture<'a> {
            self.byte_requests.lock().unwrap().push(request.clone());
            let answer =
                self.bytes
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or((200, Vec::new(), Vec::new()));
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

    fn gcs_target<'a>(config: &'a Value, secrets: &'a SecretMap) -> StorageTarget<'a> {
        StorageTarget {
            destination: "gcs",
            config,
            secrets,
            strict_urls: false,
        }
    }

    fn gcs_config() -> Value {
        json!({ "bucket": "bucket", "credential_type": "service_account" })
    }

    fn gcs_now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 9, 1, 3, 0, 0).unwrap()
    }

    #[tokio::test]
    async fn gcs_service_account_small_file_is_one_multipart_json_upload() {
        let name = "exports/2026-09-01/events_20260901T030000Z.csv";
        let file = b"id,name\r\n1,a\r\n";
        let fake = FakeGcs::new(vec![(
            200,
            br#"{"name":"exports/2026-09-01/events_20260901T030000Z.csv"}"#.to_vec(),
            Vec::new(),
        )]);
        let config = gcs_config();
        let secrets = gcs_service_account_secrets();
        let target = gcs_target(&config, &secrets);
        put_object(&fake, &target, name, file, "text/csv", gcs_now())
            .await
            .expect("the upload succeeds");

        // 1. The key is exchanged for a devstorage token over the form-encoded OAuth endpoint.
        let token = &fake.text()[0];
        assert_eq!(token.method, "POST");
        assert_eq!(token.url, "https://oauth2.googleapis.com/token");
        assert!(token.headers.iter().any(
            |(n, v)| n == "content-type" && v.starts_with("application/x-www-form-urlencoded")
        ));
        assert!(
            token
                .body
                .contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer")
        );
        // The assertion is three base64url segments, and the key never leaves the request body.
        let assertion = token
            .body
            .split("&assertion=")
            .nth(1)
            .expect("an assertion");
        assert_eq!(assertion.split('.').count(), 3);
        assert!(!token.body.contains("PRIVATE KEY"));

        // 2. One multipart/related POST carries the metadata and the file.
        let upload = &fake.uploads()[0];
        assert_eq!(upload.method, "POST");
        assert_eq!(
            upload.url,
            "https://storage.googleapis.com/upload/storage/v1/b/bucket/o?uploadType=multipart"
        );
        let header = |name: &str| {
            upload
                .headers
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(header("authorization"), "Bearer ya29.test");
        let content_type = header("content-type");
        let boundary = content_type
            .strip_prefix("multipart/related; boundary=")
            .expect("a multipart boundary");
        assert_eq!(header("content-length"), upload.body.len().to_string());
        let body = String::from_utf8_lossy(&upload.body);
        assert!(body.starts_with(&format!("--{boundary}\r\ncontent-type: application/json")));
        assert!(body.contains(r#""name":"exports/2026-09-01/events_20260901T030000Z.csv""#));
        assert!(body.contains(r#""contentType":"text/csv""#));
        assert!(body.contains(&format!(
            "\r\n--{boundary}\r\ncontent-type: text/csv\r\n\r\nid,name\r\n1,a\r\n"
        )));
        assert!(body.ends_with(&format!("\r\n--{boundary}--\r\n")));
    }

    #[tokio::test]
    async fn gcs_service_account_large_file_uses_a_resumable_session() {
        let location = "https://storage.googleapis.com/upload/storage/v1/b/bucket/o?uploadType=resumable&upload_id=abc";
        let file: Vec<u8> = (0..70_000u32).map(|n| (n % 251) as u8).collect();
        let fake = FakeGcs::new(vec![
            (
                200,
                Vec::new(),
                vec![("location".to_owned(), location.to_owned())],
            ),
            (200, br#"{"name":"exports/big.csv"}"#.to_vec(), Vec::new()),
        ]);
        let config = gcs_config();
        let secrets = gcs_service_account_secrets();
        let target = gcs_target(&config, &secrets);
        gcs_resumable_put(
            &fake,
            &target,
            "exports/big.csv",
            &file,
            "text/csv",
            gcs_now(),
        )
        .await
        .expect("the upload succeeds");

        let requests = fake.uploads();
        assert_eq!(requests.len(), 2);
        // The init call names the object and its length; the session URL comes back in `location`.
        let init = &requests[0];
        assert_eq!(init.method, "POST");
        assert_eq!(
            init.url,
            "https://storage.googleapis.com/upload/storage/v1/b/bucket/o?uploadType=resumable"
        );
        let header = |request: &HttpBytesRequest, name: &str| {
            request
                .headers
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(header(init, "authorization"), "Bearer ya29.test");
        assert_eq!(header(init, "x-upload-content-type"), "text/csv");
        assert_eq!(
            header(init, "x-upload-content-length"),
            file.len().to_string()
        );
        let metadata: Value = serde_json::from_slice(&init.body).expect("metadata JSON");
        assert_eq!(metadata["name"], "exports/big.csv");
        assert_eq!(metadata["contentType"], "text/csv");
        // The PUT sends the whole file to the session URL.
        let put = &requests[1];
        assert_eq!(put.method, "PUT");
        assert_eq!(put.url, location);
        assert_eq!(put.body, file);
        assert_eq!(header(put, "content-length"), file.len().to_string());
    }

    #[tokio::test]
    async fn gcs_service_account_errors_map_to_credentials_permission_and_transient() {
        for (status, transient, reason, message) in [
            (401, false, "authError", "Invalid Credentials"),
            (403, false, "forbidden", "The service account has no access"),
            (429, true, "rateLimitExceeded", "Too many requests"),
            (503, true, "backendError", "Backend Error"),
        ] {
            let body = serde_json::json!({
            "error": {"code": status, "message": message, "errors": [{"reason": reason, "message": message}]}
        })
        .to_string();
            let fake = FakeGcs::new(vec![(status, body.into_bytes(), Vec::new())]);
            let config = gcs_config();
            let secrets = gcs_service_account_secrets();
            let target = gcs_target(&config, &secrets);
            let error = put_object(&fake, &target, "a.csv", b"x", "text/csv", gcs_now())
                .await
                .expect_err("a failed upload");
            assert_eq!(error.status, Some(status), "status {status}");
            assert_eq!(error.transient, transient, "transient {status}");
            assert!(error.message.contains(&status.to_string()));
            assert!(error.message.contains(reason), "{}", error.message);
            assert!(error.message.contains(message));
            assert!(!error.message.contains("PRIVATE KEY"));
        }
    }

    #[tokio::test]
    async fn gcs_service_account_key_errors_are_final_and_never_echo_the_key() {
        let fake = FakeGcs::new(Vec::new());
        let config = gcs_config();
        let mut secrets = SecretMap::new();
        secrets.insert(
            "service_account_json".to_owned(),
            "not a json key at all".to_owned(),
        );
        let target = gcs_target(&config, &secrets);
        let error = put_object(&fake, &target, "a.csv", b"x", "text/csv", gcs_now())
            .await
            .expect_err("an unreadable key");
        assert!(!error.transient);
        assert_eq!(error.status, Some(0));
        assert!(error.message.contains("not valid JSON"));
        assert!(!error.message.contains("not a json key at all"));
        assert!(fake.uploads().is_empty(), "no storage call without a token");
    }

    #[tokio::test]
    async fn gcs_service_account_bucket_check_reads_the_bucket_metadata() {
        let fake = FakeGcs::with_text(vec![(200, TOKEN_JSON.to_owned()), (200, "{}".to_owned())]);
        let config = gcs_config();
        let secrets = gcs_service_account_secrets();
        let target = gcs_target(&config, &secrets);
        check_bucket(&target, &fake, gcs_now())
            .await
            .expect("the bucket exists");
        let requests = fake.text();
        assert_eq!(requests[0].url, "https://oauth2.googleapis.com/token");
        assert_eq!(requests[1].method, "GET");
        assert_eq!(
            requests[1].url,
            "https://storage.googleapis.com/storage/v1/b/bucket"
        );
        assert!(
            requests[1]
                .headers
                .iter()
                .any(|(n, v)| n == "authorization" && v == "Bearer ya29.test")
        );

        // A token that may not read the bucket is a permission failure, not a transient one. The
        // token of the first check is still fresh: it is reused, with no second exchange.
        let denied = FakeGcs::with_text(vec![
        (
            403,
            serde_json::json!({
                "error": {"code": 403, "message": "Access denied", "errors": [{"reason": "forbidden"}]}
            })
            .to_string(),
        ),
    ]);
        let error = check_bucket(&target, &denied, gcs_now())
            .await
            .expect_err("a refused bucket");
        assert_eq!(error.status, Some(403));
        assert!(!error.transient);
        assert!(error.message.contains("Storage Object Admin"));
        let requests = denied.text();
        assert_eq!(requests.len(), 1, "one token for both checks: {requests:?}");
        assert_eq!(
            requests[0].url,
            "https://storage.googleapis.com/storage/v1/b/bucket"
        );

        // An expired token is exchanged again.
        let later = FakeGcs::with_text(vec![(200, TOKEN_JSON.to_owned()), (200, "{}".to_owned())]);
        check_bucket(&target, &later, gcs_now() + chrono::Duration::hours(2))
            .await
            .expect("the bucket exists");
        assert_eq!(later.text()[0].url, "https://oauth2.googleapis.com/token");
    }

    #[tokio::test]
    async fn gcs_service_account_writes_large_tables_through_the_resumable_path() {
        let name = "2026-09-01/events_20260901T030000Z.csv";
        let location = "https://storage.googleapis.com/upload/storage/v1/b/bucket/o?uploadType=resumable&upload_id=one";
        let fake = FakeGcs::new(vec![
            (
                200,
                Vec::new(),
                vec![("location".to_owned(), location.to_owned())],
            ),
            (200, Vec::new(), Vec::new()),
        ]);
        let config = gcs_config();
        let secrets = gcs_service_account_secrets();
        let job = export_job("gcs", config.clone());
        let run = export_run();
        let target = gcs_target(&config, &secrets);
        let files = write_table(
            Some(&fake),
            Some(&target),
            None,
            &job,
            &run,
            "events",
            &sample_rows(),
            1,
            10,
            run.window_end,
        )
        .await
        .expect("the file is written");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["key"], name);
        let uploads = fake.uploads();
        // Above one part the runner opens a resumable session: init, then one PUT (never the XML API).
        assert_eq!(uploads.len(), 2);
        assert_eq!(uploads[0].method, "POST");
        assert!(uploads[0].url.contains("?uploadType=resumable"));
        assert_eq!(uploads[1].method, "PUT");
        assert_eq!(uploads[1].url, location);
        let put = String::from_utf8_lossy(&uploads[1].body);
        assert!(put.starts_with("event_id,type,"), "{put:.40}");
        assert!(put.contains("evt_0"));
    }
}
