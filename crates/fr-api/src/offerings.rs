//! SDK offerings and the offline product → entitlement mapping.
//!
//! Source of truth, ported byte for byte:
//!
//! - `apps/server/src/routes/sdk.ts`: the `offerings` handler (`GET /v1/subscribers/:id/offerings`
//!   and `GET /v1/offerings`) and `/v1/product_entitlement_mapping`;
//! - `apps/server/src/repo/catalog.ts`: `offeringsJSON`, `productEntitlementMappingJSON`;
//! - `apps/server/src/services/paywalls.ts`: `uiConfig`, `fontConfig`, `paywallLocales`,
//!   `sdkPaywallComponents`, `servedLocalizations`, and `uiLocalizations` from
//!   `packages/core/src/paywalls/locales.ts`;
//! - `apps/server/src/services/brand.ts`: `brandOf`, `brandColors`, `projectBrand`;
//! - `apps/server/src/services/account-email.ts`: `requestOrigin` (the `assetBaseUrl` origin).
//!
//! Wire rules this module keeps:
//!
//! - `metadata` is always present (`null` when the column is null); `has_paywall_components` is
//!   always present, and `paywall_components` is present (possibly `null`) only for an offering
//!   with a published paywall, exactly like `...(pw.get(o.id) ? {...} : { has_paywall_components: false })`.
//! - `packages` are the offering's packages in `position` order, each with the first active
//!   product of the requesting app, split into `platform_product_identifier` and (for a billing
//!   plan) `platform_product_plan_identifier` on the first `:`.
//! - `placements` is always present, `fallback_offering_id` = the served current offering.
//! - `ui_config.localizations.en_US` always exists (the SDK's period and price words);
//!   `ui_config.app.colors` is the project brand, `ui_config.app.fonts` its uploaded fonts.
//!
//! Targeting rules and experiments are applied exactly like `resolveOfferings` (see
//! `fr_db::targeting` and `fr_db::experiments`): the first live rule whose audience matches overlays
//! the current offering and the placements, then the experiment the customer holds (running or
//! paused) or is admitted to (priority order) overlays the variant's offering and placements, and the
//! answer carries `targeting:{revision,rule_id}` when a rule answered. A first-time enrollment
//! records `EXPERIMENT_ENROLLMENT`.
//!
//! No date appears in either document, so `fr_core::dates::RcDate` is not needed here.

use std::collections::{BTreeMap, BTreeSet};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use fr_db::catalog::{self, FontAssetRow, PaywallRow, ProductEntitlementRow};

use crate::AppState;
use crate::error::SdkError;
use crate::sdk::{self, Auth};

/// The SDK routes this module owns.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/offerings", get(offerings_root))
        .route("/v1/subscribers/{id}/offerings", get(offerings_subscriber))
        .route(
            "/v1/product_entitlement_mapping",
            get(product_entitlement_mapping),
        )
}

// ---- Response types -------------------------------------------------------------------------
//
// These are the SDK's shapes, not the database's. Optional fields are skipped when absent, and
// `paywall_components` is `Option<Option<...>>`: absent (no published paywall) versus present
// and `null` (a published paywall without a components config), which the SDKs distinguish.

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OfferingsResponse {
    #[serde(default)]
    pub current_offering_id: Option<String>,
    #[serde(default)]
    pub offerings: Vec<OfferingJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placements: Option<PlacementsJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_config: Option<UiConfigJson>,
    /// The targeting rule that answered, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targeting: Option<TargetingJson>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OfferingJson {
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub identifier: String,
    #[serde(default)]
    pub metadata: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_paywall_components: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paywall_components: Option<Option<PaywallComponentsJson>>,
    /// Legacy full paywall objects: RevenueCat fixtures carry them, this server does not emit them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_paywall_components: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paywall: Option<Value>,
    #[serde(default)]
    pub packages: Vec<PackageJson>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_checkout_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackageJson {
    #[serde(default)]
    pub identifier: String,
    #[serde(default)]
    pub platform_product_identifier: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_product_plan_identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_checkout_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlacementsJson {
    #[serde(default)]
    pub fallback_offering_id: Option<String>,
    #[serde(default)]
    pub offering_ids_by_placement: BTreeMap<String, Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TargetingJson {
    #[serde(default)]
    pub revision: i64,
    #[serde(default)]
    pub rule_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiConfigJson {
    #[serde(default)]
    pub app: UiAppJson,
    #[serde(default)]
    pub custom_variables: Value,
    #[serde(default)]
    pub localizations: Value,
    #[serde(default)]
    pub variable_config: Value,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiAppJson {
    #[serde(default)]
    pub colors: Value,
    #[serde(default)]
    pub fonts: Value,
}

/// `sdkPaywallComponents(p, assetBaseUrl)`: the published version only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaywallComponentsJson {
    pub id: String,
    pub template_name: String,
    pub asset_base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zero_decimal_place_countries: Option<ZeroDecimalPlaceCountries>,
    #[serde(default)]
    pub components_config: Value,
    #[serde(default)]
    pub components_localizations: Value,
    #[serde(default = "default_locale")]
    pub default_locale: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_offers: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatically_scale_font_size: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_declarations: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZeroDecimalPlaceCountries {
    #[serde(default)]
    pub apple: Vec<String>,
    #[serde(default)]
    pub google: Vec<String>,
}

fn default_locale() -> String {
    "en_US".to_owned()
}

/// `{ product_entitlement_mapping: { key: { product_identifier, base_plan_id?, entitlements } } }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProductEntitlementMappingResponse {
    pub product_entitlement_mapping: BTreeMap<String, MappingEntryJson>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MappingEntryJson {
    pub product_identifier: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_plan_id: Option<String>,
    #[serde(default)]
    pub entitlements: Vec<String>,
}

// ---- Handlers -------------------------------------------------------------------------------

/// `GET /v1/offerings`: no app user id, no customer is created.
async fn offerings_root(State(state): State<AppState>, uri: Uri, headers: HeaderMap) -> Response {
    offerings_response(&state, &headers, &uri, None).await
}

/// `GET /v1/subscribers/{app_user_id}/offerings`: Hono delivers the segment once-decoded and the
/// TypeScript route calls `decodeURIComponent` on it, so the id is decoded twice (an id with a
/// literal `%` reaches the customer as its second decoding); a malformed escape throws there and
/// the app answers 500 with the internal code, which [`decode_uri_component`] reproduces.
pub(crate) async fn offerings_subscriber(
    State(state): State<AppState>,
    Path(app_user_id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let app_user_id = match decode_uri_component(&app_user_id) {
        Ok(app_user_id) => Some(app_user_id),
        Err(error) => {
            let now = state.now();
            let mut response = error.into_response();
            sdk::set_request_time(&mut response, now);
            return response;
        }
    };
    offerings_response(&state, &headers, &uri, app_user_id).await
}

async fn offerings_response(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    app_user_id: Option<String>,
) -> Response {
    // One clock read per request, like `deps.now()` (the customer's first_seen/last_seen).
    let now = state.now();
    let mut response = match offerings_body(state, headers, uri, app_user_id, now).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    };
    sdk::set_request_time(&mut response, now);
    response
}

async fn offerings_body(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    app_user_id: Option<String>,
    now: DateTime<Utc>,
) -> Result<OfferingsResponse, SdkError> {
    let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
    let client = fr_db::connect(database_url)
        .await
        .map_err(SdkError::Connect)?;
    let auth = sdk::authorize(&client, headers).await?;

    // The SDK asks for customer info and offerings together on a first launch; the TypeScript
    // handler creates the customer here so the first paywall already has their variant.
    let customer = match &app_user_id {
        Some(app_user_id) => {
            let (row, _) =
                fr_db::models::get_or_create_customer(&client, &auth.project_id, app_user_id, now)
                    .await?;
            fr_db::customers::customer_by_id(&client, &auth.project_id, &row.id).await?
        }
        None => None,
    };

    let asset_base = format!(
        "{}/assets/{}",
        request_origin(headers, uri),
        auth.project_id
    );
    let mut body = catalog_document(&client, &auth, &asset_base).await?;

    // An offering override set through the API wins over targeting and experiments. The
    // TypeScript returns here, so `placements` keeps the value `offeringsJSON` produced (the
    // project's current offering), not the override.
    if let Some(customer) = &customer
        && let Some(override_id) = catalog::offering_override(&client, &customer.id).await?
    {
        let keys = catalog::offering_keys(&client, &auth.project_id).await?;
        if let Some(key) = keys.iter().find(|key| key.id == override_id) {
            body.current_offering_id = Some(key.lookup_key.clone());
        }
        return Ok(body);
    }

    // `resolveOfferings`: the first live targeting rule whose audience matches answers the current
    // offering and the placement overlay; without one, the project's current offering. The default
    // is `offs.find(o => o.current)?.id`, over every offering, archived ones included.
    let offs = catalog::offering_keys(&client, &auth.project_id).await?;
    let context_headers = context_headers(headers);
    let context = fr_db::customers::sdk_context(
        &client,
        &auth.project_id,
        customer.as_ref(),
        &context_headers,
        now,
    )
    .await?;
    let default_offering_id = offs
        .iter()
        .find(|key| key.is_current)
        .map(|key| key.id.clone());
    // `sandbox`: a Test Store app or the SDK's `x-is-sandbox` header decides the enrollment's
    // environment and the results it belongs to.
    let sandbox = auth.app_type.as_deref() == Some("test_store")
        || headers
            .get("x-is-sandbox")
            .and_then(|value| value.to_str().ok())
            == Some("true");
    let resolution = fr_db::experiments::resolve_offerings(
        &client,
        &auth.project_id,
        customer.as_ref(),
        &context,
        now,
        default_offering_id,
        &fr_db::experiments::ResolveOptions {
            enroll: true,
            app_user_id: app_user_id.as_deref(),
            sandbox,
        },
    )
    .await?;
    // A new enrollment's EXPERIMENT_ENROLLMENT reaches partner integrations too.
    if let Some(enrollment) = &resolution.enrollment_event {
        crate::event_queue::queue_integration_deliveries(
            &client,
            &auth.project_id,
            enrollment,
            now,
        )
        .await;
    }

    // Only offerings the answer lists can be current or shown at a placement (an archived one is
    // not listed): otherwise the SDK would get an id it cannot find and Offerings.current would be
    // nil. `servedKey(oid)`: the lookup key, when the answer lists it.
    let served: BTreeSet<String> = body
        .offerings
        .iter()
        .map(|offering| offering.identifier.clone())
        .collect();
    let served_key = |id: Option<&str>| {
        offs.iter()
            .find(|key| Some(key.id.as_str()) == id)
            .map(|key| key.lookup_key.clone())
            .filter(|key| !key.is_empty() && served.contains(key))
    };
    body.current_offering_id =
        served_key(resolution.current_offering_id.as_deref()).or(body.current_offering_id.clone());

    let mut offering_ids_by_placement = BTreeMap::new();
    for (placement, value) in &resolution.placements {
        if value.is_null() {
            // `oid === null` keeps the placement, with no paywall.
            offering_ids_by_placement.insert(placement.clone(), None);
        } else if let Some(key) = served_key(value.as_str()) {
            offering_ids_by_placement.insert(placement.clone(), Some(key));
        }
        // Any other value is `servedKey(non-string)`, null there: the entry is dropped.
    }
    body.placements = Some(PlacementsJson {
        fallback_offering_id: body.current_offering_id.clone(),
        offering_ids_by_placement,
    });
    if let Some(rule) = resolution.rule {
        body.targeting = Some(TargetingJson {
            revision: i64::from(rule.revision),
            rule_id: rule.id,
        });
    }
    Ok(body)
}

/// The SDK request's targeting headers (`contextFor`'s `h` in `services/targeting.ts`): the
/// platform is lower-cased, the storefront's country is `alpha2`, and the locale is the first of
/// `x-preferred-locales`. Hono's `c.req.header(name)` answers `undefined` for a missing header and
/// `""` for an empty one, and so does this.
fn context_headers(headers: &HeaderMap) -> fr_db::customers::ContextHeaders {
    let value = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let storefront = value("x-storefront");
    fr_db::customers::ContextHeaders {
        country: crate::country::alpha2(storefront.as_deref()),
        platform: value("x-platform").map(|platform| platform.to_lowercase()),
        app_version: value("x-client-version"),
        sdk_version: value("x-version"),
        sdk_flavor: value("x-platform-flavor"),
        platform_version: value("x-platform-version"),
        storefront,
        locale: value("x-preferred-locales").map(|locales| {
            locales
                .split(',')
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned()
        }),
    }
}

/// `GET /v1/product_entitlement_mapping`: with an app (public key, or a secret key with
/// `X-Platform`) only that app's products; without one the whole project.
async fn product_entitlement_mapping(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let now = state.now();
    let mut response = match entitlement_mapping_body(&state, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    };
    sdk::set_request_time(&mut response, now);
    response
}

async fn entitlement_mapping_body(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<ProductEntitlementMappingResponse, SdkError> {
    let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
    let client = fr_db::connect(database_url)
        .await
        .map_err(SdkError::Connect)?;
    let auth = sdk::authorize(&client, headers).await?;
    let rows = catalog::product_entitlement_rows(&client, &auth.project_id, auth.app_id.as_deref())
        .await?;
    Ok(product_entitlement_mapping_document(&rows))
}

// ---- `offeringsJSON` ------------------------------------------------------------------------

/// `offeringsJSON(db, projectId, appId, { assetBaseUrl })` for one authenticated request.
async fn catalog_document(
    client: &fr_db::Client,
    auth: &Auth,
    asset_base: &str,
) -> Result<OfferingsResponse, SdkError> {
    let offerings = catalog::active_offerings(client, &auth.project_id).await?;
    let offering_ids: Vec<String> = offerings
        .iter()
        .map(|offering| offering.id.clone())
        .collect();
    let packages = catalog::packages_for(client, &offering_ids).await?;
    let package_ids: Vec<String> = packages.iter().map(|package| package.id.clone()).collect();
    let products =
        catalog::package_products_for(client, &package_ids, auth.app_id.as_deref()).await?;
    let paywalls = catalog::paywalls_for(client, &auth.project_id).await?;
    let fonts = catalog::font_assets(client, &auth.project_id).await?;
    let brand = catalog::project_brand(client, &auth.project_id).await?;

    // `publishedByOffering`: `published` (a truthy value) and an offering id.
    let mut paywall_by_offering: BTreeMap<&str, &PaywallRow> = BTreeMap::new();
    for paywall in &paywalls {
        let Some(offering_id) = paywall.offering_id.as_deref() else {
            continue;
        };
        if !paywall.published.as_ref().is_some_and(is_truthy) {
            continue;
        }
        paywall_by_offering.insert(offering_id, paywall);
    }

    // `paywallLocales(pw.values())`: every locale a published paywall translates.
    let mut locales: Vec<String> = Vec::new();
    for paywall in paywall_by_offering.values() {
        let Some(published) = paywall.published.as_ref() else {
            continue;
        };
        if let Some(table) = published
            .get("components_localizations")
            .and_then(Value::as_object)
        {
            for locale in table.keys() {
                if !locales.iter().any(|known| known == locale) {
                    locales.push(locale.clone());
                }
            }
        }
    }

    let mut offerings_json = Vec::with_capacity(offerings.len());
    for offering in &offerings {
        let packages_json: Vec<PackageJson> = packages
            .iter()
            .filter(|package| package.offering_id == offering.id)
            .filter_map(|package| {
                let product = products
                    .iter()
                    .find(|product| product.package_id == package.id)?;
                let (product_identifier, base_plan) =
                    split_store_identifier(&product.store_identifier);
                Some(PackageJson {
                    identifier: package.lookup_key.clone(),
                    platform_product_identifier: product_identifier,
                    platform_product_plan_identifier: base_plan,
                    web_checkout_url: None,
                })
            })
            .collect();

        let paywall = paywall_by_offering.get(offering.id.as_str());
        offerings_json.push(OfferingJson {
            description: offering.display_name.clone(),
            identifier: offering.lookup_key.clone(),
            metadata: offering.metadata.clone().unwrap_or(Value::Null),
            has_paywall_components: Some(paywall.is_some()),
            paywall_components: paywall.map(|paywall| {
                paywall
                    .published
                    .as_ref()
                    .and_then(|published| paywall_components(paywall, published, asset_base))
            }),
            draft_paywall_components: None,
            paywall: None,
            packages: packages_json,
            web_checkout_url: None,
        });
    }

    let current_offering_id = offerings
        .iter()
        .find(|offering| offering.is_current)
        .map(|offering| offering.lookup_key.clone());

    Ok(OfferingsResponse {
        current_offering_id: current_offering_id.clone(),
        offerings: offerings_json,
        placements: Some(PlacementsJson {
            fallback_offering_id: current_offering_id,
            offering_ids_by_placement: BTreeMap::new(),
        }),
        ui_config: Some(ui_config(
            fonts_json(&fonts, asset_base),
            &locales,
            brand_colors(brand.as_ref()),
        )),
        targeting: None,
    })
}

/// `const [productId, basePlan] = prod.storeId.split(":")`: the first two `:`-separated
/// segments; an empty plan is no plan (`...(basePlan ? {...} : {})`).
fn split_store_identifier(store_identifier: &str) -> (String, Option<String>) {
    let mut parts = store_identifier.splitn(3, ':');
    let product = parts.next().unwrap_or_default();
    let plan = parts.next().unwrap_or_default();
    (
        product.to_owned(),
        (!plan.is_empty()).then(|| plan.to_owned()),
    )
}

/// `uiConfig(fonts, locales, colors)` (`services/paywalls.ts`).
pub(crate) fn ui_config(
    fonts: Map<String, Value>,
    locales: &[String],
    colors: Map<String, Value>,
) -> UiConfigJson {
    UiConfigJson {
        app: UiAppJson {
            colors: Value::Object(colors),
            fonts: Value::Object(fonts),
        },
        custom_variables: json!({}),
        localizations: Value::Object(ui_localizations(locales)),
        variable_config: json!({
            "function_compatibility_map": {},
            "variable_compatibility_map": {},
        }),
    }
}

/// `uiLocalizations(locales)` (`packages/core/src/paywalls/locales.ts`): English first, then the
/// given locales in order, each with the SDK's period and price words.
pub(crate) fn ui_localizations(locales: &[String]) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert(
        "en_US".to_owned(),
        Value::Object(locales::variable_words("en_US")),
    );
    for locale in locales {
        if !out.contains_key(locale) {
            out.insert(
                locale.clone(),
                Value::Object(locales::variable_words(locale)),
            );
        }
    }
    out
}

/// `fontConfig(db, projectId, assetBaseUrl)`: uploaded fonts keyed by `font_<id>`, one info per
/// platform. A missing `meta` field is left out, exactly like an `undefined` property in JSON.
pub(crate) fn fonts_json(fonts: &[FontAssetRow], asset_base: &str) -> Map<String, Value> {
    let mut out = Map::new();
    for font in fonts {
        let meta = font.meta.as_object();
        let field = |name: &str| meta.and_then(|meta| meta.get(name)).cloned();
        let mut info = Map::new();
        info.insert("type".to_owned(), json!("name"));
        if let Some(value) = field("name") {
            info.insert("value".to_owned(), value);
        }
        if let Some(family) = field("family_name") {
            info.insert("family".to_owned(), family);
        }
        info.insert(
            "url".to_owned(),
            json!(format!("{asset_base}/{}", font.object_name)),
        );
        if let Some(hash) = field("hash") {
            info.insert("hash".to_owned(), hash);
        }
        let info = Value::Object(info);
        out.insert(
            format!("font_{}", font.id),
            json!({ "ios": info.clone(), "android": info.clone(), "web": info }),
        );
    }
    out
}

/// `sdkPaywallComponents(p, assetBaseUrl)` (`services/paywalls.ts`): the published version only,
/// `None` when it has no components config (`if (!v?.components_config) return null`).
fn paywall_components(
    paywall: &PaywallRow,
    published: &Value,
    asset_base: &str,
) -> Option<PaywallComponentsJson> {
    let components_config = published.get("components_config")?;
    if !is_truthy(components_config) {
        return None;
    }
    let locale = published
        .get("default_locale")
        .and_then(Value::as_str)
        .unwrap_or("en_US")
        .to_owned();
    Some(PaywallComponentsJson {
        id: paywall.id.clone(),
        template_name: "components".to_owned(),
        asset_base_url: asset_base.to_owned(),
        revision: published.get("revision").cloned(),
        // Storefronts where prices show without decimals ("$60" not "$60.00").
        zero_decimal_place_countries: Some(ZeroDecimalPlaceCountries {
            apple: ["TWN", "KAZ", "MEX", "PHL", "THA"]
                .map(str::to_owned)
                .to_vec(),
            google: ["TW", "KZ", "MX", "PH", "TH"].map(str::to_owned).to_vec(),
        }),
        components_config: components_config.clone(),
        components_localizations: Value::Object(fill_locales(
            published.get("components_localizations"),
            &locale,
        )),
        default_locale: locale,
        // `...(v.exit_offers ? { exit_offers } : {})`: truthiness, an empty object counts.
        exit_offers: published
            .get("exit_offers")
            .filter(|value| is_truthy(value))
            .cloned(),
        automatically_scale_font_size: published.get("automatically_scale_font_size").cloned(),
        state_declarations: published
            .get("state_declarations")
            .filter(|value| is_truthy(value))
            .cloned(),
    })
}

/// `fillLocales` (`packages/core/src/paywalls/validate.ts`): every locale completed from the
/// default one; an empty string in a non-default locale falls back to the default's value.
pub(crate) fn fill_locales(
    localizations: Option<&Value>,
    default_locale: &str,
) -> Map<String, Value> {
    let Some(Value::Object(tables)) = localizations else {
        return Map::new();
    };
    let base = match tables.get(default_locale) {
        Some(Value::Object(base)) => base.clone(),
        _ => Map::new(),
    };
    let mut out = Map::new();
    for (locale, table) in tables {
        if locale == default_locale {
            // The default locale is served as written, empty strings included.
            out.insert(locale.clone(), table.clone());
            continue;
        }
        let mut merged = base.clone();
        if let Value::Object(own) = table {
            for (key, value) in own {
                let empty = value.as_str() == Some("");
                if !empty || !base.contains_key(key) {
                    merged.insert(key.clone(), value.clone());
                }
            }
        }
        out.insert(locale.clone(), Value::Object(merged));
    }
    out
}

/// JavaScript truthiness of a JSON value (`if (!v?.components_config) return null`).
pub(crate) fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

// ---- `productEntitlementMappingJSON` --------------------------------------------------------

/// `productEntitlementMappingJSON(db, projectId, appId)` over the rows the query returned.
///
/// - App Store: key `product`, or `product:plan` for a plan other than up-front. A bare
///   subscription also gets `product:monthly` (iOS 26.4 files monthly buyers under it), which
///   carries the bare product's entitlements as the server grants them online.
/// - Other stores: `sub:plan` plus the bare `sub` Android looks up. The bare key was created
///   with whatever `base_plan_id` its creating row had, like the TypeScript's shared `entry`.
/// - Consumables never unlock an entitlement and are left out; archived products keep mapping.
fn product_entitlement_mapping_document(
    rows: &[ProductEntitlementRow],
) -> ProductEntitlementMappingResponse {
    const APPLE_STORES: [&str; 2] = ["app_store", "mac_app_store"];
    const UP_FRONT: &str = "upFront";
    const MONTHLY: &str = "monthly";

    let mut out: BTreeMap<String, MappingEntryJson> = BTreeMap::new();
    let add = |out: &mut BTreeMap<String, MappingEntryJson>,
               key: &str,
               product_identifier: &str,
               base_plan_id: Option<&str>,
               entitlement: &str| {
        let entry = out
            .entry(key.to_owned())
            .or_insert_with(|| MappingEntryJson {
                product_identifier: product_identifier.to_owned(),
                base_plan_id: base_plan_id.map(str::to_owned),
                entitlements: Vec::new(),
            });
        if !entry.entitlements.iter().any(|known| known == entitlement) {
            entry.entitlements.push(entitlement.to_owned());
        }
    };

    let mut apple_bare: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut apple_plan_keys: Vec<String> = Vec::new();
    let mut add_plan_key = |key: String| {
        if !apple_plan_keys.contains(&key) {
            apple_plan_keys.push(key);
        }
    };

    for row in rows {
        if row.product_type == "consumable" {
            continue;
        }
        let (product_id, plan) = split_store_identifier(&row.store_identifier);
        let plan = plan.as_deref();
        if APPLE_STORES.contains(&row.app_type.as_str()) {
            match plan {
                Some(plan) if plan != UP_FRONT => add_plan_key(format!("{product_id}:{plan}")),
                Some(_) => {}
                None => {
                    apple_bare
                        .entry(product_id.clone())
                        .or_default()
                        .push(row.entitlement_lookup_key.clone());
                    if row.product_type == "subscription" {
                        add_plan_key(format!("{product_id}:{MONTHLY}"));
                    }
                }
            }
            let key = match plan {
                Some(plan) if plan != UP_FRONT => format!("{product_id}:{plan}"),
                _ => product_id.clone(),
            };
            add(
                &mut out,
                &key,
                &product_id,
                plan,
                &row.entitlement_lookup_key,
            );
            continue;
        }
        // Google Play and every other store.
        add(
            &mut out,
            &row.store_identifier,
            &product_id,
            plan,
            &row.entitlement_lookup_key,
        );
        if plan.is_some() {
            add(
                &mut out,
                &product_id,
                &product_id,
                plan,
                &row.entitlement_lookup_key,
            );
        }
    }

    // Online, a billing-plan purchase also matches the bare product, so its key carries both.
    for key in &apple_plan_keys {
        let (product_id, plan) = split_store_identifier(key);
        let plan = plan.unwrap_or_default();
        let bare = apple_bare.get(&product_id).cloned().unwrap_or_default();
        for entitlement in bare {
            add(
                &mut out,
                key,
                &product_id,
                Some(plan.as_str()),
                &entitlement,
            );
        }
    }

    ProductEntitlementMappingResponse {
        product_entitlement_mapping: out,
    }
}

// ---- `publicOrigin` -------------------------------------------------------------------------

/// `decodeURIComponent`: every `%XX` becomes its byte, then the bytes must be UTF-8; a lone `%` or
/// a non-hex escape throws in JavaScript, and answers the internal 500 here.
pub(crate) fn decode_uri_component(value: &str) -> Result<String, SdkError> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            out.push(bytes[index]);
            index += 1;
            continue;
        }
        let (Some(high), Some(low)) = (
            bytes.get(index + 1).and_then(|byte| hex_digit(*byte)),
            bytes.get(index + 2).and_then(|byte| hex_digit(*byte)),
        ) else {
            return Err(SdkError::MalformedAppUserId);
        };
        out.push(high * 16 + low);
        index += 3;
    }
    String::from_utf8(out).map_err(|_| SdkError::MalformedAppUserId)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// `publicOrigin(c)` (`services/account-email.ts`'s `requestOrigin`): the first
/// `X-Forwarded-Host` value wins; `X-Forwarded-Proto` picks the scheme; without a forwarded host
/// the request's own origin (scheme, or `Host`) is used.
///
/// Axum sees an origin-form request target on a plain listener, so with neither a forwarded host
/// nor an absolute URI the `Host` header supplies the authority and the scheme is assumed to be
/// `https` unless the host is a loopback one (the TypeScript only downgrades to `http` for
/// loopback hosts, and a Worker is always `https`). A default port (`:443`/`:80`) is kept
/// verbatim here; `URL.origin` would drop it.
pub(crate) fn request_origin(headers: &HeaderMap, uri: &Uri) -> String {
    let host = first_header_value(headers, "x-forwarded-host")
        .or_else(|| sdk::header_str(headers, "host").map(str::to_owned))
        .or_else(|| uri.authority().map(ToString::to_string))
        .unwrap_or_default();
    if host.is_empty() {
        return String::new();
    }
    let proto = first_header_value(headers, "x-forwarded-proto")
        .map(|proto| proto.to_lowercase())
        .unwrap_or_else(|| {
            // Without a forwarded proto the request's own scheme decides; a plain listener does
            // not report one, and then only a loopback host is taken to be plain http.
            let plain_http = match uri.scheme_str() {
                Some(scheme) => scheme == "http",
                None => is_loopback(&host),
            };
            if plain_http {
                "http".to_owned()
            } else {
                "https".to_owned()
            }
        });
    let scheme = if proto == "http" { "http" } else { "https" };
    format!("{scheme}://{host}")
}

/// The first value of a comma-separated header, trimmed; empty values count as absent.
fn first_header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(name)?.to_str().ok()?;
    let first = raw.split(',').next()?.trim();
    (!first.is_empty()).then(|| first.to_owned())
}

/// `LOOPBACK` from `services/account-email.ts`:
/// `^(localhost|[^:/]+\.localhost|127(\.\d{1,3}){3}|\[::1\])(:\d+)?$`, case-insensitive.
fn is_loopback(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let name = if host.starts_with('[') {
        let Some(end) = host.find(']') else {
            return false;
        };
        let rest = &host[end + 1..];
        if !(rest.is_empty() || rest.starts_with(':') && digits(&rest[1..])) {
            return false;
        }
        &host[..=end]
    } else if let Some((name, port)) = host.rsplit_once(':') {
        if name.contains(':') || !digits(port) {
            return false;
        }
        name
    } else {
        host.as_str()
    };
    if name == "localhost" || name == "[::1]" {
        return true;
    }
    if let Some(label) = name.strip_suffix(".localhost") {
        return !label.is_empty() && !label.contains([':', '/']);
    }
    matches!(
        name.strip_prefix("127."),
        Some(rest) if rest.split('.').count() == 3
            && rest.split('.').all(|part| (1..=3).contains(&part.len()) && digits(part))
    )
}

fn digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

// ---- `brandColors` --------------------------------------------------------------------------

/// `brandOf(raw)` (`services/brand.ts`): zod-validated presets, normalized. Any invalid preset
/// empties the whole brand, exactly like `BrandIn.safeParse(raw ?? {})` failing.
#[derive(Debug, Default, Clone, PartialEq)]
struct Brand {
    colors: Vec<BrandColor>,
    gradients: Vec<BrandGradient>,
}

#[derive(Debug, Clone, PartialEq)]
struct BrandColor {
    key: String,
    light: String,
    dark: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct BrandGradient {
    key: String,
    linear: bool,
    degrees: i64,
    points: Vec<BrandPoint>,
    dark_points: Option<Vec<BrandPoint>>,
}

#[derive(Debug, Clone, PartialEq)]
struct BrandPoint {
    color: String,
    percent: i64,
}

fn brand_of(raw: Option<&Value>) -> Brand {
    let empty = Map::new();
    let map = match raw {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(map)) => map,
        _ => return Brand::default(),
    };
    let Some(colors) = optional_array::<50>(map.get("color_presets")) else {
        return Brand::default();
    };
    let Some(gradients) = optional_array::<50>(map.get("gradient_presets")) else {
        return Brand::default();
    };

    let mut brand = Brand::default();
    for value in colors {
        let Some(color) = parse_color_preset(value) else {
            return Brand::default();
        };
        brand.colors.push(color);
    }
    for value in gradients {
        let Some(gradient) = parse_gradient_preset(value) else {
            return Brand::default();
        };
        brand.gradients.push(gradient);
    }
    // The superRefine: keys are unique across both lists.
    let mut keys: BTreeSet<&str> = BTreeSet::new();
    for key in brand
        .colors
        .iter()
        .map(|color| color.key.as_str())
        .chain(brand.gradients.iter().map(|gradient| gradient.key.as_str()))
    {
        if !keys.insert(key) {
            return Brand::default();
        }
    }
    brand
}

/// `z.array(...).max(limit).optional()`: absent is empty, anything else must be a bounded array.
fn optional_array<const LIMIT: usize>(value: Option<&Value>) -> Option<&[Value]> {
    match value {
        None => Some(&[]),
        Some(Value::Array(values)) if values.len() <= LIMIT => Some(values),
        Some(_) => None,
    }
}

fn parse_color_preset(value: &Value) -> Option<BrandColor> {
    let map = value.as_object()?;
    let key = trimmed_text(map.get("key"), 40)?;
    if !key
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return None;
    }
    trimmed_text(map.get("name"), 60)?;
    let light = hex(map.get("light")?)?;
    let dark = match map.get("dark") {
        None | Some(Value::Null) => None,
        Some(value) => Some(hex(value)?),
    };
    Some(BrandColor { key, light, dark })
}

fn parse_gradient_preset(value: &Value) -> Option<BrandGradient> {
    let map = value.as_object()?;
    let key = trimmed_text(map.get("key"), 40)?;
    if !key
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return None;
    }
    trimmed_text(map.get("name"), 60)?;
    let linear = match map.get("type")?.as_str()? {
        "linear" => true,
        "radial" => false,
        _ => return None,
    };
    let degrees = match map.get("degrees") {
        None => 180,
        Some(value) => {
            let degrees = js_int(value)?;
            if !(0..=360).contains(&degrees) {
                return None;
            }
            degrees
        }
    };
    let points = parse_points(map.get("points")?)?;
    let dark_points = match map.get("dark_points") {
        None | Some(Value::Null) => None,
        Some(value) => Some(parse_points(value)?),
    };
    Some(BrandGradient {
        key,
        linear,
        degrees,
        points,
        dark_points,
    })
}

fn parse_points(value: &Value) -> Option<Vec<BrandPoint>> {
    let values = value.as_array()?;
    if !(2..=10).contains(&values.len()) {
        return None;
    }
    values
        .iter()
        .map(|point| {
            let map = point.as_object()?;
            let color = hex(map.get("color")?)?;
            let percent = js_int(map.get("percent")?)?;
            if !(0..=100).contains(&percent) {
                return None;
            }
            Some(BrandPoint { color, percent })
        })
        .collect()
}

/// `z.string().trim().min(1).max(max)`: the trimmed value, measured in UTF-16 units like zod.
fn trimmed_text(value: Option<&Value>, max: usize) -> Option<String> {
    let text = value?.as_str()?.trim();
    let units = text.encode_utf16().count();
    (1..=max).contains(&units).then(|| text.to_owned())
}

/// `Hex`: `#RRGGBB` or `#RRGGBBAA`, trimmed.
fn hex(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    let digits = text.strip_prefix('#')?;
    let valid =
        matches!(digits.len(), 6 | 8) && digits.bytes().all(|byte| byte.is_ascii_hexdigit());
    valid.then(|| text.to_owned())
}

/// `z.number().int()`: JSON has no NaN or Infinity, so an integral number is an integer here.
fn js_int(value: &Value) -> Option<i64> {
    let number = value.as_f64()?;
    if !number.is_finite() || number.fract() != 0.0 || !(-9.0e15..=9.0e15).contains(&number) {
        return None;
    }
    Some(number as i64)
}

/// `norm(h)` in `services/brand.ts`: `#RRGGBB` gets an `ff` alpha, then lower-case.
fn norm_hex(hex: &str) -> String {
    let hex = if hex.len() == 7 {
        format!("{hex}ff")
    } else {
        hex.to_owned()
    };
    hex.to_lowercase()
}

/// `brandColors(brand)`: every preset as a light/dark colour scheme (`ui_config.app.colors`).
pub(crate) fn brand_colors(raw: Option<&Value>) -> Map<String, Value> {
    let brand = brand_of(raw);
    let mut out = Map::new();
    for color in &brand.colors {
        let light = json!({ "type": "hex", "value": norm_hex(&color.light) });
        let dark = json!({
            "type": "hex",
            "value": norm_hex(color.dark.as_deref().unwrap_or(&color.light)),
        });
        out.insert(color.key.clone(), json!({ "light": light, "dark": dark }));
    }
    for gradient in &brand.gradients {
        let info = |points: &[BrandPoint]| {
            let points: Vec<Value> = points
                .iter()
                .map(|point| json!({ "color": norm_hex(&point.color), "percent": point.percent }))
                .collect();
            if gradient.linear {
                json!({ "type": "linear", "degrees": gradient.degrees, "points": points })
            } else {
                json!({ "type": "radial", "points": points })
            }
        };
        let light = info(&gradient.points);
        let dark = info(gradient.dark_points.as_deref().unwrap_or(&gradient.points));
        out.insert(
            gradient.key.clone(),
            json!({ "light": light, "dark": dark }),
        );
    }
    out
}

// ---- `uiLocalizations` ----------------------------------------------------------------------

/// The SDK's period and price words (`packages/core/src/paywalls/locales.ts`), twelve languages;
/// any other locale gets English.
mod locales {
    use serde_json::{Map, Value};

    struct Words {
        day: &'static str,
        week: &'static str,
        month: &'static str,
        year: &'static str,
        daily: &'static str,
        weekly: &'static str,
        monthly: &'static str,
        yearly: &'static str,
        annual: &'static str,
        annually: &'static str,
        /// day, week, month, year
        short: [&'static str; 4],
        free: &'static str,
        days: &'static [&'static str],
        weeks: &'static [&'static str],
        months: &'static [&'static str],
        years: &'static [&'static str],
        days_short: &'static str,
        weeks_short: &'static str,
        months_short: &'static str,
        years_short: &'static str,
    }

    const EN: Words = Words {
        day: "day",
        week: "week",
        month: "month",
        year: "year",
        daily: "daily",
        weekly: "weekly",
        monthly: "monthly",
        yearly: "yearly",
        annual: "annual",
        annually: "annually",
        short: ["day", "wk", "mo", "yr"],
        free: "free",
        days: &["%d day", "%d days"],
        weeks: &["%d week", "%d weeks"],
        months: &["%d month", "%d months"],
        years: &["%d year", "%d years"],
        days_short: "%dd",
        weeks_short: "%dwk",
        months_short: "%dmo",
        years_short: "%dyr",
    };
    const ES: Words = Words {
        day: "día",
        week: "semana",
        month: "mes",
        year: "año",
        daily: "diario",
        weekly: "semanal",
        monthly: "mensual",
        yearly: "anual",
        annual: "anual",
        annually: "anualmente",
        short: ["día", "sem", "mes", "año"],
        free: "gratis",
        days: &["%d día", "%d días"],
        weeks: &["%d semana", "%d semanas"],
        months: &["%d mes", "%d meses"],
        years: &["%d año", "%d años"],
        days_short: "%d d",
        weeks_short: "%d sem",
        months_short: "%d m",
        years_short: "%d a",
    };
    const FR: Words = Words {
        day: "jour",
        week: "semaine",
        month: "mois",
        year: "an",
        daily: "quotidien",
        weekly: "hebdomadaire",
        monthly: "mensuel",
        yearly: "annuel",
        annual: "annuel",
        annually: "annuellement",
        short: ["j", "sem", "mois", "an"],
        free: "gratuit",
        days: &["%d jour", "%d jours"],
        weeks: &["%d semaine", "%d semaines"],
        months: &["%d mois", "%d mois"],
        years: &["%d an", "%d ans"],
        days_short: "%d j",
        weeks_short: "%d sem",
        months_short: "%d mois",
        years_short: "%d an",
    };
    const DE: Words = Words {
        day: "Tag",
        week: "Woche",
        month: "Monat",
        year: "Jahr",
        daily: "täglich",
        weekly: "wöchentlich",
        monthly: "monatlich",
        yearly: "jährlich",
        annual: "jährlich",
        annually: "jährlich",
        short: ["Tg", "Wo", "Mon", "J"],
        free: "kostenlos",
        days: &["%d Tag", "%d Tage"],
        weeks: &["%d Woche", "%d Wochen"],
        months: &["%d Monat", "%d Monate"],
        years: &["%d Jahr", "%d Jahre"],
        days_short: "%d T",
        weeks_short: "%d W",
        months_short: "%d M",
        years_short: "%d J",
    };
    const IT: Words = Words {
        day: "giorno",
        week: "settimana",
        month: "mese",
        year: "anno",
        daily: "giornaliero",
        weekly: "settimanale",
        monthly: "mensile",
        yearly: "annuale",
        annual: "annuale",
        annually: "annualmente",
        short: ["g", "sett", "mese", "anno"],
        free: "gratis",
        days: &["%d giorno", "%d giorni"],
        weeks: &["%d settimana", "%d settimane"],
        months: &["%d mese", "%d mesi"],
        years: &["%d anno", "%d anni"],
        days_short: "%d g",
        weeks_short: "%d sett",
        months_short: "%d m",
        years_short: "%d a",
    };
    const PT: Words = Words {
        day: "dia",
        week: "semana",
        month: "mês",
        year: "ano",
        daily: "diário",
        weekly: "semanal",
        monthly: "mensal",
        yearly: "anual",
        annual: "anual",
        annually: "anualmente",
        short: ["dia", "sem", "mês", "ano"],
        free: "grátis",
        days: &["%d dia", "%d dias"],
        weeks: &["%d semana", "%d semanas"],
        months: &["%d mês", "%d meses"],
        years: &["%d ano", "%d anos"],
        days_short: "%d d",
        weeks_short: "%d sem",
        months_short: "%d m",
        years_short: "%d a",
    };
    const NL: Words = Words {
        day: "dag",
        week: "week",
        month: "maand",
        year: "jaar",
        daily: "dagelijks",
        weekly: "wekelijks",
        monthly: "maandelijks",
        yearly: "jaarlijks",
        annual: "jaarlijks",
        annually: "jaarlijks",
        short: ["dag", "wk", "mnd", "jr"],
        free: "gratis",
        days: &["%d dag", "%d dagen"],
        weeks: &["%d week", "%d weken"],
        months: &["%d maand", "%d maanden"],
        years: &["%d jaar", "%d jaar"],
        days_short: "%d d",
        weeks_short: "%d wk",
        months_short: "%d mnd",
        years_short: "%d jr",
    };
    const RU: Words = Words {
        day: "день",
        week: "неделя",
        month: "месяц",
        year: "год",
        daily: "ежедневно",
        weekly: "еженедельно",
        monthly: "ежемесячно",
        yearly: "ежегодно",
        annual: "годовой",
        annually: "ежегодно",
        short: ["дн", "нед", "мес", "г"],
        free: "бесплатно",
        days: &["%d день", "%d дня", "%d дней", "%d дня"],
        weeks: &["%d неделя", "%d недели", "%d недель", "%d недели"],
        months: &["%d месяц", "%d месяца", "%d месяцев", "%d месяца"],
        years: &["%d год", "%d года", "%d лет", "%d года"],
        days_short: "%d дн",
        weeks_short: "%d нед",
        months_short: "%d мес",
        years_short: "%d г",
    };
    const JA: Words = Words {
        day: "日",
        week: "週",
        month: "月",
        year: "年",
        daily: "毎日",
        weekly: "毎週",
        monthly: "毎月",
        yearly: "毎年",
        annual: "年間",
        annually: "毎年",
        short: ["日", "週", "月", "年"],
        free: "無料",
        days: &["%d日間", "%d日間"],
        weeks: &["%d週間", "%d週間"],
        months: &["%dか月", "%dか月"],
        years: &["%d年", "%d年"],
        days_short: "%d日",
        weeks_short: "%d週",
        months_short: "%dか月",
        years_short: "%d年",
    };
    const KO: Words = Words {
        day: "일",
        week: "주",
        month: "월",
        year: "년",
        daily: "매일",
        weekly: "매주",
        monthly: "매월",
        yearly: "매년",
        annual: "연간",
        annually: "매년",
        short: ["일", "주", "월", "년"],
        free: "무료",
        days: &["%d일", "%d일"],
        weeks: &["%d주", "%d주"],
        months: &["%d개월", "%d개월"],
        years: &["%d년", "%d년"],
        days_short: "%d일",
        weeks_short: "%d주",
        months_short: "%d개월",
        years_short: "%d년",
    };
    const ZH_HANS: Words = Words {
        day: "天",
        week: "周",
        month: "月",
        year: "年",
        daily: "每天",
        weekly: "每周",
        monthly: "每月",
        yearly: "每年",
        annual: "年度",
        annually: "每年",
        short: ["天", "周", "月", "年"],
        free: "免费",
        days: &["%d 天", "%d 天"],
        weeks: &["%d 周", "%d 周"],
        months: &["%d 个月", "%d 个月"],
        years: &["%d 年", "%d 年"],
        days_short: "%d天",
        weeks_short: "%d周",
        months_short: "%d月",
        years_short: "%d年",
    };
    const ZH_HANT: Words = Words {
        day: "天",
        week: "週",
        month: "月",
        year: "年",
        daily: "每天",
        weekly: "每週",
        monthly: "每月",
        yearly: "每年",
        annual: "年度",
        annually: "每年",
        short: ["天", "週", "月", "年"],
        free: "免費",
        days: &["%d 天", "%d 天"],
        weeks: &["%d 週", "%d 週"],
        months: &["%d 個月", "%d 個月"],
        years: &["%d 年", "%d 年"],
        days_short: "%d天",
        weeks_short: "%d週",
        months_short: "%d月",
        years_short: "%d年",
    };

    const LANGUAGES: &[(&str, &Words)] = &[
        ("en", &EN),
        ("es", &ES),
        ("fr", &FR),
        ("de", &DE),
        ("it", &IT),
        ("pt", &PT),
        ("nl", &NL),
        ("ru", &RU),
        ("ja", &JA),
        ("ko", &KO),
        ("zh_hans", &ZH_HANS),
        ("zh_hant", &ZH_HANT),
    ];

    /// `plural(unit, forms)`: `num_<unit>_zero` is the "other" form, `two`/`few` share the
    /// "few" form; a two-form language repeats its plural for few/many/other.
    fn plural(unit: &str, forms: &[&'static str]) -> Vec<(String, String)> {
        let (one, few, many, other) = if forms.len() >= 4 {
            (forms[0], forms[1], forms[2], forms[3])
        } else {
            (forms[0], forms[1], forms[1], forms[1])
        };
        ["zero", "one", "two", "few", "many", "other"]
            .into_iter()
            .zip([other, one, few, few, many, other])
            .map(|(suffix, value)| (format!("num_{unit}_{suffix}"), value.to_owned()))
            .collect()
    }

    fn table(words: &Words) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = [
            ("annual", words.annual),
            ("annual_short", words.short[3]),
            ("annually", words.annually),
            ("daily", words.daily),
            ("day", words.day),
            ("day_short", words.short[0]),
            ("free_price", words.free),
            ("month", words.month),
            ("month_short", words.short[2]),
            ("monthly", words.monthly),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
        out.extend(plural("day", words.days));
        out.extend(plural("month", words.months));
        out.extend(plural("week", words.weeks));
        out.extend(plural("year", words.years));
        out.extend(
            [
                ("num_days_short", words.days_short),
                ("num_weeks_short", words.weeks_short),
                ("num_months_short", words.months_short),
                ("num_years_short", words.years_short),
                ("percent", "%d%%"),
                ("week", words.week),
                ("week_short", words.short[1]),
                ("weekly", words.weekly),
                ("year", words.year),
                ("year_short", words.short[3]),
                ("yearly", words.yearly),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned())),
        );
        out
    }

    /// The language table for a locale id such as `es_ES`, `pt-BR`, `zh_Hant_TW` or `de`.
    fn words_for(locale: &str) -> &'static Words {
        let lower = locale.replace('-', "_").to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("zh_")
            && ["hant", "tw", "hk", "mo"]
                .iter()
                .any(|prefix| rest.starts_with(prefix))
        {
            return &ZH_HANT;
        }
        if lower.starts_with("zh") {
            return &ZH_HANS;
        }
        let language = lower.split('_').next().unwrap_or_default();
        LANGUAGES
            .iter()
            .find(|(name, _)| *name == language)
            .map(|(_, words)| *words)
            .unwrap_or(&EN)
    }

    /// The words as the JSON object the SDK decodes.
    pub(super) fn variable_words(locale: &str) -> Map<String, Value> {
        table(words_for(locale))
            .into_iter()
            .map(|(key, value)| (key, Value::String(value)))
            .collect()
    }
}

// ---- Tests ----------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderValue, header};

    fn row(ent: &str, store: &str, product_type: &str, app_type: &str) -> ProductEntitlementRow {
        ProductEntitlementRow {
            entitlement_lookup_key: ent.to_owned(),
            store_identifier: store.to_owned(),
            product_type: product_type.to_owned(),
            app_type: app_type.to_owned(),
        }
    }

    #[test]
    fn splits_a_store_identifier_on_the_first_two_segments() {
        assert_eq!(
            split_store_identifier("com.app.monthly"),
            ("com.app.monthly".to_owned(), None)
        );
        assert_eq!(
            split_store_identifier("sub:monthly"),
            ("sub".to_owned(), Some("monthly".to_owned()))
        );
        assert_eq!(
            split_store_identifier("sub:monthly:extra"),
            ("sub".to_owned(), Some("monthly".to_owned()))
        );
        assert_eq!(split_store_identifier("sub:"), ("sub".to_owned(), None));
    }

    #[test]
    fn maps_apple_bare_plan_and_google_keys_like_the_typescript() {
        let rows = vec![
            // A bare App Store subscription also files a monthly key.
            row("pro", "com.app.monthly", "subscription", "app_store"),
            row("ad_free", "com.app.monthly", "non_consumable", "app_store"),
            // A billing plan other than up-front is served under `product:plan` only.
            row("pro", "com.app.sub:yearly", "subscription", "app_store"),
            // Up-front is the bare product.
            row(
                "pro",
                "com.app.upfront:upFront",
                "subscription",
                "app_store",
            ),
            // Archived products keep mapping; consumables never do.
            row("pro", "com.app.old", "non_consumable", "app_store"),
            row("pro", "coins_100", "consumable", "app_store"),
            // Google: the bare key is created by the bare row and keeps its shape.
            row("pro", "play_sub", "subscription", "play_store"),
            row("ad_free", "play_sub:yearly", "subscription", "play_store"),
        ];
        let mapping = product_entitlement_mapping_document(&rows).product_entitlement_mapping;
        let keys: Vec<&str> = mapping.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "com.app.monthly",
                "com.app.monthly:monthly",
                "com.app.old",
                "com.app.sub:yearly",
                "com.app.upfront",
                "play_sub",
                "play_sub:yearly",
            ]
        );
        assert_eq!(mapping["com.app.monthly"].entitlements, ["pro", "ad_free"]);
        assert_eq!(
            mapping["com.app.monthly:monthly"].base_plan_id.as_deref(),
            Some("monthly")
        );
        assert_eq!(
            mapping["com.app.monthly:monthly"].entitlements,
            ["pro", "ad_free"]
        );
        assert_eq!(
            mapping["com.app.upfront"].base_plan_id.as_deref(),
            Some("upFront")
        );
        assert_eq!(
            mapping["com.app.sub:yearly"].base_plan_id.as_deref(),
            Some("yearly")
        );
        assert!(!keys.contains(&"com.app.sub"));
        // The Google bare key was created first without a plan and keeps that shape.
        assert_eq!(mapping["play_sub"].base_plan_id, None);
        assert_eq!(mapping["play_sub"].entitlements, ["pro", "ad_free"]);
        assert_eq!(
            mapping["play_sub:yearly"].base_plan_id.as_deref(),
            Some("yearly")
        );
        assert_eq!(mapping["play_sub:yearly"].entitlements, ["ad_free"]);
        assert!(!keys.contains(&"coins_100"));
    }

    #[test]
    fn a_bare_google_subscription_created_by_a_plan_row_keeps_the_plan_id() {
        let mapping = product_entitlement_mapping_document(&[row(
            "pro",
            "play_sub:yearly",
            "subscription",
            "play_store",
        )])
        .product_entitlement_mapping;
        // `entry` is shared by both keys, so the bare product carries the plan too.
        assert_eq!(mapping["play_sub"].base_plan_id.as_deref(), Some("yearly"));
    }

    #[test]
    fn fills_locales_from_the_default_and_drops_empty_overrides() {
        let localizations = json!({
            "en_US": { "title": "Go Pro", "cta": "Buy" },
            "fr_FR": { "title": "", "cta": "Acheter", "extra": "" },
        });
        let filled = fill_locales(Some(&localizations), "en_US");
        assert_eq!(
            filled["fr_FR"],
            json!({ "title": "Go Pro", "cta": "Acheter", "extra": "" })
        );
        assert_eq!(filled["en_US"], json!({ "title": "Go Pro", "cta": "Buy" }));
        // No localizations at all: an empty object, not the default locale.
        assert!(fill_locales(None, "en_US").is_empty());
    }

    #[test]
    fn javascript_truthiness_matches_the_typescript_guards() {
        assert!(!is_truthy(&Value::Null));
        assert!(!is_truthy(&json!(false)));
        assert!(!is_truthy(&json!(0)));
        assert!(!is_truthy(&json!("")));
        assert!(is_truthy(&json!({})));
        assert!(is_truthy(&json!([])));
        assert!(is_truthy(&json!("x")));
    }

    #[test]
    fn ui_localizations_start_with_english_and_stay_in_order() {
        let localizations = ui_localizations(&["fr_FR".to_owned(), "en_US".to_owned()]);
        let keys: Vec<&str> = localizations.keys().map(String::as_str).collect();
        assert_eq!(keys, ["en_US", "fr_FR"]);
        let english = localizations["en_US"].as_object().unwrap();
        assert_eq!(english.len(), 45);
        assert_eq!(english["percent"], json!("%d%%"));
        assert_eq!(english["num_day_zero"], json!("%d days"));
        assert_eq!(english["num_day_one"], json!("%d day"));
        assert_eq!(english["annual_short"], json!("yr"));
        let french = localizations["fr_FR"].as_object().unwrap();
        assert_eq!(french["num_month_one"], json!("%d mois"));
        assert_eq!(french["monthly"], json!("mensuel"));
        assert_eq!(french["num_years_short"], json!("%d an"));
    }

    #[test]
    fn every_language_table_matches_the_typescript_words() {
        let russian = locales::variable_words("ru_RU");
        assert_eq!(russian["num_month_zero"], json!("%d месяца"));
        assert_eq!(russian["num_month_one"], json!("%d месяц"));
        assert_eq!(russian["num_month_few"], json!("%d месяца"));
        assert_eq!(russian["num_month_many"], json!("%d месяцев"));
        assert_eq!(russian["num_month_other"], json!("%d месяца"));
        let traditional = locales::variable_words("zh_Hant_TW");
        assert_eq!(traditional["month_short"], json!("月"));
        assert_eq!(traditional["free_price"], json!("免費"));
        assert_eq!(traditional["num_week_one"], json!("%d 週"));
        // Unknown locales, and any other Chinese locale, get English or Simplified Chinese.
        assert_eq!(
            locales::variable_words("xx_YY"),
            locales::variable_words("en_US")
        );
        assert_eq!(
            locales::variable_words("zh_CN")["free_price"],
            json!("免费")
        );
        assert_eq!(locales::variable_words("pt-BR")["monthly"], json!("mensal"));
        assert_eq!(locales::variable_words("de")["year"], json!("Jahr"));
    }

    #[test]
    fn brand_presets_are_validated_and_normalized_like_zod() {
        let raw = json!({
            "color_presets": [
                { "key": "primary", "name": " Primary ", "light": "#FFCC00", "dark": "#001122" },
                { "key": "plain", "name": "Plain", "light": "#123456", "dark": null },
            ],
            "gradient_presets": [
                { "key": "sky", "name": "Sky", "type": "linear", "degrees": 45,
                  "points": [{ "color": "#032400", "percent": 0 }, { "color": "#090979FF", "percent": 100 }],
                  "dark_points": null },
                { "key": "sun", "name": "Sun", "type": "radial",
                  "points": [{ "color": "#FFFFFF", "percent": 0 }, { "color": "#000000", "percent": 100 }] },
            ],
        });
        let colors = brand_colors(Some(&raw));
        assert_eq!(
            colors["primary"],
            json!({
                "light": { "type": "hex", "value": "#ffcc00ff" },
                "dark": { "type": "hex", "value": "#001122ff" },
            })
        );
        // A color with no dark side serves its light side in dark mode.
        assert_eq!(
            colors["plain"],
            json!({
                "light": { "type": "hex", "value": "#123456ff" },
                "dark": { "type": "hex", "value": "#123456ff" },
            })
        );
        assert_eq!(
            colors["sky"],
            json!({
                "light": { "type": "linear", "degrees": 45, "points": [
                    { "color": "#032400ff", "percent": 0 },
                    { "color": "#090979ff", "percent": 100 },
                ] },
                "dark": { "type": "linear", "degrees": 45, "points": [
                    { "color": "#032400ff", "percent": 0 },
                    { "color": "#090979ff", "percent": 100 },
                ] },
            })
        );
        assert_eq!(
            colors["sun"],
            json!({
                "light": { "type": "radial", "points": [
                    { "color": "#ffffffff", "percent": 0 },
                    { "color": "#000000ff", "percent": 100 },
                ] },
                "dark": { "type": "radial", "points": [
                    { "color": "#ffffffff", "percent": 0 },
                    { "color": "#000000ff", "percent": 100 },
                ] },
            })
        );

        // One invalid preset empties the whole brand, like a failing `safeParse`.
        for raw in [
            json!({ "color_presets": [{ "key": "Bad Key", "name": "x", "light": "#fff" }] }),
            json!({ "color_presets": [{ "key": "a", "name": "", "light": "#ffffff" }] }),
            json!({ "color_presets": [{ "key": "a", "name": "x", "light": "#ffffff" }],
                    "gradient_presets": [{ "key": "a", "name": "x", "type": "radial",
                                           "points": [{ "color": "#ffffff", "percent": 0 }] }] }),
            json!({ "color_presets": "primary" }),
            json!({ "color_presets": [{ "key": "a", "name": "x", "light": "#ffffff", "dark": "#ffffff00", "extra": 1 }],
                    "unexpected": true }),
        ] {
            let colors = brand_colors(Some(&raw));
            // The last one is valid: unknown keys are stripped, not refused.
            if raw.get("unexpected").is_some() {
                assert_eq!(colors.len(), 1, "{raw}");
            } else {
                assert!(colors.is_empty(), "{raw}");
            }
        }
        assert!(brand_colors(None).is_empty());
        assert!(brand_colors(Some(&Value::Null)).is_empty());
    }

    #[test]
    fn decodes_uri_components_like_decode_uri_component() {
        assert_eq!(decode_uri_component("plain").unwrap(), "plain");
        assert_eq!(decode_uri_component("a%20b").unwrap(), "a b");
        assert_eq!(decode_uri_component("caf%C3%A9").unwrap(), "café");
        assert_eq!(decode_uri_component("a+b").unwrap(), "a+b");
        // A lone percent or an invalid escape throws in JavaScript.
        for malformed in ["100%", "%zz", "%", "%C3", "a%2"] {
            assert!(
                matches!(
                    decode_uri_component(malformed),
                    Err(SdkError::MalformedAppUserId)
                ),
                "{malformed}"
            );
        }
    }

    #[test]
    fn request_origin_follows_the_typescript_proxy_rules() {
        let mut headers = HeaderMap::new();
        let uri: Uri = "/v1/offerings".parse().unwrap();
        assert_eq!(request_origin(&headers, &uri), "");

        headers.insert(header::HOST, HeaderValue::from_static("localhost:8080"));
        assert_eq!(request_origin(&headers, &uri), "http://localhost:8080");

        headers.insert(header::HOST, HeaderValue::from_static("up.vocostar.com"));
        assert_eq!(request_origin(&headers, &uri), "https://up.vocostar.com");

        headers.insert(
            "x-forwarded-host",
            HeaderValue::from_static("up.vocostar.com, edge.internal"),
        );
        headers.insert("x-forwarded-proto", HeaderValue::from_static("HTTP"));
        assert_eq!(request_origin(&headers, &uri), "http://up.vocostar.com");

        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        assert_eq!(request_origin(&headers, &uri), "https://up.vocostar.com");

        headers.insert("x-forwarded-host", HeaderValue::from_static(" "));
        headers.insert("x-forwarded-proto", HeaderValue::from_static(""));
        headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:8787"));
        assert_eq!(request_origin(&headers, &uri), "http://127.0.0.1:8787");
    }

    #[test]
    fn loopback_hosts_match_the_typescript_regex() {
        for host in [
            "localhost",
            "localhost:3000",
            "app.localhost:8080",
            "127.0.0.1",
            "127.1.2.3:9",
            "[::1]",
            "[::1]:8787",
            "LOCALHOST:80",
        ] {
            assert!(is_loopback(host), "{host}");
        }
        for host in [
            "up.vocostar.com",
            "128.0.0.1",
            "127.0.0.1.example.com",
            "[::2]",
            "[::1]x:80",
            "localhost.evil.test",
        ] {
            assert!(!is_loopback(host), "{host}");
        }
    }

    #[test]
    fn fonts_omit_absent_meta_fields() {
        let fonts = vec![FontAssetRow {
            id: "font_1".to_owned(),
            object_name: "inter.ttf".to_owned(),
            meta: json!({ "name": "Inter", "family_name": "Inter", "hash": "abc" }),
        }];
        let out = fonts_json(&fonts, "https://api.test/assets/proj_1");
        assert_eq!(
            out["font_font_1"],
            json!({
                "ios": { "type": "name", "value": "Inter", "family": "Inter",
                         "url": "https://api.test/assets/proj_1/inter.ttf", "hash": "abc" },
                "android": { "type": "name", "value": "Inter", "family": "Inter",
                             "url": "https://api.test/assets/proj_1/inter.ttf", "hash": "abc" },
                "web": { "type": "name", "value": "Inter", "family": "Inter",
                         "url": "https://api.test/assets/proj_1/inter.ttf", "hash": "abc" },
            })
        );
        let out = fonts_json(
            &[FontAssetRow {
                id: "font_2".to_owned(),
                object_name: "broken.ttf".to_owned(),
                meta: json!({ "name": "Broken" }),
            }],
            "",
        );
        assert_eq!(
            out["font_font_2"]["ios"],
            json!({ "type": "name", "value": "Broken", "url": "/broken.ttf" })
        );
        assert!(out["font_font_2"]["ios"].get("hash").is_none());
        assert!(out["font_font_2"]["ios"].get("family").is_none());
    }
}
