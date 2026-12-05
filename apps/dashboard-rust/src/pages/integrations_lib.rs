//! Shapes for the integration catalogue and partner pages, from
//! `apps/dashboard/src/pages/setup/data.ts`.

use std::collections::HashMap;

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct IntegrationOption {
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub label: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct FieldWhen {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct IntegrationField {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub label: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub options: Vec<IntegrationOption>,
    #[serde(default)]
    pub hint: Option<String>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub when: Option<FieldWhen>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct IntegrationType {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub default_environment: Option<String>,
    #[serde(default)]
    pub event_names: bool,
    #[serde(default)]
    pub fields: Vec<IntegrationField>,
    #[serde(default)]
    pub docs_url: String,
    #[serde(default)]
    pub api: Option<String>,
    #[serde(default)]
    pub connection: bool,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct IntegrationCatalog {
    #[serde(default)]
    pub items: Vec<IntegrationType>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct SecretState {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct IntegrationStatus {
    #[serde(default)]
    pub last_delivered_at: Option<f64>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub consecutive_failures: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Integration {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub environment: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub event_types: Vec<String>,
    #[serde(default)]
    pub settings: HashMap<String, serde_json::Value>,
    #[serde(default)]
    pub secrets: HashMap<String, SecretState>,
    #[serde(default)]
    pub event_names: HashMap<String, String>,
    #[serde(default)]
    pub status: IntegrationStatus,
    #[serde(default)]
    pub created_at: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct IntegrationDelivery {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub event_id: String,
    #[serde(default)]
    pub event_type: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub attempts: f64,
    #[serde(default)]
    pub sent_as: Option<String>,
    #[serde(default)]
    pub response_status: Option<f64>,
    #[serde(default)]
    pub response_ms: Option<f64>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub created_at: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct IntegrationDeliveryList {
    #[serde(default)]
    pub items: Vec<IntegrationDelivery>,
    #[serde(default)]
    pub next_page: Option<String>,
}

/// The order React's sort produces for the catalogue at this commit (the cards are grouped by
/// category, with its comparator's quirks). Unknown partner types are placed after these, by
/// category and name.
pub const CATALOG_ORDER: [&str; 38] = [
    "webhooks",
    "exports",
    "bigquery",
    "amplitude",
    "firebase",
    "mixpanel",
    "mparticle",
    "posthog",
    "segment",
    "statsig",
    "superwall",
    "telemetrydeck",
    "adjust",
    "airbridge",
    "apple_search_ads",
    "appsflyer",
    "appstack",
    "asapty",
    "branch",
    "kochava",
    "meta",
    "google_tag_manager",
    "singular",
    "solarengine",
    "splitmetrics",
    "tenjin",
    "slack",
    "airship",
    "braze",
    "clevertap",
    "customerio",
    "discord",
    "intercom",
    "iterable",
    "onesignal",
    "admob",
    "intercom_inbox",
    "zendesk",
];

pub fn catalog_position(kind: &str) -> Option<usize> {
    CATALOG_ORDER.iter().position(|id| *id == kind)
}

pub const CATS: [(&str, &str, &str); 6] = [
    (
        "core",
        "Core tools",
        "Connect FullRevenue to your own backend and data warehouse.",
    ),
    (
        "analytics",
        "Analytics",
        "See purchase events next to product usage.",
    ),
    (
        "attribution",
        "Attribution",
        "Tie revenue back to the ad campaigns that brought each customer.",
    ),
    (
        "marketing",
        "Marketing",
        "Message customers based on their plan and billing state.",
    ),
    (
        "ads",
        "Ads",
        "Ad revenue and rewarded ads next to subscription revenue.",
    ),
    (
        "support",
        "Support",
        "Show subscription details next to support conversations.",
    ),
];

pub const BUILT_IN: [(&str, &str, &str, &str); 2] = [
    ("webhooks", "Webhooks", "core", "Send every purchase event to your own server as it happens, signed and retried."),
    ("exports", "Scheduled Data Exports", "core", "Daily or weekly CSV or Parquet files of transactions, customers and events in S3, R2 or Google Cloud Storage."),
];

fn base(project_id: &str) -> String {
    format!("/v2/projects/{project_id}/integrations")
}

pub async fn types(project_id: &str) -> Result<Vec<IntegrationType>, crate::api::ApiError> {
    Ok(
        crate::api::get::<IntegrationCatalog>(&format!("{}/catalog", base(project_id)))
            .await?
            .items,
    )
}

pub async fn partners(project_id: &str) -> Result<Vec<Integration>, crate::api::ApiError> {
    crate::pages::catalog::list_all::<Integration>(&format!("{}/partners", base(project_id))).await
}

pub async fn apps(
    project_id: &str,
) -> Result<Vec<crate::pages::webhooks_lib::AppLite>, crate::api::ApiError> {
    Ok(crate::pages::setup_lib::apps(project_id)
        .await?
        .into_iter()
        .map(|app| crate::pages::webhooks_lib::AppLite {
            id: app.id,
            name: app.name,
        })
        .collect())
}

pub async fn deliveries(
    project_id: &str,
    integration_id: &str,
    status: &str,
) -> Result<IntegrationDeliveryList, crate::api::ApiError> {
    let filter = if status == "all" {
        String::new()
    } else {
        format!("&status={status}")
    };
    crate::api::get(&format!(
        "{}/partners/{integration_id}/deliveries?limit=25{filter}",
        base(project_id)
    ))
    .await
}

pub async fn delivery(
    project_id: &str,
    integration_id: &str,
    delivery_id: &str,
) -> Result<crate::pages::webhooks_lib::DeliveryDetail, crate::api::ApiError> {
    crate::api::get(&format!(
        "{}/partners/{integration_id}/deliveries/{delivery_id}",
        base(project_id)
    ))
    .await
}

pub async fn retry(
    project_id: &str,
    integration_id: &str,
    delivery_id: &str,
) -> Result<serde_json::Value, crate::api::ApiError> {
    crate::api::post_empty(&format!(
        "{}/partners/{integration_id}/deliveries/{delivery_id}/retry",
        base(project_id)
    ))
    .await
}
