//! Shapes and helpers shared by the Account settings pages, ported from
//! `apps/dashboard/src/pages/account/*` and `src/lib/prefs.ts`.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api::{self, ApiError, Me, User, UserResponse};
use crate::session::Session;

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ProjectRef {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ProjectNotification {
    pub project: ProjectRef,
    #[serde(default)]
    pub weekly_summary: bool,
    #[serde(default)]
    pub experiment_results: bool,
    #[serde(default)]
    pub anomaly_alerts: bool,
    #[serde(default = "default_sensitivity")]
    pub anomaly_sensitivity: String,
}

fn default_sensitivity() -> String {
    "medium".to_string()
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct NotificationSettings {
    #[serde(default)]
    pub projects: Vec<ProjectNotification>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct SessionRow {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub current: bool,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub browser: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub ip: Option<String>,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub last_seen_at: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Sessions {
    #[serde(default)]
    pub items: Vec<SessionRow>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct OAuthClient {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct OAuthProject {
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct OAuthToken {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub client: OAuthClient,
    #[serde(default)]
    pub project: OAuthProject,
    #[serde(default)]
    pub access: String,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub last_used_at: Option<f64>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct OAuthTokens {
    #[serde(default)]
    pub items: Vec<OAuthToken>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct StripeApp {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct StripeProject {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct StripeAccount {
    #[serde(default)]
    pub app: StripeApp,
    #[serde(default)]
    pub project: StripeProject,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub charges_enabled: Option<bool>,
    #[serde(default)]
    pub details_submitted: Option<bool>,
    #[serde(default)]
    pub connected_at: Option<f64>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ConnectableApp {}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct StripeAccounts {
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub unavailable_reason: Option<String>,
    #[serde(default)]
    pub items: Vec<StripeAccount>,
    #[serde(default)]
    pub connectable_apps: Vec<ConnectableApp>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct FxRate {
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub rate: f64,
    #[serde(default)]
    pub date: String,
    #[serde(default)]
    pub source: String,
}

pub const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

pub const CURRENCIES: [(&str, &str); 14] = [
    ("USD", "US dollar"),
    ("EUR", "Euro"),
    ("GBP", "British pound"),
    ("AUD", "Australian dollar"),
    ("CAD", "Canadian dollar"),
    ("JPY", "Japanese yen"),
    ("BRL", "Brazilian real"),
    ("KRW", "South Korean won"),
    ("CNY", "Chinese yuan"),
    ("MXN", "Mexican peso"),
    ("SEK", "Swedish krona"),
    ("PLN", "Polish złoty"),
    ("NZD", "New Zealand dollar"),
    ("CHF", "Swiss franc"),
];

/// `POST /auth/me` then merge the returned user into the session.
pub fn update_me(session: Session, patch: serde_json::Value, done: Option<Callback<bool>>) {
    spawn_local(async move {
        match api::post::<UserResponse, _>("/auth/me", &patch).await {
            Ok(answer) => {
                merge_user(session, answer.user);
                if let Some(done) = done {
                    done.run(true);
                }
            }
            Err(failure) => {
                if let Some(done) = done {
                    done.run(false);
                } else {
                    web_sys::console::warn_1(&failure.message.into());
                }
            }
        }
    });
}

pub fn merge_user(session: Session, user: User) {
    if let Some(mut me) = session.me.get_untracked() {
        me.user = user;
        session.set_me(me);
    }
}

/// `result.message`, for the banners these pages show (there is no toast provider).
pub fn error_text(error: &ApiError) -> String {
    error.message.clone()
}

/// The person's preferences, or React's defaults (older servers do not send them).
pub fn preferences(me: &Me) -> crate::api::Preferences {
    me.user.preferences.clone().unwrap_or_default()
}

/// `formatUsd` in `lib/prefs.ts`: a USD amount in the display currency.
pub fn format_usd(value: f64, cents: bool, currency: &str, rate: f64) -> String {
    let converted = if currency == "USD" {
        value
    } else {
        value * rate
    };
    let decimals = if cents { 2 } else { 0 };
    currency_format(converted, currency, decimals)
}

fn currency_format(value: f64, currency: &str, decimals: u32) -> String {
    let script = format!(
        "return Number({value}).toLocaleString('en-US',{{style:'currency',currency:{},minimumFractionDigits:{decimals},maximumFractionDigits:{decimals}}})",
        serde_json::to_string(currency).unwrap_or_else(|_| "\"USD\"".to_string())
    );
    js_sys::Function::new_no_args(&script)
        .call0(&wasm_bindgen::JsValue::UNDEFINED)
        .ok()
        .and_then(|value| value.as_string())
        .unwrap_or_else(|| {
            format!(
                "{currency} {value:.decimals$}",
                decimals = decimals as usize
            )
        })
}

/* ---------- Colour and contrast (WCAG 2.x), from `lib/prefs.ts` ---------- */

pub type Rgb = [f64; 3];

pub fn hex_to_rgb(hex: &str) -> Rgb {
    let h = hex.trim_start_matches('#');
    [0, 2, 4].map(|index| u8::from_str_radix(&h[index..index + 2], 16).unwrap_or(0) as f64)
}

fn linear(value: f64) -> f64 {
    let s = value / 255.0;
    if s <= 0.03928 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

pub fn luminance(hex: &str) -> f64 {
    let [r, g, b] = hex_to_rgb(hex);
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

pub fn contrast(a: &str, b: &str) -> f64 {
    let (x, y) = {
        let (x, y) = (luminance(a), luminance(b));
        if x > y {
            (x, y)
        } else {
            (y, x)
        }
    };
    (x + 0.05) / (y + 0.05)
}

fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

pub fn rgb_to_hex(color: Rgb) -> String {
    format!(
        "#{}{}{}",
        (color[0].round().clamp(0.0, 255.0) as u8),
        (color[1].round().clamp(0.0, 255.0) as u8),
        (color[2].round().clamp(0.0, 255.0) as u8)
    )
    .to_uppercase()
}

pub fn readable_on(tint: &str, background: &str, minimum: f64) -> String {
    let color = hex_to_rgb(tint);
    let towards = if luminance(background) > 0.5 {
        [0.0, 0.0, 0.0]
    } else {
        [255.0, 255.0, 255.0]
    };
    let mut step = 0.0;
    while step <= 1.0001 {
        let hex = rgb_to_hex(mix(color, towards, step));
        if contrast(&hex, background) >= minimum {
            return hex;
        }
        step += 0.02;
    }
    if luminance(background) > 0.5 {
        "#000000".to_string()
    } else {
        "#FFFFFF".to_string()
    }
}

pub const PAGE_LIGHT: &str = "#FFFFFF";
pub const PAGE_DARK: &str = "#0A0A0A";

pub struct TintTokens {
    pub accent: String,
    pub light_ink: String,
    pub dark_ink: String,
    pub light_focus: String,
    pub dark_focus: String,
}

pub fn tint_tokens(tint: &str) -> TintTokens {
    TintTokens {
        accent: tint.to_uppercase(),
        light_ink: readable_on(tint, PAGE_LIGHT, 4.5),
        dark_ink: readable_on(tint, PAGE_DARK, 4.5),
        light_focus: readable_on(tint, PAGE_LIGHT, 3.0),
        dark_focus: readable_on(tint, PAGE_DARK, 3.0),
    }
}

/// `applyTheme`: "system" follows the OS; the others pin `data-theme`.
pub fn apply_theme(theme: &str) {
    if let Some(window) = web_sys::window() {
        if let Some(document) = window.document() {
            if let Some(root) = document.document_element() {
                if theme == "system" {
                    let _ = root.remove_attribute("data-theme");
                } else {
                    let _ = root.set_attribute("data-theme", theme);
                }
            }
        }
    }
}

/// `applyTint`: replace the accent tokens with the chosen colour, or remove them for the gold.
pub fn apply_tint(tint: Option<&str>) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(document) = window.document() else {
        return;
    };
    let existing = document.get_element_by_id("fr-tint");
    let Some(tint) = tint.filter(|value| {
        value.len() == 7
            && value.starts_with('#')
            && value.chars().skip(1).all(|ch| ch.is_ascii_hexdigit())
    }) else {
        if let Some(existing) = existing {
            existing.remove();
        }
        return;
    };
    let tokens = tint_tokens(tint);
    let rgb = hex_to_rgb(&tokens.accent);
    let dark = format!(
        "--accent-ink:{};--focus:{}",
        tokens.dark_ink, tokens.dark_focus
    );
    let css = format!(
        ":root{{--accent:{};--accent-ink:{};--focus:{};--accent-wash:rgb({} {} {} / .14)}}@media (prefers-color-scheme: dark){{:root:not([data-theme=\"light\"]){{{dark}}}}}:root[data-theme=\"dark\"]{{{dark}}}",
        tokens.accent, tokens.light_ink, tokens.light_focus, rgb[0], rgb[1], rgb[2]
    );
    match existing {
        Some(element) => {
            element.set_text_content(Some(&css));
        }
        None => {
            if let Ok(element) = document.create_element("style") {
                let _ = element.set_attribute("id", "fr-tint");
                element.set_text_content(Some(&css));
                if let Some(head) = document.head() {
                    let _ = head.append_child(&element);
                }
            }
        }
    }
}
