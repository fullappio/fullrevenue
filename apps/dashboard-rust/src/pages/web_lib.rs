//! Shapes and helpers shared by the Web, Web discounts and Funnels pages, ported from
//! `apps/dashboard/src/pages/web/lib.ts` and `parts.tsx`.

use serde::{Deserialize, Serialize};

use crate::api::{self, ApiError};
use crate::pages::catalog::{list_all, v2, Product};

#[derive(Clone, Debug, Default, Deserialize)]
pub struct WebOverview {
    #[serde(default)]
    pub project_base: String,
    #[serde(default)]
    pub providers: Vec<Provider>,
    #[serde(default)]
    pub checklist: Checklist,
    #[serde(default)]
    pub offerings_with_web_products: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Provider {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub public_key: String,
    #[serde(default)]
    pub web_config: bool,
    #[serde(default)]
    pub connection: Option<String>,
    #[serde(default)]
    pub connected_account: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Checklist {
    #[serde(default)]
    pub connect_stripe: bool,
    #[serde(default)]
    pub web_config: bool,
    #[serde(default)]
    pub web_products: bool,
    #[serde(default)]
    pub offering: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct WebConfig {
    #[serde(default)]
    pub presets: Vec<Preset>,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub logo_url: Option<String>,
    #[serde(default)]
    pub theme: Theme,
    #[serde(default)]
    pub terms_url: Option<String>,
    #[serde(default)]
    pub privacy_url: Option<String>,
    #[serde(default)]
    pub support_email: Option<String>,
    #[serde(default)]
    pub success_mode: Option<String>,
    #[serde(default)]
    pub success_redirect_url: Option<String>,
    #[serde(default)]
    pub success_title: Option<String>,
    #[serde(default)]
    pub success_body: Option<String>,
    #[serde(default)]
    pub cancel_url: Option<String>,
    #[serde(default)]
    pub app_scheme: String,
    #[serde(default)]
    pub app_store_url: Option<String>,
    #[serde(default)]
    pub play_store_url: Option<String>,
    #[serde(default)]
    pub redemption_link_hours: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Preset {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub theme: Theme,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Theme {
    #[serde(default = "default_background")]
    pub background: String,
    #[serde(default = "default_text")]
    pub text: String,
    #[serde(default = "default_text")]
    pub accent: String,
    #[serde(default = "default_background")]
    pub button_text: String,
    #[serde(default)]
    pub corner_radius: i64,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            background: default_background(),
            text: default_text(),
            accent: default_text(),
            button_text: default_background(),
            corner_radius: 0,
        }
    }
}

fn default_background() -> String {
    "#FFFFFF".to_string()
}

fn default_text() -> String {
    "#0A0A0A".to_string()
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct WebProduct {
    #[serde(default)]
    pub product: Product,
    #[serde(default)]
    pub stripe_price_id: String,
    #[serde(default)]
    pub price: WebPrice,
    #[serde(default)]
    pub interval: Option<String>,
    #[serde(default)]
    pub interval_count: Option<i64>,
    #[serde(default)]
    pub trial_days: Option<i64>,
    #[serde(default)]
    pub created_at: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct WebPrice {
    #[serde(default)]
    pub amount: f64,
    #[serde(default)]
    pub currency: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PurchaseLink {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub offering_id: String,
    #[serde(default)]
    pub offering_lookup_key: Option<String>,
    #[serde(default)]
    pub offering_display_name: Option<String>,
    #[serde(default)]
    pub discount_id: Option<String>,
    #[serde(default)]
    pub expires_at: Option<f64>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub checkouts: i64,
    #[serde(default)]
    pub purchases: i64,
    #[serde(default)]
    pub created_at: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct FunnelSummary {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub has_unpublished_changes: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub updated_at: f64,
    #[serde(default)]
    pub steps: i64,
    #[serde(default)]
    pub views_30d: Option<i64>,
    #[serde(default)]
    pub purchases_30d: Option<i64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Funnel {
    #[serde(default)]
    pub id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct FunnelAi {
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub max_prompt_length: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct WebDiscount {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub identifier: String,
    #[serde(default)]
    pub customer_facing_name: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub max_redemptions: Option<i64>,
    #[serde(default)]
    pub expires_at: Option<f64>,
    #[serde(default)]
    pub times_redeemed: i64,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub codes: Vec<DiscountCode>,
    #[serde(default)]
    pub created_at: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct DiscountCode {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub times_redeemed: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Entitlement {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub lookup_key: String,
}

pub async fn overview(project_id: &str) -> Result<WebOverview, ApiError> {
    api::get(&format!("{}/web", v2(project_id))).await
}

pub async fn web_config(project_id: &str, app_id: &str) -> Result<WebConfig, ApiError> {
    api::get(&format!(
        "{}/apps/{}/web_config",
        v2(project_id),
        crate::fmt::encode_uri_component(app_id)
    ))
    .await
}

pub async fn web_products(
    project_id: &str,
    app_ids: &[String],
) -> Result<Vec<WebProduct>, ApiError> {
    let mut out = Vec::new();
    for app_id in app_ids {
        let mut items: Vec<WebProduct> = list_all(&format!(
            "{}/apps/{}/web_products",
            v2(project_id),
            crate::fmt::encode_uri_component(app_id)
        ))
        .await?;
        out.append(&mut items);
    }
    out.sort_by(|a, b| {
        a.created_at
            .partial_cmp(&b.created_at)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(out)
}

pub async fn purchase_links(project_id: &str) -> Result<Vec<PurchaseLink>, ApiError> {
    list_all(&format!("{}/purchase_links", v2(project_id))).await
}

pub async fn funnels(project_id: &str) -> Result<Vec<FunnelSummary>, ApiError> {
    list_all(&format!("{}/funnels", v2(project_id))).await
}

pub async fn funnel_ai(project_id: &str) -> Result<FunnelAi, ApiError> {
    api::get(&format!("{}/funnels/ai", v2(project_id))).await
}

pub async fn discounts(project_id: &str) -> Result<Vec<WebDiscount>, ApiError> {
    list_all(&format!("{}/web_discounts", v2(project_id))).await
}

pub async fn entitlements(project_id: &str) -> Result<Vec<Entitlement>, ApiError> {
    list_all(&format!(
        "{}/entitlements?expand=items.product",
        v2(project_id)
    ))
    .await
}

pub fn web_price(product: &WebProduct) -> String {
    let amount = match product.price.currency.as_str() {
        "USD" => crate::fmt::usd_locale(product.price.amount, true),
        _ => format!("{:.2} {}", product.price.amount, product.price.currency),
    };
    let Some(interval) = product.interval.as_deref() else {
        return format!("{amount} once");
    };
    let count = product.interval_count.unwrap_or(1);
    let label = match (interval, count) {
        ("week", 1) => "week".to_string(),
        ("month", 1) => "month".to_string(),
        ("month", 3) => "3 months".to_string(),
        ("month", 6) => "6 months".to_string(),
        ("year", 1) => "year".to_string(),
        (_, 1) => interval.to_string(),
        _ => format!("{count} {interval}s"),
    };
    format!("{amount} / {label}")
}

pub fn split_codes(value: &str) -> Vec<String> {
    value
        .split(|ch: char| ch.is_whitespace() || ch == ',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn end_of_day(value: &str) -> Option<f64> {
    if value.is_empty() {
        return None;
    }
    let date = js_sys::Date::new(&format!("{value}T23:59:59").into());
    let time = date.get_time();
    time.is_finite().then_some(time)
}

pub fn date_input(ms: Option<f64>) -> String {
    let Some(ms) = ms else { return String::new() };
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    format!(
        "{:04}-{:02}-{:02}",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date()
    )
}

pub fn api_error(error: &ApiError) -> (String, Option<String>) {
    let message = error
        .body
        .get("message")
        .and_then(|value| value.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| error.message.clone());
    let param = error
        .body
        .get("param")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    (message, param)
}

pub fn status_tone(status: &str) -> &'static str {
    match status {
        "active" | "published" => "up",
        "expired" | "used_up" => "down",
        _ => "muted",
    }
}

pub fn status_label(status: &str) -> &'static str {
    match status {
        "active" => "Active",
        "disabled" => "Disabled",
        "expired" => "Expired",
        "used_up" => "Used up",
        _ => "Draft",
    }
}

pub const ELIGIBILITY: &[(&str, &str)] = &[
    ("everyone", "Everyone"),
    ("never_purchased", "Customers who never bought anything"),
    ("never_subscribed", "Customers who never subscribed"),
    (
        "never_subscribed_to_the_same_product",
        "Customers who never had this product",
    ),
];

pub const WEB_DURATIONS: &[(&str, &str)] = &[
    ("P1W", "Weekly"),
    ("P1M", "Monthly"),
    ("P3M", "Every 3 months"),
    ("P6M", "Every 6 months"),
    ("P1Y", "Yearly"),
];
