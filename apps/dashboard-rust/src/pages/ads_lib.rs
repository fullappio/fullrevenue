//! Shapes and formatting shared by the Ads pages, ported from
//! `apps/dashboard/src/pages/ads/data.ts`.

use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Totals {
    #[serde(default)]
    pub ad_revenue: f64,
    #[serde(default)]
    pub impressions: f64,
    #[serde(default)]
    pub ecpm: Option<f64>,
    #[serde(default)]
    pub clicks: f64,
    #[serde(default)]
    pub ctr: Option<f64>,
    #[serde(default)]
    pub subscription_revenue: f64,
    #[serde(default)]
    pub total_revenue: f64,
    #[serde(default)]
    pub ad_share: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Previous {
    #[serde(default)]
    pub ad_revenue: f64,
    #[serde(default)]
    pub impressions: f64,
    #[serde(default)]
    pub ecpm: Option<f64>,
    #[serde(default)]
    pub clicks: f64,
    #[serde(default)]
    pub subscription_revenue: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SeriesPoint {
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub ad_revenue: f64,
    #[serde(default)]
    pub impressions: f64,
    #[serde(default)]
    pub ecpm: Option<f64>,
    #[serde(default)]
    pub clicks: f64,
    #[serde(default)]
    pub subscription_revenue: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Breakdown {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub ad_revenue: f64,
    #[serde(default)]
    pub impressions: f64,
    #[serde(default)]
    pub ecpm: Option<f64>,
    #[serde(default)]
    pub clicks: f64,
    #[serde(default)]
    pub share: f64,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Unconverted {
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub amount: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct AdsOverview {
    #[serde(default)]
    pub has_ad_events: bool,
    #[serde(default)]
    pub totals: Totals,
    #[serde(default)]
    pub previous: Previous,
    #[serde(default)]
    pub series: Vec<SeriesPoint>,
    #[serde(default)]
    pub by_network: Vec<Breakdown>,
    #[serde(default)]
    pub by_format: Vec<Breakdown>,
    #[serde(default)]
    pub by_placement: Vec<Breakdown>,
    #[serde(default)]
    pub by_ad_unit: Vec<Breakdown>,
    #[serde(default)]
    pub by_mediator: Vec<Breakdown>,
    #[serde(default)]
    pub unconverted: Vec<Unconverted>,
    #[serde(default)]
    pub ad_units_loaded: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RewardRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub ad_unit_id: Option<String>,
    #[serde(default)]
    pub reward_item: Option<String>,
    #[serde(rename = "kind", default)]
    pub kind: String,
    #[serde(default)]
    pub currency_code: Option<String>,
    #[serde(default)]
    pub amount: Option<f64>,
    #[serde(default)]
    pub multiplier: Option<f64>,
    #[serde(default)]
    pub entitlement_id: Option<String>,
    #[serde(default)]
    pub duration_minutes: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SdkReward {
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub amount: Option<f64>,
    #[serde(default)]
    pub identifier: Option<String>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct RewardVerification {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub app_user_id: String,
    #[serde(default)]
    pub network: String,
    #[serde(default)]
    pub network_transaction_id: String,
    #[serde(default)]
    pub ad_unit_id: Option<String>,
    #[serde(default)]
    pub reward_item: Option<String>,
    #[serde(default)]
    pub reward_amount: Option<f64>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub failure_message: Option<String>,
    #[serde(default)]
    pub rewards: Vec<SdkReward>,
    #[serde(default)]
    pub is_sandbox: bool,
    #[serde(default)]
    pub created_at: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct AdUnit {
    #[serde(default)]
    pub ad_unit_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub app_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct AdMobAccount {
    #[serde(default)]
    pub id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct AdMobConnection {
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub oauth_client: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_secret: ClientSecret,
    #[serde(default)]
    pub accounts: Vec<AdMobAccount>,
    #[serde(default)]
    pub last_sync_at: Option<f64>,
    #[serde(default)]
    pub last_sync_error: Option<String>,
    #[serde(default)]
    pub ad_units: Vec<AdUnit>,
    #[serde(default)]
    pub redirect_uri: String,
    #[serde(default)]
    pub ssv_callback_url: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ClientSecret {
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct AppleCampaign {
    #[serde(default)]
    pub campaign_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub customers: f64,
    #[serde(default)]
    pub paying_customers: f64,
    #[serde(default)]
    pub revenue: f64,
    #[serde(default)]
    pub revenue_per_customer: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct AppleReport {
    #[serde(default)]
    pub campaigns: Vec<AppleCampaign>,
    #[serde(default)]
    pub last_sync_at: Option<f64>,
    #[serde(default)]
    pub last_sync_error: Option<String>,
}

pub const FORMAT_LABEL: &[(&str, &str)] = &[
    ("banner", "Banner"),
    ("interstitial", "Interstitial"),
    ("rewarded", "Rewarded"),
    ("rewarded_interstitial", "Rewarded interstitial"),
    ("native", "Native"),
    ("app_open", "App open"),
    ("other", "Other"),
];

pub fn format_label(value: &str) -> String {
    FORMAT_LABEL
        .iter()
        .find(|(id, _)| *id == value)
        .map(|(_, label)| (*label).to_string())
        .unwrap_or_else(|| value.to_string())
}

pub fn reward_text(reward: &SdkReward) -> String {
    if reward.kind == "virtual_currency" {
        format!(
            "{} {}",
            crate::fmt::int(reward.amount.unwrap_or(0.0)),
            reward.code.clone().unwrap_or_default()
        )
    } else {
        format!(
            "{} until {}",
            reward.identifier.clone().unwrap_or_default(),
            reward.expires_at.clone().unwrap_or_default()
        )
    }
}

pub fn rule_grant_text(rule: &RewardRule) -> String {
    if rule.kind == "virtual_currency" {
        if let Some(multiplier) = rule.multiplier {
            return format!(
                "{}× the network's amount of {}",
                multiplier,
                rule.currency_code.clone().unwrap_or_default()
            );
        }
        return format!(
            "{} {}",
            crate::fmt::int(rule.amount.unwrap_or(0.0)),
            rule.currency_code.clone().unwrap_or_default()
        );
    }
    let minutes = rule.duration_minutes.unwrap_or(0.0);
    let span = if minutes % 1440.0 == 0.0 {
        format!(
            "{} day{}",
            minutes / 1440.0,
            if minutes == 1440.0 { "" } else { "s" }
        )
    } else if minutes % 60.0 == 0.0 {
        format!(
            "{} hour{}",
            minutes / 60.0,
            if minutes == 60.0 { "" } else { "s" }
        )
    } else {
        format!("{} minutes", minutes)
    };
    format!(
        "{} for {}",
        rule.entitlement_id.clone().unwrap_or_default(),
        span
    )
}
