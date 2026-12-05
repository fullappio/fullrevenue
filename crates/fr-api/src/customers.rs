//! Read-only API v2 customer routes: the Customers list and its search, one customer with its
//! attributes, subscriptions, purchases, events, in-app currency balances and attribution, the
//! dashboard's customer summaries, and the Customers lists (built-in lists with their summary cards
//! and CSV export).
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/customers.ts` (`GET …/customers`, `…/customers/:customer_id`,
//!   `…/subscriptions`, `…/purchases`, `…/events`);
//! - `apps/server/src/routes/v2/shapes.ts` (`customerShape`, `subscriptionShape`, `purchaseShape`,
//!   `entitlementShape`, `subscriptionStatus`, `subscriptionRevenue`, `attributeItems`,
//!   `experimentEnrollment`, `activeEntitlements`, `monetary` and `loadCatalog`);
//! - `apps/server/src/routes/v2/extensions.ts` (`GET …/customer_summaries`);
//! - `apps/server/src/services/customer-summary.ts` (`customerSummary`, `currentOfferingFor`);
//! - `apps/server/src/routes/v2/virtual-currencies.ts` (customer balances);
//! - `apps/server/src/routes/v2/attribution.ts`'s customer route (`attributionShape`);
//! - `apps/server/src/routes/v2/customer-lists.ts` and `services/customer-lists.ts` (list page,
//!   summary cards, CSV export);
//! - `apps/server/src/services/commission.ts` (`commissionModel`, the Google Play tier).
//!
//! Wire rules kept exactly: `ms()` timestamps, the optional members the TypeScript spreads
//! (`country` only when present, `description` only when non-empty, `subscription.duration`…), the
//! list envelope (`url` is the request path, `next_page` keeps every other parameter and appends
//! `starting_after`), and `limit` clamped to 1..100 by `Number()` rules.
//!
//! Scopes are RevenueCat's: `customer_information:customers:read` for the customer objects, the
//! summary, the lists and the timeline; `customer_information:subscriptions:read` and
//! `customer_information:purchases:read` for those two lists (the in-app currency balances read the
//! purchases scope, like the TypeScript).
//!
//! The Customers lists also take a saved audience (`?list=<audience id>`) and the condition
//! builder's filter (`?rules=`); both are evaluated on pages of 1,000 customers in
//! `fr_db::customers`, with the TypeScript's `services/targeting.ts` semantics (all 23 operators
//! the builder emits; the saved audiences themselves are in `crate::audiences`).
//!
//! Known gaps versus the TypeScript (recorded in the block report):
//! - (closed) the summary cards of an audience list are counted by the tick for a project over 5,000
//!   customers (`crate::customer_counts`, `is_counting` until the first count);
//! - `current_offering` resolves the customer's override, then a running experiment and the first
//!   live targeting rule (without enrolling), then the project's current offering; the device
//!   fields come from the customer's last SDK request and the preferred locale is not stored, so a
//!   locale condition never matches here (as in the TypeScript);
//! - the experiment enrollment's tie order when two enrollments share `enrolled_at`,
//! - `toMs` of a date condition parses epoch milliseconds and ISO-8601 text; the other forms
//!   JavaScript's `Date.parse` accepts ("September 1, 2026", "2026/09/01") match nothing,
//! - the customer-page write routes other than the create (grant, revoke, transfer, delete,
//!   attributes, actions).

use std::collections::{BTreeSet, HashMap};

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, Datelike, Utc};
use fr_core::PAYWALL_WEBHOOK_TYPES;
use fr_core::commission::{CommissionContext, CommissionSettings, commission_rate, periods_from};
use fr_core::entitlements::{ProductIdentity, compute_entitlements, is_active, product_keys_for};
use fr_core::js::js_round;
use fr_core::tax::{TaxedRow, estimated_tax_share, split_gross, tax_share};
use fr_core::types::{Access, AttributeValue, CustomerState};
use fr_db::audiences::{Rules, rules_match};
use fr_db::catalog_v2::{self, EntitlementCatalogRow, OfferingCatalogRow, ProductCatalogRow};
use fr_db::customers::{
    BuiltInList, CustomerAttributionRow, CustomerFullRow, CustomerListRow, ListQuery, ListSummary,
    SORT_KEYS, ScanContext,
};
use fr_db::models::{NonSubscriptionRow, SubscriptionRow};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::audiences::{find_audience_or_404, stored_rules};
use crate::v2::{
    self, V2Error, authorize, database, embedded_list, encode_uri_component, expands, first,
    list_of, page_limit, paginate, project_base, read_json, request_now, zod_issue,
};
use fr_db::Executor;

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/customers",
            get(customers_list).post(customer_create),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}",
            get(customer_detail),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/subscriptions",
            get(customer_subscriptions),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/purchases",
            get(customer_purchases),
        )
        .route(
            "/v2/projects/{project_id}/subscriptions",
            get(project_subscriptions_list),
        )
        .route(
            "/v2/projects/{project_id}/purchases",
            get(project_purchases_list),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/events",
            get(customer_events),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/virtual_currencies",
            get(customer_virtual_currencies),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/attribution",
            get(customer_attribution),
        )
        .route(
            "/v2/projects/{project_id}/customer_summaries",
            get(customer_summaries),
        )
        .route(
            "/v2/projects/{project_id}/customer_lists",
            get(customer_lists),
        )
        .route(
            "/v2/projects/{project_id}/customer_lists/export",
            get(customer_lists_export),
        )
        // Invoices exist only for RevenueCat Billing; the list is empty and a file is a 404 with
        // the reason, so a client never meets an unknown-route 404 (`routes/v2/billing-excluded.ts`).
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/invoices",
            get(customer_invoices),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/invoices/{invoice_id}/file",
            get(customer_invoice_file),
        )
        .merge(customer_actions::routes())
}

/// The dashboard's customer, subscription and purchase actions (self-contained until the router
/// merge). Declared here so the block needs no `lib.rs` edit.
#[path = "customer_actions.rs"]
pub(crate) mod customer_actions;

// ---- Handlers -------------------------------------------------------------------------------

async fn customers_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match customers_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn customers_list_answer(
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
        "customer_information:customers:read",
    )
    .await?;
    let search = first(query, "search")
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let limit = page_limit(query);
    let starting_after = first(query, "starting_after").filter(|value| !value.is_empty());
    let after = match starting_after {
        Some(app_user_id) => Some(
            fr_db::customers::find_customer(&client, project_id, app_user_id)
                .await?
                .ok_or_else(|| {
                    V2Error::param(
                        "starting_after does not match a customer in this project.",
                        "starting_after",
                    )
                })?,
        ),
        None => None,
    };
    let rows = fr_db::customers::list_customers(
        &client,
        project_id,
        search,
        after.as_ref(),
        (limit + 1) as i64,
    )
    .await?;
    let page = &rows[..limit.min(rows.len())];
    let next = if rows.len() > limit {
        page.last()
            .map(|customer| customer.original_app_user_id.clone())
    } else {
        None
    };
    let items = page.iter().map(customer_json_list).collect();
    drop(client);
    Ok(list_of(uri, query, items, next))
}

async fn customer_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    match customer_create_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// `z.string().min(..).max(..)`: the trimmed-free member zod validates.
fn body_string(
    object: &Map<String, Value>,
    key: &str,
    min: usize,
    max: usize,
    path: &str,
) -> Result<String, V2Error> {
    let Some(value) = object.get(key) else {
        return Err(zod_issue(path, "Required"));
    };
    let Value::String(text) = value else {
        return Err(zod_issue(
            path,
            format!("Expected string, received {}", v2::zod_type(value)),
        ));
    };
    let len = v2::utf16_len(text);
    if len < min {
        return Err(zod_issue(
            path,
            format!("String must contain at least {min} character(s)"),
        ));
    }
    if len > max {
        return Err(zod_issue(
            path,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(text.clone())
}

/// `POST /v2/projects/:project_id/customers`: creates a customer (RevenueCat's `id` is the app user
/// id) with its attributes, answering the detail shape.
async fn customer_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "customer_information:customers:read_write",
    )
    .await?;
    let parsed = read_json(body)?;
    let object = match &parsed {
        Value::Object(map) => map,
        other => {
            return Err(zod_issue(
                "",
                format!("Expected object, received {}", v2::zod_type(other)),
            ));
        }
    };
    let id = body_string(object, "id", 1, 1500, "id")?;
    let mut attributes: Vec<(String, String)> = Vec::new();
    match object.get("attributes") {
        None => {}
        Some(Value::Array(items)) => {
            if items.len() > 500 {
                return Err(zod_issue(
                    "attributes",
                    "Array must contain at most 500 element(s)",
                ));
            }
            for (index, item) in items.iter().enumerate() {
                let path = format!("attributes.{index}");
                let Value::Object(entry) = item else {
                    return Err(zod_issue(
                        &path,
                        format!("Expected object, received {}", v2::zod_type(item)),
                    ));
                };
                let name = body_string(entry, "name", 1, 500, &format!("{path}.name"))?;
                let value = body_string(entry, "value", 0, usize::MAX, &format!("{path}.value"))?;
                attributes.push((name, value));
            }
        }
        Some(other) => {
            return Err(zod_issue(
                "attributes",
                format!("Expected array, received {}", v2::zod_type(other)),
            ));
        }
    }
    if fr_db::customers::find_customer(&client, project_id, &id)
        .await?
        .is_some()
    {
        return Err(V2Error {
            status: StatusCode::CONFLICT,
            kind: "resource_already_exists",
            message: format!("A customer with id {id} already exists."),
            param: Some("id".to_owned()),
            retryable: false,
        });
    }
    let now = request_now(state);
    let (row, _created) =
        fr_db::models::get_or_create_customer(&client, project_id, &id, now).await?;
    for (name, value) in &attributes {
        let value = if value.is_empty() {
            None
        } else {
            Some(value.as_str())
        };
        fr_db::customers::upsert_customer_attribute(
            &client,
            &row.id,
            name,
            value,
            now.timestamp_millis(),
        )
        .await?;
    }
    if attributes
        .iter()
        .any(|(name, _)| fr_db::customers::is_attribution_key(name))
    {
        fr_db::customers::sync_customer_attribution(&client, project_id, &row.id, now).await?;
    }
    let customer = fr_db::customers::customer_by_id(&client, project_id, &row.id)
        .await?
        .ok_or_else(|| v2::not_found("Customer"))?;
    let value = customer_detail_value(&client, project_id, &customer, now).await?;
    drop(client);
    Ok(value)
}

async fn customer_detail(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match customer_detail_answer(&state, &project_id, &customer_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn customer_detail_answer(
    state: &AppState,
    project_id: &str,
    customer_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "customer_information:customers:read",
    )
    .await?;
    let customer = find_customer_or_404(&client, project_id, customer_id).await?;
    let now = v2::request_now(state);
    let active = active_entitlements(&client, project_id, &customer, now).await?;
    let experiment = experiment_json(&client, &customer.id).await?;
    let attributes = if expands(query).contains("attributes") {
        Some(attribute_items(&client, &customer.id).await?)
    } else {
        None
    };
    drop(client);
    Ok(customer_json(
        &customer,
        Some(&active),
        experiment,
        attributes.as_deref(),
    ))
}

async fn customer_subscriptions(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match customer_subscriptions_answer(&state, &project_id, &customer_id, &headers, &query, &uri)
        .await
    {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn customer_subscriptions_answer(
    state: &AppState,
    project_id: &str,
    customer_id: &str,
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
        "customer_information:subscriptions:read",
    )
    .await?;
    let customer = find_customer_or_404(&client, project_id, customer_id).await?;
    let environment = environment_param(query)?;
    let now = v2::request_now(state);
    let rows = fr_db::customers::subscriptions_for_customer(
        &client,
        project_id,
        &customer.id,
        environment,
    )
    .await?;
    let catalog = CatalogData::load(&client, project_id).await?;
    let revenue = subscription_revenue(&client, &customer.id).await?;
    let (blocked, sandbox) = customer_access(&client, project_id, &customer.id).await?;
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.original_purchase_date.timestamp_millis(),
        |row| {
            subscription_json(
                row,
                &customer,
                &catalog,
                revenue
                    .get(&(row.store.clone(), row.product_identifier.clone()))
                    .copied()
                    .unwrap_or(0.0),
                now,
                (blocked, sandbox),
            )
        },
    )?;
    drop(client);
    Ok(body)
}

async fn customer_purchases(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match customer_purchases_answer(&state, &project_id, &customer_id, &headers, &query, &uri).await
    {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn customer_purchases_answer(
    state: &AppState,
    project_id: &str,
    customer_id: &str,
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
        "customer_information:purchases:read",
    )
    .await?;
    let customer = find_customer_or_404(&client, project_id, customer_id).await?;
    let environment = environment_param(query)?;
    let rows = fr_db::customers::non_subscriptions_for_customer(
        &client,
        project_id,
        &customer.id,
        environment,
    )
    .await?;
    let catalog = CatalogData::load(&client, project_id).await?;
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.purchase_date.timestamp_millis(),
        |row| purchase_json(row, &customer, &catalog),
    )?;
    drop(client);
    Ok(body)
}

// ---- Project-level purchase and subscription lookups ----------------------------------------

async fn project_subscriptions_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match project_subscriptions_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// `GET /v2/projects/:project_id/subscriptions?store_subscription_identifier=…`: every subscription
/// whose transaction id, store key or original transaction id matches, with its customer.
async fn project_subscriptions_answer(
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
        "customer_information:subscriptions:read",
    )
    .await?;
    let identifier = first(query, "store_subscription_identifier")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            V2Error::param(
                "store_subscription_identifier is required.",
                "store_subscription_identifier",
            )
        })?;
    let rows = fr_db::customers::project_subscriptions(&client, project_id, identifier).await?;
    let catalog = CatalogData::load(&client, project_id).await?;
    let now = v2::request_now(state);
    let mut revenue: HashMap<String, HashMap<(String, String), f64>> = HashMap::new();
    let mut access: HashMap<String, (bool, bool)> = HashMap::new();
    let mut items = Vec::with_capacity(rows.len());
    for (row, customer) in &rows {
        if !revenue.contains_key(&customer.id) {
            revenue.insert(
                customer.id.clone(),
                subscription_revenue(&client, &customer.id).await?,
            );
            access.insert(
                customer.id.clone(),
                customer_access(&client, project_id, &customer.id).await?,
            );
        }
        let total = revenue[&customer.id]
            .get(&(row.store.clone(), row.product_identifier.clone()))
            .copied()
            .unwrap_or(0.0);
        items.push(subscription_json(
            row,
            customer,
            &catalog,
            total,
            now,
            access[&customer.id],
        ));
    }
    drop(client);
    Ok(list_of(uri, query, items, None))
}

async fn project_purchases_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match project_purchases_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// `GET /v2/projects/:project_id/purchases?store_purchase_identifier=…`: every one-time purchase
/// with that store transaction id, with its customer.
async fn project_purchases_answer(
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
        "customer_information:purchases:read",
    )
    .await?;
    let identifier = first(query, "store_purchase_identifier")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            V2Error::param(
                "store_purchase_identifier is required.",
                "store_purchase_identifier",
            )
        })?;
    let rows = fr_db::customers::project_purchases(&client, project_id, identifier).await?;
    let catalog = CatalogData::load(&client, project_id).await?;
    let items = rows
        .iter()
        .map(|(row, customer)| purchase_json(row, customer, &catalog))
        .collect();
    drop(client);
    Ok(list_of(uri, query, items, None))
}

async fn customer_events(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match customer_events_answer(&state, &project_id, &customer_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn customer_events_answer(
    state: &AppState,
    project_id: &str,
    customer_id: &str,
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
        "customer_information:customers:read",
    )
    .await?;
    let customer = find_customer_or_404(&client, project_id, customer_id).await?;
    let environment = environment_param(query)?;
    let include_paywall = match first(query, "include_paywall_events") {
        None => false,
        Some("true") => true,
        Some("false") => false,
        Some(_) => {
            return Err(V2Error::param(
                "include_paywall_events must be true or false.",
                "include_paywall_events",
            ));
        }
    };
    let include_types: Vec<String> = query
        .iter()
        .filter(|(key, _)| key == "type")
        .flat_map(|(_, value)| value.split(','))
        .map(|value| value.trim().to_uppercase())
        .filter(|value| !value.is_empty())
        .collect();
    let exclude_types: Vec<String> = if include_types.is_empty() && !include_paywall {
        PAYWALL_WEBHOOK_TYPES
            .iter()
            .map(|value| (*value).to_owned())
            .collect()
    } else {
        Vec::new()
    };
    let limit = page_limit(query);
    let starting_after = first(query, "starting_after").filter(|value| !value.is_empty());
    let filter = fr_db::customers::EventFilter {
        environment: environment.map(|sandbox| if sandbox { "sandbox" } else { "production" }),
        include_types: &include_types,
        exclude_types: &exclude_types,
    };
    let rows = fr_db::customers::customer_events(
        &client,
        project_id,
        &customer.id,
        &filter,
        (limit + 1) as i64,
        starting_after,
    )
    .await?
    .ok_or_else(|| {
        V2Error::param(
            "starting_after does not match an object in this list.",
            "starting_after",
        )
    })?;
    let page = &rows[..limit.min(rows.len())];
    let next = if rows.len() > limit {
        page.last().map(|row| row.id.clone())
    } else {
        None
    };
    let items = page.iter().map(event_json).collect();
    drop(client);
    Ok(list_of(uri, query, items, next))
}

async fn customer_virtual_currencies(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match customer_virtual_currencies_answer(
        &state,
        &project_id,
        &customer_id,
        &headers,
        &query,
        &uri,
    )
    .await
    {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn customer_virtual_currencies_answer(
    state: &AppState,
    project_id: &str,
    customer_id: &str,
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
        "customer_information:purchases:read",
    )
    .await?;
    let customer = find_customer_or_404(&client, project_id, customer_id).await?;
    let include_empty = first(query, "include_empty_balances") == Some("true");
    let all = fr_db::customers::virtual_currency_balances(
        &client,
        project_id,
        &customer.id,
        include_empty,
    )
    .await?;
    let limit = page_limit(query);
    let starting_after = first(query, "starting_after").filter(|value| !value.is_empty());
    let mut start = 0;
    if let Some(after) = starting_after {
        start = all
            .iter()
            .position(|balance| balance.code == after)
            .map(|index| index + 1)
            .ok_or_else(|| {
                V2Error::param(
                    "starting_after does not match a currency in this list.",
                    "starting_after",
                )
            })?;
    }
    let end = (start + limit).min(all.len());
    let page = &all[start.min(all.len())..end];
    let next = if start + limit < all.len() && !page.is_empty() {
        page.last().map(|balance| balance.code.clone())
    } else {
        None
    };
    let items = page
        .iter()
        .map(|balance| {
            let mut out = Map::new();
            out.insert("object".to_owned(), json!("virtual_currency_balance"));
            out.insert("currency_code".to_owned(), json!(balance.code));
            out.insert("balance".to_owned(), json!(balance.balance));
            out.insert("name".to_owned(), json!(balance.name));
            if let Some(description) = &balance.description
                && !description.is_empty()
            {
                out.insert("description".to_owned(), json!(description));
            }
            Value::Object(out)
        })
        .collect();
    drop(client);
    Ok(list_of(uri, query, items, next))
}

async fn customer_attribution(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match customer_attribution_answer(&state, &project_id, &customer_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn customer_attribution_answer(
    state: &AppState,
    project_id: &str,
    customer_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "customer_information:customers:read",
    )
    .await?;
    let customer = find_customer_or_404(&client, project_id, customer_id).await?;
    let row = fr_db::customers::customer_attribution(&client, &customer.id).await?;
    drop(client);
    Ok(json!({
        "object": "customer_attribution_result",
        "attribution": row.as_ref().map(attribution_json),
    }))
}

async fn customer_summaries(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match customer_summaries_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn customer_summaries_answer(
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
        "customer_information:customers:read",
    )
    .await?;
    let mut ids: Vec<String> = Vec::new();
    for (key, value) in query {
        if key != "ids" {
            continue;
        }
        for part in value.split(',') {
            let part = part.trim();
            if !part.is_empty() && !ids.iter().any(|id| id == part) {
                ids.push(part.to_owned());
            }
        }
    }
    if ids.is_empty() {
        return Err(V2Error::param("ids is required.", "ids"));
    }
    if ids.len() > 100 {
        return Err(V2Error::param("ids takes at most 100 app user ids.", "ids"));
    }
    let now = v2::request_now(state);
    let mut items = Vec::new();
    for id in &ids {
        if let Some(customer) = fr_db::customers::find_customer(&client, project_id, id).await? {
            items.push(customer_summary_json(&client, project_id, id, &customer, now).await?);
        }
    }
    drop(client);
    Ok(list_of(uri, query, items, None))
}

async fn customer_lists(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match customer_lists_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn customer_lists_answer(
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
        "customer_information:customers:read",
    )
    .await?;
    let parsed = list_query(query)?;
    let resolved = resolve_list(&client, project_id, parsed).await?;
    let now = v2::request_now(state);
    let now_ms = now.timestamp_millis();
    let predicate = |context: &ScanContext| resolved.matches(context, now_ms);
    let matches = resolved
        .is_js()
        .then_some(&predicate as &(dyn Fn(&ScanContext) -> bool + Sync));
    let limit = i64::try_from(page_limit(query)).unwrap_or(i64::MAX);
    let starting_after = first(query, "starting_after").filter(|value| !value.is_empty());
    // With audience conditions the cards are exact over every customer: counted now in a small
    // project, by the tick in a large one (`customer_counts`).
    let stored = if resolved.is_js() {
        let spec = crate::customer_counts::list_spec(
            resolved.query.list,
            resolved.audience_rules.as_ref(),
            resolved.filter_rules.as_ref(),
            resolved.query.search.as_deref(),
        );
        crate::customer_counts::stored_count(
            state,
            &client,
            project_id,
            "customer_list",
            &spec,
            now,
        )
        .await?
    } else {
        None
    };
    let page = fr_db::customers::list_page_with(
        &client,
        project_id,
        &resolved.query,
        now,
        limit,
        starting_after,
        matches,
        stored.is_none(),
    )
    .await?;
    drop(client);
    if page.bad_cursor {
        return Err(V2Error::param(
            "starting_after does not match an object in this list.",
            "starting_after",
        ));
    }
    let mut body = list_of(
        uri,
        query,
        page.rows.iter().map(list_row_json).collect(),
        page.next,
    );
    body["summary"] = match &stored {
        None => summary_json(&page.summary, now),
        Some(stored) => stored_summary_json(stored),
    };
    Ok(body)
}

/// `customer_list_summary` from a stored count: zero cards and `is_counting` until the first one.
fn stored_summary_json(stored: &crate::customer_counts::Stored) -> Value {
    let result = stored
        .result
        .clone()
        .unwrap_or_else(|| crate::customer_counts::empty_result("customer_list", &Value::Null));
    let field = |name: &str| result.get(name).cloned().unwrap_or(json!(0));
    json!({
        "object": "customer_list_summary",
        "customers": field("customers"),
        "trialing_subscribers": field("trialing_subscribers"),
        "paid_subscribers": field("paid_subscribers"),
        "total_revenue_in_usd": field("total_revenue_in_usd"),
        "is_approximate": false,
        "is_counting": stored.counting(),
        "counted_at": stored.counted_at_json(),
    })
}

async fn customer_lists_export(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match customer_lists_export_answer(&state, &project_id, &headers, &query).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn customer_lists_export_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Response, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "customer_information:customers:read",
    )
    .await?;
    let parsed = list_query(query)?;
    // The CSV's file name carries the requested list name (a built-in list or an audience id).
    let requested_list = parsed.list.clone();
    let resolved = resolve_list(&client, project_id, parsed).await?;
    let now = v2::request_now(state);
    let now_ms = now.timestamp_millis();
    let predicate = |context: &ScanContext| resolved.matches(context, now_ms);
    let matches = resolved
        .is_js()
        .then_some(&predicate as &(dyn Fn(&ScanContext) -> bool + Sync));
    let rows =
        fr_db::customers::export_rows(&client, project_id, &resolved.query, now, matches).await?;
    drop(client);
    let body = csv(&rows);
    let day = now.format("%Y-%m-%d");
    let name: String = requested_list
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"customers-{name}-{day}.csv\""),
            ),
        ],
        body,
    )
        .into_response())
}

/// `INVOICES` in `routes/v2/billing-excluded.ts`.
const INVOICES_MESSAGE: &str = "Invoices are issued by RevenueCat Billing. For web purchases through \
FullRevenue, Stripe issues the invoices in your Stripe account.";

async fn customer_invoices(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match customer_invoices_answer(&state, &project_id, &customer_id, &headers, &query, &uri).await
    {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn customer_invoices_answer(
    state: &AppState,
    project_id: &str,
    customer_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = crate::v2::database(state).await?;
    crate::v2::authorize(
        &client,
        state,
        headers,
        project_id,
        "customer_information:invoices:read",
    )
    .await?;
    find_customer_or_404(&client, project_id, customer_id).await?;
    Ok(list_of(uri, query, Vec::new(), None))
}

async fn customer_invoice_file(
    State(state): State<AppState>,
    Path((project_id, customer_id, invoice_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    match customer_invoice_file_answer(&state, &project_id, &customer_id, &invoice_id, &headers)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => error.into_response(),
    }
}

async fn customer_invoice_file_answer(
    state: &AppState,
    project_id: &str,
    customer_id: &str,
    _invoice_id: &str,
    headers: &HeaderMap,
) -> Result<(), V2Error> {
    let client = crate::v2::database(state).await?;
    crate::v2::authorize(
        &client,
        state,
        headers,
        project_id,
        "customer_information:invoices:read",
    )
    .await?;
    find_customer_or_404(&client, project_id, customer_id).await?;
    Err(V2Error {
        status: StatusCode::NOT_FOUND,
        kind: "resource_missing",
        message: format!("Invoice not found. {INVOICES_MESSAGE}"),
        param: Some("invoice_id".to_owned()),
        retryable: false,
    })
}

// ---- Request parsing ------------------------------------------------------------------------

/// `find(c)`: the customer an app user id names, through `findCustomer`, else a 404.
async fn find_customer_or_404(
    client: &fr_db::Client,
    project_id: &str,
    customer_id: &str,
) -> Result<CustomerFullRow, V2Error> {
    fr_db::customers::find_customer(client, project_id, customer_id)
        .await?
        .ok_or_else(|| v2::not_found("Customer"))
}

/// `env(c)`: `sandbox` / `production`, absent or empty for no filter (`c.req.query("environment") || undefined`).
pub(crate) fn environment_param(query: &[(String, String)]) -> Result<Option<bool>, V2Error> {
    match first(query, "environment") {
        None | Some("") => Ok(None),
        Some("sandbox") => Ok(Some(true)),
        Some("production") => Ok(Some(false)),
        Some(_) => Err(V2Error::param(
            "environment must be sandbox or production.",
            "environment",
        )),
    }
}

/// `parse(c)` of `customer-lists.ts`: the list name (a built-in list or a saved audience), the
/// condition builder's rules, search, sort and direction, validated.
struct ParsedListQuery {
    list: String,
    /// The `rules` parameter's groups; empty groups select everyone and mean no condition scan,
    /// exactly like `rules = p.data.groups.length ? p.data : null`.
    filter_rules: Option<Rules>,
    search: Option<String>,
    sort: Option<String>,
    direction: String,
}

fn list_query(query: &[(String, String)]) -> Result<ParsedListQuery, V2Error> {
    let list = first(query, "list").unwrap_or("all").to_owned();
    let filter_rules = match first(query, "rules").filter(|value| !value.is_empty()) {
        Some(raw) => rules_param(raw)?,
        None => None,
    };
    let sort = first(query, "sort").map(str::to_owned);
    if let Some(sort) = &sort
        && !SORT_KEYS.contains(&sort.as_str())
    {
        return Err(V2Error::param(
            format!("sort must be one of {}.", SORT_KEYS.join(", ")),
            "sort",
        ));
    }
    let direction = first(query, "direction").unwrap_or("asc").to_owned();
    if direction != "asc" && direction != "desc" {
        return Err(V2Error::param(
            "direction must be asc or desc.",
            "direction",
        ));
    }
    Ok(ParsedListQuery {
        list,
        filter_rules,
        search: first(query, "search").map(str::to_owned),
        sort,
        direction,
    })
}

/// The `rules` query parameter: JSON, then `RulesIn`, then `checkRules` (the order
/// `customer-lists.ts` uses, with its messages).
fn rules_param(raw: &str) -> Result<Option<Rules>, V2Error> {
    let json: Value = serde_json::from_str(raw).map_err(|_| {
        V2Error::param(
            "rules must be JSON: {\"groups\":[{\"conditions\":[...]}]}.",
            "rules",
        )
    })?;
    let rules = fr_db::audiences::parse_rules(&json)
        .map_err(|issue| V2Error::param(format!("rules: {}", issue.message), "rules"))?;
    fr_db::audiences::validate_rules(&rules)
        .map_err(|error| V2Error::param(error.message, &error.param))?;
    Ok((!rules.groups.is_empty()).then_some(rules))
}

/// `resolve` in `services/customer-lists.ts`: the built-in part an audience still applies (`all`),
/// and the audience's stored rules.
struct ResolvedList {
    query: ListQuery,
    audience_rules: Option<Rules>,
    filter_rules: Option<Rules>,
}

impl ResolvedList {
    /// A saved audience always evaluates its rules (even empty ones), like `js: true`.
    fn is_js(&self) -> bool {
        self.audience_rules.is_some() || self.filter_rules.is_some()
    }

    /// `matches`: the built-in list and search are SQL's; these are the audience and the filter.
    fn matches(&self, context: &ScanContext, now_ms: i64) -> bool {
        self.audience_rules
            .as_ref()
            .is_none_or(|rules| rules_match(context, rules, now_ms))
            && self
                .filter_rules
                .as_ref()
                .is_none_or(|rules| rules_match(context, rules, now_ms))
    }
}

async fn resolve_list(
    client: &fr_db::Client,
    project_id: &str,
    parsed: ParsedListQuery,
) -> Result<ResolvedList, V2Error> {
    let (list, audience_rules) = match BuiltInList::parse(&parsed.list) {
        Some(list) => (list, None),
        None => {
            let audience = find_audience_or_404(client, project_id, &parsed.list).await?;
            (BuiltInList::All, Some(stored_rules(&audience)?))
        }
    };
    Ok(ResolvedList {
        query: ListQuery {
            list,
            search: parsed.search,
            sort: parsed.sort,
            direction: parsed.direction,
        },
        audience_rules,
        filter_rules: parsed.filter_rules,
    })
}

// ---- Rows and shapes ------------------------------------------------------------------------

pub(crate) fn ms(value: Option<DateTime<Utc>>) -> Value {
    value
        .map(|date| json!(date.timestamp_millis()))
        .unwrap_or(Value::Null)
}

pub(crate) fn timestamp(value: DateTime<Utc>) -> i64 {
    value.timestamp_millis()
}

/// `Math.round(n * 100) / 100`.
pub(crate) fn round2(n: f64) -> f64 {
    js_round(n * 100.0) / 100.0
}

/// `attributeItems`: the customer's attributes, no null values, sorted by name.
pub(crate) async fn attribute_items(
    client: &fr_db::Client,
    customer_id: &str,
) -> Result<Vec<Value>, V2Error> {
    let mut rows: Vec<_> = fr_db::models::attributes_for(client, customer_id)
        .await?
        .into_iter()
        .filter(|attribute| attribute.value.is_some())
        .collect();
    // `localeCompare` and a byte sort agree on the ASCII names the SDKs send.
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(rows
        .iter()
        .map(|attribute| {
            json!({
                "object": "customer.attribute",
                "name": attribute.key,
                "value": attribute.value,
                "updated_at": attribute.updated_at_ms,
            })
        })
        .collect())
}

/// `experimentEnrollment`.
pub(crate) async fn experiment_json(
    client: &fr_db::Client,
    customer_id: &str,
) -> Result<Option<Value>, V2Error> {
    Ok(fr_db::customers::experiment_enrollment(client, customer_id)
        .await?
        .map(|row| {
            json!({
                "object": "experiment_enrollment",
                "id": row.id,
                "name": row.name,
                "variant": row.variant,
            })
        }))
}

/// `loadState` with the project's access rules, for [`compute_entitlements`].
pub(crate) async fn customer_state(
    client: &fr_db::Client,
    project_id: &str,
    customer: &CustomerFullRow,
) -> Result<CustomerState, V2Error> {
    let attributes = fr_db::models::attributes_for(client, &customer.id).await?;
    let subscriptions =
        fr_db::customers::subscriptions_for_customer(client, project_id, &customer.id, None)
            .await?;
    let non_subscriptions =
        fr_db::customers::non_subscriptions_for_customer(client, project_id, &customer.id, None)
            .await?;
    let (blocked, sandbox) = customer_access(client, project_id, &customer.id).await?;
    let state = CustomerState {
        original_app_user_id: customer.original_app_user_id.clone(),
        first_seen: customer.first_seen,
        last_seen: customer.last_seen,
        original_application_version: None,
        original_purchase_date: None,
        management_url: None,
        subscriptions: subscriptions
            .iter()
            .map(|row| crate::sdk::subscription_from_row(row).map_err(V2Error::internal))
            .collect::<Result<Vec<_>, _>>()?,
        non_subscriptions: non_subscriptions
            .iter()
            .map(|row| crate::sdk::non_subscription_from_row(row).map_err(V2Error::internal))
            .collect::<Result<Vec<_>, _>>()?,
        attributes: attributes
            .into_iter()
            .map(|attribute| {
                (
                    attribute.key,
                    AttributeValue {
                        value: attribute.value,
                        updated_at_ms: attribute.updated_at_ms,
                    },
                )
            })
            .collect(),
        access: Some(Access {
            blocked: Some(blocked),
            sandbox: Some(sandbox),
        }),
    };
    Ok(state)
}

/// `accessOf`: whether the customer is blocked and whether sandbox grants access.
pub(crate) async fn customer_access(
    client: &fr_db::Client,
    project_id: &str,
    customer_id: &str,
) -> Result<(bool, bool), V2Error> {
    let aliases: Vec<String> = fr_db::models::aliases_of(client, customer_id).await?;
    let access = fr_db::customers::project_access(client, project_id).await?;
    Ok(access.access_for(&aliases))
}

/// `activeEntitlements`: the entitlements that are active right now, in the catalog's lookup order.
pub(crate) async fn active_entitlements(
    client: &fr_db::Client,
    project_id: &str,
    customer: &CustomerFullRow,
    now: DateTime<Utc>,
) -> Result<Vec<Value>, V2Error> {
    let state = customer_state(client, project_id, customer).await?;
    let map = fr_db::models::entitlement_map(client, project_id).await?;
    let rows = catalog_v2::entitlements(client, project_id).await?;
    Ok(compute_entitlements(&state, &map)
        .into_iter()
        .filter(|entitlement| is_active(entitlement, now))
        .filter_map(|entitlement| {
            let row = rows
                .iter()
                .find(|row| row.lookup_key == entitlement.identifier)?;
            Some(json!({
                "object": "customer.active_entitlement",
                "entitlement_id": row.id,
                "expires_at": ms(entitlement.expires_date),
            }))
        })
        .collect())
}

/// `customerShape(db, cust, {now, detail: true})`: the shape every customer action answers with.
pub(crate) async fn customer_detail_value(
    client: &fr_db::Client,
    project_id: &str,
    customer: &CustomerFullRow,
    now: DateTime<Utc>,
) -> Result<Value, V2Error> {
    let active = active_entitlements(client, project_id, customer, now).await?;
    let experiment = experiment_json(client, &customer.id).await?;
    Ok(customer_json(customer, Some(&active), experiment, None))
}

/// `subscriptionShape(row, customer.originalAppUserId, catalog, revenue, now, access)` for one row.
pub(crate) async fn subscription_value(
    client: &fr_db::Client,
    project_id: &str,
    customer: &CustomerFullRow,
    row: &SubscriptionRow,
    now: DateTime<Utc>,
) -> Result<Value, V2Error> {
    let catalog = CatalogData::load(client, project_id).await?;
    let revenue = subscription_revenue(client, &customer.id).await?;
    let (blocked, sandbox) = customer_access(client, project_id, &customer.id).await?;
    Ok(subscription_json(
        row,
        customer,
        &catalog,
        revenue
            .get(&(row.store.clone(), row.product_identifier.clone()))
            .copied()
            .unwrap_or(0.0),
        now,
        (blocked, sandbox),
    ))
}

/// `purchaseShape(row, customer.originalAppUserId, catalog)` for one row.
pub(crate) async fn purchase_value(
    client: &fr_db::Client,
    project_id: &str,
    customer: &CustomerFullRow,
    row: &NonSubscriptionRow,
) -> Result<Value, V2Error> {
    let catalog = CatalogData::load(client, project_id).await?;
    Ok(purchase_json(row, customer, &catalog))
}

/// `subscriptionTransactions` (`services/subscription-transactions.ts`): the billing periods of one
/// chain.
pub(crate) async fn subscription_transactions_value(
    client: &fr_db::Client,
    project_id: &str,
    customer: &CustomerFullRow,
    subscription: &SubscriptionRow,
) -> Result<Vec<Value>, V2Error> {
    let rows =
        fr_db::customer_actions::transactions_for_customer_full(client, project_id, &customer.id)
            .await?
            .into_iter()
            .filter(|row| row.store == subscription.store)
            .collect::<Vec<_>>();
    let chain: Vec<&fr_db::customer_actions::TransactionRow> = if subscription.store == "play_store"
    {
        let base = fr_stores::google::map::base_order_id(
            subscription
                .original_transaction_id
                .as_deref()
                .or(subscription.store_transaction_id.as_deref())
                .unwrap_or(&subscription.store_key),
        )
        .to_owned();
        rows.iter()
            .filter(|row| fr_stores::google::map::base_order_id(&row.store_transaction_id) == base)
            .collect()
    } else {
        let same_store =
            fr_db::customers::subscriptions_for_customer(client, project_id, &customer.id, None)
                .await?
                .into_iter()
                .filter(|row| row.store == subscription.store)
                .collect::<Vec<_>>();
        let mut other_ids: Vec<String> = Vec::new();
        for other in same_store
            .iter()
            .filter(|other| other.id != subscription.id)
        {
            other_ids.push(other.store_key.clone());
            other_ids.push(other.store_transaction_id.clone().unwrap_or_default());
        }
        let product = subscription.product_identifier.clone();
        let auto_renew = subscription
            .auto_renew_product_id
            .clone()
            .unwrap_or_else(|| subscription.product_identifier.clone());
        let mut own: Vec<String> = vec![
            subscription.store_key.clone(),
            subscription
                .store_transaction_id
                .clone()
                .unwrap_or_default(),
            subscription
                .original_transaction_id
                .clone()
                .unwrap_or_default(),
        ];
        own.retain(|value| !value.is_empty());
        rows.iter()
            .filter(|row| {
                own.contains(&row.store_transaction_id)
                    || (!other_ids.contains(&row.store_transaction_id)
                        && (product == row.product_identifier
                            || auto_renew == row.product_identifier)
                        && row.purchased_at >= subscription.original_purchase_date)
            })
            .collect()
    };

    let mut refunds: HashMap<String, DateTime<Utc>> = HashMap::new();
    for row in chain.iter().filter(|row| row.kind == "refund") {
        refunds
            .entry(row.store_transaction_id.clone())
            .or_insert(row.purchased_at);
    }
    let reversed: Vec<&str> = chain
        .iter()
        .filter(|row| row.kind == "refund_reversal")
        .map(|row| row.store_transaction_id.as_str())
        .collect();
    let mut paid: HashMap<&str, &fr_db::customer_actions::TransactionRow> = HashMap::new();
    for row in &chain {
        if matches!(row.kind.as_str(), "purchase" | "renewal" | "trial")
            && !paid.contains_key(row.store_transaction_id.as_str())
        {
            paid.insert(row.store_transaction_id.as_str(), row);
        }
    }
    let commission = CommissionModel::load(client, project_id).await?;
    let mut items: Vec<Value> = paid
        .values()
        .map(|row| {
            let refunded_at = if reversed.contains(&row.store_transaction_id.as_str()) {
                None
            } else {
                refunds.get(&row.store_transaction_id).copied()
            };
            subscription_transaction_json(
                subscription,
                &commission,
                &SubscriptionPeriod {
                    id: row.store_transaction_id.clone(),
                    purchased_at: row.purchased_at,
                    product: row.product_identifier.clone(),
                    expires: row.expires_at,
                    local: row.price_amount,
                    currency: row.price_currency.clone(),
                    usd: Some(row.revenue_usd),
                    tax: tax_share(&TaxedRow {
                        store: row.store.clone(),
                        country: row
                            .country_code
                            .clone()
                            .or(subscription.country_code.clone()),
                        tax_amount: row.tax_amount,
                        price_amount: row.price_amount,
                    }),
                    refunded_at,
                },
            )
        })
        .collect();
    let current = subscription
        .store_transaction_id
        .clone()
        .unwrap_or_else(|| subscription.store_key.clone());
    if paid.is_empty() && subscription.store != "promotional" {
        items.push(subscription_transaction_json(
            subscription,
            &commission,
            &SubscriptionPeriod {
                id: current,
                purchased_at: subscription.purchase_date,
                product: subscription.product_identifier.clone(),
                expires: subscription.expires_date,
                local: subscription.price_amount,
                currency: subscription.price_currency.clone(),
                usd: subscription.price_usd,
                tax: tax_share(&TaxedRow {
                    store: subscription.store.clone(),
                    country: subscription.country_code.clone(),
                    tax_amount: None,
                    price_amount: None,
                }),
                refunded_at: subscription.refunded_at,
            },
        ));
    }
    Ok(items)
}

/// One billing period of a chain, as `subscriptionTransactions`'s `shape` takes it.
struct SubscriptionPeriod {
    id: String,
    purchased_at: DateTime<Utc>,
    product: String,
    expires: Option<DateTime<Utc>>,
    local: Option<f64>,
    currency: Option<String>,
    usd: Option<f64>,
    tax: f64,
    refunded_at: Option<DateTime<Utc>>,
}

/// `shape` in `services/subscription-transactions.ts`.
fn subscription_transaction_json(
    subscription: &SubscriptionRow,
    commission: &CommissionModel,
    period: &SubscriptionPeriod,
) -> Value {
    let current = period.id
        == subscription
            .store_transaction_id
            .clone()
            .unwrap_or_else(|| subscription.store_key.clone());
    let refunded_at = period.refunded_at.or(if current {
        subscription.refunded_at
    } else {
        None
    });
    let grace = if current
        && let (Some(grace), Some(expires)) =
            (subscription.grace_period_expires_date, period.expires)
        && grace > expires
    {
        Some(grace)
    } else {
        None
    };
    let effective = refunded_at.or(grace).or(period.expires);
    let rate = commission.rate(&RateInput {
        store: &subscription.store,
        app_id: subscription.app_id.as_deref(),
        at: period.purchased_at.timestamp_millis(),
        kind: "renewal",
        country: subscription.country_code.as_deref(),
        first_seen: None,
        is_sandbox: subscription.is_sandbox,
        id: None,
    });
    json!({
        "object": "subscription_transaction",
        "id": period.id,
        "purchased_at": period.purchased_at.timestamp_millis(),
        "product_store_identifier": period.product,
        "revenue_in_local_currency": match (&period.currency, period.local) {
            (Some(currency), Some(local)) => {
                monetary_for(local, currency, &subscription.store, rate, period.tax)
            }
            _ => Value::Null,
        },
        "revenue_in_usd": period
            .usd
            .map(|usd| monetary_for(usd, "USD", &subscription.store, rate, period.tax)),
        "expiration_date": ms(period.expires),
        "effective_expiration_date": ms(effective),
    })
}

/// `monetaryFor(gross, currency, store, rate, taxShareOf)` (`routes/v2/common.ts`).
pub(crate) fn monetary_for(
    gross: f64,
    currency: &str,
    _store: &str,
    rate: f64,
    tax_share_of: f64,
) -> Value {
    let split = split_gross(gross, tax_share_of, rate);
    json!({
        "currency": currency,
        "gross": round2(gross),
        "commission": round2(split.commission),
        "tax": round2(split.tax),
        "proceeds": round2(split.proceeds),
    })
}

/// `customerShape` without the detail members (the Customers list).
fn customer_json_list(customer: &CustomerFullRow) -> Value {
    customer_json(customer, None, None, None)
}

/// `customerShape`: `detail` adds `active_entitlements` and `experiment`; `attributes` the embedded
/// attribute list. Both are `Option`s so the list shape carries neither.
fn customer_json(
    customer: &CustomerFullRow,
    active_entitlements: Option<&[Value]>,
    experiment: Option<Value>,
    attributes: Option<&[Value]>,
) -> Value {
    let id = customer.original_app_user_id.clone();
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("customer"));
    out.insert("id".to_owned(), json!(id));
    out.insert("project_id".to_owned(), json!(customer.project_id));
    out.insert(
        "first_seen_at".to_owned(),
        json!(timestamp(customer.first_seen)),
    );
    out.insert(
        "last_seen_at".to_owned(),
        json!(timestamp(customer.last_seen)),
    );
    out.insert(
        "last_seen_app_version".to_owned(),
        json!(customer.last_seen_app_version),
    );
    out.insert(
        "last_seen_country".to_owned(),
        json!(customer.last_seen_country),
    );
    out.insert(
        "last_seen_platform".to_owned(),
        json!(customer.last_seen_platform),
    );
    out.insert("last_seen_platform_version".to_owned(), Value::Null);
    let url = format!(
        "{}/customers/{}",
        project_base(&customer.project_id),
        encode_uri_component(&id)
    );
    if let Some(active) = active_entitlements {
        out.insert(
            "active_entitlements".to_owned(),
            embedded_list(&format!("{url}/active_entitlements"), active.to_vec()),
        );
        out.insert("experiment".to_owned(), experiment.unwrap_or(Value::Null));
    }
    if let Some(attributes) = attributes {
        out.insert(
            "attributes".to_owned(),
            embedded_list(&format!("{url}/attributes"), attributes.to_vec()),
        );
    }
    Value::Object(out)
}

/// `entitlementShape` without the embedded products.
fn entitlement_json(entitlement: &EntitlementCatalogRow) -> Value {
    json!({
        "object": "entitlement",
        "id": entitlement.id,
        "project_id": entitlement.project_id,
        "lookup_key": entitlement.lookup_key,
        "display_name": entitlement.display_name,
        "created_at": timestamp(entitlement.created_at),
        "state": entitlement.state,
    })
}

/// `monetary`: a USD amount with the estimate's tax, the store's commission and the proceeds.
pub(crate) fn monetary(gross: f64, store: &str, rate: Option<f64>, country: Option<&str>) -> Value {
    let tax_share = estimated_tax_share(store, country);
    let rate = rate.unwrap_or_else(|| {
        commission_rate(
            &CommissionContext {
                store,
                app_id: None,
                at: 0,
                kind: "purchase",
                country,
                first_seen: None,
            },
            &CommissionSettings::default(),
            0.0,
        )
    });
    let split = split_gross(gross, tax_share, rate);
    json!({
        "currency": "USD",
        "gross": round2(gross),
        "commission": round2(split.commission),
        "tax": round2(split.tax),
        "proceeds": round2(split.proceeds),
    })
}

/// `accessEndsAt` on a row: a refund ends access at the refund time; a grace period extends it.
fn access_ends_at(row: &SubscriptionRow) -> Option<DateTime<Utc>> {
    if let Some(refunded_at) = row.refunded_at {
        return Some(refunded_at);
    }
    let expires = row.expires_date?;
    match row.grace_period_expires_date {
        Some(grace) if grace > expires => Some(grace),
        _ => Some(expires),
    }
}

/// `willRenew` on a row.
fn will_renew(row: &SubscriptionRow) -> bool {
    !(row.store == "promotional"
        || row.expires_date.is_none()
        || row.unsubscribe_detected_at.is_some()
        || row.billing_issues_detected_at.is_some()
        || row.period_type == "prepaid"
        || row.refunded_at.is_some())
}

/// `subscriptionStatus`: the status, whether it gives access now, and the renewal state.
fn subscription_status(
    row: &SubscriptionRow,
    now: DateTime<Utc>,
) -> (&'static str, bool, &'static str) {
    let end = access_ends_at(row);
    let access = end.is_none_or(|end| end > now);
    let status = if !access {
        if row.auto_resume_date.is_some() {
            "paused"
        } else if row.billing_issues_detected_at.is_some()
            && row.refunded_at.is_none()
            && row.expired_event_at.is_none()
        {
            "in_billing_retry"
        } else {
            "expired"
        }
    } else if row.expires_date.is_some_and(|expires| expires <= now)
        && row
            .grace_period_expires_date
            .is_some_and(|grace| grace > now)
    {
        "in_grace_period"
    } else if row.period_type == "trial" {
        "trialing"
    } else {
        "active"
    };
    let renewal = if row.auto_resume_date.is_some() {
        "will_pause"
    } else if !will_renew(row) {
        "will_not_renew"
    } else if row
        .auto_renew_product_id
        .as_ref()
        .is_some_and(|product| *product != row.product_identifier)
    {
        "will_change_product"
    } else {
        "will_renew"
    };
    (status, access, renewal)
}

/// `subscriptionShape`.
pub(crate) fn subscription_json(
    row: &SubscriptionRow,
    customer: &CustomerFullRow,
    catalog: &CatalogData,
    revenue_usd: f64,
    now: DateTime<Utc>,
    access: (bool, bool),
) -> Value {
    let product = if row.store == "promotional" {
        None
    } else {
        catalog.find_product(
            &row.product_identifier,
            row.product_plan_identifier.as_deref(),
            row.app_id.as_deref(),
            &row.store,
        )
    };
    let product_ids = if product.is_some() {
        catalog.product_ids_for(
            &row.product_identifier,
            row.product_plan_identifier.as_deref(),
            &row.store,
        )
    } else {
        Vec::new()
    };
    let promo = (row.store == "promotional")
        .then_some(row.entitlement_identifier.as_deref())
        .flatten();
    let entitlements: Vec<Value> = catalog
        .entitlements_for(&product_ids, promo)
        .into_iter()
        .map(entitlement_json)
        .collect();
    let (status, gives_access, renewal) = subscription_status(row, now);
    let rate = catalog.commission.rate(&RateInput {
        store: &row.store,
        app_id: row.app_id.as_deref(),
        at: row.purchase_date.timestamp_millis(),
        kind: "renewal",
        country: row.country_code.as_deref(),
        first_seen: None,
        is_sandbox: row.is_sandbox,
        id: None,
    });
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("subscription"));
    out.insert("id".to_owned(), json!(row.id));
    out.insert(
        "customer_id".to_owned(),
        json!(customer.original_app_user_id),
    );
    out.insert(
        "original_customer_id".to_owned(),
        json!(customer.original_app_user_id),
    );
    out.insert(
        "product_id".to_owned(),
        product
            .map(|product| json!(product.id))
            .unwrap_or(Value::Null),
    );
    out.insert(
        "starts_at".to_owned(),
        json!(timestamp(row.original_purchase_date)),
    );
    out.insert(
        "current_period_starts_at".to_owned(),
        json!(timestamp(row.purchase_date)),
    );
    out.insert("current_period_ends_at".to_owned(), ms(row.expires_date));
    out.insert("ends_at".to_owned(), ms(row.expires_date));
    out.insert(
        "gives_access".to_owned(),
        json!(gives_access && !access.0 && (access.1 || !row.is_sandbox)),
    );
    out.insert(
        "pending_payment".to_owned(),
        json!(status == "in_billing_retry" || status == "in_grace_period"),
    );
    out.insert("auto_renewal_status".to_owned(), json!(renewal));
    out.insert("status".to_owned(), json!(status));
    out.insert(
        "total_revenue_in_usd".to_owned(),
        monetary(
            revenue_usd,
            &row.store,
            Some(rate),
            row.country_code.as_deref(),
        ),
    );
    out.insert(
        "presented_offering_id".to_owned(),
        json!(catalog.offering_id(row.presented_offering_id.as_deref())),
    );
    out.insert(
        "entitlements".to_owned(),
        embedded_list(
            &format!(
                "/v2/projects/{}/subscriptions/{}/entitlements",
                customer.project_id, row.id
            ),
            entitlements,
        ),
    );
    out.insert(
        "environment".to_owned(),
        json!(if row.is_sandbox {
            "sandbox"
        } else {
            "production"
        }),
    );
    out.insert("store".to_owned(), json!(row.store));
    out.insert(
        "store_subscription_identifier".to_owned(),
        json!(row.store_transaction_id.as_ref().unwrap_or(&row.store_key)),
    );
    out.insert(
        "ownership".to_owned(),
        json!(if row.ownership_type == "FAMILY_SHARED" {
            "family_shared"
        } else {
            "purchased"
        }),
    );
    if let Some(country) = &row.country_code {
        out.insert("country".to_owned(), json!(country.to_uppercase()));
    }
    out.insert("management_url".to_owned(), Value::Null);
    Value::Object(out)
}

/// `purchaseShape`.
pub(crate) fn purchase_json(
    row: &NonSubscriptionRow,
    customer: &CustomerFullRow,
    catalog: &CatalogData,
) -> Value {
    let product = catalog.find_product(&row.product_identifier, None, row.app_id.as_deref(), "");
    let product_ids = if row.is_consumable {
        Vec::new()
    } else {
        catalog.product_ids_for(&row.product_identifier, None, "")
    };
    let entitlements: Vec<Value> = catalog
        .entitlements_for(&product_ids, None)
        .into_iter()
        .map(entitlement_json)
        .collect();
    let gross = row.price_usd.unwrap_or_else(|| {
        if row.price_currency.as_deref() == Some("USD") {
            row.price_amount.unwrap_or(0.0)
        } else {
            0.0
        }
    });
    let rate = catalog.commission.rate(&RateInput {
        store: &row.store,
        app_id: row.app_id.as_deref(),
        at: row.purchase_date.timestamp_millis(),
        kind: "one_time",
        country: row.country_code.as_deref(),
        first_seen: None,
        is_sandbox: row.is_sandbox,
        id: None,
    });
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("purchase"));
    out.insert("id".to_owned(), json!(row.id));
    out.insert(
        "customer_id".to_owned(),
        json!(customer.original_app_user_id),
    );
    out.insert(
        "original_customer_id".to_owned(),
        json!(customer.original_app_user_id),
    );
    out.insert(
        "product_id".to_owned(),
        product
            .map(|product| json!(product.id))
            .unwrap_or_else(|| json!(row.product_identifier)),
    );
    out.insert(
        "purchased_at".to_owned(),
        json!(timestamp(row.purchase_date)),
    );
    out.insert(
        "revenue_in_usd".to_owned(),
        monetary(gross, &row.store, Some(rate), row.country_code.as_deref()),
    );
    out.insert("quantity".to_owned(), json!(1));
    out.insert(
        "status".to_owned(),
        json!(if row.refunded_at.is_some() {
            "refunded"
        } else {
            "owned"
        }),
    );
    out.insert(
        "presented_offering_id".to_owned(),
        json!(catalog.offering_id(row.presented_offering_id.as_deref())),
    );
    out.insert(
        "entitlements".to_owned(),
        embedded_list(
            &format!(
                "/v2/projects/{}/purchases/{}/entitlements",
                customer.project_id, row.id
            ),
            entitlements,
        ),
    );
    out.insert(
        "environment".to_owned(),
        json!(if row.is_sandbox {
            "sandbox"
        } else {
            "production"
        }),
    );
    out.insert("store".to_owned(), json!(row.store));
    out.insert(
        "store_purchase_identifier".to_owned(),
        json!(row.store_transaction_id),
    );
    out.insert("ownership".to_owned(), json!("purchased"));
    if let Some(country) = &row.country_code {
        out.insert("country".to_owned(), json!(country.to_uppercase()));
    }
    Value::Object(out)
}

/// `customer.event`.
pub(crate) fn event_json(row: &fr_db::customers::CustomerEventRow) -> Value {
    let body = row
        .payload
        .get("event")
        .cloned()
        .unwrap_or_else(|| row.payload.clone());
    json!({
        "object": "customer.event",
        "id": row.id,
        "app_id": row.app_id,
        "type": row.event_type,
        "body": body,
        "created_at": timestamp(row.created_at),
        "occurred_at": row.event_timestamp_ms,
    })
}

/// `attributionShape`.
fn attribution_json(row: &CustomerAttributionRow) -> Value {
    json!({
        "object": "customer_attribution",
        "media_source": row.media_source,
        "campaign": row.campaign,
        "campaign_id": row.campaign_id,
        "ad_group": row.ad_group,
        "ad_group_id": row.ad_group_id,
        "ad": row.ad,
        "ad_id": row.ad_id,
        "keyword": row.keyword,
        "keyword_id": row.keyword_id,
        "creative": row.creative,
        "claim_type": row.claim_type,
        "conversion_type": row.conversion_type,
        "attribution_country": row.attribution_country,
        "partner_ids": row.partner_ids,
        "updated_at": timestamp(row.updated_at),
    })
}

/// `ListRow` (`customer_list_row`).
fn list_row_json(row: &CustomerListRow) -> Value {
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("customer_list_row"));
    out.insert("id".to_owned(), json!(row.id));
    out.insert("customer_uuid".to_owned(), json!(row.customer_uuid));
    out.insert("email".to_owned(), json!(row.email));
    out.insert(
        "subscription_status".to_owned(),
        json!(row.subscription_status),
    );
    out.insert(
        "auto_renewal_status".to_owned(),
        json!(row.auto_renewal_status),
    );
    out.insert("first_seen_at".to_owned(), json!(row.first_seen_at));
    out.insert("last_seen_at".to_owned(), json!(row.last_seen_at));
    out.insert("spent_in_usd".to_owned(), json!(row.spent_in_usd));
    out.insert(
        "latest_purchase".to_owned(),
        match &row.latest_purchase {
            Some(purchase) => json!({
                "product_id": purchase.product_id,
                "store": purchase.store,
                "purchased_at": purchase.purchased_at,
                "environment": purchase.environment,
            }),
            None => Value::Null,
        },
    );
    out.insert("country".to_owned(), json!(row.country));
    out.insert("platform".to_owned(), json!(row.platform));
    Value::Object(out)
}

/// `customer_list_summary`. The built-in lists are always counted in the request, so `is_counting`
/// is false and `counted_at` is the request time, like the TypeScript's SQL branch.
fn summary_json(summary: &ListSummary, now: DateTime<Utc>) -> Value {
    json!({
        "object": "customer_list_summary",
        "customers": summary.customers,
        "trialing_subscribers": summary.trialing_subscribers,
        "paid_subscribers": summary.paid_subscribers,
        "total_revenue_in_usd": summary.total_revenue_in_usd,
        "is_approximate": false,
        "is_counting": false,
        "counted_at": timestamp(now),
    })
}

// ---- The summary and the revenue model ------------------------------------------------------

/// `subscriptionRevenue`: the customer's transactions for each store and product.
async fn subscription_revenue(
    client: &fr_db::Client,
    customer_id: &str,
) -> Result<HashMap<(String, String), f64>, V2Error> {
    let mut out: HashMap<(String, String), f64> = HashMap::new();
    for transaction in fr_db::customers::transactions_for_customer(client, customer_id).await? {
        *out.entry((
            transaction.store.clone(),
            transaction.product_identifier.clone(),
        ))
        .or_insert(0.0) += transaction.revenue_usd;
    }
    Ok(out)
}

/// `currentOfferingFor`: a running experiment's variant, else the first live targeting rule, then
/// the project's current offering (the override is answered by the caller). Nothing is enrolled.
async fn current_offering_for(
    client: &fr_db::Client,
    project_id: &str,
    customer: &CustomerFullRow,
    now: DateTime<Utc>,
) -> Result<Value, V2Error> {
    let offerings = catalog_v2::offerings(client, project_id).await?;
    let headers = fr_db::customers::ContextHeaders {
        sdk_flavor: customer.last_seen_sdk_flavor.clone(),
        platform_version: customer.last_seen_platform_version.clone(),
        storefront: customer.last_seen_country.clone(),
        ..fr_db::customers::ContextHeaders::default()
    };
    let context =
        fr_db::customers::sdk_context(client, project_id, Some(customer), &headers, now).await?;
    let resolution = fr_db::experiments::resolve_offerings(
        client,
        project_id,
        Some(customer),
        &context,
        now,
        offerings
            .iter()
            .find(|offering| offering.is_current)
            .map(|offering| offering.id.clone()),
        &fr_db::experiments::ResolveOptions::default(),
    )
    .await?;
    let Some(offering) = offerings
        .iter()
        .find(|offering| Some(&offering.id) == resolution.current_offering_id.as_ref())
    else {
        return Ok(Value::Null);
    };
    let mut shape = json!({
        "id": offering.id,
        "lookup_key": offering.lookup_key,
        "display_name": offering.display_name,
        "source": "default",
    });
    if let Some(experiment) = &resolution.experiment {
        let name: Option<String> = client
            .query_opt(
                "select name from experiments where id = $1",
                &[&experiment.id],
            )
            .await?
            .map(|row| row.get("name"));
        shape["source"] = json!("experiment");
        shape["experiment_id"] = json!(experiment.id);
        shape["experiment_name"] = json!(name);
        shape["variant"] = json!(experiment.variant);
        shape["variant_name"] = json!(experiment.variant_name);
    } else if let Some(rule) = &resolution.rule {
        let name: Option<String> = client
            .query_opt(
                "select name from targeting_rules where id = $1",
                &[&rule.id],
            )
            .await?
            .map(|row| row.get("name"));
        shape["source"] = json!("targeting");
        shape["rule_id"] = json!(rule.id);
        shape["rule_name"] = json!(name);
    }
    Ok(shape)
}

/// `customerSummary` (`services/customer-summary.ts`).
async fn customer_summary_json(
    client: &fr_db::Client,
    project_id: &str,
    requested_id: &str,
    customer: &CustomerFullRow,
    now: DateTime<Utc>,
) -> Result<Value, V2Error> {
    let mut aliases = fr_db::models::aliases_of(client, &customer.id).await?;
    aliases.sort();
    let state = customer_state(client, project_id, customer).await?;
    let map = fr_db::models::entitlement_map(client, project_id).await?;
    let entitlement_rows = catalog_v2::entitlements(client, project_id).await?;
    let subscriptions =
        fr_db::customers::subscriptions_for_customer(client, project_id, &customer.id, None)
            .await?;
    let purchases =
        fr_db::customers::non_subscriptions_for_customer(client, project_id, &customer.id, None)
            .await?;
    let transactions = fr_db::customers::transactions_for_customer(client, &customer.id).await?;
    let mut store_identifiers: Vec<String> = Vec::new();
    for subscription in &subscriptions {
        for key in product_keys_for(&ProductIdentity {
            store: &subscription.store,
            product_identifier: &subscription.product_identifier,
            product_plan_identifier: subscription.product_plan_identifier.as_deref(),
        }) {
            if !store_identifiers.contains(&key) {
                store_identifiers.push(key);
            }
        }
    }
    for purchase in &purchases {
        if !store_identifiers.contains(&purchase.product_identifier) {
            store_identifiers.push(purchase.product_identifier.clone());
        }
    }
    let products =
        fr_db::customers::products_by_store_identifiers(client, project_id, &store_identifiers)
            .await?;
    let product = |keys: &[String], app_id: Option<&str>| -> Option<&ProductCatalogRow> {
        for key in keys {
            let matching: Vec<&ProductCatalogRow> = products
                .iter()
                .filter(|product| product.store_identifier == *key)
                .collect();
            if let Some(app_id) = app_id
                && let Some(hit) = matching.iter().find(|product| product.app_id == app_id)
            {
                return Some(*hit);
            }
            if let Some(hit) = matching.first() {
                return Some(*hit);
            }
        }
        None
    };
    let override_offering: Option<OfferingCatalogRow> = match &customer.offering_override_id {
        Some(id) => catalog_v2::offering(client, project_id, id).await?,
        None => None,
    };
    let active: Vec<_> = compute_entitlements(&state, &map)
        .into_iter()
        .filter(|entitlement| is_active(entitlement, now))
        .collect();
    let ent_row = |lookup_key: &str| -> Option<&EntitlementCatalogRow> {
        entitlement_rows
            .iter()
            .find(|row| row.lookup_key == lookup_key)
    };
    let last_txn = transactions
        .iter()
        .filter(|transaction| transaction.country_code.is_some())
        .max_by(|a, b| {
            a.purchased_at
                .cmp(&b.purchased_at)
                .then_with(|| a.id.cmp(&b.id))
        });
    let revenue = |sandbox: bool| -> f64 {
        round2(
            transactions
                .iter()
                .filter(|transaction| transaction.is_sandbox == sandbox)
                .map(|transaction| transaction.revenue_usd)
                .sum(),
        )
    };
    let country = last_txn
        .and_then(|transaction| transaction.country_code.clone())
        .or_else(|| customer.last_seen_country.clone())
        .map(|country| country.to_uppercase());
    let mut stores: BTreeSet<String> = BTreeSet::new();
    for subscription in &subscriptions {
        stores.insert(subscription.store.clone());
    }
    for purchase in &purchases {
        stores.insert(purchase.store.clone());
    }
    let current_offering = if let Some(offering) = &override_offering {
        json!({
            "id": offering.id,
            "lookup_key": offering.lookup_key,
            "display_name": offering.display_name,
            "source": "override",
        })
    } else {
        current_offering_for(client, project_id, customer, now).await?
    };
    let active_json: Vec<Value> = active
        .iter()
        .filter_map(|entitlement| {
            let row = ent_row(&entitlement.identifier)?;
            let promo = entitlement.product_identifier.starts_with("rc_promo_");
            Some(json!({
                "entitlement_id": row.id,
                "lookup_key": row.lookup_key,
                "display_name": row.display_name,
                "expires_at": ms(entitlement.expires_date),
                "source": if promo { "promotional" } else { "purchase" },
                "product_identifier": if promo { Value::Null } else { json!(entitlement.product_identifier) },
                "product_plan_identifier": if promo { Value::Null } else { json!(entitlement.product_plan_identifier) },
            }))
        })
        .collect();
    let granted: Vec<Value> = subscriptions
        .iter()
        .filter(|subscription| {
            subscription.store == "promotional"
                && subscription
                    .expires_date
                    .is_none_or(|expires| expires > now)
                && subscription.entitlement_identifier.is_some()
        })
        .filter_map(|subscription| {
            let row = ent_row(subscription.entitlement_identifier.as_deref()?)?;
            Some(json!({
                "entitlement_id": row.id,
                "lookup_key": row.lookup_key,
                "display_name": row.display_name,
                "granted_at": timestamp(subscription.purchase_date),
                "expires_at": ms(subscription.expires_date),
            }))
        })
        .collect();
    let subscriptions_json: Vec<Value> = subscriptions
        .iter()
        .map(|subscription| {
            let product_row = if subscription.store == "promotional" {
                None
            } else {
                product(
                    &product_keys_for(&ProductIdentity {
                        store: &subscription.store,
                        product_identifier: &subscription.product_identifier,
                        product_plan_identifier: subscription.product_plan_identifier.as_deref(),
                    }),
                    subscription.app_id.as_deref(),
                )
            };
            json!({
                "id": subscription.id,
                "product_identifier": subscription.product_identifier,
                "product_plan_identifier": subscription.product_plan_identifier,
                "product_display_name": product_row.map(|product| json!(product.display_name)).unwrap_or(Value::Null),
                "duration": product_row.map(|product| json!(product.duration)).unwrap_or(Value::Null),
                "period_type": subscription.period_type,
                "price": match (&subscription.price_amount, &subscription.price_currency) {
                    (Some(amount), Some(currency)) => json!({"amount": amount, "currency": currency}),
                    _ => Value::Null,
                },
                "price_in_usd": subscription.price_usd,
                "will_renew_product_identifier": subscription.auto_renew_product_id,
            })
        })
        .collect();
    let purchases_json: Vec<Value> = purchases
        .iter()
        .map(|purchase| {
            let product_row = product(
                std::slice::from_ref(&purchase.product_identifier),
                purchase.app_id.as_deref(),
            );
            json!({
                "id": purchase.id,
                "product_identifier": purchase.product_identifier,
                "product_display_name": product_row.map(|product| json!(product.display_name)).unwrap_or(Value::Null),
                "is_consumable": purchase.is_consumable,
                "price": match (&purchase.price_amount, &purchase.price_currency) {
                    (Some(amount), Some(currency)) => json!({"amount": amount, "currency": currency}),
                    _ => Value::Null,
                },
            })
        })
        .collect();
    let blocked = state
        .access
        .and_then(|access| access.blocked)
        .unwrap_or(false);
    Ok(json!({
        "object": "customer_summary",
        "id": requested_id,
        "original_app_user_id": customer.original_app_user_id,
        "aliases": aliases,
        "total_revenue_in_usd": revenue(false),
        "sandbox_revenue_in_usd": revenue(true),
        "country": country,
        "platform": customer.last_seen_platform,
        "stores": stores.into_iter().collect::<Vec<String>>(),
        "offering_override": override_offering.as_ref().map(|offering| json!({
            "id": offering.id,
            "lookup_key": offering.lookup_key,
            "display_name": offering.display_name,
        })),
        "current_offering": current_offering,
        "blocked": blocked,
        "active_entitlements": active_json,
        "granted_entitlements": granted,
        "subscriptions": subscriptions_json,
        "purchases": purchases_json,
    }))
}

// ---- The project catalog and the commission model -------------------------------------------

/// `loadCatalog`: the project's products, entitlements and their links, the offerings by lookup key,
/// and the commission model.
pub(crate) struct CatalogData {
    products: Vec<ProductCatalogRow>,
    entitlements: Vec<EntitlementCatalogRow>,
    /// `(entitlement_id, product_id)`.
    links: Vec<(String, String)>,
    /// lookup key → offering id.
    offerings: HashMap<String, String>,
    commission: CommissionModel,
}

impl CatalogData {
    pub(crate) async fn load(client: &fr_db::Client, project_id: &str) -> Result<Self, V2Error> {
        let products = catalog_v2::products(client, project_id, None).await?;
        let entitlements = catalog_v2::entitlements(client, project_id).await?;
        let ids: Vec<String> = entitlements
            .iter()
            .map(|entitlement| entitlement.id.clone())
            .collect();
        let links = catalog_v2::entitlement_products(client, project_id, &ids)
            .await?
            .into_iter()
            .map(|row| (row.entitlement_id, row.product.id))
            .collect();
        let offerings = catalog_v2::offerings(client, project_id)
            .await?
            .into_iter()
            .map(|offering| (offering.lookup_key, offering.id))
            .collect();
        let commission = CommissionModel::load(client, project_id).await?;
        Ok(Self {
            products,
            entitlements,
            links,
            offerings,
            commission,
        })
    }

    /// `findProduct`: the most specific key that exists wins, and an app match within it.
    fn find_product(
        &self,
        store_id: &str,
        plan: Option<&str>,
        app_id: Option<&str>,
        store: &str,
    ) -> Option<&ProductCatalogRow> {
        for key in product_keys_for(&ProductIdentity {
            store,
            product_identifier: store_id,
            product_plan_identifier: plan,
        }) {
            let matching: Vec<&ProductCatalogRow> = self
                .products
                .iter()
                .filter(|product| product.store_identifier == key)
                .collect();
            if let Some(app_id) = app_id
                && let Some(hit) = matching.iter().find(|product| product.app_id == app_id)
            {
                return Some(*hit);
            }
            if let Some(hit) = matching.first() {
                return Some(*hit);
            }
        }
        None
    }

    /// `productIdsFor`: every product the keys match.
    fn product_ids_for(&self, store_id: &str, plan: Option<&str>, store: &str) -> Vec<String> {
        let keys = product_keys_for(&ProductIdentity {
            store,
            product_identifier: store_id,
            product_plan_identifier: plan,
        });
        self.products
            .iter()
            .filter(|product| keys.contains(&product.store_identifier))
            .map(|product| product.id.clone())
            .collect()
    }

    /// `entitlementsFor`: the catalog entitlements a set of products unlocks, plus a promotional
    /// grant's own lookup key.
    fn entitlements_for<'a>(
        &'a self,
        product_ids: &[String],
        promo_lookup_key: Option<&str>,
    ) -> Vec<&'a EntitlementCatalogRow> {
        self.entitlements
            .iter()
            .filter(|entitlement| {
                (promo_lookup_key.is_some_and(|key| entitlement.lookup_key == key))
                    || self.links.iter().any(|(entitlement_id, product_id)| {
                        entitlement_id == &entitlement.id && product_ids.contains(product_id)
                    })
            })
            .collect()
    }

    /// `offeringId`: the offering's id for its lookup key, else the identifier itself when it is gone.
    fn offering_id(&self, identifier: Option<&str>) -> Option<String> {
        let identifier = identifier.filter(|value| !value.is_empty())?;
        Some(
            self.offerings
                .get(identifier)
                .cloned()
                .unwrap_or_else(|| identifier.to_owned()),
        )
    }
}

/// One `commissionModel` request: the project's program dates and its Google Play sales per app,
/// environment and year for the $1M tier.
pub(crate) struct CommissionModel {
    settings: CommissionSettings,
    /// `${appId}|${sandbox}|${year}` → running totals in purchase order.
    series: HashMap<String, Vec<SeriesPoint>>,
}

struct SeriesPoint {
    at: i64,
    id: String,
    before: f64,
    after: f64,
}

/// The fields `commissionModel.rate()` reads.
pub(crate) struct RateInput<'a> {
    pub(crate) store: &'a str,
    pub(crate) app_id: Option<&'a str>,
    pub(crate) at: i64,
    pub(crate) kind: &'a str,
    pub(crate) country: Option<&'a str>,
    pub(crate) first_seen: Option<i64>,
    /// The row's environment; the Google Play tier is per app, environment and year.
    pub(crate) is_sandbox: bool,
    /// The transaction id, when the rate is for a row of the series.
    pub(crate) id: Option<&'a str>,
}

impl CommissionModel {
    pub(crate) async fn load(client: &fr_db::Client, project_id: &str) -> Result<Self, V2Error> {
        let apps = fr_db::customers::apps_for_commission(client, project_id).await?;
        let mut settings = CommissionSettings::default();
        for app in apps {
            let raw = match app.app_type.as_str() {
                "app_store" | "mac_app_store" => app.credentials.get("small_business_program"),
                "amazon" => app.credentials.get("small_business_accelerator"),
                _ => None,
            };
            let Some(raw) = raw else {
                continue;
            };
            let periods = match raw {
                Value::Object(map) => {
                    if map.get("enrolled") == Some(&Value::Bool(false)) {
                        continue;
                    }
                    periods_from(map.get("periods").unwrap_or(&Value::Null))
                }
                other => periods_from(other),
            };
            if !periods.is_empty() {
                settings.programs.insert(app.id, periods);
            }
        }
        let mut series: HashMap<String, Vec<SeriesPoint>> = HashMap::new();
        let mut totals: HashMap<String, f64> = HashMap::new();
        for transaction in fr_db::customers::play_transactions(client, project_id).await? {
            let at = transaction.purchased_at.timestamp_millis();
            let year = transaction.purchased_at.year();
            let key = format!(
                "{}|{}|{}",
                transaction.app_id.as_deref().unwrap_or(""),
                transaction.is_sandbox,
                year
            );
            let before = totals.get(&key).copied().unwrap_or(0.0);
            let counts = matches!(
                transaction.kind.as_str(),
                "purchase" | "renewal" | "one_time"
            ) && transaction.revenue_usd > 0.0;
            let after = if counts {
                before + transaction.revenue_usd
            } else {
                before
            };
            series.entry(key.clone()).or_default().push(SeriesPoint {
                at,
                id: transaction.id,
                before,
                after,
            });
            totals.insert(key, after);
        }
        Ok(Self { settings, series })
    }

    /// `ytdBefore`: the app's Google Play sales in the transaction's year before it.
    fn ytd_before(&self, input: &RateInput<'_>, at: i64) -> f64 {
        let year = DateTime::from_timestamp_millis(at)
            .map(|date| date.year().to_string())
            .unwrap_or_else(|| "NaN".to_owned());
        let key = format!(
            "{}|{}|{}",
            input.app_id.unwrap_or(""),
            input.is_sandbox,
            year
        );
        let Some(list) = self.series.get(&key) else {
            return 0.0;
        };
        if list.is_empty() {
            return 0.0;
        }
        if let Some(id) = input.id
            && let Some(hit) = list.iter().find(|point| point.id == id)
        {
            return hit.before;
        }
        // The first point at or after `at`; the running total before it is the previous one's after.
        let mut low = 0;
        let mut high = list.len();
        while low < high {
            let mid = (low + high) >> 1;
            if list[mid].at < at {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        if low == 0 { 0.0 } else { list[low - 1].after }
    }

    /// `rate()`: the store commission for one transaction.
    pub(crate) fn rate(&self, input: &RateInput<'_>) -> f64 {
        let ytd = if input.store == "play_store" && input.kind == "one_time" {
            self.ytd_before(input, input.at)
        } else {
            0.0
        };
        commission_rate(
            &CommissionContext {
                store: input.store,
                app_id: input.app_id,
                at: input.at,
                kind: input.kind,
                country: input.country,
                first_seen: input.first_seen,
            },
            &self.settings,
            ytd,
        )
    }
}

// ---- CSV ------------------------------------------------------------------------------------

/// `CSV_HEAD` (`services/customer-lists.ts`).
const CSV_HEAD: &str = "app_user_id,email,subscription_status,auto_renewal_status,first_seen_at,\
last_seen_at,spent_in_usd,latest_product_id,latest_store,latest_purchase_at,country,platform\r\n";

/// `iso()`: an ISO date, or an empty cell for null.
fn iso_cell(value: Option<i64>) -> String {
    value
        .and_then(DateTime::from_timestamp_millis)
        .map(|date| date.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_default()
}

/// `csvCell`: a number stays a number, a text cell that would run as a spreadsheet formula gets a
/// leading apostrophe, and a cell with a comma, a quote or a newline is quoted.
pub(crate) fn csv_cell(value: &str) -> String {
    let numeric = {
        let digits = value.strip_prefix('-').unwrap_or(value);
        match digits.split_once('.') {
            None => !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()),
            Some((whole, fraction)) => {
                !whole.is_empty()
                    && whole.bytes().all(|b| b.is_ascii_digit())
                    && !fraction.is_empty()
                    && fraction.bytes().all(|b| b.is_ascii_digit())
            }
        }
    };
    if numeric {
        return value.to_owned();
    }
    let starts_like_formula = {
        let mut chars = value.chars().peekable();
        while let Some(c) = chars.peek() {
            if c.is_whitespace() || *c <= '\u{1f}' {
                chars.next();
            } else {
                break;
            }
        }
        matches!(
            chars.next(),
            Some('=')
                | Some('+')
                | Some('-')
                | Some('@')
                | Some('\u{ff1d}')
                | Some('\u{ff0b}')
                | Some('\u{ff0d}')
                | Some('\u{ff20}')
        )
    };
    let safe = if starts_like_formula {
        format!("'{value}")
    } else {
        value.to_owned()
    };
    if safe.contains(',') || safe.contains('"') || safe.contains('\n') || safe.contains('\r') {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

/// `toCsv`: the header and one line per row, with the `\r\n` line endings Excel expects.
fn csv(rows: &[CustomerListRow]) -> String {
    let mut out = String::from(CSV_HEAD);
    for row in rows {
        let cells = [
            row.id.clone(),
            row.email.clone().unwrap_or_default(),
            row.subscription_status.clone(),
            row.auto_renewal_status.clone().unwrap_or_default(),
            iso_cell(Some(row.first_seen_at)),
            iso_cell(Some(row.last_seen_at)),
            format!("{:.2}", row.spent_in_usd),
            row.latest_purchase
                .as_ref()
                .map(|purchase| purchase.product_id.clone())
                .unwrap_or_default(),
            row.latest_purchase
                .as_ref()
                .map(|purchase| purchase.store.clone())
                .unwrap_or_default(),
            iso_cell(
                row.latest_purchase
                    .as_ref()
                    .map(|purchase| purchase.purchased_at),
            ),
            row.country.clone().unwrap_or_default(),
            row.platform.clone().unwrap_or_default(),
        ];
        out.push_str(
            &cells
                .iter()
                .map(|cell| csv_cell(cell))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_cells_follow_the_typescript_rules() {
        assert_eq!(csv_cell("123"), "123");
        assert_eq!(csv_cell("-1.50"), "-1.50");
        assert_eq!(csv_cell("1.2.3"), "1.2.3");
        assert_eq!(csv_cell("abc"), "abc");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("a\"b"), "\"a\"\"b\"");
        assert_eq!(csv_cell("=SUM(A1)"), "'=SUM(A1)");
        assert_eq!(csv_cell(" @cmd"), "' @cmd");
        assert_eq!(csv_cell("＋wide"), "'＋wide");
        assert_eq!(csv_cell(""), "");
    }

    #[test]
    fn csv_has_the_header_and_crlf() {
        let rows = vec![CustomerListRow {
            id: "user_1".to_owned(),
            customer_uuid: "cus_1".to_owned(),
            email: Some("a@example.com".to_owned()),
            subscription_status: "active".to_owned(),
            auto_renewal_status: Some("on".to_owned()),
            first_seen_at: 1_767_225_600_000,
            last_seen_at: 1_767_225_600_000,
            spent_in_usd: 12.5,
            latest_purchase: None,
            country: Some("US".to_owned()),
            platform: Some("iOS".to_owned()),
        }];
        let out = csv(&rows);
        assert!(out.starts_with("app_user_id,email,subscription_status"));
        assert!(out.ends_with(
            "user_1,a@example.com,active,on,2026-01-01T00:00:00.000Z,2026-01-01T00:00:00.000Z,12.50,,,,US,iOS\r\n"
        ));
    }

    #[test]
    fn environment_param_matches_the_typescript() {
        let q = |value: Option<&str>| {
            value
                .map(|value| vec![("environment".to_owned(), value.to_owned())])
                .unwrap_or_default()
        };
        assert_eq!(environment_param(&q(None)).unwrap(), None);
        assert_eq!(environment_param(&q(Some(""))).unwrap(), None);
        assert_eq!(environment_param(&q(Some("sandbox"))).unwrap(), Some(true));
        assert_eq!(
            environment_param(&q(Some("production"))).unwrap(),
            Some(false)
        );
        assert!(environment_param(&q(Some("Sandbox"))).is_err());
    }

    #[test]
    fn list_query_validates_like_the_typescript() {
        let q = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect::<Vec<_>>()
        };
        let parsed = list_query(&q(&[("list", "active"), ("sort", "id")])).unwrap();
        assert_eq!(parsed.list, "active");
        assert_eq!(parsed.sort.as_deref(), Some("id"));
        assert_eq!(parsed.direction, "asc");
        assert!(parsed.filter_rules.is_none());
        assert!(list_query(&q(&[("sort", "name")])).is_err());
        assert!(list_query(&q(&[("direction", "up")])).is_err());
        // A name that is not a built-in list is a saved audience: the route resolves it (404 when
        // it does not exist), so parsing accepts it.
        assert_eq!(list_query(&q(&[("list", "aud_1")])).unwrap().list, "aud_1");
        assert!(list_query(&q(&[("rules", "{}")])).is_err());
        assert!(list_query(&q(&[("rules", "nope")])).is_err());
        // Empty groups select everyone: no condition scan.
        let empty = list_query(&q(&[("rules", r#"{"groups":[]}"#)])).unwrap();
        assert!(empty.filter_rules.is_none());
        let filtered = list_query(&q(&[(
            "rules",
            r#"{"groups":[{"conditions":[{"field":"country","operator":"is","value":"US"}]}]}"#,
        )]))
        .unwrap();
        assert_eq!(
            filtered.filter_rules,
            Some(Rules {
                groups: vec![fr_db::audiences::Group {
                    conditions: vec![fr_db::audiences::Condition {
                        field: "country".to_owned(),
                        operator: "is".to_owned(),
                        value: Some("US".to_owned()),
                        currency: None,
                    }],
                }],
            })
        );
    }

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap_or_else(|error| panic!("{value}: {error}"))
            .with_timezone(&Utc)
    }

    fn subscription(over: impl FnOnce(&mut SubscriptionRow)) -> SubscriptionRow {
        let mut row = SubscriptionRow {
            id: "sub_1".to_owned(),
            customer_id: "cus_1".to_owned(),
            app_id: Some("app_1".to_owned()),
            store_key: "key".to_owned(),
            product_identifier: "pro".to_owned(),
            product_plan_identifier: None,
            store: "app_store".to_owned(),
            is_sandbox: false,
            purchase_date: at("2026-08-01T00:00:00Z"),
            original_purchase_date: at("2026-01-01T00:00:00Z"),
            expires_date: Some(at("2026-10-01T00:00:00Z")),
            period_type: "normal".to_owned(),
            ownership_type: "PURCHASED".to_owned(),
            unsubscribe_detected_at: None,
            billing_issues_detected_at: None,
            grace_period_expires_date: None,
            refunded_at: None,
            auto_resume_date: None,
            store_transaction_id: Some("txn".to_owned()),
            original_transaction_id: Some("txn".to_owned()),
            price_amount: Some(9.99),
            price_currency: Some("USD".to_owned()),
            price_usd: Some(9.99),
            country_code: Some("US".to_owned()),
            entitlement_identifier: None,
            auto_renew_product_id: None,
            cancel_reason: None,
            price_increase_status: None,
            cancel_survey_reason: None,
            presented_offering_id: None,
            expired_event_at: None,
            offer_type: None,
            offer_id: None,
        };
        over(&mut row);
        row
    }

    #[test]
    fn subscription_status_covers_every_branch() {
        let now = at("2026-09-01T12:00:00Z");
        assert_eq!(
            subscription_status(&subscription(|_| {}), now),
            ("active", true, "will_renew")
        );
        assert_eq!(
            subscription_status(
                &subscription(|row| row.period_type = "trial".to_owned()),
                now
            ),
            ("trialing", true, "will_renew")
        );
        // Inside the grace period: access continues, payment is pending.
        assert_eq!(
            subscription_status(
                &subscription(|row| {
                    row.expires_date = Some(at("2026-08-30T00:00:00Z"));
                    row.grace_period_expires_date = Some(at("2026-09-05T00:00:00Z"));
                }),
                now
            ),
            ("in_grace_period", true, "will_renew")
        );
        // Billing retry: access ended and no EXPIRATION event was recorded.
        assert_eq!(
            subscription_status(
                &subscription(|row| {
                    row.expires_date = Some(at("2026-08-01T00:00:00Z"));
                    row.billing_issues_detected_at = Some(at("2026-08-02T00:00:00Z"));
                }),
                now
            ),
            ("in_billing_retry", false, "will_not_renew")
        );
        // The same row after the EXPIRATION event is simply expired.
        assert_eq!(
            subscription_status(
                &subscription(|row| {
                    row.expires_date = Some(at("2026-08-01T00:00:00Z"));
                    row.billing_issues_detected_at = Some(at("2026-08-02T00:00:00Z"));
                    row.expired_event_at = Some(at("2026-08-10T00:00:00Z"));
                }),
                now
            ),
            ("expired", false, "will_not_renew")
        );
        // A paused chain.
        assert_eq!(
            subscription_status(
                &subscription(|row| {
                    row.expires_date = Some(at("2026-08-01T00:00:00Z"));
                    row.auto_resume_date = Some(at("2026-11-01T00:00:00Z"));
                }),
                now
            ),
            ("paused", false, "will_pause")
        );
        // A product change at renewal.
        assert_eq!(
            subscription_status(
                &subscription(|row| {
                    row.auto_renew_product_id = Some("pro_annual".to_owned());
                }),
                now
            ),
            ("active", true, "will_change_product")
        );
        // Auto-renew turned off.
        assert_eq!(
            subscription_status(
                &subscription(|row| row.unsubscribe_detected_at = Some(at("2026-08-15T00:00:00Z"))),
                now
            ),
            ("active", true, "will_not_renew")
        );
        // A refund ends access at the refund time.
        assert_eq!(
            subscription_status(
                &subscription(|row| row.refunded_at = Some(at("2026-08-15T00:00:00Z"))),
                now
            ),
            ("expired", false, "will_not_renew")
        );
        // A lifetime promotional grant never expires but does not renew.
        assert_eq!(
            subscription_status(
                &subscription(|row| {
                    row.store = "promotional".to_owned();
                    row.expires_date = None;
                }),
                now
            ),
            ("active", true, "will_not_renew")
        );
    }

    #[test]
    fn access_ends_at_prefers_the_refund_then_the_later_of_expiry_and_grace() {
        assert_eq!(
            access_ends_at(&subscription(|row| {
                row.expires_date = Some(at("2026-09-02T00:00:00Z"));
                row.grace_period_expires_date = Some(at("2026-09-05T00:00:00Z"));
            })),
            Some(at("2026-09-05T00:00:00Z"))
        );
        assert_eq!(
            access_ends_at(&subscription(|row| {
                row.expires_date = Some(at("2026-09-10T00:00:00Z"));
                row.grace_period_expires_date = Some(at("2026-09-05T00:00:00Z"));
            })),
            Some(at("2026-09-10T00:00:00Z"))
        );
        assert_eq!(
            access_ends_at(&subscription(|row| {
                row.expires_date = Some(at("2026-09-10T00:00:00Z"));
                row.refunded_at = Some(at("2026-08-01T00:00:00Z"));
            })),
            Some(at("2026-08-01T00:00:00Z"))
        );
        assert_eq!(
            access_ends_at(&subscription(|row| {
                row.expires_date = None;
                row.grace_period_expires_date = Some(at("2026-09-05T00:00:00Z"));
            })),
            None
        );
    }

    #[test]
    fn monetary_splits_the_gross_like_split_gross() {
        let value = monetary(10.0, "app_store", Some(0.3), Some("US"));
        assert_eq!(value["currency"], json!("USD"));
        assert_eq!(value["gross"], json!(10.0));
        assert_eq!(value["commission"], json!(3.0));
        assert_eq!(value["proceeds"], json!(7.0));
    }
}
