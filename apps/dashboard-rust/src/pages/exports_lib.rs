//! Shapes and API calls for Scheduled data exports, from
//! `apps/dashboard/src/pages/setup/Exports.tsx` and `setup/data.ts`.

use std::collections::HashMap;

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ExportConfig {
    #[serde(default)]
    pub bucket: Option<String>,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub access_key_id: Option<String>,
    #[serde(default)]
    pub credential_type: Option<String>,
    #[serde(default)]
    pub recipients: Option<Vec<String>>,
    #[serde(default)]
    pub subject_prefix: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct SecretState {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct DataExport {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub destination: String,
    #[serde(default)]
    pub config: ExportConfig,
    #[serde(default)]
    pub credentials: HashMap<String, SecretState>,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub compression: String,
    #[serde(default)]
    pub schedule: String,
    #[serde(default)]
    pub hour_utc: f64,
    #[serde(default)]
    pub weekday: Option<f64>,
    #[serde(default)]
    pub interval_hours: Option<f64>,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub split_files: bool,
    #[serde(default)]
    pub tables: Vec<String>,
    #[serde(default)]
    pub columns: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub environment: Option<String>,
    #[serde(default)]
    pub next_run_at: Option<f64>,
    #[serde(default)]
    pub last_run_at: Option<f64>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub consecutive_failures: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ExportColumn {
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ExportTableColumns {
    #[serde(default)]
    pub table: String,
    #[serde(default)]
    pub columns: Vec<ExportColumn>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ExportColumns {
    #[serde(default)]
    pub items: Vec<ExportTableColumns>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ExportFile {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub rows: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ExportRun {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub trigger: String,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub window_start: Option<f64>,
    #[serde(default)]
    pub next_attempt_at: Option<f64>,
    #[serde(default)]
    pub files: Vec<ExportFile>,
    #[serde(default)]
    pub rows: f64,
    #[serde(default)]
    pub bytes: f64,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub started_at: Option<f64>,
    #[serde(default)]
    pub created_at: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ExportRuns {
    #[serde(default)]
    pub items: Vec<ExportRun>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ExportCheck {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub message: String,
}

pub const DEST_LABELS: [(&str, &str); 5] = [
    ("s3", "Amazon S3"),
    ("r2", "Cloudflare R2"),
    ("gcs", "Google Cloud Storage"),
    ("azure", "Azure Blob Storage"),
    ("email", "Email"),
];

pub const TABLES: [(&str, &str); 6] = [
    (
        "transactions",
        "One row per purchase, trial and renewal, with RevenueCat's export columns.",
    ),
    (
        "customers",
        "App user ids, aliases, first and last seen, attributes.",
    ),
    ("subscriptions", "The current state of every subscription."),
    (
        "events",
        "Every event webhooks receive, with its JSON body.",
    ),
    (
        "paywall_events",
        "Paywall impressions, closes, cancels and purchase attempts the SDK reports.",
    ),
    (
        "virtual_currency",
        "Every in-app currency balance change, with RevenueCat's In-App Currency columns.",
    ),
];

pub const INTERVALS: [f64; 4] = [4.0, 6.0, 8.0, 12.0];
pub const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

pub fn dest_label(destination: &str) -> &'static str {
    DEST_LABELS
        .iter()
        .find(|(id, _)| *id == destination)
        .map(|(_, label)| *label)
        .unwrap_or("Amazon S3")
}

pub fn scheme(destination: &str) -> &'static str {
    match destination {
        "r2" => "r2",
        "gcs" => "gs",
        "azure" => "azure",
        "email" => "email",
        _ => "s3",
    }
}

pub fn schedule_text(export: &DataExport) -> String {
    let hour = export.hour_utc as i64;
    if export.schedule == "interval" {
        let interval = export.interval_hours.unwrap_or(6.0) as i64;
        return format!("Every {interval} hours from {hour:02}:00 UTC");
    }
    let day = if export.schedule == "weekly" {
        let index = export.weekday.unwrap_or(1.0) as usize;
        format!("Every {}", DAYS.get(index).copied().unwrap_or("Monday"))
    } else {
        "Every day".to_string()
    };
    format!("{day} at {hour:02}:00 UTC")
}

pub fn where_text(export: &DataExport) -> String {
    if export.destination == "email" {
        return export
            .config
            .recipients
            .clone()
            .unwrap_or_default()
            .join(", ");
    }
    format!(
        "{}://{}/{}",
        scheme(&export.destination),
        export.config.bucket.clone().unwrap_or_default(),
        export.config.prefix.clone().unwrap_or_default()
    )
}

pub fn bytes_label(n: f64) -> String {
    if n < 1024.0 {
        format!("{} B", n as i64)
    } else if n < 1024.0 * 1024.0 {
        format!("{:.1} KB", n / 1024.0)
    } else {
        format!("{:.1} MB", n / 1024.0 / 1024.0)
    }
}

pub fn secret_field(destination: &str, credential_type: Option<&str>) -> Option<&'static str> {
    match destination {
        "email" => None,
        "azure" => Some("connection_string"),
        "gcs" if credential_type != Some("hmac") => Some("service_account_json"),
        _ => Some("secret_access_key"),
    }
}

pub fn run_tone(status: &str) -> &'static str {
    match status {
        "succeeded" => "up",
        "queued" | "running" => "info",
        "failed" => "down",
        _ => "muted",
    }
}

fn base(project_id: &str) -> String {
    format!("/v2/projects/{project_id}/integrations/exports")
}

pub async fn exports(project_id: &str) -> Result<Vec<DataExport>, crate::api::ApiError> {
    crate::pages::catalog::list_all::<DataExport>(&base(project_id)).await
}

pub async fn export(project_id: &str, export_id: &str) -> Result<DataExport, crate::api::ApiError> {
    crate::api::get(&format!(
        "{}/{}",
        base(project_id),
        crate::fmt::encode_uri_component(export_id)
    ))
    .await
}

pub async fn columns(project_id: &str) -> Result<Vec<ExportTableColumns>, crate::api::ApiError> {
    Ok(
        crate::api::get::<ExportColumns>(&format!("{}/columns", base(project_id)))
            .await?
            .items,
    )
}

pub async fn runs(
    project_id: &str,
    export_id: &str,
) -> Result<Vec<ExportRun>, crate::api::ApiError> {
    Ok(crate::api::get::<ExportRuns>(&format!(
        "{}/{}/runs?limit=50",
        base(project_id),
        crate::fmt::encode_uri_component(export_id)
    ))
    .await?
    .items)
}

pub async fn check(project_id: &str, export_id: &str) -> Result<ExportCheck, crate::api::ApiError> {
    crate::api::post_empty(&format!(
        "{}/{}/actions/check",
        base(project_id),
        crate::fmt::encode_uri_component(export_id)
    ))
    .await
}
