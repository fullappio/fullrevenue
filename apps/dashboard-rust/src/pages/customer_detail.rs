//! Customer page, ported from `apps/dashboard/src/pages/CustomerDetail.tsx`: the header, the five
//! summary stats, entitlements, subscriptions, one-time purchases, the event timeline, customer
//! details, the current offering, in-app currency balances, attribution, attributes and the delete
//! panel. Data: RevenueCat's v2 customer endpoints + `/customer_summaries`.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos_router::hooks::{use_params_map, use_query_map};
use serde::Deserialize;
use wasm_bindgen_futures::spawn_local;

use crate::api::{self, ApiError};
use crate::components::icons::Icon;
use crate::components::ui::{Copy, Dialog, EmptyState, Field, Menu, MenuItem, Panel, Tag};
use crate::fmt::{self, encode_uri_component};
use crate::pages::shell::Shell;

const DAY: f64 = 86_400_000.0;

#[derive(Clone, Debug, Default, Deserialize)]
struct Items<T> {
    #[serde(default)]
    items: Vec<T>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct CustomerResponse {
    #[serde(default)]
    first_seen_at: f64,
    #[serde(default)]
    last_seen_at: Option<f64>,
    #[serde(default)]
    last_seen_app_version: Option<String>,
    #[serde(default)]
    last_seen_country: Option<String>,
    #[serde(default)]
    last_seen_platform: Option<String>,
    #[serde(default)]
    attributes: Option<Items<Attribute>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Attribute {
    #[serde(default)]
    name: String,
    #[serde(default)]
    value: String,
    #[serde(default)]
    updated_at: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct CustomerSummary {
    #[serde(default)]
    original_app_user_id: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    total_revenue_in_usd: f64,
    #[serde(default)]
    sandbox_revenue_in_usd: f64,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    stores: Vec<String>,
    #[serde(default)]
    offering_override: Option<OfferingRef>,
    #[serde(default)]
    current_offering: Option<CurrentOffering>,
    #[serde(default)]
    blocked: bool,
    #[serde(default)]
    active_entitlements: Vec<ActiveEntitlement>,
    #[serde(default)]
    granted_entitlements: Vec<Grant>,
    #[serde(default)]
    subscriptions: Vec<SummarySubscription>,
    #[serde(default)]
    purchases: Vec<SummaryPurchase>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct OfferingRef {
    #[serde(default)]
    id: String,
    #[serde(default)]
    lookup_key: String,
    #[serde(default)]
    display_name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct CurrentOffering {
    #[serde(default)]
    lookup_key: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    rule_id: Option<String>,
    #[serde(default)]
    rule_name: Option<String>,
    #[serde(default)]
    experiment_id: Option<String>,
    #[serde(default)]
    experiment_name: Option<String>,
    #[serde(default)]
    variant: Option<String>,
    #[serde(default)]
    variant_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct ActiveEntitlement {
    #[serde(default)]
    entitlement_id: String,
    #[serde(default)]
    lookup_key: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    expires_at: Option<f64>,
    #[serde(default)]
    source: String,
    #[serde(default)]
    product_identifier: Option<String>,
    #[serde(default)]
    product_plan_identifier: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Grant {
    #[serde(default)]
    entitlement_id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    granted_at: f64,
    #[serde(default)]
    expires_at: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct SummarySubscription {
    #[serde(default)]
    id: String,
    #[serde(default)]
    product_identifier: String,
    #[serde(default)]
    product_plan_identifier: Option<String>,
    #[serde(default)]
    product_display_name: Option<String>,
    #[serde(default)]
    duration: Option<String>,
    #[serde(default)]
    period_type: String,
    #[serde(default)]
    price: Option<Price>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Price {
    #[serde(default)]
    amount: f64,
    #[serde(default)]
    currency: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct SummaryPurchase {
    #[serde(default)]
    id: String,
    #[serde(default)]
    product_display_name: Option<String>,
    #[serde(default)]
    is_consumable: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Subscription {
    #[serde(default)]
    id: String,
    #[serde(default)]
    product_id: Option<String>,
    #[serde(default)]
    starts_at: f64,
    #[serde(default)]
    current_period_starts_at: f64,
    #[serde(default)]
    ends_at: Option<f64>,
    #[serde(default)]
    gives_access: bool,
    #[serde(default)]
    auto_renewal_status: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    total_revenue_in_usd: Money,
    #[serde(default)]
    environment: String,
    #[serde(default)]
    store: String,
    #[serde(default)]
    store_subscription_identifier: String,
    #[serde(default)]
    entitlements: Option<Items<EntitlementRef>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Money {
    #[serde(default)]
    gross: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct EntitlementRef {
    #[serde(default)]
    display_name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Purchase {
    #[serde(default)]
    id: String,
    #[serde(default)]
    product_id: String,
    #[serde(default)]
    purchased_at: f64,
    #[serde(default)]
    revenue_in_usd: Money,
    #[serde(default)]
    status: String,
    #[serde(default)]
    environment: String,
    #[serde(default)]
    store: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct CustomerEvent {
    #[serde(default)]
    id: String,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    body: serde_json::Value,
    #[serde(default)]
    occurred_at: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct EventList {
    #[serde(default)]
    items: Vec<CustomerEvent>,
    #[serde(default)]
    next_page: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Balance {
    #[serde(default)]
    currency_code: String,
    #[serde(default)]
    balance: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Currency {
    #[serde(default)]
    code: String,
    #[serde(default)]
    name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Entitlement {
    #[serde(default)]
    id: String,
    #[serde(default)]
    lookup_key: String,
    #[serde(default)]
    display_name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Offering {
    #[serde(default)]
    id: String,
    #[serde(default)]
    lookup_key: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    is_current: bool,
    #[serde(default)]
    state: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Product {
    #[serde(default)]
    id: String,
    #[serde(default)]
    store_identifier: String,
    #[serde(default)]
    display_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct AttributionResponse {
    #[serde(default)]
    attribution: Option<Attribution>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Attribution {
    #[serde(default)]
    media_source: Option<String>,
    #[serde(default)]
    campaign: Option<String>,
    #[serde(default)]
    campaign_id: Option<String>,
    #[serde(default)]
    ad_group: Option<String>,
    #[serde(default)]
    ad_group_id: Option<String>,
    #[serde(default)]
    ad: Option<String>,
    #[serde(default)]
    keyword: Option<String>,
    #[serde(default)]
    creative: Option<String>,
    #[serde(default)]
    claim_type: Option<String>,
    #[serde(default)]
    attribution_country: Option<String>,
    #[serde(default)]
    partner_ids: serde_json::Map<String, serde_json::Value>,
}

#[derive(Clone)]
enum DialogState {
    Grant,
    Offering,
    Attribute(Option<Attribute>),
    Delete,
    Revoke(Grant),
    Adjust,
}

fn money_with_currency(n: f64, currency: &str) -> String {
    let sign = if n < 0.0 { "−" } else { "" };
    let abs = n.abs();
    let formatted = match currency {
        "USD" => format!("${}", group_hundredths(abs)),
        _ => format!("{} {}", currency, group_hundredths(abs)),
    };
    format!("{sign}{formatted}")
}

fn group_hundredths(value: f64) -> String {
    let hundredths = (value * 100.0).round() as i64;
    let whole = hundredths / 100;
    let fraction = hundredths % 100;
    let digits = whole.to_string();
    let mut grouped = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    format!("{grouped}.{fraction:02}")
}

fn money(n: f64) -> String {
    money_with_currency(n, "USD")
}

fn iso(ms: f64) -> String {
    js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms))
        .to_iso_string()
        .into()
}

fn duration_words(iso: Option<&str>) -> Option<String> {
    let iso = iso?;
    let (days, rest) = split_period(iso)?;
    let unit = match rest {
        "D" => ("day", "days"),
        "W" => ("week", "weeks"),
        "M" => ("month", "months"),
        "Y" => ("year", "years"),
        _ => return Some(iso.to_string()),
    };
    Some(format!(
        "{days} {}",
        if days == 1 { unit.0 } else { unit.1 }
    ))
}

fn per(iso: Option<&str>) -> Option<String> {
    let iso = iso?;
    let (days, rest) = split_period(iso)?;
    let unit = match rest {
        "D" => ("day", "days"),
        "W" => ("week", "weeks"),
        "M" => ("month", "months"),
        "Y" => ("year", "years"),
        _ => return None,
    };
    Some(if days == 1 {
        unit.0.to_string()
    } else {
        format!("{days} {}", unit.1)
    })
}

fn split_period(iso: &str) -> Option<(u32, &str)> {
    let rest = iso.strip_prefix('P')?;
    let digits = rest
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>();
    let days = digits.parse::<u32>().ok()?;
    let unit = &rest[digits.len()..];
    Some((days, unit))
}

fn sub_status(status: &str) -> (String, &'static str) {
    match status {
        "trialing" => ("Trial".to_string(), "info"),
        "active" => ("Active".to_string(), "up"),
        "expired" => ("Expired".to_string(), "muted"),
        "in_grace_period" => ("Grace period".to_string(), "down"),
        "in_billing_retry" => ("Billing retry".to_string(), "down"),
        "paused" => ("Paused".to_string(), "muted"),
        "unknown" => ("Unknown".to_string(), "muted"),
        "incomplete" => ("Incomplete".to_string(), "muted"),
        other => (other.to_string(), "muted"),
    }
}

fn renewal_label(status: &str) -> String {
    match status {
        "will_renew" => "Will renew",
        "will_not_renew" => "Will not renew",
        "will_change_product" => "Will change product",
        "will_pause" => "Will pause",
        "requires_price_increase_consent" => "Needs price consent",
        "has_already_renewed" => "Already renewed",
        other => other,
    }
    .to_string()
}

fn period_type(value: &str) -> String {
    match value {
        "normal" => "Normal",
        "trial" => "Trial",
        "intro" => "Intro offer",
        "promotional" => "Promotional",
        "prepaid" => "Prepaid",
        other => other,
    }
    .to_string()
}

/// The customer-history sentence for an event (`eventLabel` in `lib/customers.ts`).
fn event_label(event: &CustomerEvent, entitlement_name: &dyn Fn(&str) -> String) -> String {
    let body = &event.body;
    let text = |key: &str| {
        body.get(key)
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string()
    };
    let promo = text("store").to_uppercase() == "PROMOTIONAL";
    let entitlement_ids = body
        .get("entitlement_ids")
        .and_then(|value| value.as_array())
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect::<Vec<_>>()
        });
    let keys = match entitlement_ids.filter(|ids| !ids.is_empty()) {
        Some(ids) => ids,
        None => vec![promo_key(&text("product_id"))],
    };
    let entitlement = keys
        .iter()
        .map(|key| entitlement_name(key))
        .collect::<Vec<_>>()
        .join(", ");
    match event.kind.as_str() {
        "INITIAL_PURCHASE" => {
            if promo {
                format!("Was granted the {entitlement} entitlement")
            } else if text("period_type").to_uppercase() == "TRIAL" {
                "Started a trial".to_string()
            } else {
                "Started a subscription".to_string()
            }
        }
        "NON_RENEWING_PURCHASE" => {
            if promo {
                format!("Was granted the {entitlement} entitlement")
            } else {
                "Made a purchase".to_string()
            }
        }
        "RENEWAL" => {
            if body
                .get("is_trial_conversion")
                .and_then(|value| value.as_bool())
                .unwrap_or(false)
            {
                "Converted from a trial".to_string()
            } else {
                "Renewed".to_string()
            }
        }
        "PRODUCT_CHANGE" => match body.get("new_product_id").and_then(|value| value.as_str()) {
            Some(product) => format!("Changed product to {product}"),
            None => "Changed renewal preference".to_string(),
        },
        "CANCELLATION" => {
            if promo {
                "Had their granted entitlement removed".to_string()
            } else {
                match text("cancel_reason").as_str() {
                    "UNSUBSCRIBE" => "Opted out of renewal",
                    "BILLING_ERROR" => "Cancelled due to a billing error",
                    "PRICE_INCREASE" => "Cancelled after not agreeing to a price increase",
                    "CUSTOMER_SUPPORT" => "Was issued a refund",
                    "DEVELOPER_INITIATED" => "Subscription cancelled by the developer",
                    _ => "Cancelled for unknown reasons",
                }
                .to_string()
            }
        }
        "UNCANCELLATION" => "Resubscribed".to_string(),
        "BILLING_ISSUE" => "Had a billing issue".to_string(),
        "EXPIRATION" => {
            if promo {
                "Granted entitlement expired".to_string()
            } else {
                match text("expiration_reason").as_str() {
                    "UNSUBSCRIBE" => "Subscription expired after opting out of renewal",
                    "BILLING_ERROR" => "Subscription expired after a billing error",
                    "PRICE_INCREASE" => "Subscription expired after a declined price increase",
                    "CUSTOMER_SUPPORT" => "Subscription expired after a refund",
                    "DEVELOPER_INITIATED" => {
                        "Subscription expired after the developer cancelled it"
                    }
                    "SUBSCRIPTION_PAUSED" => "Subscription expired because it was paused",
                    _ => "Subscription expired",
                }
                .to_string()
            }
        }
        "SUBSCRIPTION_PAUSED" => "Paused the subscription".to_string(),
        "SUBSCRIPTION_EXTENDED" => "Subscription was extended".to_string(),
        "REFUND_REVERSED" => "Refund was reversed".to_string(),
        "TRANSFER" => "Purchases were transferred".to_string(),
        "SUBSCRIBER_ALIAS" => "Created a new alias".to_string(),
        "TEMPORARY_ENTITLEMENT_GRANT" => {
            "Was granted temporary access during a store outage".to_string()
        }
        "VIRTUAL_CURRENCY_TRANSACTION" => "In-app currency balance changed".to_string(),
        "EXPERIMENT_ENROLLMENT" => "Enrolled in an experiment".to_string(),
        "PRICE_INCREASE_CONSENT_REQUIRED" => "Was asked to consent to a price increase".to_string(),
        "PRICE_INCREASE_CONSENT_APPROVED" => "Consented to a price increase".to_string(),
        "INVOICE_ISSUANCE" => "Was issued an invoice".to_string(),
        "PURCHASE_REDEEMED" => "Redeemed a web purchase".to_string(),
        "TEST" => "Test event".to_string(),
        "PAYWALL_IMPRESSION" => format!("Saw the {}", paywall_name(body)),
        "PAYWALL_CLOSE" => format!("Closed the {}", paywall_name(body)),
        "PAYWALL_CANCEL" => format!("Cancelled a purchase on the {}", paywall_name(body)),
        "PAYWALL_EXIT_OFFER" => format!("Was shown an exit offer on the {}", paywall_name(body)),
        "PAYWALL_COMPONENT_INTERACTED" => {
            format!("Tapped a component on the {}", paywall_name(body))
        }
        "PAYWALL_PURCHASE_INITIATED" => format!("Started a purchase on the {}", paywall_name(body)),
        "PAYWALL_PURCHASE_ERROR" => format!("Had a purchase error on the {}", paywall_name(body)),
        other => other.to_lowercase().replace('_', " "),
    }
}

fn paywall_name(body: &serde_json::Value) -> String {
    match body.get("paywall_name").and_then(|value| value.as_str()) {
        Some(name) if !name.is_empty() => format!("{name} paywall"),
        _ => "paywall".to_string(),
    }
}

/// `rc_promo_<entitlement>_<suffix>` names the entitlement it granted.
fn promo_key(product: &str) -> String {
    match product.strip_prefix("rc_promo_") {
        Some(rest) => rest
            .rsplit_once('_')
            .map(|(key, _)| key)
            .unwrap_or(rest)
            .to_string(),
        None => product.to_string(),
    }
}

/// Reserved attribute names as readable labels (`RESERVED` in `lib/customers.ts`).
fn attribute_label(name: &str) -> (String, &'static str) {
    let reserved: &[(&str, &str, &str)] = &[
        ("$email", "Email", "Contact"),
        ("$displayName", "Display name", "Contact"),
        ("$phoneNumber", "Phone number", "Contact"),
        ("$apnsTokens", "APNs push tokens", "Contact"),
        ("$fcmTokens", "FCM push tokens", "Contact"),
        ("$attConsentStatus", "Tracking consent (ATT)", "Device"),
        ("$deviceVersion", "Device", "Device"),
        ("$ip", "IP address", "Device"),
        ("$idfa", "IDFA", "Device"),
        ("$idfv", "IDFV", "Device"),
        ("$gpsAdId", "Google advertising ID", "Device"),
        ("$androidId", "Android ID", "Device"),
        ("$amazonAdId", "Amazon advertising ID", "Device"),
        ("$userAgent", "User agent", "Device"),
        ("$pageUrl", "Page URL", "Device"),
        (
            "$appleRefundHandlingPreference",
            "Apple refund preference",
            "Device",
        ),
        ("$limitDataSharing", "Limit data sharing", "Device"),
        ("$mediaSource", "Network", "Attribution"),
        ("$campaign", "Campaign", "Attribution"),
        ("$adGroup", "Ad group", "Attribution"),
        ("$ad", "Ad", "Attribution"),
        ("$keyword", "Keyword", "Attribution"),
        ("$creative", "Creative", "Attribution"),
        (
            "$appleAdsCampaignId",
            "Apple Ads campaign ID",
            "Attribution",
        ),
        ("$appleAdsAdGroupId", "Apple Ads ad group ID", "Attribution"),
        ("$appleAdsKeywordId", "Apple Ads keyword ID", "Attribution"),
        ("$appleAdsOrgId", "Apple Ads org ID", "Attribution"),
        ("$appleAdsAdId", "Apple Ads ad ID", "Attribution"),
        (
            "$appleAdsCountryOrRegion",
            "Apple Ads country",
            "Attribution",
        ),
        ("$claimType", "Claim type", "Attribution"),
        ("$conversionType", "Conversion type", "Attribution"),
        ("$supplyPlacement", "Supply placement", "Attribution"),
        ("$fbc", "Meta click ID (fbc)", "Attribution"),
        ("$fbp", "Meta browser ID (fbp)", "Attribution"),
    ];
    if let Some((_, label, group)) = reserved.iter().find(|(key, _, _)| *key == name) {
        return ((*label).to_string(), group);
    }
    if let Some(rest) = name.strip_prefix('$') {
        let mut label = String::new();
        for (index, ch) in rest.chars().enumerate() {
            if index > 0 && ch.is_uppercase() {
                label.push(' ');
            }
            label.push(ch);
        }
        let mut chars = label.chars();
        let capitalized = match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => String::new(),
        };
        return (capitalized, "Integrations");
    }
    (name.to_string(), "Custom")
}

fn product_name_of(products: &[Product], product: &str, plan: Option<&str>) -> String {
    let mut keys: Vec<String> = Vec::new();
    if let Some(plan) = plan {
        keys.push(format!("{product}:{plan}"));
    }
    keys.push(product.to_string());
    keys.push(format!("{product}:upFront"));
    keys.iter()
        .find_map(|key| {
            products
                .iter()
                .find(|catalog| &catalog.store_identifier == key)
        })
        .and_then(|catalog| catalog.display_name.clone())
        .unwrap_or_else(|| product.to_string())
}

fn product_by_id(products: &[Product], id: Option<&str>) -> Option<Product> {
    products
        .iter()
        .find(|product| Some(product.id.as_str()) == id)
        .cloned()
}

fn is_anonymous(id: &str) -> bool {
    id.starts_with("$RCAnonymousID:")
}

fn failed(error: String, retry: impl Fn(web_sys::MouseEvent) + 'static) -> AnyView {
    view! {
        <div class="pb">
            <div class="banner err" role="alert" style="align-items:center">
                <span style="flex:1">{error}</span>
                <button type="button" class="btn btn-line" on:click=retry>"Retry"</button>
            </div>
        </div>
    }
    .into_any()
}

fn loading(lines: usize) -> AnyView {
    view! {
        <div class="pb" style="display:grid;gap:14px" aria-busy="true">
            {(0..lines)
                .map(|index| view! { <span class="sk line" style=format!("width:{}%", 88 - index * 14)></span> })
                .collect_view()}
        </div>
    }
    .into_any()
}

fn env_tag(environment: &str) -> Option<AnyView> {
    (environment == "sandbox").then(|| view! { <Tag tone="info">"Sandbox"</Tag> }.into_any())
}

/// `/projects/:id/customers/:user_id`; both ids come from the route.
#[component]
pub fn CustomerDetailPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let read = params.read();
            let project = read.get("id").unwrap_or_default();
            let user = read.get("user_id").unwrap_or_default();
            drop(read);
            view! { <CustomerDetail project_id=project user_id=user /> }
        }}
    }
}

#[component]
fn CustomerDetail(project_id: String, user_id: String) -> impl IntoView {
    let query = use_query_map();
    let sandbox =
        Signal::derive(move || query.with(|q| q.get("environment").as_deref() == Some("sandbox")));
    let project = Signal::derive({
        let project_id = project_id.clone();
        move || project_id.clone()
    });
    let user = Signal::derive({
        let user_id = user_id.clone();
        move || user_id.clone()
    });
    let refresh = RwSignal::new(0_u32);

    let customer = RwSignal::new(None::<CustomerResponse>);
    let customer_error = RwSignal::new(None::<ApiError>);
    let summary = RwSignal::new(None::<CustomerSummary>);
    let summary_error = RwSignal::new(None::<String>);
    let subscriptions = RwSignal::new(None::<Vec<Subscription>>);
    let subscriptions_error = RwSignal::new(None::<String>);
    let purchases = RwSignal::new(None::<Vec<Purchase>>);
    let purchases_error = RwSignal::new(None::<String>);
    let entitlements = RwSignal::new(Vec::<Entitlement>::new());
    let offerings = RwSignal::new(Vec::<Offering>::new());
    let products = RwSignal::new(Vec::<Product>::new());
    let balances = RwSignal::new(None::<Vec<Balance>>);
    let balances_error = RwSignal::new(None::<String>);
    let currencies = RwSignal::new(Vec::<Currency>::new());
    let attribution = RwSignal::new(None::<Attribution>);
    let events = RwSignal::new(None::<Vec<CustomerEvent>>);
    let events_error = RwSignal::new(None::<String>);
    let events_next = RwSignal::new(None::<String>);
    let paywall = RwSignal::new(false);
    let loading_more = RwSignal::new(false);
    let dialog = RwSignal::new(None::<DialogState>);

    let customer_path = move || {
        let base = format!(
            "/v2/projects/{}/customers/{}",
            project.get_untracked(),
            encode_uri_component(&user.get_untracked())
        );
        if sandbox.get_untracked() {
            format!("{base}?expand=attributes&environment=sandbox")
        } else {
            format!("{base}?expand=attributes")
        }
    };
    let sandbox_query = move |separator: &str| {
        if sandbox.get_untracked() {
            format!("{separator}environment=sandbox")
        } else {
            String::new()
        }
    };

    Effect::new(move |_| {
        let _ = refresh.get();
        let path = customer_path();
        customer_error.set(None);
        spawn_local(async move {
            match api::get::<CustomerResponse>(&path).await {
                Ok(answer) => customer.set(Some(answer)),
                Err(failure) => customer_error.set(Some(failure)),
            }
        });
    });

    Effect::new(move |_| {
        let _ = refresh.get();
        let suffix = sandbox_query("&");
        summary_error.set(None);
        let path = format!(
            "/v2/projects/{}/customer_summaries?ids={}{suffix}",
            project.get_untracked(),
            encode_uri_component(&user.get_untracked())
        );
        spawn_local(async move {
            match api::get::<Items<CustomerSummary>>(&path).await {
                Ok(answer) => summary.set(answer.items.into_iter().next()),
                Err(failure) => summary_error.set(Some(failure.message)),
            }
        });
    });

    Effect::new(move |_| {
        let _ = refresh.get();
        let suffix = sandbox_query("&");
        subscriptions_error.set(None);
        let path = format!(
            "/v2/projects/{}/customers/{}/subscriptions?limit=100{suffix}",
            project.get_untracked(),
            encode_uri_component(&user.get_untracked())
        );
        spawn_local(async move {
            match api::get::<Items<Subscription>>(&path).await {
                Ok(answer) => subscriptions.set(Some(answer.items)),
                Err(failure) => subscriptions_error.set(Some(failure.message)),
            }
        });
    });

    Effect::new(move |_| {
        let _ = refresh.get();
        let suffix = sandbox_query("&");
        purchases_error.set(None);
        let path = format!(
            "/v2/projects/{}/customers/{}/purchases?limit=100{suffix}",
            project.get_untracked(),
            encode_uri_component(&user.get_untracked())
        );
        spawn_local(async move {
            match api::get::<Items<Purchase>>(&path).await {
                Ok(answer) => purchases.set(Some(answer.items)),
                Err(failure) => purchases_error.set(Some(failure.message)),
            }
        });
    });

    Effect::new(move |_| {
        let _ = refresh.get();
        let path = format!(
            "/v2/projects/{}/entitlements?limit=100",
            project.get_untracked()
        );
        spawn_local(async move {
            if let Ok(answer) = api::get::<Items<Entitlement>>(&path).await {
                entitlements.set(answer.items);
            }
        });
    });
    Effect::new(move |_| {
        let _ = refresh.get();
        let path = format!(
            "/v2/projects/{}/offerings?limit=100",
            project.get_untracked()
        );
        spawn_local(async move {
            if let Ok(answer) = api::get::<Items<Offering>>(&path).await {
                offerings.set(answer.items);
            }
        });
    });
    Effect::new(move |_| {
        let _ = refresh.get();
        let path = format!(
            "/v2/projects/{}/products?limit=100",
            project.get_untracked()
        );
        spawn_local(async move {
            if let Ok(answer) = api::get::<Items<Product>>(&path).await {
                products.set(answer.items);
            }
        });
    });

    Effect::new(move |_| {
        let _ = refresh.get();
        let path = format!(
            "/v2/projects/{}/virtual_currencies",
            project.get_untracked()
        );
        spawn_local(async move {
            if let Ok(answer) = api::get::<Items<Currency>>(&path).await {
                currencies.set(answer.items);
            }
        });
    });
    Effect::new(move |_| {
        let _ = refresh.get();
        let suffix = sandbox_query("?");
        balances_error.set(None);
        let path = format!(
            "/v2/projects/{}/customers/{}/virtual_currencies{suffix}",
            project.get_untracked(),
            encode_uri_component(&user.get_untracked())
        );
        spawn_local(async move {
            match api::get::<Items<Balance>>(&path).await {
                Ok(answer) => balances.set(Some(answer.items)),
                Err(failure) => balances_error.set(Some(failure.message)),
            }
        });
    });
    Effect::new(move |_| {
        let _ = refresh.get();
        let suffix = sandbox_query("?");
        let path = format!(
            "/v2/projects/{}/customers/{}/attribution{suffix}",
            project.get_untracked(),
            encode_uri_component(&user.get_untracked())
        );
        spawn_local(async move {
            if let Ok(answer) = api::get::<AttributionResponse>(&path).await {
                attribution.set(answer.attribution);
            }
        });
    });

    Effect::new(move |_| {
        let _ = refresh.get();
        let show_paywall = paywall.get();
        let suffix = sandbox_query("&");
        events_error.set(None);
        let path = format!(
            "/v2/projects/{}/customers/{}/events?limit=25{}{}",
            project.get_untracked(),
            encode_uri_component(&user.get_untracked()),
            if show_paywall {
                "&include_paywall_events=true"
            } else {
                ""
            },
            suffix
        );
        spawn_local(async move {
            match api::get::<EventList>(&path).await {
                Ok(answer) => {
                    events_next.set(answer.next_page);
                    events.set(Some(answer.items));
                }
                Err(failure) => events_error.set(Some(failure.message)),
            }
        });
    });

    let retry_all = move |_| refresh.update(|n| *n += 1);
    let entitlement_name = move |key: &str| {
        entitlements
            .get()
            .into_iter()
            .find(|entitlement| entitlement.lookup_key == key)
            .map(|entitlement| entitlement.display_name)
            .unwrap_or_else(|| key.to_string())
    };

    let project_id_for_shell = project_id.clone();
    let user_for_shell = user_id.clone();
    let crumb_id = user_id.clone();
    let crumb_project = project_id.clone();
    let crumbs = view! {
        <>
            <a href=format!("/projects/{crumb_project}/customers")>"Customers"</a>
            <span>"/"</span>
            <b class="mono">{crumb_id}</b>
        </>
    }
    .into_any();

    view! {
        <Shell title=user_id.clone() project_id=project_id_for_shell crumbs=crumbs>
            {move || {
                if let Some(failure) = customer_error.get() {
                    let project_value = project.get_untracked();
                    let missing = failure.status == 404;
                    return view! {
                        <div class="page narrow">
                            {if missing {
                                view! {
                                    <EmptyState
                                        title="Customer not found"
                                        text=format!("No customer in this project has the app user ID or alias \"{user_for_shell}\". It may have been deleted, or it belongs to another project.")
                                        action=view! {
                                            <a class="btn btn-line" href=format!("/projects/{project_value}/customers")>"Back to customers"</a>
                                        }.into_any()
                                    />
                                }.into_any()
                            } else {
                                failed(failure.message, retry_all)
                            }}
                        </div>
                    }.into_any();
                }
                let Some(customer_data) = customer.get() else {
                    return loading(3);
                };
                let summary_data = summary.get();
                let platform = customer_data.last_seen_platform.as_deref().and_then(|platform| {
                    if platform.eq_ignore_ascii_case("ios") {
                        Some("iOS".to_string())
                    } else {
                        platform.chars().next().map(|first| first.to_uppercase().collect::<String>() + &platform[first.len_utf8()..])
                    }
                });
                let country = summary_data.as_ref().and_then(|summary| summary.country.clone()).or_else(|| customer_data.last_seen_country.clone());
                let project_value = StoredValue::new(project.get_untracked());
                let user_value = StoredValue::new(user.get_untracked());
                let menu_items = vec![
                    MenuItem::action("Offering override", "catalog", Callback::new(move |_| dialog.set(Some(DialogState::Offering)))),
                    MenuItem::action("Set an attribute", "edit", Callback::new(move |_| dialog.set(Some(DialogState::Attribute(None))))),
                    MenuItem::separator(),
                    MenuItem { danger: true, ..MenuItem::action("Delete customer", "trash", Callback::new(move |_| dialog.set(Some(DialogState::Delete)))) },
                ];
                view! {
                    <div class="page">
                        <div class="cust-h">
                            <div style="min-width:0;flex:1">
                                <div class="crumbs"><a href=format!("/projects/{}/customers", project_value.get_value())>"← All customers"</a></div>
                                <div style="display:flex;align-items:center;gap:10px;min-width:0">
                                    <h1>{user_value.get_value()}</h1>
                                    <Copy value=user_value.get_value() label="" />
                                </div>
                                <div class="meta">
                                    {is_anonymous(&user_value.get_value()).then(|| view! {
                                        <span class="soon" style="margin-left:0" title="Anonymous ID created by the SDK before log in">"ANONYMOUS"</span>
                                    })}
                                    {summary_data.as_ref().map(|summary| summary.blocked).unwrap_or(false).then(|| view! {
                                        <Tag tone="down">"Blocked"</Tag>
                                    })}
                                    {country.clone().map(|country| view! {
                                        <span><span class="flag" aria-hidden="true">{fmt::flag(&country)}</span>{country}</span>
                                    })}
                                    {platform.clone().map(|platform| {
                                        let version = customer_data.last_seen_app_version.clone();
                                        view! {
                                            <span>
                                                {platform}
                                                {version.map(|version| format!(" · app {version}"))}
                                            </span>
                                        }
                                    })}
                                    <span>"Customer since " {fmt::date(customer_data.first_seen_at)}</span>
                                    {customer_data.last_seen_at.map(|last| view! {
                                        <span>"Last seen " {fmt::relative(last, fmt::now_ms())}</span>
                                    })}
                                </div>
                            </div>
                            <div class="actions">
                                <button type="button" class="btn btn-dark" disabled=false on:click=move |_| dialog.set(Some(DialogState::Grant))>
                                    <Icon name="plus" />
                                    "Grant entitlement"
                                </button>
                                <Menu label="More customer actions".to_string() items=menu_items />
                            </div>
                        </div>

                        <div class="stats" aria-label="Customer summary">
                            {stat("Total spent", summary_data.as_ref().map(|summary| money(summary.total_revenue_in_usd)), Some("Production revenue across all aliases, in USD, minus refunds".to_string()))}
                            {stat("Sandbox spent", summary_data.as_ref().map(|summary| money(summary.sandbox_revenue_in_usd)), Some("Test Store and sandbox purchases. Not counted in revenue.".to_string()))}
                            {stat("Active entitlements", summary_data.as_ref().map(|summary| summary.active_entitlements.len().to_string()), None)}
                            {stat("First seen", Some(fmt::date(customer_data.first_seen_at)), Some(fmt::date_time(customer_data.first_seen_at)))}
                            {stat(
                                "Last seen",
                                customer_data.last_seen_at.map(|last| fmt::relative(last, fmt::now_ms())),
                                customer_data.last_seen_at.map(fmt::date_time),
                            )}
                        </div>

                        <div class="cgrid">
                            <div class="col">
                                <Panel title="Entitlements" flush=true link=view! {
                                    <button type="button" class="linkbtn" on:click=move |_| dialog.set(Some(DialogState::Grant))>"Grant →"</button>
                                }.into_any()>
                                    {move || {
                                        if let Some(message) = summary_error.get() {
                                            return failed(message, retry_all);
                                        }
                                        let Some(summary_data) = summary.get() else {
                                            return loading(2);
                                        };
                                        if summary_data.blocked {
                                            return view! {
                                                <div class="pnote" role="status">
                                                    "This customer is blocked, so no purchase or grant gives access. "
                                                    <a href=format!("/projects/{}/settings/blocked-customers", project_value.get_value())>"Blocked customers →"</a>
                                                </div>
                                            }.into_any();
                                        }
                                        let grants = summary_data.granted_entitlements.clone();
                                        if summary_data.active_entitlements.is_empty() && grants.is_empty() {
                                            return view! {
                                                <div class="pnote">"No active entitlements. A purchase of an attached product unlocks one, or you can grant access."</div>
                                            }.into_any();
                                        }
                                        let names = entitlement_name;
                                        let products = products.get();
                                        summary_data.active_entitlements.iter().map(|entitlement| {
                                            let grant = grants.iter().find(|grant| grant.entitlement_id == entitlement.entitlement_id).cloned();
                                            let name = if entitlement.source == "promotional" {
                                                "Granted".to_string()
                                            } else {
                                                format!("From {}", product_name_of(&products, entitlement.product_identifier.as_deref().unwrap_or(""), entitlement.product_plan_identifier.as_deref()))
                                            };
                                            let expiration = match entitlement.expires_at {
                                                Some(expires) if expires > fmt::now_ms() + 50.0 * 365.0 * DAY => "never expires".to_string(),
                                                Some(expires) => format!("expires {} ({})", fmt::date(expires), fmt::relative(expires, fmt::now_ms())),
                                                None => "never expires".to_string(),
                                            };
                                            let _ = names;
                                            let grant_for_revoke = grant.clone();
                                            view! {
                                                <div class="erow">
                                                    <div style="min-width:0">
                                                        <b>{entitlement.display_name.clone()}</b>
                                                        " "
                                                        <span class="mono subtle" style="font-size:12px">{entitlement.lookup_key.clone()}</span>
                                                        <span class="dt">
                                                            {name}
                                                            " · "
                                                            {expiration}
                                                            {grant.clone().filter(|_| entitlement.source != "promotional").map(|grant| {
                                                                format!(" · also granted until {}", fmt::date(grant.expires_at.unwrap_or(0.0)))
                                                            })}
                                                        </span>
                                                    </div>
                                                    {grant_for_revoke.map(|grant| view! {
                                                        <button type="button" class="btn btn-line" on:click=move |_| dialog.set(Some(DialogState::Revoke(grant.clone())))>"Revoke grant"</button>
                                                    }.into_any()).unwrap_or_else(|| view! { <Tag tone="up">"Active"</Tag> }.into_any())}
                                                </div>
                                            }
                                        }).collect_view().into_any()
                                    }}
                                </Panel>

                                <Panel title="Subscriptions" flush=true>
                                    {move || {
                                        if let Some(message) = subscriptions_error.get() {
                                            return failed(message, retry_all);
                                        }
                                        let Some(list) = subscriptions.get() else {
                                            return loading(3);
                                        };
                                        if list.is_empty() {
                                            return view! { <div class="pnote">"No subscriptions."</div> }.into_any();
                                        }
                                        let mut sorted = list;
                                        sorted.sort_by(|a, b| b.current_period_starts_at.total_cmp(&a.current_period_starts_at));
                                        let summary_data = summary.get();
                                        let products = products.get();
                                        let rows = sorted.into_iter().map(|subscription| {
                                            let extra = summary_data.as_ref().and_then(|summary| summary.subscriptions.iter().find(|item| item.id == subscription.id).cloned());
                                            let (status, tone) = sub_status(&subscription.status);
                                            let product = product_by_id(&products, subscription.product_id.as_deref());
                                            let promo = subscription.store == "promotional";
                                            let name = if promo {
                                                let list = subscription.entitlements.as_ref().map(|entitlements| entitlements.items.iter().map(|item| item.display_name.clone()).collect::<Vec<_>>()).unwrap_or_default();
                                                format!("Granted: {}", if list.is_empty() { "entitlement".to_string() } else { list.join(", ") })
                                            } else {
                                                product.and_then(|product| product.display_name).or_else(|| extra.as_ref().and_then(|extra| extra.product_display_name.clone())).or_else(|| extra.as_ref().map(|extra| extra.product_identifier.clone())).unwrap_or_else(|| "Unknown product".to_string())
                                            };
                                            let kind = extra.as_ref().filter(|extra| extra.period_type != "normal" && extra.period_type != "trial" && !promo).map(|extra| period_type(&extra.period_type));
                                            let store = format!("{}{}", fmt::store_label(&subscription.store), extra.as_ref().and_then(|extra| extra.product_plan_identifier.clone()).map(|plan| format!(" · {plan}")).unwrap_or_default());
                                            let title = extra.as_ref().map(|extra| {
                                                format!(
                                                    "{}{} · {}",
                                                    extra.product_identifier,
                                                    extra.product_plan_identifier.clone().map(|plan| format!(":{plan}")).unwrap_or_default(),
                                                    subscription.store_subscription_identifier
                                                )
                                            });
                                            let price = match extra.as_ref().and_then(|extra| extra.price.clone()) {
                                                Some(price) => view! {
                                                    <>
                                                        {money_with_currency(price.amount, &price.currency)}
                                                        {per(extra.as_ref().and_then(|extra| extra.duration.as_deref())).map(|period| view! {
                                                            <span class="subtle">"/" {period}</span>
                                                        })}
                                                    </>
                                                }.into_any(),
                                                None => "—".to_string().into_any(),
                                            };
                                            let price_title = extra.as_ref().and_then(|extra| extra.duration.as_deref()).and_then(|duration| duration_words(Some(duration))).map(|words| format!("Every {words}"));
                                            let revenue_class = if subscription.total_revenue_in_usd.gross < 0.0 { "amt nw down" } else { "amt nw" };
                                            view! {
                                                <tr>
                                                    <td class="subs-prod">
                                                        <span title=title>{name}</span>
                                                        " "
                                                        {env_tag(&subscription.environment)}
                                                        <span class="l2">{store}</span>
                                                    </td>
                                                    <td class="nw">
                                                        <Tag tone=tone>{status}</Tag>
                                                        {kind.map(|kind| view! { <span class="l2">{kind}</span> })}
                                                    </td>
                                                    <td class="nw subtle hide-sm" title=fmt::date_time(subscription.starts_at)>{fmt::short_date(subscription.starts_at)}</td>
                                                    <td class="nw subtle" title=subscription.ends_at.map(fmt::date_time)>
                                                        {subscription.ends_at.map(fmt::short_date).unwrap_or_else(|| "—".to_string())}
                                                        {subscription.gives_access.then(|| view! {
                                                            <span class="l2">{renewal_label(&subscription.auto_renewal_status)}</span>
                                                        })}
                                                    </td>
                                                    <td class="amt nw" title=price_title>{price}</td>
                                                    <td class=revenue_class>{money(subscription.total_revenue_in_usd.gross)}</td>
                                                </tr>
                                            }
                                        }).collect_view();
                                        view! {
                                            <div class="tbl">
                                                <table class="compact subs">
                                                    <thead>
                                                        <tr>
                                                            <th>"Product"</th>
                                                            <th>"Status"</th>
                                                            <th class="hide-sm">"Started"</th>
                                                            <th>"Renews or ends"</th>
                                                            <th class="amt">"Price"</th>
                                                            <th class="amt">"Revenue"</th>
                                                        </tr>
                                                    </thead>
                                                    <tbody>{rows}</tbody>
                                                </table>
                                            </div>
                                        }.into_any()
                                    }}
                                </Panel>

                                <Panel title="Non-subscription purchases" flush=true>
                                    {move || {
                                        if let Some(message) = purchases_error.get() {
                                            return failed(message, retry_all);
                                        }
                                        let Some(list) = purchases.get() else {
                                            return loading(2);
                                        };
                                        if list.is_empty() {
                                            return view! { <div class="pnote">"No one-time purchases."</div> }.into_any();
                                        }
                                        let summary_data = summary.get();
                                        let products = products.get();
                                        let mut sorted = list;
                                        sorted.sort_by(|a, b| b.purchased_at.total_cmp(&a.purchased_at));
                                        let rows = sorted.into_iter().map(|purchase| {
                                            let extra = summary_data.as_ref().and_then(|summary| summary.purchases.iter().find(|item| item.id == purchase.id).cloned());
                                            let name = product_by_id(&products, Some(&purchase.product_id)).and_then(|product| product.display_name).or_else(|| extra.as_ref().and_then(|extra| extra.product_display_name.clone())).unwrap_or_else(|| purchase.product_id.clone());
                                            let consumable = extra.as_ref().map(|extra| extra.is_consumable).unwrap_or(false);
                                            let refunded = purchase.status == "refunded";
                                            view! {
                                                <tr>
                                                    <td>{name} " " {env_tag(&purchase.environment)}</td>
                                                    <td class="subtle">{if consumable { "Consumable" } else { "Non-consumable" }}</td>
                                                    <td class="subtle">{fmt::store_label(&purchase.store)}</td>
                                                    <td class="subtle" title=fmt::date_time(purchase.purchased_at)>{fmt::short_date(purchase.purchased_at)}</td>
                                                    <td><Tag tone=if refunded { "down" } else { "up" }>{if refunded { "Refunded" } else { "Owned" }}</Tag></td>
                                                    <td class="amt">{money(purchase.revenue_in_usd.gross)}</td>
                                                </tr>
                                            }
                                        }).collect_view();
                                        view! {
                                            <div class="tbl">
                                                <table class="compact">
                                                    <thead>
                                                        <tr>
                                                            <th>"Product"</th>
                                                            <th>"Type"</th>
                                                            <th>"Store"</th>
                                                            <th>"Purchased"</th>
                                                            <th>"Status"</th>
                                                            <th class="amt">"Revenue"</th>
                                                        </tr>
                                                    </thead>
                                                    <tbody>{rows}</tbody>
                                                </table>
                                            </div>
                                        }.into_any()
                                    }}
                                </Panel>

                                <div class="c-hist">
                                    <Panel title="Customer history" flush=true link=view! {
                                        <button type="button" role="switch" aria-checked=move || paywall.get().to_string() class="sw" on:click=move |_| paywall.update(|value| *value = !*value)>
                                            <i></i>
                                            "Show paywall events"
                                        </button>
                                    }.into_any()>
                                        {move || {
                                            if let Some(message) = events_error.get() {
                                                return failed(message, retry_all);
                                            }
                                            let Some(list) = events.get() else {
                                                return loading(4);
                                            };
                                            if list.is_empty() {
                                                let message = if paywall.get() {
                                                    "No events yet. Purchases, renewals, cancellations, grants and paywall views appear here as they happen."
                                                } else {
                                                    "No events yet. Purchases, renewals, cancellations and grants appear here as they happen."
                                                };
                                                return view! { <div class="pnote">{message}</div> }.into_any();
                                            }
                                            let converted = conversion_ids(&list);
                                            let entitlement_name = entitlement_name;
                                            let products = products.get();
                                            let items = list.iter().map(|event| {
                                                let body = &event.body;
                                                let price = body.get("price_in_purchased_currency").and_then(|value| value.as_f64()).map(|amount| {
                                                    money_with_currency(amount, body.get("currency").and_then(|value| value.as_str()).unwrap_or("USD"))
                                                });
                                                let environment = body.get("environment").and_then(|value| value.as_str()).unwrap_or("").to_lowercase();
                                                let product = body.get("product_id").and_then(|value| value.as_str());
                                                let store = body.get("store").and_then(|value| value.as_str());
                                                let period = body.get("period_type").and_then(|value| value.as_str());
                                                let converted_label = converted.contains(&event.id);
                                                let label = if converted_label { "Converted from a trial".to_string() } else { event_label(event, &entitlement_name) };
                                                let tone = match event.kind.as_str() {
                                                    "INITIAL_PURCHASE" | "NON_RENEWING_PURCHASE" => "mk gold",
                                                    "RENEWAL" | "UNCANCELLATION" | "SUBSCRIPTION_EXTENDED" | "REFUND_REVERSED" => "mk up",
                                                    "PRODUCT_CHANGE" | "TRANSFER" => "mk info",
                                                    "BILLING_ISSUE" => "mk down",
                                                    _ => "mk muted",
                                                };
                                                let saved_body = serde_json::to_string_pretty(body).unwrap_or_default();
                                                view! {
                                                    <li>
                                                        <details>
                                                            <summary>
                                                                <i class=tone aria-hidden="true"></i>
                                                                <div style="min-width:0">
                                                                    <b>{label}</b>
                                                                    <span class="dt">
                                                                        <span class="mono">{event.kind.clone()}</span>
                                                                        {product.filter(|product| !product.starts_with("rc_promo_")).map(|product| view! {
                                                                            <span>{product_name_of(&products, product, None)}</span>
                                                                        })}
                                                                        {store.map(|store| view! { <span>{fmt::store_label(&store.to_lowercase())}</span> })}
                                                                        {price.map(|price| view! { <span class="mono">{price}</span> })}
                                                                        {period.filter(|period| *period != "NORMAL" && *period != "PROMOTIONAL").map(|period| view! {
                                                                            <span>{period_type(&period.to_lowercase())}</span>
                                                                        })}
                                                                        {(environment == "sandbox").then(|| view! { <Tag tone="info">"Sandbox"</Tag> })}
                                                                    </span>
                                                                </div>
                                                                <time datetime=iso(event.occurred_at) title=fmt::relative(event.occurred_at, fmt::now_ms())>{fmt::date_time(event.occurred_at)}</time>
                                                            </summary>
                                                            <pre aria-label="Event body">{saved_body}</pre>
                                                        </details>
                                                    </li>
                                                }
                                            }).collect_view();
                                            let count = list.len();
                                            view! {
                                                <>
                                                    <ol class="tl" aria-label="Events, newest first">{items}</ol>
                                                    {events_next.get().map(|_| view! {
                                                        <div class="pfoot">
                                                            <span>{count} " events shown"</span>
                                                            <button type="button" class="linkbtn" disabled=move || loading_more.get() on:click=move |_| {
                                                                let Some(cursor) = events_next.get_untracked() else { return };
                                                                if loading_more.get_untracked() { return; }
                                                                loading_more.set(true);
                                                                spawn_local(async move {
                                                                    if let Ok(page) = api::get::<EventList>(&cursor).await {
                                                                        events.update(|current| {
                                                                            if let Some(current) = current {
                                                                                current.extend(page.items);
                                                                            }
                                                                        });
                                                                        events_next.set(page.next_page);
                                                                    }
                                                                    loading_more.set(false);
                                                                });
                                                            }>{move || if loading_more.get() { "Loading…" } else { "Show older ↓" }}</button>
                                                        </div>
                                                    })}
                                                </>
                                            }.into_any()
                                        }}
                                    </Panel>
                                </div>
                            </div>

                            <div class="col">
                                <Panel title="Customer details" flush=true>
                                    {move || {
                                        let Some(customer_data) = customer.get() else {
                                            return loading(3);
                                        };
                                        let summary_data = summary.get();
                                        let platform = customer_data.last_seen_platform.clone().map(|platform| {
                                            if platform.eq_ignore_ascii_case("ios") { "iOS".to_string() } else { platform }
                                        });
                                        let country = summary_data.as_ref().and_then(|summary| summary.country.clone()).or_else(|| customer_data.last_seen_country.clone());
                                        let aliases = summary_data.as_ref().map(|summary| summary.aliases.iter().filter(|alias| **alias != summary.original_app_user_id).cloned().collect::<Vec<_>>()).unwrap_or_default();
                                        let stores = summary_data.as_ref().map(|summary| summary.stores.iter().map(|store| fmt::store_label(store)).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                                        view! {
                                            <dl class="kvs">
                                                <dt>"App user ID"</dt><dd><Copy value=user_value.get_value() /></dd>
                                                <dt>"Original ID"</dt><dd>{summary_data.as_ref().map(|summary| view! { <Copy value=summary.original_app_user_id.clone() /> }.into_any()).unwrap_or_else(|| "—".to_string().into_any())}</dd>
                                                <dt>"Aliases"</dt><dd>{if aliases.is_empty() {
                                                    view! { <span class="subtle">"None"</span> }.into_any()
                                                } else {
                                                    view! {
                                                        <span class="aliases">
                                                            {aliases.into_iter().map(|alias| {
                                                                let href = format!("/projects/{}/customers/{}", project_value.get_value(), encode_uri_component(&alias));
                                                                view! {
                                                                    <a class="mono ul" style="font-size:12px" href=href>{alias}</a>
                                                                }
                                                            }).collect_view()}
                                                        </span>
                                                    }.into_any()
                                                }}</dd>
                                                <dt>"First seen"</dt><dd>{fmt::date_time(customer_data.first_seen_at)}</dd>
                                                <dt>"Last seen"</dt><dd>{customer_data.last_seen_at.map(fmt::date_time).unwrap_or_else(|| "—".to_string())}</dd>
                                                <dt>"Platform"</dt><dd>{platform.unwrap_or_else(|| "—".to_string())}</dd>
                                                <dt>"App version"</dt><dd class="mono" style="font-size:12px">{customer_data.last_seen_app_version.clone().unwrap_or_else(|| "—".to_string())}</dd>
                                                <dt>"Country"</dt><dd>{country.map(|country| view! {
                                                    <><span class="flag" aria-hidden="true">{fmt::flag(&country)}</span>{country}</>
                                                }.into_any()).unwrap_or_else(|| "—".to_string().into_any())}</dd>
                                                <dt>"Stores"</dt><dd>{if stores.is_empty() { "—".to_string() } else { stores }}</dd>
                                            </dl>
                                        }.into_any()
                                    }}
                                </Panel>

                                <Panel title="Current offering" flush=true link=view! {
                                    <button type="button" class="linkbtn" on:click=move |_| dialog.set(Some(DialogState::Offering))>"Change →"</button>
                                }.into_any()>
                                    {move || {
                                        let Some(summary_data) = summary.get() else {
                                            return loading(1);
                                        };
                                        if let Some(override_offering) = summary_data.offering_override.clone() {
                                            return view! {
                                                <div class="erow">
                                                    <div>
                                                        <b>{override_offering.display_name.clone()}</b>
                                                        " "
                                                        <span class="mono subtle" style="font-size:12px">{override_offering.lookup_key.clone()}</span>
                                                        <span class="dt">"Override for this customer only"</span>
                                                    </div>
                                                    <Tag tone="gold">"Override"</Tag>
                                                </div>
                                            }.into_any();
                                        }
                                        if let Some(current) = summary_data.current_offering.clone().filter(|current| current.source != "default") {
                                            let detail = if current.source == "experiment" {
                                                view! {
                                                    <>
                                                        "Variant " {current.variant.clone().unwrap_or_default().to_uppercase()}
                                                        {current.variant_name.clone().map(|name| format!(" ({name})")).unwrap_or_default()}
                                                        " of the experiment "
                                                        <a class="ul" href=format!("/projects/{}/experiments/{}", project_value.get_value(), current.experiment_id.clone().unwrap_or_default())>
                                                            {current.experiment_name.clone().or(current.experiment_id.clone()).unwrap_or_default()}
                                                        </a>
                                                    </>
                                                }.into_any()
                                            } else {
                                                view! {
                                                    <>
                                                        "From the targeting rule "
                                                        <a class="ul" href=format!("/projects/{}/targeting", project_value.get_value())>
                                                            {current.rule_name.clone().or(current.rule_id.clone()).unwrap_or_default()}
                                                        </a>
                                                    </>
                                                }.into_any()
                                            };
                                            let tone = if current.source == "experiment" { "Experiment" } else { "Targeting" };
                                            return view! {
                                                <div class="erow">
                                                    <div>
                                                        <b>{current.display_name.clone()}</b>
                                                        " "
                                                        <span class="mono subtle" style="font-size:12px">{current.lookup_key.clone()}</span>
                                                        <span class="dt">{detail}</span>
                                                    </div>
                                                    <Tag tone="gold">{tone}</Tag>
                                                </div>
                                            }.into_any();
                                        }
                                        let current = offerings.get().into_iter().find(|offering| offering.is_current);
                                        view! {
                                            <div class="erow">
                                                <div>
                                                    <b>{current.as_ref().map(|offering| offering.display_name.clone()).unwrap_or_else(|| "No current offering".to_string())}</b>
                                                    {current.as_ref().map(|offering| view! {
                                                        " "
                                                        <span class="mono subtle" style="font-size:12px">{offering.lookup_key.clone()}</span>
                                                    })}
                                                    <span class="dt">"The project's current offering"</span>
                                                </div>
                                                <Tag>"Default"</Tag>
                                            </div>
                                        }.into_any()
                                    }}
                                </Panel>

                                {move || {
                                    let list = currencies.get();
                                    if list.is_empty() {
                                        return ().into_any();
                                    }
                                    let balances_list = balances.get();
                                    let body = match balances_list {
                                        None => loading(1),
                                        Some(items) => view! {
                                            <dl class="kvs">
                                                {list.iter().map(|currency| {
                                                    let balance = items.iter().find(|balance| balance.currency_code == currency.code).map(|balance| balance.balance).unwrap_or(0.0);
                                                    view! {
                                                        <div style="display:contents">
                                                            <dt>{currency.name.clone()} " " <span class="mono subtle" style="font-size:12px">{currency.code.clone()}</span></dt>
                                                            <dd class="mono">{fmt::int(balance)}</dd>
                                                        </div>
                                                    }
                                                }).collect_view()}
                                            </dl>
                                        }.into_any(),
                                    };
                                    view! {
                                        <Panel title="In-app currencies" flush=true link=view! {
                                            <button type="button" class="linkbtn" on:click=move |_| dialog.set(Some(DialogState::Adjust))>"Adjust →"</button>
                                        }.into_any()>
                                            {move || balances_error.get().map(|message| failed(message, retry_all))}
                                            {body}
                                        </Panel>
                                    }.into_any()
                                }}

                                {move || attribution.get().map(|attribution| {
                                    let mut rows: Vec<(String, String)> = Vec::new();
                                    let mut push = |label: &str, value: Option<String>| {
                                        if let Some(value) = value.filter(|value| !value.is_empty()) {
                                            rows.push((label.to_string(), value));
                                        }
                                    };
                                    push("Media source", attribution.media_source.clone());
                                    push("Campaign", attribution.campaign.clone().map(|campaign| match &attribution.campaign_id {
                                        Some(id) if *id != campaign => format!("{campaign} ({id})"),
                                        _ => campaign,
                                    }));
                                    push("Ad group", attribution.ad_group.clone().map(|group| match &attribution.ad_group_id {
                                        Some(id) if *id != group => format!("{group} ({id})"),
                                        _ => group,
                                    }));
                                    push("Keyword", attribution.keyword.clone());
                                    push("Ad", attribution.ad.clone());
                                    push("Creative", attribution.creative.clone());
                                    push("Claim type", attribution.claim_type.clone());
                                    push("Country (ad)", attribution.attribution_country.clone());
                                    for (key, value) in &attribution.partner_ids {
                                        let label = key.trim_end_matches("_id").trim_end_matches("_device_id");
                                        let mut chars = label.chars();
                                        let pretty = match chars.next() {
                                            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str() + " id",
                                            None => continue,
                                        };
                                        if let Some(value) = value.as_str() {
                                            rows.push((pretty, value.to_string()));
                                        }
                                    }
                                    let media = attribution.media_source.clone().map(|media| format!("&media_source={}", encode_uri_component(&media))).unwrap_or_default();
                                    view! {
                                        <Panel title="Attribution" flush=true link=view! {
                                            <a href=format!("/projects/{}/attribution?group_by=campaign{media}", project_value.get_value())>"Revenue by campaign →"</a>
                                        }.into_any()>
                                            <div class="attrs">
                                                <dl>
                                                    {rows.into_iter().map(|(label, value)| view! {
                                                        <div style="display:contents"><dt>{label}</dt><dd>{value}</dd></div>
                                                    }).collect_view()}
                                                </dl>
                                            </div>
                                        </Panel>
                                    }
                                })}

                                {move || {
                                    let attrs = customer.get().and_then(|customer| customer.attributes).map(|attributes| attributes.items).unwrap_or_default();
                                    let groups = attribute_groups(attrs);
                                    view! {
                                        <Panel title="Attributes" flush=true link=view! {
                                            <button type="button" class="linkbtn" on:click=move |_| dialog.set(Some(DialogState::Attribute(None)))>"Set →"</button>
                                        }.into_any()>
                                            {if groups.is_empty() {
                                                view! { <div class="pnote">"No attributes. The SDK sets them with setAttributes, setEmail and the attribution helpers; you can also set one here."</div> }.into_any()
                                            } else {
                                                view! {
                                                    <div class="attrs">
                                                        {groups.into_iter().map(|(group, list)| view! {
                                                            <div>
                                                                <div class="grp">{group}</div>
                                                                <dl>
                                                                    {list.into_iter().map(|(label, attribute)| {
                                                                        let edit = attribute.clone();
                                                                        let mono = !attribute.name.starts_with('$') || group == "Contact";
                                                                        view! {
                                                                            <div style="display:contents">
                                                                                <dt title=attribute.name.clone()>{label}</dt>
                                                                                <dd class=if mono { "" } else { "mono" }>
                                                                                    <button
                                                                                        type="button"
                                                                                        class="ul"
                                                                                        style="text-align:left"
                                                                                        title=format!("Edit {} · updated {}", attribute.name, fmt::date_time(attribute.updated_at))
                                                                                        on:click=move |_| dialog.set(Some(DialogState::Attribute(Some(edit.clone()))))
                                                                                    >{attribute.value.clone()}</button>
                                                                                </dd>
                                                                            </div>
                                                                        }
                                                                    }).collect_view()}
                                                                </dl>
                                                            </div>
                                                        }).collect_view()}
                                                    </div>
                                                }.into_any()
                                            }}
                                        </Panel>
                                    }
                                }}

                                <div class="c-del">
                                    <Panel title="Delete customer" flush=true>
                                        <div class="danger-zone">
                                            <span>"Erase this customer and all their data."</span>
                                            <button type="button" class="btn btn-danger" on:click=move |_| dialog.set(Some(DialogState::Delete))>
                                                <Icon name="trash" />
                                                "Delete"
                                            </button>
                                        </div>
                                    </Panel>
                                </div>
                            </div>
                        </div>
                    </div>

                    {move || match dialog.get() {
                        Some(DialogState::Grant) => view! {
                            <GrantDialog project_id=project_value.get_value() user_id=user_value.get_value() entitlements=entitlements.get() on_close=Callback::new(move |_| dialog.set(None)) on_done=Callback::new(move |_| { dialog.set(None); refresh.update(|n| *n += 1); }) />
                        }.into_any(),
                        Some(DialogState::Offering) => view! {
                            <OfferingDialog project_id=project_value.get_value() user_id=user_value.get_value() offerings=offerings.get() current=summary.get().and_then(|summary| summary.offering_override).map(|offering| offering.id) on_close=Callback::new(move |_| dialog.set(None)) on_done=Callback::new(move |_| { dialog.set(None); refresh.update(|n| *n += 1); }) />
                        }.into_any(),
                        Some(DialogState::Attribute(attribute)) => view! {
                            <AttributeDialog project_id=project_value.get_value() user_id=user_value.get_value() initial=attribute on_close=Callback::new(move |_| dialog.set(None)) on_done=Callback::new(move |_| { dialog.set(None); refresh.update(|n| *n += 1); }) />
                        }.into_any(),
                        Some(DialogState::Delete) => view! {
                            <DeleteDialog project_id=project_value.get_value() user_id=user_value.get_value() on_close=Callback::new(move |_| dialog.set(None)) on_deleted=Callback::new(move |_| dialog.set(None)) />
                        }.into_any(),
                        Some(DialogState::Adjust) => view! {
                            <AdjustDialog project_id=project_value.get_value() user_id=user_value.get_value() currencies=currencies.get() balances=balances.get().unwrap_or_default() on_close=Callback::new(move |_| dialog.set(None)) on_done=Callback::new(move |_| { dialog.set(None); refresh.update(|n| *n += 1); }) />
                        }.into_any(),
                        Some(DialogState::Revoke(grant)) => view! {
                            <RevokeDialog project_id=project_value.get_value() user_id=user_value.get_value() grant=grant on_close=Callback::new(move |_| dialog.set(None)) on_done=Callback::new(move |_| { dialog.set(None); refresh.update(|n| *n += 1); }) />
                        }.into_any(),
                        None => ().into_any(),
                    }}
                }.into_any()
            }}
        </Shell>
    }
}

fn stat(label: &'static str, value: Option<String>, title: Option<String>) -> AnyView {
    view! {
        <div title=title>
            <span class="label">{label}</span>
            <b>{match value {
                Some(value) => value.into_any(),
                None => view! { <span class="sk line" style="width:80px;height:18px"></span> }.into_any(),
            }}</b>
        </div>
    }
    .into_any()
}

fn attribute_groups(attrs: Vec<Attribute>) -> Vec<(&'static str, Vec<(String, Attribute)>)> {
    let order = ["Contact", "Attribution", "Device", "Integrations", "Custom"];
    let mut map: Vec<(&'static str, Vec<(String, Attribute)>)> = Vec::new();
    for attribute in attrs {
        let (label, group) = attribute_label(&attribute.name);
        match map.iter_mut().find(|(name, _)| *name == group) {
            Some((_, list)) => list.push((label, attribute)),
            None => map.push((group, vec![(label, attribute)])),
        }
    }
    order
        .iter()
        .filter_map(|group| {
            map.iter()
                .find(|(name, _)| name == group)
                .map(|(name, list)| (*name, list.clone()))
        })
        .collect()
}

fn conversion_ids(events: &[CustomerEvent]) -> std::collections::HashSet<String> {
    let mut converted = std::collections::HashSet::new();
    let mut last_period: HashMap<String, String> = HashMap::new();
    let mut sorted = events.to_vec();
    sorted.sort_by(|a, b| a.occurred_at.total_cmp(&b.occurred_at));
    for event in sorted {
        let chain = event
            .body
            .get("original_transaction_id")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        let is_conversion = event
            .body
            .get("is_trial_conversion")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        if event.kind == "RENEWAL"
            && (is_conversion || last_period.get(&chain) == Some(&"TRIAL".to_string()))
        {
            converted.insert(event.id.clone());
        }
        if event.kind == "INITIAL_PURCHASE" || event.kind == "RENEWAL" {
            let period = event
                .body
                .get("period_type")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .to_string();
            last_period.insert(chain, period);
        }
    }
    converted
}

#[component]
fn GrantDialog(
    project_id: String,
    user_id: String,
    entitlements: Vec<Entitlement>,
    on_close: Callback<()>,
    on_done: Callback<String>,
) -> impl IntoView {
    let first = entitlements
        .first()
        .map(|entitlement| entitlement.id.clone())
        .unwrap_or_default();
    let entitlement = RwSignal::new(first);
    let duration = RwSignal::new("1m");
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let durations = [
        ("1d", "1 day", 1.0, None),
        ("3d", "3 days", 3.0, None),
        ("1w", "1 week", 7.0, None),
        ("1m", "1 month", 0.0, Some(1.0)),
        ("2m", "2 months", 0.0, Some(2.0)),
        ("3m", "3 months", 0.0, Some(3.0)),
        ("6m", "6 months", 0.0, Some(6.0)),
        ("1y", "1 year", 0.0, Some(12.0)),
        ("life", "Lifetime", 0.0, Some(1200.0)),
    ];
    let close = move |_| on_close.run(());
    let submit = {
        let project_id = project_id.clone();
        let user_id = user_id.clone();
        let entitlements = entitlements.clone();
        move |event: web_sys::SubmitEvent| {
            event.prevent_default();
            if busy.get_untracked() {
                return;
            }
            let chosen = entitlement.get_untracked();
            if chosen.is_empty() {
                return;
            }
            busy.set(true);
            error.set(None);
            let expires = duration_end(duration.get_untracked(), &durations);
            let path = format!(
                "/v2/projects/{project_id}/customers/{}/actions/grant_entitlement",
                encode_uri_component(&user_id)
            );
            let name = entitlements
                .iter()
                .find(|entitlement| entitlement.id == chosen)
                .map(|entitlement| entitlement.display_name.clone())
                .unwrap_or_else(|| "Entitlement".to_string());
            spawn_local(async move {
                match api::post::<serde_json::Value, _>(
                    &path,
                    &serde_json::json!({ "entitlement_id": chosen, "expires_at": expires }),
                )
                .await
                {
                    Ok(_) => on_done.run(format!("Granted {name}.")),
                    Err(failure) => {
                        error.set(Some(failure.message));
                        busy.set(false);
                    }
                }
            });
        }
    };
    view! {
        <Dialog
            title="Grant an entitlement"
            on_close=on_close
            footer=view! {
                <>
                    <button type="button" class="btn btn-line" on:click=close>"Cancel"</button>
                    <button type="submit" form="grant-form" class="btn btn-dark" disabled=move || busy.get() || entitlement.get().is_empty()>
                        {move || if busy.get() { "Granting…" } else { "Grant access" }}
                    </button>
                </>
            }.into_any()
        >
            <form id="grant-form" on:submit=submit style="display:contents">
                <p class="muted" style="margin:0;font-size:13px">"Gives this customer access without a purchase, for support cases or giveaways. It runs alongside any store purchase and never charges the customer."</p>
                {if entitlements.is_empty() {
                    view! { <div class="banner warn">"This project has no entitlements. Create one first."</div> }.into_any()
                } else {
                    let options = entitlements.iter().map(|entitlement| {
                        view! { <option value=entitlement.id.clone()>{entitlement.display_name.clone()} " (" {entitlement.lookup_key.clone()} ")"</option> }
                    }).collect_view();
                    let choices = durations.into_iter().map(|(value, label, _, _)| {
                        view! {
                            <label>
                                <input type="radio" name="grant-dur" value=value checked=move || duration.get() == value on:change=move |_| duration.set(value) />
                                {label}
                            </label>
                        }
                    }).collect_view();
                    view! {
                        <>
                            <Field label="Entitlement" html_for="grant-ent">
                                <select id="grant-ent" class="select" prop:value=move || entitlement.get() on:change=move |event| entitlement.set(event_target_value(&event))>
                                    {options}
                                </select>
                            </Field>
                            <fieldset style="border:0;padding:0;margin:0">
                                <legend class="label" style="margin-bottom:8px;text-transform:none;letter-spacing:0;font-size:12px;color:var(--fg-2)">"Duration"</legend>
                                <div class="radio-row">{choices}</div>
                            </fieldset>
                        </>
                    }.into_any()
                }}
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </Dialog>
    }
}

fn duration_end(value: &str, durations: &[(&str, &str, f64, Option<f64>)]) -> f64 {
    let duration = durations
        .iter()
        .find(|(key, _, _, _)| *key == value)
        .copied()
        .unwrap_or(durations[3]);
    if let Some(months) = duration.3 {
        let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(fmt::now_ms()));
        date.set_utc_month(date.get_utc_month() + months as u32);
        date.get_time()
    } else {
        fmt::now_ms() + duration.2 * DAY
    }
}

#[component]
fn OfferingDialog(
    project_id: String,
    user_id: String,
    offerings: Vec<Offering>,
    current: Option<String>,
    on_close: Callback<()>,
    on_done: Callback<String>,
) -> impl IntoView {
    let value = RwSignal::new(current.clone().unwrap_or_default());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let defaults = offerings
        .iter()
        .find(|offering| offering.is_current)
        .cloned();
    let close = move |_| on_close.run(());
    let submit = {
        let project_id = project_id.clone();
        let user_id = user_id.clone();
        let offerings = offerings.clone();
        move |event: web_sys::SubmitEvent| {
            event.prevent_default();
            if busy.get_untracked() {
                return;
            }
            busy.set(true);
            error.set(None);
            let chosen = value.get_untracked();
            let path = format!(
                "/v2/projects/{project_id}/customers/{}/actions/assign_offering",
                encode_uri_component(&user_id)
            );
            let name = offerings
                .iter()
                .find(|offering| offering.id == chosen)
                .map(|offering| offering.display_name.clone());
            spawn_local(async move {
                let body = serde_json::json!({ "offering_id": if chosen.is_empty() { serde_json::Value::Null } else { serde_json::Value::String(chosen) } });
                match api::post::<serde_json::Value, _>(&path, &body).await {
                    Ok(_) => on_done.run(
                        name.map(|name| format!("This customer now sees {name}."))
                            .unwrap_or_else(|| "Offering override removed.".to_string()),
                    ),
                    Err(failure) => {
                        error.set(Some(failure.message));
                        busy.set(false);
                    }
                }
            });
        }
    };
    let options = offerings
        .iter()
        .filter(|offering| offering.state != "archived")
        .map(|offering| {
            let label = format!(
                "{} ({}).{}",
                offering.display_name,
                offering.lookup_key,
                if offering.is_current { ", current" } else { "" }
            );
            view! { <option value=offering.id.clone()>{label}</option> }
        })
        .collect_view();
    let default_name = defaults
        .map(|offering| format!(": show the current offering ({})", offering.display_name))
        .unwrap_or_default();
    view! {
        <Dialog
            title="Offering override"
            on_close=on_close
            footer=view! {
                <>
                    <button type="button" class="btn btn-line" on:click=close>"Cancel"</button>
                    <button type="submit" form="off-form" class="btn btn-dark" disabled=move || busy.get()>
                        {move || if busy.get() { "Saving…" } else { "Save" }}
                    </button>
                </>
            }.into_any()
        >
            <form id="off-form" on:submit=submit style="display:contents">
                <p class="muted" style="margin:0;font-size:13px">"The SDK returns this offering as current for this customer only, instead of the project's current offering."</p>
                <Field label="Offering" html_for="off-sel">
                    <select id="off-sel" class="select" prop:value=move || value.get() on:change=move |event| value.set(event_target_value(&event))>
                        <option value="">"No override" {default_name.clone()}</option>
                        {options}
                    </select>
                </Field>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </Dialog>
    }
}

#[component]
fn AttributeDialog(
    project_id: String,
    user_id: String,
    initial: Option<Attribute>,
    on_close: Callback<()>,
    on_done: Callback<String>,
) -> impl IntoView {
    let editing = initial.clone();
    let name = RwSignal::new(
        initial
            .as_ref()
            .map(|attribute| attribute.name.clone())
            .unwrap_or_default(),
    );
    let value = RwSignal::new(
        initial
            .as_ref()
            .map(|attribute| attribute.value.clone())
            .unwrap_or_default(),
    );
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let close = move |_| on_close.run(());
    let submit = {
        let project_id = project_id.clone();
        let user_id = user_id.clone();
        move |event: web_sys::SubmitEvent| {
            event.prevent_default();
            if busy.get_untracked() {
                return;
            }
            busy.set(true);
            error.set(None);
            let name_value = name.get_untracked();
            let text = value.get_untracked();
            let path = format!(
                "/v2/projects/{project_id}/customers/{}/attributes",
                encode_uri_component(&user_id)
            );
            spawn_local(async move {
                let body = serde_json::json!({ "attributes": [{ "name": name_value, "value": if text.is_empty() { serde_json::Value::Null } else { serde_json::Value::String(text.clone()) } }] });
                match api::post::<serde_json::Value, _>(&path, &body).await {
                    Ok(_) => on_done.run(if text.is_empty() {
                        format!("Removed {name_value}.")
                    } else {
                        format!("Saved {name_value}.")
                    }),
                    Err(failure) => {
                        error.set(Some(failure.message));
                        busy.set(false);
                    }
                }
            });
        }
    };
    let bad = move || {
        let value = name.get();
        (!value.is_empty() && !valid_attribute_name(&value)).then(|| {
            "Start with a letter; use letters, digits, - and _ only; 40 characters at most."
                .to_string()
        })
    };
    let title = if editing.is_some() {
        "Edit attribute"
    } else {
        "Set an attribute"
    };
    let read_only = editing.is_some();
    view! {
        <Dialog
            title=title
            on_close=on_close
            footer=view! {
                <>
                    <button type="button" class="btn btn-line" on:click=close>"Cancel"</button>
                    <button type="submit" form="attr-form" class="btn btn-dark" disabled=move || busy.get() || name.get().is_empty() || bad().is_some()>
                        {move || if busy.get() { "Saving…" } else { "Save" }}
                    </button>
                </>
            }.into_any()
        >
            <form id="attr-form" on:submit=submit style="display:contents">
                <Field label="Name" html_for="attr-name" hint="Custom names, or a reserved one such as $email or $displayName." error=bad().unwrap_or_default()>
                    <input id="attr-name" class="input mono" readonly=read_only maxlength="41" required=true prop:value=move || name.get() on:input=move |event| name.set(event_target_value(&event).trim().to_string()) />
                </Field>
                <Field label="Value" html_for="attr-value" hint="Leave empty to remove the attribute. 500 characters at most.">
                    <input id="attr-value" class="input" maxlength="500" prop:value=move || value.get() on:input=move |event| value.set(event_target_value(&event)) />
                </Field>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </Dialog>
    }
}

fn valid_attribute_name(name: &str) -> bool {
    let rest = name.strip_prefix('$').unwrap_or(name);
    let mut chars = rest.chars();
    let first = chars.next();
    matches!(first, Some(first) if first.is_ascii_alphabetic())
        && name.chars().count() <= 40
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[component]
fn DeleteDialog(
    project_id: String,
    user_id: String,
    on_close: Callback<()>,
    on_deleted: Callback<()>,
) -> impl IntoView {
    let typed = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let close = move |_| on_close.run(());
    let submit = {
        let project_id = project_id.clone();
        let user_id = user_id.clone();
        move |_| {
            if busy.get_untracked() {
                return;
            }
            if typed.get_untracked() != "DELETE" {
                error.set(Some("Type DELETE to confirm.".to_string()));
                return;
            }
            busy.set(true);
            error.set(None);
            let path = format!(
                "/v2/projects/{project_id}/customers/{}",
                encode_uri_component(&user_id)
            );
            let project_for_url = project_id.clone();
            spawn_local(async move {
                match api::delete::<serde_json::Value>(&path).await {
                    Ok(_) => {
                        if let Some(window) = web_sys::window() {
                            let _ = window
                                .location()
                                .set_href(&format!("/projects/{project_for_url}/customers"));
                        }
                        on_deleted.run(());
                    }
                    Err(failure) => {
                        error.set(Some(failure.message));
                        busy.set(false);
                    }
                }
            });
        }
    };
    view! {
        <Dialog
            title="Delete this customer?"
            on_close=on_close
            footer=view! {
                <>
                    <button type="button" class="btn btn-line" on:click=close disabled=move || busy.get()>"Cancel"</button>
                    <button type="button" class="btn btn-danger" on:click=submit disabled=move || busy.get()>
                        {move || if busy.get() { "Working…" } else { "Delete customer" }}
                    </button>
                </>
            }.into_any()
        >
            <div class="confirm">
                <p>"This removes " <code>{user_id.clone()}</code>", its aliases, attributes, purchases and history, in production and sandbox. It cannot be undone and satisfies a data erasure request."</p>
                <p>"It does not cancel store subscriptions. If the app opens again, a new customer is created."</p>
                <Field label="Type DELETE to confirm" html_for="del-typed">
                    <input id="del-typed" class="input mono" autocomplete="off" prop:value=move || typed.get() on:input=move |event| typed.set(event_target_value(&event)) />
                </Field>
            </div>
            {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
        </Dialog>
    }
}

#[component]
fn RevokeDialog(
    project_id: String,
    user_id: String,
    grant: Grant,
    on_close: Callback<()>,
    on_done: Callback<()>,
) -> impl IntoView {
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let close = move |_| on_close.run(());
    let entitlement_id = grant.entitlement_id.clone();
    let display_name = grant.display_name.clone();
    let granted_at = grant.granted_at;
    let expires_at = grant.expires_at;
    let submit = {
        let project_id = project_id.clone();
        let user_id = user_id.clone();
        move |_| {
            if busy.get_untracked() {
                return;
            }
            busy.set(true);
            error.set(None);
            let path = format!(
                "/v2/projects/{project_id}/customers/{}/actions/revoke_granted_entitlement",
                encode_uri_component(&user_id)
            );
            let entitlement_id = entitlement_id.clone();
            spawn_local(async move {
                match api::post::<serde_json::Value, _>(
                    &path,
                    &serde_json::json!({ "entitlement_id": entitlement_id }),
                )
                .await
                {
                    Ok(_) => on_done.run(()),
                    Err(failure) => {
                        error.set(Some(failure.message));
                        busy.set(false);
                    }
                }
            });
        }
    };
    view! {
        <Dialog
            title=format!("Revoke {display_name}?")
            on_close=on_close
            footer=view! {
                <>
                    <button type="button" class="btn btn-line" on:click=close disabled=move || busy.get()>"Cancel"</button>
                    <button type="button" class="btn btn-danger" on:click=submit disabled=move || busy.get()>
                        {move || if busy.get() { "Working…" } else { "Revoke grant" }}
                    </button>
                </>
            }.into_any()
        >
            <div class="confirm">
                <p>"The grant ends now. Access from a store purchase of the same entitlement stays."</p>
                <p class="subtle">"Granted " {fmt::date(granted_at)} ", would have ended " {expires_at.map(fmt::date).unwrap_or_else(|| "never".to_string())} "."</p>
            </div>
            {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
        </Dialog>
    }
}

#[component]
fn AdjustDialog(
    project_id: String,
    user_id: String,
    currencies: Vec<Currency>,
    balances: Vec<Balance>,
    on_close: Callback<()>,
    on_done: Callback<()>,
) -> impl IntoView {
    let first = currencies
        .first()
        .map(|currency| currency.code.clone())
        .unwrap_or_default();
    let code = RwSignal::new(first);
    let amount = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let close = move |_| on_close.run(());
    let balance_of = {
        let balances = balances.clone();
        move |code: &str| {
            balances
                .iter()
                .find(|balance| balance.currency_code == code)
                .map(|balance| balance.balance)
                .unwrap_or(0.0)
        }
    };
    let submit = {
        let project_id = project_id.clone();
        let user_id = user_id.clone();
        move |event: web_sys::SubmitEvent| {
            event.prevent_default();
            if busy.get_untracked() {
                return;
            }
            let text = amount.get_untracked();
            let value = text
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.fract() == 0.0 && *value != 0.0);
            let Some(value) = value else {
                error.set(Some(
                    "Enter a whole number other than 0: positive to credit, negative to debit."
                        .to_string(),
                ));
                return;
            };
            busy.set(true);
            error.set(None);
            let chosen = code.get_untracked();
            let path = format!(
                "/v2/projects/{project_id}/customers/{}/virtual_currencies/transactions",
                encode_uri_component(&user_id)
            );
            spawn_local(async move {
                let body = serde_json::json!({ "adjustments": { chosen: value } });
                match api::post::<serde_json::Value, _>(&path, &body).await {
                    Ok(_) => on_done.run(()),
                    Err(failure) => {
                        error.set(Some(failure.message));
                        busy.set(false);
                    }
                }
            });
        }
    };
    let options = currencies
        .iter()
        .map(|currency| {
            let label = format!(
                "{} ({}): {}",
                currency.name,
                currency.code,
                fmt::int(balance_of(&currency.code))
            );
            view! { <option value=currency.code.clone()>{label}</option> }
        })
        .collect_view();
    view! {
        <Dialog
            title="Adjust a balance"
            on_close=on_close
            footer=view! {
                <>
                    <button type="button" class="btn btn-line" on:click=close>"Cancel"</button>
                    <button type="submit" form="vc-form" class="btn btn-dark" disabled=move || busy.get()>
                        {move || if busy.get() { "Saving…" } else { "Save" }}
                    </button>
                </>
            }.into_any()
        >
            <form id="vc-form" on:submit=submit style="display:contents">
                <p class="muted" style="margin:0;font-size:13px">"Credit or debit this customer's balance by hand, for example as a support goodwill gesture. A balance never goes below zero."</p>
                <Field label="Currency" html_for="vc-code">
                    <select id="vc-code" class="select" prop:value=move || code.get() on:change=move |event| code.set(event_target_value(&event))>
                        {options}
                    </select>
                </Field>
                <Field label="Amount" html_for="vc-amount" hint="Positive credits, negative debits.">
                    <input id="vc-amount" class="input mono" inputmode="numeric" placeholder="e.g. 100 or -50" prop:value=move || amount.get() on:input=move |event| amount.set(event_target_value(&event)) />
                </Field>
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </form>
        </Dialog>
    }
}
