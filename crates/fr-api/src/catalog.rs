//! Read-only API v2 catalog routes: apps, products, entitlements and offerings.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/apps.ts` (`GET /v2/projects/:project_id/apps` and its detail);
//! - `apps/server/src/routes/v2/products.ts` (`GET …/products` with `app_id`, and `…/products/:id`);
//! - `apps/server/src/routes/v2/entitlements.ts` (`GET …/entitlements` with `expand=items.product`,
//!   and `…/entitlements/:id` with `expand=product`);
//! - `apps/server/src/routes/v2/offerings.ts` (`GET …/offerings` with `expand=items.package.product`,
//!   and `…/offerings/:id` with `expand=package.product`);
//! - `apps/server/src/routes/v2/shapes.ts` (`appShape`, `productShape`, `entitlementShape`,
//!   `packageShape`, `offeringShape`, `priceContext`, `appsById`);
//! - `apps/server/src/routes/v2/common.ts` (`pageParams`, `expands`, `paginate`, `listOf`,
//!   `embeddedList`);
//! - `apps/server/src/services/store-prices.ts` (`indicativePriceOf`, `storeDetailsOf`);
//! - `apps/server/src/stores/stripe/map.ts` (`fromMinor`) for a web product's price.
//!
//! Wire rules:
//! - A list is `{object:"list", items, next_page, url}`; `url` is the request path as sent and
//!   `next_page` keeps every other query parameter and appends `starting_after`.
//! - `limit` is `Number(value)` clamped to 1..100, 20 when absent or not finite; an unknown
//!   `starting_after` is a 400 `parameter_error`, never a silent restart.
//! - `expand` may be repeated or comma separated. Products understand `items.app`,
//!   `items.indicative_price`, `items.store_details` (and the singular forms on the detail);
//!   entitlements `items.product` / `product`; offerings `items.package`, `items.package.product`
//!   (and `package` / `package.product` on the detail).
//! - Optional object members follow the TypeScript spreads: `subscription` only for a subscription,
//!   `one_time` for the one-time types, `indicative_price` present (possibly null) only when asked
//!   for, `store_details` present (possibly null) only with the expand, `app` only with the expand,
//!   `products`/`packages` only on an embedded list that was asked for.
//!
//! Scope: the same four RevenueCat scopes the TypeScript routes use
//! (`project_configuration:{apps,products,entitlements,offerings}:read`), checked after the
//! principal and the project membership, like the Hono `scope(...)` middleware.
//!
//! Known gaps versus the TypeScript (recorded in the block report): the write routes, the package
//! read routes (`/packages/:id`, `/packages/:id/products`), the `prices`/`test_store_prices` routes
//! and the FullRevenue extensions (`store_prices`, `apps/:app_id/public_api_keys`). None of them is
//! called by the catalog pages' read path.

use std::collections::{BTreeSet, HashMap};

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use fr_core::js::js_round;
use fr_db::catalog_v2::{
    self, AppCatalogRow, EntitlementCatalogRow, OfferingCatalogRow, PackageCatalogRow,
    PackageProductCatalogRow, ProductCatalogRow, StoreListingRow,
};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::v2::{self, V2Error};

/// The catalog routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/apps", get(apps_list))
        .route("/v2/projects/{project_id}/apps/{app_id}", get(app_detail))
        .route("/v2/projects/{project_id}/products", get(products_list))
        .route(
            "/v2/projects/{project_id}/products/{product_id}",
            get(product_detail),
        )
        .route(
            "/v2/projects/{project_id}/entitlements",
            get(entitlements_list),
        )
        .route(
            "/v2/projects/{project_id}/entitlements/{entitlement_id}",
            get(entitlement_detail),
        )
        .route("/v2/projects/{project_id}/offerings", get(offerings_list))
        .route(
            "/v2/projects/{project_id}/offerings/{offering_id}",
            get(offering_detail),
        )
        .merge(catalog_write::routes())
        .merge(web_domain::routes())
}

/// The catalog writes (self-contained until the router merge), declared here so the block needs no
/// `lib.rs` edit.
#[path = "catalog_write.rs"]
pub(crate) mod catalog_write;

/// The web domain writes (`PUT …/web_domain` and its verify action).
#[path = "web_domain.rs"]
pub(crate) mod web_domain;

// ---- Handlers -------------------------------------------------------------------------------

async fn apps_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match apps_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn apps_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read",
    )
    .await?;
    let rows = catalog_v2::apps(&client, project_id).await?;
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        app_json,
    )?;
    drop(client);
    Ok(body)
}

async fn app_detail(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match app_detail_answer(&state, &project_id, &app_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn app_detail_answer(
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
        "project_configuration:apps:read",
    )
    .await?;
    let row = catalog_v2::app(&client, project_id, app_id)
        .await?
        .ok_or_else(|| v2::not_found("App"))?;
    drop(client);
    Ok(app_json(&row))
}

async fn products_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match products_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn products_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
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
    let app_id = first(query, "app_id");
    let rows = catalog_v2::products(&client, project_id, app_id).await?;
    let expands = expands(query);
    let apps = if expands.contains("items.app") {
        Some(apps_by_id(&client, project_id).await?)
    } else {
        None
    };
    let with_price = expands.contains("items.indicative_price");
    let context = if with_price || expands.contains("items.store_details") {
        Some(
            price_context(
                &client,
                project_id,
                &rows,
                expands.contains("items.store_details"),
            )
            .await?,
        )
    } else {
        None
    };
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        |row| {
            product_json(
                row,
                apps.as_ref().and_then(|apps| apps.get(&row.app_id)),
                with_price,
                context.as_ref(),
            )
        },
    )?;
    drop(client);
    Ok(body)
}

async fn product_detail(
    State(state): State<AppState>,
    Path((project_id, product_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match product_detail_answer(&state, &project_id, &product_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn product_detail_answer(
    state: &AppState,
    project_id: &str,
    product_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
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
    let row = catalog_v2::product(&client, project_id, product_id)
        .await?
        .ok_or_else(|| v2::not_found("Product"))?;
    let expands = expands(query);
    let app = if expands.contains("app") {
        apps_by_id(&client, project_id).await?.remove(&row.app_id)
    } else {
        None
    };
    let with_price = expands.contains("indicative_price");
    let context = if with_price || expands.contains("store_details") {
        Some(
            price_context(
                &client,
                project_id,
                std::slice::from_ref(&row),
                expands.contains("store_details"),
            )
            .await?,
        )
    } else {
        None
    };
    drop(client);
    Ok(product_json(
        &row,
        app.as_ref(),
        with_price,
        context.as_ref(),
    ))
}

async fn entitlements_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match entitlements_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn entitlements_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:entitlements:read",
    )
    .await?;
    let rows = catalog_v2::entitlements(&client, project_id).await?;
    let products = if expands(query).contains("items.product") {
        let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
        let attached = catalog_v2::entitlement_products(&client, project_id, &ids).await?;
        let mut by_entitlement: HashMap<String, Vec<ProductCatalogRow>> =
            ids.iter().map(|id| (id.clone(), Vec::new())).collect();
        for row in attached {
            if let Some(products) = by_entitlement.get_mut(&row.entitlement_id) {
                products.push(row.product);
            }
        }
        Some(by_entitlement)
    } else {
        None
    };
    let base = project_base(project_id);
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        |row| {
            entitlement_json(
                row,
                products
                    .as_ref()
                    .and_then(|products| products.get(&row.id))
                    .map(Vec::as_slice),
                &base,
            )
        },
    )?;
    drop(client);
    Ok(body)
}

async fn entitlement_detail(
    State(state): State<AppState>,
    Path((project_id, entitlement_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match entitlement_detail_answer(&state, &project_id, &entitlement_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn entitlement_detail_answer(
    state: &AppState,
    project_id: &str,
    entitlement_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:entitlements:read",
    )
    .await?;
    let row = catalog_v2::entitlement(&client, project_id, entitlement_id)
        .await?
        .ok_or_else(|| v2::not_found("Entitlement"))?;
    let products = if expands(query).contains("product") {
        let attached =
            catalog_v2::entitlement_products(&client, project_id, std::slice::from_ref(&row.id))
                .await?;
        Some(
            attached
                .into_iter()
                .map(|row| row.product)
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };
    drop(client);
    let base = project_base(project_id);
    Ok(entitlement_json(&row, products.as_deref(), &base))
}

async fn offerings_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match offerings_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn offerings_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    let rows = catalog_v2::offerings(&client, project_id).await?;
    let shaped = shape_offerings(&client, project_id, &rows, &expands(query), "items.").await?;
    let shapes: HashMap<&str, &Value> = rows
        .iter()
        .zip(&shaped)
        .map(|(row, shape)| (row.id.as_str(), shape))
        .collect();
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        |row| shapes[row.id.as_str()].clone(),
    )?;
    drop(client);
    Ok(body)
}

async fn offering_detail(
    State(state): State<AppState>,
    Path((project_id, offering_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match offering_detail_answer(&state, &project_id, &offering_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn offering_detail_answer(
    state: &AppState,
    project_id: &str,
    offering_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read",
    )
    .await?;
    let row = catalog_v2::offering(&client, project_id, offering_id)
        .await?
        .ok_or_else(|| v2::not_found("Offering"))?;
    let mut shaped = shape_offerings(
        &client,
        project_id,
        std::slice::from_ref(&row),
        &expands(query),
        "",
    )
    .await?;
    drop(client);
    Ok(shaped.pop().expect("one offering"))
}

// ---- Shared plumbing ------------------------------------------------------------------------

use crate::v2::{authorize, database, embedded_list, expands, first, paginate, project_base};

// ---- `appShape` -----------------------------------------------------------------------------

/// `appsById`: the project's apps keyed by id.
async fn apps_by_id(
    client: &fr_db::Client,
    project_id: &str,
) -> Result<HashMap<String, AppCatalogRow>, V2Error> {
    Ok(catalog_v2::apps(client, project_id)
        .await?
        .into_iter()
        .map(|row| (row.id.clone(), row))
        .collect())
}

// ---- `appShape` -----------------------------------------------------------------------------

/// `appShape` (`routes/v2/shapes.ts`). Secrets are sealed in `apps.secrets`; only `secret_hints`
/// and the non-secret `credentials` are read, so nothing here can print a key.
pub(crate) fn app_json(app: &AppCatalogRow) -> Value {
    let credentials = app.credentials.as_object();
    let hints = app.secret_hints.as_object();
    let cred_str = |key: &str| {
        credentials
            .and_then(|map| map.get(key))
            .and_then(Value::as_str)
    };
    let has = |key: &str| cred_str(key).is_some_and(|value| !value.trim().is_empty());
    let hint = |key: &str| {
        hints
            .and_then(|map| map.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let secret_set = |field: &str| {
        hints.and_then(|map| map.get(field)).is_some()
            || credentials
                .and_then(|map| map.get(field))
                .and_then(secret_text)
                .is_some()
    };
    let apple_key_configured = (secret_set("subscription_private_key")
        || secret_set("private_key"))
        && (has("subscription_key_id") || has("key_id"))
        && (has("subscription_key_issuer") || has("issuer_id"));
    let connect_key_configured = secret_set("app_store_connect_api_key")
        && has("app_store_connect_api_key_id")
        && has("app_store_connect_api_key_issuer");
    let google_key_configured =
        secret_set("play_service_account_credentials_json") || secret_set("service_account");

    let mut common = Map::new();
    common.insert("object".to_owned(), json!("app"));
    common.insert("id".to_owned(), json!(app.id));
    common.insert("name".to_owned(), json!(app.name));
    common.insert(
        "created_at".to_owned(),
        json!(app.created_at.timestamp_millis()),
    );
    common.insert("type".to_owned(), json!(app.app_type));
    common.insert("project_id".to_owned(), json!(app.project_id));
    common.insert(
        "custom_url_scheme".to_owned(),
        json!(format!(
            "rc-{}",
            strip_lowercase_prefix(&app.public_key)
                .chars()
                .take(10)
                .collect::<String>()
                .to_lowercase()
        )),
    );

    match app.app_type.as_str() {
        "app_store" => {
            common.insert(
                "app_store".to_owned(),
                json!({
                    "bundle_id": app.bundle_id.clone().unwrap_or_default(),
                    "app_store_connect_api_key_configured": connect_key_configured,
                    "subscription_key_configured": apple_key_configured,
                    "app_store_connect_vendor_number": cred_str("app_store_connect_vendor_number"),
                }),
            );
        }
        "mac_app_store" => {
            common.insert(
                "mac_app_store".to_owned(),
                json!({ "bundle_id": app.bundle_id.clone().unwrap_or_default() }),
            );
        }
        "play_store" => {
            common.insert(
                "play_store".to_owned(),
                json!({
                    "package_name": app.bundle_id.clone().unwrap_or_default(),
                    "play_service_account_credentials_configured": google_key_configured,
                }),
            );
        }
        "amazon" => {
            common.insert(
                "amazon".to_owned(),
                json!({ "package_name": app.bundle_id.clone().unwrap_or_default() }),
            );
        }
        "stripe" => {
            common.insert(
                "stripe".to_owned(),
                json!({ "stripe_account_id": cred_str("stripe_account_id") }),
            );
        }
        "rc_billing" => {
            let name = cred_str("app_name").unwrap_or(&app.name);
            common.insert(
                "rc_billing".to_owned(),
                json!({
                    "stripe_account_id": cred_str("stripe_account_id"),
                    "seller_company_name": name,
                    "app_name": name,
                    "support_email": cred_str("support_email"),
                    "default_currency": cred_str("default_currency").unwrap_or("USD"),
                }),
            );
        }
        "roku" => {
            common.insert(
                "roku".to_owned(),
                json!({
                    "roku_channel_id": cred_str("roku_channel_id"),
                    "roku_channel_name": cred_str("roku_channel_name"),
                }),
            );
        }
        "paddle" => {
            let sandbox = match hint("paddle_api_key") {
                Some(hint) if hint.starts_with("pdl_sdbx_") => true,
                Some(hint) if hint.starts_with("pdl_live_") => false,
                _ => {
                    credentials
                        .and_then(|map| map.get("paddle_is_sandbox"))
                        .and_then(Value::as_bool)
                        == Some(true)
                }
            };
            common.insert(
                "paddle".to_owned(),
                json!({ "paddle_is_sandbox": sandbox, "paddle_api_key": null }),
            );
        }
        "galaxy" => {
            common.insert(
                "galaxy".to_owned(),
                json!({ "package_name": app.bundle_id.clone().unwrap_or_default() }),
            );
        }
        _ => {}
    }
    Value::Object(common)
}

/// `publicKey.replace(/^[a-z]+_/, "")`: one leading run of lowercase ASCII letters and its `_`.
fn strip_lowercase_prefix(key: &str) -> &str {
    let bytes = key.as_bytes();
    let mut index = 0;
    while index < bytes.len() && bytes[index].is_ascii_lowercase() {
        index += 1;
    }
    if index > 0 && bytes.get(index) == Some(&b'_') {
        &key[index + 1..]
    } else {
        key
    }
}

/// `secretText(v)`: a trimmed non-empty string, or an object as its JSON; anything else is not set.
fn secret_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty()).then(|| text.to_owned())
        }
        Value::Object(map) => serde_json::to_string(map).ok(),
        _ => None,
    }
}

// ---- `productShape` and store prices --------------------------------------------------------

/// `PriceContext` (`shapes.ts`), keyed like the TypeScript maps.
struct PriceContext {
    /// `${appId}|${storeIdentifier}`.
    listings: HashMap<String, StoreListingRow>,
    /// app id → the app's last refresh status.
    syncs: HashMap<String, String>,
    /// product id → the Stripe web product's price.
    web: HashMap<String, WebPrice>,
    /// `store_details` was asked for.
    details: bool,
}

struct WebPrice {
    amount_micros: i64,
    currency: String,
}

/// `priceContext`: one query per table, filtered by the project.
async fn price_context(
    client: &fr_db::Client,
    project_id: &str,
    products: &[ProductCatalogRow],
    details: bool,
) -> Result<PriceContext, V2Error> {
    let mut app_ids: Vec<String> = Vec::new();
    for product in products {
        if !app_ids.iter().any(|id| id == &product.app_id) {
            app_ids.push(product.app_id.clone());
        }
    }
    let product_ids: Vec<String> = products.iter().map(|product| product.id.clone()).collect();
    let mut listings = HashMap::new();
    let mut syncs = HashMap::new();
    if !app_ids.is_empty() {
        for listing in catalog_v2::store_listings(client, project_id, &app_ids).await? {
            listings.insert(
                format!("{}|{}", listing.app_id, listing.store_identifier),
                listing,
            );
        }
        for sync in catalog_v2::store_listing_syncs(client, project_id, &app_ids).await? {
            syncs.insert(sync.app_id, sync.status);
        }
    }
    let mut web = HashMap::new();
    if !product_ids.is_empty() {
        for row in catalog_v2::web_products(client, project_id, &product_ids).await? {
            let amount = from_minor(row.amount_minor, &row.currency);
            web.insert(
                row.product_id,
                WebPrice {
                    amount_micros: js_round(amount * 1_000_000.0) as i64,
                    currency: row.currency,
                },
            );
        }
    }
    Ok(PriceContext {
        listings,
        syncs,
        web,
        details,
    })
}

/// `fromMinor` (`stores/stripe/map.ts`): the currency's minor unit to its major unit.
pub(crate) fn from_minor(amount: i64, currency: &str) -> f64 {
    const ZERO_DECIMAL: [&str; 16] = [
        "bif", "clp", "djf", "gnf", "jpy", "kmf", "krw", "mga", "pyg", "rwf", "ugx", "vnd", "vuv",
        "xaf", "xof", "xpf",
    ];
    const THREE_DECIMAL: [&str; 5] = ["bhd", "jod", "kwd", "omr", "tnd"];
    let currency = currency.to_lowercase();
    let amount = amount as f64;
    if ZERO_DECIMAL.contains(&currency.as_str()) {
        amount
    } else if THREE_DECIMAL.contains(&currency.as_str()) {
        js_round(amount) / 1000.0
    } else {
        js_round(amount) / 100.0
    }
}

/// `productShape(p)` without the price, the store details or the app: what a web product embeds.
pub(crate) fn product_shape_json(product: &ProductCatalogRow) -> Value {
    product_json(product, None, false, None)
}

/// `productShape`. `with_price` adds `indicative_price` (possibly null); `context.details` adds
/// `store_details` (possibly null); `app` adds the expanded app object.
fn product_json(
    product: &ProductCatalogRow,
    app: Option<&AppCatalogRow>,
    with_price: bool,
    context: Option<&PriceContext>,
) -> Value {
    let one_time = matches!(
        product.product_type.as_str(),
        "consumable" | "non_consumable" | "one_time" | "non_renewing_subscription"
    );
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("product"));
    out.insert("id".to_owned(), json!(product.id));
    out.insert(
        "store_identifier".to_owned(),
        json!(product.store_identifier),
    );
    out.insert("type".to_owned(), json!(product.product_type));
    out.insert("state".to_owned(), json!(product.state));
    if product.product_type == "subscription" {
        out.insert(
            "subscription".to_owned(),
            json!({
                "duration": product.duration,
                "grace_period_duration": null,
                "trial_duration": null,
            }),
        );
    }
    if one_time {
        let consumable = match product.product_type.as_str() {
            "consumable" => json!(true),
            "non_consumable" => json!(false),
            _ => Value::Null,
        };
        out.insert(
            "one_time".to_owned(),
            json!({ "is_consumable": consumable }),
        );
    }
    out.insert(
        "created_at".to_owned(),
        json!(product.created_at.timestamp_millis()),
    );
    out.insert("app_id".to_owned(), json!(product.app_id));
    out.insert("display_name".to_owned(), json!(product.display_name));
    if with_price {
        out.insert(
            "indicative_price".to_owned(),
            indicative_price(product, context).unwrap_or(Value::Null),
        );
    }
    if context.is_some_and(|context| context.details) {
        let listing = context.and_then(|context| {
            context
                .listings
                .get(&format!("{}|{}", product.app_id, product.store_identifier))
        });
        let sync = context.and_then(|context| context.syncs.get(&product.app_id));
        out.insert(
            "store_details".to_owned(),
            listing
                .map(|listing| store_details(listing, sync))
                .unwrap_or(Value::Null),
        );
    }
    if let Some(app) = app {
        out.insert("app".to_owned(), app_json(app));
    }
    Value::Object(out)
}

/// `indicativePriceOf`: the Test Store price, else the cached store base price, else the Stripe web
/// product's price; `None` when none is known (`null` in the response).
fn indicative_price(product: &ProductCatalogRow, context: Option<&PriceContext>) -> Option<Value> {
    let test_currency = product
        .test_store_price_currency
        .as_deref()
        .filter(|currency| !currency.is_empty());
    if let (Some(micros), Some(currency)) = (product.test_store_price_micros, test_currency) {
        return Some(json!({
            "object": "indicative_price",
            "currency": currency,
            "country": null,
            "amount_micros": micros,
        }));
    }
    if let Some(listing) = context.and_then(|context| {
        context
            .listings
            .get(&format!("{}|{}", product.app_id, product.store_identifier))
    }) && let (Some(micros), Some(currency)) = (
        listing.base_price_micros,
        listing
            .base_currency
            .as_deref()
            .filter(|value| !value.is_empty()),
    ) {
        let territory = listing.base_territory.as_deref();
        let country = match territory {
            Some("USA") | Some("US") => Some("US"),
            Some(code) if code.len() == 2 && code.bytes().all(|b| b.is_ascii_uppercase()) => {
                Some(code)
            }
            _ => None,
        };
        return Some(json!({
            "object": "indicative_price",
            "currency": currency.to_uppercase(),
            "country": country,
            "amount_micros": micros,
        }));
    }
    context
        .and_then(|context| context.web.get(&product.id))
        .map(|web| {
            json!({
                "object": "indicative_price",
                "currency": web.currency.to_uppercase(),
                "country": null,
                "amount_micros": web.amount_micros,
            })
        })
}

/// `storeDetailsOf`: the store's status, base price and last refresh, or `null` without a listing.
fn store_details(listing: &StoreListingRow, sync: Option<&String>) -> Value {
    let price = match (
        listing.base_price_micros,
        listing
            .base_currency
            .as_deref()
            .filter(|value| !value.is_empty()),
    ) {
        (Some(micros), Some(currency)) => json!({
            "amount_micros": micros,
            "currency": currency,
            "territory": listing.base_territory,
        }),
        _ => Value::Null,
    };
    json!({
        "object": "store_details",
        "status": listing
            .store_state
            .as_deref()
            .filter(|value| !value.is_empty())
            .map(str::to_lowercase),
        "store_state": listing.store_state,
        "price": price,
        "territories": listing.price_count,
        "duration": listing.duration,
        "display_name": listing.display_name,
        "editable": listing.editable,
        "refreshed_at": listing.refreshed_at.timestamp_millis(),
        "refresh_status": sync,
    })
}

// ---- `entitlementShape` ---------------------------------------------------------------------

/// `entitlementShape`. `products` is the embedded list when the expand asked for it.
pub(crate) fn entitlement_json(
    entitlement: &EntitlementCatalogRow,
    products: Option<&[ProductCatalogRow]>,
    base: &str,
) -> Value {
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("entitlement"));
    out.insert("id".to_owned(), json!(entitlement.id));
    out.insert("project_id".to_owned(), json!(entitlement.project_id));
    out.insert("lookup_key".to_owned(), json!(entitlement.lookup_key));
    out.insert("display_name".to_owned(), json!(entitlement.display_name));
    out.insert(
        "created_at".to_owned(),
        json!(entitlement.created_at.timestamp_millis()),
    );
    out.insert("state".to_owned(), json!(entitlement.state));
    if let Some(products) = products {
        let url = format!("{base}/entitlements/{}/products", entitlement.id);
        out.insert(
            "products".to_owned(),
            embedded_list(
                &url,
                products
                    .iter()
                    .map(|product| product_json(product, None, false, None))
                    .collect(),
            ),
        );
    }
    Value::Object(out)
}

// ---- `offeringShape` and `packageShape` -----------------------------------------------------

/// `shapeOfferings`: the offerings with their paywall id and, when asked for, their packages (and
/// their products). `prefix` is `items.` for a list and empty for the detail.
pub(crate) async fn shape_offerings(
    client: &fr_db::Client,
    project_id: &str,
    rows: &[OfferingCatalogRow],
    expands: &BTreeSet<String>,
    prefix: &str,
) -> Result<Vec<Value>, V2Error> {
    let offering_ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    let paywalls: HashMap<String, String> =
        catalog_v2::paywall_ids(client, project_id, &offering_ids)
            .await?
            .into_iter()
            .map(|row| (row.offering_id, row.id))
            .collect();
    let base = project_base(project_id);
    let package_expanded = expands.contains(&format!("{prefix}package"))
        || expands.contains(&format!("{prefix}package.product"));
    if !package_expanded {
        return Ok(rows
            .iter()
            .map(|row| offering_json(row, paywalls.get(&row.id).map(String::as_str)))
            .collect());
    }

    let packages = catalog_v2::packages_for(client, &offering_ids).await?;
    let products = if expands.contains(&format!("{prefix}package.product")) {
        let package_ids: Vec<String> = packages.iter().map(|package| package.id.clone()).collect();
        let attached = catalog_v2::package_products(client, project_id, &package_ids).await?;
        let mut by_package: HashMap<String, Vec<PackageProductCatalogRow>> = packages
            .iter()
            .map(|package| (package.id.clone(), Vec::new()))
            .collect();
        for row in attached {
            if let Some(products) = by_package.get_mut(&row.package_id) {
                products.push(row);
            }
        }
        Some(by_package)
    } else {
        None
    };

    Ok(rows
        .iter()
        .map(|offering| {
            let own: Vec<&PackageCatalogRow> = packages
                .iter()
                .filter(|package| package.offering_id == offering.id)
                .collect();
            let packages_json: Vec<Value> = own
                .iter()
                .map(|package| {
                    let expanded = products.as_ref().map(|products| {
                        products
                            .get(&package.id)
                            .map(|rows| {
                                rows.iter()
                                    .map(|row| {
                                        json!({
                                            "product": product_json(&row.product, None, false, None),
                                            "eligibility_criteria": row.eligibility_criteria,
                                        })
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default()
                    });
                    package_json(package, expanded, &base)
                })
                .collect();
            let mut out = offering_base(offering, paywalls.get(&offering.id).map(String::as_str));
            let url = format!("{base}/offerings/{}/packages", offering.id);
            out.insert("packages".to_owned(), embedded_list(&url, packages_json));
            Value::Object(out)
        })
        .collect())
}

/// `offeringShape` without packages.
pub(crate) fn offering_json(offering: &OfferingCatalogRow, paywall_id: Option<&str>) -> Value {
    Value::Object(offering_base(offering, paywall_id))
}

/// The offering members every shape carries.
fn offering_base(offering: &OfferingCatalogRow, paywall_id: Option<&str>) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("offering"));
    out.insert("id".to_owned(), json!(offering.id));
    out.insert("lookup_key".to_owned(), json!(offering.lookup_key));
    out.insert("display_name".to_owned(), json!(offering.display_name));
    out.insert("is_current".to_owned(), json!(offering.is_current));
    out.insert(
        "created_at".to_owned(),
        json!(offering.created_at.timestamp_millis()),
    );
    out.insert("project_id".to_owned(), json!(offering.project_id));
    out.insert("state".to_owned(), json!(offering.state));
    out.insert("paywall_id".to_owned(), json!(paywall_id));
    out.insert("metadata".to_owned(), json!(offering.metadata));
    out
}

/// `packageShape`: `products` is the embedded list when the package was expanded with `.product`.
pub(crate) fn package_json(
    package: &PackageCatalogRow,
    products: Option<Vec<Value>>,
    base: &str,
) -> Value {
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("package"));
    out.insert("id".to_owned(), json!(package.id));
    out.insert("lookup_key".to_owned(), json!(package.lookup_key));
    out.insert("display_name".to_owned(), json!(package.display_name));
    out.insert("position".to_owned(), json!(package.position));
    out.insert(
        "created_at".to_owned(),
        json!(package.created_at.timestamp_millis()),
    );
    if let Some(products) = products {
        let url = format!("{base}/packages/{}/products", package.id);
        out.insert("products".to_owned(), embedded_list(&url, products));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v2::{encode_uri_component, form_encode, page_limit};

    #[test]
    fn limit_parsing_matches_number_and_the_clamp() {
        let q = |value: &str| vec![("limit".to_owned(), value.to_owned())];
        assert_eq!(page_limit(&[]), 20);
        assert_eq!(page_limit(&q("7")), 7);
        assert_eq!(page_limit(&q("")), 1);
        assert_eq!(page_limit(&q("0")), 1);
        assert_eq!(page_limit(&q("-5")), 1);
        assert_eq!(page_limit(&q("2.9")), 2);
        assert_eq!(page_limit(&q("1e2")), 100);
        assert_eq!(page_limit(&q("0x10")), 16);
        assert_eq!(page_limit(&q("101")), 100);
        assert_eq!(page_limit(&q("abc")), 20);
        assert_eq!(page_limit(&q("Infinity")), 20);
    }

    #[test]
    fn expand_values_are_repeated_and_comma_separated() {
        let query = vec![
            ("expand".to_owned(), " items.package ".to_owned()),
            (
                "expand".to_owned(),
                "items.package.product,items.app".to_owned(),
            ),
            ("expand".to_owned(), ",".to_owned()),
            ("limit".to_owned(), "1".to_owned()),
        ];
        let set = expands(&query);
        assert!(set.contains("items.package"));
        assert!(set.contains("items.package.product"));
        assert!(set.contains("items.app"));
        assert_eq!(set.len(), 3);
    }

    #[test]
    fn query_encoding_matches_url_search_params() {
        let params = vec![
            ("limit".to_owned(), "2".to_owned()),
            (
                "expand".to_owned(),
                "items.package.product,items.app".to_owned(),
            ),
            ("app_id".to_owned(), "app a+b".to_owned()),
        ];
        assert_eq!(
            form_encode(&params),
            "limit=2&expand=items.package.product%2Citems.app&app_id=app+a%2Bb"
        );
    }

    #[test]
    fn uri_component_encoding_matches_javascript() {
        assert_eq!(encode_uri_component("proj_1"), "proj_1");
        assert_eq!(encode_uri_component("a b"), "a%20b");
        assert_eq!(encode_uri_component("é"), "%C3%A9");
        assert_eq!(encode_uri_component("!'()*~-._"), "!'()*~-._");
        assert_eq!(encode_uri_component("a/b?c&d=e"), "a%2Fb%3Fc%26d%3De");
    }

    #[test]
    fn custom_url_scheme_strips_one_lowercase_prefix() {
        assert_eq!(
            strip_lowercase_prefix("appl_0123456789abcdef"),
            "0123456789abcdef"
        );
        assert_eq!(strip_lowercase_prefix("test_0123456789"), "0123456789");
        assert_eq!(strip_lowercase_prefix("ab_cd_ef"), "cd_ef");
        assert_eq!(strip_lowercase_prefix("UPPER_x"), "UPPER_x");
        assert_eq!(strip_lowercase_prefix("9lives_x"), "9lives_x");
    }

    #[test]
    fn minor_units_match_from_minor() {
        assert_eq!(from_minor(1999, "USD"), 19.99);
        assert_eq!(from_minor(1999, "usd"), 19.99);
        assert_eq!(from_minor(1000, "JPY"), 1000.0);
        assert_eq!(from_minor(1234, "KWD"), 1.234);
    }

    fn app_row(
        kind: &str,
        bundle_id: Option<&str>,
        credentials: Value,
        secret_hints: Value,
    ) -> AppCatalogRow {
        AppCatalogRow {
            id: "app_x".to_owned(),
            project_id: "proj_x".to_owned(),
            name: "The app".to_owned(),
            app_type: kind.to_owned(),
            bundle_id: bundle_id.map(str::to_owned),
            public_key: "test_0123456789abcdef".to_owned(),
            credentials,
            secrets: None,
            secret_hints,
            created_at: chrono::DateTime::from_timestamp_millis(1_767_225_600_000).unwrap(),
        }
    }

    fn common(kind: &str) -> Value {
        json!({
            "object": "app", "id": "app_x", "name": "The app",
            "created_at": 1_767_225_600_000i64, "type": kind, "project_id": "proj_x",
            "custom_url_scheme": "rc-0123456789"
        })
    }

    fn merged(kind: &str, member: &str, value: Value) -> Value {
        let mut app = common(kind);
        app[member] = value;
        app
    }

    #[test]
    fn app_shape_covers_every_store_branch() {
        // Every store's member, exactly like the TypeScript switch.
        assert_eq!(
            app_json(&app_row(
                "mac_app_store",
                Some("com.example.mac"),
                json!({}),
                json!({})
            )),
            merged(
                "mac_app_store",
                "mac_app_store",
                json!({"bundle_id": "com.example.mac"})
            )
        );
        assert_eq!(
            app_json(&app_row(
                "amazon",
                Some("com.amazon.app"),
                json!({}),
                json!({})
            )),
            merged(
                "amazon",
                "amazon",
                json!({"package_name": "com.amazon.app"})
            )
        );
        assert_eq!(
            app_json(&app_row(
                "stripe",
                None,
                json!({"stripe_account_id": "acct_1"}),
                json!({})
            )),
            merged("stripe", "stripe", json!({"stripe_account_id": "acct_1"}))
        );
        assert_eq!(
            app_json(&app_row("stripe", None, json!({}), json!({}))),
            merged("stripe", "stripe", json!({"stripe_account_id": null}))
        );
        assert_eq!(
            app_json(&app_row(
                "rc_billing",
                None,
                json!({
                    "app_name": "Web shop",
                    "support_email": "help@example.com",
                    "default_currency": "EUR",
                    "stripe_account_id": "acct_web"
                }),
                json!({})
            )),
            merged(
                "rc_billing",
                "rc_billing",
                json!({
                    "stripe_account_id": "acct_web",
                    "seller_company_name": "Web shop",
                    "app_name": "Web shop",
                    "support_email": "help@example.com",
                    "default_currency": "EUR"
                })
            )
        );
        // No app name or currency: the row's name and USD.
        assert_eq!(
            app_json(&app_row("rc_billing", None, json!({}), json!({}))),
            merged(
                "rc_billing",
                "rc_billing",
                json!({
                    "stripe_account_id": null,
                    "seller_company_name": "The app",
                    "app_name": "The app",
                    "support_email": null,
                    "default_currency": "USD"
                })
            )
        );
        assert_eq!(
            app_json(&app_row(
                "roku",
                None,
                json!({"roku_channel_id": "12345", "roku_channel_name": "Catalog"}),
                json!({})
            )),
            merged(
                "roku",
                "roku",
                json!({"roku_channel_id": "12345", "roku_channel_name": "Catalog"})
            )
        );
        assert_eq!(
            app_json(&app_row(
                "galaxy",
                Some("com.galaxy.app"),
                json!({}),
                json!({})
            )),
            merged(
                "galaxy",
                "galaxy",
                json!({"package_name": "com.galaxy.app"})
            )
        );
        // No store member for a Test Store app.
        assert_eq!(
            app_json(&app_row("test_store", None, json!({}), json!({}))),
            common("test_store")
        );

        // Apple: the two keys from hints and from plain credentials (apps saved before sealing), and
        // the vendor number only when it is a string.
        let apple = app_row(
            "app_store",
            Some("com.example.app"),
            json!({
                "subscription_key_id": "KEY1",
                "subscription_key_issuer": "ISS1",
                "app_store_connect_api_key_id": "CONN1",
                "app_store_connect_api_key_issuer": "CISS1",
                "app_store_connect_vendor_number": "VENDOR1"
            }),
            json!({"subscription_private_key": "set", "app_store_connect_api_key": "set"}),
        );
        assert_eq!(
            app_json(&apple),
            merged(
                "app_store",
                "app_store",
                json!({
                    "bundle_id": "com.example.app",
                    "app_store_connect_api_key_configured": true,
                    "subscription_key_configured": true,
                    "app_store_connect_vendor_number": "VENDOR1"
                })
            )
        );
        let sealed_apple = app_row(
            "app_store",
            None,
            json!({
                "subscription_private_key": "-----BEGIN PRIVATE KEY-----",
                "key_id": "KEY2",
                "issuer_id": "ISS2",
                "app_store_connect_api_key": "  "
            }),
            json!({}),
        );
        assert_eq!(
            app_json(&sealed_apple)["app_store"],
            json!({
                "bundle_id": "",
                "app_store_connect_api_key_configured": false,
                "subscription_key_configured": true,
                "app_store_connect_vendor_number": null
            })
        );

        // Paddle: the hint's environment first, then the legacy boolean; the key is never returned.
        let paddle = |credentials: Value, hints: Value| {
            app_json(&app_row("paddle", None, credentials, hints))
        };
        assert_eq!(
            paddle(
                json!({"paddle_is_sandbox": false}),
                json!({"paddle_api_key": "pdl_sdbx_apikey_0123"})
            )["paddle"],
            json!({"paddle_is_sandbox": true, "paddle_api_key": null})
        );
        assert_eq!(
            paddle(
                json!({"paddle_is_sandbox": true}),
                json!({"paddle_api_key": "pdl_live_apikey_0123"})
            )["paddle"],
            json!({"paddle_is_sandbox": false, "paddle_api_key": null})
        );
        assert_eq!(
            paddle(json!({"paddle_is_sandbox": true}), json!({}))["paddle"],
            json!({"paddle_is_sandbox": true, "paddle_api_key": null})
        );
        assert_eq!(
            paddle(json!({}), json!({}))["paddle"],
            json!({"paddle_is_sandbox": false, "paddle_api_key": null})
        );

        // Play: the service account under either field name.
        let play = |hints: Value| {
            app_json(&app_row(
                "play_store",
                Some("com.example.play"),
                json!({}),
                hints,
            ))
        };
        assert_eq!(
            play(json!({"service_account": "{\"client_email\":\"a@b.c\"}"}))["play_store"],
            json!({
                "package_name": "com.example.play",
                "play_service_account_credentials_configured": true
            })
        );
        assert_eq!(
            play(json!({}))["play_store"],
            json!({
                "package_name": "com.example.play",
                "play_service_account_credentials_configured": false
            })
        );
    }

    #[test]
    fn custom_url_scheme_uses_the_public_key_without_its_prefix() {
        let mut row = app_row("test_store", None, json!({}), json!({}));
        row.public_key = "9lives_x".to_owned();
        assert_eq!(app_json(&row)["custom_url_scheme"], json!("rc-9lives_x"));
        row.public_key = "TEST_0123456789".to_owned();
        assert_eq!(app_json(&row)["custom_url_scheme"], json!("rc-test_01234"));
    }
}
