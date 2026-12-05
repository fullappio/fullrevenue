//! Shared data for the Project settings tabs, ported from `setup/data.ts` and `settings/lib.ts`:
//! the project shape, brand presets, fonts, blocked customers, collaborators, the `/v2` calls, and
//! the small formatting helpers the Brand tab uses.

use serde::Deserialize;
use serde_json::Value;

use crate::api::{self, ApiError};
use crate::fmt::encode_uri_component;
use crate::pages::catalog::{list_all, Page};

pub fn base(project_id: &str) -> String {
    format!("/v2/projects/{}", encode_uri_component(project_id))
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Project {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub transfer_behavior: String,
    #[serde(default)]
    pub sandbox_transfer_behavior: Option<String>,
    #[serde(default)]
    pub sandbox_testing_access: String,
    #[serde(default)]
    pub sandbox_testers: Vec<String>,
    #[serde(default)]
    pub owner: Option<Owner>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Owner {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
}

impl Owner {
    pub fn label(&self) -> String {
        self.name
            .as_ref()
            .filter(|name| !name.is_empty())
            .cloned()
            .unwrap_or_else(|| self.email.clone())
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Brand {
    #[serde(default)]
    pub color_presets: Vec<ColorPreset>,
    #[serde(default)]
    pub gradient_presets: Vec<GradientPreset>,
}

#[derive(Clone, Debug, Default, Deserialize, serde::Serialize)]
pub struct ColorPreset {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub light: String,
    #[serde(default)]
    pub dark: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, serde::Serialize)]
pub struct GradientPoint {
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub percent: i64,
}

#[derive(Clone, Debug, Default, Deserialize, serde::Serialize)]
pub struct GradientPreset {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub degrees: Option<i64>,
    #[serde(default)]
    pub points: Vec<GradientPoint>,
    #[serde(default)]
    pub dark_points: Option<Vec<GradientPoint>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Font {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub family_name: String,
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub weight: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Blocked {
    #[serde(default)]
    pub app_user_id: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub blocked_at: f64,
    #[serde(default)]
    pub customer_exists: bool,
    #[serde(default)]
    pub blocked_by: Option<BlockedBy>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct BlockedBy {
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub email: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Collaborator {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub role: String,
}

pub async fn project(project_id: &str) -> Result<Project, ApiError> {
    api::get(&base(project_id)).await
}

pub async fn save_project(project_id: &str, body: &Value) -> Result<Project, ApiError> {
    api::post(&base(project_id), body).await
}

pub async fn delete_project(project_id: &str) -> Result<Value, ApiError> {
    api::delete(&base(project_id)).await
}

pub async fn brand(project_id: &str) -> Result<Brand, ApiError> {
    api::get(&format!("{}/brand", base(project_id))).await
}

pub async fn save_brand(project_id: &str, body: &Value) -> Result<Brand, ApiError> {
    api::post(&format!("{}/brand", base(project_id)), body).await
}

pub async fn fonts(project_id: &str) -> Result<Vec<Font>, ApiError> {
    list_all(&format!("{}/fonts", base(project_id))).await
}

pub async fn upload_font(
    project_id: &str,
    filename: &str,
    content_type: &str,
    base64: &str,
) -> Result<Font, ApiError> {
    api::post(
        &format!("{}/fonts", base(project_id)),
        &serde_json::json!({ "filename": filename, "content_type": content_type, "file_data_base64": base64 }),
    )
    .await
}

pub async fn delete_font(project_id: &str, font_id: &str) -> Result<Value, ApiError> {
    api::delete(&format!(
        "{}/fonts/{}",
        base(project_id),
        encode_uri_component(font_id)
    ))
    .await
}

pub async fn blocked(
    project_id: &str,
    search: &str,
    starting_after: Option<&str>,
) -> Result<Page<Blocked>, ApiError> {
    let mut url = format!("{}/blocked_customers?limit=50", base(project_id));
    if !search.trim().is_empty() {
        url.push_str(&format!("&search={}", encode_uri_component(search.trim())));
    }
    if let Some(after) = starting_after {
        url.push_str(&format!("&starting_after={}", encode_uri_component(after)));
    }
    api::get(&url).await
}

pub async fn block(project_id: &str, app_user_id: &str, note: &str) -> Result<Blocked, ApiError> {
    api::post(
        &format!("{}/blocked_customers", base(project_id)),
        &serde_json::json!({ "app_user_id": app_user_id, "note": (!note.trim().is_empty()).then_some(note.trim()) }),
    )
    .await
}

pub async fn unblock(project_id: &str, app_user_id: &str) -> Result<Value, ApiError> {
    api::delete(&format!(
        "{}/blocked_customers/{}",
        base(project_id),
        encode_uri_component(app_user_id)
    ))
    .await
}

pub async fn collaborators(project_id: &str) -> Result<Vec<Collaborator>, ApiError> {
    let page: Page<Collaborator> = api::get(&format!("{}/collaborators", base(project_id))).await?;
    Ok(page.items)
}

pub async fn transfer_ownership(project_id: &str, user_id: &str) -> Result<Value, ApiError> {
    api::post(
        &format!("{}/actions/transfer_ownership", base(project_id)),
        &serde_json::json!({ "user_id": user_id }),
    )
    .await
}

/// `#rrggbbaa` as a CSS colour (CSS understands both lengths).
pub fn css_color(hex: &str) -> String {
    hex.to_string()
}

/// `gradientCss` in `settings/lib.ts`.
pub fn gradient_css(kind: &str, degrees: Option<i64>, points: &[GradientPoint]) -> String {
    let stops = points
        .iter()
        .map(|point| format!("{} {}%", css_color(&point.color), point.percent))
        .collect::<Vec<_>>()
        .join(", ");
    if kind == "radial" {
        format!("radial-gradient(circle, {stops})")
    } else {
        format!("linear-gradient({}deg, {stops})", degrees.unwrap_or(180))
    }
}

/// `keyOf`: a preset key from its name ("Brand Gold" → "brand_gold").
pub fn key_of(name: &str, taken: &[String]) -> String {
    let mut key = String::new();
    let mut last_underscore = false;
    for ch in name.to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            key.push(ch);
            last_underscore = false;
        } else if !last_underscore && !key.is_empty() {
            key.push('_');
            last_underscore = true;
        }
        if key.len() >= 40 {
            break;
        }
    }
    while key.ends_with('_') {
        key.pop();
    }
    if !key.is_empty() {
        return key;
    }
    let mut n = 1;
    while taken.iter().any(|taken| taken == &format!("color_{n}")) {
        n += 1;
    }
    format!("color_{n}")
}

const WEIGHTS: &[(i64, &str)] = &[
    (100, "Thin"),
    (200, "Extra light"),
    (300, "Light"),
    (400, "Regular"),
    (500, "Medium"),
    (600, "Semibold"),
    (700, "Bold"),
    (800, "Extra bold"),
    (900, "Black"),
];

/// `fontStyleName`: "Bold", "Regular Italic".
pub fn font_style_name(font: &Font) -> String {
    let rounded = ((font.weight.max(0.0) / 100.0).round() as i64) * 100;
    let weight = WEIGHTS
        .iter()
        .find(|(value, _)| *value == rounded)
        .map(|(_, label)| *label)
        .map(str::to_string)
        .unwrap_or_else(|| format!("{}", font.weight));
    if font.style == "italic" {
        format!("{weight} Italic")
    } else {
        weight
    }
}
