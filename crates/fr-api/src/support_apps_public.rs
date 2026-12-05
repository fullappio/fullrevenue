//! Help-desk apps: Intercom's Canvas Kit call (`apps/server/src/routes/support-apps.ts`).
//!
//! `POST /v1/support/intercom/{project_id}/canvas` — no API key: the request is authenticated by
//! Intercom, which signs the raw body with the Inbox app's client secret. `X-Body-Signature` is the
//! hex HMAC-SHA256 of that body (https://developers.intercom.com/docs/canvas-kit). The secret is
//! saved (sealed) on the project's `intercom_inbox` connection.
//!
//! The contact is looked up by `external_id` (the app user id) and then by email; the answer is the
//! support summary as Canvas Kit components.
//!
//! Gap against the TypeScript: the summary is computed here from the customer scan instead of a
//! shared `supportSummary` service, so it carries exactly the fields the canvas shows.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use subtle::ConstantTimeEq;

use crate::AppState;
use crate::v2::database;
use fr_db::Executor;

type HmacSha256 = Hmac<Sha256>;

/// `MAX_BODY`: Intercom's canvas payloads are small; anything larger is refused unread.
const MAX_BODY: i64 = 64_000;

/// The routes this module owns (merged from `pay::routes()`, the crate's public-page hub).
pub(crate) fn routes() -> Router<AppState> {
    Router::new().route(
        "/v1/support/intercom/{project_id}/canvas",
        post(intercom_canvas),
    )
}

/// The project's enabled `intercom_inbox` connection: its id and the opened `client_secret`
/// (an unreadable map means "no secret", exactly like `unseal(...).catch(() => ({}))`).
async fn intercom_connection(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
) -> Option<(String, Option<String>)> {
    let row = client
        .query_opt(
            "select id, secrets from integrations where project_id = $1 \
             and kind = 'intercom_inbox' and enabled = true limit 1",
            &[&project_id],
        )
        .await
        .ok()
        .flatten()?;
    let id: String = row.get("id");
    let sealed: Option<String> = row.get("secrets");
    let secret = state
        .store_secret_key()
        .ok()
        .and_then(|key| fr_secrets::unseal(sealed.as_deref(), key.as_ref()).ok())
        .and_then(|map| map.get("client_secret").cloned())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    Some((id, secret))
}

async fn intercom_canvas(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    if let Some(length) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<i64>().ok())
        && length > MAX_BODY
    {
        return too_large();
    }
    let raw = String::from_utf8_lossy(&body).into_owned();
    if raw.len() as i64 > MAX_BODY {
        return too_large();
    }
    let Ok(client) = database(&state).await else {
        return internal_error();
    };
    let Some((integration_id, secret)) = intercom_connection(&state, &client, &project_id).await
    else {
        return json_error(
            StatusCode::NOT_FOUND,
            "Intercom is not connected to this project.",
        );
    };
    let Some(secret) = secret else {
        return json_error(StatusCode::UNAUTHORIZED, "Missing signature.");
    };
    let signature = headers
        .get("x-body-signature")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if signature.is_empty() {
        return json_error(StatusCode::UNAUTHORIZED, "Missing signature.");
    }
    let Some(expected) = hmac_hex(&secret, &raw) else {
        return json_error(StatusCode::UNAUTHORIZED, "The signature is not valid.");
    };
    if !same_text(&signature, &expected) {
        return json_error(StatusCode::UNAUTHORIZED, "The signature is not valid.");
    }
    let Ok(payload) = serde_json::from_str::<Value>(&raw) else {
        return json_error(StatusCode::BAD_REQUEST, "The body is not JSON.");
    };
    let payload = if payload.is_null() {
        json!({})
    } else {
        payload
    };
    let contact = payload
        .get("contact")
        .or_else(|| payload.get("customer"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let base = state
        .public_url()
        .map(str::to_owned)
        .unwrap_or_else(|| request_origin(&headers, &uri));
    let now = state.now();
    let string = |key: &str| {
        contact
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .filter(|value| !value.is_empty())
    };
    let external_id = string("external_id")
        .or_else(|| string("user_id"))
        .unwrap_or_default();
    let email = contact
        .get("email")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    let mut summary: Option<Value> = None;
    if !external_id.is_empty()
        && let Ok(Some(customer)) =
            fr_db::customers::find_customer(&client, &project_id, &external_id).await
    {
        summary = Some(
            canvas_summary(&client, &project_id, &customer, &external_id, now, &base)
                .await
                .unwrap_or_else(|_| json!({})),
        );
    } else if !email.is_empty()
        && let Ok(customers) =
            fr_db::lifecycle::customers_by_email(&client, &project_id, &email).await
        && let Some(customer) = customers.first()
    {
        let aliases = fr_db::lifecycle::aliases_of(&client, &customer.id)
            .await
            .unwrap_or_default();
        let requested = aliases
            .iter()
            .find(|alias| !alias.starts_with("$RCAnonymousID:"))
            .cloned()
            .unwrap_or_else(|| customer.original_app_user_id.clone());
        summary = Some(
            canvas_summary(&client, &project_id, customer, &requested, now, &base)
                .await
                .unwrap_or_else(|_| json!({})),
        );
    }
    // A delivered canvas counts as a delivery, like every other integration call.
    let _ = client
        .execute(
            "update integrations set last_delivered_at = $2, last_error = null, \
             consecutive_failures = 0 where id = $1",
            &[&integration_id, &now],
        )
        .await;
    let looked_up = if external_id.is_empty() {
        email.clone()
    } else {
        external_id.clone()
    };
    (
        StatusCode::OK,
        Json(intercom_canvas_json(
            summary
                .as_ref()
                .filter(|value| value.as_object().is_some_and(|map| !map.is_empty())),
            &looked_up,
        )),
    )
        .into_response()
}

/// `intercomCanvas`: Canvas Kit components for one customer (text, data-table, divider, button).
fn intercom_canvas_json(summary: Option<&Value>, looked_up: &str) -> Value {
    let Some(summary) = summary else {
        let who = if looked_up.is_empty() {
            "this contact's email"
        } else {
            looked_up
        };
        return json!({ "canvas": { "content": { "components": [
            { "type": "text", "text": "FullRevenue", "style": "header" },
            { "type": "text", "text": format!("No customer with {who} in FullRevenue."), "style": "muted" },
        ] } } });
    };
    let status = summary.get("status").and_then(Value::as_str).unwrap_or("");
    let status = match status {
        "active" => "Active",
        "trial" => "In trial",
        "expired" => "Expired",
        "cancelled" => "Cancelled",
        "grace_period" => "Billing issue",
        "none" => "No purchases",
        other => other,
    };
    let entitlements = summary
        .get("active_entitlements")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let mut rows: Vec<(String, String)> = vec![
        ("Status".to_owned(), status.to_owned()),
        (
            "Entitlements".to_owned(),
            if entitlements.is_empty() {
                "None".to_owned()
            } else {
                entitlements
            },
        ),
    ];
    let active = summary
        .get("subscriptions")
        .and_then(Value::as_array)
        .and_then(|subs| {
            subs.iter()
                .find(|sub| sub.get("active").and_then(Value::as_bool) == Some(true))
                .or_else(|| subs.first())
        });
    if let Some(active) = active {
        rows.push((
            "Plan".to_owned(),
            active
                .get("product_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        ));
        rows.push((
            "Store".to_owned(),
            active
                .get("store")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        ));
        let renews = active.get("auto_renew").and_then(Value::as_bool) == Some(true);
        rows.push((
            if renews { "Renews" } else { "Expires" }.to_owned(),
            date(active.get("expires_at")),
        ));
        if active.get("billing_issue").and_then(Value::as_bool) == Some(true) {
            rows.push(("Billing issue".to_owned(), "Yes".to_owned()));
        }
    }
    rows.push((
        "Total spent".to_owned(),
        money(
            summary
                .get("total_spent_in_usd")
                .and_then(Value::as_f64)
                .unwrap_or(0.0),
        ),
    ));
    rows.push((
        "Customer since".to_owned(),
        date(summary.get("first_seen_at")),
    ));
    rows.push((
        "App user ID".to_owned(),
        summary
            .get("app_user_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
    ));
    if let Some(country) = summary.get("country").and_then(Value::as_str) {
        rows.push(("Country".to_owned(), country.to_owned()));
    }
    if let Some(count) = summary
        .get("refund_requests")
        .and_then(count_of)
        .filter(|count| *count > 0)
    {
        rows.push(("Refund requests".to_owned(), count.to_string()));
    }
    if let Some(count) = summary
        .get("open_tickets")
        .and_then(count_of)
        .filter(|count| *count > 0)
    {
        rows.push(("Open tickets".to_owned(), count.to_string()));
    }
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(field, value)| json!({ "type": "field-value", "field": field, "value": value }))
        .collect();
    json!({ "canvas": { "content": { "components": [
        { "type": "text", "text": "FullRevenue", "style": "header" },
        { "type": "data-table", "items": items },
        { "type": "divider" },
        { "type": "button", "id": "open-fullrevenue", "label": "Open in FullRevenue", "style": "secondary", "action": { "type": "url", "url": summary.get("dashboard_url").cloned().unwrap_or(Value::Null) } },
    ] } } })
}

/// A summary counter, whether the field carries the number or the rows themselves.
fn count_of(value: &Value) -> Option<usize> {
    match value {
        Value::Number(number) => number.as_u64().map(|count| count as usize),
        Value::Array(rows) => Some(rows.len()),
        _ => None,
    }
}

/// `supportSummary`'s fields the canvas reads.
async fn canvas_summary(
    client: &fr_db::Client,
    project_id: &str,
    customer: &fr_db::customers::CustomerFullRow,
    requested_id: &str,
    now: chrono::DateTime<chrono::Utc>,
    dashboard_base: &str,
) -> Result<Value, fr_db::models::QueryError> {
    let scan = fr_db::customers::scan_one(client, project_id, customer, now).await?;
    let tickets = fr_db::lifecycle::open_tickets_of(client, &customer.id).await?;
    let refunds = fr_db::lifecycle::recent_refunds_of(client, &customer.id).await?;
    let mut subs: Vec<&fr_db::models::SubscriptionRow> = scan
        .subscriptions
        .iter()
        .filter(|subscription| subscription.store != "promotional")
        .collect();
    subs.sort_by_key(|subscription| std::cmp::Reverse(subscription.purchase_date));
    let millis = |date: chrono::DateTime<chrono::Utc>| date.timestamp_millis();
    let subscriptions: Vec<Value> = subs
        .iter()
        .map(|subscription| {
            let active = subscription.refunded_at.is_none()
                && (subscription.expires_date.is_none()
                    || subscription.expires_date.is_some_and(|date| date > now)
                    || subscription
                        .grace_period_expires_date
                        .is_some_and(|date| date > now));
            json!({
                "product_id": subscription.product_identifier,
                "store": subscription.store,
                "active": active,
                "auto_renew": subscription.unsubscribe_detected_at.is_none()
                    && subscription.refunded_at.is_none(),
                "billing_issue": subscription.billing_issues_detected_at.is_some(),
                "expires_at": subscription.expires_date.map(millis),
            })
        })
        .collect();
    Ok(json!({
        "app_user_id": requested_id,
        "status": scan.context.status(),
        "active_entitlements": scan.context.active_entitlements(),
        "subscriptions": subscriptions,
        "total_spent_in_usd": scan.context.total_spent(),
        "first_seen_at": millis(customer.first_seen),
        "country": customer.last_seen_country.as_ref().map(|country| country.to_uppercase()),
        "refund_requests": refunds.len(),
        "open_tickets": tickets.len(),
        "dashboard_url": format!(
            "{dashboard_base}/projects/{project_id}/customers/{}",
            crate::v2::encode_uri_component(requested_id)
        ),
    }))
}

fn money(amount: f64) -> String {
    format!("${amount:.2}")
}

fn date(value: Option<&Value>) -> String {
    let Some(millis) = value.and_then(Value::as_i64) else {
        return "—".to_owned();
    };
    chrono::DateTime::from_timestamp_millis(millis)
        .map(|date| date.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "—".to_owned())
}

/// `requestOrigin` (`publicOrigin`): the origin the request reached us on.
fn request_origin(headers: &HeaderMap, uri: &Uri) -> String {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let scheme = header("x-forwarded-proto")
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .unwrap_or("http");
    let host = header("x-forwarded-host")
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .map(str::to_owned)
        .or_else(|| header("host").map(str::to_owned))
        .or_else(|| {
            uri.authority()
                .map(|authority| authority.as_str().to_owned())
        })
        .unwrap_or_else(|| "localhost".to_owned());
    format!("{scheme}://{host}")
}

fn hmac_hex(secret: &str, body: &str) -> Option<String> {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(body.as_bytes());
    Some(
        mac.finalize()
            .into_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// `sameText`: constant-time equality over two hex digests.
fn same_text(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

fn json_error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

fn too_large() -> Response {
    json_error(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large.")
}

fn internal_error() -> Response {
    json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error.")
}
