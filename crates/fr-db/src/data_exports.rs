//! Scheduled data exports: the job rows, the run rows, the column catalog and the schedule.
//!
//! Sources, ported literally: `apps/server/src/services/exports/tables.ts` (`EXPORT_TABLES`,
//! `COLUMNS`, `columnsFor`), `apps/server/src/services/exports/run.ts` (`nextRunAt`,
//! `INTERVAL_HOURS`, `objectKey`) and the `export_jobs` / `export_runs` tables of
//! `packages/db/src/schema.ts`.
//!
//! The rows keep the database shape (`jsonb` as [`Value`], `timestamptz` as [`DateTime<Utc>]`); the
//! wire documents, the sealing of credentials and the bucket checks stay in `fr-api`.
//!
//! What the catalog is, exactly:
//! - six tables: transactions, customers, subscriptions, events, paywall_events and
//!   virtual_currency, in that order (the order the `columns` route answers and the order a job's
//!   `tables` keep);
//! - every column with its type, in the catalog's order;
//! - `columns_for` writes every column when the job selected none (or an empty list), so columns
//!   added to the catalog later are included too, and otherwise the selected ones in catalog order.

use std::collections::BTreeMap;

use crate::db::Row;
use chrono::{DateTime, Datelike, Duration, TimeZone, Timelike, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::models::QueryError;

use crate::db::Executor;
use crate::db::Param;
/// The tables a data export can write, in the catalog's order.
pub const EXPORT_TABLES: [&str; 6] = [
    "transactions",
    "customers",
    "subscriptions",
    "events",
    "paywall_events",
    "virtual_currency",
];

/// A column's type, as `ColumnType` in `tables.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnType {
    String,
    Bool,
    Int,
    Float,
    Timestamp,
    Json,
}

impl ColumnType {
    /// The type name the `columns` route answers.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Bool => "bool",
            Self::Int => "int",
            Self::Float => "float",
            Self::Timestamp => "timestamp",
            Self::Json => "json",
        }
    }
}

type Column = (&'static str, ColumnType);

const TRANSACTIONS: &[Column] = &[
    ("rc_original_app_user_id", ColumnType::String),
    ("rc_last_seen_app_user_id_alias", ColumnType::String),
    ("country", ColumnType::String),
    ("country_source", ColumnType::String),
    ("product_identifier", ColumnType::String),
    ("product_display_name", ColumnType::String),
    ("product_duration", ColumnType::String),
    ("start_time", ColumnType::Timestamp),
    ("end_time", ColumnType::Timestamp),
    ("grace_period_end_time", ColumnType::Timestamp),
    ("effective_end_time", ColumnType::Timestamp),
    ("store", ColumnType::String),
    ("is_auto_renewable", ColumnType::Bool),
    ("is_trial_period", ColumnType::Bool),
    ("is_in_intro_offer_period", ColumnType::Bool),
    ("is_sandbox", ColumnType::Bool),
    ("price_in_usd", ColumnType::Float),
    ("purchase_price_in_usd", ColumnType::Float),
    ("takehome_percentage", ColumnType::Float),
    ("tax_percentage", ColumnType::Float),
    ("commission_percentage", ColumnType::Float),
    ("store_transaction_id", ColumnType::String),
    ("original_store_transaction_id", ColumnType::String),
    ("refunded_at", ColumnType::Timestamp),
    ("unsubscribe_detected_at", ColumnType::Timestamp),
    ("billing_issues_detected_at", ColumnType::Timestamp),
    ("purchased_currency", ColumnType::String),
    ("price_in_purchased_currency", ColumnType::Float),
    ("purchase_price_in_purchased_currency", ColumnType::Float),
    ("entitlement_identifiers", ColumnType::Json),
    ("renewal_number", ColumnType::Int),
    ("is_trial_conversion", ColumnType::Bool),
    ("presented_offering", ColumnType::String),
    ("ownership_type", ColumnType::String),
    ("reserved_subscriber_attributes", ColumnType::Json),
    ("custom_subscriber_attributes", ColumnType::Json),
    ("platform", ColumnType::String),
    ("updated_at", ColumnType::Timestamp),
    ("offer", ColumnType::String),
    ("offer_type", ColumnType::String),
    ("first_seen_time", ColumnType::Timestamp),
    ("auto_resume_time", ColumnType::Timestamp),
    ("app_id", ColumnType::String),
];

const CUSTOMERS: &[Column] = &[
    ("rc_original_app_user_id", ColumnType::String),
    ("rc_last_seen_app_user_id_alias", ColumnType::String),
    ("aliases", ColumnType::Json),
    ("first_seen_time", ColumnType::Timestamp),
    ("last_seen_time", ColumnType::Timestamp),
    ("platform", ColumnType::String),
    ("app_version", ColumnType::String),
    ("country", ColumnType::String),
    ("sdk_version", ColumnType::String),
    ("original_purchase_time", ColumnType::Timestamp),
    ("reserved_subscriber_attributes", ColumnType::Json),
    ("custom_subscriber_attributes", ColumnType::Json),
    ("updated_at", ColumnType::Timestamp),
];

const SUBSCRIPTIONS: &[Column] = &[
    ("rc_original_app_user_id", ColumnType::String),
    ("store", ColumnType::String),
    ("product_identifier", ColumnType::String),
    ("product_plan_identifier", ColumnType::String),
    ("app_id", ColumnType::String),
    ("is_sandbox", ColumnType::Bool),
    ("period_type", ColumnType::String),
    ("ownership_type", ColumnType::String),
    ("purchase_time", ColumnType::Timestamp),
    ("original_purchase_time", ColumnType::Timestamp),
    ("end_time", ColumnType::Timestamp),
    ("grace_period_end_time", ColumnType::Timestamp),
    ("unsubscribe_detected_at", ColumnType::Timestamp),
    ("billing_issues_detected_at", ColumnType::Timestamp),
    ("refunded_at", ColumnType::Timestamp),
    ("auto_resume_time", ColumnType::Timestamp),
    ("cancel_reason", ColumnType::String),
    ("store_transaction_id", ColumnType::String),
    ("original_store_transaction_id", ColumnType::String),
    ("price_in_purchased_currency", ColumnType::Float),
    ("purchased_currency", ColumnType::String),
    ("price_in_usd", ColumnType::Float),
    ("country", ColumnType::String),
    ("presented_offering", ColumnType::String),
    ("auto_renew_product_identifier", ColumnType::String),
    ("updated_at", ColumnType::Timestamp),
];

const EVENTS: &[Column] = &[
    ("event_id", ColumnType::String),
    ("type", ColumnType::String),
    ("event_time", ColumnType::Timestamp),
    ("recorded_at", ColumnType::Timestamp),
    ("environment", ColumnType::String),
    ("app_id", ColumnType::String),
    ("app_user_id", ColumnType::String),
    ("rc_original_app_user_id", ColumnType::String),
    ("product_id", ColumnType::String),
    ("store", ColumnType::String),
    ("price_in_usd", ColumnType::Float),
    ("currency", ColumnType::String),
    ("price_in_purchased_currency", ColumnType::Float),
    ("payload", ColumnType::Json),
];

const VIRTUAL_CURRENCY: &[Column] = &[
    ("rc_original_app_user_id", ColumnType::String),
    ("rc_last_seen_app_user_id_alias", ColumnType::String),
    ("transaction_type", ColumnType::String),
    ("currency_code", ColumnType::String),
    ("adjustment_amount", ColumnType::Int),
    ("updated_balance", ColumnType::Int),
    ("event_timestamp", ColumnType::Timestamp),
    ("updated_at", ColumnType::Timestamp),
    ("idempotency_key", ColumnType::String),
    ("store", ColumnType::String),
    ("is_sandbox", ColumnType::Bool),
    ("store_transaction_id", ColumnType::String),
    ("product_identifier", ColumnType::String),
    ("price_in_usd", ColumnType::Float),
    ("purchase_price_in_usd", ColumnType::Float),
    ("purchased_currency", ColumnType::String),
    ("price_in_purchased_currency", ColumnType::Float),
    ("purchase_price_in_purchased_currency", ColumnType::Float),
    ("refund_amount_usd", ColumnType::Float),
    ("refund_amount_in_purchased_currency", ColumnType::Float),
    ("refund_type", ColumnType::String),
];

const PAYWALL_EVENTS: &[Column] = &[
    ("id", ColumnType::String),
    ("occurred_at", ColumnType::Timestamp),
    ("received_at", ColumnType::Timestamp),
    ("app_id", ColumnType::String),
    ("app_user_id", ColumnType::String),
    ("customer_id", ColumnType::String),
    ("type", ColumnType::String),
    ("is_sandbox", ColumnType::Bool),
    ("paywall_id", ColumnType::String),
    ("offering_id", ColumnType::String),
    ("session_id", ColumnType::String),
    ("paywall_revision", ColumnType::Int),
    ("locale", ColumnType::String),
    ("display_mode", ColumnType::String),
    ("package_id", ColumnType::String),
    ("product_id", ColumnType::String),
    ("payload", ColumnType::Json),
];

/// Whether `table` is one of [`EXPORT_TABLES`].
pub fn is_export_table(table: &str) -> bool {
    EXPORT_TABLES.contains(&table)
}

/// One table's columns, in the catalog's order; `None` for an unknown table.
pub fn columns(table: &str) -> Option<&'static [Column]> {
    match table {
        "transactions" => Some(TRANSACTIONS),
        "customers" => Some(CUSTOMERS),
        "subscriptions" => Some(SUBSCRIPTIONS),
        "events" => Some(EVENTS),
        "paywall_events" => Some(PAYWALL_EVENTS),
        "virtual_currency" => Some(VIRTUAL_CURRENCY),
        _ => None,
    }
}

/// The columns a job writes for a table, in catalog order. `selected` empty or absent means every
/// column (so one added later is included too).
pub fn columns_for(table: &str, selected: Option<&[String]>) -> Vec<Column> {
    let all = columns(table).unwrap_or(&[]);
    match selected {
        Some(names) if !names.is_empty() => all
            .iter()
            .copied()
            .filter(|(name, _)| names.iter().any(|wanted| wanted == name))
            .collect(),
        _ => all.to_vec(),
    }
}

// ---- Schedule -------------------------------------------------------------------------------

/// The `interval` schedules: hours between runs, counted from `hour_utc`.
pub const INTERVAL_HOURS: [i32; 4] = [4, 6, 8, 12];

/// `nextRunAt`: the first scheduled time strictly after `after`.
///
/// Daily at `hour_utc`; weekly on `weekday` (0 = Sunday) at `hour_utc`; or every `interval_hours`
/// hours from `hour_utc` (hour 3 every 6 hours: 03, 09, 15, 21). Anything but 4, 6, 8 or 12 falls
/// back to 6, like the TypeScript's `INTERVAL_HOURS.includes(...) ? … : 6`.
pub fn next_run_at(
    schedule: &str,
    hour_utc: i32,
    weekday: Option<i32>,
    interval_hours: Option<i32>,
    after: DateTime<Utc>,
) -> DateTime<Utc> {
    let midnight = Utc
        .with_ymd_and_hms(
            after.year(),
            after.month(),
            after.day(),
            hour_utc.clamp(0, 23) as u32,
            0,
            0,
        )
        .single()
        .unwrap_or(after);
    if schedule == "interval" {
        let hours = match interval_hours {
            Some(hours) if INTERVAL_HOURS.contains(&hours) => hours,
            _ => 6,
        };
        let step = Duration::hours(i64::from(hours));
        let mut t = midnight - Duration::days(1);
        while t <= after {
            t += step;
        }
        return t;
    }
    if schedule == "weekly" {
        let wd = weekday.unwrap_or(1);
        let current = midnight.weekday().num_days_from_sunday() as i32;
        let mut d = midnight + Duration::days(i64::from((wd - current + 7) % 7));
        while d <= after {
            d += Duration::days(7);
        }
        return d;
    }
    let mut d = midnight;
    while d <= after {
        d += Duration::days(1);
    }
    d
}

/// `objectKey`: `<prefix>/<YYYY-MM-DD>/<table>_<YYYYMMDDTHHMMSSZ>[_partN].<ext>`, with the prefix's
/// leading and trailing slashes dropped.
pub fn object_key(
    prefix: Option<&str>,
    table: &str,
    window_end: DateTime<Utc>,
    part: usize,
    extension: &str,
) -> String {
    let base = prefix
        .unwrap_or("")
        .trim_start_matches('/')
        .trim_end_matches('/');
    let stamp = format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        window_end.year(),
        window_end.month(),
        window_end.day(),
        window_end.hour(),
        window_end.minute(),
        window_end.second()
    );
    let day = format!(
        "{:04}-{:02}-{:02}",
        window_end.year(),
        window_end.month(),
        window_end.day()
    );
    let suffix = if part > 1 {
        format!("_part{part}")
    } else {
        String::new()
    };
    if base.is_empty() {
        format!("{day}/{table}_{stamp}{suffix}.{extension}")
    } else {
        format!("{base}/{day}/{table}_{stamp}{suffix}.{extension}")
    }
}

// ---- Rows -----------------------------------------------------------------------------------

/// One `export_jobs` row.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportJobRow {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub enabled: bool,
    pub destination: String,
    pub destination_config: Value,
    pub secrets: Option<String>,
    pub secret_hints: Value,
    pub format: String,
    pub compression: String,
    pub schedule: String,
    pub hour_utc: i32,
    pub weekday: Option<i32>,
    pub interval_hours: Option<i32>,
    pub mode: String,
    pub split_files: bool,
    pub tables: Vec<String>,
    pub columns: Value,
    pub environment: String,
    pub cursor: Value,
    pub next_run_at: Option<DateTime<Utc>>,
    pub last_run_at: Option<DateTime<Utc>>,
    pub consecutive_failures: i32,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: Option<DateTime<Utc>>,
}

/// One `export_runs` row.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportRunRow {
    pub id: String,
    pub job_id: String,
    pub status: String,
    pub trigger: String,
    pub mode: String,
    pub window_start: Option<DateTime<Utc>>,
    pub window_end: DateTime<Utc>,
    pub attempts: i32,
    pub next_attempt_at: DateTime<Utc>,
    pub files: Value,
    pub progress: Option<Value>,
    pub rows: i32,
    pub bytes: i64,
    pub error: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub notified_at: Option<DateTime<Utc>>,
    pub files_deleted_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

fn json_array(value: Value) -> Value {
    match value {
        Value::Null => Value::Array(Vec::new()),
        other => other,
    }
}

fn json_object(value: Value) -> Value {
    match value {
        Value::Null => Value::Object(serde_json::Map::new()),
        other => other,
    }
}

fn job_from_row(row: &Row) -> Result<ExportJobRow, QueryError> {
    let tables: Value = row.get("tables");
    let tables =
        serde_json::from_value::<Vec<String>>(tables).map_err(|source| QueryError::Json {
            table: "export_jobs",
            column: "tables",
            source,
        })?;
    Ok(ExportJobRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        name: row.get("name"),
        enabled: row.get("enabled"),
        destination: row.get("destination"),
        destination_config: json_object(row.get("destination_config")),
        secrets: row.get("secrets"),
        secret_hints: json_object(row.get("secret_hints")),
        format: row.get("format"),
        compression: row.get("compression"),
        schedule: row.get("schedule"),
        hour_utc: row.get("hour_utc"),
        weekday: row.get("weekday"),
        interval_hours: row.get("interval_hours"),
        mode: row.get("mode"),
        split_files: row.get("split_files"),
        tables,
        columns: json_object(row.get("columns")),
        environment: row.get("environment"),
        cursor: json_object(row.get("cursor")),
        next_run_at: row.get("next_run_at"),
        last_run_at: row.get("last_run_at"),
        consecutive_failures: row.get("consecutive_failures"),
        last_error: row.get("last_error"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    })
}

fn run_from_row(row: &Row) -> ExportRunRow {
    ExportRunRow {
        id: row.get("id"),
        job_id: row.get("job_id"),
        status: row.get("status"),
        trigger: row.get("trigger"),
        mode: row.get("mode"),
        window_start: row.get("window_start"),
        window_end: row.get("window_end"),
        attempts: row.get("attempts"),
        next_attempt_at: row.get("next_attempt_at"),
        files: json_array(row.get("files")),
        progress: row.get("progress"),
        rows: row.get("rows"),
        bytes: row.get("bytes"),
        error: row.get("error"),
        started_at: row.get("started_at"),
        finished_at: row.get("finished_at"),
        notified_at: row.get("notified_at"),
        files_deleted_at: row.get("files_deleted_at"),
        created_at: row.get("created_at"),
    }
}

const JOB_COLUMNS: &str = "id, project_id, name, enabled, destination, destination_config, secrets, \
     secret_hints, format, compression, schedule, hour_utc, weekday, interval_hours, mode, \
     split_files, tables, columns, environment, cursor, next_run_at, last_run_at, \
     consecutive_failures, last_error, created_at, updated_at";

const RUN_COLUMNS: &str = "id, job_id, status, trigger, mode, window_start, window_end, attempts, \
     next_attempt_at, files, progress, rows, bytes, error, started_at, finished_at, notified_at, \
     files_deleted_at, created_at";

/// The project's jobs, oldest first (the in-memory `paginate` re-sorts anyway).
pub async fn list_jobs(client: &Client, project_id: &str) -> Result<Vec<ExportJobRow>, QueryError> {
    let sql = format!(
        "select {JOB_COLUMNS} from export_jobs where project_id = $1 order by created_at, id"
    );
    let rows = client.query(&sql, &[&project_id]).await?;
    rows.iter().map(job_from_row).collect()
}

/// One job of the project, or `None` when the id is missing or belongs to another project.
pub async fn find_job(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<ExportJobRow>, QueryError> {
    let sql =
        format!("select {JOB_COLUMNS} from export_jobs where project_id = $1 and id = $2 limit 1");
    let row = client.query_opt(&sql, &[&project_id, &id]).await?;
    row.as_ref().map(job_from_row).transpose()
}

/// A job's columns to insert. `created_at` and `updated_at` come from the caller (`deps.now()`).
pub struct NewExportJob<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub name: &'a str,
    pub enabled: bool,
    pub destination: &'a str,
    pub destination_config: &'a Value,
    pub secrets: Option<&'a str>,
    pub secret_hints: &'a Value,
    pub format: &'a str,
    pub compression: &'a str,
    pub schedule: &'a str,
    pub hour_utc: i32,
    pub weekday: Option<i32>,
    pub interval_hours: Option<i32>,
    pub mode: &'a str,
    pub split_files: bool,
    pub tables: &'a [String],
    pub columns: &'a Value,
    pub environment: &'a str,
    pub next_run_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// Inserts one job and returns it as stored.
pub async fn insert_job(
    client: &Client,
    job: &NewExportJob<'_>,
) -> Result<ExportJobRow, QueryError> {
    let tables = Value::Array(job.tables.iter().cloned().map(Value::String).collect());
    let sql = format!(
        "insert into export_jobs (id, project_id, name, enabled, destination, destination_config, \
         secrets, secret_hints, format, compression, schedule, hour_utc, weekday, interval_hours, \
         mode, split_files, tables, columns, environment, next_run_at, created_at, updated_at) \
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
         $18, $19, $20, $21, $21) returning {JOB_COLUMNS}"
    );
    let row = client
        .query_one(
            &sql,
            &[
                &job.id,
                &job.project_id,
                &job.name,
                &job.enabled,
                &job.destination,
                job.destination_config,
                &job.secrets,
                job.secret_hints,
                &job.format,
                &job.compression,
                &job.schedule,
                &job.hour_utc,
                &job.weekday,
                &job.interval_hours,
                &job.mode,
                &job.split_files,
                &tables,
                job.columns,
                &job.environment,
                &job.next_run_at,
                &job.created_at,
            ],
        )
        .await?;
    job_from_row(&row)
}

/// The mutable columns of a job, already resolved: absent fields keep the current value in the
/// caller, so the SQL writes every column.
pub struct ExportJobUpdate<'a> {
    pub name: &'a str,
    pub enabled: bool,
    pub destination: &'a str,
    pub destination_config: &'a Value,
    pub secrets: Option<&'a str>,
    pub secret_hints: &'a Value,
    pub format: &'a str,
    pub compression: &'a str,
    pub schedule: &'a str,
    pub hour_utc: i32,
    pub weekday: Option<i32>,
    pub interval_hours: Option<i32>,
    pub mode: &'a str,
    pub split_files: bool,
    pub tables: &'a [String],
    pub columns: &'a Value,
    pub environment: &'a str,
    pub next_run_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

/// Updates one job of the project and returns it, or `None` when it is gone.
pub async fn update_job(
    client: &Client,
    project_id: &str,
    id: &str,
    job: &ExportJobUpdate<'_>,
) -> Result<Option<ExportJobRow>, QueryError> {
    let tables = Value::Array(job.tables.iter().cloned().map(Value::String).collect());
    let sql = format!(
        "update export_jobs set name = $3, enabled = $4, destination = $5, \
         destination_config = $6, secrets = $7, secret_hints = $8, format = $9, compression = $10, \
         schedule = $11, hour_utc = $12, weekday = $13, interval_hours = $14, mode = $15, \
         split_files = $16, tables = $17, columns = $18, environment = $19, next_run_at = $20, \
         updated_at = $21 where project_id = $1 and id = $2 returning {JOB_COLUMNS}"
    );
    let row = client
        .query_opt(
            &sql,
            &[
                &project_id,
                &id,
                &job.name,
                &job.enabled,
                &job.destination,
                job.destination_config,
                &job.secrets,
                job.secret_hints,
                &job.format,
                &job.compression,
                &job.schedule,
                &job.hour_utc,
                &job.weekday,
                &job.interval_hours,
                &job.mode,
                &job.split_files,
                &tables,
                job.columns,
                &job.environment,
                &job.next_run_at,
                &job.updated_at,
            ],
        )
        .await?;
    row.as_ref().map(job_from_row).transpose()
}

/// Deletes one job of the project; its runs go with it (FK cascade).
pub async fn delete_job(client: &Client, project_id: &str, id: &str) -> Result<bool, QueryError> {
    let deleted = client
        .execute(
            "delete from export_jobs where project_id = $1 and id = $2",
            &[&project_id, &id],
        )
        .await?;
    Ok(deleted > 0)
}

/// The id of the job's queued or running run, if any (`inArray(status, ["queued","running"])`).
pub async fn open_run(client: &Client, job_id: &str) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select id from export_runs where job_id = $1 and status in ('queued', 'running') \
             limit 1",
            &[&job_id],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

/// `POST …/actions/run`: refuse when a run is open, insert a queued run. `None` means another run is
/// already queued or running.
///
/// One guarded insert instead of the TypeScript's `FOR UPDATE` transaction: D1 has no row locks and
/// rejects `BEGIN`, so the "no open run" test and the insert are the same statement. A row comes back
/// only when the guard held; an empty answer is the 409 case.
#[allow(clippy::too_many_arguments)]
pub async fn queue_run(
    client: &mut Client,
    id: &str,
    job_id: &str,
    trigger: &str,
    mode: &str,
    window_start: Option<DateTime<Utc>>,
    window_end: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<Option<ExportRunRow>, QueryError> {
    let row = client
        .query_opt(
            "insert into export_runs (id, job_id, status, trigger, mode, window_start, \
             window_end, next_attempt_at, created_at) \
             select $1, $2, 'queued', $3, $4, $5, $6, $7, $7 \
             where not exists (select 1 from export_runs \
                               where job_id = $2 and status in ('queued', 'running')) \
             returning *",
            &[
                &id,
                &job_id,
                &trigger,
                &mode,
                &window_start,
                &window_end,
                &now,
            ],
        )
        .await?;
    Ok(row.as_ref().map(run_from_row))
}

/// One `export_runs` row, joined with its job's project id and destination.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportRunWithJob {
    pub run: ExportRunRow,
    pub project_id: String,
    pub destination: String,
}

/// One run and its job, by run id (the public download link's lookup).
pub async fn run_with_job(
    client: &Client,
    run_id: &str,
) -> Result<Option<ExportRunWithJob>, QueryError> {
    let row = client
        .query_opt(
            "select r.id as run_id, r.job_id, r.status, r.trigger, r.mode, r.window_start, \
             r.window_end, r.attempts, r.next_attempt_at, r.files, r.progress, r.rows, r.bytes, \
             r.error, r.started_at, r.finished_at, r.notified_at, r.files_deleted_at, \
             r.created_at, j.project_id, j.destination from export_runs r \
             join export_jobs j on j.id = r.job_id where r.id = $1",
            &[&run_id],
        )
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(ExportRunWithJob {
        run: ExportRunRow {
            id: row.get("run_id"),
            job_id: row.get("job_id"),
            status: row.get("status"),
            trigger: row.get("trigger"),
            mode: row.get("mode"),
            window_start: row.get("window_start"),
            window_end: row.get("window_end"),
            attempts: row.get("attempts"),
            next_attempt_at: row.get("next_attempt_at"),
            files: json_array(row.get("files")),
            progress: row.get("progress"),
            rows: row.get("rows"),
            bytes: row.get("bytes"),
            error: row.get("error"),
            started_at: row.get("started_at"),
            finished_at: row.get("finished_at"),
            notified_at: row.get("notified_at"),
            files_deleted_at: row.get("files_deleted_at"),
            created_at: row.get("created_at"),
        },
        project_id: row.get("project_id"),
        destination: row.get("destination"),
    }))
}

/// One run of the job, or `None` when it is missing or belongs to another job.
pub async fn find_run(
    client: &Client,
    job_id: &str,
    run_id: &str,
) -> Result<Option<ExportRunRow>, QueryError> {
    let sql =
        format!("select {RUN_COLUMNS} from export_runs where job_id = $1 and id = $2 limit 1");
    let row = client.query_opt(&sql, &[&job_id, &run_id]).await?;
    Ok(row.as_ref().map(run_from_row))
}

/// A job's runs, newest first, `limit + 1` rows so the caller knows whether another page exists.
/// `after` is the `(created_at, id)` of the last run of the previous page.
pub async fn runs_page(
    client: &Client,
    job_id: &str,
    limit: usize,
    after: Option<(DateTime<Utc>, &str)>,
) -> Result<Vec<ExportRunRow>, QueryError> {
    let limit = limit as i64;
    let rows = match after {
        None => {
            let sql = format!(
                "select {RUN_COLUMNS} from export_runs where job_id = $1 \
                 order by created_at desc, id desc limit $2"
            );
            client.query(&sql, &[&job_id, &limit]).await?
        }
        Some((created_at, id)) => {
            let sql = format!(
                "select {RUN_COLUMNS} from export_runs where job_id = $1 and \
                 (created_at, id) < ($2::timestamptz, $3) order by created_at desc, id desc \
                 limit $4"
            );
            client
                .query(&sql, &[&job_id, &created_at, &id, &limit])
                .await?
        }
    };
    Ok(rows.iter().map(run_from_row).collect())
}

/// The run's `(created_at, id)`, for the keyset cursor's existence check.
pub async fn run_cursor(
    client: &Client,
    job_id: &str,
    run_id: &str,
) -> Result<Option<(DateTime<Utc>, String)>, QueryError> {
    let row = client
        .query_opt(
            "select created_at, id from export_runs where job_id = $1 and id = $2 limit 1",
            &[&job_id, &run_id],
        )
        .await?;
    Ok(row.map(|row| (row.get("created_at"), row.get("id"))))
}

/// Marks every run of the job whose kept files are still there as cleaned up (leaving `email`).
pub async fn mark_files_deleted(
    client: &Client,
    job_id: &str,
    now: DateTime<Utc>,
) -> Result<u64, QueryError> {
    Ok(client
        .execute(
            "update export_runs set files_deleted_at = $2 where job_id = $1 and \
             files_deleted_at is null",
            &[&job_id, &now],
        )
        .await?)
}

/// The emails of the project's members, lower-cased (`projectMemberEmails`).
pub async fn project_member_emails(
    client: &Client,
    project_id: &str,
) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select u.email from memberships m join users u on u.id = m.user_id \
             where m.project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| row.get::<_, String>("email").to_lowercase())
        .collect())
}

// ---- Execution: rows, pages and the run state machine ---------------------------------------

/// One value in an export row, typed the way `tables.ts`'s `Value` is: a `Date` for a `timestamp`
/// column, a JSON string already printed by `JSON.stringify` for a `json` column.
#[derive(Debug, Clone, PartialEq)]
pub enum ExportValue {
    Null,
    Text(String),
    Bool(bool),
    Int(i64),
    Float(f64),
    Timestamp(DateTime<Utc>),
    Json(String),
}

impl ExportValue {
    fn opt_text(value: Option<&str>) -> Self {
        match value {
            Some(text) => Self::Text(text.to_owned()),
            None => Self::Null,
        }
    }

    fn opt_bool(value: Option<bool>) -> Self {
        match value {
            Some(value) => Self::Bool(value),
            None => Self::Null,
        }
    }

    fn opt_float(value: Option<f64>) -> Self {
        match value {
            Some(value) if value.is_finite() => Self::Float(value),
            _ => Self::Null,
        }
    }

    fn opt_int(value: Option<i64>) -> Self {
        match value {
            Some(value) => Self::Int(value),
            None => Self::Null,
        }
    }

    fn opt_time(value: Option<DateTime<Utc>>) -> Self {
        match value {
            Some(value) => Self::Timestamp(value),
            None => Self::Null,
        }
    }
}

/// One row of an export page: every catalog column the job writes, by name.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportRow {
    pub values: BTreeMap<&'static str, ExportValue>,
}

impl Default for ExportRow {
    fn default() -> Self {
        Self::new()
    }
}

impl ExportRow {
    /// An empty row; the reader fills the catalog's columns.
    pub fn new() -> Self {
        Self {
            values: BTreeMap::new(),
        }
    }

    /// Sets one column's value.
    pub fn set(&mut self, column: &'static str, value: ExportValue) {
        self.values.insert(column, value);
    }
}

/// The keyset cursor inside one table: `(time, id)` of the last row read, with Postgres's own text
/// for the timestamp so microseconds survive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportCursor {
    pub t: String,
    pub id: String,
}

/// The window of one run for one table (`Window` in `tables.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportWindow {
    pub since: Option<DateTime<Utc>>,
    pub until: DateTime<Utc>,
    /// `both`, `production` or `sandbox`.
    pub environment: String,
}

impl ExportWindow {
    fn sandbox(&self) -> Option<bool> {
        match self.environment.as_str() {
            "sandbox" => Some(true),
            "production" => Some(false),
            _ => None,
        }
    }
}

/// One page of rows and the cursor for the next page (`null` when the page ends the table).
#[derive(Debug, Clone, PartialEq)]
pub struct ExportPage {
    pub rows: Vec<ExportRow>,
    pub next: Option<ExportCursor>,
}

/// `PAGE`: rows read per page.
pub const PAGE: usize = 2_000;

fn next_cursor(limit: usize, rows: &[(String, String)]) -> Option<ExportCursor> {
    if rows.len() != limit {
        return None;
    }
    let (t, id) = rows.last()?;
    Some(ExportCursor {
        t: t.clone(),
        id: id.clone(),
    })
}

struct CustomerInfo {
    original_app_user_id: String,
    last_alias: String,
    aliases: Vec<String>,
    reserved: BTreeMap<String, Value>,
    custom: BTreeMap<String, Value>,
    attrs_at: i64,
    first_seen: DateTime<Utc>,
    last_seen: DateTime<Utc>,
    last_seen_platform: Option<String>,
    last_seen_app_version: Option<String>,
    last_seen_country: Option<String>,
    last_seen_sdk_version: Option<String>,
    original_purchase_date: Option<DateTime<Utc>>,
}

/// `customerInfo`: customers, their aliases (oldest first) and their attributes.
async fn customer_info(
    client: &Client,
    ids: &[String],
) -> Result<BTreeMap<String, CustomerInfo>, QueryError> {
    let mut out = BTreeMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let rows = client
        .query(
            "select id, original_app_user_id, first_seen, last_seen, last_seen_app_version, \
             last_seen_platform, last_seen_country, last_seen_sdk_version, \
             original_purchase_date from customers where id = any($1)",
            &[&ids],
        )
        .await?;
    for row in &rows {
        let id: String = row.get("id");
        let original: String = row.get("original_app_user_id");
        out.insert(
            id,
            CustomerInfo {
                last_alias: original.clone(),
                original_app_user_id: original,
                aliases: Vec::new(),
                reserved: BTreeMap::new(),
                custom: BTreeMap::new(),
                attrs_at: 0,
                first_seen: row.get("first_seen"),
                last_seen: row.get("last_seen"),
                last_seen_platform: row.get("last_seen_platform"),
                last_seen_app_version: row.get("last_seen_app_version"),
                last_seen_country: row.get("last_seen_country"),
                last_seen_sdk_version: row.get("last_seen_sdk_version"),
                original_purchase_date: row.get("original_purchase_date"),
            },
        );
    }
    let aliases = client
        .query(
            "select customer_id, app_user_id from customer_aliases where customer_id = any($1) \
             order by created_at",
            &[&ids],
        )
        .await?;
    for row in &aliases {
        let customer_id: String = row.get("customer_id");
        let alias: String = row.get("app_user_id");
        if let Some(info) = out.get_mut(&customer_id) {
            if !alias.starts_with("$RCAnonymousID:") {
                info.last_alias = alias.clone();
            }
            info.aliases.push(alias);
        }
    }
    let attributes = client
        .query(
            "select customer_id, key, value, updated_at_ms from customer_attributes \
             where customer_id = any($1)",
            &[&ids],
        )
        .await?;
    for row in &attributes {
        let customer_id: String = row.get("customer_id");
        let Some(info) = out.get_mut(&customer_id) else {
            continue;
        };
        let key: String = row.get("key");
        let value: Option<String> = row.get("value");
        let updated_at_ms: i64 = row.get("updated_at_ms");
        let entry = serde_json::json!({ "value": value, "updated_at_ms": updated_at_ms });
        if key.starts_with('$') {
            info.reserved.insert(key, entry);
        } else {
            info.custom.insert(key, entry);
        }
        info.attrs_at = info.attrs_at.max(updated_at_ms);
    }
    Ok(out)
}

fn json_of(map: &BTreeMap<String, Value>) -> String {
    serde_json::to_string(map).unwrap_or_else(|_| "{}".to_owned())
}

/// One page of rows and the cursor for the next (`readPage`), ordered by `(time, id)`.
pub async fn read_page(
    client: &Client,
    project_id: &str,
    table: &str,
    window: &ExportWindow,
    cursor: Option<&ExportCursor>,
    limit: usize,
) -> Result<ExportPage, QueryError> {
    match table {
        "subscriptions" => subscriptions_page(client, project_id, window, cursor, limit).await,
        "events" => events_page(client, project_id, window, cursor, limit).await,
        "customers" => customers_page(client, project_id, window, cursor, limit).await,
        "transactions" => transactions_page(client, project_id, window, cursor, limit).await,
        "paywall_events" => paywall_events_page(client, project_id, window, cursor, limit).await,
        "virtual_currency" => {
            virtual_currency_page(client, project_id, window, cursor, limit).await
        }
        other => Err(QueryError::Unrepresentable {
            table: "export_jobs",
            column: "tables",
            value: format!("unknown export table {other}"),
        }),
    }
}

fn cursor_text(value: Option<&ExportCursor>) -> (Option<&str>, Option<&str>) {
    match value {
        None => (None, None),
        Some(cursor) => (Some(cursor.t.as_str()), Some(cursor.id.as_str())),
    }
}

async fn subscriptions_page(
    client: &Client,
    project_id: &str,
    window: &ExportWindow,
    cursor: Option<&ExportCursor>,
    limit: usize,
) -> Result<ExportPage, QueryError> {
    let (since_t, since_id) = cursor_text(cursor);
    let sandbox = window.sandbox();
    let rows = client
        .query(
            "select s.*, s.updated_at::text as k from subscriptions s where s.project_id = $1 \
             and ($2::timestamptz is null or s.updated_at > $2) and s.updated_at <= $3 \
             and ($4::boolean is null or s.is_sandbox = $4) \
             and ($5::text::timestamptz is null or (s.updated_at, s.id) > ($5::text::timestamptz, $6)) \
             order by s.updated_at, s.id limit $7",
            &[
                &project_id,
                &window.since,
                &window.until,
                &sandbox,
                &since_t,
                &since_id,
                &(limit as i64),
            ],
        )
        .await?;
    let ids: Vec<String> = rows.iter().map(|row| row.get("customer_id")).collect();
    let info = customer_info(client, &ids).await?;
    let mut keys = Vec::new();
    let mut out = Vec::new();
    for row in &rows {
        let customer_id: String = row.get("customer_id");
        let mut values = ExportRow::new();
        values.set(
            "rc_original_app_user_id",
            ExportValue::opt_text(
                info.get(&customer_id)
                    .map(|info| info.original_app_user_id.as_str()),
            ),
        );
        values.set("store", ExportValue::Text(row.get("store")));
        values.set(
            "product_identifier",
            ExportValue::Text(row.get("product_identifier")),
        );
        values.set(
            "product_plan_identifier",
            ExportValue::opt_text(
                row.get::<_, Option<String>>("product_plan_identifier")
                    .as_deref(),
            ),
        );
        values.set(
            "app_id",
            ExportValue::opt_text(row.get::<_, Option<String>>("app_id").as_deref()),
        );
        values.set("is_sandbox", ExportValue::Bool(row.get("is_sandbox")));
        values.set("period_type", ExportValue::Text(row.get("period_type")));
        values.set(
            "ownership_type",
            ExportValue::Text(row.get("ownership_type")),
        );
        values.set(
            "purchase_time",
            ExportValue::Timestamp(row.get("purchase_date")),
        );
        values.set(
            "original_purchase_time",
            ExportValue::Timestamp(row.get("original_purchase_date")),
        );
        values.set("end_time", ExportValue::opt_time(row.get("expires_date")));
        values.set(
            "grace_period_end_time",
            ExportValue::opt_time(row.get("grace_period_expires_date")),
        );
        values.set(
            "unsubscribe_detected_at",
            ExportValue::opt_time(row.get("unsubscribe_detected_at")),
        );
        values.set(
            "billing_issues_detected_at",
            ExportValue::opt_time(row.get("billing_issues_detected_at")),
        );
        values.set("refunded_at", ExportValue::opt_time(row.get("refunded_at")));
        values.set(
            "auto_resume_time",
            ExportValue::opt_time(row.get("auto_resume_date")),
        );
        values.set(
            "cancel_reason",
            ExportValue::opt_text(row.get::<_, Option<String>>("cancel_reason").as_deref()),
        );
        values.set(
            "store_transaction_id",
            ExportValue::opt_text(
                row.get::<_, Option<String>>("store_transaction_id")
                    .as_deref(),
            ),
        );
        let origin: Option<String> = row.get::<_, Option<String>>("original_transaction_id");
        let origin = origin.or_else(|| Some(row.get::<_, String>("store_key")));
        values.set(
            "original_store_transaction_id",
            ExportValue::opt_text(origin.as_deref()),
        );
        values.set(
            "price_in_purchased_currency",
            ExportValue::opt_float(row.get("price_amount")),
        );
        values.set(
            "purchased_currency",
            ExportValue::opt_text(row.get::<_, Option<String>>("price_currency").as_deref()),
        );
        values.set("price_in_usd", ExportValue::opt_float(row.get("price_usd")));
        values.set(
            "country",
            ExportValue::opt_text(row.get::<_, Option<String>>("country_code").as_deref()),
        );
        values.set(
            "presented_offering",
            ExportValue::opt_text(
                row.get::<_, Option<String>>("presented_offering_id")
                    .as_deref(),
            ),
        );
        values.set(
            "auto_renew_product_identifier",
            ExportValue::opt_text(
                row.get::<_, Option<String>>("auto_renew_product_id")
                    .as_deref(),
            ),
        );
        values.set("updated_at", ExportValue::Timestamp(row.get("updated_at")));
        keys.push((row.get::<_, String>("k"), row.get::<_, String>("id")));
        out.push(values);
    }
    Ok(ExportPage {
        next: next_cursor(limit, &keys),
        rows: out,
    })
}

async fn events_page(
    client: &Client,
    project_id: &str,
    window: &ExportWindow,
    cursor: Option<&ExportCursor>,
    limit: usize,
) -> Result<ExportPage, QueryError> {
    let (since_t, since_id) = cursor_text(cursor);
    let environment = match window.environment.as_str() {
        "both" => None,
        other => Some(other.to_owned()),
    };
    let rows = client
        .query(
            "select e.*, e.created_at::text as k from events e where e.project_id = $1 \
             and ($2::timestamptz is null or e.created_at > $2) and e.created_at <= $3 \
             and ($4::text is null or e.environment = $4) \
             and ($5::text::timestamptz is null or (e.created_at, e.id) > ($5::text::timestamptz, $6)) \
             order by e.created_at, e.id limit $7",
            &[
                &project_id,
                &window.since,
                &window.until,
                &environment,
                &since_t,
                &since_id,
                &(limit as i64),
            ],
        )
        .await?;
    let mut keys = Vec::new();
    let mut out = Vec::new();
    for row in &rows {
        let payload: Value = row.get("payload");
        let event = payload
            .get("event")
            .cloned()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
        let text = |name: &str| -> Option<String> {
            event.get(name).and_then(Value::as_str).map(str::to_owned)
        };
        let number = |name: &str| -> Option<f64> { event.get(name).and_then(Value::as_f64) };
        let mut values = ExportRow::new();
        values.set("event_id", ExportValue::Text(row.get("id")));
        values.set("type", ExportValue::Text(row.get("type")));
        values.set(
            "event_time",
            ExportValue::Timestamp(
                DateTime::from_timestamp_millis(row.get::<_, i64>("event_timestamp_ms"))
                    .unwrap_or(window.until),
            ),
        );
        values.set("recorded_at", ExportValue::Timestamp(row.get("created_at")));
        values.set("environment", ExportValue::Text(row.get("environment")));
        values.set(
            "app_id",
            ExportValue::opt_text(row.get::<_, Option<String>>("app_id").as_deref()),
        );
        values.set(
            "app_user_id",
            ExportValue::opt_text(text("app_user_id").as_deref()),
        );
        values.set(
            "rc_original_app_user_id",
            ExportValue::opt_text(text("original_app_user_id").as_deref()),
        );
        values.set(
            "product_id",
            ExportValue::opt_text(text("product_id").as_deref()),
        );
        values.set("store", ExportValue::opt_text(text("store").as_deref()));
        values.set("price_in_usd", ExportValue::opt_float(number("price")));
        values.set(
            "currency",
            ExportValue::opt_text(text("currency").as_deref()),
        );
        values.set(
            "price_in_purchased_currency",
            ExportValue::opt_float(number("price_in_purchased_currency")),
        );
        values.set(
            "payload",
            ExportValue::Json(serde_json::to_string(&event).unwrap_or_else(|_| "{}".to_owned())),
        );
        keys.push((row.get::<_, String>("k"), row.get::<_, String>("id")));
        out.push(values);
    }
    Ok(ExportPage {
        next: next_cursor(limit, &keys),
        rows: out,
    })
}

async fn customers_page(
    client: &Client,
    project_id: &str,
    window: &ExportWindow,
    cursor: Option<&ExportCursor>,
    limit: usize,
) -> Result<ExportPage, QueryError> {
    let (since_t, since_id) = cursor_text(cursor);
    let sandbox = window.sandbox();
    // New, seen, or with attributes changed in the window. The keyset is first_seen + id.
    let since_ms = window.since.map(|at| at.timestamp_millis()).unwrap_or(0);
    let until_ms = window.until.timestamp_millis();
    let limit_sql = limit as i64;
    let params: Vec<&dyn Param> = if window.since.is_some() {
        vec![
            &project_id,
            &window.since,
            &window.until,
            &since_ms,
            &until_ms,
            &sandbox,
            &since_t,
            &since_id,
            &limit_sql,
        ]
    } else {
        vec![
            &project_id,
            &window.until,
            &sandbox,
            &since_t,
            &since_id,
            &limit_sql,
        ]
    };
    let sql = if window.since.is_some() {
        "select c.*, c.first_seen::text as k from customers c where c.project_id = $1 \
         and ((c.first_seen > $2 and c.first_seen <= $3) or (c.last_seen > $2 and c.last_seen <= $3) \
           or exists (select 1 from customer_attributes a where a.customer_id = c.id \
             and a.updated_at_ms > $4 and a.updated_at_ms <= $5)) \
         and ($6::boolean is null or exists (select 1 from transactions t where \
           t.customer_id = c.id and t.is_sandbox = $6)) \
         and ($7::text::timestamptz is null or (c.first_seen, c.id) > ($7::text::timestamptz, $8)) \
         order by c.first_seen, c.id limit $9"
    } else {
        "select c.*, c.first_seen::text as k from customers c where c.project_id = $1 \
         and c.first_seen <= $2 \
         and ($3::boolean is null or exists (select 1 from transactions t where \
           t.customer_id = c.id and t.is_sandbox = $3)) \
         and ($4::text::timestamptz is null or (c.first_seen, c.id) > ($4::text::timestamptz, $5)) \
         order by c.first_seen, c.id limit $6"
    };
    let rows = client.query(sql, &params).await?;
    let ids: Vec<String> = rows.iter().map(|row| row.get("id")).collect();
    let info = customer_info(client, &ids).await?;
    let mut keys = Vec::new();
    let mut out = Vec::new();
    for row in &rows {
        let id: String = row.get("id");
        let Some(customer) = info.get(&id) else {
            continue;
        };
        let attrs = if customer.attrs_at > 0 {
            Some(DateTime::from_timestamp_millis(customer.attrs_at).unwrap_or(customer.last_seen))
        } else {
            None
        };
        let updated = match (customer.last_seen, attrs) {
            (last, Some(attrs)) if attrs > last => attrs,
            (last, _) => last,
        };
        let mut values = ExportRow::new();
        values.set(
            "rc_original_app_user_id",
            ExportValue::Text(customer.original_app_user_id.clone()),
        );
        values.set(
            "rc_last_seen_app_user_id_alias",
            ExportValue::Text(customer.last_alias.clone()),
        );
        values.set(
            "aliases",
            ExportValue::Json(
                serde_json::to_string(&customer.aliases).unwrap_or_else(|_| "[]".to_owned()),
            ),
        );
        values.set(
            "first_seen_time",
            ExportValue::Timestamp(customer.first_seen),
        );
        values.set("last_seen_time", ExportValue::Timestamp(customer.last_seen));
        values.set(
            "platform",
            ExportValue::opt_text(customer.last_seen_platform.as_deref()),
        );
        values.set(
            "app_version",
            ExportValue::opt_text(customer.last_seen_app_version.as_deref()),
        );
        values.set(
            "country",
            ExportValue::opt_text(customer.last_seen_country.as_deref()),
        );
        values.set(
            "sdk_version",
            ExportValue::opt_text(customer.last_seen_sdk_version.as_deref()),
        );
        values.set(
            "original_purchase_time",
            ExportValue::opt_time(customer.original_purchase_date),
        );
        values.set(
            "reserved_subscriber_attributes",
            ExportValue::Json(json_of(&customer.reserved)),
        );
        values.set(
            "custom_subscriber_attributes",
            ExportValue::Json(json_of(&customer.custom)),
        );
        values.set("updated_at", ExportValue::Timestamp(updated));
        keys.push((row.get::<_, String>("k"), id));
        out.push(values);
    }
    Ok(ExportPage {
        next: next_cursor(limit, &keys),
        rows: out,
    })
}

/// `str` (`tables.ts`): a non-empty string, else null.
fn non_empty(value: Option<Value>) -> Option<String> {
    value
        .and_then(|value| value.as_str().map(str::to_owned))
        .filter(|text| !text.is_empty())
}

async fn paywall_events_page(
    client: &Client,
    project_id: &str,
    window: &ExportWindow,
    cursor: Option<&ExportCursor>,
    limit: usize,
) -> Result<ExportPage, QueryError> {
    let (since_t, since_id) = cursor_text(cursor);
    let sandbox = window.sandbox();
    let rows = client
        .query(
            "select x.*, x.received_at::text as k, a.customer_id as alias_customer from sdk_events x \
             left join customer_aliases a on a.project_id = x.project_id and a.app_user_id = x.app_user_id \
             where x.project_id = $1 and x.type like 'paywall\\_%' escape '\\' \
             and ($2::timestamptz is null or x.received_at > $2) and x.received_at <= $3 \
             and ($4::boolean is null or x.is_sandbox = $4) \
             and ($5::text::timestamptz is null or (x.received_at, x.id) > ($5::text::timestamptz, $6)) \
             order by x.received_at, x.id limit $7",
            &[
                &project_id,
                &window.since,
                &window.until,
                &sandbox,
                &since_t,
                &since_id,
                &(limit as i64),
            ],
        )
        .await?;
    let mut keys = Vec::new();
    let mut out = Vec::new();
    for row in &rows {
        let payload: Value = row.get("payload");
        let context = payload
            .get("presented_offering_context")
            .filter(|value| value.is_object())
            .cloned()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
        let pick = |head: &str, fallback: &str| -> Option<String> {
            non_empty(payload.get(head).cloned())
                .or_else(|| non_empty(context.get(fallback).cloned()))
        };
        let revision = payload.get("paywall_revision").and_then(Value::as_f64);
        let customer_id: Option<String> = row.get("customer_id");
        let alias: Option<String> = row.get("alias_customer");
        let mut values = ExportRow::new();
        values.set("id", ExportValue::Text(row.get("id")));
        values.set(
            "occurred_at",
            ExportValue::Timestamp(row.get("occurred_at")),
        );
        values.set(
            "received_at",
            ExportValue::Timestamp(row.get("received_at")),
        );
        values.set(
            "app_id",
            ExportValue::opt_text(row.get::<_, Option<String>>("app_id").as_deref()),
        );
        values.set(
            "app_user_id",
            ExportValue::opt_text(row.get::<_, Option<String>>("app_user_id").as_deref()),
        );
        values.set(
            "customer_id",
            ExportValue::opt_text(customer_id.or(alias).as_deref()),
        );
        values.set("type", ExportValue::Text(row.get("type")));
        values.set("is_sandbox", ExportValue::Bool(row.get("is_sandbox")));
        values.set(
            "paywall_id",
            ExportValue::opt_text(pick("paywall_id", "paywall_id").as_deref()),
        );
        values.set(
            "offering_id",
            ExportValue::opt_text(pick("offering_id", "offering_identifier").as_deref()),
        );
        values.set(
            "session_id",
            ExportValue::opt_text(pick("session_id", "session_id").as_deref()),
        );
        values.set(
            "paywall_revision",
            ExportValue::opt_int(revision.map(|value| value.trunc() as i64)),
        );
        values.set(
            "locale",
            ExportValue::opt_text(pick("locale", "locale").as_deref()),
        );
        values.set(
            "display_mode",
            ExportValue::opt_text(pick("display_mode", "display_mode").as_deref()),
        );
        values.set(
            "package_id",
            ExportValue::opt_text(pick("package_id", "package_id").as_deref()),
        );
        values.set(
            "product_id",
            ExportValue::opt_text(pick("product_id", "product_id").as_deref()),
        );
        values.set(
            "payload",
            ExportValue::Json(serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned())),
        );
        keys.push((row.get::<_, String>("k"), row.get::<_, String>("id")));
        out.push(values);
    }
    Ok(ExportPage {
        next: next_cursor(limit, &keys),
        rows: out,
    })
}

/// `ledgerType`: RevenueCat's `transaction_type` for a ledger row.
fn ledger_type(source: &str, amount: i64) -> &'static str {
    match source {
        "purchase" => "PURCHASE",
        "sdk" => "DEDUCTION",
        "ad_reward" => "GRANT",
        _ if amount < 0 => "DEDUCTION",
        _ => "GRANT",
    }
}

struct LedgerTx {
    store: String,
    is_sandbox: bool,
    store_transaction_id: String,
    product_identifier: String,
    revenue_usd: f64,
    price_amount: Option<f64>,
    price_currency: Option<String>,
    kind: String,
    created_at: DateTime<Utc>,
}

async fn virtual_currency_page(
    client: &Client,
    project_id: &str,
    window: &ExportWindow,
    cursor: Option<&ExportCursor>,
    limit: usize,
) -> Result<ExportPage, QueryError> {
    let (since_t, since_id) = cursor_text(cursor);
    let limit_sql = limit as i64;
    let params: Vec<&dyn Param> = if window.since.is_some() {
        vec![
            &project_id,
            &window.since,
            &window.until,
            &since_t,
            &since_id,
            &limit_sql,
        ]
    } else {
        vec![&project_id, &window.until, &since_t, &since_id, &limit_sql]
    };
    let sql = if window.since.is_some() {
        "select v.*, v.created_at::text as k from virtual_currency_transactions v \
         where v.project_id = $1 and v.created_at <= $3 \
         and ((v.created_at > $2) or (v.source = 'purchase' and exists (\
           select 1 from transactions r where r.project_id = v.project_id and r.customer_id = v.customer_id \
           and r.store_transaction_id = v.source_key and r.kind in ('refund','refund_reversal') \
           and r.created_at > $2 and r.created_at <= $3))) \
         and ($4::text::timestamptz is null or (v.created_at, v.id) > ($4::text::timestamptz, $5)) \
         order by v.created_at, v.id limit $6"
    } else {
        "select v.*, v.created_at::text as k from virtual_currency_transactions v \
         where v.project_id = $1 and v.created_at <= $2 \
         and ($3::text::timestamptz is null or (v.created_at, v.id) > ($3::text::timestamptz, $4)) \
         order by v.created_at, v.id limit $5"
    };
    let rows = client.query(sql, &params).await?;
    if rows.is_empty() {
        return Ok(ExportPage {
            next: None,
            rows: Vec::new(),
        });
    }
    let customer_ids: Vec<String> = rows.iter().map(|row| row.get("customer_id")).collect();
    let keys: Vec<String> = rows
        .iter()
        .filter(|row| row.get::<_, String>("source") == "purchase")
        .filter_map(|row| row.get::<_, Option<String>>("source_key"))
        .collect();
    let info = customer_info(client, &customer_ids).await?;
    let tx_rows = client
        .query(
            "select t.customer_id, t.store, t.store_transaction_id, t.product_identifier, \
             t.revenue_usd, t.price_amount, t.price_currency, t.kind, t.is_sandbox, t.created_at \
             from transactions t where t.project_id = $1 and t.customer_id = any($2) \
             and t.store_transaction_id = any($3)",
            &[&project_id, &customer_ids, &keys],
        )
        .await?;
    let mut paid: BTreeMap<(String, String), LedgerTx> = BTreeMap::new();
    let mut refunds: BTreeMap<(String, String), LedgerTx> = BTreeMap::new();
    let mut reversed: std::collections::BTreeSet<(String, String)> =
        std::collections::BTreeSet::new();
    for row in &tx_rows {
        let customer_id: String = row.get("customer_id");
        let key = (customer_id, row.get::<_, String>("store_transaction_id"));
        let tx = LedgerTx {
            store: row.get("store"),
            is_sandbox: row.get("is_sandbox"),
            store_transaction_id: row.get::<_, String>("store_transaction_id"),
            product_identifier: row.get("product_identifier"),
            revenue_usd: row.get("revenue_usd"),
            price_amount: row.get("price_amount"),
            price_currency: row.get("price_currency"),
            kind: row.get("kind"),
            created_at: row.get("created_at"),
        };
        if matches!(
            tx.kind.as_str(),
            "purchase" | "renewal" | "trial" | "one_time"
        ) {
            paid.insert(key.clone(), tx);
        } else if tx.kind == "refund" {
            refunds.insert(key, tx);
        } else if tx.kind == "refund_reversal" {
            reversed.insert(key);
        }
    }
    // The running balance after each row, floored at zero, over the page's customers' ledgers.
    let last = rows
        .last()
        .expect("not empty")
        .get::<_, DateTime<Utc>>("created_at");
    let balances = client
        .query(
            "select id, cast(case when bal > 0 then bal else 0 end as integer) as bal from (\
               select v.id, sum(v.amount) over (partition by v.customer_id, v.code \
                 order by v.created_at, v.id) as bal \
               from virtual_currency_transactions v where v.customer_id = any($1) \
               and v.created_at <= $2) running where id = any($3)",
            &[
                &customer_ids,
                &last,
                &rows
                    .iter()
                    .map(|r| r.get::<_, String>("id"))
                    .collect::<Vec<_>>(),
            ],
        )
        .await?;
    let balance_of: BTreeMap<String, i64> = balances
        .iter()
        .map(|row| (row.get("id"), i64::from(row.get::<_, i32>("bal"))))
        .collect();
    let mut out = Vec::new();
    let mut cursor_keys = Vec::new();
    for row in &rows {
        let customer_id: String = row.get("customer_id");
        let source: String = row.get("source");
        let source_key: Option<String> = row.get("source_key");
        let key = source_key
            .as_ref()
            .map(|key| (customer_id.clone(), key.clone()));
        let tx = if source == "purchase" {
            key.as_ref().and_then(|key| paid.get(key))
        } else {
            None
        };
        let refund = key
            .as_ref()
            .filter(|key| !reversed.contains(*key))
            .and_then(|key| refunds.get(key));
        let refunded_at = refund.map(|refund| refund.created_at);
        if let Some(tx) = tx
            && let Some(wanted) = window.sandbox()
            && tx.is_sandbox != wanted
        {
            continue;
        }
        let refund_usd = refund.map(|refund| refund.revenue_usd.abs());
        let refund_local = refund.and_then(|refund| refund.price_amount.map(f64::abs));
        let info = info.get(&customer_id);
        let mut values = ExportRow::new();
        values.set(
            "rc_original_app_user_id",
            ExportValue::opt_text(info.map(|info| info.original_app_user_id.as_str())),
        );
        values.set(
            "rc_last_seen_app_user_id_alias",
            ExportValue::opt_text(info.map(|info| info.last_alias.as_str())),
        );
        values.set(
            "transaction_type",
            ExportValue::Text(ledger_type(&source, row.get("amount")).to_owned()),
        );
        values.set("currency_code", ExportValue::Text(row.get("code")));
        values.set(
            "adjustment_amount",
            ExportValue::Int(i64::from(row.get::<_, i32>("amount"))),
        );
        values.set(
            "updated_balance",
            ExportValue::Int(
                balance_of
                    .get(&row.get::<_, String>("id"))
                    .copied()
                    .unwrap_or(0),
            ),
        );
        values.set(
            "event_timestamp",
            ExportValue::Timestamp(row.get("created_at")),
        );
        values.set(
            "updated_at",
            ExportValue::Timestamp(refunded_at.unwrap_or_else(|| row.get("created_at"))),
        );
        values.set(
            "idempotency_key",
            ExportValue::Text(source_key.clone().unwrap_or_else(|| row.get("id"))),
        );
        values.set(
            "store",
            ExportValue::opt_text(tx.map(|tx| tx.store.as_str())),
        );
        values.set(
            "is_sandbox",
            ExportValue::opt_bool(tx.map(|tx| tx.is_sandbox)),
        );
        values.set(
            "store_transaction_id",
            ExportValue::opt_text(tx.map(|tx| tx.store_transaction_id.as_str())),
        );
        values.set(
            "product_identifier",
            ExportValue::opt_text(tx.map(|tx| tx.product_identifier.as_str())),
        );
        values.set(
            "price_in_usd",
            ExportValue::opt_float(tx.map(|tx| {
                if refunded_at.is_some() {
                    0.0
                } else {
                    tx.revenue_usd
                }
            })),
        );
        values.set(
            "purchase_price_in_usd",
            ExportValue::opt_float(tx.map(|tx| tx.revenue_usd)),
        );
        values.set(
            "purchased_currency",
            ExportValue::opt_text(tx.and_then(|tx| tx.price_currency.as_deref())),
        );
        values.set(
            "price_in_purchased_currency",
            ExportValue::opt_float(
                tx.and_then(|tx| tx.price_amount)
                    .map(|amount| if refunded_at.is_some() { 0.0 } else { amount }),
            ),
        );
        values.set(
            "purchase_price_in_purchased_currency",
            ExportValue::opt_float(tx.and_then(|tx| tx.price_amount)),
        );
        values.set("refund_amount_usd", ExportValue::opt_float(refund_usd));
        values.set(
            "refund_amount_in_purchased_currency",
            ExportValue::opt_float(refund_local),
        );
        let refund_type = match (refund, tx, refund_usd) {
            (Some(_), Some(tx), Some(usd)) => Some(if usd + 1e-9 >= tx.revenue_usd {
                "FULL"
            } else {
                "PARTIAL"
            }),
            _ => None,
        };
        values.set("refund_type", ExportValue::opt_text(refund_type));
        cursor_keys.push((row.get::<_, String>("k"), row.get::<_, String>("id")));
        out.push(values);
    }
    Ok(ExportPage {
        next: next_cursor(limit, &cursor_keys),
        rows: out,
    })
}

struct ChainTx {
    id: String,
    customer_id: String,
    store: String,
    store_transaction_id: String,
    product_identifier: String,
    kind: String,
    purchased_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
}

struct SubRow {
    id: String,
    customer_id: String,
    store: String,
    store_key: String,
    store_transaction_id: Option<String>,
    original_transaction_id: Option<String>,
    product_identifier: String,
    product_plan_identifier: Option<String>,
    auto_renew_product_id: Option<String>,
    original_purchase_date: DateTime<Utc>,
    grace_period_expires_date: Option<DateTime<Utc>>,
    period_type: String,
    unsubscribe_detected_at: Option<DateTime<Utc>>,
    billing_issues_detected_at: Option<DateTime<Utc>>,
    refunded_at: Option<DateTime<Utc>>,
    auto_resume_date: Option<DateTime<Utc>>,
    presented_offering_id: Option<String>,
    ownership_type: String,
    updated_at: DateTime<Utc>,
}

struct ProductRow {
    app_id: String,
    store_identifier: String,
    display_name: Option<String>,
    duration: Option<String>,
    product_type: String,
}

impl SubRow {
    fn chain_key(&self) -> String {
        self.original_transaction_id
            .clone()
            .unwrap_or_else(|| self.store_key.clone())
    }
}

/// The store's commission rate, without the project's program dates (`commission.ts`).
fn commission_rate(store: &str) -> f64 {
    match store {
        "play_store" => 0.15,
        "roku" => 0.20,
        "paddle" => 0.05,
        _ => 0.30,
    }
}

async fn transactions_page(
    client: &Client,
    project_id: &str,
    window: &ExportWindow,
    cursor: Option<&ExportCursor>,
    limit: usize,
) -> Result<ExportPage, QueryError> {
    let (since_t, since_id) = cursor_text(cursor);
    let sandbox = window.sandbox();
    let kinds: Vec<String> = ["purchase", "renewal", "trial", "one_time"]
        .iter()
        .map(|kind| (*kind).to_owned())
        .collect();
    let limit_sql = limit as i64;
    let params: Vec<&dyn Param> = if window.since.is_some() {
        vec![
            &project_id,
            &kinds,
            &window.until,
            &sandbox,
            &window.since,
            &since_t,
            &since_id,
            &limit_sql,
        ]
    } else {
        vec![
            &project_id,
            &kinds,
            &window.until,
            &sandbox,
            &since_t,
            &since_id,
            &limit_sql,
        ]
    };
    let sql = if window.since.is_some() {
        "select t.*, t.created_at::text as k from transactions t where t.project_id = $1 \
         and t.kind = any($2) and t.created_at <= $3 \
         and ($4::boolean is null or t.is_sandbox = $4) \
         and (t.created_at > $5 \
           or exists (select 1 from transactions r where r.project_id = t.project_id \
             and r.store = t.store and r.store_transaction_id = t.store_transaction_id \
             and r.kind in ('refund','refund_reversal') and r.created_at > $5 and r.created_at <= $3) \
           or exists (select 1 from subscriptions s where s.project_id = t.project_id \
             and s.store = t.store and s.store_transaction_id = t.store_transaction_id \
             and s.updated_at > $5 and s.updated_at <= $3)) \
         and ($6::text::timestamptz is null or (t.created_at, t.id) > ($6::text::timestamptz, $7)) \
         order by t.created_at, t.id limit $8"
    } else {
        "select t.*, t.created_at::text as k from transactions t where t.project_id = $1 \
         and t.kind = any($2) and t.created_at <= $3 \
         and ($4::boolean is null or t.is_sandbox = $4) \
         and ($5::text::timestamptz is null or (t.created_at, t.id) > ($5::text::timestamptz, $6)) \
         order by t.created_at, t.id limit $7"
    };
    let rows = client.query(sql, &params).await?;
    if rows.is_empty() {
        return Ok(ExportPage {
            next: None,
            rows: Vec::new(),
        });
    }
    let customer_ids: Vec<String> = rows.iter().map(|row| row.get("customer_id")).collect();
    let info = customer_info(client, &customer_ids).await?;
    let sub_rows = client
        .query(
            "select id, customer_id, store, store_key, store_transaction_id, \
             original_transaction_id, product_identifier, product_plan_identifier, \
             auto_renew_product_id, original_purchase_date, grace_period_expires_date, period_type, \
             unsubscribe_detected_at, billing_issues_detected_at, refunded_at, auto_resume_date, \
             presented_offering_id, ownership_type, updated_at from subscriptions \
             where customer_id = any($1)",
            &[&customer_ids],
        )
        .await?;
    let subs: Vec<SubRow> = sub_rows
        .iter()
        .map(|row| SubRow {
            id: row.get("id"),
            customer_id: row.get("customer_id"),
            store: row.get("store"),
            store_key: row.get("store_key"),
            store_transaction_id: row.get("store_transaction_id"),
            original_transaction_id: row.get("original_transaction_id"),
            product_identifier: row.get("product_identifier"),
            product_plan_identifier: row.get("product_plan_identifier"),
            auto_renew_product_id: row.get("auto_renew_product_id"),
            original_purchase_date: row.get("original_purchase_date"),
            grace_period_expires_date: row.get("grace_period_expires_date"),
            period_type: row.get("period_type"),
            unsubscribe_detected_at: row.get("unsubscribe_detected_at"),
            billing_issues_detected_at: row.get("billing_issues_detected_at"),
            refunded_at: row.get("refunded_at"),
            auto_resume_date: row.get("auto_resume_date"),
            presented_offering_id: row.get("presented_offering_id"),
            ownership_type: row.get("ownership_type"),
            updated_at: row.get("updated_at"),
        })
        .collect();
    let chain_rows = client
        .query(
            "select id, customer_id, store, store_transaction_id, product_identifier, kind, \
             purchased_at, created_at from transactions where project_id = $1 \
             and customer_id = any($2)",
            &[&project_id, &customer_ids],
        )
        .await?;
    let chain: Vec<ChainTx> = chain_rows
        .iter()
        .map(|row| ChainTx {
            id: row.get("id"),
            customer_id: row.get("customer_id"),
            store: row.get("store"),
            store_transaction_id: row.get("store_transaction_id"),
            product_identifier: row.get("product_identifier"),
            kind: row.get("kind"),
            purchased_at: row.get("purchased_at"),
            created_at: row.get("created_at"),
        })
        .collect();
    let product_rows = client
        .query(
            "select app_id, store_identifier, display_name, duration, type from products \
             where project_id = $1",
            &[&project_id],
        )
        .await?;
    let products: Vec<ProductRow> = product_rows
        .iter()
        .map(|row| ProductRow {
            app_id: row.get("app_id"),
            store_identifier: row.get("store_identifier"),
            display_name: row.get("display_name"),
            duration: row.get("duration"),
            product_type: row.get("type"),
        })
        .collect();
    let entitlements = crate::models::entitlement_map(client, project_id).await?;

    let mut refunds: BTreeMap<String, DateTime<Utc>> = BTreeMap::new();
    let mut reversals: BTreeMap<String, DateTime<Utc>> = BTreeMap::new();
    for tx in &chain {
        let key = format!("{}|{}", tx.store, tx.store_transaction_id);
        if tx.kind == "refund" {
            refunds.insert(key, tx.purchased_at);
        } else if tx.kind == "refund_reversal" {
            reversals.insert(key, tx.created_at);
        }
    }
    let sub_for = |tx: &ChainTx| -> Option<&SubRow> {
        let mine: Vec<&SubRow> = subs
            .iter()
            .filter(|sub| sub.customer_id == tx.customer_id && sub.store == tx.store)
            .collect();
        if tx.store == "play_store" {
            let want = crate::rest_v1::base_order_id(&tx.store_transaction_id);
            return mine.into_iter().find(|sub| {
                let key = sub
                    .original_transaction_id
                    .as_deref()
                    .or(sub.store_transaction_id.as_deref())
                    .unwrap_or(&sub.store_key);
                crate::rest_v1::base_order_id(key) == want
            });
        }
        if let Some(found) = mine.iter().find(|sub| {
            sub.store_transaction_id.as_deref() == Some(tx.store_transaction_id.as_str())
                || sub.store_key == tx.store_transaction_id
                || sub.original_transaction_id.as_deref() == Some(tx.store_transaction_id.as_str())
        }) {
            return Some(found);
        }
        mine.into_iter()
            .filter(|sub| {
                (sub.product_identifier == tx.product_identifier
                    || sub.auto_renew_product_id.as_deref() == Some(tx.product_identifier.as_str()))
                    && sub.original_purchase_date <= tx.purchased_at
            })
            .max_by_key(|sub| sub.original_purchase_date)
    };
    let chain_key = |tx: &ChainTx| -> String {
        if tx.store == "play_store" {
            return format!(
                "{}|g|{}",
                tx.customer_id,
                crate::rest_v1::base_order_id(&tx.store_transaction_id)
            );
        }
        match sub_for(tx) {
            Some(sub) => format!("{}|s|{}", tx.customer_id, sub.id),
            None => format!("{}|t|{}", tx.customer_id, tx.store_transaction_id),
        }
    };
    let mut chains: BTreeMap<String, Vec<&ChainTx>> = BTreeMap::new();
    for tx in &chain {
        if !kinds.contains(&tx.kind) {
            continue;
        }
        chains.entry(chain_key(tx)).or_default().push(tx);
    }
    for list in chains.values_mut() {
        list.sort_by_key(|tx| tx.purchased_at);
    }

    let mut out = Vec::new();
    let mut cursor_keys = Vec::new();
    for row in &rows {
        let tx = ChainTx {
            id: row.get("id"),
            customer_id: row.get("customer_id"),
            store: row.get("store"),
            store_transaction_id: row.get("store_transaction_id"),
            product_identifier: row.get("product_identifier"),
            kind: row.get("kind"),
            purchased_at: row.get("purchased_at"),
            created_at: row.get("created_at"),
        };
        let customer = info.get(&tx.customer_id);
        let sub = if tx.kind == "one_time" {
            None
        } else {
            sub_for(&tx)
        };
        let current = sub.is_some_and(|sub| {
            sub.store_transaction_id
                .as_deref()
                .unwrap_or(&sub.store_key)
                == tx.store_transaction_id
        });
        let key = format!("{}|{}", tx.store, tx.store_transaction_id);
        let refunded_at = if refunds.contains_key(&key) && !reversals.contains_key(&key) {
            refunds.get(&key).copied()
        } else if current {
            sub.and_then(|sub| sub.refunded_at)
        } else {
            None
        };
        let identity = fr_core::entitlements::ProductIdentity {
            store: &tx.store,
            product_identifier: &tx.product_identifier,
            product_plan_identifier: sub.and_then(|sub| sub.product_plan_identifier.as_deref()),
        };
        let keys = fr_core::entitlements::product_keys_for(&identity);
        let product = keys
            .iter()
            .find_map(|key| {
                products.iter().find(|product| {
                    product.store_identifier == *key
                        && row
                            .get::<_, Option<String>>("app_id")
                            .is_some_and(|app_id| product.app_id == app_id)
                })
            })
            .or_else(|| {
                keys.iter().find_map(|key| {
                    products
                        .iter()
                        .find(|product| product.store_identifier == *key)
                })
            });
        let chain_list = chains.get(&chain_key(&tx));
        let index = chain_list
            .and_then(|list| list.iter().position(|item| item.id == tx.id))
            .unwrap_or(0);
        let expires_at: Option<DateTime<Utc>> = row.get("expires_at");
        let auto = tx.kind != "one_time"
            && match product {
                Some(product) => product.product_type == "subscription",
                None => expires_at.is_some(),
            };
        let price_amount: Option<f64> = row.get("price_amount");
        let tax_amount: Option<f64> = row.get("tax_amount");
        let rate = commission_rate(&tx.store);
        let tax = fr_core::tax::tax_share(&fr_core::tax::TaxedRow {
            store: tx.store.clone(),
            country: row.get("country_code"),
            tax_amount,
            price_amount,
        });
        let split = fr_core::tax::split_gross(1.0, tax, rate);
        let usd: f64 = row.get("revenue_usd");
        let grace = if current {
            match (
                sub.and_then(|sub| sub.grace_period_expires_date),
                row.get::<_, Option<DateTime<Utc>>>("expires_at"),
            ) {
                (Some(grace), Some(expires)) if grace > expires => Some(grace),
                _ => None,
            }
        } else {
            None
        };
        let expires = expires_at;
        let entitlement_list: Vec<&String> = entitlements
            .iter()
            .filter(|(_, products)| {
                keys.iter()
                    .any(|key| products.iter().any(|product| product == key))
            })
            .map(|(name, _)| name)
            .collect();
        let country: Option<String> = row.get("country_code");
        let mut values = ExportRow::new();
        values.set(
            "rc_original_app_user_id",
            ExportValue::opt_text(customer.map(|c| c.original_app_user_id.as_str())),
        );
        values.set(
            "rc_last_seen_app_user_id_alias",
            ExportValue::opt_text(customer.map(|c| c.last_alias.as_str())),
        );
        values.set(
            "country",
            ExportValue::opt_text(
                country
                    .as_deref()
                    .or_else(|| customer.and_then(|c| c.last_seen_country.as_deref())),
            ),
        );
        values.set(
            "country_source",
            ExportValue::opt_text(if country.is_some() {
                Some("from_sdk")
            } else if customer.is_some_and(|c| c.last_seen_country.is_some()) {
                Some("estimated")
            } else {
                None
            }),
        );
        values.set(
            "product_identifier",
            ExportValue::Text(tx.product_identifier.clone()),
        );
        values.set(
            "product_display_name",
            ExportValue::opt_text(product.and_then(|p| p.display_name.as_deref())),
        );
        values.set(
            "product_duration",
            ExportValue::opt_text(product.and_then(|p| p.duration.as_deref())),
        );
        values.set("start_time", ExportValue::Timestamp(tx.purchased_at));
        values.set(
            "end_time",
            ExportValue::opt_time(if auto { expires } else { None }),
        );
        values.set("grace_period_end_time", ExportValue::opt_time(grace));
        values.set(
            "effective_end_time",
            ExportValue::opt_time(refunded_at.or(grace).or(expires)),
        );
        values.set("store", ExportValue::Text(tx.store.clone()));
        values.set("is_auto_renewable", ExportValue::Bool(auto));
        values.set("is_trial_period", ExportValue::Bool(tx.kind == "trial"));
        values.set(
            "is_in_intro_offer_period",
            ExportValue::Bool(current && sub.is_some_and(|sub| sub.period_type == "intro")),
        );
        values.set("is_sandbox", ExportValue::Bool(row.get("is_sandbox")));
        values.set(
            "price_in_usd",
            ExportValue::Float(if refunded_at.is_some() { 0.0 } else { usd }),
        );
        values.set("purchase_price_in_usd", ExportValue::Float(usd));
        values.set("takehome_percentage", ExportValue::Float(split.proceeds));
        values.set("tax_percentage", ExportValue::Float(split.tax_percentage));
        values.set(
            "commission_percentage",
            ExportValue::Float(split.commission_percentage),
        );
        values.set(
            "store_transaction_id",
            ExportValue::Text(tx.store_transaction_id.clone()),
        );
        values.set(
            "original_store_transaction_id",
            ExportValue::Text(if tx.store == "play_store" {
                crate::rest_v1::base_order_id(&tx.store_transaction_id)
            } else {
                sub.map(SubRow::chain_key)
                    .unwrap_or_else(|| tx.store_transaction_id.clone())
            }),
        );
        values.set("refunded_at", ExportValue::opt_time(refunded_at));
        values.set(
            "unsubscribe_detected_at",
            ExportValue::opt_time(if current {
                sub.and_then(|sub| sub.unsubscribe_detected_at)
            } else {
                None
            }),
        );
        values.set(
            "billing_issues_detected_at",
            ExportValue::opt_time(if current {
                sub.and_then(|sub| sub.billing_issues_detected_at)
            } else {
                None
            }),
        );
        values.set(
            "purchased_currency",
            ExportValue::opt_text(row.get::<_, Option<String>>("price_currency").as_deref()),
        );
        values.set(
            "price_in_purchased_currency",
            ExportValue::opt_float(
                price_amount.map(|amount| if refunded_at.is_some() { 0.0 } else { amount }),
            ),
        );
        values.set(
            "purchase_price_in_purchased_currency",
            ExportValue::opt_float(price_amount),
        );
        values.set(
            "entitlement_identifiers",
            ExportValue::Json(
                serde_json::to_string(&entitlement_list).unwrap_or_else(|_| "[]".to_owned()),
            ),
        );
        values.set("renewal_number", ExportValue::Int(index as i64 + 1));
        values.set(
            "is_trial_conversion",
            ExportValue::Bool(
                tx.kind == "renewal"
                    && index > 0
                    && chain_list
                        .and_then(|list| list.get(index - 1))
                        .is_some_and(|previous| previous.kind == "trial"),
            ),
        );
        values.set(
            "presented_offering",
            ExportValue::opt_text(sub.and_then(|sub| sub.presented_offering_id.as_deref())),
        );
        values.set(
            "ownership_type",
            ExportValue::Text(
                sub.map(|sub| sub.ownership_type.clone())
                    .unwrap_or_else(|| "PURCHASED".to_owned()),
            ),
        );
        values.set(
            "reserved_subscriber_attributes",
            ExportValue::Json(
                customer
                    .map(|c| json_of(&c.reserved))
                    .unwrap_or_else(|| "{}".to_owned()),
            ),
        );
        values.set(
            "custom_subscriber_attributes",
            ExportValue::Json(
                customer
                    .map(|c| json_of(&c.custom))
                    .unwrap_or_else(|| "{}".to_owned()),
            ),
        );
        values.set(
            "platform",
            ExportValue::opt_text(customer.and_then(|c| c.last_seen_platform.as_deref())),
        );
        let updated = [
            Some(tx.purchased_at),
            refunds.get(&key).copied(),
            reversals.get(&key).copied(),
            if current {
                sub.map(|sub| sub.updated_at)
            } else {
                None
            },
        ]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(tx.purchased_at);
        values.set("updated_at", ExportValue::Timestamp(updated));
        values.set(
            "offer",
            ExportValue::opt_text(row.get::<_, Option<String>>("offer_id").as_deref()),
        );
        values.set(
            "offer_type",
            ExportValue::opt_text(row.get::<_, Option<String>>("offer_type").as_deref()),
        );
        values.set(
            "first_seen_time",
            ExportValue::opt_time(customer.map(|c| c.first_seen)),
        );
        values.set(
            "auto_resume_time",
            ExportValue::opt_time(if current {
                sub.and_then(|sub| sub.auto_resume_date)
            } else {
                None
            }),
        );
        values.set(
            "app_id",
            ExportValue::opt_text(row.get::<_, Option<String>>("app_id").as_deref()),
        );
        cursor_keys.push((row.get::<_, String>("k"), row.get::<_, String>("id")));
        out.push(values);
    }
    Ok(ExportPage {
        next: next_cursor(limit, &cursor_keys),
        rows: out,
    })
}

// ---- The run state machine ------------------------------------------------------------------

/// How long a claimed run is held before another tick may take it (`LEASE_MS`).
pub const LEASE_MINUTES: i64 = 15;
/// Failed uploads plus ticks that died on one run; after that many the run fails (`MAX_ATTEMPTS`).
pub const MAX_ATTEMPTS: i32 = 3;
/// Retry delays after a failed attempt, in minutes (`RETRY_MINUTES`).
pub const RETRY_MINUTES: [i64; 2] = [10, 30];

/// One claimed run with its job and whether the claim recovered a tick that died.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaimedRun {
    pub run: ExportRunRow,
    pub job: ExportJobRow,
    pub died: bool,
}

/// Claims one run under a lease (`runExport`'s claim): the row moves to `running` only while it is
/// still in the state that was read and due, so two ticks never work on the same run.
pub async fn claim_run(
    client: &Client,
    run_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<ClaimedRun>, QueryError> {
    let row = client
        .query_opt(
            "select r.*, j.id as job_id_check from export_runs r join export_jobs j on j.id = r.job_id \
             where r.id = $1",
            &[&run_id],
        )
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let run = run_from_row(&row);
    let died = run.status == "running";
    let job_row = client
        .query_opt(
            &format!("select {JOB_COLUMNS} from export_jobs where id = $1"),
            &[&run.job_id],
        )
        .await?;
    let Some(job_row) = job_row else {
        return Ok(None);
    };
    let job = job_from_row(&job_row)?;
    let lease = now + Duration::minutes(LEASE_MINUTES);
    let updated = client
        .query_opt(
            "update export_runs set status = 'running', next_attempt_at = $2, \
             started_at = coalesce(started_at, $3), error = null, \
             attempts = attempts + case when $4 then 1 else 0 end \
             where id = $1 and status = $5 and next_attempt_at <= $3 returning *",
            &[&run_id, &lease, &now, &died, &run.status],
        )
        .await?;
    Ok(updated.as_ref().map(|updated| ClaimedRun {
        run: run_from_row(updated),
        job,
        died,
    }))
}

/// Saves where a tick stopped (`progress`) and the files written so far.
pub async fn save_run_progress(
    client: &Client,
    run_id: &str,
    progress: &Value,
    files: &Value,
) -> Result<(), QueryError> {
    client
        .execute(
            "update export_runs set progress = $2, files = $3 where id = $1",
            &[&run_id, progress, files],
        )
        .await?;
    Ok(())
}

/// Puts a run back in the queue for the next tick (the budget ran out, or the job is done for now).
pub async fn requeue_run(
    client: &Client,
    run_id: &str,
    files: &Value,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update export_runs set status = 'queued', next_attempt_at = $2, files = $3 \
             where id = $1",
            &[&run_id, &now, files],
        )
        .await?;
    Ok(())
}

/// Records one failed attempt (`fail` in `run.ts`): a transient failure retries after 10 and 30
/// minutes, anything else ends the run. Returns the run's new status.
pub async fn fail_run(
    client: &Client,
    run_id: &str,
    job_id: &str,
    message: &str,
    transient: bool,
    files: &Value,
    now: DateTime<Utc>,
) -> Result<String, QueryError> {
    let attempts: i32 = client
        .query_one("select attempts from export_runs where id = $1", &[&run_id])
        .await?
        .get(0);
    let attempts = attempts + 1;
    let retry_in = if transient && attempts < MAX_ATTEMPTS {
        RETRY_MINUTES.get((attempts - 1).max(0) as usize).copied()
    } else {
        None
    };
    let error: String = message.chars().take(1000).collect();
    let status = if retry_in.is_some() {
        "queued"
    } else {
        "failed"
    };
    let next = match retry_in {
        Some(minutes) => now + Duration::minutes(minutes),
        None => now,
    };
    client
        .execute(
            "update export_runs set status = $2, attempts = $3, next_attempt_at = $4, \
             error = $5, files = $6, finished_at = $7 where id = $1",
            &[
                &run_id,
                &status,
                &attempts,
                &next,
                &error,
                &files,
                &if retry_in.is_some() { None } else { Some(now) },
            ],
        )
        .await?;
    let job_error: String = message.chars().take(500).collect();
    client
        .execute(
            "update export_jobs set consecutive_failures = consecutive_failures + 1, \
             last_error = $2 where id = $1",
            &[&job_id, &job_error],
        )
        .await?;
    Ok(status.to_owned())
}

/// Completes a run: the counters, the job's cursor and its clean failure streak.
#[allow(clippy::too_many_arguments)]
pub async fn succeed_run(
    client: &Client,
    run_id: &str,
    job_id: &str,
    files: &Value,
    rows: i64,
    bytes: i64,
    cursor: &Value,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update export_runs set status = 'succeeded', files = $2, progress = null, \
             rows = $3, bytes = $4, finished_at = $5, next_attempt_at = $5, error = null \
             where id = $1",
            &[&run_id, files, &(rows as i32), &bytes, &now],
        )
        .await?;
    client
        .execute(
            "update export_jobs set cursor = $2, last_run_at = $3, consecutive_failures = 0, \
             last_error = null where id = $1",
            &[&job_id, cursor, &now],
        )
        .await?;
    Ok(())
}

/// Records when the email with the links went out, before anything else can fail.
pub async fn mark_notified(
    client: &Client,
    run_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update export_runs set notified_at = $2 where id = $1",
            &[&run_id, &now],
        )
        .await?;
    Ok(())
}

/// The queued or running runs that are due, oldest attempt first, with their job.
pub async fn due_runs(
    client: &Client,
    now: DateTime<Utc>,
    limit: usize,
) -> Result<Vec<(ExportRunRow, ExportJobRow)>, QueryError> {
    let rows = client
        .query(
            "select r.id as run_id from export_runs r join export_jobs j on j.id = r.job_id \
             where r.status in ('queued', 'running') and r.next_attempt_at <= $1 \
             order by r.next_attempt_at, r.id limit $2",
            &[&now, &(limit as i64)],
        )
        .await?;
    let mut out = Vec::new();
    for row in &rows {
        let run_id: String = row.get("run_id");
        let found = client
            .query_opt(
                "select r.*, j.id as job_check from export_runs r join export_jobs j on j.id = r.job_id \
                 where r.id = $1",
                &[&run_id],
            )
            .await?;
        let Some(found) = found else { continue };
        let run = run_from_row(&found);
        let Some(job_row) = client
            .query_opt(
                &format!("select {JOB_COLUMNS} from export_jobs where id = $1"),
                &[&run.job_id],
            )
            .await?
        else {
            continue;
        };
        out.push((run, job_from_row(&job_row)?));
    }
    Ok(out)
}

/// Queues a run for every enabled job that is due, moving its `next_run_at` forward
/// (`queueDueExports`). A job with an open run is skipped; the tick that wins the
/// `next_run_at` compare-and-set queues.
pub async fn queue_due_exports(
    client: &mut Client,
    now: DateTime<Utc>,
) -> Result<usize, QueryError> {
    queue_due_exports_inner(client, now, false).await
}

/// `queueDueExports` with Cloud's go-live gate (`pausedProject`, `services/billing/gate.ts`): a
/// paused project's exports of live data stay due and run once Pro starts, from where their cursors
/// stopped. A sandbox-only job keeps running (its data is not live). Self-hosted databases have no
/// billing accounts, so this is the same as [`queue_due_exports`] there.
pub async fn queue_due_exports_paused(
    client: &mut Client,
    now: DateTime<Utc>,
) -> Result<usize, QueryError> {
    queue_due_exports_inner(client, now, true).await
}

async fn queue_due_exports_inner(
    client: &mut Client,
    now: DateTime<Utc>,
    skip_paused: bool,
) -> Result<usize, QueryError> {
    let paused_owners = crate::billing::PAUSED_OWNERS;
    let jobs = client
        .query(
            &format!(
                "select {JOB_COLUMNS} from export_jobs where enabled = true and \
                 next_run_at is not null and next_run_at <= $1 and \
                 (not $2 or environment = 'sandbox' or project_id not in (\
                   select p.id from projects p where p.owner_user_id in ({paused_owners}))) \
                 order by next_run_at, id limit 50"
            ),
            &[&now, &skip_paused],
        )
        .await?;
    let mut queued = 0;
    for row in &jobs {
        let job = job_from_row(row)?;
        let next = next_run_at(
            &job.schedule,
            job.hour_utc,
            job.weekday,
            job.interval_hours,
            now,
        );
        let won = client
            .execute(
                "update export_jobs set next_run_at = $3 where id = $1 and next_run_at = $2",
                &[&job.id, &job.next_run_at, &next],
            )
            .await?;
        if won == 0 {
            continue;
        }
        let starts: Vec<Option<i64>> = job
            .tables
            .iter()
            .map(|table| job.cursor.get(table).and_then(Value::as_i64))
            .collect();
        let window_start = if job.mode == "full" || starts.iter().any(Option::is_none) {
            None
        } else {
            starts
                .iter()
                .flatten()
                .min()
                .and_then(|min| DateTime::from_timestamp_millis(*min))
        };
        let id = fr_core::ids::new_id("exprun_", 14, &random_bytes());
        // The `FOR UPDATE` transaction is one guarded insert here: D1 rejects `BEGIN` and has no row
        // locks, so "no open run" and the insert commit together or not at all.
        let inserted = client
            .execute(
                "insert into export_runs (id, job_id, status, trigger, mode, window_start, \
                 window_end, next_attempt_at, created_at) \
                 select $1, $2, 'queued', 'schedule', $3, $4, $5, $6, $6 \
                 where not exists (select 1 from export_runs \
                                   where job_id = $2 and status in ('queued', 'running'))",
                &[
                    &id,
                    &job.id,
                    &job.mode,
                    &window_start,
                    &job.next_run_at,
                    &now,
                ],
            )
            .await?;
        if inserted > 0 {
            queued += 1;
        }
    }
    Ok(queued)
}

/// Suffix bytes for a queued run's id. `RandomState` seeds itself from the OS (or
/// `crypto.getRandomValues` in a Worker), so two ticks never mint the same id; the id is opaque.
fn random_bytes() -> [u8; 16] {
    use std::hash::{BuildHasher, Hasher};
    let mut bytes = [0u8; 16];
    for chunk in bytes.chunks_mut(8) {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(
            std::time::UNIX_EPOCH
                .elapsed()
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        let value = hasher.finish().to_le_bytes();
        chunk.copy_from_slice(&value[..chunk.len()]);
    }
    bytes
}

/// The `(created_at, job id, project id)` of email runs whose kept files are past their seven days
/// (`pruneEmailExportFiles`).
pub async fn email_runs_to_prune(
    client: &Client,
    now: DateTime<Utc>,
    limit: usize,
) -> Result<Vec<(String, String, String)>, QueryError> {
    let before = now - Duration::days(EMAIL_FILE_DAYS);
    let rows = client
        .query(
            "select r.id, r.job_id, j.project_id from export_runs r join export_jobs j on \
             j.id = r.job_id where j.destination = 'email' and r.files_deleted_at is null \
             and r.finished_at is not null and r.finished_at <= $1 order by r.finished_at \
             limit $2",
            &[&before, &(limit as i64)],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("id"), row.get("job_id"), row.get("project_id")))
        .collect())
}

/// The retention window of email export files, in days (`EMAIL_FILE_DAYS`).
pub const EMAIL_FILE_DAYS: i64 = 7;

/// Marks one run's kept files as deleted (`pruneEmailExportFiles`'s update).
pub async fn mark_run_files_deleted(
    client: &Client,
    run_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update export_runs set files_deleted_at = $2 where id = $1",
            &[&run_id, &now],
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn next_run_is_daily_at_the_hour_strictly_after() {
        // 2026-09-01T12:00Z, hour 3: the next 03:00 is the next day.
        assert_eq!(
            next_run_at("daily", 3, None, None, at("2026-09-01T12:00:00Z")),
            at("2026-09-02T03:00:00Z")
        );
        assert_eq!(
            next_run_at("daily", 3, None, None, at("2026-09-01T01:00:00Z")),
            at("2026-09-01T03:00:00Z")
        );
        // Strictly after: at exactly 03:00 it is tomorrow.
        assert_eq!(
            next_run_at("daily", 3, None, None, at("2026-09-01T03:00:00Z")),
            at("2026-09-02T03:00:00Z")
        );
    }

    #[test]
    fn next_run_weekly_keeps_the_weekday() {
        // 2026-09-01 is a Tuesday (2); weekday 1 is Monday.
        assert_eq!(
            next_run_at("weekly", 3, Some(1), None, at("2026-09-01T12:00:00Z")),
            at("2026-09-07T03:00:00Z")
        );
        // No weekday: Monday.
        assert_eq!(
            next_run_at("weekly", 3, None, None, at("2026-09-01T12:00:00Z")),
            at("2026-09-07T03:00:00Z")
        );
        // Already past Monday 03:00 of the same week.
        assert_eq!(
            next_run_at("weekly", 3, Some(1), None, at("2026-09-01T01:00:00Z")),
            at("2026-09-07T03:00:00Z")
        );
    }

    #[test]
    fn next_run_interval_counts_from_the_hour() {
        // Hour 3 every 6 hours: 03, 09, 15, 21.
        assert_eq!(
            next_run_at("interval", 3, None, Some(6), at("2026-09-01T12:00:00Z")),
            at("2026-09-01T15:00:00Z")
        );
        assert_eq!(
            next_run_at("interval", 3, None, Some(6), at("2026-09-01T21:30:00Z")),
            at("2026-09-02T03:00:00Z")
        );
        // An interval that is not 4, 6, 8 or 12 falls back to 6.
        assert_eq!(
            next_run_at("interval", 3, None, Some(5), at("2026-09-01T12:00:00Z")),
            at("2026-09-01T15:00:00Z")
        );
        assert_eq!(
            next_run_at("interval", 3, None, Some(0), at("2026-09-01T12:00:00Z")),
            at("2026-09-01T15:00:00Z")
        );
    }

    /// The vectors `node_modules/.bin/tsx` printed for the TypeScript's own `nextRunAt`
    /// (`apps/server/src/services/exports/run.ts`), so the port is checked against the source of
    /// truth rather than a re-reading of it.
    #[test]
    fn next_run_matches_the_typescript_vectors() {
        type Case = (
            &'static str,
            i32,
            Option<i32>,
            Option<i32>,
            &'static str,
            &'static str,
        );
        let cases: [Case; 12] = [
            (
                "daily",
                3,
                None,
                None,
                "2026-09-01T12:00:00Z",
                "2026-09-02T03:00:00Z",
            ),
            (
                "daily",
                3,
                None,
                None,
                "2026-09-01T01:00:00Z",
                "2026-09-01T03:00:00Z",
            ),
            (
                "daily",
                3,
                None,
                None,
                "2026-09-01T03:00:00Z",
                "2026-09-02T03:00:00Z",
            ),
            (
                "daily",
                23,
                None,
                None,
                "2026-12-31T23:30:00Z",
                "2027-01-01T23:00:00Z",
            ),
            (
                "weekly",
                3,
                Some(1),
                None,
                "2026-09-01T12:00:00Z",
                "2026-09-07T03:00:00Z",
            ),
            (
                "weekly",
                3,
                Some(1),
                None,
                "2026-09-01T01:00:00Z",
                "2026-09-07T03:00:00Z",
            ),
            (
                "weekly",
                3,
                Some(0),
                None,
                "2026-09-06T04:00:00Z",
                "2026-09-13T03:00:00Z",
            ),
            (
                "interval",
                3,
                None,
                Some(6),
                "2026-09-01T12:00:00Z",
                "2026-09-01T15:00:00Z",
            ),
            (
                "interval",
                3,
                None,
                Some(6),
                "2026-09-01T21:30:00Z",
                "2026-09-02T03:00:00Z",
            ),
            (
                "interval",
                3,
                None,
                Some(4),
                "2026-09-01T02:59:59Z",
                "2026-09-01T03:00:00Z",
            ),
            (
                "interval",
                3,
                None,
                Some(12),
                "2026-09-01T15:00:00Z",
                "2026-09-02T03:00:00Z",
            ),
            (
                "interval",
                3,
                None,
                Some(5),
                "2026-09-01T12:00:00Z",
                "2026-09-01T15:00:00Z",
            ),
        ];
        for (schedule, hour, weekday, interval, after, expected) in cases {
            assert_eq!(
                next_run_at(schedule, hour, weekday, interval, at(after)),
                at(expected),
                "{schedule} {hour} {weekday:?} {interval:?} after {after}"
            );
        }
    }

    #[test]
    fn object_keys_follow_the_days_and_parts() {
        let end = at("2026-09-01T03:00:00Z");
        assert_eq!(
            object_key(None, "transactions", end, 1, "csv.gz"),
            "2026-09-01/transactions_20260901T030000Z.csv.gz"
        );
        assert_eq!(
            object_key(Some("/exports/"), "customers", end, 2, "csv"),
            "exports/2026-09-01/customers_20260901T030000Z_part2.csv"
        );
        assert_eq!(
            object_key(Some(""), "events", end, 1, "parquet"),
            "2026-09-01/events_20260901T030000Z.parquet"
        );
    }

    #[test]
    fn the_catalog_is_the_typescripts() {
        assert_eq!(EXPORT_TABLES.len(), 6);
        assert_eq!(columns("transactions").unwrap().len(), 43);
        assert_eq!(columns("customers").unwrap().len(), 13);
        assert_eq!(columns("subscriptions").unwrap().len(), 26);
        assert_eq!(columns("events").unwrap().len(), 14);
        assert_eq!(columns("paywall_events").unwrap().len(), 17);
        assert_eq!(columns("virtual_currency").unwrap().len(), 21);
        assert!(columns("nope").is_none());
    }

    #[test]
    fn columns_for_keeps_catalog_order_and_drops_duplicates() {
        let selected = vec![
            "updated_at".to_owned(),
            "country".to_owned(),
            "country".to_owned(),
        ];
        let names: Vec<&str> = columns_for("customers", Some(&selected))
            .iter()
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(names, vec!["country", "updated_at"]);
        // None, or an empty list, means every column.
        assert_eq!(columns_for("customers", None).len(), 13);
        assert_eq!(columns_for("customers", Some(&[])).len(), 13);
    }
}
