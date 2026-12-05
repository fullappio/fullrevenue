//! API v2 third-party integrations: the catalogue, the partners (create, update, delete, test,
//! deliveries, retry and replay).
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/partner-integrations.ts` (`integrationShape`, `splitSettings`,
//!   `checkField`, `paired`, `checkComplete`, `deliveryShape`, every route);
//! - `packages/core/src/integrations/index.ts` (`INTEGRATIONS`): the 36 catalogue entries are a
//!   generated JSON snapshot (`integrations_catalog.json`, produced from the TypeScript with tsx and
//!   byte-for-byte the catalogue route's answer) so the catalogue, the forms and the save-time
//!   validation cannot drift from the dashboard's source;
//! - `apps/server/src/services/integrations/deliver.ts` (`integrationCurl`,
//!   `requeueIntegrationDelivery`);
//! - `apps/server/src/services/outbound.ts` (`outboundUrlProblem`, ported in [`outbound_problem`]);
//! - `apps/server/src/routes/v2/common.ts` (`paramError`, `listOf`, `paginate`, `allows`).
//!
//! Wire rules kept exactly:
//! - the catalogue is one page (`next_page: null`) in `INTEGRATIONS` order, each item `fields` as
//!   the dashboard draws them;
//! - a settings write is validated against the catalogue entry: an unknown key, a wrong type, an
//!   unknown select value, a bad token map and every partner cross-field check is a 400
//!   `parameter_error` on `settings.<key>`; secret fields never come back, only
//!   `{configured, hint}`;
//! - `event_types` are RevenueCat's lowercase names on the wire and upper case in the column, `[]`
//!   stores `null`; `environment: null` stores `"both"`; `app_id` must name an app of the project;
//! - `enabled: true` on an update clears the failure counters; `POST …/test` on a paused
//!   integration is a 422 on `enabled`;
//! - the test event is the purchase-shaped `TEST` payload the TypeScript builds (the integration's
//!   app, else the project's oldest non-Test-Store app, else its oldest app), and the answer is 201
//!   with the queued delivery;
//! - the delivery log pages on `(created_at, id)` descending with a cursor row; a Viewers' answer
//!   hides `request_body` and `response_body`; one delivery's drawer (with the cURL and every
//!   attempt) needs `read_write`; retry answers 409 `resource_locked_error` while a job run holds
//!   the lease.
//!
//! Known gaps versus the TypeScript (recorded in the block report): `deps.kick()` is not wired, so
//! a queued test/retry/replay goes out on the next worker tick; the delivery worker that builds
//! partner payloads (45 builders) is not ported, so deliveries stay `pending` until it is.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Utc};
use fr_db::integrations::{
    DeliveryFilter, IntegrationDeliveryRow, IntegrationRow, IntegrationUpdate, NewIntegration,
    NewTestEvent, QueuedDelivery,
};
use fr_secrets::SecretUpdate;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::v2::{
    self, V2Error, authorize, authorize_principal, database, first, list_of, page_limit, read_json,
    utf16_len, zod_issue, zod_type,
};

/// The routes this module owns (merged by `crate::router_with_state`).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/integrations/catalog",
            get(catalog),
        )
        .route(
            "/v2/projects/{project_id}/integrations/partners",
            get(list).post(create),
        )
        .route(
            "/v2/projects/{project_id}/integrations/partners/{integration_id}",
            get(detail).post(update).delete(delete),
        )
        .route(
            "/v2/projects/{project_id}/integrations/partners/{integration_id}/test",
            post(send_test),
        )
        .route(
            "/v2/projects/{project_id}/integrations/partners/{integration_id}/deliveries",
            get(deliveries),
        )
        .route(
            "/v2/projects/{project_id}/integrations/partners/{integration_id}/deliveries/{delivery_id}",
            get(delivery_detail),
        )
        .route(
            "/v2/projects/{project_id}/integrations/partners/{integration_id}/deliveries/{delivery_id}/retry",
            post(retry),
        )
        .route(
            "/v2/projects/{project_id}/integrations/partners/{integration_id}/actions/replay",
            post(replay),
        )
}

// ---- The catalogue snapshot -----------------------------------------------------------------

/// One catalogue entry, exactly the JSON the catalogue route answers.
#[derive(Debug, Clone, Deserialize)]
struct IntegrationType {
    #[serde(rename = "type")]
    kind: String,
    name: String,
    // The catalogue answer is the generated JSON (`raw`); the parsed `description` is kept so the
    // snapshot's shape is complete, and is not read by a route.
    #[serde(default)]
    #[allow(dead_code)]
    description: String,
    default_environment: Option<String>,
    fields: Vec<IntegrationField>,
    /// The raw entries, kept so the catalogue answer repeats the generated JSON as written.
    #[serde(skip)]
    raw: Value,
}

#[derive(Debug, Clone, Deserialize)]
struct IntegrationField {
    key: String,
    label: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    options: Vec<FieldOption>,
    #[serde(default)]
    when: Option<FieldWhen>,
    #[serde(default)]
    url: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct FieldOption {
    value: String,
}

#[derive(Debug, Clone, Deserialize)]
struct FieldWhen {
    key: String,
    value: String,
}

/// `INTEGRATIONS` in catalogue order. The snapshot is generated from the TypeScript, so a missing
/// or malformed entry fails loudly at the first request instead of answering a partial catalogue.
fn catalog_types() -> &'static [IntegrationType] {
    static TYPES: OnceLock<Vec<IntegrationType>> = OnceLock::new();
    TYPES.get_or_init(|| {
        let raw: Vec<Value> = serde_json::from_str(include_str!("integrations_catalog.json"))
            .expect("integrations_catalog.json is valid JSON");
        raw.into_iter()
            .map(|raw| {
                let mut entry: IntegrationType = serde_json::from_value(raw.clone())
                    .expect("integrations_catalog.json follows the TypeScript spec");
                entry.raw = raw;
                entry
            })
            .collect()
    })
}

fn integration_type(kind: &str) -> Option<&'static IntegrationType> {
    catalog_types().iter().find(|entry| entry.kind == kind)
}

/// `integrationSpec(kind)?.name`: the partner's display name.
pub(crate) fn partner_name(kind: &str) -> Option<&'static str> {
    integration_type(kind).map(|entry| entry.name.as_str())
}

/// The catalogue's kinds, in the enum message's order.
fn integration_kinds() -> Vec<&'static str> {
    catalog_types()
        .iter()
        .map(|entry| entry.kind.as_str())
        .collect()
}

/// RevenueCat's lowercase event names, then FullRevenue's extensions
/// (`ALL_WEBHOOK_EVENT_TYPES` in `routes/v2/integrations.ts`, in its order).
const ALL_WEBHOOK_EVENT_TYPES: [&str; 31] = [
    "initial_purchase",
    "renewal",
    "product_change",
    "cancellation",
    "billing_issue",
    "non_renewing_purchase",
    "uncancellation",
    "transfer",
    "subscription_paused",
    "expiration",
    "subscription_extended",
    "invoice_issuance",
    "temporary_entitlement_grant",
    "refund_reversed",
    "virtual_currency_transaction",
    "test",
    "experiment_enrollment",
    "purchase_redeemed",
    "subscriber_alias",
    "price_increase_consent_required",
    "price_increase_consent_approved",
    "funnel_viewed",
    "funnel_step_completed",
    "funnel_purchase",
    "paywall_impression",
    "paywall_close",
    "paywall_cancel",
    "paywall_exit_offer",
    "paywall_component_interacted",
    "paywall_purchase_initiated",
    "paywall_purchase_error",
];

/// `CONCEPTS` (`packages/core/src/integrations/common.ts`), the keys `event_names` accepts.
const CONCEPTS: [&str; 27] = [
    "initial_purchase",
    "trial_started",
    "trial_converted",
    "trial_cancelled",
    "renewal",
    "cancellation",
    "uncancellation",
    "non_subscription_purchase",
    "subscription_paused",
    "expiration",
    "billing_issue",
    "product_change",
    "transfer",
    "purchase_redeemed",
    "experiment_enrollment",
    "refund_reversed",
    "test",
    "funnel_viewed",
    "funnel_step_completed",
    "funnel_purchase",
    "paywall_impression",
    "paywall_close",
    "paywall_cancel",
    "paywall_exit_offer",
    "paywall_component_interacted",
    "paywall_purchase_initiated",
    "paywall_purchase_error",
];

const ENVIRONMENTS: [&str; 2] = ["production", "sandbox"];

// ---- Handlers -------------------------------------------------------------------------------

async fn catalog(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match catalog_answer(&state, &project_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn catalog_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read",
    )
    .await?;
    let items = catalog_types()
        .iter()
        .map(|entry| entry.raw.clone())
        .collect();
    Ok(list_of(uri, &[], items, None))
}

async fn list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn list_answer(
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
        "project_configuration:integrations:read",
    )
    .await?;
    let rows = fr_db::integrations::list(&client, project_id).await?;
    let kind = first(query, "type");
    let rows: Vec<IntegrationRow> = match kind {
        Some(kind) if !kind.is_empty() => rows.into_iter().filter(|row| row.kind == kind).collect(),
        _ => rows,
    };
    // `paginate`: sort by (created_at, id), find the cursor, slice one page. The load is already
    // sorted by those two columns, so the sort is stable for equal timestamps.
    let mut rows = rows;
    rows.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    let start = match first(query, "starting_after").filter(|value| !value.is_empty()) {
        None => 0,
        Some(cursor) => rows
            .iter()
            .position(|row| row.id == cursor)
            .map(|index| index + 1)
            .ok_or_else(|| {
                V2Error::param(
                    "starting_after does not match an object in this list.",
                    "starting_after",
                )
            })?,
    };
    let limit = page_limit(query);
    let end = (start + limit).min(rows.len());
    let page = &rows[start.min(rows.len())..end];
    let more = start + limit < rows.len();
    let next = if more {
        page.last().map(|row| row.id.clone())
    } else {
        None
    };
    let items = page.iter().map(integration_json).collect();
    Ok(list_of(uri, query, items, next))
}

async fn detail(
    State(state): State<AppState>,
    Path((project_id, integration_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match detail_answer(&state, &project_id, &integration_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn detail_answer(
    state: &AppState,
    project_id: &str,
    integration_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read",
    )
    .await?;
    let row = find(&client, project_id, integration_id).await?;
    Ok(integration_json(&row))
}

async fn create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match create_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn create_answer(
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
        "project_configuration:integrations:read_write",
    )
    .await?;
    let input = parse_create(&read_json(body)?)?;
    let spec = integration_type(&input.kind).ok_or_else(|| {
        zod_issue(
            "type",
            enum_message(&integration_kinds(), &Value::String(input.kind.clone())),
        )
    })?;
    check_app(
        &client,
        project_id,
        input.app_id.as_ref().and_then(|app| app.as_deref()),
    )
    .await?;
    let split = split_settings(spec, input.settings.as_ref())?;
    let settings: Map<String, Value> = split
        .plain
        .iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let key = state.store_secret_key().map_err(V2Error::internal)?;
    let merged =
        fr_secrets::merge_secrets(None, &split.secrets, key.as_ref()).map_err(V2Error::internal)?;
    check_complete(
        spec,
        &settings,
        &merged.values,
        state.edition() == crate::Edition::Cloud,
    )?;
    // `types()`: absent and `[]` store SQL NULL (every event); a list is upper case in the column.
    let event_types: Option<Vec<String>> = match input.event_types.as_ref() {
        None => None,
        Some(types) if types.is_empty() => None,
        Some(types) => Some(types.iter().map(|value| value.to_uppercase()).collect()),
    };
    let now = state.now();
    let id = fr_core::ids::new_id("intg_", 14, &crate::apps::random_bytes()?);
    let row = fr_db::integrations::insert(
        &client,
        &NewIntegration {
            id: &id,
            project_id,
            kind: &input.kind,
            name: input.name.as_deref().unwrap_or(&spec.name),
            enabled: input.enabled.unwrap_or(true),
            environment: match input.environment.as_ref() {
                None => default_environment(spec),
                Some(None) => "both",
                Some(Some(environment)) => environment,
            },
            app_id: input.app_id.as_ref().and_then(|app| app.as_deref()),
            event_types: event_types.as_deref(),
            settings: &Value::Object(settings),
            secrets: merged.sealed.as_deref(),
            secret_hints: &serde_json::to_value(&merged.hints).map_err(V2Error::internal)?,
            event_names: &Value::Object(clean_names(input.event_names.as_ref())),
            created_at: now,
            updated_at: now,
        },
    )
    .await?;
    Ok(integration_json(&row))
}

/// `spec.environment` is stored as is; the catalogue's `default_environment` is `null` for "both".
fn default_environment(spec: &IntegrationType) -> &'static str {
    match spec.default_environment.as_deref() {
        None => "both",
        Some("production") => "production",
        Some("sandbox") => "sandbox",
        Some(_) => "both",
    }
}

async fn update(
    State(state): State<AppState>,
    Path((project_id, integration_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match update_answer(&state, &project_id, &integration_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn update_answer(
    state: &AppState,
    project_id: &str,
    integration_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let current = find(&client, project_id, integration_id).await?;
    let input = parse_update(&read_json(body)?)?;
    let spec = integration_type(&current.kind)
        .ok_or_else(|| V2Error::internal(format!("unknown integration kind {}", current.kind)))?;
    // An explicit `app_id: null` clears it and needs no check, exactly like an absent one.
    check_app(
        &client,
        project_id,
        input.app_id.as_ref().and_then(|app| app.as_deref()),
    )
    .await?;
    let split = split_settings(spec, input.settings.as_ref())?;
    let mut settings: Map<String, Value> = match current.settings.as_object() {
        Some(settings) => settings.clone(),
        None => Map::new(),
    };
    for (key, value) in split.plain {
        if value.is_null() {
            settings.remove(&key);
        } else {
            settings.insert(key, value);
        }
    }
    let key = state.store_secret_key().map_err(V2Error::internal)?;
    let merged =
        fr_secrets::merge_secrets(current.secrets.as_deref(), &split.secrets, key.as_ref())
            .map_err(V2Error::internal)?;
    check_complete(
        spec,
        &settings,
        &merged.values,
        state.edition() == crate::Edition::Cloud,
    )?;
    let hints = serde_json::to_value(&merged.hints).map_err(V2Error::internal)?;
    let event_names = input
        .event_names
        .map(|names| Value::Object(clean_names(Some(&names))));
    // Absent leaves the filter alone, `[]` clears it (SQL NULL), a list is upper case in the column.
    let event_types: Option<Option<Vec<String>>> = input.event_types.as_ref().map(|types| {
        if types.is_empty() {
            None
        } else {
            Some(types.iter().map(|value| value.to_uppercase()).collect())
        }
    });
    let row = fr_db::integrations::update(
        &client,
        project_id,
        &current.id,
        &IntegrationUpdate {
            name: input.name.as_deref(),
            enabled: input.enabled,
            environment: input
                .environment
                .as_ref()
                .map(|environment| environment.as_deref().unwrap_or("both")),
            app_id: input.app_id.as_ref().map(|app| app.as_deref()),
            event_types: event_types.as_ref().map(|types| types.as_deref()),
            event_names: event_names.as_ref(),
            settings: &Value::Object(settings),
            secrets: merged.sealed.as_deref(),
            secret_hints: &hints,
            updated_at: state.now(),
        },
    )
    .await?
    .ok_or_else(|| V2Error::internal("the integration update matched no row"))?;
    Ok(integration_json(&row))
}

async fn delete(
    State(state): State<AppState>,
    Path((project_id, integration_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match delete_answer(&state, &project_id, &integration_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn delete_answer(
    state: &AppState,
    project_id: &str,
    integration_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let row = find(&client, project_id, integration_id).await?;
    fr_db::integrations::delete(&client, project_id, &row.id).await?;
    Ok(json!({
        "object": "integration",
        "id": row.id,
        "deleted_at": state.now().timestamp_millis(),
    }))
}

async fn send_test(
    State(state): State<AppState>,
    Path((project_id, integration_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match send_test_answer(&state, &project_id, &integration_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn send_test_answer(
    state: &AppState,
    project_id: &str,
    integration_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let row = find(&client, project_id, integration_id).await?;
    if !row.enabled {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            "This integration is turned off. Turn it on to send a test event.",
        )
        .with_param("enabled"));
    }
    let input = parse_test(&read_json(body)?)?;
    let now = state.now();
    let events = fr_db::setup::apps(&client, project_id).await?;
    let app = match row.app_id.as_deref() {
        Some(app_id) => events.iter().find(|app| app.id == app_id),
        None => events
            .iter()
            .find(|app| app.app_type != "test_store")
            .or_else(|| events.first()),
    };
    let environment = match input.environment.as_deref() {
        Some(environment) => environment.to_owned(),
        None => {
            if row.environment == "sandbox" {
                "sandbox".to_owned()
            } else {
                "production".to_owned()
            }
        }
    }
    .to_uppercase();
    let random = crate::apps::random_bytes()?;
    let uuid = uuid_v4(&random);
    let mut user = format!("$RCAnonymousID:{}", uuid.replace('-', ""));
    let mut original = user.clone();
    let mut aliases = vec![user.clone()];
    let mut customer_id: Option<String> = None;
    let mut subscriber_attributes: Map<String, Value> = Map::new();
    if let Some(app_user_id) = input.app_user_id.as_deref() {
        let customer = fr_db::models::find_customer(&client, project_id, app_user_id)
            .await?
            .ok_or_else(|| {
                V2Error::param(
                    "app_user_id does not match a customer in this project.",
                    "app_user_id",
                )
            })?;
        user = app_user_id.to_owned();
        original = customer.original_app_user_id.clone();
        aliases = fr_db::models::aliases_of(&client, &customer.id).await?;
        customer_id = Some(customer.id.clone());
        for attribute in fr_db::models::attributes_for(&client, &customer.id).await? {
            subscriber_attributes.insert(
                attribute.key,
                json!({ "value": attribute.value, "updated_at_ms": attribute.updated_at_ms }),
            );
        }
    }
    let id = uuid.to_uppercase();
    let app_id = app.map(|app| app.id.clone());
    let store = match app.map(|app| app.app_type.as_str()) {
        Some("test_store") | None => "app_store",
        Some(kind) => kind,
    }
    .to_uppercase();
    let event = json!({
        "id": id,
        "type": "TEST",
        "event_timestamp_ms": now.timestamp_millis(),
        "app_id": app_id,
        "app_user_id": user,
        "original_app_user_id": original,
        "aliases": aliases,
        "product_id": input.product_id.as_deref().unwrap_or("test_product"),
        "period_type": "NORMAL",
        "purchased_at_ms": now.timestamp_millis(),
        "expiration_at_ms": now.timestamp_millis() + 30 * 86_400_000,
        "environment": environment,
        "entitlement_id": null,
        "entitlement_ids": null,
        "presented_offering_id": null,
        "transaction_id": "test_transaction_id",
        "original_transaction_id": "test_original_transaction_id",
        "is_family_share": false,
        "country_code": "US",
        "currency": "USD",
        "price": 0,
        "price_in_purchased_currency": 0,
        "subscriber_attributes": Value::Object(subscriber_attributes),
        "store": store,
        "takehome_percentage": 1,
        "tax_percentage": 0,
        "commission_percentage": 0,
        "offer_code": null,
    });
    let payload = json!({ "api_version": "1.0", "event": event });
    fr_db::integrations::insert_test_event(
        &client,
        &NewTestEvent {
            id: &id,
            project_id,
            customer_id: customer_id.as_deref(),
            app_id: app_id.as_deref(),
            environment: &environment.to_lowercase(),
            payload: &payload,
            event_timestamp_ms: now.timestamp_millis(),
            created_at: now,
        },
    )
    .await?;
    let delivery_id = uuid_v4(&crate::apps::random_bytes()?);
    let queued =
        fr_db::integrations::insert_pending_delivery(&client, &delivery_id, &row.id, &id, now, now)
            .await?;
    Ok(queued_delivery_json(&queued))
}

async fn deliveries(
    State(state): State<AppState>,
    Path((project_id, integration_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match deliveries_answer(&state, &project_id, &integration_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn deliveries_answer(
    state: &AppState,
    project_id: &str,
    integration_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read",
    )
    .await?;
    let row = find(&client, project_id, integration_id).await?;
    let status = first(query, "status").filter(|status| !status.is_empty());
    if let Some(status) = status
        && !["pending", "delivered", "failed", "skipped", "held"].contains(&status)
    {
        return Err(V2Error::param(
            "status must be pending, delivered, failed, skipped or held.",
            "status",
        ));
    }
    let limit = page_limit(query);
    let after = match first(query, "starting_after").filter(|value| !value.is_empty()) {
        None => None,
        Some(cursor) => Some(
            fr_db::integrations::delivery_cursor(&client, &row.id, cursor)
                .await?
                .ok_or_else(|| {
                    V2Error::param(
                        "starting_after does not match a delivery of this integration.",
                        "starting_after",
                    )
                })?,
        ),
    };
    let rows = fr_db::integrations::deliveries(
        &client,
        &row.id,
        DeliveryFilter { status },
        after.as_ref(),
        limit,
    )
    .await?;
    let more = rows.len() > limit;
    let page = &rows[..rows.len().min(limit)];
    let full = v2::allows(&principal, "project_configuration:integrations:read_write");
    let items = page
        .iter()
        .map(|delivery| {
            let mut value = delivery_json(delivery);
            if !full {
                value["request_body"] = Value::Null;
                value["response_body"] = Value::Null;
            }
            value
        })
        .collect();
    let next = if more {
        page.last().map(|delivery| delivery.id.clone())
    } else {
        None
    };
    Ok(list_of(uri, query, items, next))
}

async fn delivery_detail(
    State(state): State<AppState>,
    Path((project_id, integration_id, delivery_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    match delivery_detail_answer(&state, &project_id, &integration_id, &delivery_id, &headers).await
    {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn delivery_detail_answer(
    state: &AppState,
    project_id: &str,
    integration_id: &str,
    delivery_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let row = find(&client, project_id, integration_id).await?;
    let delivery = fr_db::integrations::delivery(&client, &row.id, delivery_id)
        .await?
        .ok_or_else(|| v2::not_found("Integration delivery"))?;
    let mut value = delivery_json(&delivery);
    value["curl"] = json!(integration_curl(
        delivery.request.as_deref(),
        delivery.request_body.as_deref()
    ));
    value["attempt_log"] = attempt_log_json(&delivery.attempt_log);
    value["attempt_log_kept_days"] = json!(fr_db::webhook_delivery::ATTEMPT_LOG_DAYS);
    Ok(value)
}

async fn retry(
    State(state): State<AppState>,
    Path((project_id, integration_id, delivery_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    match retry_answer(&state, &project_id, &integration_id, &delivery_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn retry_answer(
    state: &AppState,
    project_id: &str,
    integration_id: &str,
    delivery_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let row = find(&client, project_id, integration_id).await?;
    let delivery = fr_db::integrations::delivery(&client, &row.id, delivery_id)
        .await?
        .ok_or_else(|| v2::not_found("Integration delivery"))?;
    if !fr_db::integrations::requeue(&client, &delivery.id, state.now()).await? {
        return Err(V2Error::locked(
            "This delivery is being sent right now. Try again in a minute.",
        ));
    }
    let fresh = fr_db::integrations::delivery_with_type(&client, &delivery.id)
        .await?
        .ok_or_else(|| V2Error::internal("the retried delivery disappeared"))?;
    Ok(delivery_json(&fresh))
}

async fn replay(
    State(state): State<AppState>,
    Path((project_id, integration_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match replay_answer(&state, &project_id, &integration_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn replay_answer(
    state: &AppState,
    project_id: &str,
    integration_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let row = find(&client, project_id, integration_id).await?;
    let input = parse_replay(&read_json(body)?)?;
    let statuses: Vec<&str> = match input.status.as_deref() {
        Some("skipped") => vec!["skipped"],
        Some("failed_and_skipped") => vec!["failed", "skipped"],
        _ => vec!["failed"],
    };
    let queued = fr_db::integrations::replay(
        &client,
        &row.id,
        &statuses,
        input.since.map(ms_to_datetime),
        input.until.map(ms_to_datetime),
        state.now(),
    )
    .await?;
    Ok(json!({
        "object": "integration_replay",
        "integration_id": row.id,
        "statuses": statuses,
        "queued": queued,
    }))
}

// ---- Library helpers ------------------------------------------------------------------------

async fn find(
    client: &fr_db::Client,
    project_id: &str,
    integration_id: &str,
) -> Result<IntegrationRow, V2Error> {
    fr_db::integrations::find(client, project_id, integration_id)
        .await?
        .ok_or_else(|| v2::not_found("Integration"))
}

/// `checkApp`: `app_id` names an app of the same project, or the write is a 400 on `app_id`.
async fn check_app(
    client: &fr_db::Client,
    project_id: &str,
    app_id: Option<&str>,
) -> Result<(), V2Error> {
    let Some(app_id) = app_id else {
        return Ok(());
    };
    if fr_db::webhooks::app(client, project_id, app_id)
        .await?
        .is_none()
    {
        return Err(V2Error::param(
            "app_id does not match an app in this project.",
            "app_id",
        ));
    }
    Ok(())
}

/// `integrationShape`.
pub(crate) fn integration_json(row: &IntegrationRow) -> Value {
    let spec = integration_type(&row.kind);
    let hints = row.secret_hints.as_object();
    let mut secrets = Map::new();
    if let Some(spec) = spec {
        for field in &spec.fields {
            if field.kind != "secret" {
                continue;
            }
            let configured = hints.is_some_and(|hints| hints.contains_key(&field.key));
            let hint = hints
                .and_then(|hints| hints.get(&field.key))
                .cloned()
                .unwrap_or(Value::Null);
            secrets.insert(
                field.key.clone(),
                json!({ "configured": configured, "hint": hint }),
            );
        }
    }
    let event_types: Vec<String> = row
        .event_types
        .as_ref()
        .map(|types| types.iter().map(|kind| kind.to_lowercase()).collect())
        .unwrap_or_default();
    json!({
        "object": "integration",
        "id": row.id,
        "project_id": row.project_id,
        "type": row.kind,
        "name": row.name,
        "enabled": row.enabled,
        "environment": if row.environment == "both" { Value::Null } else { json!(row.environment) },
        "app_id": row.app_id,
        "event_types": event_types,
        "settings": row.settings,
        "secrets": Value::Object(secrets),
        "event_names": row.event_names,
        "status": {
            "last_delivered_at": row.last_delivered_at.map(|at| at.timestamp_millis()),
            "last_error": row.last_error,
            "consecutive_failures": row.consecutive_failures,
            "failed_deliveries_in_row": row.failed_deliveries_in_row,
        },
        "created_at": row.created_at.timestamp_millis(),
        "updated_at": row.updated_at.map(|at| at.timestamp_millis()),
    })
}

/// `deliveryShape`: a delivery being sent is `pending` to the API and keeps its next attempt.
pub(crate) fn delivery_json(delivery: &IntegrationDeliveryRow) -> Value {
    let pending = delivery.status == "pending" || delivery.status == "sending";
    json!({
        "object": "integration_delivery",
        "id": delivery.id,
        "integration_id": delivery.integration_id,
        "event_id": delivery.event_id,
        "event_type": delivery.event_type,
        "status": if delivery.status == "sending" { "pending" } else { delivery.status.as_str() },
        "attempts": delivery.attempts,
        "sent_as": delivery.sent_as,
        "next_attempt_at": if pending { json!(delivery.next_attempt_at.timestamp_millis()) } else { Value::Null },
        "request": delivery.request,
        "request_body": delivery.request_body,
        "response_status": delivery.response_status,
        "response_ms": delivery.response_ms,
        "response_body": delivery.response_body,
        "last_error": delivery.last_error,
        "created_at": delivery.created_at.timestamp_millis(),
    })
}

/// The 201 answer of `POST …/test`: the queued delivery, before any attempt.
fn queued_delivery_json(delivery: &QueuedDelivery) -> Value {
    json!({
        "object": "integration_delivery",
        "id": delivery.id,
        "integration_id": delivery.integration_id,
        "event_id": delivery.event_id,
        "event_type": "TEST",
        "status": delivery.status,
        "attempts": delivery.attempts,
        "sent_as": Value::Null,
        "next_attempt_at": delivery.next_attempt_at.timestamp_millis(),
        "request": Value::Null,
        "request_body": Value::Null,
        "response_status": Value::Null,
        "response_ms": Value::Null,
        "response_body": Value::Null,
        "last_error": Value::Null,
        "created_at": delivery.created_at.timestamp_millis(),
    })
}

/// `integrationCurl`: a cURL of the last request, credentials left as a placeholder, or `null` when
/// there is nothing safe to repeat (a URL that is itself a secret is logged `[redacted]`).
fn integration_curl(request: Option<&str>, body: Option<&str>) -> Option<String> {
    const LOG_BODY: usize = 4000;
    let request = request?;
    let lines: Vec<&str> = request
        .split('\n')
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() != 1 {
        return None;
    }
    let mut parts = lines[0].split(' ');
    let (Some(method), Some(url), None) = (parts.next(), parts.next(), parts.next()) else {
        return None;
    };
    if method.is_empty() || !method.chars().all(|c| c.is_ascii_uppercase()) {
        return None;
    }
    if url.is_empty()
        || url.chars().any(char::is_whitespace)
        || !(url.starts_with("http://") || url.starts_with("https://"))
    {
        return None;
    }
    if body.is_some_and(|body| utf16_len(body) >= LOG_BODY) {
        return None;
    }
    let data = match body {
        Some(body) if method != "GET" && method != "HEAD" && !body.is_empty() => Some(body),
        _ => None,
    };
    let json = data.is_some_and(|data| serde_json::from_str::<Value>(data).is_ok());
    let mut headers: Vec<(String, String)> = Vec::new();
    if data.is_some() {
        headers.push((
            "Content-Type".to_owned(),
            if json {
                "application/json"
            } else {
                "application/x-www-form-urlencoded"
            }
            .to_owned(),
        ));
    }
    headers.push((
        "Authorization".to_owned(),
        "<partner credentials>".to_owned(),
    ));
    Some(crate::webhooks::curl_for(method, url, &headers, data))
}

/// `attempt_log.map(a => ({ attempted_at, response_status, response_ms, error, response_body,
/// request }))`: the keys always written, the stored members read as they are.
fn attempt_log_json(attempt_log: &Value) -> Value {
    let attempts = attempt_log.as_array().cloned().unwrap_or_default();
    Value::Array(
        attempts
            .iter()
            .map(|attempt| {
                json!({
                    "attempted_at": attempt.get("at").cloned().unwrap_or(Value::Null),
                    "response_status": attempt.get("status").cloned().unwrap_or(Value::Null),
                    "response_ms": attempt.get("ms").cloned().unwrap_or(Value::Null),
                    "error": attempt.get("error").cloned().unwrap_or(Value::Null),
                    "response_body": attempt.get("response_body").cloned().unwrap_or(Value::Null),
                    "request": attempt.get("request").cloned().unwrap_or(Value::Null),
                })
            })
            .collect(),
    )
}

fn ms_to_datetime(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms)
        .unwrap_or_else(|| DateTime::<Utc>::from_timestamp(0, 0).unwrap())
}

/// A v4 UUID from 16 of the random bytes (the version and variant nibbles set), like
/// `crypto.randomUUID()`.
fn uuid_v4(bytes: &[u8; 32]) -> String {
    let mut b = [0u8; 16];
    b.copy_from_slice(&bytes[..16]);
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

// ---- Request bodies --------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct CreateInput {
    kind: String,
    name: Option<String>,
    enabled: Option<bool>,
    /// `None` absent, `Some(None)` JSON null (`"both"` in the column), `Some(Some(v))` a value.
    environment: Option<Option<String>>,
    app_id: Option<Option<String>>,
    event_types: Option<Vec<String>>,
    settings: Option<Value>,
    event_names: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Default)]
struct UpdateInput {
    name: Option<String>,
    enabled: Option<bool>,
    environment: Option<Option<String>>,
    app_id: Option<Option<String>>,
    event_types: Option<Vec<String>>,
    settings: Option<Value>,
    event_names: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Default)]
struct TestInput {
    app_user_id: Option<String>,
    environment: Option<String>,
    product_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct ReplayInput {
    status: Option<String>,
    since: Option<i64>,
    until: Option<i64>,
}

const CREATE_KEYS: [&str; 8] = [
    "type",
    "name",
    "enabled",
    "environment",
    "app_id",
    "event_types",
    "settings",
    "event_names",
];
const UPDATE_KEYS: [&str; 7] = [
    "name",
    "enabled",
    "environment",
    "app_id",
    "event_types",
    "settings",
    "event_names",
];
const TEST_KEYS: [&str; 3] = ["app_user_id", "environment", "product_id"];
const REPLAY_KEYS: [&str; 3] = ["status", "since", "until"];

fn object_body(body: &Value) -> Result<&Map<String, Value>, V2Error> {
    body.as_object()
        .ok_or_else(|| zod_issue("", format!("Expected object, received {}", zod_type(body))))
}

/// Zod's `.strict()`: unknown keys are reported before any member is parsed.
fn strict_keys(object: &Map<String, Value>, known: &[&str]) -> Result<(), V2Error> {
    let extra: Vec<&str> = object
        .keys()
        .filter(|key| !known.contains(&key.as_str()))
        .map(String::as_str)
        .collect();
    if extra.is_empty() {
        return Ok(());
    }
    let listed = extra
        .iter()
        .map(|key| format!("'{key}'"))
        .collect::<Vec<_>>()
        .join(", ");
    Err(V2Error::new(
        StatusCode::BAD_REQUEST,
        "parameter_error",
        format!("Unrecognized key(s) in object: {listed}"),
    ))
}

fn parse_create(body: &Value) -> Result<CreateInput, V2Error> {
    let object = object_body(body)?;
    strict_keys(object, &CREATE_KEYS)?;
    let kinds = integration_kinds();
    let kind = match object.get("type") {
        None => return Err(zod_issue("type", "Required")),
        Some(Value::String(kind)) if kinds.contains(&kind.as_str()) => kind.clone(),
        Some(other) => return Err(zod_issue("type", enum_message(&kinds, other))),
    };
    let name = optional_name(object.get("name"))?;
    let enabled = optional_bool(object.get("enabled"), "enabled")?;
    let environment = optional_environment(object.get("environment"))?;
    let app_id = optional_app_id(object.get("app_id"))?;
    let event_types = optional_event_types(object.get("event_types"))?;
    let settings = optional_settings(object.get("settings"))?;
    let event_names = optional_event_names(object.get("event_names"))?;
    Ok(CreateInput {
        kind,
        name,
        enabled,
        environment,
        app_id,
        event_types,
        settings,
        event_names,
    })
}

fn parse_update(body: &Value) -> Result<UpdateInput, V2Error> {
    let object = object_body(body)?;
    strict_keys(object, &UPDATE_KEYS)?;
    Ok(UpdateInput {
        name: optional_name(object.get("name"))?,
        enabled: optional_bool(object.get("enabled"), "enabled")?,
        environment: optional_environment(object.get("environment"))?,
        app_id: optional_app_id(object.get("app_id"))?,
        event_types: optional_event_types(object.get("event_types"))?,
        settings: optional_settings(object.get("settings"))?,
        event_names: optional_event_names(object.get("event_names"))?,
    })
}

fn parse_test(body: &Value) -> Result<TestInput, V2Error> {
    let object = object_body(body)?;
    strict_keys(object, &TEST_KEYS)?;
    Ok(TestInput {
        app_user_id: optional_bounded_string(object.get("app_user_id"), "app_user_id", 256)?,
        environment: optional_environment(object.get("environment"))?.flatten(),
        product_id: optional_bounded_string(object.get("product_id"), "product_id", 256)?,
    })
}

fn parse_replay(body: &Value) -> Result<ReplayInput, V2Error> {
    let object = object_body(body)?;
    strict_keys(object, &REPLAY_KEYS)?;
    let status = match object.get("status") {
        None => None,
        Some(Value::String(status))
            if ["failed", "skipped", "failed_and_skipped"].contains(&status.as_str()) =>
        {
            Some(status.clone())
        }
        Some(other) => {
            return Err(zod_issue(
                "status",
                enum_message(&["failed", "skipped", "failed_and_skipped"], other),
            ));
        }
    };
    let integer = |name: &str| -> Result<Option<i64>, V2Error> {
        match object.get(name) {
            None => Ok(None),
            Some(Value::Number(number)) => {
                if let Some(value) = number.as_i64() {
                    Ok(Some(value))
                } else if let Some(value) = number.as_f64()
                    && value.is_finite()
                    && value.fract() == 0.0
                {
                    Ok(Some(value as i64))
                } else {
                    Err(zod_issue(name, "Expected integer, received float"))
                }
            }
            Some(other) => Err(zod_issue(
                name,
                format!("Expected number, received {}", zod_type(other)),
            )),
        }
    };
    Ok(ReplayInput {
        status,
        since: integer("since")?,
        until: integer("until")?,
    })
}

fn optional_name(value: Option<&Value>) -> Result<Option<String>, V2Error> {
    let text = match value {
        None => return Ok(None),
        Some(Value::String(text)) => text,
        Some(other) => {
            return Err(zod_issue(
                "name",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    let trimmed = crate::webhooks_write::js_trim(text);
    let length = utf16_len(&trimmed);
    if length < 1 {
        return Err(zod_issue(
            "name",
            "String must contain at least 1 character(s)",
        ));
    }
    if length > 255 {
        return Err(zod_issue(
            "name",
            "String must contain at most 255 character(s)",
        ));
    }
    Ok(Some(trimmed))
}

fn optional_bool(value: Option<&Value>, name: &str) -> Result<Option<bool>, V2Error> {
    match value {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(other) => Err(zod_issue(
            name,
            format!("Expected boolean, received {}", zod_type(other)),
        )),
    }
}

/// `z.enum(["production", "sandbox"]).nullable().optional()`: absent, null and a value are three
/// different writes on an update, and a null create stores `"both"`.
fn optional_environment(value: Option<&Value>) -> Result<Option<Option<String>>, V2Error> {
    match value {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) if ENVIRONMENTS.contains(&text.as_str()) => {
            Ok(Some(Some(text.clone())))
        }
        Some(other) => Err(zod_issue("environment", enum_message(&ENVIRONMENTS, other))),
    }
}

fn optional_app_id(value: Option<&Value>) -> Result<Option<Option<String>>, V2Error> {
    let text = match value {
        None => return Ok(None),
        Some(Value::Null) => return Ok(Some(None)),
        Some(Value::String(text)) => text,
        Some(other) => {
            return Err(zod_issue(
                "app_id",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    if utf16_len(text) < 1 {
        return Err(zod_issue(
            "app_id",
            "String must contain at least 1 character(s)",
        ));
    }
    Ok(Some(Some(text.clone())))
}

fn optional_event_types(value: Option<&Value>) -> Result<Option<Vec<String>>, V2Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    let items = match value {
        Value::Array(items) => items,
        other => {
            return Err(zod_issue(
                "event_types",
                format!("Expected array, received {}", zod_type(other)),
            ));
        }
    };
    let mut types = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        match item {
            Value::String(text) if ALL_WEBHOOK_EVENT_TYPES.contains(&text.as_str()) => {
                types.push(text.clone());
            }
            other => {
                return Err(zod_issue(
                    &format!("event_types.{index}"),
                    enum_message(&ALL_WEBHOOK_EVENT_TYPES, other),
                ));
            }
        }
    }
    Ok(Some(types))
}

fn optional_settings(value: Option<&Value>) -> Result<Option<Value>, V2Error> {
    match value {
        None => Ok(None),
        Some(value @ Value::Object(_)) => Ok(Some(value.clone())),
        Some(other) => Err(zod_issue(
            "settings",
            format!("Expected object, received {}", zod_type(other)),
        )),
    }
}

fn optional_event_names(
    value: Option<&Value>,
) -> Result<Option<BTreeMap<String, String>>, V2Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    let object = match value {
        Value::Object(object) => object,
        other => {
            return Err(zod_issue(
                "event_names",
                format!("Expected object, received {}", zod_type(other)),
            ));
        }
    };
    let mut names = BTreeMap::new();
    for (step, name) in object {
        if !CONCEPTS.contains(&step.as_str()) {
            return Err(zod_issue(
                &format!("event_names.{step}"),
                enum_message(&CONCEPTS, &Value::String(step.clone())),
            ));
        }
        let name = match name {
            Value::String(name) => name,
            other => {
                return Err(zod_issue(
                    &format!("event_names.{step}"),
                    format!("Expected string, received {}", zod_type(other)),
                ));
            }
        };
        let trimmed = crate::webhooks_write::js_trim(name);
        if utf16_len(&trimmed) > 100 {
            return Err(zod_issue(
                &format!("event_names.{step}"),
                "String must contain at most 100 character(s)",
            ));
        }
        names.insert(step.clone(), trimmed);
    }
    Ok(Some(names))
}

/// `cleanNames`: an empty (or blank) override is dropped, so the default name applies.
fn clean_names(names: Option<&BTreeMap<String, String>>) -> Map<String, Value> {
    names
        .map(|names| {
            names
                .iter()
                .filter(|(_, value)| !value.trim().is_empty())
                .map(|(key, value)| (key.clone(), Value::String(value.clone())))
                .collect()
        })
        .unwrap_or_default()
}

/// `optionalBoundedString`: `z.string().min(1).max(max).optional()`.
fn optional_bounded_string(
    value: Option<&Value>,
    name: &str,
    max: usize,
) -> Result<Option<String>, V2Error> {
    let text = match value {
        None => return Ok(None),
        Some(Value::String(text)) => text,
        Some(other) => {
            return Err(zod_issue(
                name,
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    if text.is_empty() {
        return Err(zod_issue(
            name,
            "String must contain at least 1 character(s)",
        ));
    }
    if utf16_len(text) > max {
        return Err(zod_issue(
            name,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(Some(text.clone()))
}

/// A zod enum issue: the accepted values quoted and joined with ` | `, then the received one.
fn enum_message(values: &[&str], value: &Value) -> String {
    let expected = values
        .iter()
        .map(|value| format!("'{value}'"))
        .collect::<Vec<_>>()
        .join(" | ");
    match value {
        Value::String(text) => {
            format!("Invalid enum value. Expected {expected}, received '{text}'")
        }
        other => format!("Expected {expected}, received {}", zod_type(other)),
    }
}

// ---- Settings validation --------------------------------------------------------------------

/// `splitSettings`'s answer: the plain settings (nulls still present) and the secret writes.
#[derive(Debug, Clone, Default)]
struct SplitSettings {
    plain: BTreeMap<String, Value>,
    secrets: BTreeMap<String, SecretUpdate>,
}

/// `splitSettings`: every key must be a field of the catalogue entry, and each value is checked by
/// the field's type. A secret set to null or `""` is removed.
fn split_settings(spec: &IntegrationType, input: Option<&Value>) -> Result<SplitSettings, V2Error> {
    let Some(input) = input else {
        return Ok(SplitSettings::default());
    };
    let object = input.as_object().ok_or_else(|| {
        zod_issue(
            "settings",
            format!("Expected object, received {}", zod_type(input)),
        )
    })?;
    let mut split = SplitSettings::default();
    for (key, value) in object {
        let at = format!("settings.{key}");
        let Some(field) = spec.fields.iter().find(|field| field.key == *key) else {
            return Err(V2Error::param(
                format!("{at}: {} has no setting {key}.", spec.name),
                &at,
            ));
        };
        if field.kind == "secret" {
            match value {
                Value::Null => {
                    split.secrets.insert(key.clone(), SecretUpdate::Clear);
                }
                Value::String(secret) => {
                    if utf16_len(secret) > 20_000 {
                        return Err(V2Error::param(format!("{at}: is too long."), &at));
                    }
                    split
                        .secrets
                        .insert(key.clone(), SecretUpdate::Set(secret.trim().to_owned()));
                }
                _ => {
                    // The message does not name the received type, exactly like the TypeScript.
                    return Err(V2Error::param(
                        format!("{at}: must be a string or null."),
                        &at,
                    ));
                }
            }
            continue;
        }
        if value.is_null() || value.as_str() == Some("") {
            split.plain.insert(key.clone(), Value::Null);
            continue;
        }
        split
            .plain
            .insert(key.clone(), check_field(field, value, &at)?);
    }
    Ok(split)
}

fn check_field(field: &IntegrationField, value: &Value, at: &str) -> Result<Value, V2Error> {
    match field.kind.as_str() {
        "boolean" => match value {
            Value::Bool(value) => Ok(Value::Bool(*value)),
            _ => Err(V2Error::param(format!("{at}: must be true or false."), at)),
        },
        "select" => match value {
            Value::String(text) if field.options.iter().any(|option| option.value == *text) => {
                Ok(Value::String(text.clone()))
            }
            _ => {
                let options = field
                    .options
                    .iter()
                    .map(|option| option.value.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(V2Error::param(
                    format!("{at}: must be one of {options}."),
                    at,
                ))
            }
        },
        "tokens" => {
            let object = match value {
                Value::Object(object) => object,
                _ => {
                    return Err(V2Error::param(
                        format!("{at}: must map lifecycle steps to tokens."),
                        at,
                    ));
                }
            };
            let mut tokens = Map::new();
            for (step, token) in object {
                if !CONCEPTS.contains(&step.as_str()) {
                    let steps = CONCEPTS.join(", ");
                    return Err(V2Error::param(
                        format!("{at}.{step}: unknown step. Steps: {steps}."),
                        &format!("{at}.{step}"),
                    ));
                }
                if token.is_null() || token.as_str() == Some("") {
                    continue;
                }
                let token = match token {
                    Value::String(token) if utf16_len(token) <= 100 => token,
                    _ => {
                        return Err(V2Error::param(
                            format!("{at}.{step}: must be a token string."),
                            &format!("{at}.{step}"),
                        ));
                    }
                };
                tokens.insert(step.clone(), Value::String(token.trim().to_owned()));
            }
            Ok(Value::Object(tokens))
        }
        _ => match value {
            Value::String(text) if utf16_len(text) <= 2000 => {
                Ok(Value::String(text.trim().to_owned()))
            }
            _ => Err(V2Error::param(
                format!("{at}: must be a string of at most 2,000 characters."),
                at,
            )),
        },
    }
}

/// `fieldApplies`: a field with `when` applies only while the select it depends on has that value;
/// an unset select counts as its first option, which is what the form shows.
fn field_applies(
    spec: &IntegrationType,
    field: &IntegrationField,
    settings: &Map<String, Value>,
) -> bool {
    let Some(when) = &field.when else {
        return true;
    };
    let dependency = spec.fields.iter().find(|field| field.key == when.key);
    let value = settings
        .get(&when.key)
        .filter(|value| !value.is_null() && value.as_str() != Some(""));
    let value = match value {
        Some(value) => value.as_str().map(str::to_owned),
        None => dependency.and_then(|dependency| {
            dependency
                .options
                .first()
                .map(|option| option.value.clone())
        }),
    };
    value.as_deref() == Some(when.value.as_str())
}

/// `checkComplete`: required fields that apply, and every partner's cross-field rule.
fn check_complete(
    spec: &IntegrationType,
    settings: &Map<String, Value>,
    secrets: &fr_secrets::SecretMap,
    strict: bool,
) -> Result<(), V2Error> {
    for field in &spec.fields {
        if !field.required || !field_applies(spec, field, settings) {
            continue;
        }
        let has = if field.kind == "secret" {
            secrets.contains_key(&field.key)
        } else {
            settings
                .get(&field.key)
                .is_some_and(|value| !value.is_null() && value.as_str() != Some(""))
        };
        if !has {
            return Err(V2Error::param(
                format!(
                    "settings.{}: {} is required for {}.",
                    field.key, field.label, spec.name
                ),
                &format!("settings.{}", field.key),
            ));
        }
    }
    let secret = |key: &str| secrets.get(key).map(String::as_str).unwrap_or("");
    let setting = |key: &str| settings.get(key).and_then(Value::as_str).unwrap_or("");
    match spec.kind.as_str() {
        "slack" => {
            let url = secret("webhook_url");
            if !url.is_empty() {
                let problem = outbound_problem(url, strict).or_else(|| {
                    if strict
                        || url.to_ascii_lowercase().starts_with("https:")
                        || is_local_http(url)
                    {
                        None
                    } else {
                        Some("must be an https URL".to_owned())
                    }
                });
                if let Some(problem) = problem {
                    return Err(V2Error::param(
                        format!("settings.webhook_url: {problem}."),
                        "settings.webhook_url",
                    ));
                }
            }
        }
        "posthog" if setting("region") == "custom" => {
            let host = setting("host");
            let mut problem = if is_http_url(host) {
                outbound_problem(host, strict)
            } else {
                Some("enter your PostHog URL, such as https://posthog.example.com".to_owned())
            };
            if problem.is_none() && (host.contains('?') || host.contains('#')) {
                problem = Some("must be the PostHog address only, without ? or #".to_owned());
            }
            if let Some(problem) = problem {
                return Err(V2Error::param(
                    format!("settings.host: {problem}."),
                    "settings.host",
                ));
            }
        }
        "bigquery" if !secret("service_account_json").is_empty() => {
            let parsed: Option<Value> = serde_json::from_str(secret("service_account_json")).ok();
            let parsed = parsed.as_ref().and_then(Value::as_object);
            let valid = parsed
                .map(|object| {
                    object.get("client_email").is_some_and(Value::is_string)
                        && object.get("private_key").is_some_and(Value::is_string)
                })
                .unwrap_or(false);
            if !valid {
                return Err(V2Error::param(
                    "settings.service_account_json: paste the service account's JSON key (with client_email and private_key).",
                    "settings.service_account_json",
                ));
            }
            let has_project = !setting("project_id").is_empty()
                || parsed
                    .is_some_and(|object| object.get("project_id").is_some_and(Value::is_string));
            if !has_project {
                return Err(V2Error::param(
                    "settings.project_id: set the BigQuery project.",
                    "settings.project_id",
                ));
            }
        }
        "firebase"
            if !(has_pair(settings, secrets, "ios_firebase_app_id", "ios_api_secret")
                || has_pair(
                    settings,
                    secrets,
                    "android_firebase_app_id",
                    "android_api_secret",
                )) =>
        {
            return Err(V2Error::param(
                "settings: set a Firebase app ID and its API secret for iOS, Android or both.",
                "settings",
            ));
        }
        "appsflyer" => {
            paired(
                settings,
                secrets,
                "web_app_id",
                "web_s2s_token",
                "Web SDK ID",
                "Web S2S API token",
            )?;
            paired(
                settings,
                secrets,
                "web_pba_bundle_id",
                "web_pba_dev_key",
                "Web (PBA) bundle ID",
                "Web (PBA) dev key",
            )?;
            if setting("ios_app_id").is_empty()
                && setting("android_app_id").is_empty()
                && setting("web_app_id").is_empty()
                && setting("web_pba_bundle_id").is_empty()
            {
                return Err(V2Error::param(
                    "settings: set the AppsFlyer app ID for iOS, Android, the web, or several.",
                    "settings",
                ));
            }
        }
        "meta" => {
            if setting("api") == "app_events" {
                paired(
                    settings,
                    secrets,
                    "sandbox_app_id",
                    "sandbox_client_token",
                    "Sandbox app ID",
                    "Sandbox client token",
                )?;
            } else {
                paired(
                    settings,
                    secrets,
                    "sandbox_dataset_id",
                    "sandbox_access_token",
                    "Sandbox dataset ID",
                    "Sandbox access token",
                )?;
            }
        }
        "adjust"
            if setting("ios_app_token").is_empty() && setting("android_app_token").is_empty() =>
        {
            return Err(V2Error::param(
                "settings: set the Adjust app token for iOS, Android or both.",
                "settings",
            ));
        }
        _ => {}
    }
    // Fields the server will call (a Discord webhook, a Tag Manager server container, a partner's
    // webhook URL).
    for field in &spec.fields {
        if !field.url {
            continue;
        }
        let value = if field.kind == "secret" {
            secret(&field.key)
        } else {
            setting(&field.key)
        };
        if value.is_empty() {
            continue;
        }
        let problem = outbound_problem(value, strict).or_else(|| {
            if strict && !value.to_ascii_lowercase().starts_with("https:") {
                Some("must be an https URL".to_owned())
            } else {
                None
            }
        });
        if let Some(problem) = problem {
            return Err(V2Error::param(
                format!("settings.{}: {problem}.", field.key),
                &format!("settings.{}", field.key),
            ));
        }
    }
    if let Some((param, message)) = partner_validate(spec.kind.as_str(), settings, secrets) {
        return Err(V2Error::param(format!("{param}: {message}"), &param));
    }
    Ok(())
}

/// A plain setting and the secret that goes with it: both set or neither.
fn paired(
    settings: &Map<String, Value>,
    secrets: &fr_secrets::SecretMap,
    setting: &str,
    secret: &str,
    setting_label: &str,
    secret_label: &str,
) -> Result<(), V2Error> {
    let id = settings
        .get(setting)
        .is_some_and(|value| !value.is_null() && value.as_str() != Some(""));
    let has_secret = secrets.get(secret).is_some_and(|value| !value.is_empty());
    if id && !has_secret {
        return Err(V2Error::param(
            format!("settings.{secret}: {secret_label} is required with the {setting_label}."),
            &format!("settings.{secret}"),
        ));
    }
    if !id && has_secret {
        return Err(V2Error::param(
            format!("settings.{setting}: {setting_label} is required with the {secret_label}."),
            &format!("settings.{setting}"),
        ));
    }
    Ok(())
}

fn has_pair(
    settings: &Map<String, Value>,
    secrets: &fr_secrets::SecretMap,
    setting: &str,
    secret: &str,
) -> bool {
    settings
        .get(setting)
        .is_some_and(|value| !value.is_null() && value.as_str() != Some(""))
        && secrets.get(secret).is_some_and(|value| !value.is_empty())
}

/// Each partner's `validate` (`packages/core/src/integrations/*`).
fn partner_validate(
    kind: &str,
    settings: &Map<String, Value>,
    secrets: &fr_secrets::SecretMap,
) -> Option<(String, String)> {
    let setting = |key: &str| settings.get(key).and_then(Value::as_str).unwrap_or("");
    let secret = |key: &str| secrets.get(key).map(String::as_str).unwrap_or("");
    match kind {
        "airbridge" => {
            for key in ["app_name", "sandbox_app_name"] {
                let value = setting(key);
                if !value.is_empty() && !is_letters_digits_dashes(value) {
                    return Some((
                        format!("settings.{key}"),
                        "must be the Airbridge app name (letters, digits and dashes), not a URL."
                            .to_owned(),
                    ));
                }
            }
            None
        }
        "branch" => {
            if !secret("branch_key").is_empty() && !secret("branch_key").starts_with("key_live_") {
                return Some(("settings.branch_key".to_owned(), "use the live Branch key (key_live_…); the test key goes in Sandbox Branch key.".to_owned()));
            }
            if !secret("sandbox_branch_key").is_empty()
                && !secret("sandbox_branch_key").starts_with("key_test_")
            {
                return Some((
                    "settings.sandbox_branch_key".to_owned(),
                    "use the test Branch key (key_test_…).".to_owned(),
                ));
            }
            None
        }
        "google_tag_manager" => {
            let url = setting("server_container_url");
            if !url.is_empty() && (url.contains('?') || url.contains('#')) {
                return Some((
                    "settings.server_container_url".to_owned(),
                    "must be the container address only, without ? or #.".to_owned(),
                ));
            }
            for key in ["measurement_id", "sandbox_measurement_id"] {
                let value = setting(key);
                if !value.is_empty() && !is_ga4_measurement_id(value) {
                    return Some((
                        format!("settings.{key}"),
                        "must be a GA4 measurement ID, such as G-ABC123XYZ.".to_owned(),
                    ));
                }
            }
            None
        }
        "kochava"
            if setting("ios_app_guid").is_empty() && setting("android_app_guid").is_empty() =>
        {
            Some((
                "settings".to_owned(),
                "set the Kochava app GUID for iOS, Android or both.".to_owned(),
            ))
        }
        "airship" => pair(
            settings,
            secrets,
            "sandbox_app_key",
            "sandbox_token",
            "sandbox app key and sandbox token",
        ),
        "braze" => {
            let value = setting("rest_endpoint");
            if !value.is_empty() && !is_braze_endpoint(value) {
                return Some((
                    "settings.rest_endpoint".to_owned(),
                    "must be a Braze REST endpoint, such as https://rest.iad-01.braze.com or https://rest.fra-01.braze.eu.".to_owned(),
                ));
            }
            None
        }
        "clevertap" => pair(
            settings,
            secrets,
            "sandbox_account_id",
            "sandbox_passcode",
            "sandbox account ID and sandbox passcode",
        ),
        "customerio" => pair(
            settings,
            secrets,
            "sandbox_site_id",
            "sandbox_api_key",
            "sandbox site ID and sandbox API key",
        ),
        "discord" => {
            let value = secret("webhook_url");
            if !value.is_empty() && !is_discord_webhook(value) {
                return Some((
                    "settings.webhook_url".to_owned(),
                    "must be a Discord webhook URL, such as https://discord.com/api/webhooks/<id>/<token>.".to_owned(),
                ));
            }
            None
        }
        "onesignal" => {
            let value = setting("app_id");
            if !value.is_empty() && !is_uuid(value.trim()) {
                return Some((
                    "settings.app_id".to_owned(),
                    "must be your OneSignal App ID (a UUID).".to_owned(),
                ));
            }
            None
        }
        "statsig" => {
            if !secret("server_secret").is_empty()
                && !secret("server_secret").starts_with("secret-")
            {
                return Some((
                    "settings.server_secret".to_owned(),
                    "use the Server Secret Key, which starts with secret-. Client keys cannot log server events.".to_owned(),
                ));
            }
            None
        }
        "telemetrydeck" => {
            let value = setting("namespace");
            if !value.is_empty() && !is_namespace(value) {
                return Some((
                    "settings.namespace".to_owned(),
                    "use letters, digits, dots, dashes and underscores only.".to_owned(),
                ));
            }
            None
        }
        "tenjin" if secret("ios_sdk_key").is_empty() && secret("android_sdk_key").is_empty() => {
            Some((
                "settings".to_owned(),
                "set the Tenjin SDK key for iOS, Android or both.".to_owned(),
            ))
        }
        _ => {
            // The documented-webhook partners: the Authorization value must be one line.
            if secret("authorization").contains(['\r', '\n']) {
                return Some((
                    "settings.authorization".to_owned(),
                    "must be one line, without line breaks.".to_owned(),
                ));
            }
            None
        }
    }
}

/// `pair` in `partners-marketing.ts`: a sandbox setting and its secret only work together.
fn pair(
    settings: &Map<String, Value>,
    secrets: &fr_secrets::SecretMap,
    setting: &str,
    secret: &str,
    label: &str,
) -> Option<(String, String)> {
    let a = !settings
        .get(setting)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .is_empty();
    let b = secrets.get(secret).is_some_and(|value| !value.is_empty());
    if a == b {
        return None;
    }
    let param = if a {
        format!("settings.{secret}")
    } else {
        format!("settings.{setting}")
    };
    Some((param, format!("set both the {label}, or neither.")))
}

fn is_letters_digits_dashes(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn is_ga4_measurement_id(value: &str) -> bool {
    value.strip_prefix("G-").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    })
}

fn is_braze_endpoint(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("https://rest.") else {
        return false;
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let Some((site, domain)) = rest.split_once(".braze.") else {
        return false;
    };
    !site.is_empty()
        && site
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && (domain == "com" || domain == "eu")
}

fn is_discord_webhook(value: &str) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return false;
    }
    let host = url.host_str().unwrap_or("");
    let host_ok = matches!(
        host,
        "discord.com"
            | "discordapp.com"
            | "ptb.discord.com"
            | "canary.discord.com"
            | "ptb.discordapp.com"
            | "canary.discordapp.com"
    );
    let path = url.path();
    let rest = path.strip_prefix("/api").unwrap_or(path);
    let versioned = rest
        .strip_prefix("/v")
        .and_then(|rest| rest.split_once('/').map(|(_, rest)| format!("/{rest}")));
    let rest = versioned.as_deref().unwrap_or(rest);
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let Some(parts) = rest.strip_prefix("/webhooks/") else {
        return false;
    };
    let mut segments = parts.split('/');
    let (Some(id), Some(token), None) = (segments.next(), segments.next(), segments.next()) else {
        return false;
    };
    host_ok
        && !id.is_empty()
        && id.chars().all(|c| c.is_ascii_digit())
        && !token.is_empty()
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn is_uuid(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12].iter().zip(&parts).all(|(length, part)| {
            part.len() == *length && part.chars().all(|c| c.is_ascii_hexdigit())
        })
}

fn is_namespace(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn is_http_url(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"));
    rest.is_some_and(|rest| {
        rest.split(['/', '?', '#'])
            .next()
            .is_some_and(|host| !host.is_empty())
    })
}

fn is_local_http(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("http://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    host == "localhost"
        || host.starts_with("localhost:")
        || host.starts_with("127.0.0.1:")
        || host == "127.0.0.1"
}

/// `outboundUrlProblem` (`services/outbound.ts`): why the server must not call this URL.
pub(crate) fn outbound_problem(raw: &str, strict: bool) -> Option<String> {
    let Ok(url) = url::Url::parse(raw) else {
        return Some("is not a valid URL".to_owned());
    };
    let scheme = url.scheme();
    if scheme != "https" && scheme != "http" {
        return Some("must be an https URL".to_owned());
    }
    if strict && scheme != "https" {
        return Some("must be an https URL".to_owned());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Some("must not contain a user name or password".to_owned());
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let host = host.trim_end_matches('.').to_owned();
    if host.is_empty() {
        return Some("has no host".to_owned());
    }
    let kind = classify_host(&host);
    if kind == "never" || is_metadata_host(&host) {
        return Some("points at an address the server must not call".to_owned());
    }
    if strict {
        if kind == "private" {
            return Some("points at a private network address".to_owned());
        }
        let internal = host == "localhost"
            || [
                ".localhost",
                ".local",
                ".internal",
                ".lan",
                ".home",
                ".intranet",
                ".corp",
            ]
            .iter()
            .any(|suffix| host.ends_with(suffix))
            || (!host.contains('.') && !matches!(url.host(), Some(url::Host::Ipv6(_))));
        if internal {
            return Some("points at a private network address".to_owned());
        }
    }
    None
}

fn is_metadata_host(host: &str) -> bool {
    [
        "metadata.google.internal",
        "metadata",
        "metadata.goog",
        "instance-data",
        "instance-data.ec2.internal",
    ]
    .contains(&host)
}

/// `classifyV4`/`classifyV6`: "never" for addresses no integration may call, "private" for ones only
/// a self-hosted server may call.
fn classify_host(host: &str) -> &'static str {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Some(parts) = ipv4_parts(bare) {
        let a = parts[0];
        let b = parts[1];
        if a == 0 || a >= 224 {
            return "never";
        }
        if a == 169 && b == 254 {
            return "never";
        }
        if parts == [100, 100, 100, 200] {
            return "never";
        }
        if a == 127
            || a == 10
            || (a == 172 && (16..=31).contains(&b))
            || (a == 192 && b == 168)
            || (a == 100 && (64..=127).contains(&b))
        {
            return "private";
        }
        return "";
    }
    let lower = bare.to_ascii_lowercase();
    if let Some(mapped) = lower.strip_prefix("::ffff:") {
        if let Some(parts) = ipv4_parts(mapped) {
            return classify_v4(&parts);
        }
        let segments: Vec<&str> = mapped.split(':').collect();
        if segments.len() == 2
            && let (Ok(hi), Ok(lo)) = (
                u16::from_str_radix(segments[0], 16),
                u16::from_str_radix(segments[1], 16),
            )
        {
            return classify_v4(&[
                (hi >> 8) as u8,
                (hi & 255) as u8,
                (lo >> 8) as u8,
                (lo & 255) as u8,
            ]);
        }
        return "never";
    }
    if lower == "::" || lower.starts_with("ff") {
        return "never";
    }
    if lower.starts_with("fe8")
        || lower.starts_with("fe9")
        || lower.starts_with("fea")
        || lower.starts_with("feb")
        || lower.starts_with("fd00:ec2::")
    {
        return "never";
    }
    if lower == "::1" || lower.starts_with("fc") || lower.starts_with("fd") {
        return "private";
    }
    ""
}

fn ipv4_parts(host: &str) -> Option<[u8; 4]> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut out = [0u8; 4];
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() || part.len() > 3 || !part.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let value: u16 = part.parse().ok()?;
        if value > 255 {
            return None;
        }
        out[index] = value as u8;
    }
    Some(out)
}

fn classify_v4(parts: &[u8; 4]) -> &'static str {
    let a = parts[0];
    let b = parts[1];
    if a == 0 || a >= 224 || (a == 169 && b == 254) || *parts == [100, 100, 100, 200] {
        return "never";
    }
    if a == 127
        || a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 100 && (64..=127).contains(&b))
    {
        return "private";
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(kind: &str, key: &str, required: bool) -> IntegrationField {
        IntegrationField {
            key: key.to_owned(),
            label: key.to_owned(),
            kind: kind.to_owned(),
            required,
            options: Vec::new(),
            when: None,
            url: false,
        }
    }

    fn spec(kind: &str, fields: Vec<IntegrationField>) -> IntegrationType {
        IntegrationType {
            kind: kind.to_owned(),
            name: kind.to_owned(),
            description: String::new(),
            default_environment: Some("production".to_owned()),
            fields,
            raw: Value::Null,
        }
    }

    #[test]
    fn the_catalogue_snapshot_has_every_entry() {
        let kinds = integration_kinds();
        assert_eq!(kinds.len(), 36);
        assert_eq!(kinds[0], "slack");
        assert_eq!(kinds[35], "zendesk");
        assert!(integration_type("slack").is_some());
        assert!(integration_type("nope").is_none());
    }

    #[test]
    fn strict_keys_report_unknown_members_first() {
        let error = parse_create(&json!({ "type": "slack", "nope": 1 })).unwrap_err();
        assert_eq!(error.message, "Unrecognized key(s) in object: 'nope'");
        let error = parse_update(&json!({ "type": "slack" })).unwrap_err();
        assert_eq!(error.message, "Unrecognized key(s) in object: 'type'");
    }

    #[test]
    fn the_create_enum_lists_the_catalogue_in_order() {
        let error = parse_create(&json!({ "type": "nope" })).unwrap_err();
        assert!(
            error
                .message
                .starts_with("type: Invalid enum value. Expected 'slack' | 'segment'")
        );
        assert!(error.message.ends_with("received 'nope'"));
        let error = parse_create(&json!({})).unwrap_err();
        assert_eq!(error.message, "type: Required");
    }

    #[test]
    fn settings_writes_are_checked_against_the_catalogue_entry() {
        let spec = spec("slack", vec![field("secret", "webhook_url", true)]);
        let error = split_settings(&spec, Some(&json!({ "nope": "x" }))).unwrap_err();
        assert_eq!(error.message, "settings.nope: slack has no setting nope.");
        assert_eq!(error.param.as_deref(), Some("settings.nope"));
        let error = split_settings(&spec, Some(&json!({ "webhook_url": 3 }))).unwrap_err();
        assert_eq!(
            error.message,
            "settings.webhook_url: must be a string or null."
        );
        let long = "a".repeat(20_001);
        let error = split_settings(&spec, Some(&json!({ "webhook_url": long }))).unwrap_err();
        assert_eq!(error.message, "settings.webhook_url: is too long.");
        let split = split_settings(
            &spec,
            Some(&json!({ "webhook_url": " https://hooks.slack.com/x " })),
        )
        .unwrap();
        assert_eq!(
            split.secrets.get("webhook_url"),
            Some(&SecretUpdate::Set("https://hooks.slack.com/x".to_owned()))
        );
        let split = split_settings(&spec, Some(&json!({ "webhook_url": null }))).unwrap();
        assert_eq!(split.secrets.get("webhook_url"), Some(&SecretUpdate::Clear));
    }

    #[test]
    fn required_fields_follow_when_and_their_first_option_default() {
        let mut host = field("text", "host", true);
        host.when = Some(FieldWhen {
            key: "region".to_owned(),
            value: "custom".to_owned(),
        });
        let mut region = field("select", "region", false);
        region.options = vec![
            FieldOption {
                value: "us".to_owned(),
            },
            FieldOption {
                value: "custom".to_owned(),
            },
        ];
        let spec = spec("posthog", vec![region, host]);
        let settings = Map::new();
        // Unset select counts as its first option (`us`), so `host` does not apply.
        assert!(check_complete(&spec, &settings, &Default::default(), false).is_ok());
        let mut settings = Map::new();
        settings.insert("region".to_owned(), json!("custom"));
        let error = check_complete(&spec, &settings, &Default::default(), false).unwrap_err();
        assert_eq!(
            error.message,
            "settings.host: host is required for posthog."
        );
    }

    #[test]
    fn partner_checks_match_the_typescript_messages() {
        let mut settings = Map::new();
        settings.insert("app_id".to_owned(), json!("not-a-uuid"));
        let error = partner_validate("onesignal", &settings, &Default::default()).unwrap();
        assert_eq!(error.0, "settings.app_id");
        assert_eq!(error.1, "must be your OneSignal App ID (a UUID).");

        let mut settings = Map::new();
        settings.insert(
            "rest_endpoint".to_owned(),
            json!("https://rest.iad-01.braze.com"),
        );
        assert!(partner_validate("braze", &settings, &Default::default()).is_none());
        settings.insert("rest_endpoint".to_owned(), json!("https://braze.com"));
        assert!(partner_validate("braze", &settings, &Default::default()).is_some());

        let mut secrets = fr_secrets::SecretMap::new();
        secrets.insert("branch_key".to_owned(), "key_test_x".to_owned());
        let error = partner_validate("branch", &Map::new(), &secrets).unwrap();
        assert_eq!(error.0, "settings.branch_key");
        assert!(error.1.starts_with("use the live Branch key"));
    }

    #[test]
    fn a_pair_needs_both_halves() {
        let mut settings = Map::new();
        settings.insert("sandbox_app_key".to_owned(), json!("x"));
        let error = partner_validate("airship", &settings, &Default::default()).unwrap();
        assert_eq!(error.0, "settings.sandbox_token");
        assert_eq!(
            error.1,
            "set both the sandbox app key and sandbox token, or neither."
        );
    }

    #[test]
    fn outbound_urls_match_the_typescript_rules() {
        assert_eq!(
            outbound_problem("ftp://example.com", false).as_deref(),
            Some("must be an https URL")
        );
        assert_eq!(
            outbound_problem("http://example.com", true).as_deref(),
            Some("must be an https URL")
        );
        assert_eq!(outbound_problem("https://example.com", true), None);
        assert_eq!(
            outbound_problem("https://user:pass@example.com", false).as_deref(),
            Some("must not contain a user name or password")
        );
        assert_eq!(
            outbound_problem("http://169.254.169.254/latest", false).as_deref(),
            Some("points at an address the server must not call")
        );
        // On Cloud plain http is refused before the address is classified, exactly like the guard.
        assert_eq!(
            outbound_problem("http://127.0.0.1/x", true).as_deref(),
            Some("must be an https URL")
        );
        assert_eq!(
            outbound_problem("https://10.0.0.1/x", true).as_deref(),
            Some("points at a private network address")
        );
        assert_eq!(outbound_problem("http://127.0.0.1/x", false), None);
        assert_eq!(
            outbound_problem("https://localhost/x", true).as_deref(),
            Some("points at a private network address")
        );
        assert_eq!(
            outbound_problem("https://intranet/x", true).as_deref(),
            Some("points at a private network address")
        );
    }

    #[test]
    fn curl_repeats_only_a_single_http_line_and_a_short_body() {
        assert_eq!(integration_curl(None, None), None);
        // More than one line is a request that is not repeated.
        assert_eq!(
            integration_curl(Some("POST https://example.com/x\nX-Extra: 1"), Some("{}")),
            None
        );
        assert_eq!(
            "curl -X GET 'https://example.com/x' \\\n  -H 'Authorization: <partner credentials>'",
            integration_curl(Some("GET https://example.com/x"), None).unwrap()
        );
        let curl =
            integration_curl(Some("POST https://example.com/x"), Some(r#"{"a":1}"#)).unwrap();
        assert!(curl.starts_with("curl -X POST 'https://example.com/x'"));
        assert!(curl.contains("-H 'Content-Type: application/json'"));
        assert!(curl.contains("-H 'Authorization: <partner credentials>'"));
        assert!(curl.ends_with("--data-binary @- <<'BODY'\n{\"a\":1}\nBODY"));
    }

    #[test]
    fn a_sending_delivery_reads_as_pending_and_keeps_its_next_attempt() {
        let delivery = IntegrationDeliveryRow {
            id: "d".to_owned(),
            integration_id: "i".to_owned(),
            event_id: "e".to_owned(),
            event_type: "TEST".to_owned(),
            status: "sending".to_owned(),
            attempts: 1,
            sent_as: None,
            next_attempt_at: DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
            request: None,
            request_body: None,
            response_status: None,
            response_ms: None,
            response_body: None,
            last_error: None,
            attempt_log: json!([]),
            created_at: DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
        };
        let value = delivery_json(&delivery);
        assert_eq!(value["status"], json!("pending"));
        assert_eq!(value["next_attempt_at"], json!(1_800_000_000_000i64));
        let mut done = delivery.clone();
        done.status = "delivered".to_owned();
        assert_eq!(delivery_json(&done)["next_attempt_at"], Value::Null);
    }

    #[test]
    fn the_uuids_are_version_four() {
        let uuid = uuid_v4(&[0x11; 32]);
        assert_eq!(&uuid[14..15], "4");
        assert!(matches!(&uuid[19..20], "8" | "9" | "a" | "b"));
        assert_eq!(uuid.len(), 36);
    }
}
