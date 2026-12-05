//! Shapes for the hosted funnel builder, ported from
//! `apps/dashboard/src/pages/web/FunnelBuilder.tsx` and `packages/core/src/funnels`.

use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FunnelTheme {
    #[serde(default)]
    pub background: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub accent: String,
    #[serde(default)]
    pub button_text: String,
    #[serde(default)]
    pub corner_radius: f64,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FunnelOption {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FunnelStep {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_redemption: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    #[serde(default)]
    pub options: Vec<FunnelOption>,
    #[serde(default)]
    pub multiple: bool,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_codes: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offering: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlight_package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discount_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FunnelDoc {
    #[serde(default)]
    pub steps: Vec<FunnelStep>,
    #[serde(default)]
    pub theme: FunnelTheme,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Funnel {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub has_unpublished_changes: bool,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub draft: FunnelDoc,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct PageLook {
    #[serde(default)]
    pub app_name: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct PagePackage {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub price: String,
    #[serde(default)]
    pub period: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub badge: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct PreviewOffering {
    #[serde(default)]
    pub lookup_key: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub web_packages: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct PreviewData {
    #[serde(default)]
    pub app_id: Option<String>,
    #[serde(default)]
    pub look: PageLook,
    #[serde(default)]
    pub packages: HashMap<String, Vec<PagePackage>>,
    #[serde(default)]
    pub offerings: Vec<PreviewOffering>,
}

pub const STEP_TYPES: [(&str, &str, &str); 5] = [
    ("question", "Question", "?"),
    ("info", "Info", "i"),
    ("email", "Email", "@"),
    ("paywall", "Paywall", "$"),
    ("success", "Success", "✓"),
];

pub fn step_type_label(kind: &str) -> &'static str {
    STEP_TYPES
        .iter()
        .find(|(id, _, _)| *id == kind)
        .map(|(_, label, _)| *label)
        .unwrap_or("Step")
}

pub fn step_type_glyph(kind: &str) -> &'static str {
    STEP_TYPES
        .iter()
        .find(|(id, _, _)| *id == kind)
        .map(|(_, _, glyph)| *glyph)
        .unwrap_or("?")
}

pub fn free_id(base: &str, taken: &std::collections::HashSet<String>) -> String {
    if !taken.contains(base) {
        return base.to_string();
    }
    let mut index = 2;
    loop {
        let candidate = format!("{base}-{index}");
        if !taken.contains(&candidate) {
            return candidate;
        }
        index += 1;
    }
}

pub fn new_step(kind: &str, taken: &std::collections::HashSet<String>) -> FunnelStep {
    let id = free_id(kind, taken);
    match kind {
        "question" => FunnelStep {
            id,
            kind: kind.to_string(),
            title: "New question".to_string(),
            options: vec![
                FunnelOption {
                    id: "a".to_string(),
                    label: "First answer".to_string(),
                    next: None,
                },
                FunnelOption {
                    id: "b".to_string(),
                    label: "Second answer".to_string(),
                    next: None,
                },
            ],
            ..Default::default()
        },
        "info" => FunnelStep {
            id,
            kind: kind.to_string(),
            title: "Good to know".to_string(),
            body: Some("Tell visitors why this works for people like them.".to_string()),
            button_label: Some("Continue".to_string()),
            ..Default::default()
        },
        "email" => FunnelStep {
            id,
            kind: kind.to_string(),
            title: "Where should we send your plan?".to_string(),
            placeholder: Some("you@example.com".to_string()),
            required: Some(true),
            ..Default::default()
        },
        "paywall" => FunnelStep {
            id,
            kind: kind.to_string(),
            title: "Choose your plan".to_string(),
            subtitle: Some("Cancel anytime.".to_string()),
            allow_codes: Some(true),
            button_label: Some("Continue".to_string()),
            ..Default::default()
        },
        _ => FunnelStep {
            id,
            kind: "success".to_string(),
            title: "You are in".to_string(),
            body: Some("Open the app to start. Your purchase is waiting there.".to_string()),
            show_redemption: Some(true),
            ..Default::default()
        },
    }
}
