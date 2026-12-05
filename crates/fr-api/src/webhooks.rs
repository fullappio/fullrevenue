//! Read-only API v2 webhook routes: the delivery switch states, the webhook integrations, the
//! delivery log and one delivery with exactly what was sent.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/extensions.ts` (`GET …/webhooks`, `…/webhooks/:webhook_id/deliveries`
//!   and `…/webhooks/:webhook_id/deliveries/:delivery_id`);
//! - `apps/server/src/routes/v2/integrations.ts` (`GET …/integrations/webhooks` and its detail,
//!   `webhookShape`; this is the exact TypeScript route for one webhook: there is no
//!   `GET …/webhooks/:webhook_id` object route);
//! - `apps/server/src/services/webhooks.ts` (`apiDeliveryStatus`, `webhookRequest`,
//!   `maskAuthorization`, `curlFor`, `ATTEMPT_LOG_DAYS`);
//! - `apps/server/src/routes/v2/common.ts` (`pageParams`, `listOf`, `paginate`).
//!
//! Wire rules kept exactly:
//! - `GET …/webhooks` is a `webhook_state` list and ignores `limit`/`starting_after` (the TypeScript
//!   builds it with `listOf(…, null)`), so it is always one page with `next_page: null`.
//! - The delivery log pages on `(created_at, id)` descending; `status=pending` also returns the
//!   deliveries a job run is sending (`sending`), an empty `status` is no filter, and an empty
//!   `paywall_events` is a parameter error (`paywall_events !== undefined` in the TypeScript).
//! - `next_attempt_at` is non-null only for pending and sending deliveries; `sending` reads as
//!   `pending` in `status`.
//! - One delivery's `request.body` is `JSON.stringify(payload)`, the same bytes the delivery worker
//!   sent; `curl` repeats it with the Authorization value left as a placeholder. The payload is read
//!   as jsonb text and compacted (see [`compact_jsonb_text`]): parsing it into `serde_json::Value`
//!   would sort its members, and the TypeScript's bytes are the database's order.
//!
//! Scopes: `project_configuration:integrations:read` for the states, the integrations and the
//! delivery log; `project_configuration:integrations:read_write` for one delivery's contents, since
//! an attempt's answer can hold customer data (Viewers get a 403).
//!
//! The writes (create with its one-time signing secret, update, delete, send test and retry) live
//! in `webhooks_write`; the row carries `signing_secret` and `enabled` for those routes, but
//! [`webhook_json`] never renders the secret.

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use fr_db::webhook_delivery::ATTEMPT_LOG_DAYS;
use fr_db::webhooks::{DeliveryDetailRow, DeliveryFilter, DeliveryRow, WebhookRow};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::v2::{self, V2Error, authorize, database, first, list_of, page_limit, paginate};

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/webhooks", get(webhook_states))
        .route(
            "/v2/projects/{project_id}/integrations/webhooks",
            get(integrations_list),
        )
        .route(
            "/v2/projects/{project_id}/integrations/webhooks/{webhook_integration_id}",
            get(integration_detail),
        )
        .route(
            "/v2/projects/{project_id}/webhooks/{webhook_id}/deliveries",
            get(deliveries_list),
        )
        .route(
            "/v2/projects/{project_id}/webhooks/{webhook_id}/deliveries/{delivery_id}",
            get(delivery_detail),
        )
}

// ---- Handlers -------------------------------------------------------------------------------

async fn webhook_states(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match webhook_states_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn webhook_states_answer(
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
    let rows = fr_db::webhooks::webhook_states(&client, project_id).await?;
    drop(client);
    let items = rows
        .iter()
        .map(|row| {
            json!({
                "object": "webhook_state",
                "id": row.id,
                "enabled": row.enabled,
            })
        })
        .collect();
    Ok(list_of(uri, query, items, None))
}

async fn integrations_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match integrations_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn integrations_list_answer(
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
    let rows = fr_db::webhooks::webhooks(&client, project_id).await?;
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        webhook_json,
    )?;
    drop(client);
    Ok(body)
}

async fn integration_detail(
    State(state): State<AppState>,
    Path((project_id, webhook_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match integration_detail_answer(&state, &project_id, &webhook_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn integration_detail_answer(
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
        "project_configuration:integrations:read",
    )
    .await?;
    let row = fr_db::webhooks::webhook(&client, project_id, webhook_id)
        .await?
        .ok_or_else(|| v2::not_found("Webhook integration"))?;
    drop(client);
    Ok(webhook_json(&row))
}

async fn deliveries_list(
    State(state): State<AppState>,
    Path((project_id, webhook_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match deliveries_answer(&state, &project_id, &webhook_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn deliveries_answer(
    state: &AppState,
    project_id: &str,
    webhook_id: &str,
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
    let hook = fr_db::webhooks::webhook(&client, project_id, webhook_id)
        .await?
        .ok_or_else(|| v2::not_found("Webhook integration"))?;
    // `if (status)`: an empty value is no filter.
    let status = match first(query, "status").filter(|value| !value.is_empty()) {
        None => None,
        Some("pending") => Some("pending"),
        Some("delivered") => Some("delivered"),
        Some("failed") => Some("failed"),
        Some("held") => Some("held"),
        Some(_) => {
            return Err(V2Error::param(
                "status must be pending, delivered, failed or held.",
                "status",
            ));
        }
    };
    // `paywall_events` is checked with `!== undefined`, so even an empty value is an error.
    let paywall_types = &fr_core::PAYWALL_WEBHOOK_TYPES[..];
    let paywall = match first(query, "paywall_events") {
        None => None,
        Some("exclude") => Some((false, paywall_types)),
        Some("only") => Some((true, paywall_types)),
        Some(_) => {
            return Err(V2Error::param(
                "paywall_events must be exclude or only.",
                "paywall_events",
            ));
        }
    };
    let limit = page_limit(query);
    let starting_after = first(query, "starting_after").filter(|value| !value.is_empty());
    let after = match starting_after {
        Some(id) => Some(
            fr_db::webhooks::delivery_cursor(&client, &hook.id, id)
                .await?
                .ok_or_else(|| {
                    V2Error::param(
                        "starting_after does not match a delivery of this webhook.",
                        "starting_after",
                    )
                })?,
        ),
        None => None,
    };
    let rows = fr_db::webhooks::deliveries(
        &client,
        &hook.id,
        DeliveryFilter { status, paywall },
        after.as_ref(),
        (limit + 1) as i64,
    )
    .await?;
    let page = &rows[..limit.min(rows.len())];
    let next = if rows.len() > limit {
        page.last().map(|row| row.id.clone())
    } else {
        None
    };
    let items = page.iter().map(delivery_json).collect();
    drop(client);
    Ok(list_of(uri, query, items, next))
}

async fn delivery_detail(
    State(state): State<AppState>,
    Path((project_id, webhook_id, delivery_id)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    match delivery_detail_answer(&state, &project_id, &webhook_id, &delivery_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn delivery_detail_answer(
    state: &AppState,
    project_id: &str,
    webhook_id: &str,
    delivery_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    // Bodies can hold customer data, so it takes read_write (Admins and Developers only for a
    // dashboard session); the scope check runs before the objects are looked up, like the Hono
    // middleware.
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
    let detail = fr_db::webhooks::delivery_detail(&client, &hook.id, delivery_id)
        .await?
        .ok_or_else(|| v2::not_found("Webhook delivery"))?;
    drop(client);
    Ok(detail_json(&hook, &detail))
}

// ---- Shapes ---------------------------------------------------------------------------------

/// `webhookShape` (`routes/v2/integrations.ts`): `environment` is null for both, `event_types` are
/// RevenueCat's lowercase names, and `signing_secret` is never in a read answer.
pub(crate) fn webhook_json(webhook: &WebhookRow) -> Value {
    let event_types: Vec<String> = webhook
        .event_types
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(|event_type| event_type.to_lowercase())
        .collect();
    json!({
        "object": "webhook_integration",
        "id": webhook.id,
        "project_id": webhook.project_id,
        "name": webhook.name,
        "url": webhook.url,
        "environment": if webhook.environment == "both" {
            Value::Null
        } else {
            json!(webhook.environment)
        },
        "event_types": event_types,
        "app_id": webhook.app_id,
        "created_at": webhook.created_at.timestamp_millis(),
    })
}

/// `apiDeliveryStatus`: a delivery being sent is still pending to the API.
fn api_delivery_status(status: &str) -> &str {
    if status == "sending" {
        "pending"
    } else {
        status
    }
}

/// `deliveryShape` (`routes/v2/extensions.ts`).
pub(crate) fn delivery_json(delivery: &DeliveryRow) -> Value {
    let pending = delivery.status == "pending" || delivery.status == "sending";
    json!({
        "object": "webhook_delivery",
        "id": delivery.id,
        "webhook_integration_id": delivery.webhook_id,
        "event_id": delivery.event_id,
        "event_type": delivery.event_type,
        "status": api_delivery_status(&delivery.status),
        "attempts": delivery.attempts,
        "next_attempt_at": if pending {
            json!(delivery.next_attempt_at.timestamp_millis())
        } else {
            Value::Null
        },
        "response_status": delivery.response_status,
        "response_ms": delivery.response_ms,
        "last_error": delivery.last_error,
        "created_at": delivery.created_at.timestamp_millis(),
    })
}

/// `JSON.stringify` of a jsonb payload, from its stored text (Postgres's jsonb output form).
///
/// `JSON.stringify(JSON.parse(jsonbText))` keeps the jsonb text's member order and prints no space
/// after `:` or `,`; Postgres's jsonb output prints exactly one. Everything else in the two forms
/// already agrees (UTF-8, the same short escapes, no escaped solidus), so removing those separator
/// spaces outside strings is enough. Parsing into `serde_json::Value` instead would sort the members
/// (`serde_json`'s default map is a `BTreeMap`), which is not what the TypeScript sends.
pub(crate) fn compact_jsonb_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut escaped = false;
    let mut chars = text.chars().peekable();
    while let Some(value) = chars.next() {
        if in_string {
            out.push(value);
            if escaped {
                escaped = false;
            } else if value == '\\' {
                escaped = true;
            } else if value == '"' {
                in_string = false;
            }
            continue;
        }
        match value {
            '"' => {
                in_string = true;
                out.push(value);
            }
            ':' | ',' => {
                out.push(value);
                if chars.peek() == Some(&' ') {
                    chars.next();
                }
            }
            _ => out.push(value),
        }
    }
    out
}

/// What a delivery sends: method, URL, headers (Authorization masked) and the exact body, plus the
/// cURL command that repeats it with credentials left as placeholders.
struct WebhookRequest {
    url: String,
    headers: Vec<(String, String)>,
    body: String,
    curl: String,
}

/// `webhookRequest` (`services/webhooks.ts`). `body` is the event's payload already in
/// `JSON.stringify` form; `last_signature` is the signature of the last attempt, when there was one:
/// the header is re-signed on every attempt, so this is what the most recent one carried.
fn webhook_request(
    webhook: &WebhookRow,
    body: &str,
    last_signature: Option<&str>,
) -> WebhookRequest {
    let body = body.to_owned();
    let mut headers = vec![
        ("Content-Type".to_owned(), "application/json".to_owned()),
        (
            "User-Agent".to_owned(),
            "FullRevenue-Webhooks/1.0".to_owned(),
        ),
    ];
    if let Some(authorization) = webhook
        .authorization_header
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        headers.push((
            "Authorization".to_owned(),
            mask_authorization(authorization),
        ));
    }
    headers.push((
        "X-RevenueCat-Webhook-Signature".to_owned(),
        last_signature
            .unwrap_or("t=<unix seconds>,v1=<HMAC-SHA256 of t.body>")
            .to_owned(),
    ));
    let curl_headers: Vec<(String, String)> = headers
        .iter()
        .map(|(name, value)| {
            (
                name.clone(),
                if name == "Authorization" {
                    "<your Authorization header value>".to_owned()
                } else {
                    value.clone()
                },
            )
        })
        .collect();
    WebhookRequest {
        url: webhook.url.clone(),
        curl: curl_for("POST", &webhook.url, &curl_headers, Some(&body)),
        headers,
        body,
    }
}

/// `maskAuthorization`: "Bearer ••••••••", the scheme stays; anything else is fully masked.
fn mask_authorization(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut word = 0;
    while word < chars.len() && (chars[word].is_ascii_alphanumeric() || chars[word] == '_') {
        word += 1;
    }
    if word > 0 {
        let mut space = word;
        while space < chars.len() && js_space(chars[space]) {
            space += 1;
        }
        // `^(\w+)\s+\S`: at least one space, then a non-space.
        if space > word && space < chars.len() {
            return format!("{} ••••••••", chars[..word].iter().collect::<String>());
        }
    }
    "••••••••".to_owned()
}

/// JavaScript's `\s` (it also holds U+FEFF, which Rust's `char::is_whitespace` does not).
pub(crate) fn js_space(value: char) -> bool {
    matches!(
        value,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// POSIX single quoting, like `shq`: an apostrophe becomes `'\''`.
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// `curlFor`: the command lines joined with `" \\\n  "`, the body through a heredoc.
pub(crate) fn curl_for(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> String {
    let mut lines = vec![format!("curl -X {method} {}", shell_quote(url))];
    for (name, value) in headers {
        lines.push(format!("-H {}", shell_quote(&format!("{name}: {value}"))));
    }
    match body {
        None => lines.join(" \\\n  "),
        Some(body) => {
            lines.push("--data-binary @- <<'BODY'".to_owned());
            format!("{}\n{body}\nBODY", lines.join(" \\\n  "))
        }
    }
}

/// The attempt log for the drawer: every attempt's time, status, latency, error, answer and
/// signature. `a.signature ?? null` always writes the key; the others are omitted when the stored
/// object does not carry them (`undefined` in TypeScript).
fn attempt_log_json(attempt_log: &Value) -> Vec<Value> {
    let attempts = attempt_log.as_array().cloned().unwrap_or_default();
    attempts
        .iter()
        .map(|attempt| {
            let mut out = Map::new();
            for (key, target) in [
                ("at", "attempted_at"),
                ("status", "response_status"),
                ("ms", "response_ms"),
                ("error", "error"),
                ("response_body", "response_body"),
            ] {
                if let Some(value) = attempt.get(key) {
                    out.insert(target.to_owned(), value.clone());
                }
            }
            out.insert(
                "signature".to_owned(),
                attempt.get("signature").cloned().unwrap_or(Value::Null),
            );
            Value::Object(out)
        })
        .collect()
}

/// One delivery with what was sent and every attempt's answer.
fn detail_json(webhook: &WebhookRow, detail: &DeliveryDetailRow) -> Value {
    let attempts = detail.attempt_log.as_array().cloned().unwrap_or_default();
    let last_signature = attempts
        .last()
        .and_then(|attempt| attempt.get("signature"))
        .and_then(Value::as_str);
    let body = compact_jsonb_text(&detail.payload);
    let request = webhook_request(webhook, &body, last_signature);
    let mut body = delivery_json(&detail.delivery);
    body["request"] = json!({
        "method": "POST",
        "url": request.url,
        "headers": request
            .headers
            .iter()
            .map(|(name, value)| json!({ "name": name, "value": value }))
            .collect::<Vec<_>>(),
        "body": request.body,
    });
    body["curl"] = json!(request.curl);
    body["attempt_log"] = json!(attempt_log_json(&detail.attempt_log));
    body["attempt_log_kept_days"] = json!(ATTEMPT_LOG_DAYS);
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;

    fn webhook(authorization_header: Option<&str>) -> WebhookRow {
        WebhookRow {
            id: "wh_alpha".to_owned(),
            project_id: "proj_hooks".to_owned(),
            name: "Alpha hook".to_owned(),
            url: "https://example.com/hooks/alpha".to_owned(),
            authorization_header: authorization_header.map(str::to_owned),
            signing_secret: "whsec_alpha_secret".to_owned(),
            environment: "both".to_owned(),
            app_id: None,
            event_types: None,
            enabled: true,
            created_at: DateTime::from_timestamp_millis(1_769_904_000_000).unwrap(),
        }
    }

    #[test]
    fn authorization_masking_keeps_the_scheme_only() {
        assert_eq!(mask_authorization("Bearer abc123"), "Bearer ••••••••");
        assert_eq!(mask_authorization("Basic dXNlcjpwYXNz"), "Basic ••••••••");
        assert_eq!(mask_authorization("Token  x"), "Token ••••••••");
        assert_eq!(mask_authorization("Bearer"), "••••••••");
        assert_eq!(mask_authorization("Bearer "), "••••••••");
        assert_eq!(mask_authorization(""), "••••••••");
        assert_eq!(mask_authorization("abc123"), "••••••••");
        assert_eq!(mask_authorization("• x"), "••••••••");
    }

    #[test]
    fn curl_matches_the_typescript_lines() {
        let headers = vec![
            ("Content-Type".to_owned(), "application/json".to_owned()),
            (
                "Authorization".to_owned(),
                "<your Authorization header value>".to_owned(),
            ),
        ];
        assert_eq!(
            curl_for(
                "POST",
                "https://example.com/a'b",
                &headers,
                Some("{\"a\":1}")
            ),
            "curl -X POST 'https://example.com/a'\\''b' \\\n  \
             -H 'Content-Type: application/json' \\\n  \
             -H 'Authorization: <your Authorization header value>' \\\n  \
             --data-binary @- <<'BODY'\n{\"a\":1}\nBODY"
        );
    }

    #[test]
    fn a_request_carries_the_body_and_a_placeholder_signature() {
        let body = "{\"event\":{\"a\":1}}";
        let request = webhook_request(&webhook(Some("Bearer abc123")), body, None);
        assert_eq!(request.body, body);
        assert_eq!(
            request.headers,
            vec![
                ("Content-Type".to_owned(), "application/json".to_owned()),
                (
                    "User-Agent".to_owned(),
                    "FullRevenue-Webhooks/1.0".to_owned()
                ),
                ("Authorization".to_owned(), "Bearer ••••••••".to_owned()),
                (
                    "X-RevenueCat-Webhook-Signature".to_owned(),
                    "t=<unix seconds>,v1=<HMAC-SHA256 of t.body>".to_owned()
                ),
            ]
        );
        assert!(
            request
                .curl
                .contains("-H 'Authorization: <your Authorization header value>'")
        );
        // No Authorization header when the webhook has none (and never for an empty one).
        for header in [None, Some("")] {
            let request = webhook_request(&webhook(header), body, Some("t=1,v1=abc"));
            assert_eq!(request.headers.len(), 3);
            assert_eq!(request.headers[2].1, "t=1,v1=abc");
            assert!(!request.curl.contains("Authorization"));
        }
    }

    #[test]
    fn a_sending_delivery_reads_as_pending_with_its_next_attempt() {
        let mut delivery = DeliveryRow {
            id: "dlv_04".to_owned(),
            webhook_id: "wh_alpha".to_owned(),
            event_id: "evt_4".to_owned(),
            event_type: "TEST".to_owned(),
            status: "sending".to_owned(),
            attempts: 2,
            next_attempt_at: DateTime::from_timestamp_millis(1_893_456_000_000).unwrap(),
            response_status: None,
            response_ms: None,
            last_error: None,
            created_at: DateTime::from_timestamp_millis(1_770_000_000_000).unwrap(),
        };
        let body = delivery_json(&delivery);
        assert_eq!(body["status"], json!("pending"));
        assert_eq!(body["next_attempt_at"], json!(1_893_456_000_000i64));
        delivery.status = "delivered".to_owned();
        let body = delivery_json(&delivery);
        assert_eq!(body["status"], json!("delivered"));
        assert_eq!(body["next_attempt_at"], json!(null));
    }

    #[test]
    fn jsonb_text_compacts_to_the_typescript_stringify() {
        assert_eq!(
            compact_jsonb_text("{\"a\": 1, \"b\": \"x: y, z\", \"c\": [1, 2], \"d\": {}}"),
            "{\"a\":1,\"b\":\"x: y, z\",\"c\":[1,2],\"d\":{}}"
        );
        // Inside strings, separators and escapes are left exactly as stored.
        assert_eq!(
            compact_jsonb_text("{\"a\": \"he said \\\"hi\\\", ok\", \"b\": \"back\\\\\\\\\"}"),
            "{\"a\":\"he said \\\"hi\\\", ok\",\"b\":\"back\\\\\\\\\"}"
        );
        assert_eq!(compact_jsonb_text("[]"), "[]");
        assert_eq!(compact_jsonb_text("{}"), "{}");
    }

    #[test]
    fn attempt_log_keys_follow_the_typescript_spread() {
        let log = json!([
            {"at": 1_770_000_000_000i64, "status": 500, "ms": 12, "error": "HTTP 500", "response_body": "no", "signature": "t=1,v1=abc"},
            {"at": 1_770_000_060_000i64, "status": null, "ms": null, "error": null, "response_body": null, "signature": null},
            {"at": 1_770_000_120_000i64, "status": 200, "ms": 8, "error": null}
        ]);
        assert_eq!(
            Value::Array(attempt_log_json(&log)),
            json!([
                {"attempted_at": 1_770_000_000_000i64, "response_status": 500, "response_ms": 12, "error": "HTTP 500", "response_body": "no", "signature": "t=1,v1=abc"},
                {"attempted_at": 1_770_000_060_000i64, "response_status": null, "response_ms": null, "error": null, "response_body": null, "signature": null},
                {"attempted_at": 1_770_000_120_000i64, "response_status": 200, "response_ms": 8, "error": null, "signature": null}
            ])
        );
    }
}
