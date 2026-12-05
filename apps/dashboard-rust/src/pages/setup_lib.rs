//! Shapes and queries shared by the Apps, API keys and app configuration pages, ported from
//! `apps/dashboard/src/pages/setup/data.ts`: the app and its store settings, public and secret keys,
//! setup health, SDK builds and the small store tables the pages share.

use crate::api::{self, ApiError};
use crate::pages::catalog::{list_all, v2, Product};
use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct App {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub custom_url_scheme: Option<String>,
    #[serde(default)]
    pub app_store: Option<AppStore>,
    #[serde(default)]
    pub mac_app_store: Option<MacAppStore>,
    #[serde(default)]
    pub play_store: Option<PlayStore>,
    #[serde(default)]
    pub amazon: Option<AmazonApp>,
    #[serde(default)]
    pub galaxy: Option<GalaxyApp>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct AppStore {
    #[serde(default)]
    pub bundle_id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct MacAppStore {
    #[serde(default)]
    pub bundle_id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PlayStore {
    #[serde(default)]
    pub package_name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct AmazonApp {
    #[serde(default)]
    pub package_name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct GalaxyApp {
    #[serde(default)]
    pub package_name: String,
}

#[derive(Clone)]
pub struct StoreInfo {
    pub label: &'static str,
    pub icon: &'static str,
    pub id_label: Option<&'static str>,
    pub id_field: Option<&'static str>,
}

pub const STORES: &[(&str, StoreInfo)] = &[
    (
        "app_store",
        StoreInfo {
            label: "App Store",
            icon: "apple",
            id_label: Some("Bundle ID"),
            id_field: Some("bundle_id"),
        },
    ),
    (
        "mac_app_store",
        StoreInfo {
            label: "Mac App Store",
            icon: "apple",
            id_label: Some("Bundle ID"),
            id_field: Some("bundle_id"),
        },
    ),
    (
        "play_store",
        StoreInfo {
            label: "Google Play",
            icon: "play",
            id_label: Some("Package name"),
            id_field: Some("package_name"),
        },
    ),
    (
        "test_store",
        StoreInfo {
            label: "Test Store",
            icon: "flask",
            id_label: None,
            id_field: None,
        },
    ),
    (
        "amazon",
        StoreInfo {
            label: "Amazon Appstore",
            icon: "apps",
            id_label: Some("Package name"),
            id_field: Some("package_name"),
        },
    ),
    (
        "stripe",
        StoreInfo {
            label: "Stripe",
            icon: "web",
            id_label: None,
            id_field: None,
        },
    ),
    (
        "rc_billing",
        StoreInfo {
            label: "Web Billing",
            icon: "web",
            id_label: None,
            id_field: None,
        },
    ),
    (
        "roku",
        StoreInfo {
            label: "Roku",
            icon: "apps",
            id_label: None,
            id_field: None,
        },
    ),
    (
        "paddle",
        StoreInfo {
            label: "Paddle",
            icon: "web",
            id_label: None,
            id_field: None,
        },
    ),
    (
        "galaxy",
        StoreInfo {
            label: "Galaxy Store",
            icon: "phone",
            id_label: Some("Package name"),
            id_field: Some("package_name"),
        },
    ),
];

pub fn store(kind: &str) -> &'static StoreInfo {
    STORES
        .iter()
        .find(|(id, _)| *id == kind)
        .map(|(_, info)| info)
        .unwrap_or(&StoreInfo {
            label: "App",
            icon: "apps",
            id_label: None,
            id_field: None,
        })
}

pub fn store_id(app: &App) -> Option<String> {
    app.app_store
        .as_ref()
        .map(|store| store.bundle_id.clone())
        .filter(|id| !id.is_empty())
        .or_else(|| {
            app.mac_app_store
                .as_ref()
                .map(|store| store.bundle_id.clone())
                .filter(|id| !id.is_empty())
        })
        .or_else(|| {
            app.play_store
                .as_ref()
                .map(|store| store.package_name.clone())
                .filter(|id| !id.is_empty())
        })
        .or_else(|| {
            app.amazon
                .as_ref()
                .map(|store| store.package_name.clone())
                .filter(|id| !id.is_empty())
        })
        .or_else(|| {
            app.galaxy
                .as_ref()
                .map(|store| store.package_name.clone())
                .filter(|id| !id.is_empty())
        })
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PublicKey {
    #[serde(default)]
    pub key: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct KeyInfo {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub key_id: Option<String>,
    #[serde(default)]
    pub issuer_id: Option<String>,
    #[serde(default)]
    pub vendor_number: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ClientEmail {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub client_email: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Configured {
    #[serde(default)]
    pub configured: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct StripeKey {
    #[serde(default)]
    pub configured: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PaddleKey {
    #[serde(default)]
    pub configured: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ServiceAccount {
    #[serde(default)]
    pub configured: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Credentials {
    #[serde(default)]
    pub subscription_key: KeyInfo,
    #[serde(default)]
    pub app_store_connect_api_key: KeyInfo,
    #[serde(default)]
    pub shared_secret: Configured,
    #[serde(default)]
    pub play_service_account: ClientEmail,
    #[serde(default)]
    pub xcode_certificate: Configured,
    #[serde(default)]
    pub amazon_shared_secret: Configured,
    #[serde(default)]
    pub stripe_secret_key: StripeKey,
    #[serde(default)]
    pub paddle_api_key: PaddleKey,
    #[serde(default)]
    pub roku_api_key: Configured,
    #[serde(default)]
    pub galaxy_service_account: ServiceAccount,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct StripeSettings {
    #[serde(default)]
    pub connection: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PaddleSettings {
    #[serde(default)]
    pub events: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SampleApp {
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RejectedRequest {
    #[serde(default)]
    pub at: f64,
    #[serde(default)]
    pub message: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RejectedRequests {
    #[serde(default)]
    pub last_24h: i64,
    #[serde(default)]
    pub last: Option<RejectedRequest>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct StoreSettings {
    #[serde(default)]
    pub api_origin: String,
    #[serde(default)]
    pub notification_url: Option<String>,
    #[serde(default)]
    pub notification_forward_url: Option<String>,
    #[serde(default)]
    pub sample_apps: Vec<SampleApp>,
    #[serde(default)]
    pub last_notification_at: Option<f64>,
    #[serde(default)]
    pub last_notification_error: Option<String>,
    #[serde(default)]
    pub rejected_requests: Option<RejectedRequests>,
    #[serde(default)]
    pub track_new_purchases: bool,
    #[serde(default)]
    pub allow_unsigned_receipts: bool,
    #[serde(default)]
    pub credentials: Credentials,
    #[serde(default)]
    pub stripe: Option<StripeSettings>,
    #[serde(default)]
    pub paddle: Option<PaddleSettings>,
    #[serde(default)]
    pub small_business_program: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SdkVersion {
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub platform_flavor: String,
    #[serde(default)]
    pub platform_flavor_version: Option<String>,
    #[serde(default)]
    pub sdk_version: String,
    #[serde(default)]
    pub support: String,
    #[serde(default)]
    pub caveats: Vec<String>,
    #[serde(default)]
    pub customers_30d: f64,
    #[serde(default)]
    pub platform_version: Option<String>,
    #[serde(default)]
    pub last_seen_at: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct HealthApp {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub notification_url: Option<String>,
    #[serde(default)]
    pub last_notification_at: Option<f64>,
    #[serde(default)]
    pub last_notification_error: Option<serde_json::Value>,
    #[serde(default)]
    pub credentials_configured: bool,
    #[serde(default)]
    pub notification_status: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SetupHealth {
    #[serde(default)]
    pub apps: Vec<HealthApp>,
    #[serde(default)]
    pub sdk_versions: Vec<SdkVersion>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SecretKey {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub last_used_at: Option<f64>,
    #[serde(default)]
    pub key: Option<String>,
}

pub fn api_origin() -> String {
    web_sys::window()
        .and_then(|window| window.location().origin().ok())
        .filter(|origin| !origin.contains("up.vocostar.com"))
        .unwrap_or_else(|| "https://up.vocostar.com".to_string())
}

pub async fn apps(project_id: &str) -> Result<Vec<App>, ApiError> {
    list_all(&format!("{}/apps", v2(project_id))).await
}

pub async fn public_key(project_id: &str, app_id: &str) -> Result<Option<PublicKey>, ApiError> {
    let page: crate::pages::catalog::Page<PublicKey> = api::get(&format!(
        "{}/apps/{}/public_api_keys",
        v2(project_id),
        crate::fmt::encode_uri_component(app_id)
    ))
    .await?;
    Ok(page.items.into_iter().next())
}

pub async fn store_settings(project_id: &str, app_id: &str) -> Result<StoreSettings, ApiError> {
    api::get(&format!(
        "{}/apps/{}/store_settings",
        v2(project_id),
        crate::fmt::encode_uri_component(app_id)
    ))
    .await
}

pub async fn app(project_id: &str, app_id: &str) -> Result<App, ApiError> {
    api::get(&format!(
        "{}/apps/{}",
        v2(project_id),
        crate::fmt::encode_uri_component(app_id)
    ))
    .await
}

pub async fn setup_health(project_id: &str) -> Result<SetupHealth, ApiError> {
    api::get(&format!("{}/setup_health", v2(project_id))).await
}

pub async fn secret_keys(project_id: &str) -> Result<Vec<SecretKey>, ApiError> {
    let page: crate::pages::catalog::Page<SecretKey> =
        api::get(&format!("{}/api_keys?limit=100", v2(project_id))).await?;
    Ok(page.items)
}

pub async fn products(project_id: &str, app_id: &str) -> Result<Vec<Product>, ApiError> {
    list_all(&format!(
        "{}/products?expand=items.indicative_price&app_id={}",
        v2(project_id),
        crate::fmt::encode_uri_component(app_id)
    ))
    .await
}

/// The one next step each app needs (`setupState` in Apps.tsx).
pub fn setup_state(app: &App, health: Option<&HealthApp>) -> (&'static str, String) {
    if app.kind == "test_store" {
        return ("ok", "Ready".to_string());
    }
    let Some(health) = health else {
        return ("idle", "Checking…".to_string());
    };
    if health.notification_status.as_deref() == Some("failing") {
        let detail = health
            .last_notification_error
            .as_ref()
            .and_then(|value| value.get("message"))
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let _ = detail;
        return ("bad", "Notifications failing".to_string());
    }
    if !health.credentials_configured {
        let need = match app.kind.as_str() {
            "play_store" => "Add service account",
            "amazon" => "Add shared key",
            "stripe" => "Add Stripe API key",
            "paddle" => "Add Paddle API key",
            "roku" => "Add Roku Pay API key",
            "galaxy" => "Add service account",
            _ => "Add in-app purchase key",
        };
        return ("bad", need.to_string());
    }
    if health.notification_url.is_some() && health.last_notification_at.is_none() {
        return ("idle", "Waiting for store notifications".to_string());
    }
    ("ok", "Ready".to_string())
}

/// `summary()` in ApiKeys.tsx.
pub fn permission_summary(permissions: &[String]) -> String {
    if permissions.iter().any(|permission| permission == "*") {
        return "Full access".to_string();
    }
    let write = permissions
        .iter()
        .filter(|permission| permission.ends_with(":read_write"))
        .count();
    format!(
        "{} permission{}{}",
        permissions.len(),
        if permissions.len() == 1 { "" } else { "s" },
        if write > 0 {
            format!(", {write} with write")
        } else {
            ", read only".to_string()
        }
    )
}
