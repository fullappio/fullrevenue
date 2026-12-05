//! Shared pieces of the product catalog pages, ported from `catalog/lib.ts` and `catalog/parts.tsx`:
//! the API types, list readers, formatting (prices, durations, store status), the store mark, app
//! name, catalog crumbs, placeholders and the "New" menu.

use leptos::prelude::*;
use leptos_router::hooks::use_navigate;
use leptos_router::NavigateOptions;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use wasm_bindgen_futures::spawn_local;

use crate::api::{self, ApiError};
use crate::components::icons::Icon;
use crate::components::ui::{Dialog, Field, Menu, MenuItem, Tag};
use crate::fmt::{self, encode_uri_component};
use crate::pages::ai_lib::AiStatus;
use crate::pages::settings_bits::StatusLine;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next_page: Option<String>,
}

/// `listAll` in `catalog/lib.ts`: every page of a v2 list (100 per page).
pub async fn list_all<T: DeserializeOwned>(path: &str) -> Result<Vec<T>, ApiError> {
    let mut out = Vec::new();
    let mut next = Some(format!(
        "{path}{}limit=100",
        if path.contains('?') { "&" } else { "?" }
    ));
    while let Some(url) = next {
        let page: Page<T> = api::get(&url).await?;
        out.extend(page.items);
        next = page.next_page;
    }
    Ok(out)
}

pub fn v2(project_id: &str) -> String {
    format!("/v2/projects/{}", encode_uri_component(project_id))
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct App {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub app_store: Option<StoreIdentifiers>,
    #[serde(default)]
    pub mac_app_store: Option<StoreIdentifiers>,
    #[serde(default)]
    pub play_store: Option<StoreIdentifiers>,
    #[serde(default)]
    pub amazon: Option<StoreIdentifiers>,
    #[serde(default)]
    pub galaxy: Option<StoreIdentifiers>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct StoreIdentifiers {
    #[serde(default)]
    pub bundle_id: Option<String>,
    #[serde(default)]
    pub package_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Product {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub store_identifier: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub subscription: Option<Subscription>,
    #[serde(default)]
    pub indicative_price: Option<IndicativePrice>,
    #[serde(default)]
    pub store_details: Option<StoreDetails>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Subscription {
    #[serde(default)]
    pub duration: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct IndicativePrice {
    #[serde(default)]
    pub amount_micros: f64,
    #[serde(default)]
    pub currency: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct StoreDetails {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub price: Option<StorePriceInfo>,
    #[serde(default)]
    pub duration: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct StorePriceInfo {
    #[serde(default)]
    pub territory: Option<String>,
    #[serde(default)]
    pub amount_micros: f64,
    #[serde(default)]
    pub currency: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProductPrice {
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub amount_micros: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Entitlement {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub lookup_key: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub products: Option<Page<Product>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Offering {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub lookup_key: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub is_current: bool,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub metadata: Option<serde_json::Value>,
    #[serde(default)]
    pub paywall_id: Option<String>,
    #[serde(default)]
    pub packages: Option<Page<Package>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Package {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub lookup_key: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub products: Option<Page<PackageProduct>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PackageProduct {
    #[serde(default)]
    pub product: Product,
    #[serde(default)]
    pub eligibility_criteria: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct VirtualCurrency {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub product_grants: Vec<CurrencyGrant>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CurrencyGrant {
    #[serde(default)]
    pub product_ids: Vec<String>,
    #[serde(default)]
    pub amount: f64,
    #[serde(default)]
    pub trial_amount: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct StoreListing {
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub store_identifier: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub duration: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub price: Option<StorePriceInfo>,
    #[serde(default)]
    pub prices: Vec<StoreTerritoryPrice>,
    #[serde(default)]
    pub editable: bool,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct StoreTerritoryPrice {
    #[serde(default)]
    pub territory: String,
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub amount_micros: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct StorePrices {
    #[serde(default)]
    pub apps: Vec<PriceSync>,
    #[serde(default)]
    pub items: Vec<StoreListing>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PriceSync {
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub can_read_prices: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub refreshed_at: Option<f64>,
}

/// `count`: "1 package", "0 offerings".
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub fn type_label(kind: &str) -> String {
    match kind {
        "subscription" => "Subscription",
        "consumable" => "Consumable",
        "non_consumable" => "Non-consumable",
        "one_time" => "One-time",
        "non_renewing_subscription" => "Non-renewing",
        other => other,
    }
    .to_string()
}

fn period_parts(iso: &str) -> Option<Vec<(u32, &'static str)>> {
    let rest = iso.strip_prefix('P')?;
    let mut parts = Vec::new();
    let mut number = String::new();
    for ch in rest.chars() {
        if ch.is_ascii_digit() {
            number.push(ch);
        } else {
            let value = number.parse::<u32>().ok()?;
            let unit = match ch {
                'Y' => "year",
                'M' => "month",
                'W' => "week",
                'D' => "day",
                _ => return None,
            };
            if value > 0 {
                parts.push((value, unit));
            }
            number.clear();
        }
    }
    if number.is_empty() {
        Some(parts)
    } else {
        None
    }
}

/// "P1M" -> "1 month", "P2W" -> "2 weeks", "P1Y6M" -> "1 year 6 months".
pub fn duration_label(iso: Option<&str>) -> String {
    let Some(iso) = iso else {
        return "—".to_string();
    };
    match period_parts(iso) {
        Some(parts) if !parts.is_empty() => parts
            .iter()
            .map(|(n, unit)| format!("{n} {unit}{}", if *n == 1 { "" } else { "s" }))
            .collect::<Vec<_>>()
            .join(" "),
        _ => iso.to_string(),
    }
}

/// "/year", "/3 months", "" for one-time products.
pub fn per_period(iso: Option<&str>) -> String {
    let Some(iso) = iso else { return String::new() };
    let Some(parts) = period_parts(iso) else {
        return String::new();
    };
    if parts.len() != 1 {
        return format!("/{}", duration_label(Some(iso)));
    }
    let (n, unit) = parts[0];
    if n == 1 {
        format!("/{unit}")
    } else {
        format!("/{n} {unit}s")
    }
}

/// `priceLabel`: "USD 9.99" in the browser's currency formatting (the dashboard's data is USD).
pub fn price_label(amount_micros: f64, currency: &str) -> String {
    let amount = amount_micros / 1_000_000.0;
    let digits = if matches!(currency, "JPY" | "KRW" | "VND" | "CLP" | "ISK" | "HUF") {
        0
    } else {
        2
    };
    let hundredths = (amount * 100.0).round() as i64;
    let mut grouped = String::new();
    let whole = if digits == 0 {
        (amount.round() as i64).to_string()
    } else {
        (hundredths / 100).to_string()
    };
    for (index, ch) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let number = if digits == 0 {
        grouped
    } else {
        format!("{grouped}.{:02}", hundredths % 100)
    };
    match currency {
        "USD" => format!("${number}"),
        "EUR" => format!("€{number}"),
        "GBP" => format!("£{number}"),
        other => format!("{other} {number}"),
    }
}

/// `priceAndPeriod`: "$89.99/year", "$99.99" for one-time products; null without a price.
pub fn price_and_period(product: &Product) -> Option<String> {
    let price = product.indicative_price.as_ref()?;
    let period = if product.kind == "subscription" {
        per_period(
            product
                .subscription
                .as_ref()
                .and_then(|subscription| subscription.duration.as_deref())
                .or(product
                    .store_details
                    .as_ref()
                    .and_then(|details| details.duration.as_deref())),
        )
    } else {
        String::new()
    };
    Some(format!(
        "{}{period}",
        price_label(price.amount_micros, &price.currency)
    ))
}

/// The store's status in words and the tag tone (`STORE_STATUS` in `catalog/lib.ts`).
pub fn store_status(status: Option<&str>) -> Option<(String, &'static str)> {
    let status = status?;
    let known = match status.to_lowercase().as_str() {
        "approved" => ("Approved", "up"),
        "active" => ("Active", "up"),
        "ready_to_submit" => ("Ready to submit", "info"),
        "waiting_for_review" => ("Waiting for review", "info"),
        "in_review" => ("In review", "info"),
        "pending_binary_approval" => ("Pending binary approval", "info"),
        "missing_metadata" => ("Missing metadata", "gold"),
        "developer_action_needed" => ("Developer action needed", "down"),
        "rejected" => ("Rejected", "down"),
        "removed_from_sale" | "developer_removed_from_sale" => ("Removed from sale", "muted"),
        "draft" => ("Draft", "muted"),
        "inactive" | "inactive_published" => ("Inactive", "muted"),
        _ => {
            let mut words = status.to_lowercase().replace('_', " ");
            if let Some(first) = words.chars().next() {
                words = first.to_uppercase().collect::<String>() + &words[first.len_utf8()..];
            }
            return Some((words, "muted"));
        }
    };
    Some((known.0.to_string(), known.1))
}

/// Two-letter store codes for the square store mark.
pub fn store_code(kind: &str) -> String {
    match kind {
        "app_store" => "AS",
        "mac_app_store" => "MA",
        "play_store" => "GP",
        "amazon" => "AZ",
        "stripe" => "ST",
        "rc_billing" => "WB",
        "roku" => "RK",
        "paddle" => "PD",
        "test_store" => "TS",
        "galaxy" => "GX",
        _ => "··",
    }
    .to_string()
}

pub fn app_identifier(app: &App) -> Option<String> {
    app.app_store
        .as_ref()
        .and_then(|store| store.bundle_id.clone())
        .or_else(|| {
            app.mac_app_store
                .as_ref()
                .and_then(|store| store.bundle_id.clone())
        })
        .or_else(|| {
            app.play_store
                .as_ref()
                .and_then(|store| store.package_name.clone())
        })
        .or_else(|| {
            app.amazon
                .as_ref()
                .and_then(|store| store.package_name.clone())
        })
        .or_else(|| {
            app.galaxy
                .as_ref()
                .and_then(|store| store.package_name.clone())
        })
}

/// The square store mark (`StoreMark` in `catalog/parts.tsx`).
#[component]
pub fn StoreMark(#[prop(into)] kind: String) -> impl IntoView {
    let label = fmt::store_label(&kind);
    view! {
        <span class="cat-store" title=label.clone() aria-label=label>{store_code(&kind)}</span>
    }
}

/// An app's store mark and name, with its store label and bundle or package id when `sub`.
#[component]
pub fn AppName(#[prop(optional)] app: Option<App>, #[prop(optional)] sub: bool) -> impl IntoView {
    match app {
        None => view! { <span class="subtle">"Deleted app"</span> }.into_any(),
        Some(app) => {
            let label = fmt::store_label(&app.kind);
            let identifier = app_identifier(&app);
            let detail = match identifier {
                Some(identifier) => format!("{label} · {identifier}"),
                None => label,
            };
            let mark = view! { <StoreMark kind=app.kind.clone() /> };
            let body = if sub {
                view! {
                    <span class="cat-cell">
                        <b class="cat-t">{app.name.clone()}</b>
                        <span class="cat-s">{detail}</span>
                    </span>
                }
                .into_any()
            } else {
                view! { <b>{app.name.clone()}</b> }.into_any()
            };
            view! { <span class="cat-app">{mark}{body}</span> }.into_any()
        }
    }
}

/// `PriceCell` in `catalog/store-parts.tsx`: the store price and period (or display name) over the
/// store identifier, with an Archived tag.
#[component]
pub fn PriceCell(
    product: Product,
    #[prop(optional)] to: Option<String>,
    #[prop(optional)] archived: bool,
) -> impl IntoView {
    let price = price_and_period(&product);
    let name = product
        .display_name
        .clone()
        .filter(|name| *name != product.store_identifier);
    let main = price
        .clone()
        .or_else(|| name.clone())
        .unwrap_or_else(|| product.store_identifier.clone());
    let sub = if price.is_some() {
        match &name {
            Some(name) => Some(format!("{} · {name}", product.store_identifier)),
            None => Some(product.store_identifier.clone()),
        }
    } else {
        name.as_ref().map(|_| product.store_identifier.clone())
    };
    let class = if price.is_some() {
        "cat-lnk cat-t cat-price-t"
    } else {
        "cat-lnk cat-t"
    };
    let main_view = match to {
        Some(to) => view! { <a class=class href=to>{main}</a> }.into_any(),
        None => {
            view! { <span class=class.trim_start_matches("cat-lnk ").to_string()>{main}</span> }
                .into_any()
        }
    };
    view! {
        <span class="cat-prodcell">
            <span class="cat-cell">
                {main_view}
                {sub.map(|sub| view! { <span class="cat-s" title=sub.clone()>{sub.clone()}</span> })}
            </span>
            {archived.then(|| view! { <Tag>"Archived"</Tag> })}
        </span>
    }
}

/// `CatalogCrumbs`: "Product catalog / Offerings" in the top bar.
pub fn catalog_crumbs(
    project_id: &str,
    section: &str,
    section_to: Option<&str>,
    current: Option<String>,
) -> AnyView {
    let base = format!("/projects/{project_id}/product-catalog");
    let offerings = format!("{base}/offerings");
    match current {
        Some(current) => {
            let section_href = match section_to {
                Some(to) => format!("{base}/{to}"),
                None => format!("{base}/offerings"),
            };
            let title = current.clone();
            view! {
                <>
                    <a class="cat-crumb-up" href=offerings>"Product catalog"</a>
                    <span class="cat-crumb-up">"/"</span>
                    " "
                    <a class="cat-crumb" href=section_href>{section.to_string()}</a>
                    <span>"/"</span>
                    <b class="cat-crumb-cur" title=title>{current.clone()}</b>
                </>
            }
            .into_any()
        }
        None => view! {
            <>
                <a class="cat-crumb-up" href=offerings>"Product catalog"</a>
                <span class="cat-crumb-up">"/"</span>
                " "
                <b class="cat-crumb">{section.to_string()}</b>
            </>
        }
        .into_any(),
    }
}

/// Placeholder rows while a table loads (`LoadingRows` in `catalog/parts.tsx`).
pub fn loading_rows(rows: usize, label: &'static str) -> AnyView {
    view! {
        <div class="panel" role="status" aria-label=label>
            {(0..rows)
                .map(|_| view! { <div class="cat-loadrow"><i></i><i></i><i></i></div> })
                .collect_view()}
        </div>
    }
    .into_any()
}

/// The catalog's load error banner (`LoadError`).
pub fn load_error(message: String, retry: Callback<()>) -> AnyView {
    view! {
        <div class="banner err" role="alert">
            <div style="flex:1"><b>"Could not load this page."</b> " " {message}</div>
            <button type="button" class="btn btn-line" on:click=move |_| retry.run(())>"Retry"</button>
        </div>
    }
    .into_any()
}

/// The gold "Default" tag of the offering the SDK returns as `offerings.current`.
pub fn default_tag() -> AnyView {
    view! {
        <span class="tag gold"><span class="live" style="margin-right:6px"></span>"Default"</span>
    }
    .into_any()
}

/// One row of `GET …/apps/{app_id}/store_products` (`StoreListing` in `ImportProducts.tsx`).
#[derive(Clone, Debug, Default, Deserialize)]
#[allow(dead_code)]
pub struct StoreProductListing {
    #[serde(default)]
    pub store_identifier: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub duration: Option<String>,
    #[serde(default)]
    pub store_state: Option<String>,
    #[serde(default)]
    pub group: Option<StoreProductGroup>,
    #[serde(default)]
    pub price: Option<IndicativePrice>,
    #[serde(default)]
    pub importable: bool,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub in_catalog: bool,
    #[serde(default)]
    pub product_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[allow(dead_code)]
pub struct StoreProductGroup {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[allow(dead_code)]
pub struct StoreProductList {
    #[serde(default)]
    pub items: Vec<StoreProductListing>,
    #[serde(default)]
    pub app_id: String,
    #[serde(default)]
    pub store: String,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[allow(dead_code)]
pub struct ImportFailure {
    #[serde(default)]
    pub store_identifier: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub message: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ImportResult {
    #[serde(default)]
    pub created: Vec<Product>,
    #[serde(default)]
    pub existing: Vec<Product>,
    #[serde(default)]
    pub entitlement_ids: Vec<String>,
    #[serde(default)]
    pub failed: Vec<ImportFailure>,
}

const IMPORT_STORES: [&str; 8] = [
    "app_store",
    "mac_app_store",
    "play_store",
    "stripe",
    "paddle",
    "galaxy",
    "amazon",
    "roku",
];
const NO_CATALOG_API: [&str; 2] = ["amazon", "roku"];

fn import_source(kind: &str) -> &'static str {
    match kind {
        "app_store" | "mac_app_store" => "App Store Connect",
        "play_store" => "Google Play",
        "stripe" => "Stripe",
        "paddle" => "Paddle",
        "galaxy" => "the Galaxy Store",
        "amazon" => "Amazon",
        "roku" => "Roku",
        _ => "the store",
    }
}

fn import_credential(kind: &str) -> Option<&'static str> {
    match kind {
        "app_store" | "mac_app_store" => Some("App Store Connect API key"),
        "play_store" | "galaxy" => Some("service account"),
        "stripe" => Some("restricted key"),
        "paddle" => Some("API key"),
        _ => None,
    }
}

fn import_priced(kind: &str) -> bool {
    matches!(kind, "stripe" | "paddle" | "galaxy")
}

fn import_product_type(kind: &str) -> String {
    type_label(kind)
}

/// The dialog behind "Import products" (`ImportProductsDialog` in `ImportProducts.tsx`).
#[component]
pub fn ImportProductsDialog(
    project_id: String,
    apps: Vec<App>,
    #[prop(optional)] app_id: Option<String>,
    on_close: Callback<()>,
    #[prop(optional)] on_imported: Option<Callback<()>>,
) -> impl IntoView {
    let choices = apps
        .iter()
        .filter(|app| IMPORT_STORES.contains(&app.kind.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    let initial = app_id
        .clone()
        .or_else(|| {
            choices
                .iter()
                .find(|app| !NO_CATALOG_API.contains(&app.kind.as_str()))
                .map(|app| app.id.clone())
        })
        .or_else(|| choices.first().map(|app| app.id.clone()))
        .unwrap_or_default();
    let app = RwSignal::new(initial);
    let listing = RwSignal::new(None::<StoreProductList>);
    let failure = RwSignal::new(None::<ApiError>);
    let loaded = RwSignal::new(false);
    let load = RwSignal::new(0_u32);
    let ent_page = RwSignal::new(None::<Vec<Entitlement>>);
    let q = RwSignal::new(String::new());
    let picked = RwSignal::new(std::collections::HashSet::<String>::new());
    let ent_ids = RwSignal::new(std::collections::HashSet::<String>::new());
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let result = RwSignal::new(None::<ImportResult>);
    let project_for_apps = project_id.clone();
    let project_for_ents = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_ents.clone();
        spawn_local(async move {
            if let Ok(list) = list_all::<Entitlement>(&format!(
                "{}/entitlements?expand=items.product",
                v2(&project)
            ))
            .await
            {
                ent_page.set(Some(list));
            }
        });
    });
    Effect::new(move |_| {
        let _ = load.get();
        let chosen = app.get();
        picked.set(std::collections::HashSet::new());
        ent_ids.set(std::collections::HashSet::new());
        q.set(String::new());
        error.set(None);
        failure.set(None);
        listing.set(None);
        loaded.set(false);
        if chosen.is_empty() {
            loaded.set(true);
            return;
        }
        let project = project_for_apps.clone();
        spawn_local(async move {
            match api::get::<StoreProductList>(&format!(
                "{}/apps/{}/store_products",
                v2(&project),
                encode_uri_component(&chosen)
            ))
            .await
            {
                Ok(answer) => listing.set(Some(answer)),
                Err(problem) => failure.set(Some(problem)),
            }
            loaded.set(true);
        });
    });
    let current = {
        let choices = choices.clone();
        move || {
            let chosen = app.get();
            choices
                .iter()
                .find(|candidate| candidate.id == chosen)
                .cloned()
        }
    };
    let current_for_title = current();
    let title = match (&app_id, &current_for_title) {
        (Some(_), Some(app)) => format!("Import products into {}", app.name),
        _ => "Import products".to_string(),
    };
    let project_for_import = project_id.clone();
    let import = Callback::new(move |()| {
        if busy.get_untracked() || picked.get_untracked().is_empty() {
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project_for_import.clone();
        let chosen = app.get_untracked();
        let ids = picked.get_untracked().into_iter().collect::<Vec<_>>();
        let entitlement_ids = ent_ids.get_untracked().into_iter().collect::<Vec<_>>();
        spawn_local(async move {
            let mut body = serde_json::json!({ "store_identifiers": ids });
            if !entitlement_ids.is_empty() {
                body["entitlement_ids"] = serde_json::json!(entitlement_ids);
            }
            match api::post::<ImportResult, _>(
                &format!(
                    "{}/apps/{}/store_products/actions/import",
                    v2(&project),
                    encode_uri_component(&chosen)
                ),
                &body,
            )
            .await
            {
                Ok(answer) => {
                    result.set(Some(answer));
                    picked.set(std::collections::HashSet::new());
                    load.update(|value| *value += 1);
                    if let Some(on_imported) = on_imported {
                        on_imported.run(());
                    }
                }
                Err(problem) => error.set(Some(problem.message)),
            }
            busy.set(false);
        });
    });
    let close = on_close;
    let footer = view! {
        {move || {
            if result.get().is_some() {
                view! {
                    <>
                        <button type="button" class="btn btn-line" on:click=move |_| {
                            result.set(None);
                            ent_ids.set(std::collections::HashSet::new());
                        }>"Import more"</button>
                        <button type="button" class="btn btn-dark" on:click=move |_| close.run(())>"Done"</button>
                    </>
                }.into_any()
            } else {
                view! {
                    <>
                        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
                        <button type="button" class="btn btn-dark" disabled=move || busy.get() || picked.get().is_empty() on:click=move |_| import.run(())>
                            {move || {
                                if busy.get() {
                                    "Importing…".to_string()
                                } else if picked.get().is_empty() {
                                    "Import".to_string()
                                } else {
                                    format!("Import {}", count(picked.get().len(), "product", "products"))
                                }
                            }}
                        </button>
                    </>
                }.into_any()
            }
        }}
    }.into_any();
    let choices_for_select = choices.clone();
    let body = move || {
        let choices_for_select = choices_for_select.clone();
        let current = current();
        let source = import_source(
            current
                .as_ref()
                .map(|app| app.kind.as_str())
                .unwrap_or_default(),
        );
        if choices.is_empty() {
            return view! {
                <p class="cat-lead">
                    "Products can be imported from App Store, Mac App Store, Google Play, Stripe, Paddle and Galaxy Store apps. "
                    <a class="cat-lnk" href=format!("/projects/{project_id}/apps?add=app_store")>"Add one of those apps"</a>
                    " first."
                </p>
            }
            .into_any();
        }
        if let Some(imported) = result.get() {
            let names = ent_page
                .get()
                .unwrap_or_default()
                .into_iter()
                .filter(|entitlement| imported.entitlement_ids.contains(&entitlement.id))
                .map(|entitlement| entitlement.lookup_key)
                .collect::<Vec<_>>();
            let created_count = imported.created.len();
            let created_empty = created_count == 0;
            let existing_count = imported.existing.len();
            let failed_count = imported.failed.len();
            let created = imported.created;
            let failed = imported.failed;
            return view! {
                <div class="imp-result" aria-label="Import result">
                    <StatusLine tone=if created_empty { "idle" } else { "ok" }>
                        {if created_empty {
                            "No new products were imported.".to_string()
                        } else {
                            format!(
                                "Imported {} from {source}.",
                                count(created_count, "product", "products")
                            )
                        }}
                    </StatusLine>
                    {(!created_empty).then(|| view! {
                        <ul class="imp-ids">
                            {created.iter().map(|product| view! {
                                <li>
                                    <span class="mono">{product.store_identifier.clone()}</span>
                                    " · "
                                    {import_product_type(&product.kind)}
                                    {product.subscription.as_ref().and_then(|subscription| subscription.duration.as_deref()).map(|duration| format!(" · {}", duration_label(Some(duration))))}
                                </li>
                            }).collect_view()}
                        </ul>
                    })}
                    {(existing_count > 0).then(|| view! {
                        <StatusLine tone="idle">
                            {format!(
                                "{} already in the catalog and left as they are.",
                                count(existing_count, "product was", "products were")
                            )}
                        </StatusLine>
                    })}
                    {(!names.is_empty()).then(|| view! {
                        <StatusLine tone="ok">
                            "Attached to "
                            {names.iter().enumerate().map(|(index, name)| view! {
                                <>{if index > 0 { ", " } else { "" }}<code>{name.clone()}</code></>
                            }).collect_view()}
                            "."
                        </StatusLine>
                    })}
                    {(failed_count > 0).then(|| view! {
                        <div class="banner err" role="alert">
                            <div>
                                <b>{format!("{} could not be imported.", count(failed_count, "product", "products"))}</b>
                                <ul class="imp-ids">
                                    {failed.iter().map(|failed| view! {
                                        <li><span class="mono">{failed.store_identifier.clone()}</span>": "{failed.message.clone()}</li>
                                    }).collect_view()}
                                </ul>
                            </div>
                        </div>
                    })}
                </div>
            }
            .into_any();
        }
        let selected_app = app.get();
        let body = if selected_app.is_empty() {
            ().into_any()
        } else if !loaded.get() {
            view! {
                <div class="panel" role="status" aria-label="Loading store products">
                    {(0..3).map(|_| view! { <div class="cat-loadrow"><i></i><i></i><i></i></div> }).collect_view()}
                    <p class="pb cat-note" style="margin: 0">"Reading products from "{source}"…"</p>
                </div>
            }
            .into_any()
        } else if let Some(problem) = failure.get() {
            let amazon = current
                .as_ref()
                .map(|app| NO_CATALOG_API.contains(&app.kind.as_str()))
                .unwrap_or(false);
            if amazon {
                view! {
                    <div class="banner" role="note">
                        <Icon name="docs" />
                        <div>
                            {problem.message.clone()}
                            " "
                            <a class="cat-lnk" href=format!("/projects/{project_id}/product-catalog/products") on:click=move |_| close.run(())>
                                {if current.as_ref().map(|app| app.kind.as_str()) == Some("roku") { "Add products by product code" } else { "Add products by SKU" }}
                            </a>
                            "."
                        </div>
                    </div>
                }
                .into_any()
            } else {
                let project_for_settings = project_id.clone();
                view! {
                    <div class="banner err" role="alert">
                        <div style="flex: 1">
                            <b>{source}" could not be read."</b>
                            " "{problem.message.clone()}
                            {(problem.error_type() == Some("unprocessable_entity_error")).then(|| view! {
                                <> " "<a class="cat-lnk" href=format!("/projects/{project_for_settings}/apps/{selected_app}") on:click=move |_| close.run(())>"Open app settings"</a></>
                            })}
                        </div>
                        <button type="button" class="btn btn-line" on:click=move |_| load.update(|value| *value += 1)>"Retry"</button>
                    </div>
                }
                .into_any()
            }
        } else if let Some(listing) = listing.get() {
            if listing.items.is_empty() {
                view! {
                    <p class="cat-lead">{source}" has no products for this app yet. Create them there first, then import them here."</p>
                }
                .into_any()
            } else {
                let needle = q.get().trim().to_lowercase();
                let shown = listing
                    .items
                    .iter()
                    .filter(|item| {
                        needle.is_empty()
                            || item.store_identifier.to_lowercase().contains(&needle)
                            || item
                                .display_name
                                .clone()
                                .unwrap_or_default()
                                .to_lowercase()
                                .contains(&needle)
                            || item
                                .group
                                .as_ref()
                                .and_then(|group| group.name.clone())
                                .unwrap_or_default()
                                .to_lowercase()
                                .contains(&needle)
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                let selectable = shown
                    .iter()
                    .filter(|item| item.importable && !item.in_catalog)
                    .cloned()
                    .collect::<Vec<_>>();
                let chosen = picked.get();
                let all_on = !selectable.is_empty()
                    && selectable
                        .iter()
                        .all(|item| chosen.contains(&item.store_identifier));
                let some_on = selectable
                    .iter()
                    .any(|item| chosen.contains(&item.store_identifier));
                let in_catalog = listing.items.iter().filter(|item| item.in_catalog).count();
                let priced = current
                    .as_ref()
                    .map(|app| import_priced(&app.kind))
                    .unwrap_or(false);
                let project_for_entitlements = project_id.clone();
                let entitlements = ent_page.get();
                view! {
                    <>
                        {listing.warnings.iter().map(|warning| view! {
                            <div class="banner warn" role="note">{warning.clone()}</div>
                        }).collect_view()}
                        <div class="cat-toolbar">
                            <label class="cat-find">
                                <Icon name="search" />
                                <span class="sr">"Search store products"</span>
                                <input placeholder="Search store products" prop:value=move || q.get() on:input=move |event| q.set(event_target_value(&event)) />
                            </label>
                            <span class="cat-note">
                                {count(listing.items.len(), "product", "products")}" in "{source}
                                {(in_catalog > 0).then(|| format!(", {in_catalog} already in the catalog"))}
                            </span>
                        </div>
                        <div class="imp-list tbl">
                            <table class="imp-table">
                                <colgroup>
                                    <col style="width: 40px" />
                                    <col class="imp-prod" style="width: 34%" />
                                    <col class="imp-hide" style="width: 15%" />
                                    <col class="imp-hide" style="width: 13%" />
                                    <col class="imp-hide" style="width: 16%" />
                                    <col class="imp-stat" />
                                </colgroup>
                                <thead>
                                    <tr>
                                        <th class="imp-c">
                                            <ImportCheck
                                                checked=Signal::derive(move || all_on)
                                                indeterminate=Signal::derive(move || some_on)
                                                disabled=selectable.is_empty()
                                                label="Select all".to_string()
                                                on_change=Callback::new(move |on: bool| {
                                                    let list = selectable.clone();
                                                    picked.update(|picked| {
                                                        for item in &list {
                                                            if on {
                                                                picked.insert(item.store_identifier.clone());
                                                            } else {
                                                                picked.remove(&item.store_identifier);
                                                            }
                                                        }
                                                    });
                                                })
                                            />
                                        </th>
                                        <th>"Product"</th>
                                        <th>"Type"</th>
                                        <th>"Duration"</th>
                                        <th>{if priced { "Price" } else { "Group" }}</th>
                                        <th>"Status"</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {shown.iter().map(|item| {
                                        let off = !item.importable || item.in_catalog;
                                        let on = chosen.contains(&item.store_identifier);
                                        let identifier = item.store_identifier.clone();
                                        let identifier_for_label = identifier.clone();
                                        let identifier_for_click = identifier.clone();
                                        let in_catalog = item.in_catalog;
                                        let duration = item.type_duration();
                                        view! {
                                            <tr class=format!("row{}", if off { " imp-off" } else { "" }) aria-disabled=off.then_some("true") on:click={
                                                move |_| {
                                                    if !off {
                                                        picked.update(|picked| {
                                                            if picked.contains(&identifier_for_click) {
                                                                picked.remove(&identifier_for_click);
                                                            } else {
                                                                picked.insert(identifier_for_click.clone());
                                                            }
                                                        });
                                                    }
                                                }
                                            }>
                                                <td class="imp-c">
                                                    <ImportCheck
                                                        checked=Signal::derive(move || on || in_catalog)
                                                        disabled=off
                                                        label=format!("Select {identifier_for_label}")
                                                        on_change=Callback::new(move |value: bool| {
                                                            picked.update(|picked| {
                                                                if value {
                                                                    picked.insert(identifier.clone());
                                                                } else {
                                                                    picked.remove(&identifier);
                                                                }
                                                            });
                                                        })
                                                    />
                                                </td>
                                                <td>
                                                    <span class="cat-cell">
                                                        <span class="cat-t">{item.display_name.clone().unwrap_or_else(|| item.store_identifier.clone())}</span>
                                                        {item.display_name.as_ref().map(|_| view! { <span class="cat-s">{item.store_identifier.clone()}</span> })}
                                                        <span class="imp-meta">
                                                            {import_product_type(&item.kind)}
                                                            {item.duration.as_deref().filter(|_| item.kind == "subscription").map(|duration| format!(" · {}", duration_label(Some(duration))))}
                                                            {priced.then_some(item.price.clone()).flatten().map(|price| format!(" · {}", price_label(price.amount_micros, &price.currency)))}
                                                        </span>
                                                        {item.note.as_ref().map(|note| view! { <span class="imp-note">{note.clone()}</span> })}
                                                    </span>
                                                </td>
                                                <td>{import_product_type(&item.kind)}</td>
                                                <td class="num">{duration}</td>
                                                <td>
                                                    {if priced {
                                                        view! { <span class="mono">{item.price.as_ref().map(|price| price_label(price.amount_micros, &price.currency)).unwrap_or_else(|| "—".to_string())}</span> }.into_any()
                                                    } else {
                                                        match item.group.as_ref().and_then(|group| group.name.clone()) {
                                                            Some(name) => view! { <>{name}</> }.into_any(),
                                                            None => view! { <span class="subtle">"—"</span> }.into_any(),
                                                        }
                                                    }}
                                                </td>
                                                <td>
                                                    {if item.in_catalog {
                                                        view! { <Tag tone="up">"In catalog"</Tag> }.into_any()
                                                    } else if !item.importable {
                                                        view! { <Tag>"Not importable"</Tag> }.into_any()
                                                    } else {
                                                        view! { <span class="imp-state">{item.store_state.clone().map(|state| state.replace('_', " ").to_lowercase()).unwrap_or_else(|| "—".to_string())}</span> }.into_any()
                                                    }}
                                                </td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                    {shown.is_empty().then(|| view! {
                                        <tr><td colspan="6" class="cat-note" style="padding: 16px">"No store products match your search."</td></tr>
                                    })}
                                </tbody>
                            </table>
                        </div>
                        <fieldset class="imp-ents">
                            <legend>"Attach to entitlements "<span class="subtle">"(optional)"</span></legend>
                            {match entitlements {
                                None => view! { <span class="cat-note">"Loading entitlements…"</span> }.into_any(),
                                Some(list) if list.is_empty() => view! {
                                    <span class="cat-note">
                                        "No entitlements yet. "
                                        <a class="cat-lnk" href=format!("/projects/{project_for_entitlements}/product-catalog/entitlements") on:click=move |_| close.run(())>"Create one"</a>
                                        " to unlock access with these products."
                                    </span>
                                }.into_any(),
                                Some(list) => view! {
                                    <div class="imp-entlist">
                                        {list.into_iter().map(|entitlement| {
                                            let id = entitlement.id.clone();
                                            let checked = ent_ids.get().contains(&id);
                                            view! {
                                                <ImportCheckLabel
                                                    checked=checked
                                                    label=entitlement.lookup_key.clone()
                                                    hint=format!("{}{}", entitlement.display_name, if entitlement.state == "inactive" { " · archived" } else { "" })
                                                    on_change=Callback::new(move |value: bool| {
                                                        ent_ids.update(|ids| {
                                                            if value { ids.insert(id.clone()); } else { ids.remove(&id); }
                                                        });
                                                    })
                                                />
                                            }
                                        }).collect_view()}
                                    </div>
                                }.into_any(),
                            }}
                        </fieldset>
                    </>
                }
                .into_any()
            }
        } else {
            ().into_any()
        };
        view! {
            <>
                {(app_id.is_none() && choices.len() > 1).then(|| {
                    let hint = current.as_ref().and_then(|app| import_credential(&app.kind).map(|credential| format!("Products are read with the app's stored {credential}. Nothing is changed in the store.")));
                    view! {
                        <Field label="App" html_for="imp-app" hint=hint.unwrap_or_default()>
                            <select id="imp-app" class="select" prop:value=move || app.get() on:change=move |event| app.set(event_target_value(&event))>
                                {choices_for_select.iter().map(|app| view! {
                                    <option value=app.id.clone()>{app.name.clone()}" ("{fmt::store_label(&app.kind)}")"</option>
                                }).collect_view()}
                            </select>
                        </Field>
                    }
                })}
                {body}
                {error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
            </>
        }
        .into_any()
    };
    view! {
        <Dialog title=title footer=footer on_close=on_close>
            <div class="imp">{body}</div>
        </Dialog>
    }
}

impl StoreProductListing {
    fn type_duration(&self) -> String {
        if self.kind == "subscription" {
            duration_label(self.duration.as_deref())
        } else {
            "—".to_string()
        }
    }
}

/// The checkbox of the import table (`SelectBox` in `ImportProducts.tsx`).
#[component]
fn ImportCheck(
    checked: Signal<bool>,
    #[prop(optional)] indeterminate: Option<Signal<bool>>,
    disabled: bool,
    label: String,
    on_change: Callback<bool>,
) -> impl IntoView {
    let node = NodeRef::<leptos::html::Input>::new();
    Effect::new(move |_| {
        if let Some(input) = node.get() {
            let some = indeterminate.map(|value| value.get()).unwrap_or(false);
            input.set_indeterminate(some && !checked.get());
        }
    });
    view! {
        <label class=format!("check imp-box{}", if disabled { " off" } else { "" }) on:click=move |event| event.stop_propagation()>
            <input node_ref=node type="checkbox" prop:checked=move || checked.get() disabled=disabled aria-label=label on:change=move |event| on_change.run(event_target_checked(&event)) />
        </label>
    }
}

/// `Check` in `components/ui.tsx` with the entitlement list's label and hint.
#[component]
fn ImportCheckLabel(
    checked: bool,
    label: String,
    hint: String,
    on_change: Callback<bool>,
) -> impl IntoView {
    view! {
        <label class="check">
            <input type="checkbox" prop:checked=checked on:change=move |event| on_change.run(event_target_checked(&event)) />
            <span><b>{label}</b><small>{hint}</small></span>
        </label>
    }
}

/// `storeIdHelp` in `catalog/lib.ts`.
pub fn store_id_help(kind: &str) -> (String, String) {
    match kind {
        "app_store" | "mac_app_store" => ("com.example.pro.monthly".into(), "The product ID from App Store Connect. A monthly billing plan with a 12-month commitment (iOS 26.4): productId:monthly.".into()),
        "play_store" => ("pro_monthly:monthly-base".into(), "Subscriptions: productId:basePlanId. One-time products: the SKU.".into()),
        "amazon" => ("com.example.pro.monthly".into(), "The term SKU for subscriptions, the SKU for one-time products.".into()),
        "stripe" | "rc_billing" => ("prod_1234".into(), "The Stripe product ID, starting with prod_.".into()),
        "paddle" => ("pri_01h…".into(), "The Paddle price ID, starting with pri_. Each price is its own product.".into()),
        "roku" => ("monthly_sub".into(), "The product code from the Roku developer dashboard.".into()),
        "galaxy" => ("premium_monthly".into(), "The item ID from Samsung Seller Portal.".into()),
        "test_store" => ("pro_monthly".into(), "Any identifier. Test Store purchases need no store setup.".into()),
        _ => ("pro_monthly".into(), "The product identifier in the store.".into()),
    }
}

/// `parseMicros` in `catalog/lib.ts`: "2.99" -> 2_990_000, an empty field -> None.
pub fn parse_micros(amount: &str) -> Result<Option<f64>, String> {
    let mut text = amount.trim().to_string();
    if let Some((whole, fraction)) = text.split_once(',') {
        if !whole.is_empty()
            && fraction.len() <= 2
            && fraction.chars().all(|ch| ch.is_ascii_digit())
            && whole.chars().all(|ch| ch.is_ascii_digit())
        {
            text = format!("{whole}.{fraction}");
        }
    }
    if text.is_empty() {
        return Ok(None);
    }
    let value = text
        .parse::<f64>()
        .map_err(|_| "Enter an amount such as 9.99, with a dot for decimals.".to_string())?;
    if value < 0.0 {
        return Err("A price cannot be negative.".to_string());
    }
    Ok(Some((value * 1_000_000.0).round()))
}

/// `testStorePrice`: the form's amount and currency, or the message and whether the currency is wrong.
pub fn test_store_price(
    amount: &str,
    currency: &str,
    required: bool,
) -> Result<Option<(f64, String)>, (String, bool)> {
    let micros = match parse_micros(amount) {
        Ok(value) => value,
        Err(message) => return Err((message, false)),
    };
    let Some(micros) = micros else {
        return if required {
            Err((
                "Enter the price, such as 9.99. Test purchases record it as revenue.".to_string(),
                false,
            ))
        } else {
            Ok(None)
        };
    };
    if required && micros == 0.0 {
        return Err(("Enter a price above 0, such as 9.99.".to_string(), false));
    }
    if micros > 1e15 {
        return Err((
            "Enter an amount of 1,000,000,000 or less.".to_string(),
            false,
        ));
    }
    let code = currency.trim().to_uppercase();
    if code.len() != 3 || !code.chars().all(|ch| ch.is_ascii_uppercase()) {
        return Err((
            "Enter a three-letter currency code such as USD or EUR.".to_string(),
            true,
        ));
    }
    Ok(Some((micros, code)))
}

const PRODUCT_TYPES: [(&str, &str, &str); 3] = [
    (
        "subscription",
        "Subscription",
        "Renews automatically every period.",
    ),
    (
        "consumable",
        "Consumable",
        "Bought again and again, e.g. coins.",
    ),
    (
        "non_consumable",
        "Non-consumable",
        "Bought once, owned forever, e.g. lifetime access.",
    ),
];

const DURATIONS: [(&str, &str); 6] = [
    ("P1W", "Weekly"),
    ("P1M", "Monthly"),
    ("P2M", "2 months"),
    ("P3M", "3 months"),
    ("P6M", "6 months"),
    ("P1Y", "Yearly"),
];

fn is_iso_period(value: &str) -> bool {
    let Some(rest) = value.strip_prefix('P') else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    let mut digits = 0;
    for ch in rest.chars() {
        if ch.is_ascii_digit() {
            digits += 1;
        } else if matches!(ch, 'Y' | 'M' | 'W' | 'D') && digits > 0 {
            digits = 0;
        } else {
            return false;
        }
    }
    digits == 0
}

fn field_error_view(
    errors: RwSignal<std::collections::HashMap<String, String>>,
    keys: &'static [&'static str],
) -> AnyView {
    view! {
        {move || {
            keys.iter().find_map(|key| errors.get().get(*key).cloned()).map(|message| {
                view! { <span class="err" role="alert">{message}</span> }
            })
        }}
    }
    .into_any()
}

/// New product: opened from the Products page, the offering editor and an entitlement (`NewProductDialog`).
#[component]
pub fn NewProductDialog(
    project_id: String,
    apps: Vec<App>,
    #[prop(optional)] app_id: Option<String>,
    on_close: Callback<()>,
    #[prop(optional)] on_created: Option<Callback<Product>>,
) -> impl IntoView {
    let initial_app = app_id
        .clone()
        .or_else(|| apps.first().map(|app| app.id.clone()))
        .unwrap_or_default();
    let form_app = RwSignal::new(initial_app);
    let store_identifier = RwSignal::new(String::new());
    let kind = RwSignal::new("subscription".to_string());
    let duration = RwSignal::new("P1M".to_string());
    let custom = RwSignal::new(false);
    let display_name = RwSignal::new(String::new());
    let price = RwSignal::new(String::new());
    let currency = RwSignal::new("USD".to_string());
    let errors = RwSignal::new(std::collections::HashMap::<String, String>::new());
    let form_error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let project = project_id.clone();
    let apps_for_form = apps.clone();
    let save = Callback::new(move |()| {
        if busy.get_untracked() {
            return;
        }
        let mut problems = std::collections::HashMap::new();
        let chosen_app = apps_for_form
            .iter()
            .find(|app| app.id == form_app.get_untracked())
            .cloned();
        let identifier = store_identifier.get_untracked().trim().to_string();
        if form_app.get_untracked().is_empty() {
            problems.insert(
                "app_id".to_string(),
                "Choose the app this product is sold in.".to_string(),
            );
        }
        if identifier.is_empty() {
            problems.insert(
                "store_identifier".to_string(),
                "Enter the product's identifier in the store.".to_string(),
            );
        } else if identifier.chars().any(char::is_whitespace) {
            problems.insert(
                "store_identifier".to_string(),
                "Store identifiers cannot contain spaces.".to_string(),
            );
        }
        let kind_value = kind.get_untracked();
        let duration_value = duration.get_untracked();
        if kind_value == "subscription" && !is_iso_period(&duration_value) {
            problems.insert(
                "duration".to_string(),
                "Enter an ISO 8601 period such as P1M, P1Y or P3D.".to_string(),
            );
        }
        let is_test_store = chosen_app
            .as_ref()
            .map(|app| app.kind == "test_store")
            .unwrap_or(false);
        let mut test_price = None;
        if is_test_store {
            match test_store_price(&price.get_untracked(), &currency.get_untracked(), true) {
                Ok(value) => test_price = value,
                Err((message, currency_error)) => {
                    problems.insert(
                        if currency_error {
                            "test_store_currency".to_string()
                        } else {
                            "test_store_price".to_string()
                        },
                        message,
                    );
                }
            }
        }
        errors.set(problems.clone());
        if !problems.is_empty() {
            return;
        }
        busy.set(true);
        form_error.set(None);
        let project = project.clone();
        let app = form_app.get_untracked();
        let display = display_name.get_untracked().trim().to_string();
        spawn_local(async move {
            let mut body = serde_json::json!({
                "app_id": app,
                "store_identifier": identifier,
                "type": kind_value,
                "display_name": if display.is_empty() { serde_json::Value::Null } else { serde_json::json!(display) },
            });
            if kind_value == "subscription" {
                body["subscription"] = serde_json::json!({ "duration": duration_value });
            }
            if let Some((amount, code)) = test_price {
                body["test_store_price"] =
                    serde_json::json!({ "amount_micros": amount, "currency": code });
            }
            match api::post::<Product, _>(&format!("{}/products", v2(&project)), &body).await {
                Ok(product) => {
                    if let Some(on_created) = on_created {
                        on_created.run(product);
                    }
                    on_close.run(());
                }
                Err(failure) => {
                    let param = failure
                        .body
                        .get("param")
                        .and_then(|value| value.as_str())
                        .map(str::to_string);
                    if failure.status == 409 {
                        errors.update(|errors| {
                            errors.insert(
                                "store_identifier".to_string(),
                                format!(
                                    "{} already has a product with this identifier.",
                                    chosen_app
                                        .as_ref()
                                        .map(|app| app.name.clone())
                                        .unwrap_or_else(|| "This app".to_string())
                                ),
                            );
                        });
                    } else if param.as_deref() == Some("subscription.duration")
                        || param.as_deref() == Some("subscription")
                    {
                        errors.update(|errors| {
                            errors.insert("duration".to_string(), failure.message.clone());
                        });
                    } else if let Some(param) = param {
                        if param.starts_with("test_store_price") {
                            errors.update(|errors| {
                                errors.insert(
                                    if param == "test_store_price.currency" {
                                        "test_store_currency".to_string()
                                    } else {
                                        "test_store_price".to_string()
                                    },
                                    failure.message.clone(),
                                );
                            });
                        } else if ["app_id", "store_identifier", "display_name", "type"]
                            .contains(&param.as_str())
                        {
                            errors.update(|errors| {
                                errors.insert(param.clone(), failure.message.clone());
                            });
                        } else {
                            form_error.set(Some(failure.message.clone()));
                        }
                    } else {
                        form_error.set(Some(failure.message.clone()));
                    }
                    busy.set(false);
                }
            }
        });
    });
    let close = on_close;
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        <button type="submit" form="new-product" class="btn btn-dark" disabled=move || busy.get()>{move || if busy.get() { "Creating…" } else { "Create product" }}</button>
    }.into_any();
    let apps_for_select = apps.clone();
    let apps_for_fields = apps.clone();
    let disabled_app = app_id.is_some();
    view! {
        <Dialog title="New product".to_string() footer=footer on_close=on_close>
            <form id="new-product" on:submit=move |event: web_sys::SubmitEvent| { event.prevent_default(); save.run(()); } novalidate style="display: flex; flex-direction: column; gap: 14px">
                <Field label="App" html_for="np-app" error_view=field_error_view(errors, &["app_id"])>
                    <select id="np-app" class="select" prop:value=move || form_app.get() disabled=disabled_app on:change=move |event| form_app.set(event_target_value(&event))>
                        {apps_for_select.iter().map(|app| view! {
                            <option value=app.id.clone()>{app.name.clone()}" ("{fmt::store_label(&app.kind)}")"</option>
                        }).collect_view()}
                    </select>
                </Field>
                {move || {
                    let app = apps_for_fields.iter().find(|app| app.id == form_app.get()).cloned();
                    let (placeholder, hint) = store_id_help(app.as_ref().map(|app| app.kind.as_str()).unwrap_or_default());
                    let is_test_store = app.as_ref().map(|app| app.kind == "test_store").unwrap_or(false);
                    let note = match app.as_ref().map(|app| app.kind.as_str()) {
                        Some("app_store") | Some("mac_app_store") => Some("App Store Connect"),
                        Some("play_store") => Some("Google Play"),
                        Some("stripe") => Some("Stripe"),
                        Some("paddle") => Some("Paddle"),
                        Some("galaxy") => Some("Samsung Seller Portal"),
                        _ => None,
                    };
                    view! {
                        <>
                            <Field label="Store identifier" html_for="np-sid" error_view=field_error_view(errors, &["store_identifier"]) hint=format!("{hint} It cannot be changed later.")>
                                <input id="np-sid" class="input mono" autofocus=true autocomplete="off" spellcheck="false" placeholder=placeholder prop:value=move || store_identifier.get() on:input=move |event| store_identifier.set(event_target_value(&event)) />
                            </Field>
                            <div class="field">
                                <span class="cat-flabel" id="ptype-l">"Type"</span>
                                <div class="cat-radios" role="radiogroup" aria-labelledby="ptype-l">
                                    {PRODUCT_TYPES.iter().map(|(value, label, help)| {
                                        let value = value.to_string();
                                        let checked_value = value.clone();
                                        view! {
                                            <label><input type="radio" name="ptype" value=value.clone() prop:checked=move || kind.get() == value on:change=move |_| kind.set(checked_value.clone()) />{*label}<span>{*help}</span></label>
                                        }
                                    }).collect_view()}
                                </div>
                            </div>
                            {move || (kind.get() == "subscription").then(|| {
                                let custom_now = custom.get();
                                view! {
                                    <div class="field">
                                        <label for="np-dur">"Duration"</label>
                                        <div class="cat-row2">
                                            <select id="np-dur" class="select" prop:value=move || if custom.get() { "custom".to_string() } else { duration.get() } on:change=move |event| {
                                                let value = event_target_value(&event);
                                                if value == "custom" {
                                                    custom.set(true);
                                                    duration.set(String::new());
                                                } else {
                                                    custom.set(false);
                                                    duration.set(value);
                                                }
                                            }>
                                                {DURATIONS.iter().map(|(value, label)| view! {
                                                    <option value=*value>{format!("{} ({})", label, value)}</option>
                                                }).collect_view()}
                                                <option value="custom">"Custom…"</option>
                                            </select>
                                            {custom_now.then(|| view! {
                                                <input class="input mono" aria-label="Custom ISO 8601 duration" placeholder="P3D" prop:value=move || duration.get() on:input=move |event| duration.set(event_target_value(&event).to_uppercase().trim().to_string()) />
                                            })}
                                        </div>
                                        <span class="hint">
                                            {if custom_now {
                                                format!("An ISO 8601 period, e.g. P3D (3 days) or P2W (2 weeks). {}", if !duration.get().is_empty() && is_iso_period(&duration.get()) { format!("Reads as {}.", duration_label(Some(&duration.get()))) } else { String::new() })
                                            } else {
                                                "How often the subscription renews.".to_string()
                                            }}
                                        </span>
                                        {errors.get().get("duration").map(|message| view! { <span class="err" role="alert">{message.clone()}</span> })}
                                    </div>
                                }
                            })}
                            {is_test_store.then(|| view! {
                                <Field label="Price" html_for="np-price-amount" error_view=field_error_view(errors, &["test_store_price", "test_store_currency"]) hint="What the SDK shows for this Test Store product. Test purchases record it as revenue.">
                                    <div class="cat-price">
                                        <input id="np-price-amount" class="input mono" aria-label="Price amount" inputmode="decimal" autocomplete="off" placeholder="9.99" prop:value=move || price.get() on:input=move |event| price.set(event_target_value(&event)) />
                                        <input class="input mono" aria-label="Currency" list="np-currencies" maxlength="3" autocomplete="off" spellcheck="false" placeholder="USD" prop:value=move || currency.get() on:input=move |event| currency.set(event_target_value(&event).to_uppercase().trim().to_string()) />
                                        <datalist id="np-currencies">{COMMON_CURRENCIES.iter().map(|code| view! { <option value=*code></option> }).collect_view()}</datalist>
                                    </div>
                                </Field>
                            })}
                            <Field label="Display name" html_for="np-name" error_view=field_error_view(errors, &["display_name"]) hint="Optional. Shown in the dashboard instead of the store identifier.">
                                <input id="np-name" class="input" placeholder="e.g. Pro monthly" prop:value=move || display_name.get() on:input=move |event| display_name.set(event_target_value(&event)) />
                            </Field>
                            {form_error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                            {note.map(|store| view! {
                                <p class="cat-note" style="margin: 0"><Icon name="docs" />"Already set up in "{store}"? Use Import products on the Products page to bring products over with their type and duration."</p>
                            })}
                        </>
                    }.into_any()
                }}
            </form>
        </Dialog>
    }
}

pub const COMMON_CURRENCIES: [&str; 20] = [
    "USD", "EUR", "GBP", "JPY", "CAD", "AUD", "CHF", "CNY", "INR", "BRL", "MXN", "KRW", "SEK",
    "NOK", "DKK", "PLN", "TRY", "SGD", "HKD", "NZD",
];

const AI_COPY: [(&str, &str, &str, &str, [&str; 3]); 2] = [
    (
        "product",
        "Create products with AI",
        "What do you sell?",
        "Draft products for this project and create them after I approve:",
        [
            "Pro: $9.99 monthly and $59.99 yearly on iOS and Android",
            "A $99.99 lifetime unlock on the Test Store",
            "Premium $4.99 weekly with a 3-day trial, attached to premium",
        ],
    ),
    (
        "offering",
        "Create an offering with AI",
        "What should the offering show?",
        "Draft an offering for this project and create it after I approve:",
        [
            "An offering called default with every Pro plan, and make it current",
            "An offering called sale with the yearly plan only",
            "An offering called onboarding with monthly and lifetime",
        ],
    ),
];

/// "Create with AI": a FullRevenue AI conversation opens with the request (`CreateWithAi.tsx`).
#[component]
pub fn CreateWithAiDialog(
    project_id: String,
    what: &'static str,
    apps: Vec<App>,
    on_close: Callback<()>,
) -> impl IntoView {
    let copy = AI_COPY
        .iter()
        .find(|entry| entry.0 == what)
        .copied()
        .unwrap_or(AI_COPY[0]);
    let text = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let navigate = use_navigate();
    let project = project_id.clone();
    let go = Callback::new(move |()| {
        if busy.get_untracked() {
            return;
        }
        let value = text.get_untracked().trim().to_string();
        if value.is_empty() {
            error.set(Some(format!(
                "Describe the {} to create, such as \"{}\".",
                if what == "product" {
                    "products"
                } else {
                    "offering"
                },
                copy.4[0]
            )));
            return;
        }
        busy.set(true);
        error.set(None);
        let project = project.clone();
        let navigate = navigate.clone();
        spawn_local(async move {
            let body = serde_json::json!({
                "title": if what == "product" { "New products" } else { "New offering" },
            });
            match api::post::<crate::pages::ai_lib::Conversation, _>(
                &format!("/v2/projects/{project}/ai/conversations"),
                &body,
            )
            .await
            {
                Ok(conversation) => {
                    let pending_text = format!("{} {}", copy.3, value);
                    let project_for_chat = project.clone();
                    let conversation_for_chat = conversation.id.clone();
                    spawn_local(async move {
                        let _ = send_chat_once(
                            &project_for_chat,
                            &conversation_for_chat,
                            &pending_text,
                        )
                        .await;
                    });
                    navigate(
                        &format!("/projects/{project}/ai/{}", conversation.id),
                        NavigateOptions::default(),
                    );
                }
                Err(failure) => {
                    error.set(Some(failure.message));
                    busy.set(false);
                }
            }
        });
    });
    let close = on_close;
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| close.run(())>"Cancel"</button>
        <button type="submit" form="cwa-form" class="btn btn-dark" disabled=move || busy.get()>
            <Icon name="spark" />
            {move || if busy.get() { "Opening…" } else { "Draft with FullRevenue AI" }}
        </button>
    }
    .into_any();
    let app_names = apps
        .iter()
        .map(|app| app.name.clone())
        .collect::<Vec<_>>()
        .join(", ");
    let hint = if what == "product" {
        format!(
            "Apps in this project: {}.",
            if app_names.is_empty() {
                "none yet".to_string()
            } else {
                app_names
            }
        )
    } else {
        "Name the offering and the plans its packages should hold.".to_string()
    };
    let placeholder = if what == "product" {
        "A monthly and a yearly Pro subscription on iOS and Android, $9.99 and $59.99, attached to pro"
    } else {
        "An offering called default with the monthly and yearly Pro plans, and make it current"
    };
    let text_error_view = view! {
        {move || error.get().map(|message| view! { <span class="err" role="alert">{message}</span> })}
    }
    .into_any();
    view! {
        <Dialog title=copy.1.to_string() footer=footer on_close=on_close>
            <form id="cwa-form" class="cwa" novalidate on:submit=move |event: web_sys::SubmitEvent| { event.prevent_default(); go.run(()); }>
                <p class="cat-lead">
                    "FullRevenue AI reads your apps"
                    {(what != "product").then_some(" and products")}
                    ", drafts "
                    {if what == "product" { "the products" } else { "the offering with its packages" }}
                    ", and shows you everything it will create. Nothing changes until you approve."
                </p>
                <Field label=copy.2.to_string() html_for="cwa-text" hint=hint error_view=text_error_view>
                    <textarea id="cwa-text" class="input cwa-text" rows="4" autofocus=true placeholder=placeholder aria-invalid=move || error.get().is_some().to_string() prop:value=move || text.get() on:input=move |event| { text.set(event_target_value(&event)); error.set(None); } on:keydown=move |event: web_sys::KeyboardEvent| {
                        if event.key() == "Enter" && (event.meta_key() || event.ctrl_key()) {
                            event.prevent_default();
                            go.run(());
                        }
                    }></textarea>
                </Field>
                <div class="cwa-ex" aria-label="Examples">
                    {copy.4.into_iter().map(|example| view! {
                        <button type="button" class="cwa-chip" on:click=move |_| { text.set(example.to_string()); error.set(None); }>{example}</button>
                    }).collect_view()}
                </div>
            </form>
        </Dialog>
    }
}
/// "New product" / "New offering": Create from scratch, or Create with AI.
#[component]
pub fn NewMenu(
    project_id: String,
    what: &'static str,
    #[prop(default = "dark")] variant: &'static str,
    on_scratch: Callback<()>,
    on_ai: Callback<()>,
) -> impl IntoView {
    let project = project_id.clone();
    let status = RwSignal::new(None::<AiStatus>);
    Effect::new(move |_| {
        let path = project.clone();
        spawn_local(async move {
            if let Ok(answer) = api::get::<AiStatus>(&format!("/v2/projects/{path}/ai")).await {
                status.set(Some(answer));
            }
        });
    });
    let label = format!("New {what}");
    let text = format!("New {what}");
    view! {
        {move || {
            let blocked = match status.get() {
                None => Some("Loading…".to_string()),
                Some(answer) if !answer.configured => {
                    Some("FullRevenue AI is off on this server".to_string())
                }
                Some(answer) if !answer.available => Some(
                    answer
                        .reason
                        .clone()
                        .unwrap_or_else(|| "FullRevenue AI is off in this project".to_string()),
                ),
                Some(answer) if !answer.can_write => Some(
                    answer
                        .reason
                        .clone()
                        .unwrap_or_else(|| "FullRevenue AI is read only here".to_string()),
                ),
                Some(_) => None,
            };
            let items = vec![
                MenuItem::action("Create from scratch", "plus", on_scratch),
                MenuItem {
                    disabled: blocked.is_some(),
                    hint_text: blocked,
                    ..MenuItem::action("Create with AI", "spark", on_ai)
                },
            ];
            view! { <Menu label=label.clone() text=text.clone() variant=variant items=items /> }
        }}
    }
}

/// Posts one user message to a conversation, like `send_chat` in `ai.rs`; the answer streams in.
async fn send_chat_once(project: &str, conversation: &str, text: &str) -> Result<(), String> {
    let id = format!("msg{}", js_sys::Date::now() as i64);
    let body = serde_json::json!({
        "trigger": "submit-message",
        "messageId": id,
        "message": { "id": id, "role": "user", "parts": [{ "type": "text", "text": text }] },
    });
    let request = gloo_net::http::Request::post(&format!(
        "/v2/projects/{project}/ai/conversations/{conversation}/chat"
    ))
    .credentials(web_sys::RequestCredentials::SameOrigin)
    .header("content-type", "application/json")
    .body(body.to_string())
    .map_err(|error| error.to_string())?;
    let response = request.send().await.map_err(|error| error.to_string())?;
    if (200..300).contains(&response.status()) {
        Ok(())
    } else {
        Err(response.status_text())
    }
}
pub fn product_name(product: &Product) -> String {
    product
        .display_name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| product.store_identifier.clone())
}

/// `ProductCell` in `catalog/parts.tsx`: the display name over the store identifier.
#[component]
pub fn ProductCell(product: Product, #[prop(optional)] to: Option<String>) -> impl IntoView {
    let name = product
        .display_name
        .clone()
        .filter(|name| *name != product.store_identifier && !name.is_empty());
    let main = name
        .clone()
        .unwrap_or_else(|| product.store_identifier.clone());
    let class = if to.is_some() {
        "cat-lnk cat-t"
    } else {
        "cat-t"
    };
    let main_view = match to {
        Some(to) => view! { <a class=class href=to>{main}</a> }.into_any(),
        None => view! { <span class=class>{main}</span> }.into_any(),
    };
    view! {
        <span class="cat-cell">
            {main_view}
            {name.map(|_| view! { <span class="cat-s">{product.store_identifier.clone()}</span> })}
        </span>
    }
}

pub fn package_label(key: &str) -> &'static str {
    match key {
        "$rc_monthly" => "Monthly",
        "$rc_annual" => "Annual",
        "$rc_six_month" => "Six Months",
        "$rc_three_month" => "Three Months",
        "$rc_two_month" => "Two Months",
        "$rc_weekly" => "Weekly",
        "$rc_lifetime" => "Lifetime",
        _ => "Custom",
    }
}

/// `metadataText`: the pretty JSON of an offering's metadata, or "" when there is none.
pub fn metadata_text(metadata: Option<&serde_json::Value>) -> String {
    match metadata {
        Some(value)
            if value
                .as_object()
                .map(|object| !object.is_empty())
                .unwrap_or(false) =>
        {
            serde_json::to_string_pretty(value).unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// `parseMetadata`: an empty text means no metadata; otherwise a JSON object.
pub fn parse_metadata(text: &str) -> Result<serde_json::Value, String> {
    if text.trim().is_empty() {
        return Ok(serde_json::Value::Null);
    }
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("Invalid JSON: {error}"))?;
    if !value.is_object() {
        return Err(
            "Metadata must be a JSON object, for example {\"color\": \"gold\"}.".to_string(),
        );
    }
    Ok(value)
}

/// `MetadataEditor` in `OfferingEditor.tsx`: the JSON textarea with Format and live validation.
#[component]
pub fn MetadataEditor(
    id: String,
    value: Signal<String>,
    error: Signal<Option<String>>,
    on_change: Callback<String>,
) -> impl IntoView {
    let shown = move || error.get().or_else(|| parse_metadata(&value.get()).err());
    let format = move |_| {
        if let Ok(parsed) = parse_metadata(&value.get_untracked()) {
            if !parsed.is_null() {
                if let Ok(text) = serde_json::to_string_pretty(&parsed) {
                    on_change.run(text);
                }
            }
        }
    };
    view! {
        <div class="field">
            <div class="cat-jsonbar">
                <label for=id.clone()>"Metadata (JSON)"</label>
                <span style="display: flex; gap: 8px; align-items: center">
                    <span class="cat-note" aria-live="polite">
                        {move || match shown() {
                            Some(_) => ().into_any(),
                            None if !value.get().trim().is_empty() => view! { <span class="up">"Valid JSON object"</span> }.into_any(),
                            None => view! { "No metadata" }.into_any(),
                        }}
                    </span>
                    <button type="button" class="btn btn-line" disabled=move || parse_metadata(&value.get()).is_err() || value.get().trim().is_empty() on:click=format>"Format"</button>
                </span>
            </div>
            <textarea
                id=id.clone()
                class=move || if shown().is_some() { "textarea cat-json cat-bad" } else { "textarea cat-json" }
                spellcheck="false"
                placeholder="{\n  \"paywall_title\": \"Go Pro\",\n  \"highlight_package\": \"$rc_annual\"\n}"
                prop:value=move || value.get()
                on:input=move |event| on_change.run(event_target_value(&event))
                aria-invalid=move || shown().is_some().to_string()
                aria-describedby=format!("{id}-help")
            ></textarea>
            <span class="hint" id=format!("{id}-help")>"Free-form data your app reads from the offering, e.g. paywall copy or which package to highlight. The SDK exposes it as "<code>"offering.metadata"</code>"."</span>
            {move || shown().map(|message| view! { <span class="err" role="alert">{message}</span> })}
        </div>
    }
}
