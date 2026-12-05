//! The API v2 catalog writes: products, offerings and entitlements' create/update/delete,
//! offerings' archive/unarchive/duplicate, packages and their products, entitlements' products,
//! Test Store prices, in-app currencies, creating a product in its store, and the ownership
//! transfer.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/offerings.ts` (every route below but the read of an offering);
//! - `apps/server/src/routes/v2/products.ts` (create, update, delete, `listPrices` and the price
//!   writes);
//! - `apps/server/src/services/test-store-prices.ts` through [`fr_db::catalog_write`];
//! - `apps/server/src/routes/v2/entitlements.ts` (the three product routes);
//! - `apps/server/src/routes/v2/virtual-currencies.ts` (`currencyShape` and the four definition
//!   routes);
//! - `apps/server/src/routes/v2/store-ops.ts` (`create_in_store` and `v2StoreError`);
//! - `apps/server/src/routes/v2/setup.ts` (`transfer_ownership`).
//!
//! Wire rules kept exactly:
//! - every write needs its own `project_configuration:*:read_write` scope, checked after the
//!   principal and the project membership;
//! - zod validation order: the first issue is the answer, `param: message`, and a missing body is
//!   `{}` (`read_json`);
//! - a lookup key already used is a 409 `resource_already_exists` naming `lookup_key`, an unknown
//!   product id in an attach is a 400 naming the list, and a second product of the same app in a
//!   package is a 409 `invalid_request` unless the Google SDK eligibility ranges do not overlap;
//! - the current offering cannot be archived (422), an archived one cannot be made current (422),
//!   and an experiment that may still serve an offering keeps it from being archived or deleted;
//! - deleting a product, offering or entitlement is a plain delete: the foreign keys cascade
//!   (`package_products`, `entitlement_products`, `packages`, `paywalls.offering_id` set null) and
//!   an offering delete also clears the customers' override that named it, exactly like the
//!   TypeScript — which has no "still referenced" guard on any of the three deletes;
//! - `deleted_at`, `created_at` and the price writes' timestamps are the request time;
//! - `GET …/prices` serves Test Store prices (default first) and the Stripe price of a Web Billing
//!   product, and refuses any other product with the TypeScript's 400 naming `product_id`.
//!
//! `create_in_store` creates the product in App Store Connect (`appByBundleId`, the subscription
//! group found or created by reference name, `createSubscription`/`createInAppPurchase`) or in
//! Google Play (`monetization.subscriptions.create` with one listing in the app's default
//! language), and answers `{created_product}` exactly like the TypeScript.
//!
//! Known gaps versus the TypeScript (recorded in the block report):
//! - `transfer_ownership` cannot see a FullRevenue AI caller (`principal.via`); such a session is
//!   treated as a dashboard user, and the ownership email is plain text rather than the layout
//!   template;
//! - the audit log middleware is a v2-wide gap recorded in [`crate::v2`].

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use fr_db::catalog_v2::{OfferingCatalogRow, PackageCatalogRow, ProductCatalogRow};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::catalog::{
    entitlement_json, offering_json, package_json, price_context, product_json, product_shape_json,
    shape_offerings,
};
use crate::v2::settings::project_settings_json;
use crate::v2::{
    self, V2Error, authorize, authorize_principal, database, expands, not_found, paginate,
    project_base, read_json, request_now, zod_issue,
};
use fr_db::Executor;

/// The routes this module owns (merged by [`crate::catalog::routes`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/offerings/{offering_id}/actions/archive",
            post(offering_archive),
        )
        .route(
            "/v2/projects/{project_id}/offerings",
            post(offering_create),
        )
        .route(
            "/v2/projects/{project_id}/offerings/{offering_id}",
            post(offering_update).delete(offering_delete),
        )
        .route(
            "/v2/projects/{project_id}/products",
            post(product_create),
        )
        .route(
            "/v2/projects/{project_id}/products/{product_id}",
            post(product_update).delete(product_delete),
        )
        .route(
            "/v2/projects/{project_id}/entitlements",
            post(entitlement_create),
        )
        .route(
            "/v2/projects/{project_id}/entitlements/{entitlement_id}",
            post(entitlement_update).delete(entitlement_delete),
        )
        .route(
            "/v2/projects/{project_id}/offerings/{offering_id}/actions/unarchive",
            post(offering_unarchive),
        )
        .route(
            "/v2/projects/{project_id}/offerings/{offering_id}/actions/duplicate",
            post(offering_duplicate),
        )
        .route(
            "/v2/projects/{project_id}/offerings/{offering_id}/packages",
            get(packages_list).post(package_create),
        )
        .route(
            "/v2/projects/{project_id}/packages/{package_id}",
            get(package_detail)
                .post(package_update)
                .delete(package_delete),
        )
        .route(
            "/v2/projects/{project_id}/packages/{package_id}/products",
            get(package_products_list),
        )
        .route(
            "/v2/projects/{project_id}/packages/{package_id}/actions/attach_products",
            post(package_attach),
        )
        .route(
            "/v2/projects/{project_id}/packages/{package_id}/actions/detach_products",
            post(package_detach),
        )
        .route(
            "/v2/projects/{project_id}/entitlements/{entitlement_id}/products",
            get(entitlement_products_list),
        )
        .route(
            "/v2/projects/{project_id}/entitlements/{entitlement_id}/actions/attach_products",
            post(entitlement_attach),
        )
        .route(
            "/v2/projects/{project_id}/entitlements/{entitlement_id}/actions/detach_products",
            post(entitlement_detach),
        )
        .route(
            "/v2/projects/{project_id}/products/{product_id}/prices",
            get(prices_list),
        )
        .route(
            "/v2/projects/{project_id}/products/{product_id}/test_store_prices",
            get(prices_list).post(prices_create),
        )
        .route(
            "/v2/projects/{project_id}/products/{product_id}/prices/{currency}",
            patch(price_update).delete(price_delete),
        )
        .route(
            "/v2/projects/{project_id}/products/{product_id}/create_in_store",
            post(create_in_store),
        )
        .route(
            "/v2/projects/{project_id}/virtual_currencies/{virtual_currency_code}",
            get(currency_detail)
                .post(currency_update)
                .delete(currency_delete),
        )
        .route(
            "/v2/projects/{project_id}/virtual_currencies",
            get(currencies_list).post(currency_create),
        )
        .route(
            "/v2/projects/{project_id}/virtual_currencies/{virtual_currency_code}/actions/archive",
            post(currency_archive),
        )
        .route(
            "/v2/projects/{project_id}/virtual_currencies/{virtual_currency_code}/actions/unarchive",
            post(currency_unarchive),
        )
        .route(
            "/v2/projects/{project_id}/products/{product_id}/actions/archive",
            post(product_archive),
        )
        .route(
            "/v2/projects/{project_id}/products/{product_id}/actions/unarchive",
            post(product_unarchive),
        )
        .route(
            "/v2/projects/{project_id}/entitlements/{entitlement_id}/actions/archive",
            post(entitlement_archive),
        )
        .route(
            "/v2/projects/{project_id}/entitlements/{entitlement_id}/actions/unarchive",
            post(entitlement_unarchive),
        )
        .route(
            "/v2/projects/{project_id}/actions/transfer_ownership",
            post(transfer_ownership),
        )
}

const OFFERINGS_READ_WRITE: &str = "project_configuration:offerings:read_write";
const PACKAGES_READ: &str = "project_configuration:packages:read";
const PACKAGES_READ_WRITE: &str = "project_configuration:packages:read_write";
const ENTITLEMENTS_READ: &str = "project_configuration:entitlements:read";
const ENTITLEMENTS_READ_WRITE: &str = "project_configuration:entitlements:read_write";
const PRODUCTS_READ: &str = "project_configuration:products:read";
const PRODUCTS_READ_WRITE: &str = "project_configuration:products:read_write";
const CURRENCIES_READ: &str = "project_configuration:virtual_currencies:read";
const CURRENCIES_READ_WRITE: &str = "project_configuration:virtual_currencies:read_write";
const PROJECTS_READ_WRITE: &str = "project_configuration:projects:read_write";

// ---- Small response helpers -----------------------------------------------------------------

/// `conflict(message, param)`: 409 `resource_already_exists`.
fn conflict(message: impl Into<String>, param: &str) -> V2Error {
    V2Error {
        status: StatusCode::CONFLICT,
        kind: "resource_already_exists",
        message: message.into(),
        param: Some(param.to_owned()),
        retryable: false,
    }
}

/// `new V2Error(422, kind, message, param)`.
fn unprocessable(kind: &'static str, message: impl Into<String>, param: Option<&str>) -> V2Error {
    V2Error {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        kind,
        message: message.into(),
        param: param.map(str::to_owned),
        retryable: false,
    }
}

fn answer(result: Result<Value, V2Error>, status: StatusCode) -> Response {
    match result {
        Ok(body) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

fn deleted(object: &str, id: &str, now: i64) -> Value {
    json!({ "object": object, "id": id, "deleted_at": now })
}

// ---- Body validation (the slice of zod these routes use) ------------------------------------

/// `z.object(...)`: only a JSON object parses.
fn root_object(value: &Value) -> Result<&Map<String, Value>, V2Error> {
    match value {
        Value::Object(map) => Ok(map),
        other => Err(zod_issue(
            "",
            format!("Expected object, received {}", v2::zod_type(other)),
        )),
    }
}

/// `z.string().trim().min(..).max(..)`: the trimmed value is what the route stores.
fn trimmed(
    object: &Map<String, Value>,
    key: &str,
    min: usize,
    max: usize,
    required: bool,
) -> Result<Option<String>, V2Error> {
    let Some(value) = object.get(key) else {
        return if required {
            Err(zod_issue(key, "Required"))
        } else {
            Ok(None)
        };
    };
    let Value::String(text) = value else {
        return Err(zod_issue(
            key,
            format!("Expected string, received {}", v2::zod_type(value)),
        ));
    };
    let text = text.trim();
    let len = v2::utf16_len(text);
    if len < min {
        return Err(zod_issue(
            key,
            format!("String must contain at least {min} character(s)"),
        ));
    }
    if len > max {
        return Err(zod_issue(
            key,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(Some(text.to_owned()))
}

/// `z.string().min(..)` without trimming (`product_id`, `user_id`, …).
fn plain_string(
    object: &Map<String, Value>,
    key: &str,
    min: usize,
    max: usize,
    required: bool,
) -> Result<Option<String>, V2Error> {
    let Some(value) = object.get(key) else {
        return if required {
            Err(zod_issue(key, "Required"))
        } else {
            Ok(None)
        };
    };
    let Value::String(text) = value else {
        return Err(zod_issue(
            key,
            format!("Expected string, received {}", v2::zod_type(value)),
        ));
    };
    let len = v2::utf16_len(text);
    if len < min {
        return Err(zod_issue(
            key,
            format!("String must contain at least {min} character(s)"),
        ));
    }
    if len > max {
        return Err(zod_issue(
            key,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(Some(text.clone()))
}

/// `z.number().int().min(..).max(..)` with an `i64` bound.
fn integer(
    object: &Map<String, Value>,
    key: &str,
    min: Option<i64>,
    max: Option<i64>,
    required: bool,
) -> Result<Option<i64>, V2Error> {
    let Some(value) = object.get(key) else {
        return if required {
            Err(zod_issue(key, "Required"))
        } else {
            Ok(None)
        };
    };
    let Some(number) = value.as_f64() else {
        return Err(zod_issue(
            key,
            format!("Expected number, received {}", v2::zod_type(value)),
        ));
    };
    if number.fract() != 0.0 || number.abs() > 9_007_199_254_740_991.0 {
        return Err(zod_issue(key, "Expected integer, received float"));
    }
    let number = number as i64;
    if let Some(min) = min
        && number < min
    {
        return Err(zod_issue(
            key,
            format!("Number must be greater than or equal to {min}"),
        ));
    }
    if let Some(max) = max
        && number > max
    {
        return Err(zod_issue(
            key,
            format!("Number must be less than or equal to {max}"),
        ));
    }
    Ok(Some(number))
}

fn boolean(
    object: &Map<String, Value>,
    key: &str,
    required: bool,
) -> Result<Option<bool>, V2Error> {
    let Some(value) = object.get(key) else {
        return if required {
            Err(zod_issue(key, "Required"))
        } else {
            Ok(None)
        };
    };
    match value {
        Value::Bool(value) => Ok(Some(*value)),
        other => Err(zod_issue(
            key,
            format!("Expected boolean, received {}", v2::zod_type(other)),
        )),
    }
}

/// `z.enum([...])` with zod's message listing every option.
fn enum_field(
    object: &Map<String, Value>,
    key: &str,
    options: &[&str],
    required: bool,
) -> Result<Option<String>, V2Error> {
    let Some(value) = object.get(key) else {
        return if required {
            Err(zod_issue(key, "Required"))
        } else {
            Ok(None)
        };
    };
    let Value::String(text) = value else {
        return Err(zod_issue(
            key,
            format!("Expected string, received {}", v2::zod_type(value)),
        ));
    };
    if options.contains(&text.as_str()) {
        return Ok(Some(text.clone()));
    }
    let expected = options
        .iter()
        .map(|option| format!("'{option}'"))
        .collect::<Vec<_>>()
        .join(" | ");
    Err(zod_issue(
        key,
        format!(
            "Invalid enum value. Expected {expected}, received '{}'",
            text
        ),
    ))
}

/// `z.array(schema).min(..).max(..)`: the raw items, so each route reads its own members.
fn array_field<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    min: Option<usize>,
    max: Option<usize>,
    required: bool,
) -> Result<Option<&'a Vec<Value>>, V2Error> {
    let Some(value) = object.get(key) else {
        return if required {
            Err(zod_issue(key, "Required"))
        } else {
            Ok(None)
        };
    };
    let Value::Array(items) = value else {
        return Err(zod_issue(
            key,
            format!("Expected array, received {}", v2::zod_type(value)),
        ));
    };
    if let Some(min) = min
        && items.len() < min
    {
        return Err(zod_issue(
            key,
            format!("Array must contain at least {min} element(s)"),
        ));
    }
    if let Some(max) = max
        && items.len() > max
    {
        return Err(zod_issue(
            key,
            format!("Array must contain at most {max} element(s)"),
        ));
    }
    Ok(Some(items))
}

/// `z.record(z.unknown()).nullable().optional()`: a JSON object, or null.
fn nullable_record(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<Option<Value>>, V2Error> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(Some(None)),
        Value::Object(map) => Ok(Some(Some(Value::Object(map.clone())))),
        other => Err(zod_issue(
            key,
            format!("Expected object, received {}", v2::zod_type(other)),
        )),
    }
}

/// A nested object schema: only a JSON object parses.
fn nested_object<'a>(value: &'a Value, path: &str) -> Result<&'a Map<String, Value>, V2Error> {
    match value {
        Value::Object(map) => Ok(map),
        other => Err(zod_issue(
            path,
            format!("Expected object, received {}", v2::zod_type(other)),
        )),
    }
}

/// `.strict()`: unknown keys are refused, after the known members.
fn strict(object: &Map<String, Value>, known: &[&str], path: &str) -> Result<(), V2Error> {
    let extra: Vec<String> = object
        .keys()
        .filter(|key| !known.contains(&key.as_str()))
        .map(|key| format!("'{key}'"))
        .collect();
    if extra.is_empty() {
        return Ok(());
    }
    Err(zod_issue(
        path,
        format!("Unrecognized key(s) in object: {}", extra.join(", ")),
    ))
}

// ---- Lookups --------------------------------------------------------------------------------

async fn offering_of(
    client: &fr_db::Client,
    project_id: &str,
    offering_id: &str,
) -> Result<OfferingCatalogRow, V2Error> {
    fr_db::catalog_v2::offering(client, project_id, offering_id)
        .await?
        .ok_or_else(|| not_found("Offering"))
}

async fn package_of(
    client: &fr_db::Client,
    project_id: &str,
    package_id: &str,
) -> Result<PackageCatalogRow, V2Error> {
    fr_db::catalog_write::package_in_project(client, project_id, package_id)
        .await?
        .ok_or_else(|| not_found("Package"))
}

async fn product_of(
    client: &fr_db::Client,
    project_id: &str,
    product_id: &str,
) -> Result<ProductCatalogRow, V2Error> {
    fr_db::catalog_v2::product(client, project_id, product_id)
        .await?
        .ok_or_else(|| not_found("Product"))
}

async fn entitlement_of(
    client: &fr_db::Client,
    project_id: &str,
    entitlement_id: &str,
) -> Result<fr_db::catalog_v2::EntitlementCatalogRow, V2Error> {
    fr_db::catalog_v2::entitlement(client, project_id, entitlement_id)
        .await?
        .ok_or_else(|| not_found("Entitlement"))
}

/// `paywallIds([o.id]).get(o.id)`: the offering's paywall id, if it has one.
async fn paywall_id_of(
    client: &fr_db::Client,
    project_id: &str,
    offering_id: &str,
) -> Result<Option<String>, V2Error> {
    Ok(
        fr_db::catalog_v2::paywall_ids(client, project_id, &[offering_id.to_owned()])
            .await?
            .into_iter()
            .next()
            .map(|row| row.id),
    )
}

/// `shapeOne(o)`: the offering without its packages.
async fn shape_offering(
    client: &fr_db::Client,
    project_id: &str,
    offering: &OfferingCatalogRow,
) -> Result<Value, V2Error> {
    let paywall = paywall_id_of(client, project_id, &offering.id).await?;
    Ok(offering_json(offering, paywall.as_deref()))
}

/// `packageShape(p, projectId, packageProducts(...).get(p.id))`.
async fn shape_package(
    client: &fr_db::Client,
    project_id: &str,
    package: &PackageCatalogRow,
    with_products: bool,
) -> Result<Value, V2Error> {
    let base = project_base(project_id);
    if !with_products {
        return Ok(package_json(package, None, &base));
    }
    let rows = package_product_rows(client, project_id, &package.id).await?;
    Ok(package_json(package, Some(rows), &base))
}

/// The package's products as `{product, eligibility_criteria}`, in product creation order.
async fn package_product_rows(
    client: &fr_db::Client,
    project_id: &str,
    package_id: &str,
) -> Result<Vec<Value>, V2Error> {
    let mut rows =
        fr_db::catalog_v2::package_products(client, project_id, &[package_id.to_owned()]).await?;
    rows.sort_by(|a, b| {
        a.product
            .created_at
            .cmp(&b.product.created_at)
            .then_with(|| a.product.id.cmp(&b.product.id))
    });
    Ok(rows
        .into_iter()
        .map(|row| {
            json!({
                "product": product_shape_json(&row.product),
                "eligibility_criteria": row.eligibility_criteria,
            })
        })
        .collect())
}

/// `entitlementShape(e, { rows })`: the entitlement with its products embedded.
async fn shape_entitlement_with_products(
    client: &fr_db::Client,
    project_id: &str,
    entitlement: &fr_db::catalog_v2::EntitlementCatalogRow,
) -> Result<Value, V2Error> {
    let mut rows = fr_db::catalog_v2::entitlement_products(
        client,
        project_id,
        std::slice::from_ref(&entitlement.id),
    )
    .await?;
    rows.sort_by(|a, b| {
        a.product
            .created_at
            .cmp(&b.product.created_at)
            .then_with(|| a.product.id.cmp(&b.product.id))
    });
    let products: Vec<ProductCatalogRow> = rows.into_iter().map(|row| row.product).collect();
    Ok(entitlement_json(
        entitlement,
        Some(&products),
        &project_base(project_id),
    ))
}

// ---- Experiments that keep an offering ------------------------------------------------------

/// `variantsOf(e)`: the stored variants, else the legacy A/B offering columns.
fn variant_offerings(experiment: &fr_db::experiments::ExperimentRow) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    if let Value::Array(variants) = &experiment.variants
        && !variants.is_empty()
    {
        for variant in variants {
            let offering = variant
                .get("offering_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            out.push((offering, variant.clone()));
        }
        return out;
    }
    for offering in [&experiment.offering_a, &experiment.offering_b] {
        out.push((offering.clone().unwrap_or_default(), Value::Null));
    }
    out
}

/// `refuseIfExperimentUses`: an experiment that may still serve the offering keeps it.
async fn refuse_if_experiment_uses(
    client: &fr_db::Client,
    offering: &OfferingCatalogRow,
    what: &str,
) -> Result<(), V2Error> {
    let experiments = fr_db::experiments::list(client, &offering.project_id).await?;
    for experiment in experiments {
        if !matches!(experiment.status.as_str(), "draft" | "running" | "paused") {
            continue;
        }
        let uses = variant_offerings(&experiment)
            .into_iter()
            .any(|(id, variant)| {
                id == offering.id
                    || variant
                        .get("placements")
                        .and_then(Value::as_object)
                        .is_some_and(|placements| {
                            placements
                                .values()
                                .any(|value| value.as_str() == Some(offering.id.as_str()))
                        })
            });
        if uses {
            return Err(conflict(
                format!(
                    "The offering is used by the {} experiment \"{}\", so it cannot be {what}. \
                     Stop the experiment or pick another offering in it first.",
                    experiment.status, experiment.name
                ),
                "",
            )
            .without_param());
        }
    }
    Ok(())
}

impl V2Error {
    /// `conflict(message)` with no `param`.
    fn without_param(mut self) -> Self {
        self.param = None;
        self
    }
}

// ---- Offerings: archive, unarchive, duplicate ----------------------------------------------

async fn offering_archive(
    State(state): State<AppState>,
    Path((project_id, offering_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        offering_archive_answer(&state, &project_id, &offering_id, &headers).await,
        StatusCode::OK,
    )
}

async fn offering_archive_answer(
    state: &AppState,
    project_id: &str,
    offering_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, OFFERINGS_READ_WRITE).await?;
    let offering = offering_of(&client, project_id, offering_id).await?;
    refuse_if_experiment_uses(&client, &offering, "archived").await?;
    if offering.is_current {
        return Err(unprocessable(
            "unprocessable_entity_error",
            "The current offering cannot be archived. Make another offering current first.",
            None,
        ));
    }
    let row =
        fr_db::catalog_write::set_offering_state(&client, project_id, offering_id, "inactive")
            .await?
            .ok_or_else(|| not_found("Offering"))?;
    shape_offering(&client, project_id, &row).await
}

async fn offering_unarchive(
    State(state): State<AppState>,
    Path((project_id, offering_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        offering_unarchive_answer(&state, &project_id, &offering_id, &headers, &body).await,
        StatusCode::OK,
    )
}

async fn offering_unarchive_answer(
    state: &AppState,
    project_id: &str,
    offering_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, OFFERINGS_READ_WRITE).await?;
    let offering = offering_of(&client, project_id, offering_id).await?;
    let parsed = read_json(body)?;
    let object = root_object(&parsed)?;
    let unarchive = boolean(object, "unarchive_referenced_entities", false)?;
    if unarchive == Some(true) {
        let packages = fr_db::catalog_write::packages_of_offering(&client, &offering.id).await?;
        let ids: Vec<String> = packages.iter().map(|package| package.id.clone()).collect();
        let mut product_ids: Vec<String> = Vec::new();
        if !ids.is_empty() {
            for row in fr_db::catalog_v2::package_products(&client, project_id, &ids).await? {
                if !product_ids.contains(&row.product.id) {
                    product_ids.push(row.product.id.clone());
                }
            }
        }
        if !product_ids.is_empty() {
            fr_db::catalog_write::set_products_state(&client, project_id, &product_ids, "active")
                .await?;
        }
    }
    let row = fr_db::catalog_write::set_offering_state(&client, project_id, offering_id, "active")
        .await?
        .ok_or_else(|| not_found("Offering"))?;
    shape_offering(&client, project_id, &row).await
}

/// `overlaps(a, b)`: two products of one app share a package only when their ranges do not overlap.
fn overlaps(a: &str, b: &str) -> bool {
    a == "all" || b == "all" || a == b
}

const ELIGIBILITY: [&str; 3] = ["all", "google_sdk_lt_6", "google_sdk_ge_6"];

struct DuplicatePackage {
    source_package_id: String,
    products: Option<Vec<(String, String)>>,
}

struct DuplicateBody {
    lookup_key: String,
    display_name: String,
    metadata: Option<Option<Value>>,
    packages: Option<Vec<DuplicatePackage>>,
    copy_paywall: bool,
}

fn parse_duplicate(value: &Value) -> Result<DuplicateBody, V2Error> {
    let object = root_object(value)?;
    let lookup_key = trimmed(object, "lookup_key", 1, 200, true)?.expect("required");
    let display_name = trimmed(object, "display_name", 1, 1500, true)?.expect("required");
    let metadata = nullable_record(object, "metadata")?;
    let packages = match object.get("packages") {
        None => None,
        Some(Value::Array(items)) => {
            if items.len() > 50 {
                return Err(zod_issue(
                    "packages",
                    "Array must contain at most 50 element(s)",
                ));
            }
            let mut out = Vec::new();
            for (index, item) in items.iter().enumerate() {
                let path = format!("packages.{index}");
                let entry = nested_object(item, &path)?;
                let source_package_id =
                    plain_string(entry, "source_package_id", 1, usize::MAX, true)?
                        .expect("required");
                let products = match entry.get("products") {
                    None => None,
                    Some(Value::Array(products)) => {
                        if products.len() > 50 {
                            return Err(zod_issue(
                                &format!("{path}.products"),
                                "Array must contain at most 50 element(s)",
                            ));
                        }
                        let mut parsed = Vec::new();
                        for (index, product) in products.iter().enumerate() {
                            let at = format!("{path}.products.{index}");
                            let product = nested_object(product, &at)?;
                            let product_id =
                                plain_string(product, "product_id", 1, usize::MAX, true)?
                                    .expect("required");
                            let eligibility =
                                enum_field(product, "eligibility_criteria", &ELIGIBILITY, true)?
                                    .expect("required");
                            parsed.push((product_id, eligibility));
                        }
                        Some(parsed)
                    }
                    Some(other) => {
                        return Err(zod_issue(
                            &format!("{path}.products"),
                            format!("Expected array, received {}", v2::zod_type(other)),
                        ));
                    }
                };
                strict(entry, &["source_package_id", "products"], &path)?;
                out.push(DuplicatePackage {
                    source_package_id,
                    products,
                });
            }
            Some(out)
        }
        Some(other) => {
            return Err(zod_issue(
                "packages",
                format!("Expected array, received {}", v2::zod_type(other)),
            ));
        }
    };
    let copy_paywall = boolean(object, "copy_paywall", false)?.unwrap_or(false);
    strict(
        object,
        &[
            "lookup_key",
            "display_name",
            "metadata",
            "packages",
            "copy_paywall",
        ],
        "",
    )?;
    Ok(DuplicateBody {
        lookup_key,
        display_name,
        metadata,
        packages,
        copy_paywall,
    })
}

async fn offering_duplicate(
    State(state): State<AppState>,
    Path((project_id, offering_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        offering_duplicate_answer(&state, &project_id, &offering_id, &headers, &body).await,
        StatusCode::CREATED,
    )
}

async fn offering_duplicate_answer(
    state: &AppState,
    project_id: &str,
    offering_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, OFFERINGS_READ_WRITE).await?;
    let offering = offering_of(&client, project_id, offering_id).await?;
    let parsed = parse_duplicate(&read_json(body)?)?;
    if fr_db::paywalls::offering_by_lookup_key(&client, project_id, &parsed.lookup_key)
        .await?
        .is_some()
    {
        return Err(conflict(
            format!(
                "An offering with lookup_key {} already exists.",
                parsed.lookup_key
            ),
            "lookup_key",
        ));
    }
    let source = fr_db::catalog_write::packages_of_offering(&client, &offering.id).await?;
    let source_ids: Vec<String> = source.iter().map(|package| package.id.clone()).collect();
    let attached = if source_ids.is_empty() {
        Vec::new()
    } else {
        fr_db::catalog_v2::package_products(&client, project_id, &source_ids).await?
    };
    let plan: Vec<DuplicatePackage> = match &parsed.packages {
        Some(packages) => packages
            .iter()
            .map(|package| DuplicatePackage {
                source_package_id: package.source_package_id.clone(),
                products: package.products.clone(),
            })
            .collect(),
        None => source
            .iter()
            .map(|package| DuplicatePackage {
                source_package_id: package.id.clone(),
                products: None,
            })
            .collect(),
    };
    let mut seen = Vec::new();
    for package in &plan {
        if seen.contains(&package.source_package_id) {
            return Err(zod_issue(
                "packages",
                "each source package can be copied once.",
            ));
        }
        seen.push(package.source_package_id.clone());
    }
    let mut wanted: Vec<String> = Vec::new();
    for package in &plan {
        for (product_id, _) in package.products.iter().flatten() {
            if !wanted.contains(product_id) {
                wanted.push(product_id.clone());
            }
        }
    }
    let known: Vec<ProductCatalogRow> = if wanted.is_empty() {
        Vec::new()
    } else {
        let mut all = fr_db::catalog_v2::products(&client, project_id, None).await?;
        all.retain(|product| wanted.contains(&product.id));
        all
    };
    for (index, package) in plan.iter().enumerate() {
        if !source.iter().any(|row| row.id == package.source_package_id) {
            return Err(zod_issue(
                &format!("packages.{index}.source_package_id"),
                "not a package of this offering.",
            ));
        }
        let mut ids: Vec<String> = Vec::new();
        if let Some(products) = &package.products {
            for (product_id, _) in products {
                if ids.contains(product_id) {
                    return Err(zod_issue(
                        &format!("packages.{index}.products"),
                        "each product can only be attached once.",
                    ));
                }
                ids.push(product_id.clone());
            }
        }
        let missing: Vec<String> = ids
            .iter()
            .filter(|id| !known.iter().any(|product| &product.id == *id))
            .cloned()
            .collect();
        if !missing.is_empty() {
            return Err(zod_issue(
                &format!("packages.{index}.products"),
                format!(
                    "products not found in this project: {}.",
                    missing.join(", ")
                ),
            ));
        }
        let rows: Vec<(&str, &str)> = package
            .products
            .iter()
            .flatten()
            .map(|(product_id, eligibility)| {
                let app_id = known
                    .iter()
                    .find(|product| &product.id == product_id)
                    .map(|product| product.app_id.as_str())
                    .unwrap_or_default();
                (app_id, eligibility.as_str())
            })
            .collect();
        for a in 0..rows.len() {
            for b in (a + 1)..rows.len() {
                if rows[a].0 == rows[b].0 && overlaps(rows[a].1, rows[b].1) {
                    return Err(V2Error {
                        status: StatusCode::CONFLICT,
                        kind: "invalid_request",
                        message: format!(
                            "packages.{index}.products: two products of the same app need \
                             non-overlapping eligibility_criteria."
                        ),
                        param: Some(format!("packages.{index}.products")),
                        retryable: false,
                    });
                }
            }
        }
    }
    let paywall = if parsed.copy_paywall {
        fr_db::paywalls::list(&client, project_id)
            .await?
            .into_iter()
            .find(|paywall| paywall.offering_id.as_deref() == Some(offering.id.as_str()))
    } else {
        None
    };
    if parsed.copy_paywall && paywall.is_none() {
        return Err(zod_issue(
            "copy_paywall",
            "the offering has no paywall to copy.",
        ));
    }
    let now = request_now(state);
    let offering_pk = format!(
        "ofrng{}",
        fr_core::ids::new_id("", 10, &crate::apps::random_bytes()?)
    );
    let metadata = match &parsed.metadata {
        Some(metadata) => metadata.clone(),
        None => offering.metadata.clone(),
    };
    // One atomic batch: D1 has no interactive transactions, and every row of the copy has to land
    // together, exactly like the transaction it replaces.
    let mut statements = vec![fr_db::Statement::new(
        "insert into offerings (id, project_id, lookup_key, display_name, is_current, metadata, \
           created_at) values ($1, $2, $3, $4, false, $5, $6)",
        vec![
            fr_db::Value::Text(offering_pk.clone()),
            fr_db::Value::Text(project_id.to_owned()),
            fr_db::Value::Text(parsed.lookup_key.clone()),
            fr_db::Value::Text(parsed.display_name.clone()),
            metadata.map_or(fr_db::Value::Null, fr_db::Value::Json),
            fr_db::Value::Timestamp(now),
        ],
    )];
    for (index, package) in plan.iter().enumerate() {
        let src = source
            .iter()
            .find(|row| row.id == package.source_package_id)
            .expect("checked above");
        let package_pk = format!(
            "pkge{}",
            fr_core::ids::new_id("", 10, &crate::apps::random_bytes()?)
        );
        statements.push(fr_db::Statement::new(
            "insert into packages (id, offering_id, lookup_key, display_name, position, created_at) \
             values ($1, $2, $3, $4, $5, $6)",
            vec![
                fr_db::Value::Text(package_pk.clone()),
                fr_db::Value::Text(offering_pk.clone()),
                fr_db::Value::Text(src.lookup_key.clone()),
                fr_db::Value::Text(src.display_name.clone()),
                // `packages.position` is `integer` in the schema: bound as a 32-bit value.
                fr_db::Value::Int32(index as i32),
                fr_db::Value::Timestamp(now),
            ],
        ));
        let items: Vec<(String, String)> = match &package.products {
            Some(products) => products.clone(),
            None => attached
                .iter()
                .filter(|row| row.package_id == src.id)
                .map(|row| (row.product.id.clone(), row.eligibility_criteria.clone()))
                .collect(),
        };
        for (product_id, eligibility) in items {
            statements.push(fr_db::Statement::new(
                "insert into package_products (package_id, product_id, eligibility_criteria) \
                 values ($1, $2, $3)",
                vec![
                    fr_db::Value::Text(package_pk.clone()),
                    fr_db::Value::Text(product_id),
                    fr_db::Value::Text(eligibility),
                ],
            ));
        }
    }
    if let Some(paywall) = &paywall {
        let paywall_pk = format!(
            "pw{}",
            fr_core::ids::new_id("", 14, &crate::apps::random_bytes()?)
        );
        let revision = |value: &Option<Value>| -> Option<Value> {
            value.as_ref().map(|content| {
                let mut content = content.clone();
                if let Value::Object(map) = &mut content {
                    map.insert("revision".to_owned(), json!(1));
                }
                content
            })
        };
        let draft = revision(&paywall.draft);
        let published = revision(&paywall.published);
        statements.push(fr_db::Statement::new(
            "insert into paywalls (id, project_id, name, offering_id, automatically_scale_font_size, \
               revision, draft, published, template, published_at, created_at) \
             values ($1, $2, $3, $4, $5, 1, $6, $7, $8, $9, $10)",
            vec![
                fr_db::Value::Text(paywall_pk),
                fr_db::Value::Text(project_id.to_owned()),
                fr_db::Value::Text(format!(
                    "{} ({})",
                    paywall.name.as_deref().unwrap_or("Paywall"),
                    parsed.display_name
                )),
                fr_db::Value::Text(offering_pk.clone()),
                fr_db::Value::Bool(paywall.automatically_scale_font_size),
                draft.map_or(fr_db::Value::Null, fr_db::Value::Json),
                published.map_or(fr_db::Value::Null, fr_db::Value::Json),
                paywall
                    .template
                    .clone()
                    .map_or(fr_db::Value::Null, fr_db::Value::Json),
                paywall.published.as_ref().map_or(fr_db::Value::Null, |_| {
                    fr_db::Value::Timestamp(now)
                }),
                fr_db::Value::Timestamp(now),
            ],
        ));
    }
    client
        .batch(&statements)
        .await
        .map_err(fr_db::models::QueryError::from)?;
    let copy = fr_db::catalog_v2::offering(&client, project_id, &offering_pk)
        .await?
        .ok_or_else(|| not_found("Offering"))?;
    let expands = ["package", "package.product"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let shaped = shape_offerings(&client, project_id, &[copy], &expands, "").await?;
    Ok(shaped.into_iter().next().expect("one offering"))
}

// ---- Products, offerings and entitlements: the plain mutations ------------------------------

const PRODUCT_TYPES: [&str; 5] = [
    "subscription",
    "one_time",
    "consumable",
    "non_consumable",
    "non_renewing_subscription",
];

/// `z.string().max(..).nullable().optional()`: absent, null and a string are all valid answers.
fn optional_nullable_string(
    object: &Map<String, Value>,
    key: &str,
    max: usize,
) -> Result<Option<Option<String>>, V2Error> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(Some(None)),
        Value::String(text) => {
            let len = v2::utf16_len(text);
            if len > max {
                return Err(zod_issue(
                    key,
                    format!("String must contain at most {max} character(s)"),
                ));
            }
            Ok(Some(Some(text.clone())))
        }
        other => Err(zod_issue(
            key,
            format!("Expected string, received {}", v2::zod_type(other)),
        )),
    }
}

/// `Duration`: the TypeScript regex `^P(?=\d)(?:\d+Y)?(?:\d+M)?(?:\d+W)?(?:\d+D)?$`, i.e. an
/// ISO 8601 period whose units descend Y, M, W, D and appear at most once each.
fn valid_duration(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('P') else {
        return false;
    };
    if rest.is_empty() || !rest.as_bytes()[0].is_ascii_digit() {
        return false;
    }
    let bytes = rest.as_bytes();
    let mut index = 0;
    let mut last_unit = 0u8;
    while index < bytes.len() {
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == start || index == bytes.len() {
            return false;
        }
        let unit = match bytes[index] {
            b'Y' => 1,
            b'M' => 2,
            b'W' => 3,
            b'D' => 4,
            _ => return false,
        };
        if unit <= last_unit {
            return false;
        }
        last_unit = unit;
        index += 1;
    }
    true
}

fn duration_value(value: &Value, path: &str) -> Result<Option<String>, V2Error> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => {
            let text = text.trim();
            if valid_duration(text) {
                Ok(Some(text.to_owned()))
            } else {
                Err(zod_issue(
                    path,
                    "must be an ISO 8601 period such as P1M, P1Y or P3D",
                ))
            }
        }
        other => Err(zod_issue(
            path,
            format!("Expected string, received {}", v2::zod_type(other)),
        )),
    }
}

/// `subscription: z.object({ duration }).nullable().optional()`. The update schema makes the member
/// mandatory once the object is present; the create schema lets it be omitted.
fn subscription_field(
    object: &Map<String, Value>,
    duration_required: bool,
) -> Result<Option<Option<String>>, V2Error> {
    let Some(value) = object.get("subscription") else {
        return Ok(None);
    };
    let map = match value {
        Value::Null => return Ok(None),
        Value::Object(map) => map,
        other => {
            return Err(zod_issue(
                "subscription",
                format!("Expected object, received {}", v2::zod_type(other)),
            ));
        }
    };
    let duration = match map.get("duration") {
        Some(value) => duration_value(value, "subscription.duration")?,
        None if duration_required => {
            return Err(zod_issue("subscription.duration", "Required"));
        }
        None => None,
    };
    Ok(Some(duration))
}

/// `TestStorePrice`: `{ amount_micros, currency }` or null.
fn test_store_price_field(
    object: &Map<String, Value>,
) -> Result<Option<Option<(String, i64)>>, V2Error> {
    let Some(value) = object.get("test_store_price") else {
        return Ok(None);
    };
    let map = match value {
        Value::Null => return Ok(Some(None)),
        Value::Object(map) => map,
        other => {
            return Err(zod_issue(
                "test_store_price",
                format!("Expected object, received {}", v2::zod_type(other)),
            ));
        }
    };
    let Some(amount) = map.get("amount_micros") else {
        return Err(zod_issue("test_store_price.amount_micros", "Required"));
    };
    let Some(number) = amount.as_f64() else {
        return Err(zod_issue(
            "test_store_price.amount_micros",
            format!("Expected number, received {}", v2::zod_type(amount)),
        ));
    };
    if number.fract() != 0.0 || number.abs() > 9_007_199_254_740_991.0 {
        return Err(zod_issue(
            "test_store_price.amount_micros",
            "Expected integer, received float",
        ));
    }
    let amount = number as i64;
    if !(0..=1_000_000_000_000_000).contains(&amount) {
        return Err(zod_issue(
            "test_store_price.amount_micros",
            if amount < 0 {
                "Number must be greater than or equal to 0"
            } else {
                "Number must be less than or equal to 1000000000000000"
            },
        ));
    }
    let currency = match map.get("currency") {
        None => return Err(zod_issue("test_store_price.currency", "Required")),
        Some(Value::String(raw)) => {
            let text = raw.trim();
            if text.len() != 3 || !text.bytes().all(|byte| byte.is_ascii_alphabetic()) {
                return Err(zod_issue(
                    "test_store_price.currency",
                    "must be an ISO 4217 code such as USD",
                ));
            }
            let code = text.to_uppercase();
            if !convertible(&code) {
                return Err(zod_issue(
                    "test_store_price.currency",
                    "is not a currency FullRevenue can convert to USD; use an ISO 4217 code such \
                     as USD or EUR",
                ));
            }
            code
        }
        Some(other) => {
            return Err(zod_issue(
                "test_store_price.currency",
                format!("Expected string, received {}", v2::zod_type(other)),
            ));
        }
    };
    Ok(Some(Some((currency, amount))))
}

/// `onlyTestStore(param)`.
fn only_test_store(param: &str) -> V2Error {
    V2Error::param(
        if param == "test_store_price" {
            "test_store_price is only supported for Test Store products."
        } else {
            "Prices by currency are only supported for Test Store products."
        },
        param,
    )
}

/// `productShape` with the expands the TypeScript reads (`indicative_price`, `store_details`, `app`).
async fn product_response(
    client: &fr_db::Client,
    project_id: &str,
    product: &ProductCatalogRow,
    expand: &std::collections::BTreeSet<String>,
    with_app: bool,
) -> Result<Value, V2Error> {
    let context = if expand.contains("indicative_price") || expand.contains("store_details") {
        Some(
            price_context(
                client,
                project_id,
                std::slice::from_ref(product),
                expand.contains("store_details"),
            )
            .await?,
        )
    } else {
        None
    };
    let app = if with_app {
        fr_db::catalog_v2::app(client, project_id, &product.app_id).await?
    } else {
        None
    };
    Ok(product_json(
        product,
        app.as_ref(),
        expand.contains("indicative_price"),
        context.as_ref(),
    ))
}

async fn product_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    body: Bytes,
) -> Response {
    answer(
        product_create_answer(&state, &project_id, &headers, &query, &body).await,
        StatusCode::CREATED,
    )
}

async fn product_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PRODUCTS_READ_WRITE).await?;
    let parsed = read_json(body)?;
    let object = root_object(&parsed)?;
    let store_identifier = trimmed(object, "store_identifier", 1, 255, true)?.expect("required");
    let app_id = plain_string(object, "app_id", 1, usize::MAX, true)?.expect("required");
    let product_type = enum_field(object, "type", &PRODUCT_TYPES, true)?.expect("required");
    let display_name = optional_nullable_string(object, "display_name", 255)?;
    let _price_identifier = optional_nullable_string(object, "price_identifier", usize::MAX)?;
    let subscription = subscription_field(object, false)?;
    let title = optional_nullable_string(object, "title", 255)?;
    let test_store_price = test_store_price_field(object)?;

    let Some(app) = fr_db::catalog_v2::app(&client, project_id, &app_id).await? else {
        return Err(V2Error::param(
            "app_id does not match an app in this project.",
            "app_id",
        ));
    };
    if fr_db::catalog_write::product_id_for_store_identifier(&client, &app.id, &store_identifier)
        .await?
        .is_some()
    {
        return Err(conflict(
            format!(
                "A product with store_identifier {store_identifier} already exists for this app."
            ),
            "store_identifier",
        ));
    }
    if test_store_price.as_ref().is_some_and(Option::is_some) && app.app_type != "test_store" {
        return Err(only_test_store("test_store_price"));
    }

    let id = format!(
        "prod{}",
        fr_core::ids::new_id("", 10, &crate::apps::random_bytes()?)
    );
    let display = display_name.flatten().or(title.flatten());
    let duration = subscription.flatten();
    let row = fr_db::catalog_write::insert_product(
        &client,
        &fr_db::catalog_write::NewProduct {
            id: &id,
            project_id,
            app_id: &app.id,
            store_identifier: &store_identifier,
            product_type: &product_type,
            display_name: display.as_deref(),
            duration: duration.as_deref(),
            created_at: request_now(state),
        },
    )
    .await?;
    let saved = match test_store_price.flatten() {
        Some(price) => fr_db::catalog_write::set_default_price(&client, &row, Some(price)).await?,
        None => row.clone(),
    };
    let expand = expands(query);
    product_response(&client, project_id, &saved, &expand, false).await
}

async fn product_update(
    State(state): State<AppState>,
    Path((project_id, product_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    body: Bytes,
) -> Response {
    answer(
        product_update_answer(&state, &project_id, &product_id, &headers, &query, &body).await,
        StatusCode::OK,
    )
}

async fn product_update_answer(
    state: &AppState,
    project_id: &str,
    product_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PRODUCTS_READ_WRITE).await?;
    let product = product_of(&client, project_id, product_id).await?;
    let parsed = read_json(body)?;
    let object = root_object(&parsed)?;
    let display_name = plain_string(object, "display_name", 0, 255, false)?;
    let product_type = enum_field(object, "type", &PRODUCT_TYPES, false)?;
    let subscription = subscription_field(object, true)?;
    let test_store_price = test_store_price_field(object)?;

    if test_store_price.as_ref().is_some_and(Option::is_some) {
        let app_type = fr_db::catalog_v2::app(&client, project_id, &product.app_id)
            .await?
            .map(|app| app.app_type);
        if app_type.as_deref() != Some("test_store") {
            return Err(only_test_store("test_store_price"));
        }
    }
    let set_duration = subscription;
    let fields = fr_db::catalog_write::ProductFields {
        display_name: display_name.as_deref(),
        product_type: product_type.as_deref(),
        set_duration: set_duration.as_ref().map(|value| value.as_deref()),
    };
    let mut row = if display_name.is_some() || product_type.is_some() || set_duration.is_some() {
        fr_db::catalog_write::update_product(&client, project_id, &product.id, &fields)
            .await?
            .ok_or_else(|| not_found("Product"))?
    } else {
        product.clone()
    };
    if let Some(price) = test_store_price {
        row = fr_db::catalog_write::set_default_price(&client, &row, price).await?;
    }
    let expand = expands(query);
    product_response(&client, project_id, &row, &expand, expand.contains("app")).await
}

async fn product_delete(
    State(state): State<AppState>,
    Path((project_id, product_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        product_delete_answer(&state, &project_id, &product_id, &headers).await,
        StatusCode::OK,
    )
}

async fn product_delete_answer(
    state: &AppState,
    project_id: &str,
    product_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PRODUCTS_READ_WRITE).await?;
    let product = product_of(&client, project_id, product_id).await?;
    fr_db::catalog_write::delete_product(&client, project_id, &product.id).await?;
    Ok(deleted(
        "product",
        &product.id,
        request_now(state).timestamp_millis(),
    ))
}

async fn offering_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        offering_create_answer(&state, &project_id, &headers, &body).await,
        StatusCode::CREATED,
    )
}

async fn offering_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, OFFERINGS_READ_WRITE).await?;
    let parsed = read_json(body)?;
    let object = root_object(&parsed)?;
    let lookup_key = trimmed(object, "lookup_key", 1, 200, true)?.expect("required");
    let display_name = trimmed(object, "display_name", 1, 1500, true)?.expect("required");
    let metadata = nullable_record(object, "metadata")?;
    if fr_db::catalog_write::offering_id_for_lookup(&client, project_id, &lookup_key)
        .await?
        .is_some()
    {
        return Err(conflict(
            format!("An offering with lookup_key {lookup_key} already exists."),
            "lookup_key",
        ));
    }
    let count = fr_db::catalog_write::offering_count(&client, project_id).await?;
    let id = format!(
        "ofrng{}",
        fr_core::ids::new_id("", 10, &crate::apps::random_bytes()?)
    );
    let metadata = metadata.flatten();
    let row = fr_db::catalog_write::insert_offering(
        &client,
        &fr_db::catalog_write::NewOffering {
            id: &id,
            project_id,
            lookup_key: &lookup_key,
            display_name: &display_name,
            metadata: metadata.as_ref(),
            is_current: count == 0,
            created_at: request_now(state),
        },
    )
    .await?;
    shape_offering(&client, project_id, &row).await
}

async fn offering_update(
    State(state): State<AppState>,
    Path((project_id, offering_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        offering_update_answer(&state, &project_id, &offering_id, &headers, &body).await,
        StatusCode::OK,
    )
}

async fn offering_update_answer(
    state: &AppState,
    project_id: &str,
    offering_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, OFFERINGS_READ_WRITE).await?;
    let offering = offering_of(&client, project_id, offering_id).await?;
    let parsed = read_json(body)?;
    let object = root_object(&parsed)?;
    let display_name = trimmed(object, "display_name", 1, 1500, false)?;
    let is_current = boolean(object, "is_current", false)?;
    let metadata = nullable_record(object, "metadata")?;
    if is_current == Some(true) {
        if offering.state != "active" {
            return Err(unprocessable(
                "entity_references_archived_entities",
                "An archived offering cannot be made current. Unarchive it first.",
                Some("is_current"),
            ));
        }
        fr_db::catalog_write::clear_current_offerings(&client, project_id, &offering.id).await?;
    }
    let fields = fr_db::catalog_write::OfferingFields {
        display_name: display_name.as_deref(),
        is_current,
        metadata: match &metadata {
            None => None,
            Some(None) => Some(None),
            Some(Some(value)) => Some(Some(value)),
        },
    };
    let row = fr_db::catalog_write::update_offering(&client, project_id, &offering.id, &fields)
        .await?
        .ok_or_else(|| not_found("Offering"))?;
    shape_offering(&client, project_id, &row).await
}

async fn offering_delete(
    State(state): State<AppState>,
    Path((project_id, offering_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        offering_delete_answer(&state, &project_id, &offering_id, &headers).await,
        StatusCode::OK,
    )
}

async fn offering_delete_answer(
    state: &AppState,
    project_id: &str,
    offering_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, OFFERINGS_READ_WRITE).await?;
    let offering = offering_of(&client, project_id, offering_id).await?;
    refuse_if_experiment_uses(&client, &offering, "deleted").await?;
    fr_db::catalog_write::delete_offering(&client, project_id, &offering.id).await?;
    fr_db::catalog_write::clear_offering_override(&client, project_id, &offering.id).await?;
    Ok(deleted(
        "offering",
        &offering.id,
        request_now(state).timestamp_millis(),
    ))
}

async fn entitlement_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        entitlement_create_answer(&state, &project_id, &headers, &body).await,
        StatusCode::CREATED,
    )
}

async fn entitlement_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, ENTITLEMENTS_READ_WRITE).await?;
    let parsed = read_json(body)?;
    let object = root_object(&parsed)?;
    let lookup_key = trimmed(object, "lookup_key", 1, 200, true)?.expect("required");
    let display_name = trimmed(object, "display_name", 1, 1500, true)?.expect("required");
    if fr_db::catalog_write::entitlement_id_for_lookup(&client, project_id, &lookup_key)
        .await?
        .is_some()
    {
        return Err(conflict(
            format!("An entitlement with lookup_key {lookup_key} already exists."),
            "lookup_key",
        ));
    }
    let id = format!(
        "entl{}",
        fr_core::ids::new_id("", 10, &crate::apps::random_bytes()?)
    );
    let row = fr_db::catalog_write::insert_entitlement(
        &client,
        &id,
        project_id,
        &lookup_key,
        &display_name,
        request_now(state),
    )
    .await?;
    Ok(entitlement_json(&row, None, &project_base(project_id)))
}

async fn entitlement_update(
    State(state): State<AppState>,
    Path((project_id, entitlement_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        entitlement_update_answer(&state, &project_id, &entitlement_id, &headers, &body).await,
        StatusCode::OK,
    )
}

async fn entitlement_update_answer(
    state: &AppState,
    project_id: &str,
    entitlement_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, ENTITLEMENTS_READ_WRITE).await?;
    let entitlement = entitlement_of(&client, project_id, entitlement_id).await?;
    let parsed = read_json(body)?;
    let object = root_object(&parsed)?;
    let display_name = trimmed(object, "display_name", 1, 1500, true)?.expect("required");
    let row = fr_db::catalog_write::update_entitlement(
        &client,
        project_id,
        &entitlement.id,
        &display_name,
    )
    .await?
    .ok_or_else(|| not_found("Entitlement"))?;
    Ok(entitlement_json(&row, None, &project_base(project_id)))
}

async fn entitlement_delete(
    State(state): State<AppState>,
    Path((project_id, entitlement_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        entitlement_delete_answer(&state, &project_id, &entitlement_id, &headers).await,
        StatusCode::OK,
    )
}

async fn entitlement_delete_answer(
    state: &AppState,
    project_id: &str,
    entitlement_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, ENTITLEMENTS_READ_WRITE).await?;
    let entitlement = entitlement_of(&client, project_id, entitlement_id).await?;
    fr_db::catalog_write::delete_entitlement(&client, project_id, &entitlement.id).await?;
    Ok(deleted(
        "entitlement",
        &entitlement.id,
        request_now(state).timestamp_millis(),
    ))
}

// ---- Packages -------------------------------------------------------------------------------

async fn packages_list(
    State(state): State<AppState>,
    Path((project_id, offering_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    answer(
        packages_list_answer(&state, &project_id, &offering_id, &headers, &query, &uri).await,
        StatusCode::OK,
    )
}

async fn packages_list_answer(
    state: &AppState,
    project_id: &str,
    offering_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PACKAGES_READ).await?;
    let offering = offering_of(&client, project_id, offering_id).await?;
    let rows = fr_db::catalog_write::packages_of_offering(&client, &offering.id).await?;
    let expands = v2::expands(query);
    let with_products = expands.contains("items.product");
    let expanded = if with_products {
        let ids: Vec<String> = rows.iter().map(|package| package.id.clone()).collect();
        let mut by_package: std::collections::HashMap<String, Vec<Value>> = rows
            .iter()
            .map(|package| (package.id.clone(), Vec::new()))
            .collect();
        let mut attached = if ids.is_empty() {
            Vec::new()
        } else {
            fr_db::catalog_v2::package_products(&client, project_id, &ids).await?
        };
        attached.sort_by(|a, b| {
            a.product
                .created_at
                .cmp(&b.product.created_at)
                .then_with(|| a.product.id.cmp(&b.product.id))
        });
        for row in attached {
            if let Some(products) = by_package.get_mut(&row.package_id) {
                products.push(json!({
                    "product": product_shape_json(&row.product),
                    "eligibility_criteria": row.eligibility_criteria,
                }));
            }
        }
        Some(by_package)
    } else {
        None
    };
    let base = project_base(project_id);
    let order: Vec<&str> = rows.iter().map(|package| package.id.as_str()).collect();
    let body = paginate(
        uri,
        query,
        &rows,
        |package| package.id.clone(),
        |package| {
            order
                .iter()
                .position(|id| *id == package.id.as_str())
                .unwrap_or(0) as i64
        },
        |package| {
            let products = expanded
                .as_ref()
                .and_then(|by_package| by_package.get(&package.id))
                .cloned();
            package_json(package, products, &base)
        },
    )?;
    drop(client);
    Ok(body)
}

async fn package_create(
    State(state): State<AppState>,
    Path((project_id, offering_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        package_create_answer(&state, &project_id, &offering_id, &headers, &body).await,
        StatusCode::CREATED,
    )
}

async fn package_create_answer(
    state: &AppState,
    project_id: &str,
    offering_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PACKAGES_READ_WRITE).await?;
    let offering = offering_of(&client, project_id, offering_id).await?;
    let parsed = read_json(body)?;
    let object = root_object(&parsed)?;
    let lookup_key = trimmed(object, "lookup_key", 1, 200, true)?.expect("required");
    let display_name = trimmed(object, "display_name", 1, 1500, true)?.expect("required");
    let position = integer(object, "position", Some(0), None, false)?;
    let existing = fr_db::catalog_write::packages_of_offering(&client, &offering.id).await?;
    if existing
        .iter()
        .any(|package| package.lookup_key == lookup_key)
    {
        return Err(conflict(
            format!("A package with lookup_key {lookup_key} already exists in this offering."),
            "lookup_key",
        ));
    }
    let position = position.unwrap_or_else(|| {
        existing
            .iter()
            .map(|package| i64::from(package.position))
            .max()
            .map_or(0, |position| position + 1)
    }) as i32;
    let id = format!(
        "pkge{}",
        fr_core::ids::new_id("", 10, &crate::apps::random_bytes()?)
    );
    let row = fr_db::catalog_write::insert_package(
        &client,
        &fr_db::catalog_write::NewPackage {
            id: &id,
            offering_id: &offering.id,
            lookup_key: &lookup_key,
            display_name: &display_name,
            position,
            created_at: request_now(state),
        },
    )
    .await?;
    let base = project_base(project_id);
    drop(client);
    Ok(package_json(&row, None, &base))
}

async fn package_detail(
    State(state): State<AppState>,
    Path((project_id, package_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    answer(
        package_detail_answer(&state, &project_id, &package_id, &headers, &query).await,
        StatusCode::OK,
    )
}

async fn package_detail_answer(
    state: &AppState,
    project_id: &str,
    package_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PACKAGES_READ).await?;
    let package = package_of(&client, project_id, package_id).await?;
    let with_products = v2::expands(query).contains("product");
    shape_package(&client, project_id, &package, with_products).await
}

async fn package_update(
    State(state): State<AppState>,
    Path((project_id, package_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        package_update_answer(&state, &project_id, &package_id, &headers, &body).await,
        StatusCode::OK,
    )
}

async fn package_update_answer(
    state: &AppState,
    project_id: &str,
    package_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PACKAGES_READ_WRITE).await?;
    let package = package_of(&client, project_id, package_id).await?;
    let parsed = read_json(body)?;
    let object = root_object(&parsed)?;
    let display_name = trimmed(object, "display_name", 1, 1500, false)?;
    let position = integer(object, "position", Some(0), None, false)?;
    let row = fr_db::catalog_write::update_package(
        &client,
        &package.id,
        display_name.as_deref(),
        position.map(|position| position as i32),
    )
    .await?
    .ok_or_else(|| not_found("Package"))?;
    let base = project_base(project_id);
    drop(client);
    Ok(package_json(&row, None, &base))
}

async fn package_delete(
    State(state): State<AppState>,
    Path((project_id, package_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        package_delete_answer(&state, &project_id, &package_id, &headers).await,
        StatusCode::OK,
    )
}

async fn package_delete_answer(
    state: &AppState,
    project_id: &str,
    package_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PACKAGES_READ_WRITE).await?;
    let package = package_of(&client, project_id, package_id).await?;
    fr_db::catalog_write::delete_package(&client, &package.id).await?;
    Ok(deleted(
        "package",
        &package.id,
        request_now(state).timestamp_millis(),
    ))
}

async fn package_products_list(
    State(state): State<AppState>,
    Path((project_id, package_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    answer(
        package_products_list_answer(&state, &project_id, &package_id, &headers, &query, &uri)
            .await,
        StatusCode::OK,
    )
}

async fn package_products_list_answer(
    state: &AppState,
    project_id: &str,
    package_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PACKAGES_READ).await?;
    let package = package_of(&client, project_id, package_id).await?;
    let mut rows =
        fr_db::catalog_v2::package_products(&client, project_id, std::slice::from_ref(&package.id))
            .await?;
    rows.sort_by(|a, b| {
        a.product
            .created_at
            .cmp(&b.product.created_at)
            .then_with(|| a.product.id.cmp(&b.product.id))
    });
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.product.id.clone(),
        |row| row.product.created_at.timestamp_millis(),
        |row| {
            json!({
                "product": product_shape_json(&row.product),
                "eligibility_criteria": row.eligibility_criteria,
            })
        },
    )?;
    drop(client);
    Ok(body)
}

/// The parsed `Attach` body: `[{product_id, eligibility_criteria}]`.
fn parse_attach(value: &Value) -> Result<Vec<(String, String)>, V2Error> {
    let object = root_object(value)?;
    let items = array_field(object, "products", Some(1), Some(50), true)?.expect("required");
    let mut out = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let path = format!("products.{index}");
        let entry = nested_object(item, &path)?;
        let product_id = plain_string(entry, "product_id", 1, usize::MAX, true)?.expect("required");
        let eligibility =
            enum_field(entry, "eligibility_criteria", &ELIGIBILITY, true)?.expect("required");
        out.push((product_id, eligibility));
    }
    Ok(out)
}

/// The parsed `Detach` body: `{ product_ids }`.
fn parse_product_ids(value: &Value) -> Result<Vec<String>, V2Error> {
    let object = root_object(value)?;
    let items = array_field(object, "product_ids", Some(1), Some(50), true)?.expect("required");
    let mut out = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let path = format!("product_ids.{index}");
        match item {
            Value::String(text) if !text.is_empty() => out.push(text.clone()),
            Value::String(_) => {
                return Err(zod_issue(
                    &path,
                    "String must contain at least 1 character(s)",
                ));
            }
            other => {
                return Err(zod_issue(
                    &path,
                    format!("Expected string, received {}", v2::zod_type(other)),
                ));
            }
        }
    }
    Ok(out)
}

async fn package_attach(
    State(state): State<AppState>,
    Path((project_id, package_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        package_attach_answer(&state, &project_id, &package_id, &headers, &body).await,
        StatusCode::OK,
    )
}

async fn package_attach_answer(
    state: &AppState,
    project_id: &str,
    package_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PACKAGES_READ_WRITE).await?;
    let package = package_of(&client, project_id, package_id).await?;
    let incoming = parse_attach(&read_json(body)?)?;
    let mut ids: Vec<String> = Vec::new();
    for (product_id, _) in &incoming {
        if ids.contains(product_id) {
            return Err(zod_issue(
                "products",
                "Each product can only be attached once.",
            ));
        }
        ids.push(product_id.clone());
    }
    let missing = fr_db::catalog_write::missing_product_ids(&client, project_id, &ids).await?;
    if !missing.is_empty() {
        return Err(V2Error::param(
            format!(
                "Products not found in this project: {}.",
                missing.join(", ")
            ),
            "products",
        ));
    }
    let mut projects: Vec<String> = Vec::new();
    for product_id in &ids {
        projects.push(product_of(&client, project_id, product_id).await?.app_id);
    }
    let mut existing =
        fr_db::catalog_v2::package_products(&client, project_id, std::slice::from_ref(&package.id))
            .await?;
    existing.sort_by(|a, b| {
        a.product
            .created_at
            .cmp(&b.product.created_at)
            .then_with(|| a.product.id.cmp(&b.product.id))
    });
    let current: Vec<(String, String, String)> = existing
        .into_iter()
        .filter(|row| !ids.contains(&row.product.id))
        .map(|row| (row.product.app_id, row.product.id, row.eligibility_criteria))
        .collect();
    let mut all: Vec<(String, String, String)> = current;
    for (product_id, eligibility) in &incoming {
        let app_id = projects[ids.iter().position(|id| id == product_id).unwrap()].clone();
        all.push((app_id, product_id.clone(), eligibility.clone()));
    }
    for a in 0..all.len() {
        for b in (a + 1)..all.len() {
            if all[a].0 == all[b].0 && overlaps(&all[a].2, &all[b].2) {
                return Err(V2Error {
                    status: StatusCode::CONFLICT,
                    kind: "invalid_request",
                    message: format!(
                        "The package already has a product for app {} ({}); detach it first or use \
                         non-overlapping eligibility_criteria.",
                        all[a].0, all[a].1
                    ),
                    param: Some("products".to_owned()),
                    retryable: false,
                });
            }
        }
    }
    for (product_id, eligibility) in &incoming {
        fr_db::catalog_write::upsert_package_product(&client, &package.id, product_id, eligibility)
            .await?;
    }
    shape_package(&client, project_id, &package, true).await
}

async fn package_detach(
    State(state): State<AppState>,
    Path((project_id, package_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        package_detach_answer(&state, &project_id, &package_id, &headers, &body).await,
        StatusCode::OK,
    )
}

async fn package_detach_answer(
    state: &AppState,
    project_id: &str,
    package_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PACKAGES_READ_WRITE).await?;
    let package = package_of(&client, project_id, package_id).await?;
    let product_ids = parse_product_ids(&read_json(body)?)?;
    fr_db::catalog_write::delete_package_products(&client, &package.id, &product_ids).await?;
    shape_package(&client, project_id, &package, true).await
}

// ---- Entitlements' products -----------------------------------------------------------------

async fn entitlement_products_list(
    State(state): State<AppState>,
    Path((project_id, entitlement_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    answer(
        entitlement_products_list_answer(
            &state,
            &project_id,
            &entitlement_id,
            &headers,
            &query,
            &uri,
        )
        .await,
        StatusCode::OK,
    )
}

async fn entitlement_products_list_answer(
    state: &AppState,
    project_id: &str,
    entitlement_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, ENTITLEMENTS_READ).await?;
    let entitlement = entitlement_of(&client, project_id, entitlement_id).await?;
    let mut rows = fr_db::catalog_v2::entitlement_products(
        &client,
        project_id,
        std::slice::from_ref(&entitlement.id),
    )
    .await?;
    rows.sort_by(|a, b| {
        a.product
            .created_at
            .cmp(&b.product.created_at)
            .then_with(|| a.product.id.cmp(&b.product.id))
    });
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.product.id.clone(),
        |row| row.product.created_at.timestamp_millis(),
        |row| product_shape_json(&row.product),
    )?;
    drop(client);
    Ok(body)
}

/// `projectProducts`: every id must belong to this project, or the answer names the missing ones.
async fn require_project_products(
    client: &fr_db::Client,
    project_id: &str,
    ids: &[String],
    param: &str,
) -> Result<(), V2Error> {
    let missing = fr_db::catalog_write::missing_product_ids(client, project_id, ids).await?;
    if missing.is_empty() {
        return Ok(());
    }
    Err(V2Error::param(
        format!(
            "Products not found in this project: {}.",
            missing.join(", ")
        ),
        param,
    ))
}

async fn entitlement_attach(
    State(state): State<AppState>,
    Path((project_id, entitlement_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        entitlement_attach_answer(&state, &project_id, &entitlement_id, &headers, &body).await,
        StatusCode::OK,
    )
}

async fn entitlement_attach_answer(
    state: &AppState,
    project_id: &str,
    entitlement_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, ENTITLEMENTS_READ_WRITE).await?;
    let entitlement = entitlement_of(&client, project_id, entitlement_id).await?;
    let ids = parse_product_ids(&read_json(body)?)?;
    require_project_products(&client, project_id, &ids, "product_ids").await?;
    let mut unique: Vec<String> = Vec::new();
    for id in ids {
        if !unique.contains(&id) {
            unique.push(id);
        }
    }
    fr_db::catalog_write::attach_entitlement_products(&client, &entitlement.id, &unique).await?;
    shape_entitlement_with_products(&client, project_id, &entitlement).await
}

async fn entitlement_detach(
    State(state): State<AppState>,
    Path((project_id, entitlement_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        entitlement_detach_answer(&state, &project_id, &entitlement_id, &headers, &body).await,
        StatusCode::OK,
    )
}

async fn entitlement_detach_answer(
    state: &AppState,
    project_id: &str,
    entitlement_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, ENTITLEMENTS_READ_WRITE).await?;
    let entitlement = entitlement_of(&client, project_id, entitlement_id).await?;
    let ids = parse_product_ids(&read_json(body)?)?;
    require_project_products(&client, project_id, &ids, "product_ids").await?;
    fr_db::catalog_write::detach_entitlement_products(&client, &entitlement.id, &ids).await?;
    shape_entitlement_with_products(&client, project_id, &entitlement).await
}

// ---- Test Store prices ----------------------------------------------------------------------

/// `CONVERTIBLE_CURRENCIES`: every code the bundled FX tables can convert to USD from.
fn convertible(currency: &str) -> bool {
    let code = currency.to_uppercase();
    fr_db::fx::BUNDLED_USD
        .iter()
        .chain(fr_db::fx::BUNDLED_ECB.iter())
        .any(|(known, _)| *known == code)
}

/// `Currency.parse(raw)`: trim, three letters, uppercase, then convertible.
fn currency_value(raw: &str) -> Result<String, V2Error> {
    let text = raw.trim();
    if text.len() != 3 || !text.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        return Err(V2Error::param(
            "currency must be an ISO 4217 code such as USD.",
            "currency",
        ));
    }
    let text = text.to_uppercase();
    if !convertible(&text) {
        return Err(V2Error::param(
            "currency is not a currency FullRevenue can convert to USD; use an ISO 4217 code such \
             as USD or EUR.",
            "currency",
        ));
    }
    Ok(text)
}

async fn test_store_product(
    client: &fr_db::Client,
    project_id: &str,
    product_id: &str,
    param: &str,
) -> Result<ProductCatalogRow, V2Error> {
    let product = product_of(client, project_id, product_id).await?;
    let app = fr_db::catalog_v2::app(client, project_id, &product.app_id).await?;
    if app.as_ref().map(|app| app.app_type.as_str()) != Some("test_store") {
        return Err(V2Error::param(
            format!(
                "{} only supported for Test Store products.",
                if param == "test_store_price" {
                    "test_store_price is".to_owned()
                } else {
                    "Prices by currency are".to_owned()
                }
            ),
            param,
        ));
    }
    Ok(product)
}

/// `listPrices`: Test Store prices, else the Stripe price of a Web Billing product.
async fn list_prices(
    client: &fr_db::Client,
    project_id: &str,
    product_id: &str,
) -> Result<Vec<Value>, V2Error> {
    let product = product_of(client, project_id, product_id).await?;
    let app = fr_db::catalog_v2::app(client, project_id, &product.app_id).await?;
    if app.as_ref().map(|app| app.app_type.as_str()) == Some("test_store") {
        return Ok(fr_db::catalog_write::prices_of(client, &product)
            .await?
            .iter()
            .map(|row| {
                json!({
                    "id": row.id,
                    "currency": row.currency,
                    "amount_micros": row.amount_micros,
                })
            })
            .collect());
    }
    if let Some(web) = fr_db::catalog_write::web_price(client, project_id, &product.id).await? {
        let amount = crate::catalog::from_minor(web.amount_minor, &web.currency);
        return Ok(vec![json!({
            "id": web.stripe_price_id,
            "currency": web.currency.to_uppercase(),
            "amount_micros": fr_core::js::js_round(amount * 1_000_000.0) as i64,
        })]);
    }
    Err(V2Error::param(
        "Prices are only listed for Test Store and Web Billing products.",
        "product_id",
    ))
}

async fn prices_list(
    State(state): State<AppState>,
    Path((project_id, product_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        prices_list_answer(&state, &project_id, &product_id, &headers).await,
        StatusCode::OK,
    )
}

async fn prices_list_answer(
    state: &AppState,
    project_id: &str,
    product_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PRODUCTS_READ).await?;
    let prices = list_prices(&client, project_id, product_id).await?;
    Ok(Value::Array(prices))
}

/// `PricesCreate`: `{ prices: [{ amount_micros, currency }] }`, each currency once.
fn parse_prices_create(value: &Value) -> Result<Vec<(String, i64)>, V2Error> {
    let object = root_object(value)?;
    let items = array_field(object, "prices", Some(1), Some(200), true)?.expect("required");
    let mut out = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let path = format!("prices.{index}");
        let entry = nested_object(item, &path)?;
        let amount = integer(
            entry,
            "amount_micros",
            Some(0),
            Some(1_000_000_000_000_000),
            true,
        )?
        .expect("required");
        let raw = entry
            .get("currency")
            .ok_or_else(|| zod_issue(&format!("{path}.currency"), "Required"))?;
        let Value::String(text) = raw else {
            return Err(zod_issue(
                &format!("{path}.currency"),
                format!("Expected string, received {}", v2::zod_type(raw)),
            ));
        };
        let currency = currency_value(text)
            .map_err(|error| retarget_issue(error, &format!("prices.{index}.currency")))?;
        out.push((currency, amount));
    }
    let mut seen: Vec<&str> = Vec::new();
    for (currency, _) in &out {
        if seen.contains(&currency.as_str()) {
            return Err(zod_issue("prices", "must list each currency once"));
        }
        seen.push(currency);
    }
    Ok(out)
}

/// A nested issue's path is reported with the array index in front, like zod's.
fn retarget_issue(error: V2Error, path: &str) -> V2Error {
    let Some((_, message)) = error.message.split_once(": ") else {
        return error;
    };
    zod_issue(path, message.to_owned())
}

async fn prices_create(
    State(state): State<AppState>,
    Path((project_id, product_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        prices_create_answer(&state, &project_id, &product_id, &headers, &body).await,
        StatusCode::CREATED,
    )
}

async fn prices_create_answer(
    state: &AppState,
    project_id: &str,
    product_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PRODUCTS_READ_WRITE).await?;
    let product = test_store_product(&client, project_id, product_id, "product_id").await?;
    let prices = parse_prices_create(&read_json(body)?)?;
    let saved = fr_db::catalog_write::add_prices(&client, &product, &prices).await?;
    let all = fr_db::catalog_write::prices_of(&client, &saved).await?;
    let mut out = Vec::new();
    for (currency, _) in &prices {
        let row = all
            .iter()
            .find(|row| &row.currency == currency)
            .expect("the price just written is in the list");
        out.push(json!({
            "id": row.id,
            "currency": row.currency,
            "amount_micros": row.amount_micros,
        }));
    }
    drop(client);
    Ok(Value::Array(out))
}

/// `PriceUpdate`: the new amount.
fn parse_price_update(value: &Value) -> Result<i64, V2Error> {
    let object = root_object(value)?;
    Ok(integer(
        object,
        "amount_micros",
        Some(0),
        Some(1_000_000_000_000_000),
        true,
    )?
    .expect("required"))
}

async fn price_update(
    State(state): State<AppState>,
    Path((project_id, product_id, currency)): Path<(String, String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        price_update_answer(&state, &project_id, &product_id, &currency, &headers, &body).await,
        StatusCode::OK,
    )
}

async fn price_update_answer(
    state: &AppState,
    project_id: &str,
    product_id: &str,
    currency: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PRODUCTS_READ_WRITE).await?;
    let product = test_store_product(&client, project_id, product_id, "product_id").await?;
    let currency = currency_value(currency)?;
    let amount = parse_price_update(&read_json(body)?)?;
    let out = fr_db::catalog_write::update_price(&client, &product, &currency, amount)
        .await?
        .ok_or_else(|| not_found(&format!("{currency} price")))?;
    drop(client);
    Ok(json!({
        "id": out.id,
        "currency": out.currency,
        "amount_micros": out.amount_micros,
    }))
}

async fn price_delete(
    State(state): State<AppState>,
    Path((project_id, product_id, currency)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        price_delete_answer(&state, &project_id, &product_id, &currency, &headers).await,
        StatusCode::OK,
    )
}

async fn price_delete_answer(
    state: &AppState,
    project_id: &str,
    product_id: &str,
    currency: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PRODUCTS_READ_WRITE).await?;
    let product = test_store_product(&client, project_id, product_id, "product_id").await?;
    let currency = currency_value(currency)?;
    let gone = fr_db::catalog_write::remove_price(&client, &product, &currency)
        .await?
        .ok_or_else(|| not_found(&format!("{currency} price")))?;
    let now = request_now(state).timestamp_millis();
    drop(client);
    Ok(json!({
        "object": "product_price",
        "id": gone.id,
        "currency": gone.currency,
        "deleted_at": now,
    }))
}

// ---- Creating a product in its store --------------------------------------------------------

const DURATIONS: [&str; 6] = [
    "ONE_WEEK",
    "ONE_MONTH",
    "TWO_MONTHS",
    "THREE_MONTHS",
    "SIX_MONTHS",
    "ONE_YEAR",
];

#[derive(Debug)]
#[allow(dead_code)]
struct StoreInformation {
    duration: String,
    subscription_group_name: String,
    subscription_group_id: Option<String>,
}

/// `CreateInStore`: `{ store_information: {duration, subscription_group_name, subscription_group_id?}
/// | {} | null }`. A `z.union` reports `Invalid input` when neither member parses.
fn parse_store_information(value: &Value) -> Result<Option<StoreInformation>, V2Error> {
    let object = root_object(value)?;
    let Some(info) = object.get("store_information") else {
        return Ok(None);
    };
    if info.is_null() {
        return Ok(None);
    }
    let Value::Object(fields) = info else {
        return Err(zod_issue("", "Invalid input"));
    };
    if fields.is_empty() {
        return Ok(None);
    }
    // The first union member, parsed inside a closure so any issue becomes `Invalid input`
    // exactly like `z.union`.
    let parsed = (|| -> Result<StoreInformation, V2Error> {
        let known = [
            "duration",
            "subscription_group_name",
            "subscription_group_id",
        ];
        strict(fields, &known, "")?;
        let duration = enum_field(fields, "duration", &DURATIONS, true)?.expect("required");
        let subscription_group_name =
            trimmed(fields, "subscription_group_name", 1, 255, true)?.expect("required");
        let subscription_group_id = match fields.get("subscription_group_id") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
            Some(_) => return Err(zod_issue("subscription_group_id", "Invalid input")),
        };
        Ok(StoreInformation {
            duration,
            subscription_group_name,
            subscription_group_id,
        })
    })();
    let Ok(information) = parsed else {
        return Err(zod_issue("", "Invalid input"));
    };
    Ok(Some(information))
}

/// `IAP_TYPES` (`services/store-ops.ts`): the App Store Connect type of a product.
fn apple_creation_type(product_type: &str) -> &'static str {
    match product_type {
        "consumable" => "CONSUMABLE",
        "non_renewing_subscription" => "NON_RENEWING_SUBSCRIPTION",
        _ => "NON_CONSUMABLE",
    }
}

/// `slice(0, n)` on UTF-16 code units, like the JavaScript the TypeScript slices with.
fn slice_utf16(text: &str, units: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for character in text.chars() {
        let width = character.len_utf16();
        if used + width > units {
            break;
        }
        used += width;
        out.push(character);
    }
    out
}

/// `new StoreOpError(e.kind === "invalid" ? "invalid" : e.kind, e.message)` through `v2StoreError`.
fn connect_store_error(error: fr_stores::apple::connect::ConnectError) -> V2Error {
    use fr_stores::apple::connect::ConnectErrorKind;
    let kind = match error.kind {
        ConnectErrorKind::Credentials => "credentials",
        ConnectErrorKind::Conflict => "conflict",
        ConnectErrorKind::Invalid => "invalid",
        ConnectErrorKind::Unavailable => "unavailable",
    };
    store_error(kind, error.message, None)
}

/// `fromGoogle` (`services/store-ops.ts`) for the product creation.
fn google_store_error(error: fr_stores::google::api::GoogleApiError) -> V2Error {
    use fr_stores::google::api::GoogleErrorKind;
    match error.kind {
        GoogleErrorKind::Credentials => store_error(
            "credentials",
            format!("Google Play refused the service account: {}", error.message),
            None,
        ),
        GoogleErrorKind::Conflict => store_error("conflict", error.message, None),
        GoogleErrorKind::InvalidToken => store_error(
            "invalid",
            format!("Google Play refused the request: {}", error.message),
            None,
        ),
        GoogleErrorKind::Transient => store_error(
            "unavailable",
            format!("Google Play could not be reached: {}", error.message),
            None,
        ),
    }
}

/// `v2StoreError`: a store operation failure in API v2's error vocabulary.
fn store_error(kind: &str, message: impl Into<String>, param: Option<&str>) -> V2Error {
    match kind {
        "not_found" => V2Error::new(StatusCode::NOT_FOUND, "resource_missing", message),
        "conflict" => unprocessable("resource_already_exists", message, param),
        "credentials" | "unsupported" => {
            unprocessable("unprocessable_entity_error", message, param)
        }
        "invalid" => unprocessable("store_error", message, param),
        _ => V2Error {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            kind: "store_error",
            message: message.into(),
            param: param.map(str::to_owned),
            retryable: true,
        },
    }
}

async fn create_in_store(
    State(state): State<AppState>,
    Path((project_id, product_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        create_in_store_answer(&state, &project_id, &product_id, &headers, &body).await,
        StatusCode::CREATED,
    )
}

async fn create_in_store_answer(
    state: &AppState,
    project_id: &str,
    product_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PRODUCTS_READ_WRITE).await?;
    let product = product_of(&client, project_id, product_id).await?;
    let info = parse_store_information(&read_json(body)?)?;
    let app = fr_db::catalog_v2::app(&client, project_id, &product.app_id)
        .await?
        .ok_or_else(|| store_error("not_found", "The product's app was not found.", None))?;
    let opened = crate::store_secrets::with_store_secrets(state, app)
        .map_err(|error| store_error("credentials", error.to_string(), None))?;
    drop(client);
    let product_id_in_store = product
        .store_identifier
        .split(':')
        .next()
        .unwrap_or_default()
        .to_owned();
    let name = product
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&product_id_in_store);
    match opened.app_type.as_str() {
        "app_store" | "mac_app_store" => {
            let credentials = opened.credentials.as_object();
            let has = |key: &str| {
                credentials
                    .and_then(|map| map.get(key))
                    .and_then(Value::as_str)
                    .is_some_and(|value| !value.trim().is_empty())
            };
            if !(has("app_store_connect_api_key")
                && has("app_store_connect_api_key_id")
                && has("app_store_connect_api_key_issuer"))
            {
                return Err(store_error(
                    "credentials",
                    "Creating products in App Store Connect needs the app's App Store Connect API \
                     key: app_store_connect_api_key (.p8), app_store_connect_api_key_id and \
                     app_store_connect_api_key_issuer.",
                    None,
                ));
            }
            if opened.bundle_id.as_deref().unwrap_or("").is_empty() {
                return Err(store_error(
                    "credentials",
                    "The app has no bundle id.",
                    None,
                ));
            }
            if product.product_type == "subscription" && info.is_none() {
                return Err(store_error(
                    "unsupported",
                    "A subscription needs store_information with duration and \
                     subscription_group_name.",
                    Some("store_information"),
                ));
            }
            if !matches!(
                product.product_type.as_str(),
                "subscription"
                    | "consumable"
                    | "non_consumable"
                    | "one_time"
                    | "non_renewing_subscription"
            ) {
                return Err(store_error(
                    "unsupported",
                    format!(
                        "App Store Connect has no in-app purchase type for a {} product.",
                        product.product_type
                    ),
                    None,
                ));
            }
            let credentials = fr_stores::apple::connect::connect_credentials(&opened.credentials)
                .ok_or_else(|| {
                    store_error(
                        "credentials",
                        "Creating products in App Store Connect needs the app's App Store Connect \
                         API key: app_store_connect_api_key (.p8), app_store_connect_api_key_id and \
                         app_store_connect_api_key_issuer.",
                        None,
                    )
                })?;
            let Some(api) = crate::apple_client::connect_client(state, credentials) else {
                return Err(store_error(
                    "unavailable",
                    "No App Store Connect transport is configured for this deployment.",
                    None,
                ));
            };
            let bundle_id = opened.bundle_id.clone().unwrap_or_default();
            let asc_app = api
                .app_by_bundle_id(&bundle_id)
                .await
                .map_err(connect_store_error)?;
            let Some(asc_app) = asc_app else {
                return Err(store_error(
                    "invalid",
                    format!(
                        "App Store Connect has no app with bundle id {bundle_id} for this API key."
                    ),
                    None,
                ));
            };
            let asc_name = slice_utf16(name, 64);
            let made = if product.product_type == "subscription" {
                let information = info.as_ref().expect("subscription information checked");
                let group_id = match information.subscription_group_id.clone() {
                    Some(group_id) => group_id,
                    None => api
                        .subscription_group(&asc_app.id, &information.subscription_group_name)
                        .await
                        .map_err(connect_store_error)?,
                };
                api.create_subscription(
                    &group_id,
                    &fr_stores::apple::connect::SubscriptionAttributes {
                        name: &asc_name,
                        product_id: &product_id_in_store,
                        subscription_period: &information.duration,
                    },
                )
                .await
                .map_err(connect_store_error)?
            } else {
                api.create_in_app_purchase(
                    &asc_app.id,
                    &fr_stores::apple::connect::InAppPurchaseAttributes {
                        name: &asc_name,
                        product_id: &product_id_in_store,
                        in_app_purchase_type: apple_creation_type(&product.product_type),
                    },
                )
                .await
                .map_err(connect_store_error)?
            };
            Ok(json!({
                "created_product": {
                    "object": "store_product",
                    "id": made.id.clone(),
                    "name": made.attribute("name").unwrap_or(&asc_name),
                    "product_identifier": made
                        .attribute("productId")
                        .unwrap_or(&product_id_in_store),
                }
            }))
        }
        "play_store" => {
            let service_account = opened
                .credentials
                .get("play_service_account_credentials_json")
                .map(|value| match value {
                    Value::String(text) => !text.trim().is_empty(),
                    Value::Null => false,
                    _ => true,
                })
                .unwrap_or(false);
            if !service_account {
                return Err(store_error(
                    "credentials",
                    "Creating products in Google Play needs the app's service account \
                     (play_service_account_credentials_json) with the \"Manage store presence\" \
                     permission.",
                    None,
                ));
            }
            if product.product_type != "subscription" {
                return Err(store_error(
                    "unsupported",
                    "Google Play needs a price to create a one-time product, and this request \
                     carries none. Create it in Play Console.",
                    None,
                ));
            }
            let reader = crate::google_client::PlayReader::for_catalog_app(state, &opened)
                .await
                .map_err(google_store_error)?;
            let language = reader
                .api()
                .default_language(reader.auth())
                .await
                .map_err(google_store_error)?;
            let title = slice_utf16(name, 55);
            let made = reader
                .api()
                .create_subscription(
                    reader.auth(),
                    &product_id_in_store,
                    &fr_stores::google::api::PlayListing::new(language, title.clone()),
                )
                .await
                .map_err(google_store_error)?;
            let made_id = if made.product_id.is_empty() {
                product_id_in_store.clone()
            } else {
                made.product_id.clone()
            };
            let made_name = made
                .listings
                .as_ref()
                .and_then(|listings| listings.first())
                .and_then(|listing| listing.title.clone())
                .unwrap_or(title);
            Ok(json!({
                "created_product": {
                    "object": "store_product",
                    "id": made_id,
                    "name": made_name,
                    "product_identifier": made_id,
                }
            }))
        }
        other => Err(store_error(
            "unsupported",
            format!(
                "Products can be created in App Store Connect and Google Play; this product \
                 belongs to a {other} app."
            ),
            None,
        )),
    }
}

// ---- In-app currencies ----------------------------------------------------------------------

/// `currencyShape`.
fn currency_json(row: &fr_db::catalog_write::VirtualCurrencyRow) -> Value {
    let grants: Vec<Value> = row
        .product_grants
        .as_array()
        .map(|grants| {
            grants
                .iter()
                .map(|grant| {
                    let mut out = Map::new();
                    out.insert("object".to_owned(), json!("virtual_currency.product_grant"));
                    if let Value::Object(map) = grant {
                        for (key, value) in map {
                            out.insert(key.clone(), value.clone());
                        }
                    }
                    Value::Object(out)
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "object": "virtual_currency",
        "project_id": row.project_id,
        "code": row.code,
        "name": row.name,
        "state": row.state,
        "created_at": row.created_at.timestamp_millis(),
        "description": row.description,
        "product_grants": grants,
    })
}

struct Grant {
    product_ids: Vec<String>,
    amount: i64,
    trial_amount: i64,
    expire_at_cycle_end: bool,
}

/// Re-addresses a helper's bare-key issue to the nested path zod reports
/// (`product_grants.0.amount`), leaving an already-pathed issue alone.
fn grant_issue(error: V2Error, path: &str, key: &str) -> V2Error {
    if error.param.as_deref() != Some(key) {
        return error;
    }
    let prefix = format!("{key}: ");
    let message = error
        .message
        .strip_prefix(&prefix)
        .unwrap_or(&error.message)
        .to_owned();
    zod_issue(&format!("{path}.{key}"), message)
}

/// `Grant`: `{ product_ids, amount, trial_amount?, expire_at_cycle_end? }` (strict).
fn parse_grant(value: &Value, path: &str) -> Result<Grant, V2Error> {
    let entry = nested_object(value, path)?;
    let items = array_field(entry, "product_ids", Some(1), None, true)
        .map_err(|error| grant_issue(error, path, "product_ids"))?
        .expect("required");
    let mut product_ids = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let at = format!("{path}.product_ids.{index}");
        match item {
            Value::String(text) if !text.is_empty() && v2::utf16_len(text) <= 255 => {
                product_ids.push(text.clone());
            }
            Value::String(text) => {
                return Err(zod_issue(
                    &at,
                    if text.is_empty() {
                        "String must contain at least 1 character(s)".to_owned()
                    } else {
                        "String must contain at most 255 character(s)".to_owned()
                    },
                ));
            }
            other => {
                return Err(zod_issue(
                    &at,
                    format!("Expected string, received {}", v2::zod_type(other)),
                ));
            }
        }
    }
    let amount = integer(entry, "amount", Some(1), None, true)
        .map_err(|error| grant_issue(error, path, "amount"))?
        .expect("required");
    let trial_amount = integer(entry, "trial_amount", Some(0), None, false)
        .map_err(|error| grant_issue(error, path, "trial_amount"))?;
    let expire = boolean(entry, "expire_at_cycle_end", false)
        .map_err(|error| grant_issue(error, path, "expire_at_cycle_end"))?;
    strict(
        entry,
        &[
            "product_ids",
            "amount",
            "trial_amount",
            "expire_at_cycle_end",
        ],
        path,
    )?;
    Ok(Grant {
        product_ids,
        amount,
        trial_amount: trial_amount.unwrap_or(0),
        expire_at_cycle_end: expire.unwrap_or(false),
    })
}

fn grants_field(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<Option<Vec<Grant>>>, V2Error> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(Some(None)),
        Value::Array(items) => {
            let mut out = Vec::new();
            for (index, item) in items.iter().enumerate() {
                out.push(parse_grant(item, &format!("{key}.{index}"))?);
            }
            Ok(Some(Some(out)))
        }
        other => Err(zod_issue(
            key,
            format!("Expected array, received {}", v2::zod_type(other)),
        )),
    }
}

fn grants_json(grants: &[Grant]) -> Value {
    Value::Array(
        grants
            .iter()
            .map(|grant| {
                json!({
                    "product_ids": grant.product_ids,
                    "amount": grant.amount,
                    "trial_amount": grant.trial_amount,
                    "expire_at_cycle_end": grant.expire_at_cycle_end,
                })
            })
            .collect(),
    )
}

/// `checkGrants`: the product ids must be products of this project.
async fn check_grants(
    client: &fr_db::Client,
    project_id: &str,
    grants: Option<&Vec<Grant>>,
) -> Result<(), V2Error> {
    let mut ids: Vec<String> = Vec::new();
    for grant in grants.into_iter().flatten() {
        for id in &grant.product_ids {
            if !ids.contains(id) {
                ids.push(id.clone());
            }
        }
    }
    if ids.is_empty() {
        return Ok(());
    }
    let missing = fr_db::catalog_write::missing_product_ids(client, project_id, &ids).await?;
    if missing.is_empty() {
        return Ok(());
    }
    Err(V2Error::param(
        format!(
            "product_grants: unknown product id(s): {}.",
            missing.join(", ")
        ),
        "product_grants",
    ))
}

/// `Code`: `z.string().min(1).max(10).regex(/^[a-zA-Z0-9_]+$/, "must be letters, digits or underscores")`.
fn currency_code_field(object: &Map<String, Value>) -> Result<String, V2Error> {
    let code = plain_string(object, "code", 1, 10, true)?.expect("required");
    if !code
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return Err(zod_issue("code", "must be letters, digits or underscores"));
    }
    Ok(code)
}

/// `z.string().min(1).max(1500).nullable().optional()`: `None` absent, `Some(None)` null.
fn description_field(object: &Map<String, Value>) -> Result<Option<Option<String>>, V2Error> {
    match object.get("description") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) => {
            let len = v2::utf16_len(text);
            if !(1..=1500).contains(&len) {
                return Err(zod_issue(
                    "description",
                    if len < 1 {
                        "String must contain at least 1 character(s)".to_owned()
                    } else {
                        "String must contain at most 1500 character(s)".to_owned()
                    },
                ));
            }
            Ok(Some(Some(text.clone())))
        }
        Some(other) => Err(zod_issue(
            "description",
            format!("Expected string, received {}", v2::zod_type(other)),
        )),
    }
}

async fn currencies_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    answer(
        currencies_list_answer(&state, &project_id, &headers, &query, &uri).await,
        StatusCode::OK,
    )
}

async fn currencies_list_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, CURRENCIES_READ).await?;
    let rows = fr_db::catalog_write::virtual_currencies(&client, project_id).await?;
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.code.clone(),
        |row| row.created_at.timestamp_millis(),
        currency_json,
    )?;
    drop(client);
    Ok(body)
}

async fn currency_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        currency_create_answer(&state, &project_id, &headers, &body).await,
        StatusCode::CREATED,
    )
}

async fn currency_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, CURRENCIES_READ_WRITE).await?;
    let parsed = read_json(body)?;
    let object = root_object(&parsed)?;
    let code = currency_code_field(object)?;
    let name = plain_string(object, "name", 1, 50, true)?.expect("required");
    let description = description_field(object)?;
    let grants = grants_field(object, "product_grants")?;
    strict(
        object,
        &["code", "name", "description", "product_grants"],
        "",
    )?;
    if fr_db::catalog_write::virtual_currency(&client, project_id, &code)
        .await?
        .is_some()
    {
        return Err(conflict(
            format!("An in-app currency with code {code} already exists."),
            "code",
        ));
    }
    check_grants(
        &client,
        project_id,
        grants.as_ref().and_then(|grants| grants.as_ref()),
    )
    .await?;
    let product_grants = grants
        .as_ref()
        .and_then(|grants| grants.as_ref())
        .map(|grants| grants_json(grants))
        .unwrap_or_else(|| Value::Array(Vec::new()));
    let now = request_now(state);
    let row = fr_db::catalog_write::insert_virtual_currency(
        &client,
        &fr_db::catalog_write::NewVirtualCurrency {
            project_id,
            code: &code,
            name: &name,
            description: description
                .as_ref()
                .and_then(|description| description.as_deref()),
            product_grants: &product_grants,
            created_at: now,
        },
    )
    .await?;
    drop(client);
    Ok(currency_json(&row))
}

/// `…/actions/archive` and `…/actions/unarchive`: the state write, then the currency.
async fn currency_state(
    state: &AppState,
    project_id: &str,
    code: &str,
    headers: &HeaderMap,
    state_name: &str,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, CURRENCIES_READ_WRITE).await?;
    let row = fr_db::catalog_write::virtual_currency(&client, project_id, code)
        .await?
        .ok_or_else(|| not_found("In-app currency"))?;
    let out = fr_db::catalog_write::set_virtual_currency_state(
        &client, project_id, &row.code, state_name,
    )
    .await?
    .ok_or_else(|| not_found("In-app currency"))?;
    drop(client);
    Ok(currency_json(&out))
}

async fn currency_archive(
    State(state): State<AppState>,
    Path((project_id, code)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        currency_state(&state, &project_id, &code, &headers, "inactive").await,
        StatusCode::OK,
    )
}

async fn currency_unarchive(
    State(state): State<AppState>,
    Path((project_id, code)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        currency_state(&state, &project_id, &code, &headers, "active").await,
        StatusCode::OK,
    )
}

async fn currency_detail(
    State(state): State<AppState>,
    Path((project_id, code)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        currency_detail_answer(&state, &project_id, &code, &headers).await,
        StatusCode::OK,
    )
}

async fn currency_detail_answer(
    state: &AppState,
    project_id: &str,
    code: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, CURRENCIES_READ).await?;
    let row = fr_db::catalog_write::virtual_currency(&client, project_id, code)
        .await?
        .ok_or_else(|| not_found("In-app currency"))?;
    drop(client);
    Ok(currency_json(&row))
}

async fn currency_update(
    State(state): State<AppState>,
    Path((project_id, code)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    answer(
        currency_update_answer(&state, &project_id, &code, &headers, &body).await,
        StatusCode::OK,
    )
}

async fn currency_update_answer(
    state: &AppState,
    project_id: &str,
    code: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, CURRENCIES_READ_WRITE).await?;
    let row = fr_db::catalog_write::virtual_currency(&client, project_id, code)
        .await?
        .ok_or_else(|| not_found("In-app currency"))?;
    let parsed = read_json(body)?;
    let object = root_object(&parsed)?;
    let name = plain_string(object, "name", 1, 50, false)?;
    let description = description_field(object)?;
    let grants = grants_field(object, "product_grants")?;
    check_grants(
        &client,
        project_id,
        grants.as_ref().and_then(|g| g.as_ref()),
    )
    .await?;
    let grants_value = grants.as_ref().map(|grants| {
        grants
            .as_ref()
            .map(|grants| grants_json(grants))
            .unwrap_or(Value::Array(Vec::new()))
    });
    let out = fr_db::catalog_write::update_virtual_currency(
        &client,
        project_id,
        &row.code,
        &fr_db::catalog_write::CurrencyFields {
            name: name.as_deref(),
            description: description
                .as_ref()
                .map(|description| description.as_deref()),
            product_grants: grants_value.as_ref(),
        },
    )
    .await?
    .ok_or_else(|| not_found("In-app currency"))?;
    drop(client);
    Ok(currency_json(&out))
}

async fn currency_delete(
    State(state): State<AppState>,
    Path((project_id, code)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        currency_delete_answer(&state, &project_id, &code, &headers).await,
        StatusCode::OK,
    )
}

async fn currency_delete_answer(
    state: &AppState,
    project_id: &str,
    code: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, CURRENCIES_READ_WRITE).await?;
    let row = fr_db::catalog_write::virtual_currency(&client, project_id, code)
        .await?
        .ok_or_else(|| not_found("In-app currency"))?;
    fr_db::catalog_write::delete_virtual_currency(&client, project_id, &row.code).await?;
    let now = request_now(state).timestamp_millis();
    drop(client);
    Ok(deleted("virtual_currency", &row.code, now))
}

// ---- Product and entitlement archive actions ------------------------------------------------

/// `…/products/:id/actions/archive|unarchive`: `productShape` after the state write.
async fn product_state(
    state: &AppState,
    project_id: &str,
    product_id: &str,
    headers: &HeaderMap,
    state_name: &str,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, PRODUCTS_READ_WRITE).await?;
    let product = fr_db::catalog_v2::product(&client, project_id, product_id)
        .await?
        .ok_or_else(|| not_found("Product"))?;
    fr_db::catalog_write::set_products_state(
        &client,
        project_id,
        std::slice::from_ref(&product.id),
        state_name,
    )
    .await?;
    let out = fr_db::catalog_v2::product(&client, project_id, &product.id)
        .await?
        .ok_or_else(|| not_found("Product"))?;
    drop(client);
    Ok(product_shape_json(&out))
}

async fn product_archive(
    State(state): State<AppState>,
    Path((project_id, product_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        product_state(&state, &project_id, &product_id, &headers, "inactive").await,
        StatusCode::OK,
    )
}

async fn product_unarchive(
    State(state): State<AppState>,
    Path((project_id, product_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        product_state(&state, &project_id, &product_id, &headers, "active").await,
        StatusCode::OK,
    )
}

/// `…/entitlements/:id/actions/archive|unarchive`: `entitlementShape` after the state write.
async fn entitlement_state(
    state: &AppState,
    project_id: &str,
    entitlement_id: &str,
    headers: &HeaderMap,
    state_name: &str,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(&client, state, headers, project_id, ENTITLEMENTS_READ_WRITE).await?;
    let entitlement = fr_db::catalog_v2::entitlement(&client, project_id, entitlement_id)
        .await?
        .ok_or_else(|| not_found("Entitlement"))?;
    let out = fr_db::catalog_write::set_entitlement_state(
        &client,
        project_id,
        &entitlement.id,
        state_name,
    )
    .await?
    .ok_or_else(|| not_found("Entitlement"))?;
    drop(client);
    Ok(entitlement_json(&out, None, &project_base(project_id)))
}

async fn entitlement_archive(
    State(state): State<AppState>,
    Path((project_id, entitlement_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        entitlement_state(&state, &project_id, &entitlement_id, &headers, "inactive").await,
        StatusCode::OK,
    )
}

async fn entitlement_unarchive(
    State(state): State<AppState>,
    Path((project_id, entitlement_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    answer(
        entitlement_state(&state, &project_id, &entitlement_id, &headers, "active").await,
        StatusCode::OK,
    )
}

// ---- Ownership transfer ---------------------------------------------------------------------

/// `TransferOwnership`: `{ user_id }`.
fn parse_transfer(value: &Value) -> Result<String, V2Error> {
    let object = root_object(value)?;
    Ok(plain_string(object, "user_id", 1, 100, true)?.expect("required"))
}

async fn transfer_ownership(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    answer(
        transfer_ownership_answer(&state, &project_id, &headers, &uri, &body).await,
        StatusCode::OK,
    )
}

async fn transfer_ownership_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal =
        authorize_principal(&client, state, headers, project_id, PROJECTS_READ_WRITE).await?;
    let (actor_id, actor_role) = match &principal {
        v2::Principal::User { user_id, role, .. } => (user_id.clone(), role.clone()),
        v2::Principal::Key { .. } => {
            return Err(V2Error::new(
                StatusCode::FORBIDDEN,
                "authorization_error",
                "Project ownership can only be transferred from the dashboard.",
            ));
        }
    };
    let project = fr_db::settings::project(&client, project_id)
        .await?
        .ok_or_else(|| not_found("Project"))?;
    let owner_member = match &project.owner_user_id {
        Some(owner) => fr_db::settings::membership_role(&client, project_id, owner).await?,
        None => None,
    };
    if actor_role != "admin"
        || (owner_member.is_some() && project.owner_user_id.as_deref() != Some(actor_id.as_str()))
    {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Only the project owner can transfer ownership.",
        ));
    }
    let target_id = parse_transfer(&read_json(body)?)?;
    if target_id == actor_id && project.owner_user_id.as_deref() == Some(actor_id.as_str()) {
        return Err(zod_issue("user_id", "You already own this project."));
    }
    let target_role = fr_db::settings::membership_role(&client, project_id, &target_id).await?;
    let Some(target_role) = target_role else {
        return Err(unprocessable(
            "unprocessable_entity_error",
            "The new owner must be a collaborator on this project.",
            Some("user_id"),
        ));
    };
    if target_role != "admin" {
        return Err(unprocessable(
            "unprocessable_entity_error",
            "The new owner must have the Admin role. Change their role first.",
            Some("user_id"),
        ));
    }
    let target = fr_db::settings::user(&client, &target_id)
        .await?
        .ok_or_else(|| not_found("User"))?;
    let row = fr_db::catalog_write::set_project_owner(&client, project_id, &target.id)
        .await?
        .ok_or_else(|| not_found("Project"))?;
    let actor = fr_db::settings::user(&client, &actor_id).await?;
    let base = transfer_base(state, headers, uri);
    let from_name = actor
        .as_ref()
        .and_then(|user| {
            user.name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
        })
        .map(str::to_owned)
        .or_else(|| actor.as_ref().map(|user| user.email.clone()))
        .unwrap_or_else(|| "The previous owner".to_owned());
    let to_name = target
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| target.email.clone());
    let url = format!("{base}/projects/{project_id}/settings/general");
    let sent = send_ownership_mail(
        state,
        &target.email,
        &from_name,
        &to_name,
        &row.name,
        &url,
        "new",
    )
    .await;
    let sent = match &actor {
        Some(actor) if actor.id != target.id => {
            send_ownership_mail(
                state,
                &actor.email,
                &from_name,
                &to_name,
                &row.name,
                &url,
                "old",
            )
            .await
                && sent
        }
        _ => sent,
    };
    let owner = match &row.owner_user_id {
        Some(id) => fr_db::settings::user(&client, id).await?,
        None => None,
    };
    drop(client);
    let mut body = project_settings_json(&row, owner.as_ref());
    body["email_sent"] = json!(sent);
    Ok(body)
}

fn transfer_base(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    if let Some(public) = state.public_url() {
        return public.trim_end_matches('/').to_owned();
    }
    crate::offerings::request_origin(headers, uri)
}

async fn send_ownership_mail(
    state: &AppState,
    to: &str,
    from: &str,
    target: &str,
    project_name: &str,
    url: &str,
    role: &str,
) -> bool {
    let Some(mailer) = state.mailer() else {
        return false;
    };
    let (subject, text) = if role == "new" {
        (
            format!("You now own {project_name} on FullRevenue"),
            format!(
                "{from} transferred ownership of the project {project_name} to you. As the owner \
                 you can transfer the project again. Your role stays Admin.\n\
                 Open project settings: {url}"
            ),
        )
    } else {
        (
            format!("{target} now owns {project_name} on FullRevenue"),
            format!(
                "You transferred ownership of the project {project_name} to {target}. You keep the \
                 Admin role. Only the new owner can transfer the project again.\n\
                 Open project settings: {url}"
            ),
        )
    };
    let html = format!(
        "<p>{}</p><p><a href=\"{url}\">Open project settings</a></p>",
        text.replace('\n', "</p><p>")
    );
    mailer
        .send(crate::OutgoingMail {
            to: to.to_owned(),
            subject,
            text,
            html,
            reply_to: None,
            headers: Vec::new(),
            from_name: None,
            from: None,
        })
        .await
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_body_matches_zod() {
        let error = |value: Value| parse_duplicate(&value).err().map(|error| error.message);
        assert_eq!(
            error(json!({"display_name": "X"})),
            Some("lookup_key: Required".to_owned())
        );
        assert_eq!(
            error(json!({"lookup_key": "a", "display_name": "X", "extra": 1})),
            Some("Unrecognized key(s) in object: 'extra'".to_owned())
        );
        assert_eq!(
            error(json!({"lookup_key": "a", "display_name": "X", "copy_paywall": "yes"})),
            Some("copy_paywall: Expected boolean, received string".to_owned())
        );
        let body = parse_duplicate(&json!({
            "lookup_key": " copy ",
            "display_name": " Copy ",
            "packages": [{"source_package_id": "p1", "products": [
                {"product_id": "prod", "eligibility_criteria": "all"}
            ]}]
        }))
        .expect("valid");
        assert_eq!(body.lookup_key, "copy");
        assert_eq!(body.display_name, "Copy");
        assert_eq!(
            body.packages.expect("packages")[0]
                .products
                .as_ref()
                .unwrap()[0],
            ("prod".to_owned(), "all".to_owned())
        );
    }

    #[test]
    fn price_currencies_are_trimmed_uppercased_and_convertible() {
        assert_eq!(currency_value(" usd ").unwrap(), "USD");
        assert_eq!(
            currency_value("abcd").unwrap_err().message,
            "currency must be an ISO 4217 code such as USD."
        );
        assert_eq!(
            currency_value("XYZ").unwrap_err().message,
            "currency is not a currency FullRevenue can convert to USD; use an ISO 4217 code such \
             as USD or EUR."
        );
    }

    #[test]
    fn store_information_union_reports_invalid_input() {
        assert!(parse_store_information(&json!({})).unwrap().is_none());
        assert!(
            parse_store_information(&json!({"store_information": null}))
                .unwrap()
                .is_none()
        );
        let info = parse_store_information(&json!({
            "store_information": {"duration": "ONE_MONTH", "subscription_group_name": "Pro"}
        }))
        .unwrap()
        .expect("info");
        assert_eq!(info.duration, "ONE_MONTH");
        assert_eq!(
            parse_store_information(&json!({"store_information": {"duration": "BAD"}}))
                .unwrap_err()
                .message,
            "Invalid input"
        );
    }

    #[test]
    fn currency_grants_are_normalised() {
        let grant = parse_grant(
            &json!({"product_ids": ["prod_1"], "amount": 100}),
            "product_grants.0",
        )
        .unwrap();
        assert_eq!(grant.trial_amount, 0);
        assert!(!grant.expire_at_cycle_end);
        assert_eq!(
            grants_json(&[grant]),
            json!([{
                "product_ids": ["prod_1"], "amount": 100, "trial_amount": 0,
                "expire_at_cycle_end": false
            }])
        );
    }
}
