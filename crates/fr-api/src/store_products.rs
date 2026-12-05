//! Store product listings, the price cache and the import (`prd/catalog/PRD.md` "Import from
//! store", "Store prices and status").
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/store-import.ts` (both routes, `Import`, `in_catalog`, the 201);
//! - `apps/server/src/services/store-import.ts` (`listStoreProducts`, `catalogOf`, `catalogMatch`,
//!   `importStoreProducts`, `projectEntitlements`, every store listing and its notes);
//! - `apps/server/src/services/store-prices.ts` (`readStorePrices`, `saveListings`,
//!   `recordFailure`, `refreshStorePrices`, `decimalMicros`, `basePrice`, `basePlanPrices`,
//!   `fromConnect`);
//! - `apps/server/src/stores/apple/connect.ts` (`listAppStore`'s error rules) over the ported
//!   `fr-stores::apple::connect` client;
//! - `apps/server/src/stores/google/api.ts` (`playTitle`, `playSubscription`, `playOneTime`,
//!   `playInAppProduct`, `fromPlay`) over the ported `PlayApi`;
//! - `apps/server/src/stores/stripe/api.ts` (`listAll`, ported as `StripeCatalog`) and
//!   `store-import.ts`'s `listStripe` (`intervalLabel`, `stripeDuration`, `fromStripe`);
//! - `apps/server/src/stores/galaxy/api.ts` (`items`) and `store-import.ts`'s `listGalaxy`;
//! - `apps/server/src/services/store-import.ts`'s `listPaddle` over the ported
//!   `fr-stores::paddle` client (`cycleDuration` from `stores/paddle/map.ts`).
//!
//! Wire rules kept exactly:
//! - `GET …/store_products` is a list of `store_product_listing` objects with `in_catalog` and the
//!   matched `product_id`, plus `app_id`, `store` and `warnings`;
//! - `POST …/store_products/actions/import` creates the chosen products, leaves what the catalog
//!   already has, attaches the chosen entitlements, and answers 201 when it created one and 200
//!   otherwise; every selection is reported (`not_in_store`, `not_importable`);
//! - `POST …/store_prices/actions/refresh` reads the store and writes the same `store_listings` and
//!   `store_listing_syncs` rows `refreshStorePrices` writes, then answers the cached rows;
//! - the refusals are `v2StoreError`'s: `unsupported`/`credentials` are 422
//!   `unprocessable_entity_error`, `invalid` is 422 `store_error`, and a store that is down is a
//!   retryable 422 `store_error`; an unknown app is 404, a missing scope 403, a missing session 401.
//!
//! Known gaps, recorded in the block report:
//! - App Store Connect, Play, Stripe, Paddle and Galaxy reads need the deployment's transport seam
//!   (`AppleGateway`, `PlayGateway` + `PlayTokenSource`, `StripeGateway`, `PaddleGateway`,
//!   `GalaxyGateway`); without one the read is a retryable `unavailable` 422, never a made-up
//!   listing;
//! - the App Store price read is sequential instead of four-at-a-time (`inBatches`); the rows it
//!   writes are the same;
//! - a sealed map that cannot be opened is a `credentials` 422 on every store here. The TypeScript
//!   answers 500 for Stripe, whose `listStripe` does not catch `withStoreSecrets`; treating an
//!   unreadable key as a setup problem on every store is deliberate.

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use fr_db::catalog_v2::{AppCatalogRow, ProductCatalogRow};
use fr_db::store_listings::{self as db, NewStoreListing};
use fr_stores::apple::connect::{ConnectCredentials, ConnectError, ConnectErrorKind};
use fr_stores::galaxy::GalaxyErrorKind;
use fr_stores::google::api::{
    GoogleApiError, GoogleErrorKind, PlayBasePlan, PlayInAppProduct, PlayListing,
    PlayOneTimeProduct, PlaySubscription,
};
use fr_stores::stripe::StripeErrorKind;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::product_edits::{self as editor, Priced};
use crate::stripe_client::StripeFailure;
use crate::v2::{
    self, V2Error, authorize, authorize_principal, database, list_of, read_json, utf16_len,
    zod_issue, zod_type,
};

/// The routes this module owns (merged by `crate::router_with_state`).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/store_products",
            get(store_products),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/store_products/actions/import",
            post(import_store_products),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/store_prices/actions/refresh",
            post(store_prices_refresh),
        )
}

/// `PRICE_STORES`: the stores whose prices FullRevenue reads.
const PRICE_STORES: [&str; 3] = ["app_store", "mac_app_store", "play_store"];
const APPLE: [&str; 2] = ["app_store", "mac_app_store"];
/// `MAX_ITEMS`.
const MAX_ITEMS: usize = 5000;
/// `PLAY_READ_PERMISSION`.
const PLAY_READ_PERMISSION: &str = "\"View app information and download bulk reports (read-only)\"";
/// `STRIPE_PERMISSION`.
const STRIPE_PERMISSION: &str =
    "the \"Products\" permission set to Read (it covers products and prices)";
/// `listSubscriptions`' default page cap: 100 items a page, 25 pages.
const PLAY_MAX_PAGES: usize = 25;
/// `items()`'s page cap.
const GALAXY_MAX_PAGES: usize = 50;

// ---- Store operation errors --------------------------------------------------------------------

/// `StoreOpError`'s kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoreOpKind {
    Credentials,
    Unavailable,
    Invalid,
    Unsupported,
}

impl StoreOpKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Credentials => "credentials",
            Self::Unavailable => "unavailable",
            Self::Invalid => "invalid",
            Self::Unsupported => "unsupported",
        }
    }
}

/// `StoreOpError`: a store failure with the vocabulary `v2StoreError` maps.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoreOpError {
    kind: StoreOpKind,
    message: String,
}

impl StoreOpError {
    fn new(kind: StoreOpKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// `v2StoreError`.
    fn v2(&self) -> V2Error {
        editor::store_failure(self.kind.as_str(), self.message.clone(), None)
    }
}

/// `str(v)`: a trimmed non-empty string.
fn trimmed(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// `String.prototype.slice(0, max)`: UTF-16 code units, as JavaScript counts them.
fn js_slice(value: &str, max: usize) -> String {
    let mut out = String::with_capacity(value.len());
    let mut units = 0usize;
    for ch in value.chars() {
        let width = ch.len_utf16();
        if units + width > max {
            break;
        }
        units += width;
        out.push(ch);
    }
    out
}

/// A store price: a territory, its currency and the amount in micros.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StorePrice {
    territory: String,
    currency: String,
    amount_micros: i64,
}

impl StorePrice {
    fn json(&self) -> Value {
        json!({
            "territory": self.territory,
            "currency": self.currency,
            "amount_micros": self.amount_micros,
        })
    }
}

/// The store's own record, kept off the wire: reading prices needs it. The Play variants box their
/// payloads (they carry every base plan or purchase option).
#[derive(Debug, Clone)]
enum StoreRef {
    AscSubscription {
        id: String,
    },
    AscIap {
        id: String,
    },
    PlaySubscription {
        subscription: Box<PlaySubscription>,
        base_plan: Box<PlayBasePlan>,
    },
    PlayOneTime {
        product: Box<PlayOneTimeProduct>,
    },
    PlayInApp {
        product: Box<PlayInAppProduct>,
    },
}

/// What web billing needs to sell a Stripe price (not in answers).
#[derive(Debug, Clone, PartialEq, Eq)]
struct StripeWebProduct {
    product: String,
    amount_minor: Option<i64>,
    currency: String,
    interval: Option<String>,
    interval_count: Option<i64>,
    trial_days: Option<i64>,
}

/// One item of a store's listing (`StoreListing` in `store-import.ts`).
#[derive(Debug, Clone)]
struct StoreListing {
    store_identifier: String,
    item_type: String,
    display_name: Option<String>,
    duration: Option<String>,
    store_state: Option<String>,
    group: Option<(String, Option<String>)>,
    price: Option<(i64, String)>,
    importable: bool,
    note: Option<String>,
    stripe: Option<StripeWebProduct>,
    reference: Option<StoreRef>,
}

/// `StoreListingResult`.
#[derive(Debug, Clone, Default)]
struct ListingResult {
    store: String,
    items: Vec<StoreListing>,
    warnings: Vec<String>,
}

impl StoreListing {
    fn new(store_identifier: impl Into<String>, item_type: impl Into<String>) -> Self {
        Self {
            store_identifier: store_identifier.into(),
            item_type: item_type.into(),
            display_name: None,
            duration: None,
            store_state: None,
            group: None,
            price: None,
            importable: true,
            note: None,
            stripe: None,
            reference: None,
        }
    }

    fn display_name(mut self, display_name: Option<String>) -> Self {
        self.display_name = display_name;
        self
    }

    fn duration(mut self, duration: Option<String>) -> Self {
        self.duration = duration;
        self
    }

    fn state(mut self, state: Option<String>) -> Self {
        self.store_state = state;
        self
    }

    fn group(mut self, group: Option<(String, Option<String>)>) -> Self {
        self.group = group;
        self
    }

    fn price(mut self, price: Option<(i64, String)>) -> Self {
        self.price = price;
        self
    }

    fn note(mut self, note: Option<String>) -> Self {
        self.note = note;
        self
    }

    fn importable(mut self, importable: bool) -> Self {
        self.importable = importable;
        self
    }

    fn stripe(mut self, stripe: Option<StripeWebProduct>) -> Self {
        self.stripe = stripe;
        self
    }

    fn reference(mut self, reference: StoreRef) -> Self {
        self.reference = Some(reference);
        self
    }

    /// The wire shape (`{object, ...shown, in_catalog, product_id}`): `stripe` and `ref` never leave
    /// the server.
    fn json(&self, in_catalog: bool, product_id: Option<&str>) -> Value {
        json!({
            "object": "store_product_listing",
            "store_identifier": self.store_identifier,
            "type": self.item_type,
            "display_name": self.display_name,
            "duration": self.duration,
            "store_state": self.store_state,
            "group": self.group.as_ref().map(|(id, name)| json!({"id": id, "name": name})),
            "price": self.price.as_ref().map(|(micros, currency)| json!({
                "amount_micros": micros,
                "currency": currency,
            })),
            "importable": self.importable,
            "note": self.note,
            "in_catalog": in_catalog,
            "product_id": product_id,
        })
    }
}

// ---- Listing -----------------------------------------------------------------------------------

/// `listStoreProducts`: what the store has for this app. Every failure is a [`StoreOpError`] the
/// route maps with `v2StoreError`.
async fn list_store_products(
    state: &AppState,
    app: &AppCatalogRow,
) -> Result<ListingResult, StoreOpError> {
    match app.app_type.as_str() {
        "app_store" | "mac_app_store" => list_app_store(state, app).await,
        "play_store" => list_play(state, app).await,
        "stripe" => list_stripe(state, app).await,
        "amazon" => Err(StoreOpError::new(
            StoreOpKind::Unsupported,
            "Amazon has no API that lists an app's in-app items, so they cannot be imported. Add \
             each product with New product: a subscription by its term SKU, a one-time product by \
             its SKU.",
        )),
        "paddle" => list_paddle(state, app).await,
        "galaxy" => list_galaxy(state, app).await,
        "roku" => Err(StoreOpError::new(
            StoreOpKind::Unsupported,
            "Roku has no API that lists a channel's products, so they cannot be imported. Add each \
             product with New product, by its product code from the Roku developer dashboard.",
        )),
        "test_store" => Err(StoreOpError::new(
            StoreOpKind::Unsupported,
            "Test Store products exist only in FullRevenue. Create them with New product.",
        )),
        other => Err(StoreOpError::new(
            StoreOpKind::Unsupported,
            format!(
                "Products can be imported from App Store Connect, Google Play, Stripe, Paddle and \
                 the Galaxy Store; this is a {other} app."
            ),
        )),
    }
}

/// `withStoreSecrets` for a listing: an unopenable map is a credentials refusal.
fn opened_app(state: &AppState, app: &AppCatalogRow) -> Result<AppCatalogRow, StoreOpError> {
    crate::store_secrets::with_store_secrets(state, app.clone())
        .map_err(|error| StoreOpError::new(StoreOpKind::Credentials, error.to_string()))
}

// ---- App Store Connect -------------------------------------------------------------------------

/// `ASC_PERIOD`.
fn apple_period(subscription_period: &str) -> Option<&'static str> {
    Some(match subscription_period {
        "ONE_WEEK" => "P1W",
        "ONE_MONTH" => "P1M",
        "TWO_MONTHS" => "P2M",
        "THREE_MONTHS" => "P3M",
        "SIX_MONTHS" => "P6M",
        "ONE_YEAR" => "P1Y",
        _ => return None,
    })
}

/// `ASC_IAP_TYPE`.
fn apple_iap_type(in_app_purchase_type: &str) -> Option<&'static str> {
    Some(match in_app_purchase_type {
        "CONSUMABLE" => "consumable",
        "NON_CONSUMABLE" => "non_consumable",
        "NON_RENEWING_SUBSCRIPTION" => "non_renewing_subscription",
        _ => return None,
    })
}

fn apple_subscription(
    subscription: &fr_stores::apple::connect::Resource,
    group: &fr_stores::apple::connect::Resource,
) -> StoreListing {
    let period = trimmed(subscription.attribute("subscriptionPeriod"));
    let duration = period.as_deref().and_then(apple_period).map(str::to_owned);
    let note = match (&period, &duration) {
        (Some(period), None) => Some(format!(
            "App Store Connect reports the period {period}, which FullRevenue does not know. Set the \
             duration after importing."
        )),
        (None, _) => Some(
            "No duration is set in App Store Connect yet. Set it after importing; MRR uses it."
                .to_owned(),
        ),
        _ => None,
    };
    StoreListing::new(
        subscription.attribute("productId").unwrap_or_default(),
        "subscription",
    )
    .display_name(trimmed(subscription.attribute("name")))
    .duration(duration)
    .state(trimmed(subscription.attribute("state")))
    .group(Some((
        group.id.clone(),
        trimmed(group.attribute("referenceName")),
    )))
    .note(note)
    .reference(StoreRef::AscSubscription {
        id: subscription.id.clone(),
    })
}

fn apple_iap(purchase: &fr_stores::apple::connect::Resource) -> StoreListing {
    let kind = trimmed(purchase.attribute("inAppPurchaseType"));
    let item_type = kind
        .as_deref()
        .and_then(apple_iap_type)
        .unwrap_or("non_consumable");
    let note = match &kind {
        Some(kind) if apple_iap_type(kind).is_none() => Some(format!(
            "App Store Connect reports the type {kind}; it is imported as non-consumable. Change the \
             type after importing if needed."
        )),
        _ => None,
    };
    StoreListing::new(
        purchase.attribute("productId").unwrap_or_default(),
        item_type,
    )
    .display_name(trimmed(purchase.attribute("name")))
    .state(trimmed(purchase.attribute("state")))
    .note(note)
    .reference(StoreRef::AscIap {
        id: purchase.id.clone(),
    })
}

/// `endsWith` one of the sentence enders, then the TypeScript's `said.replace(/[^.]$/, "$&.")`.
fn ensure_period(message: &str) -> String {
    if message.ends_with(['.', '!', '?']) {
        message.to_owned()
    } else {
        format!("{message}.")
    }
}

/// `listAppStore`'s error rules: an unreadable `.p8`, an In-App Purchase key where a team key is
/// needed, an App Manager role that is missing, and Apple being down.
fn connect_listing_error(
    app: &AppCatalogRow,
    credentials: &ConnectCredentials,
    error: &ConnectError,
) -> StoreOpError {
    let _ = app;
    match error.kind {
        ConnectErrorKind::Credentials if error.status == 0 => StoreOpError::new(
            StoreOpKind::Credentials,
            format!(
                "{} Save the .p8 file of a team key with the App Manager role in the app's App \
                 Store Connect API key section.",
                error.message
            ),
        ),
        ConnectErrorKind::Credentials => {
            let iap_key_id = trimmed(
                app.credentials
                    .get("subscription_key_id")
                    .and_then(Value::as_str),
            )
            .or_else(|| trimmed(app.credentials.get("key_id").and_then(Value::as_str)));
            if error.status == 401 && iap_key_id.as_deref() == Some(credentials.key_id.as_str()) {
                return StoreOpError::new(
                    StoreOpKind::Credentials,
                    format!(
                        "The App Store Connect API key saved for this app is its In-App Purchase \
                         key (key ID {}), and App Store Connect does not accept In-App Purchase \
                         keys. Create a team key with the App Manager role under Users and Access → \
                         Integrations → App Store Connect API, and save it in the app's App Store \
                         Connect API key section.",
                        credentials.key_id
                    ),
                );
            }
            let prefix = "App Store Connect refused the API key (";
            let suffix = "). It needs the App Manager role.";
            let said = error
                .message
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_suffix(suffix))
                .unwrap_or(&error.message);
            let iap_note = if error.status == 401 {
                " An In-App Purchase key (a SubscriptionKey_….p8 file) only works with the App \
                 Store Server API and cannot read the product list."
            } else {
                ""
            };
            StoreOpError::new(
                StoreOpKind::Credentials,
                format!(
                    "App Store Connect refused the API key ({}). Reading in-app purchases and \
                     subscriptions needs a team key with the App Manager role (Users and Access → \
                     Integrations → App Store Connect API); a Developer or Finance key is not \
                     enough.{iap_note} Apple said: {}",
                    if error.status == 0 {
                        "no answer".to_owned()
                    } else {
                        error.status.to_string()
                    },
                    ensure_period(said)
                ),
            )
        }
        ConnectErrorKind::Conflict => {
            StoreOpError::new(StoreOpKind::Invalid, error.message.clone())
        }
        ConnectErrorKind::Invalid => StoreOpError::new(StoreOpKind::Invalid, error.message.clone()),
        ConnectErrorKind::Unavailable => {
            StoreOpError::new(StoreOpKind::Unavailable, error.message.clone())
        }
    }
}

/// `listAppStore`: the bundle id's app, its subscription groups and their subscriptions, then the
/// in-app purchases.
async fn list_app_store(
    state: &AppState,
    row: &AppCatalogRow,
) -> Result<ListingResult, StoreOpError> {
    let app = opened_app(state, row)?;
    let Some(credentials) = fr_stores::apple::connect::connect_credentials(&app.credentials) else {
        return Err(StoreOpError::new(
            StoreOpKind::Credentials,
            "Importing from App Store Connect needs the app's App Store Connect API key (a team key \
             with the App Manager role): add the .p8 file, its key ID and the issuer ID in the \
             app's settings. The In-App Purchase key cannot read the product list.",
        ));
    };
    let bundle_id = app.bundle_id.clone().unwrap_or_default();
    if bundle_id.trim().is_empty() {
        return Err(StoreOpError::new(
            StoreOpKind::Credentials,
            "The app has no bundle ID. Add it in the app's settings.",
        ));
    }
    let Some(api) = crate::apple_client::connect_client(state, credentials.clone()) else {
        return Err(StoreOpError::new(
            StoreOpKind::Unavailable,
            "No App Store Connect transport is configured for this deployment.",
        ));
    };
    let mapped = |error: ConnectError| connect_listing_error(&app, &credentials, &error);
    let mut warnings: Vec<String> = Vec::new();
    let mut items: Vec<StoreListing> = Vec::new();
    let Some(asc_app) = api.app_by_bundle_id(&bundle_id).await.map_err(mapped)? else {
        return Err(StoreOpError::new(
            StoreOpKind::Invalid,
            format!(
                "App Store Connect has no app with bundle ID {bundle_id} that this API key can \
                 see. Check the bundle ID, or use a key from the team that owns the app."
            ),
        ));
    };
    let groups = api.subscription_groups(&asc_app.id).await.map_err(mapped)?;
    if groups.truncated {
        warnings.push(
            "App Store Connect has more subscription groups than FullRevenue reads at once; only the \
             first 5,000 are listed."
                .to_owned(),
        );
    }
    for group in &groups.data {
        let subscriptions = api.subscriptions(&group.id).await.map_err(mapped)?;
        if subscriptions.truncated {
            warnings.push(format!(
                "Only the first 5,000 subscriptions of the group {} are listed.",
                group.attribute("referenceName").unwrap_or(&group.id)
            ));
        }
        for subscription in subscriptions.sorted_by_group_level() {
            items.push(apple_subscription(subscription, group));
        }
    }
    let purchases = api.in_app_purchases(&asc_app.id).await.map_err(mapped)?;
    if purchases.truncated {
        warnings.push("Only the first 5,000 in-app purchases are listed.".to_owned());
    }
    for purchase in &purchases.data {
        items.push(apple_iap(purchase));
    }
    items.retain(|item| !item.store_identifier.is_empty());
    items.truncate(MAX_ITEMS);
    Ok(ListingResult {
        store: app.app_type.clone(),
        items,
        warnings,
    })
}

/// `fromConnect` for the price read (`store-prices.ts`).
fn connect_price_error(error: &ConnectError) -> StoreOpError {
    match error.kind {
        ConnectErrorKind::Credentials if error.status == 0 => StoreOpError::new(
            StoreOpKind::Credentials,
            format!(
                "{} Save the .p8 file of a team key with the App Manager role in the app's App \
                 Store Connect API key section.",
                error.message
            ),
        ),
        ConnectErrorKind::Credentials => StoreOpError::new(
            StoreOpKind::Credentials,
            format!(
                "App Store Connect refused the API key ({}). Reading and changing prices needs a \
                 team key with the App Manager role (Users and Access → Integrations → App Store \
                 Connect API). An In-App Purchase key (a SubscriptionKey_….p8 file) only works with \
                 the App Store Server API and cannot read prices.",
                error.status
            ),
        ),
        ConnectErrorKind::Conflict | ConnectErrorKind::Invalid => {
            StoreOpError::new(StoreOpKind::Invalid, error.message.clone())
        }
        ConnectErrorKind::Unavailable => {
            StoreOpError::new(StoreOpKind::Unavailable, error.message.clone())
        }
    }
}

// ---- Google Play -------------------------------------------------------------------------------

/// `playTitle`: the English title when there is one, else the first listing's.
fn play_title(listings: Option<&Vec<PlayListing>>) -> Option<String> {
    let listings = listings.filter(|listings| !listings.is_empty())?;
    let pick = listings
        .iter()
        .find(|listing| listing.language_code.as_deref() == Some("en-US"))
        .or_else(|| {
            listings.iter().find(|listing| {
                listing
                    .language_code
                    .as_deref()
                    .is_some_and(|code| code.starts_with("en"))
            })
        })
        .or_else(|| listings.first())?;
    trimmed(pick.title.as_deref())
}

/// `fromPlay`: Google's error vocabulary in the store-operation one.
fn play_error(error: &GoogleApiError) -> StoreOpError {
    match error.kind {
        GoogleErrorKind::Credentials if error.status == 403 => StoreOpError::new(
            StoreOpKind::Credentials,
            format!(
                "Google Play refused the service account (403). Listing products needs the \
                 {PLAY_READ_PERMISSION} permission for this app: Play Console → Users and \
                 permissions → the service account → App permissions. Google said: {}",
                error.message.replace(
                    ". Grant the service account access to this app in Play Console.",
                    "."
                )
            ),
        ),
        GoogleErrorKind::Credentials => StoreOpError::new(
            StoreOpKind::Credentials,
            format!("Google Play refused the service account: {}", error.message),
        ),
        GoogleErrorKind::Transient => StoreOpError::new(
            StoreOpKind::Unavailable,
            format!("Google Play could not be reached: {}", error.message),
        ),
        _ => StoreOpError::new(
            StoreOpKind::Invalid,
            format!("Google Play refused the request: {}", error.message),
        ),
    }
}

fn play_subscription(subscription: &PlaySubscription) -> Vec<StoreListing> {
    if subscription.archived.unwrap_or(false) {
        return Vec::new();
    }
    let title = play_title(subscription.listings.as_ref());
    let plans = subscription.base_plans.clone().unwrap_or_default();
    if plans.is_empty() {
        return vec![
            StoreListing::new(subscription.product_id.clone(), "subscription")
                .display_name(title.clone())
                .group(Some((subscription.product_id.clone(), title.clone())))
                .importable(false)
                .note(Some(
                    "This subscription has no base plan yet. Add one in Play Console, then import \
                     it as subscription:base_plan."
                        .to_owned(),
                )),
        ];
    }
    let plan_count = plans.len();
    plans
        .iter()
        .map(|base_plan| {
            let period = base_plan
                .auto_renewing_base_plan_type
                .as_ref()
                .and_then(|plan| plan.billing_period_duration.clone())
                .or_else(|| {
                    base_plan
                        .prepaid_base_plan_type
                        .as_ref()
                        .and_then(|plan| plan.billing_period_duration.clone())
                })
                .or_else(|| {
                    base_plan
                        .installments_base_plan_type
                        .as_ref()
                        .and_then(|plan| plan.billing_period_duration.clone())
                });
            let display_name = title.as_ref().map(|title| {
                if plan_count > 1 {
                    format!("{title} ({})", base_plan.base_plan_id)
                } else {
                    title.clone()
                }
            });
            let note = if base_plan.prepaid_base_plan_type.is_some() {
                Some("Prepaid base plan: it does not renew by itself.".to_owned())
            } else if base_plan.installments_base_plan_type.is_some() {
                Some("Installment base plan.".to_owned())
            } else {
                None
            };
            StoreListing::new(
                format!("{}:{}", subscription.product_id, base_plan.base_plan_id),
                "subscription",
            )
            .display_name(display_name)
            .duration(period.filter(|period| iso_period(period)))
            .state(base_plan.state.clone())
            .group(Some((subscription.product_id.clone(), title.clone())))
            .note(note)
            .reference(StoreRef::PlaySubscription {
                subscription: Box::new(subscription.clone()),
                base_plan: Box::new(base_plan.clone()),
            })
        })
        .collect()
}

/// `/^P(?=\d)(?:\d+Y)?(?:\d+M)?(?:\d+W)?(?:\d+D)?$/`.
fn iso_period(period: &str) -> bool {
    let Some(rest) = period.strip_prefix('P') else {
        return false;
    };
    if !rest.starts_with(|ch: char| ch.is_ascii_digit()) {
        return false;
    }
    let mut chars = rest.chars().peekable();
    let mut seen = BTreeSet::new();
    while let Some(ch) = chars.next() {
        if !ch.is_ascii_digit() {
            return false;
        }
        while chars.peek().is_some_and(|ch| ch.is_ascii_digit()) {
            chars.next();
        }
        let Some(unit) = chars.next() else {
            return false;
        };
        if !matches!(unit, 'Y' | 'M' | 'W' | 'D') || !seen.insert(unit) {
            return false;
        }
    }
    true
}

fn play_one_time(product: &PlayOneTimeProduct) -> StoreListing {
    let options = product.purchase_options.clone().unwrap_or_default();
    let active = options
        .iter()
        .any(|option| option.state.as_deref() == Some("ACTIVE"));
    let legacy = options.iter().any(|option| {
        option
            .buy_option
            .as_ref()
            .and_then(|buy| buy.get("legacyCompatible"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    });
    let state = if active {
        Some("ACTIVE".to_owned())
    } else {
        options.first().and_then(|option| option.state.clone())
    };
    let note = if !options.is_empty() && !legacy {
        Some(
            "No purchase option is marked backwards compatible in Play Console; SDK versions that \
             predate purchase options cannot buy it."
                .to_owned(),
        )
    } else {
        None
    };
    StoreListing::new(product.product_id.clone(), "one_time")
        .display_name(play_title(product.listings.as_ref()))
        .state(state)
        .note(note)
        .reference(StoreRef::PlayOneTime {
            product: Box::new(product.clone()),
        })
}

fn play_in_app_product(product: &PlayInAppProduct) -> StoreListing {
    let title = {
        let listings = product.listings.as_ref();
        let pick = product
            .default_language
            .as_deref()
            .and_then(|language| listings.and_then(|listings| listings.get(language)))
            .or_else(|| listings.and_then(|listings| listings.get("en-US")))
            .or_else(|| listings.and_then(|listings| listings.values().next()));
        trimmed(pick.and_then(|listing| listing.title.as_deref()))
    };
    let state = product.status.as_deref().map(str::to_uppercase);
    StoreListing::new(product.sku.clone(), "one_time")
        .display_name(title)
        .state(state)
        .reference(StoreRef::PlayInApp {
            product: Box::new(product.clone()),
        })
}

/// `listPlay`: every subscription with its base plans, then the one-time products (or, on an older
/// Play setup, the legacy in-app products).
async fn list_play(state: &AppState, row: &AppCatalogRow) -> Result<ListingResult, StoreOpError> {
    let app = opened_app(state, row)?;
    if !fr_stores::google::api::has_service_account(&app.credentials) {
        return Err(StoreOpError::new(
            StoreOpKind::Credentials,
            format!(
                "Importing from Google Play needs the app's service account JSON, with the \
                 {PLAY_READ_PERMISSION} permission in Play Console. Add it in the app's settings."
            ),
        ));
    }
    let reader = crate::google_client::PlayReader::for_catalog_app(state, &app)
        .await
        .map_err(|error| play_error(&error))?;
    let mut items: Vec<StoreListing> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let subscriptions = reader
        .api()
        .list_subscriptions(reader.auth(), PLAY_MAX_PAGES)
        .await
        .map_err(|error| play_error(&error))?;
    if subscriptions.truncated {
        warnings.push("Only the first 2,500 Google Play subscriptions are listed.".to_owned());
    }
    for subscription in &subscriptions.items {
        items.extend(play_subscription(subscription));
    }
    let one_time: Vec<StoreListing> = match reader
        .api()
        .list_one_time_products(reader.auth(), PLAY_MAX_PAGES)
        .await
    {
        Ok(listed) => {
            if listed.truncated {
                warnings.push(
                    "Only the first 2,500 Google Play one-time products are listed.".to_owned(),
                );
            }
            listed.items.iter().map(play_one_time).collect()
        }
        // Older Play setups without the one-time products API: the legacy in-app products list has
        // the same products.
        Err(error) if error.status == 404 || error.status == 400 => {
            let listed = reader
                .api()
                .list_in_app_products(reader.auth(), PLAY_MAX_PAGES)
                .await
                .map_err(|error| play_error(&error))?;
            if listed.truncated {
                warnings.push(
                    "Only the first 2,500 Google Play in-app products are listed.".to_owned(),
                );
            }
            listed
                .items
                .iter()
                .filter(|product| product.purchase_type.as_deref() != Some("subscription"))
                .map(play_in_app_product)
                .collect()
        }
        Err(error) => return Err(play_error(&error)),
    };
    items.extend(one_time);
    items.truncate(MAX_ITEMS);
    Ok(ListingResult {
        store: "play_store".to_owned(),
        items,
        warnings,
    })
}

// ---- Stripe ------------------------------------------------------------------------------------

/// `StripeProductObj`: only what the listing reads.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct StripeProductItem {
    id: String,
    name: Option<String>,
    #[serde(deserialize_with = "optional_id")]
    default_price: Option<String>,
}

impl fr_stores::stripe::HasId for StripeProductItem {
    fn id(&self) -> &str {
        &self.id
    }
}

/// `StripePriceObj`: only what the listing reads.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct StripePriceItem {
    id: String,
    #[serde(deserialize_with = "optional_id")]
    product: Option<String>,
    unit_amount: Option<i64>,
    currency: String,
    nickname: Option<String>,
    billing_scheme: Option<String>,
    recurring: Option<StripeRecurringItem>,
}

impl fr_stores::stripe::HasId for StripePriceItem {
    fn id(&self) -> &str {
        &self.id
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct StripeRecurringItem {
    interval: Option<String>,
    interval_count: Option<i64>,
    usage_type: Option<String>,
    trial_period_days: Option<i64>,
}

/// A Stripe reference is either an id or the expanded object (`{"id": …}`).
fn optional_id<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id),
        Some(Value::Object(map)) => map.get("id").and_then(Value::as_str).map(str::to_owned),
        _ => None,
    })
}

/// `fromStripe`.
fn stripe_error(error: &StripeFailure) -> StoreOpError {
    match error {
        StripeFailure::Api(api) => match api.kind {
            StripeErrorKind::Credentials => {
                let named = api.message.contains("rak_product_read")
                    || api.message.contains("rak_price_read")
                    || api.message.contains("rak_plan_read")
                    || api.status == 403;
                StoreOpError::new(
                    StoreOpKind::Credentials,
                    if named {
                        format!(
                            "Stripe refused the restricted key ({}). Listing products needs \
                             {STRIPE_PERMISSION}. Stripe said: {}",
                            api.status, api.message
                        )
                    } else {
                        format!(
                            "Stripe refused the key ({}). Check the app's restricted key. Stripe \
                             said: {}",
                            api.status, api.message
                        )
                    },
                )
            }
            StripeErrorKind::Transient => StoreOpError::new(
                StoreOpKind::Unavailable,
                format!("Stripe could not be reached: {}", api.message),
            ),
            _ => StoreOpError::new(
                StoreOpKind::Invalid,
                format!("Stripe refused the request: {}", api.message),
            ),
        },
        StripeFailure::NoKey(message) => {
            StoreOpError::new(StoreOpKind::Credentials, message.clone())
        }
        StripeFailure::Sealed => StoreOpError::new(
            StoreOpKind::Credentials,
            "The Stripe key of this app could not be opened.",
        ),
    }
}

/// `intervalLabel`.
fn interval_label(interval: Option<&str>, count: Option<i64>) -> String {
    let count = count.unwrap_or(1);
    let Some(interval) = interval else {
        return "one-time".to_owned();
    };
    if count == 1 {
        return match interval {
            "day" => "daily",
            "week" => "weekly",
            "month" => "monthly",
            "year" => "yearly",
            other => other,
        }
        .to_owned();
    }
    format!("every {count} {interval}s")
}

/// `stripeDuration`.
fn stripe_duration(interval: Option<&str>, count: Option<i64>) -> Option<String> {
    let count = count.unwrap_or(1);
    match interval {
        Some("day") => Some(format!("P{count}D")),
        Some("week") => Some(format!("P{count}W")),
        Some("month") => Some(if count % 12 == 0 {
            format!("P{}Y", count / 12)
        } else {
            format!("P{count}M")
        }),
        Some("year") => Some(format!("P{count}Y")),
        _ => None,
    }
}

/// `listStripe`: every active product with its active prices.
async fn list_stripe(state: &AppState, row: &AppCatalogRow) -> Result<ListingResult, StoreOpError> {
    let app = opened_app(state, row)?;
    if fr_stores::stripe::stripe_key_of(&app.credentials).is_none() {
        return Err(StoreOpError::new(
            StoreOpKind::Credentials,
            format!(
                "Importing from Stripe needs the app's restricted key with {STRIPE_PERMISSION}. Add \
                 it in the app's settings."
            ),
        ));
    }
    let Some(gateway) = state.stripe_gateway() else {
        return Err(StoreOpError::new(
            StoreOpKind::Unavailable,
            "No Stripe transport is configured for this deployment.",
        ));
    };
    let reader = crate::stripe_client::StripeReader::for_catalog_app(&app, gateway)
        .map_err(|error| stripe_error(&error))?;
    let products = reader
        .list_all::<StripeProductItem>("/v1/products", &[("active", &["true"])])
        .await
        .map_err(|error| stripe_error(&error))?;
    let prices = reader
        .list_all::<StripePriceItem>("/v1/prices", &[("active", &["true"])])
        .await
        .map_err(|error| stripe_error(&error))?;
    let mut warnings: Vec<String> = Vec::new();
    if products.truncated || prices.truncated {
        warnings.push("Only the first 5,000 Stripe products and prices are listed.".to_owned());
    }
    let mut by_product: BTreeMap<String, Vec<&StripePriceItem>> = BTreeMap::new();
    for price in &prices.data {
        let Some(product_id) = price.product.as_deref() else {
            continue;
        };
        by_product
            .entry(product_id.to_owned())
            .or_default()
            .push(price);
    }
    let mut items: Vec<StoreListing> = Vec::new();
    for product in &products.data {
        let name = trimmed(product.name.as_deref());
        let own = by_product.get(&product.id).cloned().unwrap_or_default();
        let group = Some((product.id.clone(), name.clone()));
        if own.is_empty() {
            items.push(
                StoreListing::new(product.id.clone(), "non_consumable")
                    .display_name(name)
                    .group(group)
                    .importable(false)
                    .note(Some(
                        "This product has no active price in Stripe. Add a price, then import it."
                            .to_owned(),
                    )),
            );
            continue;
        }
        let own_count = own.len();
        let mut own: Vec<&StripePriceItem> = own;
        own.sort_by_key(|price| {
            if product.default_price.as_deref() == Some(price.id.as_str()) {
                0
            } else {
                1
            }
        });
        for price in own {
            let recurring = price.recurring.clone();
            let metered = recurring
                .as_ref()
                .and_then(|recurring| recurring.usage_type.as_deref())
                == Some("metered");
            let nickname = trimmed(price.nickname.as_deref());
            let label = nickname.clone().unwrap_or_else(|| {
                interval_label(
                    recurring.as_ref().and_then(|r| r.interval.as_deref()),
                    recurring.as_ref().and_then(|r| r.interval_count),
                )
            });
            let display_name = match &name {
                Some(name) if own_count > 1 => Some(format!("{name} ({label})")),
                Some(name) => Some(name.clone()),
                None => nickname.clone(),
            };
            let amount_micros = price.unit_amount.map(|amount| {
                fr_core::js_round(
                    fr_stores::stripe::from_minor(amount, &price.currency) * 1_000_000.0,
                ) as i64
            });
            let interval = recurring.as_ref().and_then(|r| r.interval.clone());
            let interval_count = recurring.as_ref().and_then(|r| r.interval_count);
            let note = if metered {
                Some("Metered (usage-based) prices cannot be tracked as app purchases.".to_owned())
            } else if price.billing_scheme.as_deref() == Some("tiered") {
                Some(
                    "Tiered price: purchases are tracked, but FullRevenue's checkout cannot sell it."
                        .to_owned(),
                )
            } else if recurring.is_none() {
                Some(
                    "One-time price: imported as non-consumable. Change it to consumable after \
                     importing if it can be bought again."
                        .to_owned(),
                )
            } else {
                None
            };
            items.push(
                StoreListing::new(
                    price.id.clone(),
                    if recurring.is_some() {
                        "subscription"
                    } else {
                        "non_consumable"
                    },
                )
                .display_name(display_name)
                .duration(if recurring.is_some() {
                    stripe_duration(interval.as_deref(), interval_count)
                } else {
                    None
                })
                .state(Some("ACTIVE".to_owned()))
                .group(group.clone())
                .price(amount_micros.map(|micros| (micros, price.currency.to_uppercase())))
                .importable(!metered)
                .note(note)
                .stripe(Some(StripeWebProduct {
                    product: product.id.clone(),
                    amount_minor: price
                        .unit_amount
                        .filter(|_| price.billing_scheme.as_deref() != Some("tiered")),
                    currency: price.currency.to_lowercase(),
                    interval,
                    interval_count,
                    trial_days: recurring.as_ref().and_then(|r| r.trial_period_days),
                })),
            );
        }
    }
    items.truncate(MAX_ITEMS);
    Ok(ListingResult {
        store: "stripe".to_owned(),
        items,
        warnings,
    })
}

// ---- Paddle ------------------------------------------------------------------------------------

/// `cycleDuration` (`stores/paddle/map.ts`): a Paddle billing cycle as an ISO 8601 duration.
fn paddle_duration(cycle: Option<&fr_stores::paddle::PaddleBillingCycle>) -> Option<String> {
    let cycle = cycle?;
    let unit = match cycle.interval.as_str() {
        "day" => "D",
        "week" => "W",
        "month" => "M",
        "year" => "Y",
        _ => return None,
    };
    (cycle.frequency >= 1).then(|| format!("P{}{unit}", cycle.frequency))
}

/// `listPaddle` (`services/store-import.ts`): one product per price id (`pri_…`), RevenueCat's
/// mapping. A price without a billing cycle is imported as a non-consumable.
async fn list_paddle(state: &AppState, row: &AppCatalogRow) -> Result<ListingResult, StoreOpError> {
    use fr_stores::paddle::PaddlePrice;

    let app = opened_app(state, row)?;
    if !crate::setup::store_secret_set(&app.credentials, &app.secret_hints, "paddle_api_key") {
        return Err(StoreOpError::new(
            StoreOpKind::Credentials,
            "Importing from Paddle needs the app's API key with read access to Products and Prices. \
             Add it in the app's settings.",
        ));
    }
    let Some(gateway) = state.paddle_gateway() else {
        return Err(StoreOpError::new(
            StoreOpKind::Unavailable,
            "No Paddle transport is configured for this deployment.",
        ));
    };
    let reader =
        crate::paddle_client::PaddleReader::for_app(&app, gateway).map_err(paddle_listing_error)?;
    let products = reader.products().await.map_err(paddle_listing_error)?;
    let mut warnings: Vec<String> = Vec::new();
    if products.truncated {
        warnings.push(
            "Paddle has more products than FullRevenue reads at once; only the first 5,000 are \
             listed."
                .to_owned(),
        );
    }
    let mut items: Vec<StoreListing> = Vec::new();
    for product in &products.data {
        let prices: Vec<&PaddlePrice> = product
            .prices
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|price| price.status.as_deref().unwrap_or("active") == "active")
            .collect();
        for price in &prices {
            let recurring = price.billing_cycle.clone();
            let cycle = recurring.as_ref();
            let label: Option<String> = trimmed(price.name.as_deref())
                .or_else(|| trimmed(price.description.as_deref()))
                .or_else(|| match cycle {
                    Some(_) => paddle_duration(cycle),
                    None => Some("one-time".to_owned()),
                });
            let amount_micros = price
                .unit_price
                .amount
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|_| {
                    !price.unit_price.amount.is_empty()
                        && price
                            .unit_price
                            .amount
                            .bytes()
                            .all(|byte| byte.is_ascii_digit())
                })
                .map(|minor| {
                    fr_core::js_round(
                        fr_stores::stripe::from_minor(minor, &price.unit_price.currency_code)
                            * 1_000_000.0,
                    ) as i64
                });
            let duration = paddle_duration(cycle);
            let trial = price.trial_period.as_ref().map(|trial| {
                format!(
                    "{} {}{}",
                    trial.frequency,
                    trial.interval,
                    if trial.frequency == 1 { "" } else { "s" }
                )
            });
            let display_name = match (&product.name, &label) {
                (name, Some(label)) if prices.len() > 1 && !name.is_empty() => {
                    Some(format!("{name} ({label})"))
                }
                (name, _) if !name.is_empty() => Some(name.clone()),
                (_, label) => label.clone().or_else(|| Some(price.id.clone())),
            };
            let note = if recurring.is_some() && duration.is_none() {
                Some("Paddle reports a billing cycle FullRevenue does not know.".to_owned())
            } else if let Some(trial) = trial {
                Some(format!("Free trial: {trial}."))
            } else if recurring.is_none() {
                Some(
                    "One-time price: imported as non-consumable. Change it to consumable after \
                     importing if it can be bought again."
                        .to_owned(),
                )
            } else {
                None
            };
            items.push(
                StoreListing::new(
                    price.id.clone(),
                    if recurring.is_some() {
                        "subscription"
                    } else {
                        "non_consumable"
                    },
                )
                .display_name(display_name)
                .duration(duration)
                .state(Some("ACTIVE".to_owned()))
                .group(Some((product.id.clone(), trimmed(Some(&product.name)))))
                .price(
                    amount_micros
                        .map(|micros| (micros, price.unit_price.currency_code.to_uppercase())),
                )
                .importable(recurring.is_none() || paddle_duration(recurring.as_ref()).is_some())
                .note(note),
            );
        }
    }
    items.truncate(MAX_ITEMS);
    Ok(ListingResult {
        store: "paddle".to_owned(),
        items,
        warnings,
    })
}

/// A failed Paddle read in the import's vocabulary (`listPaddle`'s catch).
fn paddle_listing_error(error: crate::paddle_client::PaddleFailure) -> StoreOpError {
    use crate::paddle_client::PaddleFailure;
    use fr_stores::paddle::PaddleErrorKind;
    match error {
        PaddleFailure::NoKey(message) => StoreOpError::new(StoreOpKind::Credentials, message),
        PaddleFailure::Sealed => StoreOpError::new(
            StoreOpKind::Credentials,
            "The Paddle API key could not be opened. Enter it again in the app's settings.",
        ),
        PaddleFailure::Api(error) => match error.kind {
            PaddleErrorKind::Credentials => StoreOpError::new(
                StoreOpKind::Credentials,
                format!(
                    "Paddle refused the API key ({}). Listing products needs read access to \
                     Products and Prices. Paddle said: {}",
                    error.code_or_status(),
                    error.message
                ),
            ),
            PaddleErrorKind::Transient => StoreOpError::new(
                StoreOpKind::Unavailable,
                format!("Paddle could not be reached: {}", error.message),
            ),
            _ => StoreOpError::new(
                StoreOpKind::Invalid,
                format!("Paddle refused the request: {}", error.message),
            ),
        },
    }
}

// ---- Galaxy Store ------------------------------------------------------------------------------

/// `listGalaxy`: Samsung's publish API lists in-app items only.
async fn list_galaxy(state: &AppState, row: &AppCatalogRow) -> Result<ListingResult, StoreOpError> {
    let app = opened_app(state, row)?;
    if app.bundle_id.as_deref().unwrap_or("").trim().is_empty() {
        return Err(StoreOpError::new(
            StoreOpKind::Credentials,
            "The app has no package name. Add it in the app's settings.",
        ));
    }
    if !fr_stores::galaxy::has_service_account(&app.credentials) {
        return Err(StoreOpError::new(
            StoreOpKind::Credentials,
            "Importing from the Galaxy Store needs the app's service account (Seller Portal → \
             Assistance → API Service, with the Publishing & Item scope). Add its id and private \
             key in the app's settings.",
        ));
    }
    let Some(client) = crate::state::galaxy_client::client(state) else {
        return Err(StoreOpError::new(
            StoreOpKind::Unavailable,
            "No Galaxy Store transport is configured for this deployment.",
        ));
    };
    let credentials = fr_stores::galaxy::credentials_of(&app.credentials, app.bundle_id.as_deref())
        .map_err(|error| {
            StoreOpError::new(
                StoreOpKind::Credentials,
                format!("Samsung refused the service account: {}", error.message),
            )
        })?;
    let mut warnings = vec![
        "Samsung's API lists in-app items only. Add subscriptions with New product, by their item \
         id."
        .to_owned(),
    ];
    let (list, truncated) = client
        .items(&credentials, GALAXY_MAX_PAGES, state.now())
        .await
        .map_err(|error| {
            let code = error
                .code
                .clone()
                .unwrap_or_else(|| error.status.to_string());
            match error.kind {
                GalaxyErrorKind::Credentials => StoreOpError::new(
                    StoreOpKind::Credentials,
                    format!(
                        "Samsung refused the service account ({code}). Listing items needs the \
                         Publishing & Item scope. Samsung said: {}",
                        error.message
                    ),
                ),
                GalaxyErrorKind::Transient => StoreOpError::new(
                    StoreOpKind::Unavailable,
                    format!("Samsung could not be reached: {}", error.message),
                ),
                _ => StoreOpError::new(
                    StoreOpKind::Invalid,
                    format!("Samsung refused the request: {}", error.message),
                ),
            }
        })?;
    if truncated {
        warnings.push(
            "The Galaxy Store has more items than FullRevenue reads at once; only the first 5,000 are \
             listed."
                .to_owned(),
        );
    }
    let mut items: Vec<StoreListing> = list
        .iter()
        .filter(|item| !item.id.is_empty())
        .map(|item| {
            // `Number.isFinite(Number(usdPrice))`: "NaN" and "inf" are no price.
            let usd = match &item.usd_price {
                Some(Value::Number(number)) => number.as_f64(),
                Some(Value::String(text)) if !text.trim().is_empty() => text.trim().parse().ok(),
                _ => None,
            }
            .filter(|usd| usd.is_finite());
            StoreListing::new(item.id.clone(), "consumable")
                .display_name(trimmed(item.title.as_deref()))
                .state(trimmed(item.status.as_deref()))
                .price(usd.map(|usd| {
                    (
                        fr_core::js_round(usd * 1_000_000.0) as i64,
                        "USD".to_owned(),
                    )
                }))
                .note(Some(
                    "Samsung does not say whether an item can be bought again: imported as \
                     consumable. Change it to non-consumable after importing if it unlocks \
                     something for good."
                        .to_owned(),
                ))
        })
        .collect();
    items.truncate(MAX_ITEMS);
    Ok(ListingResult {
        store: "galaxy".to_owned(),
        items,
        warnings,
    })
}

// ---- Catalog -----------------------------------------------------------------------------------

/// `catalogOf`: the catalog products of this app, by store identifier.
async fn catalog_of(
    client: &fr_db::Client,
    app: &AppCatalogRow,
) -> Result<BTreeMap<String, ProductCatalogRow>, V2Error> {
    let rows = fr_db::catalog_v2::products(client, &app.project_id, Some(&app.id)).await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.store_identifier.clone(), row))
        .collect())
}

/// `catalogMatch`: the catalog product an item is already in (its own identifier, or for a Stripe
/// price the product id it belongs to).
fn catalog_match<'a>(
    item: &StoreListing,
    catalog: &'a BTreeMap<String, ProductCatalogRow>,
) -> Option<&'a ProductCatalogRow> {
    catalog.get(&item.store_identifier).or_else(|| {
        item.stripe
            .as_ref()
            .and_then(|stripe| catalog.get(&stripe.product))
    })
}

// ---- Routes ------------------------------------------------------------------------------------

async fn store_products(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match store_products_answer(&state, &project_id, &app_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn store_products_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:products:read",
    )
    .await?;
    let app = fr_db::catalog_v2::app(&client, project_id, app_id)
        .await?
        .ok_or_else(|| v2::not_found("App"))?;
    let listing = list_store_products(state, &app).await.map_err(|e| e.v2())?;
    let catalog = catalog_of(&client, &app).await?;
    let items: Vec<Value> = listing
        .items
        .iter()
        .map(|item| {
            let matched = catalog_match(item, &catalog);
            item.json(matched.is_some(), matched.map(|row| row.id.as_str()))
        })
        .collect();
    let mut body = list_of(uri, &[], items, None);
    body["app_id"] = json!(app.id);
    body["store"] = json!(listing.store);
    body["warnings"] = json!(listing.warnings);
    Ok(body)
}

// ---- Import ------------------------------------------------------------------------------------

/// `Import`'s body.
struct ImportBody {
    store_identifiers: Vec<String>,
    entitlement_ids: Vec<String>,
}

fn issue(param: impl AsRef<str>, message: impl Into<String>) -> V2Error {
    zod_issue(param.as_ref(), message)
}

fn parse_import(parsed: &Value) -> Result<ImportBody, V2Error> {
    let Some(map) = parsed.as_object() else {
        return Err(issue("", "Expected object, received null"));
    };
    let Some(identifiers) = map.get("store_identifiers") else {
        return Err(issue("store_identifiers", "Required"));
    };
    let identifiers = identifiers.as_array().ok_or_else(|| {
        issue(
            "store_identifiers",
            format!("Expected array, received {}", zod_type(identifiers)),
        )
    })?;
    if identifiers.is_empty() {
        return Err(issue(
            "store_identifiers",
            "Array must contain at least 1 element(s)",
        ));
    }
    if identifiers.len() > 1000 {
        return Err(issue(
            "store_identifiers",
            "Array must contain at most 1000 element(s)",
        ));
    }
    let mut store_identifiers = Vec::new();
    for (index, item) in identifiers.iter().enumerate() {
        let Some(value) = item.as_str() else {
            return Err(issue(
                format!("store_identifiers.{index}"),
                format!("Expected string, received {}", zod_type(item)),
            ));
        };
        let value = value.trim();
        if value.is_empty() {
            return Err(issue(
                format!("store_identifiers.{index}"),
                "String must contain at least 1 character(s)",
            ));
        }
        if utf16_len(value) > 255 {
            return Err(issue(
                format!("store_identifiers.{index}"),
                "String must contain at most 255 character(s)",
            ));
        }
        store_identifiers.push(value.to_owned());
    }
    let mut entitlement_ids = Vec::new();
    if let Some(value) = map.get("entitlement_ids") {
        let list = value.as_array().ok_or_else(|| {
            issue(
                "entitlement_ids",
                format!("Expected array, received {}", zod_type(value)),
            )
        })?;
        if list.len() > 50 {
            return Err(issue(
                "entitlement_ids",
                "Array must contain at most 50 element(s)",
            ));
        }
        for (index, item) in list.iter().enumerate() {
            let Some(text) = item.as_str() else {
                return Err(issue(
                    format!("entitlement_ids.{index}"),
                    format!("Expected string, received {}", zod_type(item)),
                ));
            };
            if text.is_empty() {
                return Err(issue(
                    format!("entitlement_ids.{index}"),
                    "String must contain at least 1 character(s)",
                ));
            }
            entitlement_ids.push(text.to_owned());
        }
    }
    Ok(ImportBody {
        store_identifiers,
        entitlement_ids,
    })
}

/// Deduplicates while keeping the first occurrence's order (`[...new Set(…)]`).
fn unique(values: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    values
        .iter()
        .filter(|value| seen.insert((*value).clone()))
        .cloned()
        .collect()
}

async fn import_store_products(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match import_store_products_answer(&state, &project_id, &app_id, &headers, &body).await {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn import_store_products_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<(StatusCode, Value), V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:products:read_write",
    )
    .await?;
    let app = fr_db::catalog_v2::app(&client, project_id, app_id)
        .await?
        .ok_or_else(|| v2::not_found("App"))?;
    let input = parse_import(&read_json(body)?)?;
    let entitlement_ids = unique(&input.entitlement_ids);
    if !entitlement_ids.is_empty() {
        // Attaching changes entitlements too: an API key needs that permission as well.
        let principal = authorize_principal(
            &client,
            state,
            headers,
            project_id,
            "project_configuration:products:read_write",
        )
        .await?;
        v2::require_scope(&principal, "project_configuration:entitlements:read_write")?;
        let known = fr_db::catalog_v2::entitlements(&client, project_id).await?;
        if let Some(missing) = entitlement_ids
            .iter()
            .find(|id| !known.iter().any(|entitlement| &entitlement.id == *id))
        {
            return Err(V2Error::param(
                format!("entitlement_ids: {missing} is not an entitlement in this project."),
                "entitlement_ids",
            ));
        }
    }
    let identifiers = unique(&input.store_identifiers);
    let (created, existing, failed) =
        import_products(state, &client, &app, &identifiers, &entitlement_ids).await?;
    let created: Vec<Value> = created
        .iter()
        .map(crate::catalog::product_shape_json)
        .collect();
    let existing: Vec<Value> = existing
        .iter()
        .map(crate::catalog::product_shape_json)
        .collect();
    let status = if created.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((
        status,
        json!({
            "object": "store_product_import",
            "app_id": app.id,
            "created": created,
            "existing": existing,
            "failed": failed,
            "entitlement_ids": entitlement_ids,
        }),
    ))
}

/// `importStoreProducts`: creates the chosen store products; what the catalog already has is left as
/// it is (and still attached to the chosen entitlements), so running the same import twice changes
/// nothing.
async fn import_products(
    state: &AppState,
    client: &fr_db::Client,
    app: &AppCatalogRow,
    identifiers: &[String],
    entitlement_ids: &[String],
) -> Result<(Vec<ProductCatalogRow>, Vec<ProductCatalogRow>, Vec<Value>), V2Error> {
    let listing = list_store_products(state, app).await.map_err(|e| e.v2())?;
    let by_id: BTreeMap<&str, &StoreListing> = listing
        .items
        .iter()
        .map(|item| (item.store_identifier.as_str(), item))
        .collect();
    let mut catalog = catalog_of(client, app).await?;
    let now = state.now();
    let mut created: Vec<ProductCatalogRow> = Vec::new();
    let mut existing: Vec<ProductCatalogRow> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    for id in identifiers {
        let Some(item) = by_id.get(id.as_str()).copied() else {
            if let Some(known) = catalog.get(id) {
                existing.push(known.clone());
                continue;
            }
            failed.push(json!({
                "store_identifier": id,
                "reason": "not_in_store",
                "message": format!("{id} was not found in the store for this app."),
            }));
            continue;
        };
        if let Some(matched) = catalog_match(item, &catalog) {
            existing.push(matched.clone());
            continue;
        }
        if !item.importable {
            failed.push(json!({
                "store_identifier": id,
                "reason": "not_importable",
                "message": item.note.clone().unwrap_or_else(|| format!("{id} cannot be imported.")),
            }));
            continue;
        }
        let random = crate::apps::random_bytes()?;
        let product_id = fr_core::ids::new_id("prod", 14, &random);
        let display_name = item.display_name.as_deref().map(|name| js_slice(name, 255));
        let duration = if item.item_type == "subscription" {
            item.duration.as_deref()
        } else {
            None
        };
        let inserted = db::insert_imported_product(
            client,
            &product_id,
            &app.project_id,
            &app.id,
            &item.store_identifier,
            &item.item_type,
            display_name.as_deref(),
            duration,
            now,
        )
        .await?;
        let Some(row) = inserted else {
            // Created by a concurrent import a moment ago.
            if let Some(again) = db::product_of_app(client, &app.id, &item.store_identifier).await?
            {
                existing.push(again);
            }
            continue;
        };
        catalog.insert(row.store_identifier.clone(), row.clone());
        created.push(row.clone());
        // A flat-rate Stripe price can also be sold through FullRevenue's web checkout, like a
        // product made on the Web page.
        if let Some(stripe) = &item.stripe
            && let Some(amount_minor) = stripe.amount_minor
        {
            db::insert_web_product(
                client,
                &row.id,
                &app.project_id,
                &app.id,
                &stripe.product,
                &item.store_identifier,
                amount_minor,
                &stripe.currency,
                stripe.interval.as_deref(),
                stripe
                    .interval_count
                    .and_then(|value| i32::try_from(value).ok()),
                stripe
                    .trial_days
                    .and_then(|value| i32::try_from(value).ok()),
                now,
            )
            .await?;
        }
    }
    let product_ids = unique(
        &created
            .iter()
            .chain(existing.iter())
            .map(|product| product.id.clone())
            .collect::<Vec<_>>(),
    );
    if !entitlement_ids.is_empty() && !product_ids.is_empty() {
        db::attach_entitlement_products(client, entitlement_ids, &product_ids).await?;
    }
    Ok((created, existing, failed))
}

// ---- Price refresh -----------------------------------------------------------------------------

/// `decimalMicros`: "9.99" → 9_990_000; null for anything that is not a non-negative decimal
/// (`/^\d+(\.\d+)?$/`).
fn decimal_micros(value: Option<&str>) -> Option<i64> {
    let text = value?.trim();
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (text, None),
    };
    if whole.is_empty() || !whole.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let fraction = fraction?;
    if fraction.is_empty() || !fraction.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let whole: i64 = whole.parse().ok()?;
    let mut fraction = fraction.to_owned();
    while fraction.len() < 6 {
        fraction.push('0');
    }
    fraction.truncate(6);
    let fraction: i64 = fraction.parse().ok()?;
    whole.checked_mul(1_000_000)?.checked_add(fraction)
}

/// `basePrice`: the United States when it has one there, else `preferred` (the App Store base
/// territory), else the first.
fn base_price(prices: &[StorePrice], preferred: Option<&str>) -> Option<StorePrice> {
    prices
        .iter()
        .find(|price| price.territory == "USA" || price.territory == "US")
        .or_else(|| {
            preferred.and_then(|preferred| prices.iter().find(|price| price.territory == preferred))
        })
        .or_else(|| prices.first())
        .cloned()
}

/// `fromAscPrices`.
fn from_asc_prices(prices: &[fr_stores::apple::connect::AscPrice]) -> Vec<StorePrice> {
    prices
        .iter()
        .filter_map(|price| {
            let micros = decimal_micros(Some(&price.customer_price))?;
            let currency = price.currency.clone()?;
            Some(StorePrice {
                territory: price.territory.clone(),
                currency,
                amount_micros: micros,
            })
        })
        .collect()
}

/// `basePlanPrices`: one price per region with a price.
fn base_plan_prices(base_plan: &PlayBasePlan) -> Vec<StorePrice> {
    let mut prices: Vec<StorePrice> = base_plan
        .regional_configs
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter_map(|region| {
            let money = region.price.as_ref()?;
            let micros = money.micros()?;
            let currency = money.currency_code.clone()?;
            Some(StorePrice {
                territory: region.region_code.clone(),
                currency,
                amount_micros: micros,
            })
        })
        .collect();
    prices.sort_by(|a, b| a.territory.cmp(&b.territory));
    prices
}

/// One listing with its prices (`PricedListing`).
#[derive(Debug, Clone)]
struct PricedListing {
    item: StoreListing,
    prices: Vec<StorePrice>,
    base: Option<StorePrice>,
    store_ref: Option<String>,
    editable: bool,
}

/// `readStorePrices`: every product with its prices, period and state, live from the store.
async fn read_store_prices(
    state: &AppState,
    row: &AppCatalogRow,
) -> Result<(Vec<PricedListing>, Vec<String>), StoreOpError> {
    if !PRICE_STORES.contains(&row.app_type.as_str()) {
        return Err(StoreOpError::new(
            StoreOpKind::Unsupported,
            format!(
                "Store prices are read from App Store Connect and Google Play; this is a {} app.",
                row.app_type
            ),
        ));
    }
    let app = opened_app(state, row)?;
    if APPLE.contains(&app.app_type.as_str())
        && fr_stores::apple::connect::connect_credentials(&app.credentials).is_none()
    {
        return Err(StoreOpError::new(
            StoreOpKind::Credentials,
            "Reading prices from App Store Connect needs the app's App Store Connect API key: a \
             team key with the App Manager role (.p8 file, key ID and issuer ID). The In-App \
             Purchase key cannot list or change prices.",
        ));
    }
    if app.app_type == "play_store"
        && !fr_stores::google::api::has_service_account(&app.credentials)
    {
        return Err(StoreOpError::new(
            StoreOpKind::Credentials,
            format!(
                "Reading prices from Google Play needs the app's service account JSON, with the \
                 {PLAY_READ_PERMISSION} permission in Play Console."
            ),
        ));
    }
    let listing = list_store_products(state, &app).await?;
    if APPLE.contains(&app.app_type.as_str()) {
        let today = fr_stores::apple::connect::asc_today(state.now());
        let credentials =
            fr_stores::apple::connect::connect_credentials(&app.credentials).expect("checked");
        let Some(api) = crate::apple_client::connect_client(state, credentials) else {
            return Err(StoreOpError::new(
                StoreOpKind::Unavailable,
                "No App Store Connect transport is configured for this deployment.",
            ));
        };
        let mut items = Vec::with_capacity(listing.items.len());
        for item in &listing.items {
            let priced = match &item.reference {
                Some(StoreRef::AscSubscription { id }) => {
                    let prices = from_asc_prices(
                        &api.subscription_prices(id, &today)
                            .await
                            .map_err(|error| connect_price_error(&error))?,
                    );
                    PricedListing {
                        item: item.clone(),
                        base: base_price(&prices, None),
                        prices,
                        store_ref: Some(id.clone()),
                        editable: true,
                    }
                }
                Some(StoreRef::AscIap { id }) => {
                    let schedule = api
                        .in_app_purchase_schedule(id, &today)
                        .await
                        .map_err(|error| connect_price_error(&error))?;
                    let mut by_territory: BTreeMap<String, fr_stores::apple::connect::AscPrice> =
                        BTreeMap::new();
                    if let Some(schedule) = &schedule {
                        for price in &schedule.automatic {
                            by_territory.insert(price.territory.clone(), price.clone());
                        }
                        for price in &schedule.manual {
                            by_territory.insert(price.territory.clone(), price.clone());
                        }
                    }
                    let all: Vec<fr_stores::apple::connect::AscPrice> =
                        by_territory.into_values().collect();
                    let mut prices = from_asc_prices(&all);
                    prices.sort_by(|a, b| a.territory.cmp(&b.territory));
                    let base_territory = schedule.as_ref().and_then(|s| s.base_territory.clone());
                    PricedListing {
                        item: item.clone(),
                        base: base_price(&prices, base_territory.as_deref()),
                        prices,
                        store_ref: Some(id.clone()),
                        editable: true,
                    }
                }
                _ => PricedListing {
                    item: item.clone(),
                    prices: Vec::new(),
                    base: None,
                    store_ref: None,
                    editable: false,
                },
            };
            items.push(priced);
        }
        return Ok((items, listing.warnings));
    }
    let items = listing
        .items
        .iter()
        .map(|item| match &item.reference {
            Some(StoreRef::PlaySubscription {
                subscription,
                base_plan,
            }) => {
                let prices = base_plan_prices(base_plan);
                PricedListing {
                    item: item.clone(),
                    base: base_price(&prices, None),
                    prices,
                    store_ref: Some(subscription.product_id.clone()),
                    editable: true,
                }
            }
            Some(StoreRef::PlayOneTime { product }) => {
                let options = product.purchase_options.as_deref().unwrap_or_default();
                let option = options
                    .iter()
                    .find(|option| option.state.as_deref() == Some("ACTIVE"))
                    .or_else(|| options.first());
                let mut prices: Vec<StorePrice> = option
                    .and_then(|option| option.regional_pricing_and_availability_configs.as_deref())
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|region| {
                        let money = region.price.as_ref()?;
                        let micros = money.micros()?;
                        let currency = money.currency_code.clone()?;
                        Some(StorePrice {
                            territory: region.region_code.clone(),
                            currency,
                            amount_micros: micros,
                        })
                    })
                    .collect();
                prices.sort_by(|a, b| a.territory.cmp(&b.territory));
                PricedListing {
                    item: item.clone(),
                    base: base_price(&prices, None),
                    prices,
                    store_ref: Some(product.product_id.clone()),
                    editable: false,
                }
            }
            Some(StoreRef::PlayInApp { product }) => {
                let mut prices: Vec<StorePrice> = product
                    .prices
                    .as_ref()
                    .map(|prices| {
                        prices
                            .iter()
                            .filter_map(|(region, price)| {
                                let micros: i64 = price
                                    .price_micros
                                    .as_deref()
                                    .and_then(|micros| micros.trim().parse().ok())?;
                                let currency = price.currency.clone()?;
                                Some(StorePrice {
                                    territory: region.clone(),
                                    currency,
                                    amount_micros: micros,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                prices.sort_by(|a, b| a.territory.cmp(&b.territory));
                PricedListing {
                    item: item.clone(),
                    base: base_price(&prices, None),
                    prices,
                    store_ref: Some(product.sku.clone()),
                    editable: false,
                }
            }
            // A subscription without a base plan: nothing to price yet.
            _ => PricedListing {
                item: item.clone(),
                prices: Vec::new(),
                base: None,
                store_ref: item.group.as_ref().map(|(id, _)| id.clone()),
                editable: false,
            },
        })
        .collect();
    Ok((items, listing.warnings))
}

/// `refreshStorePrices`: reads the app's prices from the store and replaces its cache. A failure is
/// recorded on the app's sync row (the old prices stay, marked by the failed refresh) and answered
/// as the store-operation error.
pub(crate) async fn refresh_store_prices(
    state: &AppState,
    client: &fr_db::Client,
    app: &AppCatalogRow,
) -> Result<Vec<String>, V2Error> {
    let (items, warnings) = match read_store_prices(state, app).await {
        Ok(read) => read,
        Err(error) => {
            // Every failure is recorded, so the daily refresh moves on to other apps instead of
            // retrying this one each minute.
            // `slice(0, 1000)`: the TypeScript counts UTF-16 code units.
            let message = js_slice(&error.message, 1000);
            let _ =
                db::record_sync_failure(client, &app.id, &app.project_id, &message, state.now())
                    .await;
            return Err(error.v2());
        }
    };
    let priced: Vec<&PricedListing> = items
        .iter()
        .filter(|item| !item.item.store_identifier.is_empty())
        .collect();
    // One identifier once.
    let mut seen = BTreeSet::new();
    let priced: Vec<&PricedListing> = priced
        .into_iter()
        .filter(|item| seen.insert(item.item.store_identifier.clone()))
        .collect();
    let price_values: Vec<Value> = priced
        .iter()
        .map(|item| Value::Array(item.prices.iter().map(StorePrice::json).collect()))
        .collect();
    let listings: Vec<NewStoreListing<'_>> = priced
        .iter()
        .zip(price_values.iter())
        .map(|(priced, prices)| NewStoreListing {
            store_identifier: &priced.item.store_identifier,
            listing_type: &priced.item.item_type,
            display_name: priced.item.display_name.as_deref(),
            duration: priced.item.duration.as_deref(),
            store_state: priced.item.store_state.as_deref(),
            group_id: priced.item.group.as_ref().map(|(id, _)| id.as_str()),
            group_name: priced
                .item
                .group
                .as_ref()
                .and_then(|(_, name)| name.as_deref()),
            store_ref: priced.store_ref.as_deref(),
            base_territory: priced.base.as_ref().map(|base| base.territory.as_str()),
            base_currency: priced.base.as_ref().map(|base| base.currency.as_str()),
            base_price_micros: priced.base.as_ref().map(|base| base.amount_micros),
            prices,
            editable: priced.editable,
            note: priced.item.note.as_deref(),
        })
        .collect();
    db::replace_listings(client, &app.id, &app.project_id, &listings, state.now()).await?;
    Ok(warnings)
}

async fn store_prices_refresh(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match store_prices_refresh_answer(&state, &project_id, &app_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn store_prices_refresh_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:products:read_write",
    )
    .await?;
    let app = fr_db::catalog_v2::app(&client, project_id, app_id)
        .await?
        .ok_or_else(|| v2::not_found("App"))?;
    let warnings = refresh_store_prices(state, &client, &app).await?;
    let rows =
        fr_db::product_edits::cached_listings(&client, &app.project_id, Some(&app.id)).await?;
    let syncs = fr_db::product_edits::cached_syncs(&client, &app.project_id, Some(&app.id)).await?;
    let catalog = catalog_of(&client, &app).await?;
    let items: Vec<Value> = rows
        .iter()
        .map(|row| {
            let listing: Priced = editor::priced(row);
            let product_id = catalog
                .get(&row.store_identifier)
                .map(|product| product.id.as_str());
            editor::listing_shape(&listing, product_id, &app.id)
        })
        .collect();
    Ok(json!({
        "object": "store_price_refresh",
        "app_id": app.id,
        "warnings": warnings,
        "sync": editor::sync_shape(&app, syncs.first()),
        "items": items,
    }))
}
