//! Data for the Webhook integration pages, ported from the webhook parts of
//! `apps/dashboard/src/pages/setup/data.ts` and `components/DeliveryDrawer.tsx`:
//! `GET …/integrations/webhooks`, `GET …/webhooks` (enabled states), one webhook,
//! `GET …/webhooks/{id}/deliveries` and `GET …/webhooks/{id}/deliveries/{delivery}`.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

use crate::api::{self, ApiError};
use crate::fmt::encode_uri_component;
use crate::pages::catalog::{list_all, Page};
use crate::pages::settings_lib::base;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Webhook {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub environment: Option<String>,
    #[serde(default)]
    pub event_types: Vec<String>,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub signing_secret: Option<String>,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct WebhookState {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct AppLite {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SetupHealth {
    #[serde(default)]
    pub webhooks: HealthWebhooks,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct HealthWebhooks {
    #[serde(default)]
    pub failing: Vec<FailingWebhook>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct FailingWebhook {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub last_status: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Delivery {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub event_id: String,
    #[serde(default)]
    pub event_type: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub attempts: i64,
    #[serde(default)]
    pub next_attempt_at: Option<f64>,
    #[serde(default)]
    pub response_status: Option<f64>,
    #[serde(default)]
    pub response_ms: Option<f64>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub created_at: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct DeliveryDetail {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub attempts: i64,
    #[serde(default)]
    pub next_attempt_at: Option<f64>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub request: Option<DeliveryRequest>,
    #[serde(default)]
    pub request_body: Option<String>,
    #[serde(default)]
    pub curl: Option<String>,
    #[serde(default)]
    pub attempt_log: Vec<DeliveryAttempt>,
    #[serde(default)]
    pub attempt_log_kept_days: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum DeliveryRequest {
    Object(RequestObject),
    Text(String),
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RequestObject {
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub headers: Vec<RequestHeader>,
    #[serde(default)]
    pub body: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RequestHeader {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct DeliveryAttempt {
    #[serde(default)]
    pub attempted_at: f64,
    #[serde(default)]
    pub response_status: Option<f64>,
    #[serde(default)]
    pub response_ms: Option<f64>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub response_body: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub request: Option<String>,
}

async fn states_for(project_id: &str) -> Result<HashMap<String, bool>, ApiError> {
    let page: Page<WebhookState> = api::get(&format!("{}/webhooks", base(project_id))).await?;
    Ok(page
        .items
        .into_iter()
        .map(|state| (state.id, state.enabled))
        .collect())
}

pub async fn webhooks(project_id: &str) -> Result<Vec<Webhook>, ApiError> {
    let mut hooks: Vec<Webhook> =
        list_all(&format!("{}/integrations/webhooks", base(project_id))).await?;
    let states = states_for(project_id).await?;
    for hook in &mut hooks {
        if let Some(enabled) = states.get(&hook.id) {
            hook.enabled = *enabled;
        }
    }
    Ok(hooks)
}

pub async fn webhook(project_id: &str, webhook_id: &str) -> Result<Webhook, ApiError> {
    let mut hook: Webhook = api::get(&format!(
        "{}/integrations/webhooks/{}",
        base(project_id),
        encode_uri_component(webhook_id)
    ))
    .await?;
    let states = states_for(project_id).await?;
    if let Some(enabled) = states.get(&hook.id) {
        hook.enabled = *enabled;
    }
    Ok(hook)
}

pub async fn apps(project_id: &str) -> Result<Vec<AppLite>, ApiError> {
    list_all(&format!("{}/apps", base(project_id))).await
}

pub async fn setup_health(project_id: &str) -> Result<SetupHealth, ApiError> {
    api::get(&format!("{}/setup_health", base(project_id))).await
}

pub async fn deliveries(
    project_id: &str,
    webhook_id: &str,
    status: &str,
    starting_after: Option<&str>,
) -> Result<Page<Delivery>, ApiError> {
    let mut url = format!(
        "{}/webhooks/{}/deliveries?limit=25",
        base(project_id),
        encode_uri_component(webhook_id)
    );
    if !status.is_empty() && status != "all" {
        url.push_str(&format!("&status={}", encode_uri_component(status)));
    }
    if let Some(after) = starting_after {
        url.push_str(&format!("&starting_after={}", encode_uri_component(after)));
    }
    api::get(&url).await
}

pub async fn delivery(
    project_id: &str,
    webhook_id: &str,
    delivery_id: &str,
) -> Result<DeliveryDetail, ApiError> {
    api::get(&format!(
        "{}/webhooks/{}/deliveries/{}",
        base(project_id),
        encode_uri_component(webhook_id),
        encode_uri_component(delivery_id)
    ))
    .await
}

pub async fn set_enabled(
    project_id: &str,
    webhook_id: &str,
    enabled: bool,
) -> Result<Webhook, ApiError> {
    api::post(
        &format!(
            "{}/integrations/webhooks/{}",
            base(project_id),
            encode_uri_component(webhook_id)
        ),
        &serde_json::json!({ "enabled": enabled }),
    )
    .await
}

pub async fn send_test(project_id: &str, webhook_id: &str) -> Result<Value, ApiError> {
    api::post_empty(&format!(
        "{}/integrations/webhooks/{}/test",
        base(project_id),
        encode_uri_component(webhook_id)
    ))
    .await
}

pub async fn retry_delivery(
    project_id: &str,
    webhook_id: &str,
    delivery_id: &str,
) -> Result<Value, ApiError> {
    api::post_empty(&format!(
        "{}/webhooks/{}/deliveries/{}/retry",
        base(project_id),
        encode_uri_component(webhook_id),
        encode_uri_component(delivery_id)
    ))
    .await
}

pub async fn delete_webhook(project_id: &str, webhook_id: &str) -> Result<Value, ApiError> {
    api::delete(&format!(
        "{}/integrations/webhooks/{}",
        base(project_id),
        encode_uri_component(webhook_id)
    ))
    .await
}

/// `pretty` in DeliveryDrawer.tsx: re-indent JSON, leave anything else as typed.
pub fn pretty(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| serde_json::to_string_pretty(&value).ok())
        .unwrap_or_else(|| body.to_string())
}
