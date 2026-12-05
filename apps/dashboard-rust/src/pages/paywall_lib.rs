//! Shared data for the paywall pages, ported from `apps/dashboard/src/pages/paywalls/lib.ts`:
//! the API shapes of a paywall, its offering and the catalog packages/products the preview reads,
//! the list query (`GET …/paywalls` then one `GET …/paywalls/{id}?expand=components&expand=offering`
//! each to tell "published" from "published, with changes"), and the status label.

use serde::Deserialize;

use crate::api::{self, ApiError};
use crate::pages::catalog::{list_all, v2, Page};

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Paywall {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub offering_id: Option<String>,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub published_at: Option<f64>,
    #[serde(default)]
    pub offering: Option<Offering>,
    #[serde(default)]
    pub components: Option<Components>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Components {
    /// A draft version exists when the paywall has changes that are not published.
    #[serde(default)]
    draft: Option<serde_json::Value>,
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
    pub state: String,
    #[serde(default)]
    pub packages: Option<PackagePage>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PackagePage {
    #[serde(default)]
    pub items: Vec<Package>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Package {
    #[serde(default)]
    pub lookup_key: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub position: f64,
    #[serde(default)]
    pub products: Option<ProductPage>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProductPage {
    #[serde(default)]
    pub items: Vec<PackageProduct>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PackageProduct {
    #[serde(default)]
    pub product: ProductRef,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProductRef {
    #[serde(default)]
    pub id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CatalogProduct {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub indicative_price: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct AiStatus {
    #[serde(default)]
    pub available: bool,
}

/// React's `status(p)`: published with a draft is gold, published is up, else muted.
pub fn status(paywall: &Paywall) -> (&'static str, &'static str) {
    if paywall.published_at.is_some() {
        if paywall
            .components
            .as_ref()
            .and_then(|components| components.draft.as_ref())
            .is_some()
        {
            ("Published, with changes", "gold")
        } else {
            ("Published", "up")
        }
    } else {
        ("Not published", "muted")
    }
}

/// `usePaywalls`: the list, then every paywall's components and offering (the list has neither).
pub async fn paywalls(project_id: &str) -> Result<Vec<Paywall>, ApiError> {
    let base = v2(project_id);
    let page: Page<Paywall> =
        api::get(&format!("{base}/paywalls?limit=100&expand=items.offering")).await?;
    let mut out = Vec::with_capacity(page.items.len());
    for paywall in page.items {
        let detail: Paywall = api::get(&format!(
            "{base}/paywalls/{}?expand=components&expand=offering",
            paywall.id
        ))
        .await?;
        out.push(detail);
    }
    Ok(out)
}

/// Active offerings with their packages and products (`useOfferingsWithPackages`).
pub async fn active_offerings(project_id: &str) -> Result<Vec<Offering>, ApiError> {
    let all: Vec<Offering> = list_all(&format!(
        "{}/offerings?expand=items.package.product",
        v2(project_id)
    ))
    .await?;
    Ok(all
        .into_iter()
        .filter(|offering| offering.state != "inactive")
        .collect())
}

pub async fn products(project_id: &str) -> Result<Vec<CatalogProduct>, ApiError> {
    list_all(&format!(
        "{}/products?expand=items.indicative_price&expand=items.store_details",
        v2(project_id)
    ))
    .await
}

pub async fn ai(project_id: &str) -> Result<AiStatus, ApiError> {
    api::get(&format!("{}/paywalls/ai", v2(project_id))).await
}

/// The offerings that do not have a paywall yet (`free` in `Paywalls.tsx` and `Gallery.tsx`).
pub fn free_offerings(offerings: &[Offering], paywalls: &[Paywall]) -> Vec<Offering> {
    offerings
        .iter()
        .filter(|offering| {
            !paywalls
                .iter()
                .any(|paywall| paywall.offering_id.as_deref() == Some(offering.id.as_str()))
        })
        .cloned()
        .collect()
}

/// `usePreviewProducts(...).anyReal`: whether a package's chosen product has a Test Store price.
pub fn any_real_price(offering: &Offering, products: &[CatalogProduct]) -> bool {
    let packages = offering
        .packages
        .as_ref()
        .map(|page| page.items.as_slice())
        .unwrap_or_default();
    for package in packages {
        let ids = package
            .products
            .as_ref()
            .map(|page| page.items.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|item| item.product.id.as_str())
            .collect::<Vec<_>>();
        let matched = ids
            .iter()
            .filter_map(|id| products.iter().find(|product| product.id == *id))
            .collect::<Vec<_>>();
        let chosen = matched
            .iter()
            .find(|product| product.indicative_price.is_some())
            .or_else(|| matched.first());
        if chosen
            .and_then(|product| product.indicative_price.as_ref())
            .is_some()
        {
            return true;
        }
    }
    false
}
