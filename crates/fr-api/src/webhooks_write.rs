//! The API v2 webhook writes: create (the signing secret is returned once), update, delete, send a
//! `TEST` event and retry a delivery.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/integrations.ts` (`integrationRoutes`: `Create`, `Update`,
//!   `WEBHOOK_EVENT_TYPES`/`ALL_WEBHOOK_EVENT_TYPES`, `webhookShape`, `types()`, `checkApp`, the
//!   random id and the `whsec_` secret);
//! - `apps/server/src/routes/v2/setup.ts` (`POST …/integrations/webhooks/:id/test`);
//! - `apps/server/src/services/webhooks.ts` (`queueTestDelivery`, `retryDelivery`);
//! - `apps/server/src/routes/v2/extensions.ts` (`POST …/webhooks/:id/deliveries/:id/retry`);
//! - `apps/server/src/routes/v2/common.ts` (`body`, `readJson`, `V2Error`, `scope`) through
//!   [`crate::v2`].
//!
//! Wire rules kept exactly:
//! - the create answer is `webhookShape(row, true)`: `signing_secret` (48 random hex characters
//!   after `whsec_`) appears in that answer and never again; a read carries no secret;
//! - `event_types` are RevenueCat's lowercase names on the wire and upper case in the column, `[]`
//!   stores `null` (every event) and a read renders that as `[]`; `environment: null` stores
//!   `"both"`; `app_id` must name an app of the same project (a 400 `app_id` otherwise);
//! - a validation failure is the first zod issue: the parameter path and the message, in the
//!   `Create`/`Update` shape's order (name, url, authorization_header, environment, event_types,
//!   app_id, then enabled on an update);
//! - `enabled` is FullRevenue's pause switch: `false` stops deliveries without deleting anything,
//!   and a test event answers 422 `enabled` while paused; a retry of a delivery a job run is
//!   sending under a live lease answers 409 `resource_locked_error`, retryable;
//! - the test event is the purchase-shaped `TEST` payload `queueTestDelivery` builds (the oldest app
//!   of the project when the webhook names none), and the answer is 201 with the queued delivery;
//! - an update that names no member answers the TypeScript's Drizzle throw: the generic 500
//!   `server_error` (the dashboard always sends at least one member).
//!
//! Known gaps versus the TypeScript (recorded in the block report): `deps.kick()` is not wired, so a
//! queued test delivery or a retry is due but goes out on the next `webhook_delivery::run_delivery_tick`
//! (the Worker cron or the Node interval), not immediately after the request; the audit log
//! middleware is not ported either (it is a v2-wide gap).

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::v2::{self, V2Error, authorize, database, read_json, utf16_len, zod_issue, zod_type};
use crate::webhooks::{delivery_json, js_space, webhook_json};

/// The routes this module owns (merged by [`crate::router_with_state`]). `axum` merges a new
/// method into an existing path, so the reads stay in [`crate::webhooks`].
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/integrations/webhooks",
            post(create),
        )
        .route(
            "/v2/projects/{project_id}/integrations/webhooks/{webhook_integration_id}",
            post(update).delete(delete),
        )
        .route(
            "/v2/projects/{project_id}/integrations/webhooks/{webhook_integration_id}/test",
            post(send_test),
        )
        .route(
            "/v2/projects/{project_id}/webhooks/{webhook_id}/deliveries/{delivery_id}/retry",
            post(retry),
        )
}

/// `WEBHOOK_EVENT_TYPES` then `ALL_WEBHOOK_EVENT_TYPES` (`routes/v2/integrations.ts`), on the wire:
/// RevenueCat's lowercase names, in the TypeScript array's order (the zod enum's message lists them
/// in this order).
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
    // FullRevenue funnel events (prd/web-billing/PRD.md §5).
    "funnel_viewed",
    "funnel_step_completed",
    "funnel_purchase",
    // Paywall events from the SDKs (services/sdk-events.ts).
    "paywall_impression",
    "paywall_close",
    "paywall_cancel",
    "paywall_exit_offer",
    "paywall_component_interacted",
    "paywall_purchase_initiated",
    "paywall_purchase_error",
];

/// The environments `Create` accepts; `null` is `"both"` in the column.
const ENVIRONMENTS: [&str; 2] = ["production", "sandbox"];

/// `z.string().url()`: the WHATWG parser's answer for the forms a webhook URL can take. The URL is
/// stored as the caller wrote it (zod's `.url()` is a check, not a transform), so this is the
/// validation half of `new URL()`: tabs and newlines removed, C0/space trimmed, then the scheme, the
/// authority (host, port, userinfo) rules for special schemes and the opaque-path rule for the rest.
fn js_url_valid(value: &str) -> bool {
    // The URL constructor removes every ASCII tab or newline, then leading/trailing C0 or space.
    let cleaned: String = value
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let trimmed = cleaned.trim_matches(|c: char| c <= '\u{20}');

    let Some(colon) = trimmed.find(':') else {
        return false;
    };
    let scheme = &trimmed[..colon];
    let mut chars = scheme.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return false;
    }
    let rest = &trimmed[colon + 1..];
    match scheme.to_ascii_lowercase().as_str() {
        // `file:` accepts an empty path; the rest of the special schemes need a host.
        "http" | "https" | "ftp" | "ws" | "wss" => special_authority_valid(rest),
        _ => true,
    }
}

/// The special-scheme authority: any number of slashes/backslashes, then a non-empty host (and
/// optional userinfo and port) up to the path, query or fragment.
fn special_authority_valid(rest: &str) -> bool {
    let start = rest
        .char_indices()
        .find(|(_, c)| !matches!(c, '/' | '\\'))
        .map(|(index, _)| index)
        .unwrap_or(rest.len());
    let rest = &rest[start..];
    let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() {
        return false;
    }
    let host_port = match authority.rfind('@') {
        Some(index) => &authority[index + 1..],
        None => authority,
    };
    host_and_port_valid(host_port)
}

/// WHATWG's host state and port state: `[ipv6]` or name with an optional `:port`.
fn host_and_port_valid(host_port: &str) -> bool {
    if let Some(rest) = host_port.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return false;
        };
        if rest[..end].parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        let after = &rest[end + 1..];
        if after.is_empty() {
            return true;
        }
        return after
            .strip_prefix(':')
            .is_some_and(|port| port.is_empty() || port_valid(port));
    }
    let (host, port) = match host_port.rfind(':') {
        Some(index) => {
            let suffix = &host_port[index + 1..];
            if suffix.is_empty() || suffix.bytes().all(|byte| byte.is_ascii_digit()) {
                (&host_port[..index], Some(suffix))
            } else {
                // A ':' that is not a port stays in the host, where it is forbidden.
                (host_port, None)
            }
        }
        None => (host_port, None),
    };
    if let Some(port) = port
        && !port.is_empty()
        && !port_valid(port)
    {
        return false;
    }
    host_valid(host)
}

/// A port is empty or digits, and at most 65535 (`new URL("http://a:99999")` throws). Leading
/// zeros do not overflow, like the WHATWG port parser's running value.
fn port_valid(port: &str) -> bool {
    if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    let digits = port.trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    digits.parse::<u32>().is_ok_and(|value| value <= 65535)
}

/// Percent-decoded host against the forbidden host code points, and not empty.
fn host_valid(host: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    let bytes = host.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return false;
            }
            let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            else {
                return false;
            };
            decoded.push(high * 16 + low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    !decoded.iter().any(|byte| {
        matches!(
            byte,
            0x00..=0x20
                | b'#'
                | b'/'
                | b':'
                | b'<'
                | b'>'
                | b'?'
                | b'@'
                | b'['
                | b'\\'
                | b']'
                | b'^'
                | b'|'
                | 0x7f
        )
    })
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// `/^https?:\/\//i` on the string as written.
fn has_http_scheme(value: &str) -> bool {
    let bytes = value.as_bytes();
    let rest = if bytes.len() >= 5 && bytes[..5].eq_ignore_ascii_case(b"http:") {
        &bytes[5..]
    } else if bytes.len() >= 6 && bytes[..6].eq_ignore_ascii_case(b"https:") {
        &bytes[6..]
    } else {
        return false;
    };
    rest.starts_with(b"//")
}

// ---- `Create` and `Update` ------------------------------------------------------------------

/// `Create` after zod: the trimmed name, the URL as written, and the nullable members flattened
/// (`null` and absent are the same on create: both fall back to the column's default).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WebhookCreate {
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) authorization_header: Option<String>,
    pub(crate) environment: Option<String>,
    pub(crate) event_types: Option<Vec<String>>,
    pub(crate) app_id: Option<String>,
}

/// `Update = Create.partial().extend({ enabled })`: absent leaves a column alone, `null` clears a
/// nullable one (`environment: null` writes `"both"`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WebhookUpdateInput {
    pub(crate) name: Option<String>,
    pub(crate) url: Option<String>,
    pub(crate) authorization_header: Option<Option<String>>,
    pub(crate) environment: Option<Option<String>>,
    pub(crate) event_types: Option<Vec<String>>,
    pub(crate) app_id: Option<Option<String>>,
    pub(crate) enabled: Option<bool>,
}

/// `body(c, Create)` with zod's issue order and messages.
pub(crate) fn parse_create(body: &Value) -> Result<WebhookCreate, V2Error> {
    let object = object_body(body)?;
    // In the shape's order, so the first failing member is the one zod reports.
    let name = name_field(object.get("name"))?;
    let url = url_field(object.get("url"))?;
    let authorization_header = authorization_field(object.get("authorization_header"))?;
    let environment = environment_field(object.get("environment"))?;
    let event_types = match object.get("event_types") {
        None => None,
        Some(value) => Some(event_types_field(value)?),
    };
    let app_id = app_id_field(object.get("app_id"))?;
    Ok(WebhookCreate {
        name,
        url,
        authorization_header: authorization_header.flatten(),
        environment: environment.flatten(),
        event_types,
        app_id: app_id.flatten(),
    })
}

/// `body(c, Update)`.
pub(crate) fn parse_update(body: &Value) -> Result<WebhookUpdateInput, V2Error> {
    let object = object_body(body)?;
    let name = match object.get("name") {
        None => None,
        Some(value) => Some(name_field(Some(value))?),
    };
    let url = match object.get("url") {
        None => None,
        Some(value) => Some(url_field(Some(value))?),
    };
    let authorization_header = authorization_field(object.get("authorization_header"))?;
    let environment = environment_field(object.get("environment"))?;
    let event_types = match object.get("event_types") {
        None => None,
        Some(value) => Some(event_types_field(value)?),
    };
    let app_id = app_id_field(object.get("app_id"))?;
    let enabled = match object.get("enabled") {
        None => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(other) => {
            return Err(zod_issue(
                "enabled",
                format!("Expected boolean, received {}", zod_type(other)),
            ));
        }
    };
    Ok(WebhookUpdateInput {
        name,
        url,
        authorization_header,
        environment,
        event_types,
        app_id,
        enabled,
    })
}

fn object_body(body: &Value) -> Result<&Map<String, Value>, V2Error> {
    body.as_object()
        .ok_or_else(|| zod_issue("", format!("Expected object, received {}", zod_type(body))))
}

/// `z.string().trim().min(1).max(255)`. `name` is the only required member.
fn name_field(value: Option<&Value>) -> Result<String, V2Error> {
    let text = match value {
        None => return Err(zod_issue("name", "Required")),
        Some(Value::String(text)) => text,
        Some(other) => {
            return Err(zod_issue(
                "name",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    let trimmed = js_trim(text);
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
    Ok(trimmed)
}

/// `z.string().url().refine(http(s)).refine(length <= 2048)`, in that order.
fn url_field(value: Option<&Value>) -> Result<String, V2Error> {
    let text = match value {
        None => return Err(zod_issue("url", "Required")),
        Some(Value::String(text)) => text,
        Some(other) => {
            return Err(zod_issue(
                "url",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    if !js_url_valid(text) {
        return Err(zod_issue("url", "Invalid url"));
    }
    if !has_http_scheme(text) {
        return Err(zod_issue("url", "must be an http(s) URL"));
    }
    if utf16_len(text) > 2048 {
        return Err(zod_issue("url", "is too long"));
    }
    Ok(text.clone())
}

/// `z.string().max(2048).nullable().optional()`: `None` absent, `Some(None)` JSON null.
fn authorization_field(value: Option<&Value>) -> Result<Option<Option<String>>, V2Error> {
    let text = match value {
        None => return Ok(None),
        Some(Value::Null) => return Ok(Some(None)),
        Some(Value::String(text)) => text,
        Some(other) => {
            return Err(zod_issue(
                "authorization_header",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    if utf16_len(text) > 2048 {
        return Err(zod_issue(
            "authorization_header",
            "String must contain at most 2048 character(s)",
        ));
    }
    Ok(Some(Some(text.clone())))
}

/// `z.enum(["production", "sandbox"]).nullable().optional()`.
fn environment_field(value: Option<&Value>) -> Result<Option<Option<String>>, V2Error> {
    match value {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) if ENVIRONMENTS.contains(&text.as_str()) => {
            Ok(Some(Some(text.clone())))
        }
        Some(other) => Err(zod_issue("environment", enum_message(&ENVIRONMENTS, other))),
    }
}

/// `z.array(z.enum(ALL_WEBHOOK_EVENT_TYPES))` for a value the body carries.
fn event_types_field(value: &Value) -> Result<Vec<String>, V2Error> {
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
    Ok(types)
}

/// `z.string().min(1).nullable().optional()`.
fn app_id_field(value: Option<&Value>) -> Result<Option<Option<String>>, V2Error> {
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

/// JavaScript's `String.prototype.trim`: the same set as `\s` (U+FEFF included).
pub(crate) fn js_trim(value: &str) -> String {
    value.trim_matches(|c: char| js_space(c)).to_owned()
}

// ---- Handlers -------------------------------------------------------------------------------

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
    let parsed = parse_create(&read_json(body)?)?;
    check_app(&client, project_id, parsed.app_id.as_deref()).await?;

    let random = crate::apps::random_bytes()?;
    let id = fr_core::ids::new_id("wh_", 16, &random);
    let secret = signing_secret(&random);
    let event_types = parsed.event_types.as_deref().and_then(stored_event_types);
    let row = fr_db::webhooks::insert(
        &client,
        &fr_db::webhooks::NewWebhook {
            id: &id,
            project_id,
            name: &parsed.name,
            url: &parsed.url,
            authorization_header: parsed.authorization_header.as_deref(),
            signing_secret: &secret,
            environment: parsed.environment.as_deref().unwrap_or("both"),
            app_id: parsed.app_id.as_deref(),
            event_types: event_types.as_deref(),
            created_at: v2::request_now(state),
        },
    )
    .await?;
    let mut answer = webhook_json(&row);
    answer["signing_secret"] = json!(secret);
    drop(client);
    Ok(answer)
}

async fn update(
    State(state): State<AppState>,
    Path((project_id, webhook_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match update_answer(&state, &project_id, &webhook_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn update_answer(
    state: &AppState,
    project_id: &str,
    webhook_id: &str,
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
    let existing = fr_db::webhooks::webhook(&client, project_id, webhook_id)
        .await?
        .ok_or_else(|| v2::not_found("Webhook integration"))?;
    let parsed = parse_update(&read_json(body)?)?;
    // `checkApp(w.projectId, b.app_id)`: only a named app is looked up (`null`/absent skip it).
    // It runs before the update, so an unknown app is a 400 even when no other member is named.
    check_app(
        &client,
        &existing.project_id,
        parsed.app_id.as_ref().and_then(|app| app.as_deref()),
    )
    .await?;
    // Drizzle's `.set({})` throws "No values to set", which `v2ErrorResponse` turns into this
    // generic 500. Reproduced so a client sees the TypeScript's answer; the dashboard always sends
    // at least one member (a pause sends `{enabled}`).
    let empty = parsed.name.is_none()
        && parsed.url.is_none()
        && parsed.authorization_header.is_none()
        && parsed.environment.is_none()
        && parsed.event_types.is_none()
        && parsed.app_id.is_none()
        && parsed.enabled.is_none();
    if empty {
        return Err(V2Error::internal(
            "the update names no member (Drizzle's .set({}) throws)",
        ));
    }

    let event_types = parsed.event_types.as_deref().map(stored_event_types);
    let update = fr_db::webhooks::WebhookUpdate {
        name: parsed.name.as_deref(),
        url: parsed.url.as_deref(),
        authorization_header: parsed
            .authorization_header
            .as_ref()
            .map(|header| header.as_deref()),
        environment: parsed
            .environment
            .as_ref()
            .map(|environment| environment.as_deref().unwrap_or("both")),
        app_id: parsed.app_id.as_ref().map(|app| app.as_deref()),
        event_types: event_types.as_ref().map(|types| types.as_deref()),
        enabled: parsed.enabled,
    };
    let row = fr_db::webhooks::update(&client, &existing.project_id, &existing.id, &update)
        .await?
        .ok_or_else(|| V2Error::internal("the webhook updated a moment ago is gone"))?;
    drop(client);
    Ok(webhook_json(&row))
}

async fn delete(
    State(state): State<AppState>,
    Path((project_id, webhook_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match delete_answer(&state, &project_id, &webhook_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn delete_answer(
    state: &AppState,
    project_id: &str,
    webhook_id: &str,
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
    let row = fr_db::webhooks::webhook(&client, project_id, webhook_id)
        .await?
        .ok_or_else(|| v2::not_found("Webhook integration"))?;
    // Pending deliveries go with it (the foreign key cascades).
    fr_db::webhooks::delete(&client, project_id, &row.id).await?;
    let now = v2::request_now(state);
    drop(client);
    Ok(json!({
        "object": "webhook_integration",
        "id": row.id,
        "deleted_at": now.timestamp_millis(),
    }))
}

async fn send_test(
    State(state): State<AppState>,
    Path((project_id, webhook_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match send_test_answer(&state, &project_id, &webhook_id, &headers).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn send_test_answer(
    state: &AppState,
    project_id: &str,
    webhook_id: &str,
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
    let hook = fr_db::webhooks::webhook(&client, project_id, webhook_id)
        .await?
        .ok_or_else(|| v2::not_found("Webhook integration"))?;
    if !hook.enabled {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            "Deliveries to this webhook are paused. Turn them on to send a test event.",
        )
        .with_param("enabled"));
    }

    let now = v2::request_now(state);
    let (event_id, queued) = queue_test_delivery(&client, &hook, now).await?;
    drop(client);
    Ok(json!({
        "object": "webhook_delivery",
        "id": queued.id,
        "webhook_integration_id": hook.id,
        "event_id": event_id,
        "event_type": "TEST",
        "status": queued.status,
        "attempts": queued.attempts,
        "next_attempt_at": queued.next_attempt_at.timestamp_millis(),
        "response_status": null,
        "response_ms": null,
        "last_error": null,
        "created_at": queued.created_at.timestamp_millis(),
    }))
}

/// `queueTestDelivery`: a purchase-shaped `TEST` event for the webhook, queued for the delivery
/// job. The "Send test" button and the alert tick's probe of a failing webhook both use it.
pub(crate) async fn queue_test_delivery(
    client: &fr_db::Client,
    hook: &fr_db::webhooks::WebhookRow,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(String, fr_db::webhooks::QueuedDelivery), V2Error> {
    // `queueTestDelivery`: the app the webhook names, else the project's oldest; a named app that
    // was deleted leaves the event without one and the store as App Store.
    let app = match hook.app_id.as_deref() {
        Some(app_id) => fr_db::webhooks::app(client, &hook.project_id, app_id).await?,
        None => fr_db::webhooks::first_app(client, &hook.project_id).await?,
    };
    let event_id = random_uuid()?.to_uppercase();
    let user = format!(
        "{}{}",
        fr_core::ids::ANON_PREFIX,
        random_uuid()?.replace('-', "")
    );
    let environment = if hook.environment == "production" {
        "PRODUCTION"
    } else {
        "SANDBOX"
    };
    let store = app
        .as_ref()
        .map(|app| app.app_type.to_uppercase())
        .unwrap_or_else(|| "APP_STORE".to_owned());
    let event = test_event(&event_id, now, app.as_ref(), &user, environment, &store);
    let payload = json!({ "api_version": "1.0", "event": event });
    let environment_column = environment.to_lowercase();
    fr_db::webhooks::insert_test_event(
        client,
        &fr_db::webhooks::NewTestEvent {
            id: &event_id,
            project_id: &hook.project_id,
            app_id: app.as_ref().map(|app| app.id.as_str()),
            environment: &environment_column,
            payload: &payload,
            event_timestamp_ms: now.timestamp_millis(),
        },
    )
    .await?;
    let delivery_id = random_uuid()?;
    let queued = fr_db::webhooks::insert_pending_delivery(
        client,
        &fr_db::webhooks::NewDelivery {
            id: &delivery_id,
            webhook_id: &hook.id,
            event_id: &event_id,
            next_attempt_at: now,
            created_at: now,
        },
    )
    .await?;
    Ok((event_id, queued))
}

async fn retry(
    State(state): State<AppState>,
    Path((project_id, webhook_id, delivery_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    match retry_answer(&state, &project_id, &webhook_id, &delivery_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn retry_answer(
    state: &AppState,
    project_id: &str,
    webhook_id: &str,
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
    let hook = fr_db::webhooks::webhook(&client, project_id, webhook_id)
        .await?
        .ok_or_else(|| v2::not_found("Webhook integration"))?;
    let delivery = fr_db::webhooks::delivery(&client, &hook.id, delivery_id)
        .await?
        .ok_or_else(|| v2::not_found("Webhook delivery"))?;
    if !fr_db::webhooks::retry(&client, &delivery.id, v2::request_now(state)).await? {
        return Err(V2Error::locked(
            "This delivery is being sent right now. Try again in a minute.",
        ));
    }
    let row = fr_db::webhooks::delivery(&client, &hook.id, &delivery.id)
        .await?
        .ok_or_else(|| V2Error::internal("the delivery retried a moment ago is gone"))?;
    drop(client);
    Ok(delivery_json(&row))
}

/// `checkApp`: an `app_id` must name an app of the same project.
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

/// `types(t)`: `undefined` when absent, `null` for an empty list, upper case otherwise.
fn stored_event_types(types: &[String]) -> Option<Vec<String>> {
    if types.is_empty() {
        return None;
    }
    Some(
        types
            .iter()
            .map(|event_type| event_type.to_ascii_uppercase())
            .collect(),
    )
}

/// `secret()`: `whsec_` and 24 random bytes as hex (48 characters).
fn signing_secret(random: &[u8; 32]) -> String {
    let hex: String = random[..24]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("whsec_{hex}")
}

/// `crypto.randomUUID()`: a version 4 UUID, lower case.
fn random_uuid() -> Result<String, V2Error> {
    let random = crate::apps::random_bytes()?;
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&random[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// The purchase-shaped `TEST` event `queueTestDelivery` builds.
fn test_event(
    event_id: &str,
    now: chrono::DateTime<chrono::Utc>,
    app: Option<&fr_db::webhooks::AppRef>,
    user: &str,
    environment: &str,
    store: &str,
) -> Value {
    let at = now.timestamp_millis();
    json!({
        "id": event_id,
        "type": "TEST",
        "event_timestamp_ms": at,
        "app_id": app.map(|app| app.id.as_str()),
        "app_user_id": user,
        "original_app_user_id": user,
        "aliases": [user],
        "product_id": "test_product",
        "period_type": "NORMAL",
        "purchased_at_ms": at,
        "expiration_at_ms": at + 30 * 86_400_000,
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
        "subscriber_attributes": {},
        "store": store,
        "takehome_percentage": 1,
        "tax_percentage": 0,
        "commission_percentage": 0,
        "offer_code": null,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;

    fn issue(body: Value) -> (StatusCode, String, Option<String>) {
        let error = parse_create(&body).expect_err("invalid body");
        (error.status, error.message, error.param)
    }

    fn update_issue(body: Value) -> (StatusCode, String, Option<String>) {
        let error = parse_update(&body).expect_err("invalid body");
        (error.status, error.message, error.param)
    }

    #[test]
    fn create_defaults_match_the_typescript() {
        let parsed = parse_create(&json!({"name": " Hook ", "url": "https://example.com/a"}))
            .expect("valid");
        assert_eq!(parsed.name, "Hook");
        assert_eq!(parsed.url, "https://example.com/a");
        assert_eq!(parsed.authorization_header, None);
        assert_eq!(parsed.environment, None);
        assert_eq!(parsed.event_types, None);
        assert_eq!(parsed.app_id, None);
        // `null` and absent are the same on create.
        let parsed = parse_create(&json!({
            "name": "Hook", "url": "http://localhost:8080/h", "authorization_header": null,
            "environment": null, "app_id": null, "event_types": ["initial_purchase", "test"],
        }))
        .expect("valid");
        assert_eq!(parsed.authorization_header, None);
        assert_eq!(parsed.environment, None);
        assert_eq!(parsed.app_id, None);
        assert_eq!(
            parsed.event_types,
            Some(vec!["initial_purchase".to_owned(), "test".to_owned()])
        );
        // Unknown members are stripped, not rejected.
        assert!(parse_create(&json!({"name": "H", "url": "https://a", "extra": true})).is_ok());
    }

    #[test]
    fn validation_messages_match_zod_in_shape_order() {
        assert_eq!(
            issue(json!([])),
            (
                StatusCode::BAD_REQUEST,
                "Expected object, received array".to_owned(),
                None
            )
        );
        assert_eq!(
            issue(json!({})),
            (
                StatusCode::BAD_REQUEST,
                "name: Required".to_owned(),
                Some("name".to_owned())
            )
        );
        assert_eq!(issue(json!({"name": "x"})).1, "url: Required");
        assert_eq!(
            issue(json!({"name": "x", "url": "nope"})).1,
            "url: Invalid url"
        );
        assert_eq!(
            issue(json!({"name": "x", "url": "ftp://example.com"})).1,
            "url: must be an http(s) URL"
        );
        let long = format!("https://example.com/{}", "a".repeat(2048));
        assert_eq!(
            issue(json!({"name": "x", "url": long})).1,
            "url: is too long"
        );
        // Exactly 2048 characters is accepted.
        let edge = format!("https://example.com/{}", "a".repeat(2048 - 20));
        assert_eq!(edge.len(), 2048);
        assert!(parse_create(&json!({"name": "x", "url": edge})).is_ok());
        // The shape's order decides which member is reported first.
        assert_eq!(
            issue(json!({"name": "", "url": "nope"})).1,
            "name: String must contain at least 1 character(s)"
        );
        assert_eq!(
            issue(json!({"name": "  ", "url": "https://a"})).1,
            "name: String must contain at least 1 character(s)"
        );
        assert_eq!(
            issue(json!({"name": "x".repeat(256), "url": "https://a"})).1,
            "name: String must contain at most 255 character(s)"
        );
        assert_eq!(
            issue(json!({"name": "x", "url": "https://a", "environment": "prod"})).1,
            "environment: Invalid enum value. Expected 'production' | 'sandbox', received 'prod'"
        );
        assert_eq!(
            issue(json!({"name": "x", "url": "https://a", "environment": 1})).1,
            "environment: Expected 'production' | 'sandbox', received number"
        );
        assert_eq!(
            issue(json!({"name": "x", "url": "https://a", "event_types": "test"})).1,
            "event_types: Expected array, received string"
        );
        assert_eq!(
            issue(json!({"name": "x", "url": "https://a", "event_types": ["nope"]})).1,
            "event_types.0: Invalid enum value. Expected 'initial_purchase' | 'renewal' | \
             'product_change' | 'cancellation' | 'billing_issue' | 'non_renewing_purchase' | \
             'uncancellation' | 'transfer' | 'subscription_paused' | 'expiration' | \
             'subscription_extended' | 'invoice_issuance' | 'temporary_entitlement_grant' | \
             'refund_reversed' | 'virtual_currency_transaction' | 'test' | \
             'experiment_enrollment' | 'purchase_redeemed' | 'subscriber_alias' | \
             'price_increase_consent_required' | 'price_increase_consent_approved' | \
             'funnel_viewed' | 'funnel_step_completed' | 'funnel_purchase' | \
             'paywall_impression' | 'paywall_close' | 'paywall_cancel' | 'paywall_exit_offer' | \
             'paywall_component_interacted' | 'paywall_purchase_initiated' | \
             'paywall_purchase_error', received 'nope'"
        );
        assert_eq!(
            issue(json!({"name": "x", "url": "https://a", "event_types": [1]})).1,
            "event_types.0: Expected 'initial_purchase' | 'renewal' | 'product_change' | \
             'cancellation' | 'billing_issue' | 'non_renewing_purchase' | 'uncancellation' | \
             'transfer' | 'subscription_paused' | 'expiration' | 'subscription_extended' | \
             'invoice_issuance' | 'temporary_entitlement_grant' | 'refund_reversed' | \
             'virtual_currency_transaction' | 'test' | 'experiment_enrollment' | \
             'purchase_redeemed' | 'subscriber_alias' | 'price_increase_consent_required' | \
             'price_increase_consent_approved' | 'funnel_viewed' | 'funnel_step_completed' | \
             'funnel_purchase' | 'paywall_impression' | 'paywall_close' | 'paywall_cancel' | \
             'paywall_exit_offer' | 'paywall_component_interacted' | \
             'paywall_purchase_initiated' | 'paywall_purchase_error', received number"
        );
        assert_eq!(
            issue(json!({"name": "x", "url": "https://a", "app_id": ""})).1,
            "app_id: String must contain at least 1 character(s)"
        );
        assert_eq!(
            issue(json!({"name": "x", "url": "https://a", "app_id": 1})).1,
            "app_id: Expected string, received number"
        );
        assert_eq!(
            issue(
                json!({"name": "x", "url": "https://a", "authorization_header": "x".repeat(2049)})
            )
            .1,
            "authorization_header: String must contain at most 2048 character(s)"
        );
        assert_eq!(
            issue(json!({"name": null, "url": "https://a"})).1,
            "name: Expected string, received null"
        );
    }

    #[test]
    fn update_reports_members_in_order_and_keeps_absent_ones() {
        let parsed = parse_update(&json!({"enabled": false})).expect("valid");
        assert_eq!(parsed.enabled, Some(false));
        assert_eq!(parsed.name, None);
        assert_eq!(parsed.event_types, None);
        let parsed = parse_update(&json!({"environment": null, "app_id": null})).expect("valid");
        assert_eq!(parsed.environment, Some(None));
        assert_eq!(parsed.app_id, Some(None));
        assert_eq!(
            update_issue(json!({"enabled": "yes"})).1,
            "enabled: Expected boolean, received string"
        );
        assert_eq!(
            update_issue(json!({"name": null, "url": "nope", "enabled": "yes"})).1,
            "name: Expected string, received null"
        );
        assert_eq!(
            update_issue(json!({"url": "nope", "enabled": "yes"})).1,
            "url: Invalid url"
        );
        // `{}` is valid and leaves every column alone.
        assert_eq!(
            parse_update(&json!({})).unwrap(),
            WebhookUpdateInput::default()
        );
    }

    #[test]
    fn url_validation_matches_the_whatwg_parser() {
        for valid in [
            "https://example.com/hooks",
            "http://localhost:8080/h",
            "HTTP://EXAMPLE.COM",
            "http://a",
            "http://a:",
            "http://a/b c",
            "http://[::1]/x",
            "http://[::ffff:1.2.3.4]",
            "https://例え.jp",
            "http://%41.com",
            "http://user:pw@a:99/x",
            "http://a?x y",
            "http://a#b",
            "http:///x",
            "http:x",
            // Tabs are removed before parsing.
            "http://a\tb",
        ] {
            assert!(js_url_valid(valid), "{valid:?} should parse");
        }
        for invalid in [
            "nope",
            "",
            "http://",
            "https://",
            "http://a b",
            "http://a:99999",
            "http://a:0x10",
            "http://a:99999",
            "http://[zz]",
            "http://a%20b",
            "http://a%2Fb",
            "//a",
        ] {
            assert!(!js_url_valid(invalid), "{invalid:?} should not parse");
        }
        assert!(js_url_valid("http://a:000000000000000000080"));
        // The refine needs the raw string to start with http(s)://.
        assert!(!has_http_scheme(" http://a "));
        assert!(!has_http_scheme("ftp://a"));
        assert!(!has_http_scheme("http:x"));
        assert!(has_http_scheme("HttpS://a"));
    }

    #[test]
    fn stored_event_types_are_upper_case_and_empty_is_null() {
        assert_eq!(stored_event_types(&[]), None);
        assert_eq!(
            stored_event_types(&["initial_purchase".to_owned(), "test".to_owned()]),
            Some(vec!["INITIAL_PURCHASE".to_owned(), "TEST".to_owned()])
        );
    }

    #[test]
    fn secrets_and_ids_have_the_typescript_shape() {
        let secret = signing_secret(&[0xab; 32]);
        assert_eq!(secret.len(), 54, "{secret}");
        assert!(secret.starts_with("whsec_"), "{secret}");
        assert!(secret[6..].bytes().all(|byte| byte.is_ascii_hexdigit()));
        let id = fr_core::ids::new_id("wh_", 16, &[7; 32]);
        assert_eq!(id, "wh_7777777777777777");
        let uuid = random_uuid().unwrap();
        assert_eq!(uuid.len(), 36);
        assert_eq!(uuid.as_bytes()[14], b'4');
        assert!(matches!(uuid.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
        assert_ne!(uuid, random_uuid().unwrap());
    }

    #[test]
    fn the_test_event_is_the_queue_test_delivery_payload() {
        let now = DateTime::from_timestamp_millis(1_788_264_000_000).unwrap();
        let app = fr_db::webhooks::AppRef {
            id: "app_hooks".to_owned(),
            app_type: "test_store".to_owned(),
        };
        let event = test_event(
            "6F1B0C50-0000-4000-8000-000000000000",
            now,
            Some(&app),
            "$RCAnonymousID:abc",
            "SANDBOX",
            "TEST_STORE",
        );
        assert_eq!(
            event,
            json!({
                "id": "6F1B0C50-0000-4000-8000-000000000000",
                "type": "TEST",
                "event_timestamp_ms": 1_788_264_000_000i64,
                "app_id": "app_hooks",
                "app_user_id": "$RCAnonymousID:abc",
                "original_app_user_id": "$RCAnonymousID:abc",
                "aliases": ["$RCAnonymousID:abc"],
                "product_id": "test_product",
                "period_type": "NORMAL",
                "purchased_at_ms": 1_788_264_000_000i64,
                "expiration_at_ms": 1_790_856_000_000i64,
                "environment": "SANDBOX",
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
                "subscriber_attributes": {},
                "store": "TEST_STORE",
                "takehome_percentage": 1,
                "tax_percentage": 0,
                "commission_percentage": 0,
                "offer_code": null,
            })
        );
    }
}
