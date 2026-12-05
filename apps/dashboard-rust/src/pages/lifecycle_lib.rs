//! Shapes and wording shared by the Lifecycle pages, ported from
//! `apps/dashboard/src/pages/lifecycle/lib.ts` and `lib/customers.ts`.

#![allow(dead_code)] // API fields read by the campaign and settings editors in later blocks.

use serde::Deserialize;

use crate::fmt;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RetentionOffer {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub trigger: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub store: String,
    #[serde(default)]
    pub product_mapping: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub active: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SupportTicket {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub app_user_id: String,
    #[serde(default)]
    pub customer_email: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub emailed_to: Option<String>,
    #[serde(default)]
    pub emailed: bool,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub closed_at: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RetentionMessage {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub header: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub alternate_product_id: Option<String>,
    #[serde(default)]
    pub promotional_offer_id: Option<String>,
    #[serde(default)]
    pub uploaded: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct MessageDefault {
    #[serde(default)]
    pub product_id: String,
    #[serde(default)]
    pub locale: String,
    #[serde(default)]
    pub message_id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct MessageRule {
    #[serde(default)]
    pub product_id: Option<String>,
    #[serde(default)]
    pub message_id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct MessagingStats {
    #[serde(default)]
    pub requests: f64,
    #[serde(default)]
    pub answered: f64,
    #[serde(default)]
    pub last_request_at: Option<f64>,
    #[serde(default)]
    pub last_environment: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Messaging {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub messages: Vec<RetentionMessage>,
    #[serde(default)]
    pub defaults: Vec<MessageDefault>,
    #[serde(default)]
    pub rules: Vec<MessageRule>,
    #[serde(default)]
    pub realtime_url: String,
    #[serde(default)]
    pub realtime_url_configured: std::collections::HashMap<String, f64>,
    #[serde(default)]
    pub stats: MessagingStats,
    #[serde(default)]
    pub app_apple_id: Option<String>,
    #[serde(default)]
    pub has_in_app_purchase_key: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RefundPolicy {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub template: String,
    #[serde(default)]
    pub rules: serde_json::Value,
    #[serde(default)]
    pub preference: String,
    #[serde(default)]
    pub customer_count: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RefundSettings {
    #[serde(default)]
    pub default_preference: String,
    #[serde(default)]
    pub customer_consented: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct DefaultPolicy {
    #[serde(default)]
    pub customer_count: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RefundControl {
    #[serde(default)]
    pub settings: RefundSettings,
    #[serde(default)]
    pub default_policy: DefaultPolicy,
    #[serde(default)]
    pub policies: Vec<RefundPolicy>,
    #[serde(default)]
    pub templates: serde_json::Value,
    #[serde(default)]
    pub counts_are_counting: bool,
    #[serde(default)]
    pub counts_counted_at: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RefundRequests {
    #[serde(default)]
    pub approved: f64,
    #[serde(default)]
    pub declined: f64,
    #[serde(default)]
    pub pending: f64,
    #[serde(default)]
    pub total: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RefundAmounts {
    #[serde(default)]
    pub approved: f64,
    #[serde(default)]
    pub declined: f64,
    #[serde(default)]
    pub pending: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RefundStats {
    #[serde(default)]
    pub refund_rate: Option<f64>,
    #[serde(default)]
    pub requests: RefundRequests,
    #[serde(default)]
    pub amount_in_usd: RefundAmounts,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RefundRequest {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub app_user_id: Option<String>,
    #[serde(default)]
    pub store: String,
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub product_id: Option<String>,
    #[serde(default)]
    pub amount_in_usd: Option<f64>,
    #[serde(default)]
    pub policy_name: Option<String>,
    #[serde(default)]
    pub preference: Option<String>,
    #[serde(default)]
    pub consumption_status: String,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub requested_at: f64,
    #[serde(default)]
    pub outcome: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RecoveryStep {
    #[serde(default)]
    pub day: f64,
    #[serde(default)]
    pub subject: String,
    #[serde(default)]
    pub heading: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub button_label: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RecoverySettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub steps: Vec<RecoveryStep>,
    #[serde(default)]
    pub window_days: f64,
    #[serde(default)]
    pub include_sandbox: bool,
    #[serde(default)]
    pub sender_name: Option<String>,
    #[serde(default)]
    pub default_steps: Vec<RecoveryStep>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RecoveryCount {
    #[serde(default)]
    pub count: f64,
    #[serde(default)]
    pub revenue_in_usd: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RecoveryStats {
    #[serde(default)]
    pub at_risk: RecoveryCount,
    #[serde(default)]
    pub opened: f64,
    #[serde(default)]
    pub messages_sent: f64,
    #[serde(default)]
    pub clicked: f64,
    #[serde(default)]
    pub recovered: RecoveryCount,
    #[serde(default)]
    pub recovered_without_message: RecoveryCount,
    #[serde(default)]
    pub lost: RecoveryCount,
    #[serde(default)]
    pub recovery_rate: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RecoveryCase {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub app_user_id: String,
    #[serde(default)]
    pub store: String,
    #[serde(default)]
    pub product_id: String,
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub detected_at: f64,
    #[serde(default)]
    pub grace_period_expires_at: Option<f64>,
    #[serde(default)]
    pub at_risk_in_usd: Option<f64>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub messages_sent: f64,
    #[serde(default)]
    pub next_message_at: Option<f64>,
    #[serde(default)]
    pub clicked_at: Option<f64>,
    #[serde(default)]
    pub unsubscribed_at: Option<f64>,
    #[serde(default)]
    pub skip_reason: Option<String>,
    #[serde(default)]
    pub recovered_revenue_in_usd: Option<f64>,
    #[serde(default)]
    pub lost_reason: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct WinbackAudience {
    #[serde(default)]
    pub churned_min_days: f64,
    #[serde(default)]
    pub churned_max_days: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct WinbackStats {
    #[serde(default)]
    pub sent: f64,
    #[serde(default)]
    pub opened: f64,
    #[serde(default)]
    pub clicked: f64,
    #[serde(default)]
    pub reactivated: f64,
    #[serde(default)]
    pub reactivated_revenue_in_usd: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct WinbackCampaign {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub audience: WinbackAudience,
    #[serde(default)]
    pub send_hour_utc: f64,
    #[serde(default)]
    pub track_opens: bool,
    #[serde(default)]
    pub stats: Option<WinbackStats>,
}

pub const PREFERENCES: &[(&str, &str)] = &[
    ("prefer_refund", "Prefer full refund"),
    ("prefer_prorated_refund", "Prefer prorated refund"),
    ("prefer_no_refund", "Prefer no refund"),
    ("consumption_only", "Send consumption data only"),
    ("do_not_respond", "Do not respond to refund requests"),
];

pub fn preference_label(value: Option<&str>) -> &'static str {
    value
        .and_then(|value| {
            PREFERENCES
                .iter()
                .find(|(id, _)| *id == value)
                .map(|(_, label)| *label)
        })
        .unwrap_or("—")
}

pub fn path_label(kind: &str) -> String {
    match kind {
        "MISSING_PURCHASE" => "Missing Purchase",
        "REFUND_REQUEST" => "Refund Request",
        "CHANGE_PLANS" => "Change Plans",
        "CANCEL" => "Manage",
        "CUSTOM_URL" => "Custom URL",
        "CUSTOM_ACTION" => "Custom Action",
        _ => kind,
    }
    .to_string()
}

pub fn store_label(store: &str) -> String {
    match store {
        "app_store" => "App Store",
        "mac_app_store" => "Mac App Store",
        "play_store" => "Google Play",
        "amazon" => "Amazon",
        "stripe" => "Stripe",
        "paddle" => "Paddle",
        "roku" => "Roku",
        "galaxy" => "Galaxy Store",
        "test_store" => "Test Store",
        "promotional" => "Promotional",
        "rc_billing" => "Web",
        "external" => "External",
        _ => store,
    }
    .to_string()
}

pub fn money(value: Option<f64>) -> String {
    match value {
        Some(value) => fmt::usd(value),
        None => "—".to_string(),
    }
}

pub fn relative(value: Option<f64>) -> String {
    match value {
        Some(value) => fmt::relative(value, js_sys::Date::now()),
        None => "—".to_string(),
    }
}

pub fn pct(value: Option<f64>) -> String {
    match value {
        None => "—".to_string(),
        Some(value) => {
            let percent = value * 100.0;
            if percent < 10.0 && value > 0.0 {
                format!("{percent:.1}%")
            } else {
                format!("{percent:.0}%")
            }
        }
    }
}

pub fn count_note(counting: bool, counted_at: Option<f64>) -> Option<String> {
    if counting {
        return Some(
            "Customer counts are still being calculated; they update by themselves.".to_string(),
        );
    }
    counted_at.map(|at| {
        format!(
            "Counts were calculated {}.",
            fmt::ago(at, js_sys::Date::now())
        )
    })
}

pub fn campaign_status(status: &str) -> (&'static str, &'static str) {
    match status {
        "active" => ("Active", "up"),
        "paused" => ("Paused", "gold"),
        _ => ("Draft", "muted"),
    }
}
