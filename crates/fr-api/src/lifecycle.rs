#![allow(dead_code)] // `routes()` is merged by the router owner; remove with that merge.
//! Lifecycle v2: Customer Center configuration, support tickets, Retention offers and messaging,
//! Refund Control, Payment Recovery and win-back campaigns.
//!
//! Sources, ported literally: `apps/server/src/routes/v2/{customer-extras,support,retention,
//! refund-control,payment-recovery,winback}.ts` and their services. The SQL and the pure validation
//! live in `fr_db::lifecycle`; this module is the HTTP shape: scopes, query parsing, the exact JSON
//! bodies and the status codes.
//!
//! The route table is [`routes`], merged by the router's owner; this block never edits `lib.rs`.
//!
//! Known gaps versus the TypeScript, recorded in the block report:
//! - Customer Center: `GET /v2/projects/{id}/customers/{id}/customer_center` (the customer's view) is not in
//!   this block, only the project's configuration route;
//! - Retention Messaging `actions/sync` uploads every message Apple does not have yet (a 409 means
//!   Apple has it), configures the default messages and the real-time URL, and answers the errors
//!   per item, through the deployment's Apple gateway;
//! - Payment Recovery `actions/run` sends the due steps with the deployment's mailer and closes
//!   expired cases; store-specific payment links (Stripe portal) are not ported;
//! - win-back sends are stored and emailed, but the public click/open/unsubscribe routes are not in
//!   this block.

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Utc};
use fr_db::audiences::{field_supported, operator_supported, rules_match};
use fr_db::lifecycle::{
    self, CampaignPatch, CampaignPatchInput, OfferPatch, RefundSaveInput, SavePolicy,
    WinbackAudience, messaging_json, messaging_of, parse_campaign, parse_campaign_update,
    parse_messaging, parse_offer, parse_offer_update, parse_recovery_settings, parse_refund_save,
};
use serde_json::{Value, json};

use crate::AppState;
use crate::v2::{
    self, V2Error, authorize, database, first, list_of, not_found, page_limit, read_json,
    request_now, zod_issue,
};
use fr_db::Executor;

/// The routes this module owns (merged by the router's owner).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/customer_center_config",
            get(customer_center_config).post(save_customer_center_config),
        )
        .route(
            "/v2/projects/{project_id}/support_tickets",
            get(support_tickets_list),
        )
        .route(
            "/v2/projects/{project_id}/support_tickets/{ticket_id}",
            get(support_ticket_detail).post(support_ticket_update),
        )
        .route(
            "/v2/projects/{project_id}/support_summaries",
            get(support_summaries),
        )
        .route(
            "/v2/projects/{project_id}/customers/{customer_id}/support_summary",
            get(support_summary),
        )
        .route(
            "/v2/projects/{project_id}/retention_offers",
            get(retention_offers_list).post(retention_offer_create),
        )
        .route(
            "/v2/projects/{project_id}/retention_offers/{offer_id}",
            post(retention_offer_update).delete(retention_offer_delete),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/retention_messaging",
            get(retention_messaging_get).post(retention_messaging_save),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/retention_messaging/actions/sync",
            post(retention_messaging_sync),
        )
        .route(
            "/v2/projects/{project_id}/refund_control",
            get(refund_control_get).post(refund_control_save),
        )
        .route(
            "/v2/projects/{project_id}/refund_control/stats",
            get(refund_control_stats),
        )
        .route(
            "/v2/projects/{project_id}/refund_requests",
            get(refund_requests_list),
        )
        .route(
            "/v2/projects/{project_id}/payment_recovery",
            get(payment_recovery_get).post(payment_recovery_save),
        )
        .route(
            "/v2/projects/{project_id}/payment_recovery/stats",
            get(payment_recovery_stats),
        )
        .route(
            "/v2/projects/{project_id}/payment_recovery/cases",
            get(payment_recovery_cases),
        )
        .route(
            "/v2/projects/{project_id}/payment_recovery/actions/send_test",
            post(payment_recovery_send_test),
        )
        .route(
            "/v2/projects/{project_id}/payment_recovery/actions/run",
            post(payment_recovery_run),
        )
        .route(
            "/v2/projects/{project_id}/winback_campaigns",
            get(winback_list).post(winback_create),
        )
        .route(
            "/v2/projects/{project_id}/winback_campaigns/{campaign_id}",
            get(winback_detail)
                .post(winback_update)
                .delete(winback_delete),
        )
        .route(
            "/v2/projects/{project_id}/winback_campaigns/{campaign_id}/actions/preview",
            post(winback_preview),
        )
        .route(
            "/v2/projects/{project_id}/winback_campaigns/{campaign_id}/actions/send_test",
            post(winback_send_test),
        )
        .route(
            "/v2/projects/{project_id}/winback_campaigns/{campaign_id}/actions/run",
            post(winback_run),
        )
}

// ---- Shared plumbing -----------------------------------------------------------------------

fn ok(body: Value) -> Response {
    (StatusCode::OK, Json(body)).into_response()
}

fn created(body: Value) -> Response {
    (StatusCode::CREATED, Json(body)).into_response()
}

/// `body(c, schema)`'s first issue as a 400 `parameter_error`.
fn issue_error(issue: fr_db::zod::Issue) -> V2Error {
    let message = if issue.path.is_empty() {
        issue.message
    } else {
        format!("{}: {}", issue.path, issue.message)
    };
    V2Error {
        status: StatusCode::BAD_REQUEST,
        kind: "parameter_error",
        message,
        param: (!issue.path.is_empty()).then_some(issue.path),
        retryable: false,
    }
}

fn parse<T>(
    body: &[u8],
    parser: impl Fn(&Value) -> Result<T, fr_db::zod::Issue>,
) -> Result<T, V2Error> {
    let value = read_json(body)?;
    parser(&value).map_err(issue_error)
}

/// `publicOrigin(c)`: the request's own origin, with the forwarded scheme and host when a proxy sets
/// them (the TypeScript reads `new URL(c.req.url)`).
fn request_origin(uri: &Uri, headers: &HeaderMap) -> String {
    let host = headers
        .get("x-forwarded-host")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            uri.authority()
                .map(|authority| authority.as_str().to_owned())
        })
        .unwrap_or_else(|| "localhost".to_owned());
    let scheme = match headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
    {
        Some("http") => "http",
        Some(_) => "https",
        None => uri.scheme_str().unwrap_or("http"),
    };
    format!("{scheme}://{host}")
}

/// `deps.publicUrl ?? publicOrigin(c)`.
pub(crate) fn public_origin(state: &AppState, uri: &Uri, headers: &HeaderMap) -> String {
    state
        .public_url()
        .map(str::to_owned)
        .unwrap_or_else(|| request_origin(uri, headers))
        .trim_end_matches('/')
        .to_owned()
}

/// `isEmailAddress` (`mail/index.ts`).
fn is_email_address(value: &str) -> bool {
    let parts: Vec<&str> = value.split('@').collect();
    parts.len() == 2
        && !parts[0].is_empty()
        && !parts[1].is_empty()
        && parts[1].contains('.')
        && !value.chars().any(char::is_whitespace)
}

fn millis(value: DateTime<Utc>) -> i64 {
    value.timestamp_millis()
}

fn optional_millis(value: Option<DateTime<Utc>>) -> Value {
    value.map_or(Value::Null, |value| json!(millis(value)))
}

fn int_query(query: &[(String, String)], name: &str, default: i64) -> i64 {
    first(query, name)
        .and_then(v2::js_number)
        .filter(|value| value.is_finite())
        .map(|value| value.trunc() as i64)
        .unwrap_or(default)
}

fn bool_environment(query: &[(String, String)]) -> Result<bool, V2Error> {
    match first(query, "environment").unwrap_or("production") {
        "production" => Ok(false),
        "sandbox" => Ok(true),
        _ => Err(V2Error::param(
            "environment must be production or sandbox.",
            "environment",
        )),
    }
}

// ---- Customer Center configuration ---------------------------------------------------------

async fn customer_center_config(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match customer_center_config_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn customer_center_config_answer(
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
        "project_configuration:projects:read",
    )
    .await?;
    let config = lifecycle::customer_center_config_of(&client, project_id).await?;
    let customer_center =
        lifecycle::customer_center_for(&client, project_id, first(query, "locale").unwrap_or(""))
            .await?;
    let overrides = lifecycle::stored_customer_center(&client, project_id).await?;
    let origin = public_origin(state, uri, headers);
    let _ = origin;
    Ok(json!({
        "object": "customer_center_config",
        "customer_center": customer_center,
        "config": config,
        "overrides": overrides,
    }))
}

async fn save_customer_center_config(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match save_customer_center_config_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn save_customer_center_config_answer(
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
        "project_configuration:projects:read_write",
    )
    .await?;
    let value = read_json(body)?;
    let map = value
        .as_object()
        .ok_or_else(|| zod_issue("", "Expected object, received array".to_owned()))?;
    if let Some(issue) = fr_db::zod::unknown_keys(map, &["customer_center"], "") {
        return Err(issue_error(issue));
    }
    if !matches!(map.get("customer_center"), Some(Value::Null)) {
        let Some(overrides) = map.get("customer_center") else {
            return Err(issue_error(fr_db::zod::Issue::new(
                "customer_center",
                "Required",
            )));
        };
        if !overrides.is_object() {
            return Err(issue_error(fr_db::zod::expected(
                overrides,
                "object",
                "customer_center",
            )));
        }
        // Every Customer Center open reads and converts the whole document: keep it small.
        let size = serde_json::to_string(overrides)
            .map(|text| text.len())
            .unwrap_or(0);
        if size > 1_000_000 {
            return Err(V2Error::param(
                "customer_center: the configuration can be at most 1 MB.",
                "customer_center",
            ));
        }
        let problems = lifecycle::customer_center_problems(&client, project_id, overrides).await?;
        if !problems.is_empty() {
            let shown: Vec<String> = problems.iter().take(5).cloned().collect();
            let more = problems.len().saturating_sub(5);
            return Err(V2Error::param(
                format!(
                    "customer_center: {}{}",
                    shown.join(" "),
                    if more > 0 {
                        format!(" ({more} more)")
                    } else {
                        String::new()
                    }
                ),
                "customer_center",
            ));
        }
    }
    let stored = map.get("customer_center").cloned().unwrap_or(Value::Null);
    client
        .execute(
            "update projects set customer_center = $2 where id = $1",
            &[&project_id, &stored],
        )
        .await
        .map_err(fr_db::models::QueryError::from)?;
    let config = lifecycle::customer_center_config_of(&client, project_id).await?;
    let customer_center = lifecycle::customer_center_for(&client, project_id, "").await?;
    Ok(json!({
        "object": "customer_center_config",
        "customer_center": customer_center,
        "config": config,
        "overrides": stored,
    }))
}

// ---- Support -------------------------------------------------------------------------------

fn ticket_json(ticket: &lifecycle::SupportTicketRow) -> Value {
    json!({
        "object": "support_ticket",
        "id": ticket.id,
        "app_id": ticket.app_id,
        "app_user_id": ticket.app_user_id,
        "customer_email": ticket.customer_email,
        "description": ticket.description,
        "status": ticket.status,
        "emailed_to": ticket.emailed_to,
        "emailed": ticket.emailed,
        "created_at": millis(ticket.created_at),
        "closed_at": optional_millis(ticket.closed_at),
    })
}

async fn support_tickets_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match support_tickets_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn support_tickets_list_answer(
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
    let status = first(query, "status").unwrap_or("all");
    if !["open", "closed", "all"].contains(&status) {
        return Err(V2Error::param(
            "status must be open, closed or all.",
            "status",
        ));
    }
    let limit = page_limit(query);
    let mut cursor: Option<(DateTime<Utc>, String)> = None;
    if let Some(starting_after) = first(query, "starting_after").filter(|value| !value.is_empty()) {
        let Some(ticket) = lifecycle::find_ticket(&client, project_id, starting_after).await?
        else {
            return Err(V2Error::param(
                "starting_after does not match an object in this list.",
                "starting_after",
            ));
        };
        cursor = Some((ticket.created_at, ticket.id));
    }
    let status = (status != "all").then_some(status);
    let rows = lifecycle::list_tickets(
        &client,
        project_id,
        status,
        cursor.as_ref().map(|(at, id)| (at, id.as_str())),
        limit + 1,
    )
    .await?;
    let page: Vec<&lifecycle::SupportTicketRow> = rows.iter().take(limit).collect();
    let next = (rows.len() > limit)
        .then(|| page.last().map(|ticket| ticket.id.clone()))
        .flatten();
    Ok(list_of(
        uri,
        query,
        page.iter().map(|ticket| ticket_json(ticket)).collect(),
        next,
    ))
}

async fn support_ticket_detail(
    State(state): State<AppState>,
    Path((project_id, ticket_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match support_ticket_detail_answer(&state, &project_id, &ticket_id, &headers).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn support_ticket_detail_answer(
    state: &AppState,
    project_id: &str,
    ticket_id: &str,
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
    let Some(ticket) = lifecycle::find_ticket(&client, project_id, ticket_id).await? else {
        return Err(not_found("Support ticket"));
    };
    Ok(ticket_json(&ticket))
}

async fn support_ticket_update(
    State(state): State<AppState>,
    Path((project_id, ticket_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match support_ticket_update_answer(&state, &project_id, &ticket_id, &headers, &body).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn support_ticket_update_answer(
    state: &AppState,
    project_id: &str,
    ticket_id: &str,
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
    let status = parse(body, |value| {
        let map = value
            .as_object()
            .ok_or_else(|| fr_db::zod::expected(value, "object", ""))?;
        let status = fr_db::lifecycle::parse_ticket_status(
            map.get("status")
                .ok_or_else(|| fr_db::zod::Issue::new("status", "Required"))?,
        )?;
        if let Some(issue) = fr_db::zod::unknown_keys(map, &["status"], "") {
            return Err(issue);
        }
        Ok(status)
    })?;
    let Some(_) = lifecycle::find_ticket(&client, project_id, ticket_id).await? else {
        return Err(not_found("Support ticket"));
    };
    let now = request_now(state);
    let ticket = lifecycle::set_ticket_status(&client, ticket_id, &status, now).await?;
    Ok(ticket_json(&ticket))
}

/// The help-desk summary the sidebar shows (`supportSummary`).
pub(crate) async fn summary_json(
    client: &fr_db::Client,
    project_id: &str,
    scan: &fr_db::customers::ScanCustomer,
    requested_id: &str,
    now: DateTime<Utc>,
    dashboard_base: &str,
) -> Result<Value, V2Error> {
    let tickets = lifecycle::open_tickets_of(client, &scan.customer.id).await?;
    let refunds = lifecycle::recent_refunds_of(client, &scan.customer.id).await?;
    let sandbox_spent = lifecycle::sandbox_spent(client, project_id, &scan.customer.id).await?;
    let mut subs: Vec<&fr_db::models::SubscriptionRow> = scan
        .subscriptions
        .iter()
        .filter(|subscription| subscription.store != "promotional")
        .collect();
    subs.sort_by_key(|subscription| std::cmp::Reverse(subscription.purchase_date));
    let active = |subscription: &fr_db::models::SubscriptionRow| {
        subscription.refunded_at.is_none()
            && (subscription.expires_date.is_none()
                || subscription.expires_date.is_some_and(|date| date > now)
                || subscription
                    .grace_period_expires_date
                    .is_some_and(|date| date > now))
    };
    let subscriptions: Vec<Value> = subs
        .iter()
        .map(|subscription| {
            json!({
                "product_id": subscription.product_identifier,
                "store": subscription.store,
                "environment": if subscription.is_sandbox { "sandbox" } else { "production" },
                "active": active(subscription),
                "period_type": subscription.period_type,
                "auto_renew": subscription.unsubscribe_detected_at.is_none() && subscription.refunded_at.is_none(),
                "billing_issue": subscription.billing_issues_detected_at.is_some(),
                "purchased_at": millis(subscription.purchase_date),
                "expires_at": optional_millis(subscription.expires_date),
                "refunded_at": optional_millis(subscription.refunded_at),
            })
        })
        .collect();
    let purchases: Vec<Value> = scan
        .non_subscriptions
        .iter()
        .map(|purchase| {
            json!({
                "product_id": purchase.product_identifier,
                "store": purchase.store,
                "purchased_at": millis(purchase.purchase_date),
                "refunded_at": optional_millis(purchase.refunded_at),
            })
        })
        .collect();
    let mut aliases = scan.aliases.clone();
    aliases.sort();
    Ok(json!({
        "object": "support_summary",
        "app_user_id": requested_id,
        "original_app_user_id": scan.customer.original_app_user_id,
        "aliases": aliases,
        "email": scan.attributes.get("$email").cloned().flatten(),
        "display_name": scan.attributes.get("$displayName").cloned().flatten(),
        "status": scan.context.status(),
        "active_entitlements": scan.context.active_entitlements(),
        "subscriptions": subscriptions,
        "purchases": purchases,
        "total_spent_in_usd": scan.context.total_spent(),
        "sandbox_spent_in_usd": (sandbox_spent * 100.0).round() / 100.0,
        "first_seen_at": millis(scan.customer.first_seen),
        "last_seen_at": millis(scan.customer.last_seen),
        "country": scan.customer.last_seen_country.as_ref().map(|country| country.to_uppercase()),
        "platform": scan.customer.last_seen_platform,
        "app_version": scan.customer.last_seen_app_version,
        "refund_requests": refunds.iter().map(|(product, store, outcome, requested)| json!({
            "product_id": product,
            "store": store,
            "outcome": outcome,
            "requested_at": millis(*requested),
        })).collect::<Vec<_>>(),
        "open_tickets": tickets.iter().map(ticket_json).collect::<Vec<_>>(),
        "dashboard_url": format!("{dashboard_base}/projects/{project_id}/customers/{}", v2::encode_uri_component(requested_id)),
    }))
}

async fn support_summary(
    State(state): State<AppState>,
    Path((project_id, customer_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match support_summary_answer(&state, &project_id, &customer_id, &headers, &uri).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn support_summary_answer(
    state: &AppState,
    project_id: &str,
    customer_id: &str,
    headers: &HeaderMap,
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
    let Some(customer) = fr_db::customers::find_customer(&client, project_id, customer_id).await?
    else {
        return Err(not_found("Customer"));
    };
    let now = request_now(state);
    let scan = fr_db::customers::scan_one(&client, project_id, &customer, now).await?;
    let base = public_origin(state, uri, headers);
    summary_json(&client, project_id, &scan, customer_id, now, &base).await
}

async fn support_summaries(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match support_summaries_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn support_summaries_answer(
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
    let Some(email) = first(query, "email")
        .map(str::trim)
        .filter(|email| !email.is_empty())
    else {
        return Err(V2Error::param("email is required.", "email"));
    };
    let customers = lifecycle::customers_by_email(&client, project_id, email).await?;
    let now = request_now(state);
    let base = public_origin(state, uri, headers);
    let mut items = Vec::new();
    for customer in customers {
        let scan = fr_db::customers::scan_one(&client, project_id, &customer, now).await?;
        let aliases = lifecycle::aliases_of(&client, &customer.id).await?;
        let id = aliases
            .iter()
            .find(|alias| !alias.starts_with("$RCAnonymousID:"))
            .cloned()
            .unwrap_or_else(|| customer.original_app_user_id.clone());
        items.push(summary_json(&client, project_id, &scan, &id, now, &base).await?);
    }
    Ok(list_of(uri, query, items, None))
}

// ---- Retention offers ----------------------------------------------------------------------

fn offer_json(offer: &lifecycle::RetentionOfferRow) -> Value {
    json!({
        "object": "retention_offer",
        "id": offer.id,
        "trigger": offer.trigger,
        "name": offer.name,
        "title": offer.title,
        "subtitle": offer.subtitle,
        "store": offer.store,
        "product_mapping": offer.product_mapping,
        "active": offer.active,
        "created_at": millis(offer.created_at),
        "updated_at": optional_millis(offer.updated_at),
    })
}

async fn retention_offers_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match retention_offers_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn retention_offers_list_answer(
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
        "project_configuration:projects:read",
    )
    .await?;
    let offers = lifecycle::retention_offers(&client, project_id).await?;
    Ok(list_of(
        uri,
        query,
        offers.iter().map(offer_json).collect(),
        None,
    ))
}

async fn retention_offer_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match retention_offer_create_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => created(body),
        Err(error) => error.into_response(),
    }
}

async fn retention_offer_create_answer(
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
        "project_configuration:projects:read_write",
    )
    .await?;
    let input = parse(body, parse_offer)?;
    let offer = lifecycle::insert_offer(
        &client,
        &lifecycle::NewOffer {
            id: &fr_core::ids::new_id("rto_", 12, &crate::apps::random_bytes()?),
            project_id,
            trigger: &input.trigger,
            name: &input.name,
            title: &input.title,
            subtitle: &input.subtitle,
            store: &input.store,
            product_mapping: &input.product_mapping,
            active: input.active,
            created_at: request_now(state),
        },
    )
    .await?;
    Ok(offer_json(&offer))
}

async fn retention_offer_update(
    State(state): State<AppState>,
    Path((project_id, offer_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match retention_offer_update_answer(&state, &project_id, &offer_id, &headers, &body).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn retention_offer_update_answer(
    state: &AppState,
    project_id: &str,
    offer_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read_write",
    )
    .await?;
    let Some(_) = lifecycle::find_offer(&client, project_id, offer_id).await? else {
        return Err(not_found("Retention offer"));
    };
    let patch = parse(body, parse_offer_update)?;
    let offer = lifecycle::update_offer(
        &client,
        offer_id,
        &OfferPatch {
            trigger: patch.trigger,
            name: patch.name,
            title: patch.title,
            subtitle: patch.subtitle,
            store: patch.store,
            product_mapping: patch.product_mapping,
            active: patch.active,
        },
        request_now(state),
    )
    .await?;
    Ok(offer_json(&offer))
}

async fn retention_offer_delete(
    State(state): State<AppState>,
    Path((project_id, offer_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match retention_offer_delete_answer(&state, &project_id, &offer_id, &headers).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn retention_offer_delete_answer(
    state: &AppState,
    project_id: &str,
    offer_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read_write",
    )
    .await?;
    let Some(offer) = lifecycle::find_offer(&client, project_id, offer_id).await? else {
        return Err(not_found("Retention offer"));
    };
    lifecycle::delete_offer(&client, offer_id).await?;
    Ok(json!({
        "object": "retention_offer",
        "id": offer.id,
        "deleted_at": millis(request_now(state)),
    }))
}

// ---- Retention Messaging -------------------------------------------------------------------

fn messaging_shape(
    app: &lifecycle::AppMessagingRow,
    origin: &str,
) -> (lifecycle::MessagingConfig, Value) {
    let config = messaging_of(app.retention_messaging.as_ref());
    let realtime_base = origin.trim_end_matches('/');
    let mut shape = messaging_json(&config);
    let object = shape.as_object_mut().expect("messaging_json is an object");
    object.insert("object".to_owned(), json!("retention_messaging"));
    object.insert("app_id".to_owned(), json!(app.id));
    object.insert(
        "realtime_url".to_owned(),
        json!(format!("{realtime_base}/v1/retention/apple/{}", app.id)),
    );
    object.insert(
        "app_apple_id".to_owned(),
        app.credentials
            .get("app_apple_id")
            .cloned()
            .unwrap_or(Value::Null),
    );
    object.insert(
        "has_in_app_purchase_key".to_owned(),
        json!(
            lifecycle::store_secret_set(&app.credentials, "subscription_private_key")
                || lifecycle::store_secret_set(&app.credentials, "private_key")
        ),
    );
    (config, shape)
}

async fn apple_app(
    client: &fr_db::Client,
    project_id: &str,
    app_id: &str,
) -> Result<lifecycle::AppMessagingRow, V2Error> {
    let Some(app) = lifecycle::app_messaging(client, project_id, app_id).await? else {
        return Err(not_found("App"));
    };
    if app.kind != "app_store" && app.kind != "mac_app_store" {
        return Err(V2Error::param(
            "Apple's Retention Messaging API is for App Store apps.",
            "app_id",
        ));
    }
    Ok(app)
}

/// `realtimeBase`: `deps.apiUrl ?? deps.publicUrl ?? origin`.
fn realtime_base(state: &AppState, uri: &Uri, headers: &HeaderMap) -> String {
    state
        .api_url()
        .map(str::to_owned)
        .or_else(|| state.public_url().map(str::to_owned))
        .unwrap_or_else(|| request_origin(uri, headers))
        .trim_end_matches('/')
        .to_owned()
}

async fn retention_messaging_get(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match retention_messaging_get_answer(&state, &project_id, &app_id, &headers, &uri).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn retention_messaging_get_answer(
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
        "project_configuration:apps:read",
    )
    .await?;
    let app = apple_app(&client, project_id, app_id).await?;
    let (_, shape) = messaging_shape(&app, &realtime_base(state, uri, headers));
    Ok(shape)
}

async fn retention_messaging_save(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match retention_messaging_save_answer(&state, &project_id, &app_id, &headers, &uri, &body).await
    {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn retention_messaging_save_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read_write",
    )
    .await?;
    let app = apple_app(&client, project_id, app_id).await?;
    let patch = parse(body, parse_messaging)?;
    let mut config = messaging_of(app.retention_messaging.as_ref());
    if let Some(enabled) = patch.enabled {
        config.enabled = enabled;
    }
    if let Some(messages) = patch.messages {
        let old = config.messages.clone();
        let mut next = Vec::new();
        for (i, message) in messages.into_iter().enumerate() {
            let Some(previous) = old.iter().find(|old| old.id == message.id) else {
                if let Some(problem) = lifecycle::message_problems(&message) {
                    return Err(V2Error::param(
                        format!("messages.{i}: {problem}"),
                        &format!("messages.{i}"),
                    ));
                }
                next.push(message);
                continue;
            };
            if let Some(problem) = lifecycle::message_problems(&message) {
                return Err(V2Error::param(
                    format!("messages.{i}: {problem}"),
                    &format!("messages.{i}"),
                ));
            }
            // Apple keeps an uploaded message as it was: a changed text needs a new id.
            if !previous.uploaded.is_empty()
                && (previous.header != message.header
                    || previous.body != message.body
                    || previous.kind != message.kind)
            {
                return Err(V2Error::param(
                    format!(
                        "messages.{i}: this message is already uploaded to Apple and cannot change. Add a new message instead."
                    ),
                    &format!("messages.{i}"),
                ));
            }
            let mut message = message;
            message.uploaded = previous.uploaded.clone();
            message.error = previous.error.clone();
            next.push(message);
        }
        let ids: HashSet<&str> = next.iter().map(|message| message.id.as_str()).collect();
        if ids.len() != next.len() {
            return Err(V2Error::param("messages: ids must be unique.", "messages"));
        }
        config.messages = next;
    }
    if let Some(defaults) = patch.defaults {
        let old = config.defaults.clone();
        config.defaults = defaults
            .into_iter()
            .map(|(product_id, locale, message_id)| {
                let configured = old
                    .iter()
                    .find(|item| {
                        item.product_id == product_id
                            && item.locale == locale
                            && item.message_id == message_id
                    })
                    .map(|item| item.configured.clone())
                    .unwrap_or_default();
                lifecycle::MessagingDefault {
                    product_id,
                    locale,
                    message_id,
                    configured,
                }
            })
            .collect();
    }
    if let Some(rules) = patch.rules {
        config.rules = rules;
    }
    let ids: HashSet<&str> = config
        .messages
        .iter()
        .map(|message| message.id.as_str())
        .collect();
    // Apple keeps one default message per product and locale.
    let pairs: HashSet<String> = config
        .defaults
        .iter()
        .map(|item| {
            format!(
                "{}\0{}",
                item.product_id,
                item.locale.to_lowercase().replace('_', "-")
            )
        })
        .collect();
    if pairs.len() != config.defaults.len() {
        return Err(V2Error::param(
            "defaults: one default message per product and locale.",
            "defaults",
        ));
    }
    for (i, item) in config.defaults.iter().enumerate() {
        let Some(message) = config
            .messages
            .iter()
            .find(|message| message.id == item.message_id)
        else {
            return Err(V2Error::param(
                format!("defaults.{i}.message_id: no such message."),
                &format!("defaults.{i}.message_id"),
            ));
        };
        if message.kind != "text" {
            return Err(V2Error::param(
                format!("defaults.{i}: default messages must be text messages (Apple's rule)."),
                &format!("defaults.{i}"),
            ));
        }
    }
    for (i, rule) in config.rules.iter().enumerate() {
        if !ids.contains(rule.message_id.as_str()) {
            return Err(V2Error::param(
                format!("rules.{i}.message_id: no such message."),
                &format!("rules.{i}.message_id"),
            ));
        }
    }
    lifecycle::save_messaging(&client, &app.id, &config).await?;
    let saved = lifecycle::AppMessagingRow {
        retention_messaging: Some(lifecycle::messaging_json(&config)),
        ..app
    };
    let (_, shape) = messaging_shape(&saved, &realtime_base(state, uri, headers));
    Ok(shape)
}

async fn retention_messaging_sync(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match retention_messaging_sync_answer(&state, &project_id, &app_id, &headers, &uri, &body).await
    {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn retention_messaging_sync_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read_write",
    )
    .await?;
    let app = apple_app(&client, project_id, app_id).await?;
    let environment = parse(body, |value| {
        let map = value
            .as_object()
            .ok_or_else(|| fr_db::zod::expected(value, "object", ""))?;
        let environment = match map.get("environment") {
            None => "sandbox".to_owned(),
            Some(value) => match value.as_str() {
                Some("sandbox") | Some("production") => value.as_str().unwrap().to_owned(),
                Some(other) => {
                    return Err(fr_db::zod::Issue::dirty(
                        "environment",
                        format!(
                            "Invalid enum value. Expected 'sandbox' | 'production', received '{other}'"
                        ),
                    ));
                }
                None => return Err(fr_db::zod::expected(value, "string", "environment")),
            },
        };
        if let Some(issue) = fr_db::zod::unknown_keys(map, &["environment"], "") {
            return Err(issue);
        }
        Ok(environment)
    })?;
    let store_error =
        |message: String| V2Error::new(StatusCode::UNPROCESSABLE_ENTITY, "store_error", message);
    let row = fr_db::notifications::notification_app(&client, &app.id)
        .await?
        .ok_or_else(|| not_found("App"))?;
    let opened = crate::store_secrets::with_store_secrets(state, row)
        .map_err(|error| store_error(error.to_string()))?;
    let credentials = match fr_stores::apple::api::apple_credentials(
        &opened.credentials,
        opened.bundle_id.as_deref(),
    ) {
        Ok(Some(credentials)) => credentials,
        Ok(None) => {
            return Err(V2Error::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_entity_error",
                "Add the app's App Store In-App Purchase key first: the Retention Messaging API uses it.",
            ));
        }
        Err(error) => return Err(store_error(error.to_string())),
    };
    let now = request_now(state);
    let token =
        fr_stores::apple::api::app_store_jwt(&credentials, now, &fr_stores::apple::api::P256Signer)
            .map_err(|error| store_error(error.to_string()))?;
    let Some(gateway) = state.apple_gateway() else {
        return Err(store_error(
            "The App Store could not be reached: no Apple transport is configured.".to_owned(),
        ));
    };
    let host = if environment == "production" {
        "https://api.storekit.apple.com"
    } else {
        "https://api.storekit-sandbox.apple.com"
    };
    let realtime_url = format!(
        "{}/v1/retention/apple/{}",
        realtime_base(state, uri, headers).trim_end_matches('/'),
        app.id
    );
    // `api.call(url, "PUT", body)`: the outcome of one messaging call, as `reason(e)` words it.
    let put = |url: String, body: Value| {
        let gateway = gateway.clone();
        let token = token.clone();
        async move {
            let response = gateway
                .send(fr_stores::apple::api::AppleRequest {
                    method: fr_stores::apple::api::AppleMethod::Put,
                    url,
                    bearer_token: token,
                    body: Some(body.to_string()),
                })
                .await
                .map_err(|error| {
                    (
                        0u16,
                        format!("The App Store could not be reached ({error}). Try again later."),
                    )
                })?;
            match response.status {
                200..=299 | 404 => Ok(()),
                401 => Err((
                    401,
                    "The App Store rejected the in-app purchase key (key_id, issuer_id or private_key is wrong)."
                        .to_owned(),
                )),
                status if status >= 500 => Err((
                    status,
                    format!("The App Store answered HTTP {status}. Try again later."),
                )),
                status => {
                    let body: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
                    let code = body.get("errorCode").and_then(Value::as_i64);
                    let message = body
                        .get("errorMessage")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("App Store Server API answered {status}"));
                    Err((
                        status,
                        format!(
                            "Apple answered {status}{}: {message}",
                            code.map(|code| format!(" ({code})")).unwrap_or_default()
                        ),
                    ))
                }
            }
        }
    };
    let mut config = messaging_of(app.retention_messaging.as_ref());
    let mut errors: Vec<String> = Vec::new();
    for message in &mut config.messages {
        if message.uploaded.contains(&environment) {
            continue;
        }
        let url = format!(
            "{host}/inApps/v1/messaging/message/{}",
            crate::v2::encode_uri_component(&message.id)
        );
        match put(url, json!({"header": message.header, "body": message.body})).await {
            // Upload Message is not idempotent: 409 MessageAlreadyExistsError means Apple has it.
            Ok(()) | Err((409, _)) => {
                message.uploaded.push(environment.clone());
                message.error = None;
            }
            Err((_, reason)) => {
                errors.push(format!("Message \"{}\": {reason}", message.header));
                message.error = Some(reason);
            }
        }
    }
    for default in &mut config.defaults {
        let url = format!(
            "{host}/inApps/v1/messaging/default/{}/{}",
            crate::v2::encode_uri_component(&default.product_id),
            crate::v2::encode_uri_component(&default.locale)
        );
        match put(url, json!({"messageIdentifier": default.message_id})).await {
            Ok(()) => {
                if !default.configured.contains(&environment) {
                    default.configured.push(environment.clone());
                }
            }
            Err((_, reason)) => errors.push(format!(
                "Default for {} ({}): {reason}",
                default.product_id, default.locale
            )),
        }
    }
    match put(
        format!("{host}/inApps/v1/messaging/realtime/url"),
        json!({"realtimeURL": realtime_url}),
    )
    .await
    {
        Ok(()) => {
            config
                .realtime_url_configured
                .insert(environment.clone(), now.timestamp_millis());
        }
        Err((_, reason)) => errors.push(format!("Real-time URL: {reason}")),
    }
    lifecycle::save_messaging(&client, &app.id, &config).await?;
    let saved = lifecycle::AppMessagingRow {
        retention_messaging: Some(messaging_json(&config)),
        ..app
    };
    let (_, mut shape) = messaging_shape(&saved, &realtime_base(state, uri, headers));
    shape["sync"] = json!({"environment": environment, "errors": errors});
    Ok(shape)
}

// ---- Refund Control ------------------------------------------------------------------------

/// `checkRules`: every field and operator must be one this server evaluates.
fn check_rules(rules: &Value, at: &str) -> Result<(), V2Error> {
    let groups = rules
        .get("groups")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for (gi, group) in groups.iter().enumerate() {
        let conditions = group
            .get("conditions")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (ci, condition) in conditions.iter().enumerate() {
            let p = format!("{at}.groups.{gi}.conditions.{ci}");
            let field = condition.get("field").and_then(Value::as_str).unwrap_or("");
            if !field_supported(field) {
                return Err(V2Error::param(
                    format!("{p}.field: {field} is not supported by this server."),
                    &format!("{p}.field"),
                ));
            }
            let operator = condition
                .get("operator")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !operator_supported(operator) {
                return Err(V2Error::param(
                    format!("{p}.operator: unknown operator {operator}."),
                    &format!("{p}.operator"),
                ));
            }
        }
    }
    Ok(())
}

fn policy_json(policy: &lifecycle::RefundPolicyRow, count: i64) -> Value {
    json!({
        "object": "refund_policy",
        "id": policy.id,
        "name": policy.name,
        "template": policy.template,
        "rules": policy.rules,
        "preference": policy.preference,
        "position": policy.position,
        "customer_count": count,
        "created_at": millis(policy.created_at),
        "updated_at": optional_millis(policy.updated_at),
    })
}

/// The policy counts: every customer, counted now (the exact inline count of a small project).
async fn policy_counts(
    client: &fr_db::Client,
    project_id: &str,
    policies: &[lifecycle::RefundPolicyRow],
    now: DateTime<Utc>,
) -> Result<(BTreeMap<String, i64>, i64), V2Error> {
    let mut by_policy: BTreeMap<String, i64> = policies
        .iter()
        .map(|policy| (policy.id.clone(), 0))
        .collect();
    let mut default = 0;
    let rules: Vec<(&str, &Value)> = policies
        .iter()
        .map(|policy| (policy.id.as_str(), &policy.rules))
        .collect();
    let mut after: Option<String> = None;
    loop {
        let page =
            fr_db::customers::scan_page(client, project_id, now, after.as_deref(), 1_000).await?;
        if page.is_empty() {
            break;
        }
        for scan in &page {
            let mut chosen = None;
            for (id, value) in &rules {
                let Ok(parsed) = fr_db::audiences::parse_rules(value) else {
                    continue;
                };
                if parsed.groups.is_empty() || rules_match(&scan.context, &parsed, millis(now)) {
                    chosen = Some((*id).to_owned());
                    break;
                }
            }
            match chosen {
                Some(id) => *by_policy.entry(id).or_insert(0) += 1,
                None => default += 1,
            }
        }
        after = page.last().map(|scan| scan.customer.id.clone());
        if page.len() < 1_000 {
            break;
        }
    }
    Ok((by_policy, default))
}

async fn refund_view(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<Value, V2Error> {
    let settings = lifecycle::refund_settings_of(
        lifecycle::project_refund_settings(client, project_id)
            .await?
            .as_ref(),
    );
    let policies = lifecycle::refund_policies(client, project_id).await?;
    // Exact over every customer: counted now in a small project, by the tick in a large one
    // (`customer_counts`).
    let spec = json!({
        "policies": policies
            .iter()
            .map(|policy| json!({ "id": policy.id, "rules": policy.rules }))
            .collect::<Vec<_>>(),
    });
    let stored = crate::customer_counts::stored_count(
        state,
        client,
        project_id,
        "refund_policies",
        &spec,
        now,
    )
    .await?;
    let (counts, default, counting, counted_at) = match stored {
        None => {
            let (counts, default) = policy_counts(client, project_id, &policies, now).await?;
            (counts, default, false, json!(millis(now)))
        }
        Some(stored) => {
            let result = stored
                .result
                .clone()
                .unwrap_or_else(|| crate::customer_counts::empty_result("refund_policies", &spec));
            let counts: BTreeMap<String, i64> = result
                .get("byPolicy")
                .and_then(Value::as_object)
                .map(|by_policy| {
                    by_policy
                        .iter()
                        .map(|(id, count)| (id.clone(), count.as_i64().unwrap_or(0)))
                        .collect()
                })
                .unwrap_or_default();
            let default = result.get("default").and_then(Value::as_i64).unwrap_or(0);
            (counts, default, stored.counting(), stored.counted_at_json())
        }
    };
    Ok(json!({
        "object": "refund_control",
        "settings": {
            "default_preference": settings.default_preference,
            "customer_consented": settings.customer_consented,
        },
        "default_policy": { "customer_count": default },
        "policies": policies.iter().map(|policy| policy_json(policy, counts.get(&policy.id).copied().unwrap_or(0))).collect::<Vec<_>>(),
        "templates": lifecycle::template_rules(),
        "counts_are_approximate": false,
        "counts_are_counting": counting,
        "counts_counted_at": counted_at,
    }))
}

async fn refund_control_get(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match refund_control_get_answer(&state, &project_id, &headers).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn refund_control_get_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read",
    )
    .await?;
    refund_view(state, &client, project_id, request_now(state)).await
}

async fn refund_control_save(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match refund_control_save_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn refund_control_save_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let mut client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read_write",
    )
    .await?;
    let input: RefundSaveInput = parse(body, parse_refund_save)?;
    let existing = lifecycle::refund_policies(&client, project_id).await?;
    if let Some(policies) = &input.policies {
        for (i, policy) in policies.iter().enumerate() {
            check_rules(&policy.rules, &format!("policies.{i}.rules"))?;
            if let Some(id) = &policy.id
                && !existing.iter().any(|existing| &existing.id == id)
            {
                return Err(V2Error::param(
                    format!(
                        "policies.{i}.id: no policy {id} in this project. Reload the page and try again."
                    ),
                    &format!("policies.{i}.id"),
                ));
            }
        }
        let ids: Vec<&String> = policies
            .iter()
            .filter_map(|policy| policy.id.as_ref())
            .collect();
        if ids.iter().collect::<HashSet<_>>().len() != ids.len() {
            return Err(V2Error::param(
                "policies: a policy id appears twice.",
                "policies",
            ));
        }
    }
    let save: Vec<SavePolicy> = input
        .policies
        .as_ref()
        .map(|policies| {
            policies
                .iter()
                .map(|policy| SavePolicy {
                    id: policy.id.clone(),
                    new_id: policy.id.is_none().then(|| {
                        fr_core::ids::new_id(
                            "rfp_",
                            12,
                            &crate::apps::random_bytes().unwrap_or_default(),
                        )
                    }),
                    name: policy.name.clone(),
                    template: policy.template.clone(),
                    rules: policy.rules.clone(),
                    preference: policy.preference.clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    let now = request_now(state);
    lifecycle::save_refund_control(
        &mut client,
        project_id,
        input.settings.as_ref(),
        input.policies.as_ref().map(|_| save.as_slice()),
        now,
    )
    .await?;
    refund_view(state, &client, project_id, now).await
}

async fn refund_control_stats(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match refund_control_stats_answer(&state, &project_id, &headers, &query).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn refund_control_stats_answer(
    state: &AppState,
    project_id: &str,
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
    let days = first(query, "days")
        .and_then(v2::js_number)
        .filter(|value| value.is_finite())
        .map(|value| value.trunc() as i64)
        .filter(|value| *value != 0)
        .unwrap_or(28);
    let days = days.clamp(1, 365);
    let sandbox = bool_environment(query)?;
    Ok(lifecycle::refund_stats(&client, project_id, days, sandbox, request_now(state)).await?)
}

fn refund_request_json(request: &lifecycle::RefundRequestRow) -> Value {
    json!({
        "object": "refund_request",
        "id": request.id,
        "app_id": request.app_id,
        "app_user_id": request.app_user_id,
        "store": request.store,
        "environment": if request.is_sandbox { "sandbox" } else { "production" },
        "transaction_id": request.transaction_id,
        "original_transaction_id": request.original_transaction_id,
        "product_id": request.product_id,
        "amount_in_usd": request.amount_usd,
        "reason": request.reason,
        "requested_at": millis(request.requested_at),
        "deadline_at": optional_millis(request.deadline_at),
        "policy_id": request.policy_id,
        "policy_name": request.policy_name,
        "preference": request.preference,
        "consumption_status": request.consumption_status,
        "consumption": request.consumption,
        "consumption_version": request.consumption.as_ref().map(|body| {
            if body.get("accountTenure").is_some() { "v1" } else { "v2" }
        }),
        "attempts": request.attempts,
        "last_error": request.last_error,
        "sent_at": optional_millis(request.sent_at),
        "outcome": request.outcome,
        "outcome_at": optional_millis(request.outcome_at),
    })
}

async fn refund_requests_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match refund_requests_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn refund_requests_list_answer(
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
    let limit = page_limit(query);
    let mut cursor: Option<(DateTime<Utc>, String)> = None;
    if let Some(starting_after) = first(query, "starting_after").filter(|value| !value.is_empty()) {
        let Some(found) =
            lifecycle::find_refund_request(&client, project_id, starting_after).await?
        else {
            return Err(V2Error::param(
                "starting_after does not match an object in this list.",
                "starting_after",
            ));
        };
        cursor = Some(found);
    }
    let rows = lifecycle::refund_requests_page(
        &client,
        project_id,
        cursor.as_ref().map(|(at, id)| (at, id.as_str())),
        limit + 1,
    )
    .await?;
    let page: Vec<&lifecycle::RefundRequestRow> = rows.iter().take(limit).collect();
    let next = (rows.len() > limit)
        .then(|| page.last().map(|request| request.id.clone()))
        .flatten();
    Ok(list_of(
        uri,
        query,
        page.iter()
            .map(|request| refund_request_json(request))
            .collect(),
        next,
    ))
}

// ---- Payment Recovery ----------------------------------------------------------------------

fn recovery_settings_json(settings: &lifecycle::RecoverySettings) -> Value {
    json!({
        "object": "payment_recovery_settings",
        "enabled": settings.enabled,
        "steps": settings.steps,
        "window_days": settings.window_days,
        "include_sandbox": settings.include_sandbox,
        "sender_name": settings.sender_name,
        "default_steps": lifecycle::default_recovery_steps(),
    })
}

async fn payment_recovery_get(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match payment_recovery_get_answer(&state, &project_id, &headers).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn payment_recovery_get_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read",
    )
    .await?;
    let (raw, _) = lifecycle::recovery_project(&client, project_id).await?;
    Ok(recovery_settings_json(&lifecycle::recovery_settings_of(
        raw.as_ref(),
    )))
}

async fn payment_recovery_save(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match payment_recovery_save_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn payment_recovery_save_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read_write",
    )
    .await?;
    let input = parse(body, parse_recovery_settings)?;
    let base = public_origin(state, uri, headers);
    let stored = json!({
        "enabled": input.enabled,
        "steps": input.steps.iter().map(|step| json!({
            "day": step.day,
            "subject": step.subject,
            "heading": step.heading,
            "body": step.body,
            "button_label": step.button_label,
        })).collect::<Vec<_>>(),
        "window_days": input.window_days,
        "include_sandbox": input.include_sandbox,
        "sender_name": input.sender_name.as_deref().filter(|name| !name.trim().is_empty()),
        "link_base": base,
    });
    let days: Vec<i64> = input.steps.iter().map(|step| step.day).collect();
    lifecycle::save_recovery_settings(&client, project_id, &stored, &days).await?;
    let (raw, _) = lifecycle::recovery_project(&client, project_id).await?;
    Ok(recovery_settings_json(&lifecycle::recovery_settings_of(
        raw.as_ref(),
    )))
}

async fn payment_recovery_stats(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match payment_recovery_stats_answer(&state, &project_id, &headers, &query).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn payment_recovery_stats_answer(
    state: &AppState,
    project_id: &str,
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
    let days = match first(query, "days") {
        None => 28,
        Some(raw) => match v2::js_number(raw) {
            Some(value) if value.fract() == 0.0 && (1.0..=365.0).contains(&value) => value as i64,
            _ => {
                return Err(V2Error::param(
                    "days must be a whole number from 1 to 365.",
                    "days",
                ));
            }
        },
    };
    let sandbox = bool_environment(query)?;
    Ok(lifecycle::recovery_stats(&client, project_id, days, sandbox, request_now(state)).await?)
}

fn recovery_case_json(case: &lifecycle::RecoveryCaseRow) -> Value {
    json!({
        "object": "payment_recovery_case",
        "id": case.id,
        "app_user_id": case.original_app_user_id,
        "customer_id": case.customer_id,
        "store": case.store,
        "app_id": case.app_id,
        "product_id": case.product_id,
        "environment": if case.is_sandbox { "sandbox" } else { "production" },
        "status": case.status,
        "detected_at": millis(case.detected_at),
        "grace_period_expires_at": optional_millis(case.grace_expires_at),
        "at_risk_in_usd": case.at_risk_usd,
        "email": case.email,
        "messages_sent": case.messages,
        "next_message_at": if case.status == "open" { optional_millis(case.next_step_at) } else { Value::Null },
        "last_message_at": optional_millis(case.last_sent_at),
        "clicked_at": optional_millis(case.clicked_at),
        "unsubscribed_at": optional_millis(case.unsubscribed_at),
        "skip_reason": case.skip_reason,
        "resolved_at": optional_millis(case.resolved_at),
        "recovered_revenue_in_usd": case.recovered_usd,
        "attributed": case.attributed,
        "lost_reason": case.lost_reason,
    })
}

async fn payment_recovery_cases(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match payment_recovery_cases_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn payment_recovery_cases_answer(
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
    let status = first(query, "status").filter(|value| !value.is_empty());
    if let Some(status) = status
        && !["open", "recovered", "lost"].contains(&status)
    {
        return Err(V2Error::param(
            "status must be open, recovered or lost.",
            "status",
        ));
    }
    let sandbox = bool_environment(query)?;
    let limit = int_query(query, "limit", 20).clamp(1, 100) as usize;
    let starting_after = first(query, "starting_after").filter(|value| !value.is_empty());
    let mut cursor: Option<(DateTime<Utc>, String)> = None;
    if let Some(starting_after) = starting_after {
        let Some(found) = lifecycle::find_case_cursor(&client, project_id, starting_after).await?
        else {
            return Err(V2Error::param(
                "starting_after does not match an object in this list.",
                "starting_after",
            ));
        };
        cursor = Some(found);
    }
    let rows = lifecycle::list_cases(
        &client,
        project_id,
        status,
        sandbox,
        limit + 1,
        cursor.as_ref().map(|(at, id)| (at, id.as_str())),
    )
    .await?;
    let page: Vec<&lifecycle::RecoveryCaseRow> = rows.iter().take(limit).collect();
    let next = (rows.len() > limit)
        .then(|| page.last().map(|case| case.id.clone()))
        .flatten();
    let ids: Vec<String> = page.iter().map(|case| case.customer_id.clone()).collect();
    let named = lifecycle::named_aliases(&client, &ids).await?;
    let items: Vec<Value> = page
        .iter()
        .map(|case| {
            let mut out = recovery_case_json(case);
            if let Some(name) = named.get(&case.customer_id) {
                out["app_user_id"] = json!(name);
            }
            out
        })
        .collect();
    Ok(list_of(uri, query, items, next))
}

/// The copy of an email sent for an app (`winbackEmail` in `apps/server/src/mail/templates.ts`).
pub(crate) struct AppEmail<'a> {
    pub(crate) app_name: &'a str,
    pub(crate) subject: &'a str,
    pub(crate) heading: &'a str,
    /// Paragraphs separated by blank lines.
    pub(crate) body: &'a str,
    pub(crate) button_label: &'a str,
    pub(crate) link_url: &'a str,
    pub(crate) unsubscribe_url: &'a str,
    /// Why the reader got it, before the unsubscribe link.
    pub(crate) reason: &'a str,
}

/// `winbackEmail`: the app's name on top, the heading, the paragraphs, one button, then why the
/// reader got it with an unsubscribe link. No tracking pixel. Only `to` is left to fill in.
pub(crate) fn app_email(mail: &AppEmail<'_>) -> crate::OutgoingMail {
    const INK: &str = "#0A0A0A";
    const BORDER: &str = "#E5E5E5";
    const FG3: &str = "#737373";
    const FONT: &str = "Manrope, -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif";
    let esc = |text: &str| html_escape(text).replace('\'', "&#39;");
    let paragraphs: Vec<&str> = mail
        .body
        .split("\n\n")
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect();
    let mut html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" \
         content=\"width=device-width,initial-scale=1\"><meta name=\"color-scheme\" content=\"light\">\
         <title>{}</title></head><body style=\"margin:0;padding:0;background:#FFFFFF;\">\
         <table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" \
         style=\"background:#FFFFFF;\"><tr><td align=\"center\" style=\"padding:32px 16px;\">\
         <table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" \
         style=\"max-width:520px;font-family:{FONT};\">\
         <tr><td style=\"padding:0 0 20px;font-size:15px;font-weight:600;color:{INK};\">{}</td></tr>\
         <tr><td style=\"border-top:1px solid {BORDER};padding:28px 0 8px;\">\
         <h1 style=\"margin:0 0 16px;font-size:22px;line-height:30px;font-weight:600;\
         letter-spacing:-0.02em;color:{INK};\">{}</h1>",
        esc(mail.subject),
        esc(mail.app_name),
        esc(mail.heading),
    );
    for paragraph in &paragraphs {
        html.push_str(&format!(
            "<p style=\"margin:0 0 16px;font-size:15px;line-height:24px;color:{INK};\">{}</p>",
            esc(paragraph)
        ));
    }
    html.push_str(&format!(
        "<table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" \
         style=\"margin:8px 0 24px;\"><tr><td style=\"background:{INK};\"><a href=\"{}\" \
         style=\"display:inline-block;padding:12px 20px;font-size:13px;font-weight:600;\
         letter-spacing:0.05em;text-transform:uppercase;color:#FFFFFF;text-decoration:none;\">{}</a>\
         </td></tr></table></td></tr><tr><td style=\"border-top:1px solid {BORDER};padding:20px 0 0;\
         font-size:12px;line-height:18px;color:{FG3};\">{} <a href=\"{}\" style=\"color:{FG3};\">\
         Unsubscribe</a></td></tr></table></td></tr></table></body></html>",
        esc(mail.link_url),
        esc(mail.button_label),
        esc(mail.reason),
        esc(mail.unsubscribe_url),
    ));
    let mut text = vec![mail.heading.to_owned(), String::new()];
    for paragraph in &paragraphs {
        text.push((*paragraph).to_owned());
        text.push(String::new());
    }
    text.push(format!("{}: {}", mail.button_label, mail.link_url));
    text.push(String::new());
    text.push("--".to_owned());
    text.push(format!(
        "{} Unsubscribe: {}",
        mail.reason, mail.unsubscribe_url
    ));
    crate::OutgoingMail {
        subject: mail.subject.to_owned(),
        text: text.join("\n"),
        html,
        ..crate::OutgoingMail::default()
    }
}

/// `fill`: `{app}` replaced with the app's name.
fn fill(step: &Value, key: &str, app: &str) -> String {
    step.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .replace("{app}", app)
}

/// `renderStep`: the recovery email of one step, with `{app}` filled in and the case's links.
fn render_step(step: &Value, app: &str, base: &str, token: &str) -> crate::outreach::Rendered {
    let subject = fill(step, "subject", app);
    let heading = fill(step, "heading", app);
    let body = fill(step, "body", app);
    let button = fill(step, "button_label", app);
    let link = format!("{base}/v1/recovery/l/{token}");
    let unsubscribe = format!("{base}/v1/recovery/u/{token}");
    crate::outreach::recovery_email(&crate::outreach::AppMail {
        app_name: app,
        subject: &subject,
        heading: &heading,
        body: &body,
        button_label: &button,
        offer_url: &link,
        unsubscribe_url: &unsubscribe,
        pixel_url: None,
        reason: None,
    })
}

/// `renderFor`: a campaign's win-back email with the send's links.
fn render_for(
    campaign: &lifecycle::WinbackCampaignRow,
    app_name: &str,
    base: &str,
    token: &str,
) -> crate::outreach::Rendered {
    let content = email_of(campaign);
    let text = |key: &str| content.get(key).and_then(Value::as_str).unwrap_or("");
    let name = winback_sender_name(&content, app_name);
    let click = format!("{base}/v1/winback/c/{token}");
    let unsubscribe = format!("{base}/v1/winback/u/{token}");
    let pixel = format!("{base}/v1/winback/o/{token}");
    crate::outreach::winback_email(&crate::outreach::AppMail {
        app_name: &name,
        subject: text("subject"),
        heading: text("heading"),
        body: text("body"),
        button_label: text("button_label"),
        offer_url: &click,
        unsubscribe_url: &unsubscribe,
        pixel_url: campaign.track_opens.then_some(pixel.as_str()),
        reason: None,
    })
}

/// The reply-to address of a project's lifecycle emails: its support address when it is a real one
/// (`isEmailAddress(support.email) && !support.email.endsWith("@example.com")`).
async fn reply_to_of(client: &fr_db::Client, project_id: &str) -> Result<Option<String>, V2Error> {
    let support = lifecycle::support_settings_for(client, project_id).await?;
    Ok(Some(support.email)
        .filter(|email| is_email_address(email) && !email.ends_with("@example.com")))
}

/// RFC 8058 one-click unsubscribe headers for an `https://` link, the shape both mail drivers carry
/// (`oneClickUnsubscribeHeaders` in `apps/server/src/mail/index.ts`, repeated by the Worker and Node
/// adapters). An `http://` link (a local server) gets none: Gmail, Yahoo and Cloudflare Email Service
/// honour https only, and Cloudflare rejects the whole send otherwise. The body link is always there.
fn one_click_unsubscribe_headers(url: &str) -> Vec<(String, String)> {
    if !url.starts_with("https://") {
        return Vec::new();
    }
    vec![
        ("List-Unsubscribe".to_owned(), format!("<{url}>")),
        (
            "List-Unsubscribe-Post".to_owned(),
            "List-Unsubscribe=One-Click".to_owned(),
        ),
    ]
}

/// `trySend`: one lifecycle email with the app's name as the display name (`fromName`) and, when
/// the unsubscribe link is https, its one-click headers. A mailer error is logged and answers
/// false, like a refusal.
async fn send_mail(
    state: &AppState,
    to: &str,
    mail: crate::outreach::Rendered,
    from_name: Option<&str>,
    reply_to: Option<&str>,
    unsubscribe_url: &str,
) -> bool {
    let Some(mailer) = state.mailer() else {
        return false;
    };
    let from_name = from_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let subject = mail.subject.clone();
    let outgoing = crate::OutgoingMail {
        to: to.to_owned(),
        subject: mail.subject,
        text: mail.text,
        html: mail.html,
        reply_to: reply_to.map(str::to_owned),
        headers: one_click_unsubscribe_headers(unsubscribe_url),
        from_name,
        from: None,
    };
    match mailer.send(outgoing).await {
        Ok(accepted) => accepted,
        Err(error) => {
            eprintln!("[mail] sending \"{subject}\" to {to} failed: {error}");
            false
        }
    }
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

async fn payment_recovery_send_test(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match payment_recovery_send_test_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn payment_recovery_send_test_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read_write",
    )
    .await?;
    let value = read_json(body)?;
    let map = value
        .as_object()
        .ok_or_else(|| zod_issue("", "Expected object, received array".to_owned()))?;
    let email = match map.get("email") {
        Some(Value::String(email)) if is_email_address(email) => email.clone(),
        Some(Value::String(_)) => {
            return Err(issue_error(fr_db::zod::Issue::dirty(
                "email",
                "a single email address",
            )));
        }
        Some(other) => {
            return Err(issue_error(fr_db::zod::expected(other, "string", "email")));
        }
        None => {
            return Err(issue_error(fr_db::zod::Issue::new("email", "Required")));
        }
    };
    let step_index = match map.get("step") {
        None => 0i64,
        Some(value) => {
            let Some(number) = value.as_f64() else {
                return Err(issue_error(fr_db::zod::expected(value, "number", "step")));
            };
            if number.fract() != 0.0 || !(0.0..=4.0).contains(&number) {
                return Err(issue_error(fr_db::zod::Issue::dirty(
                    "step",
                    "Number must be greater than or equal to 0",
                )));
            }
            number as i64
        }
    };
    let content = map.get("content");
    let sender_name = match map.get("sender_name") {
        None => None,
        Some(Value::Null) => None,
        Some(Value::String(name)) => {
            if name.trim().chars().count() > 80 {
                return Err(issue_error(fr_db::zod::Issue::dirty(
                    "sender_name",
                    "String must contain at most 80 character(s)",
                )));
            }
            Some(name.clone())
        }
        Some(other) => {
            return Err(issue_error(fr_db::zod::expected(
                other,
                "string",
                "sender_name",
            )));
        }
    };
    if let Some(issue) =
        fr_db::zod::unknown_keys(map, &["email", "step", "content", "sender_name"], "")
    {
        return Err(issue_error(issue));
    }
    let now = request_now(state);
    if !fr_db::rate_limit::hit(
        &client,
        &format!("recovery-test:{project_id}"),
        10,
        3_600_000,
        now,
    )
    .await?
    {
        return Err(V2Error {
            status: StatusCode::TOO_MANY_REQUESTS,
            kind: "rate_limit_error",
            message: "Too many test emails. Try again in an hour.".to_owned(),
            param: None,
            retryable: true,
        });
    }
    let (raw, project_name) = lifecycle::recovery_project(&client, project_id).await?;
    let settings = lifecycle::recovery_settings_of(raw.as_ref());
    let step = match content {
        Some(content) => {
            let parsed =
                fr_db::lifecycle::parse_recovery_step(content, "content").map_err(issue_error)?;
            json!({
                "day": parsed.day,
                "subject": parsed.subject,
                "heading": parsed.heading,
                "body": parsed.body,
                "button_label": parsed.button_label,
            })
        }
        None => settings
            .steps
            .get(step_index as usize)
            .cloned()
            .ok_or_else(|| {
                V2Error::param(format!("There is no step {}.", step_index + 1), "step")
            })?,
    };
    let app_name = match &sender_name {
        Some(name) => name.trim().to_owned(),
        None => settings.sender_name.clone().unwrap_or(project_name.clone()),
    };
    let app_name = if app_name.is_empty() {
        project_name
    } else {
        app_name
    };
    // The same layout, sender name and one-click headers as a real send, with links that match no
    // case (`routes/v2/payment-recovery.ts`).
    let base = public_origin(state, uri, headers);
    let mut mail = render_step(&step, &app_name, &base, TEST_EMAIL_TOKEN);
    mail.subject = format!("[Test] {}", mail.subject);
    let unsubscribe = format!("{base}/v1/recovery/u/{TEST_EMAIL_TOKEN}");
    let sent = send_mail(state, &email, mail, Some(&app_name), None, &unsubscribe).await;
    if !sent {
        return Err(V2Error {
            status: StatusCode::BAD_GATEWAY,
            kind: "server_error",
            message: "The mailer did not accept the test email. Check the server's mail settings."
                .to_owned(),
            param: None,
            retryable: true,
        });
    }
    Ok(json!({
        "object": "payment_recovery_test",
        "sent_to": email,
        "step": step_index,
    }))
}

async fn payment_recovery_run(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match payment_recovery_run_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn payment_recovery_run_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    _query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read_write",
    )
    .await?;
    let (raw, _) = lifecycle::recovery_project(&client, project_id).await?;
    let settings = lifecycle::recovery_settings_of(raw.as_ref());
    if !settings.enabled {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            "Turn payment recovery on before sending.",
        ));
    }
    let now = request_now(state);
    let base = public_origin(state, uri, headers);
    let run = run_payment_recovery(state, &client, now, Some(&base), Some(project_id), 500).await?;
    Ok(json!({
        "object": "payment_recovery_run",
        "sent": run.sent,
        "failed": run.failed,
        "skipped": run.skipped,
        "closed": run.closed,
    }))
}

/// Recovery emails per tick (`SENDS_PER_TICK` in `services/payment-recovery.ts`).
pub(crate) const RECOVERY_SENDS_PER_TICK: i64 = 100;
/// Recovery emails one project may send in 24 hours (`PROJECT_DAILY_MAX`).
const RECOVERY_PROJECT_DAILY_MAX: i64 = 2_000;
const DAY_MS: i64 = 86_400_000;

/// What one payment recovery run did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct RecoveryRun {
    pub sent: usize,
    pub failed: usize,
    pub skipped: usize,
    pub closed: usize,
}

/// `runPaymentRecovery`: closes the open cases whose window passed, then sends the due steps of
/// projects with recovery on, nearest first and at most `limit`. Cases of a project at its daily
/// cap, or without an address for links, are not picked, so they never hold back other projects.
/// `public_url` is the server's address (or, for "Run now", the request's origin); without it a
/// project's saved `link_base` is used. `only_project` runs one project ("Run now").
pub(crate) async fn run_payment_recovery(
    state: &AppState,
    client: &fr_db::Client,
    now: DateTime<Utc>,
    public_url: Option<&str>,
    only_project: Option<&str>,
    limit: i64,
) -> Result<RecoveryRun, V2Error> {
    let mut run = RecoveryRun {
        closed: lifecycle::close_expired_cases_of(client, only_project, now).await?,
        ..RecoveryRun::default()
    };
    let due = lifecycle::due_recovery_cases(
        client,
        now,
        RECOVERY_PROJECT_DAILY_MAX,
        public_url.is_some(),
        only_project,
        limit,
    )
    .await?;
    let mut reply_tos: HashMap<String, Option<String>> = HashMap::new();
    for row in due {
        let settings = lifecycle::recovery_settings_of(row.settings.as_ref());
        let Some(base) = public_url
            .map(str::to_owned)
            .or_else(|| settings.link_base.clone().filter(|base| !base.is_empty()))
        else {
            run.skipped += 1;
            continue;
        };
        let base = base.trim_end_matches('/').to_owned();
        if !reply_tos.contains_key(&row.project_id) {
            let reply_to = reply_to_of(client, &row.project_id).await?;
            reply_tos.insert(row.project_id.clone(), reply_to);
        }
        let reply_to = reply_tos.get(&row.project_id).cloned().flatten();
        match send_due_step(
            state,
            client,
            &row,
            &settings,
            &base,
            reply_to.as_deref(),
            now,
        )
        .await
        {
            Ok(StepOutcome::Sent) => run.sent += 1,
            Ok(StepOutcome::Failed) => run.failed += 1,
            Ok(StepOutcome::Skipped | StepOutcome::Capped) => run.skipped += 1,
            Err(error) => {
                eprintln!(
                    "payment recovery: case {} failed: {}",
                    row.case.id, error.message
                );
                run.failed += 1;
            }
        }
    }
    Ok(run)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepOutcome {
    Sent,
    Failed,
    Skipped,
    Capped,
}

/// `sendDueStep`: the latest step whose day has come (earlier ones never sent are skipped). The
/// case is claimed first, so two ticks never send the same step; then a settled issue, a missing
/// address or an unsubscribe stops it.
async fn send_due_step(
    state: &AppState,
    client: &fr_db::Client,
    row: &lifecycle::DueCase,
    settings: &lifecycle::RecoverySettings,
    base: &str,
    reply_to: Option<&str>,
    now: DateTime<Utc>,
) -> Result<StepOutcome, V2Error> {
    let case = &row.case;
    let day_ago = now - chrono::Duration::milliseconds(DAY_MS);
    if lifecycle::recovery_sent_since(client, &row.project_id, day_ago).await?
        >= RECOVERY_PROJECT_DAILY_MAX
    {
        return Ok(StepOutcome::Capped);
    }
    let due_at = |step: i32| -> Option<DateTime<Utc>> {
        settings
            .steps
            .get(usize::try_from(step).ok()?)
            .map(|value| value.get("day").and_then(Value::as_i64).unwrap_or(0))
            .map(|day| case.detected_at + chrono::Duration::milliseconds(day * DAY_MS))
    };
    let mut step = case.steps_sent;
    while due_at(step + 1).is_some_and(|at| at <= now) {
        step += 1;
    }
    let next = due_at(step + 1);
    // `claim_case_step` stores `steps_sent + 1`; the claimed step is the latest due one.
    if !lifecycle::claim_case_step_to(client, &case.id, case.steps_sent, step + 1, next, now)
        .await?
    {
        return Ok(StepOutcome::Skipped);
    }
    // The store may have settled the issue since the case opened; nothing goes out then.
    let open = match &case.subscription_id {
        Some(subscription_id) => lifecycle::case_subscription_open(client, subscription_id).await?,
        None => false,
    };
    if !open {
        lifecycle::skip_case(client, &case.id, "issue_cleared", true, now).await?;
        return Ok(StepOutcome::Skipped);
    }
    let email = match case
        .email
        .as_deref()
        .filter(|email| is_email_address(email))
    {
        Some(email) => Some(email.to_owned()),
        None => lifecycle::case_email_attribute(client, &case.customer_id)
            .await?
            .map(|email| email.trim().to_owned())
            .filter(|email| is_email_address(email)),
    };
    // A Stripe customer without an `$email`: the Stripe customer's address (`emailFor`).
    let email = match (email, row.app_id.as_deref()) {
        (Some(email), _) => Some(email),
        (None, Some(app_id)) if case.store == "stripe" => {
            crate::pay::lifecycle_public::stripe_customer_email(
                state,
                client,
                &row.project_id,
                app_id,
                &row.store_key,
            )
            .await
        }
        (None, _) => None,
    };
    let Some(email) = email else {
        lifecycle::skip_case(client, &case.id, "no_email", false, now).await?;
        return Ok(StepOutcome::Skipped);
    };
    if case.unsubscribed_at.is_some()
        || lifecycle::email_suppressed(client, &row.project_id, &email).await?
    {
        lifecycle::skip_case(client, &case.id, "unsubscribed", true, now).await?;
        return Ok(StepOutcome::Skipped);
    }
    let app_name = settings
        .sender_name
        .clone()
        .unwrap_or_else(|| row.project_name.clone());
    let Some(step_value) = settings.steps.get(step as usize) else {
        return Ok(StepOutcome::Skipped);
    };
    let mail = render_step(step_value, &app_name, base, &case.token);
    let unsubscribe = format!("{base}/v1/recovery/u/{}", case.token);
    let ok = send_mail(state, &email, mail, Some(&app_name), reply_to, &unsubscribe).await;
    lifecycle::record_recovery_message(
        client,
        &fr_core::ids::new_id("rcm_", 16, &crate::apps::random_bytes()?),
        &case.id,
        &row.project_id,
        step,
        &email,
        now,
        (!ok).then_some("The mailer did not accept the email."),
    )
    .await?;
    lifecycle::finish_case_send(
        client,
        &lifecycle::CaseSent {
            case_id: &case.id,
            email: &email,
            ok,
            first_sent_at: case.first_sent_at,
            now,
        },
    )
    .await?;
    Ok(if ok {
        StepOutcome::Sent
    } else {
        StepOutcome::Failed
    })
}

// ---- Win-back campaigns --------------------------------------------------------------------

fn audience_of(campaign: &lifecycle::WinbackCampaignRow) -> WinbackAudience {
    audience_from(&campaign.audience)
}

/// A campaign's audience from its stored JSON (also a stored `winback` count's spec).
pub(crate) fn audience_from(value: &Value) -> WinbackAudience {
    let raw = value.as_object();
    WinbackAudience {
        churned_min_days: raw
            .and_then(|raw| raw.get("churned_min_days"))
            .and_then(Value::as_i64)
            .unwrap_or(lifecycle::DEFAULT_CHURNED_MIN_DAYS),
        churned_max_days: raw
            .and_then(|raw| raw.get("churned_max_days"))
            .and_then(Value::as_i64)
            .unwrap_or(lifecycle::DEFAULT_CHURNED_MAX_DAYS),
        product_ids: raw
            .and_then(|raw| raw.get("product_ids"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        stores: raw
            .and_then(|raw| raw.get("stores"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        audience_id: raw
            .and_then(|raw| raw.get("audience_id"))
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

fn audience_json(audience: &WinbackAudience) -> Value {
    json!({
        "churned_min_days": audience.churned_min_days,
        "churned_max_days": audience.churned_max_days,
        "product_ids": audience.product_ids,
        "stores": audience.stores,
        "audience_id": audience.audience_id,
    })
}

fn email_of(campaign: &lifecycle::WinbackCampaignRow) -> Value {
    let mut email = campaign.email.as_object().cloned().unwrap_or_default();
    email.remove("link_base");
    Value::Object(email)
}

/// The token in a test email's unsubscribe link: it matches no send, and its unsubscribe page says
/// nothing changed (`TEST_EMAIL_TOKEN` in `services/winback.ts`).
const TEST_EMAIL_TOKEN: &str = "test-email-preview-token";

/// The win-back sender's display name: the campaign's, else the project's
/// (`emailOf(c).sender_name?.trim() || project?.name` in `services/winback.ts`).
fn winback_sender_name(content: &Value, project_name: &str) -> String {
    content
        .get("sender_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| project_name.to_owned())
}

fn offer_of(campaign: &lifecycle::WinbackCampaignRow) -> Value {
    campaign.offer.clone()
}

fn stats_json(stats: &lifecycle::CampaignStats) -> Value {
    json!({
        "sent": stats.sent,
        "failed": stats.failed,
        "opened": stats.opened,
        "clicked": stats.clicked,
        "unsubscribed": stats.unsubscribed,
        "reactivated": stats.reactivated,
        "reactivated_revenue_in_usd": stats.reactivated_revenue_cents as f64 / 100.0,
    })
}

fn campaign_json(
    campaign: &lifecycle::WinbackCampaignRow,
    stats: Option<&lifecycle::CampaignStats>,
) -> Value {
    let mut out = json!({
        "object": "winback_campaign",
        "id": campaign.id,
        "name": campaign.name,
        "status": campaign.status,
        "audience": audience_json(&audience_of(campaign)),
        "email": email_of(campaign),
        "offer": offer_of(campaign),
        "send_hour_utc": campaign.send_hour_utc,
        "track_opens": campaign.track_opens,
        "last_run_at": optional_millis(campaign.last_run_at),
        "created_at": millis(campaign.created_at),
        "updated_at": optional_millis(campaign.updated_at),
    });
    if let Some(stats) = stats {
        out["stats"] = stats_json(stats);
    }
    out
}

async fn winback_stats(
    client: &fr_db::Client,
    id: &str,
) -> Result<lifecycle::CampaignStats, V2Error> {
    let mut stats = lifecycle::campaign_stats(client, &[id.to_owned()]).await?;
    Ok(stats.remove(id).unwrap_or_default())
}

async fn check_audience(
    client: &fr_db::Client,
    project_id: &str,
    audience: Option<&WinbackAudience>,
) -> Result<(), V2Error> {
    let Some(audience_id) = audience.and_then(|audience| audience.audience_id.as_ref()) else {
        return Ok(());
    };
    if fr_db::audiences::find(client, project_id, audience_id)
        .await?
        .is_none()
    {
        return Err(V2Error::param(
            "audience.audience_id: no such audience in this project.",
            "audience.audience_id",
        ));
    }
    Ok(())
}

async fn winback_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match winback_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn winback_list_answer(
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
        "project_configuration:projects:read",
    )
    .await?;
    let rows = lifecycle::winback_campaigns(&client, project_id).await?;
    let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    let stats = lifecycle::campaign_stats(&client, &ids).await?;
    Ok(list_of(
        uri,
        query,
        rows.iter()
            .map(|row| campaign_json(row, stats.get(&row.id)))
            .collect(),
        None,
    ))
}

async fn winback_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match winback_create_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => created(body),
        Err(error) => error.into_response(),
    }
}

async fn winback_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read_write",
    )
    .await?;
    let input = parse(body, parse_campaign)?;
    check_audience(&client, project_id, input.audience.as_ref()).await?;
    let base = public_origin(state, uri, headers);
    let audience = input
        .audience
        .as_ref()
        .map(audience_json)
        .unwrap_or_else(|| {
            json!({
                "churned_min_days": lifecycle::DEFAULT_CHURNED_MIN_DAYS,
                "churned_max_days": lifecycle::DEFAULT_CHURNED_MAX_DAYS,
                "product_ids": [],
                "stores": [],
                "audience_id": null,
            })
        });
    let email = json!({
        "subject": input.email.subject,
        "heading": input.email.heading,
        "body": input.email.body,
        "button_label": input.email.button_label,
        "sender_name": input.email.sender_name,
        "link_base": base,
    });
    let offer = json!({ "type": input.offer.kind, "url": input.offer.url });
    let campaign = lifecycle::insert_campaign(
        &client,
        &lifecycle::NewCampaign {
            id: &fr_core::ids::new_id("wbc_", 12, &crate::apps::random_bytes()?),
            project_id,
            name: &input.name,
            status: &input.status,
            audience: &audience,
            email: &email,
            offer: &offer,
            send_hour_utc: i32::try_from(input.send_hour_utc).unwrap_or(16),
            track_opens: input.track_opens,
            created_at: request_now(state),
        },
    )
    .await?;
    Ok(campaign_json(
        &campaign,
        Some(&winback_stats(&client, &campaign.id).await?),
    ))
}

async fn winback_detail(
    State(state): State<AppState>,
    Path((project_id, campaign_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match winback_detail_answer(&state, &project_id, &campaign_id, &headers).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn winback_detail_answer(
    state: &AppState,
    project_id: &str,
    campaign_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read",
    )
    .await?;
    let Some(campaign) = lifecycle::find_campaign(&client, project_id, campaign_id).await? else {
        return Err(not_found("Win-back campaign"));
    };
    let sends = lifecycle::recent_sends(&client, campaign_id).await?;
    let mut out = campaign_json(
        &campaign,
        Some(&winback_stats(&client, &campaign.id).await?),
    );
    out["recent_sends"] = Value::Array(
        sends
            .iter()
            .map(|send| {
                json!({
                    "object": "winback_send",
                    "id": send.id,
                    "email": send.email,
                    "sent_at": millis(send.sent_at),
                    "opened_at": optional_millis(send.opened_at),
                    "clicked_at": optional_millis(send.clicked_at),
                    "unsubscribed_at": optional_millis(send.unsubscribed_at),
                    "error": send.error,
                })
            })
            .collect(),
    );
    Ok(out)
}

async fn winback_update(
    State(state): State<AppState>,
    Path((project_id, campaign_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match winback_update_answer(&state, &project_id, &campaign_id, &headers, &uri, &body).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn winback_update_answer(
    state: &AppState,
    project_id: &str,
    campaign_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read_write",
    )
    .await?;
    let Some(campaign) = lifecycle::find_campaign(&client, project_id, campaign_id).await? else {
        return Err(not_found("Win-back campaign"));
    };
    let input: CampaignPatchInput = parse(body, parse_campaign_update)?;
    check_audience(&client, project_id, input.audience.as_ref()).await?;
    let base = public_origin(state, uri, headers);
    let makes_active = input.status.as_deref() == Some("active");
    let email = if input.email.is_some() || makes_active {
        let mut email = campaign.email.as_object().cloned().unwrap_or_default();
        if let Some(next) = &input.email {
            email.insert("subject".to_owned(), json!(next.subject));
            email.insert("heading".to_owned(), json!(next.heading));
            email.insert("body".to_owned(), json!(next.body));
            email.insert("button_label".to_owned(), json!(next.button_label));
            email.insert("sender_name".to_owned(), json!(next.sender_name));
        }
        email.insert("link_base".to_owned(), json!(base));
        Some(Value::Object(email))
    } else {
        None
    };
    let patch = CampaignPatch {
        name: input.name,
        status: input.status,
        audience: input.audience.as_ref().map(audience_json),
        email,
        offer: input
            .offer
            .as_ref()
            .map(|offer| json!({ "type": offer.kind, "url": offer.url })),
        send_hour_utc: input
            .send_hour_utc
            .map(|hour| i32::try_from(hour).unwrap_or(16)),
        track_opens: input.track_opens,
    };
    let campaign =
        lifecycle::update_campaign(&client, campaign_id, &patch, request_now(state)).await?;
    Ok(campaign_json(
        &campaign,
        Some(&winback_stats(&client, &campaign.id).await?),
    ))
}

async fn winback_delete(
    State(state): State<AppState>,
    Path((project_id, campaign_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match winback_delete_answer(&state, &project_id, &campaign_id, &headers).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn winback_delete_answer(
    state: &AppState,
    project_id: &str,
    campaign_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read_write",
    )
    .await?;
    let Some(campaign) = lifecycle::find_campaign(&client, project_id, campaign_id).await? else {
        return Err(not_found("Win-back campaign"));
    };
    lifecycle::delete_campaign(&client, campaign_id).await?;
    Ok(json!({
        "object": "winback_campaign",
        "id": campaign.id,
        "deleted_at": millis(request_now(state)),
    }))
}

/// What a win-back run/preview needs to know about one campaign.
struct Candidates {
    list: Vec<Candidate>,
    complete: bool,
}

pub(crate) struct Candidate {
    customer_id: String,
    app_user_id: String,
    email: String,
    churned_at: i64,
    product_id: String,
    store: String,
    bundle_id: Option<String>,
}

pub(crate) fn candidate_for(
    scan: &fr_db::customers::ScanCustomer,
    audience: &WinbackAudience,
    now: DateTime<Utc>,
    suppressed: &HashSet<String>,
    already_sent: &HashSet<String>,
    audience_rules: Option<&Value>,
    bundle_ids: &BTreeMap<String, Option<String>>,
) -> Option<Candidate> {
    let email = scan.email()?;
    if !is_email_address(email)
        || suppressed.contains(&email.to_lowercase())
        || already_sent.contains(&scan.customer.id)
    {
        return None;
    }
    let production: Vec<&fr_db::models::SubscriptionRow> = scan
        .subscriptions
        .iter()
        .filter(|subscription| subscription.store != "promotional" && !subscription.is_sandbox)
        .collect();
    if production.is_empty() {
        return None;
    }
    let active = |subscription: &fr_db::models::SubscriptionRow| {
        subscription.refunded_at.is_none()
            && (subscription.expires_date.is_none()
                || subscription.expires_date.is_some_and(|date| date > now)
                || subscription
                    .grace_period_expires_date
                    .is_some_and(|date| date > now))
    };
    if production.iter().any(|subscription| active(subscription)) {
        return None;
    }
    // Access ended at the refund, or else at expiry; the latest ending is when the customer churned.
    let ended = |subscription: &fr_db::models::SubscriptionRow| match (
        subscription.refunded_at,
        subscription.expires_date,
    ) {
        (Some(refunded), Some(expires)) if refunded < expires => Some(refunded),
        (_, Some(expires)) => Some(expires),
        _ => None,
    };
    let mut sorted: Vec<(&fr_db::models::SubscriptionRow, DateTime<Utc>)> = production
        .iter()
        .filter_map(|subscription| ended(subscription).map(|date| (*subscription, date)))
        .collect();
    sorted.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    let (last, churned) = sorted.first().copied()?;
    let age = now.timestamp_millis() - churned.timestamp_millis();
    if age < audience.churned_min_days * 86_400_000 || age > audience.churned_max_days * 86_400_000
    {
        return None;
    }
    if !audience.product_ids.is_empty() && !audience.product_ids.contains(&last.product_identifier)
    {
        return None;
    }
    if !audience.stores.is_empty() && !audience.stores.contains(&last.store) {
        return None;
    }
    if let Some(rules) = audience_rules {
        let parsed = fr_db::audiences::parse_rules(rules).ok()?;
        if !parsed.groups.is_empty() && !rules_match(&scan.context, &parsed, now.timestamp_millis())
        {
            return None;
        }
    }
    Some(Candidate {
        customer_id: scan.customer.id.clone(),
        app_user_id: scan.display_app_user_id(),
        email: email.to_owned(),
        churned_at: churned.timestamp_millis(),
        product_id: last.product_identifier.clone(),
        store: last.store.clone(),
        bundle_id: last
            .app_id
            .as_ref()
            .and_then(|app_id| bundle_ids.get(app_id).cloned().flatten()),
    })
}

async fn candidates_for(
    client: &fr_db::Client,
    project_id: &str,
    campaign: &lifecycle::WinbackCampaignRow,
    now: DateTime<Utc>,
    max: Option<usize>,
    sendable: bool,
) -> Result<Candidates, V2Error> {
    let audience = audience_of(campaign);
    let suppressed = lifecycle::suppressed_emails(client, project_id).await?;
    let already_sent = lifecycle::campaign_sent_customers(client, &campaign.id).await?;
    let bundle_ids = lifecycle::bundle_ids(client, project_id).await?;
    let rules = campaign_rules(client, project_id, &audience).await?;
    let offer = offer_of(campaign);
    let mut found = Vec::new();
    let mut complete = true;
    let mut after: Option<String> = None;
    'pages: loop {
        let page =
            fr_db::customers::scan_page(client, project_id, now, after.as_deref(), 500).await?;
        if page.is_empty() {
            break;
        }
        for scan in &page {
            let Some(candidate) = candidate_for(
                scan,
                &audience,
                now,
                &suppressed,
                &already_sent,
                rules.as_ref(),
                &bundle_ids,
            ) else {
                continue;
            };
            if sendable && offer_url_for(&offer, &candidate).is_none() {
                continue;
            }
            found.push(candidate);
            if max.is_some_and(|max| found.len() >= max) {
                complete = false;
                break 'pages;
            }
        }
        after = page.last().map(|scan| scan.customer.id.clone());
        if page.len() < 500 {
            break;
        }
    }
    Ok(Candidates {
        list: found,
        complete,
    })
}

/// The saved audience's rules of a campaign; a deleted audience matches no one.
async fn campaign_rules(
    client: &fr_db::Client,
    project_id: &str,
    audience: &WinbackAudience,
) -> Result<Option<Value>, V2Error> {
    let Some(audience_id) = &audience.audience_id else {
        return Ok(None);
    };
    Ok(fr_db::audiences::find(client, project_id, audience_id)
        .await?
        .map(|row| row.rules)
        .or_else(|| {
            Some(json!({
                "groups": [{ "conditions": [{
                    "field": "customerId",
                    "operator": "is",
                    "value": "$FullRevenue:deleted-audience",
                }] }],
            }))
        }))
}

/// `specOf`: what a campaign's eligible count depends on (`WinbackCountSpec`).
async fn winback_count_spec(
    client: &fr_db::Client,
    project_id: &str,
    campaign: &lifecycle::WinbackCampaignRow,
) -> Result<Value, V2Error> {
    let audience = audience_of(campaign);
    let rules = campaign_rules(client, project_id, &audience).await?;
    Ok(json!({
        "campaign_id": campaign.id,
        "audience": audience_json(&audience),
        "audience_rules": rules,
    }))
}

fn offer_url_for(offer: &Value, candidate: &Candidate) -> Option<String> {
    if offer.get("type").and_then(Value::as_str) == Some("url") {
        return offer.get("url").and_then(Value::as_str).map(str::to_owned);
    }
    if candidate.store == "app_store" || candidate.store == "mac_app_store" {
        return Some("https://apps.apple.com/account/subscriptions".to_owned());
    }
    if candidate.store == "play_store"
        && let Some(bundle_id) = &candidate.bundle_id
    {
        let sku = candidate.product_id.split(':').next().unwrap_or("");
        return Some(format!(
            "https://play.google.com/store/account/subscriptions?sku={}&package={}",
            v2::encode_uri_component(sku),
            v2::encode_uri_component(bundle_id)
        ));
    }
    offer.get("url").and_then(Value::as_str).map(str::to_owned)
}

async fn winback_preview(
    State(state): State<AppState>,
    Path((project_id, campaign_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match winback_preview_answer(&state, &project_id, &campaign_id, &headers).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn winback_preview_answer(
    state: &AppState,
    project_id: &str,
    campaign_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read",
    )
    .await?;
    let Some(campaign) = lifecycle::find_campaign(&client, project_id, campaign_id).await? else {
        return Err(not_found("Win-back campaign"));
    };
    let now = request_now(state);
    // Exact over every customer: counted now in a small project, by the tick in a large one
    // (`customer_counts`), whose sample is then the first ten candidates found.
    let spec = winback_count_spec(&client, project_id, &campaign).await?;
    let stored =
        crate::customer_counts::stored_count(state, &client, project_id, "winback", &spec, now)
            .await?;
    let found = candidates_for(
        &client,
        project_id,
        &campaign,
        now,
        stored.as_ref().map(|_| 10),
        false,
    )
    .await?;
    let (eligible, is_counting, counted_at) = match &stored {
        None => (json!(found.list.len()), false, json!(millis(now))),
        Some(stored) => (
            stored
                .result
                .as_ref()
                .and_then(|result| result.get("eligible").cloned())
                .unwrap_or(json!(0)),
            stored.counting(),
            stored.counted_at_json(),
        ),
    };
    let sample: Vec<Value> = found
        .list
        .iter()
        .take(10)
        .map(|candidate| {
            json!({
                "app_user_id": candidate.app_user_id,
                "email": candidate.email,
                "churned_at": candidate.churned_at,
                "product_id": candidate.product_id,
                "store": candidate.store,
            })
        })
        .collect();
    Ok(json!({
        "object": "winback_preview",
        "eligible": eligible,
        "is_approximate": false,
        "is_counting": is_counting,
        "counted_at": counted_at,
        "sample": sample,
    }))
}

async fn winback_send_test(
    State(state): State<AppState>,
    Path((project_id, campaign_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match winback_send_test_answer(&state, &project_id, &campaign_id, &headers, &uri, &body).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn winback_send_test_answer(
    state: &AppState,
    project_id: &str,
    campaign_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read_write",
    )
    .await?;
    let Some(campaign) = lifecycle::find_campaign(&client, project_id, campaign_id).await? else {
        return Err(not_found("Win-back campaign"));
    };
    let value = read_json(body)?;
    let map = value
        .as_object()
        .ok_or_else(|| zod_issue("", "Expected object, received array".to_owned()))?;
    let email = match map.get("email") {
        Some(Value::String(email)) if is_email_address(email) => email.clone(),
        Some(Value::String(_)) => {
            return Err(issue_error(fr_db::zod::Issue::dirty(
                "email",
                "a single email address",
            )));
        }
        Some(other) => return Err(issue_error(fr_db::zod::expected(other, "string", "email"))),
        None => return Err(issue_error(fr_db::zod::Issue::new("email", "Required"))),
    };
    if let Some(issue) = fr_db::zod::unknown_keys(map, &["email"], "") {
        return Err(issue_error(issue));
    }
    let now = request_now(state);
    if !fr_db::rate_limit::hit(
        &client,
        &format!("winback-test:{}", campaign.project_id),
        10,
        3_600_000,
        now,
    )
    .await?
    {
        return Err(V2Error {
            status: StatusCode::TOO_MANY_REQUESTS,
            kind: "rate_limit_error",
            message: "Too many test emails. Try again in an hour.".to_owned(),
            param: None,
            retryable: true,
        });
    }
    // The same layout, sender name and one-click headers as a real send, so the test shows what
    // mail providers see (`routes/v2/winback.ts`).
    let base = public_origin(state, uri, headers);
    let project_name = lifecycle::project_name(&client, project_id).await?;
    let content = email_of(&campaign);
    let app_name = winback_sender_name(&content, &project_name);
    let mut mail = render_for(&campaign, &project_name, &base, TEST_EMAIL_TOKEN);
    mail.subject = format!("[Test] {}", mail.subject);
    let unsubscribe = format!("{base}/v1/winback/u/{TEST_EMAIL_TOKEN}");
    let sent = send_mail(state, &email, mail, Some(&app_name), None, &unsubscribe).await;
    if !sent {
        return Err(V2Error {
            status: StatusCode::BAD_GATEWAY,
            kind: "server_error",
            message: "The mailer did not accept the test email. Check the server's mail settings."
                .to_owned(),
            param: None,
            retryable: true,
        });
    }
    Ok(json!({ "object": "winback_test", "sent_to": email }))
}

async fn winback_run(
    State(state): State<AppState>,
    Path((project_id, campaign_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match winback_run_answer(&state, &project_id, &campaign_id, &headers, &uri).await {
        Ok(body) => ok(body),
        Err(error) => error.into_response(),
    }
}

async fn winback_run_answer(
    state: &AppState,
    project_id: &str,
    campaign_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read_write",
    )
    .await?;
    let Some(campaign) = lifecycle::find_campaign(&client, project_id, campaign_id).await? else {
        return Err(not_found("Win-back campaign"));
    };
    if campaign.status != "active" {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            "Start the campaign before sending it.",
        ));
    }
    let now = request_now(state);
    let base = public_origin(state, uri, headers);
    let run = run_campaign(state, &client, &campaign, &base, WINBACK_MAX_PER_RUN, now).await?;
    lifecycle::mark_campaign_run(&client, &campaign.id, now).await?;
    Ok(json!({
        "object": "winback_run",
        "sent": run.sent,
        "failed": run.failed,
        "skipped": run.skipped,
    }))
}

/// A campaign's emails per day (`MAX_PER_RUN` in `services/winback.ts`).
const WINBACK_MAX_PER_RUN: i64 = 500;
/// Win-back emails per tick, over every campaign (`SENDS_PER_TICK`).
const WINBACK_SENDS_PER_TICK: i64 = 100;
/// Campaigns one tick looks at (`CAMPAIGNS_PER_TICK`).
const WINBACK_CAMPAIGNS_PER_TICK: usize = 5;
/// Win-back emails one project may send in 24 hours (`PROJECT_DAILY_MAX`).
const WINBACK_PROJECT_DAILY_MAX: i64 = 2_000;

/// What one campaign run did; `done` is false when candidates are left for a later run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct CampaignRun {
    pub sent: i64,
    pub failed: i64,
    pub skipped: i64,
    pub done: bool,
}

/// `runCampaign`: emails up to `limit` candidates (sent or failed; candidates without an offer link
/// are skipped). Each customer gets a campaign's email at most once: the send row is inserted
/// before the email goes out.
pub(crate) async fn run_campaign(
    state: &AppState,
    client: &fr_db::Client,
    campaign: &lifecycle::WinbackCampaignRow,
    base: &str,
    limit: i64,
    now: DateTime<Utc>,
) -> Result<CampaignRun, V2Error> {
    let project_id = campaign.project_id.as_str();
    let project_name = lifecycle::project_name(client, project_id).await?;
    let project_name = if project_name.is_empty() {
        "Your app".to_owned()
    } else {
        project_name
    };
    let reply_to = reply_to_of(client, project_id).await?;
    let app_name = winback_sender_name(&email_of(campaign), &project_name);
    let since = now - chrono::Duration::milliseconds(DAY_MS);
    let already = lifecycle::project_sends_since(client, project_id, since).await?;
    let limit = limit.min(WINBACK_PROJECT_DAILY_MAX - already);
    // Reads the project only until this run's emails are found (a large project is never read
    // whole in one tick).
    let found = if limit > 0 {
        candidates_for(
            client,
            project_id,
            campaign,
            now,
            Some(limit as usize),
            true,
        )
        .await?
    } else {
        Candidates {
            list: Vec::new(),
            complete: true,
        }
    };
    let offer = offer_of(campaign);
    let mut run = CampaignRun::default();
    let mut looked = 0;
    for candidate in &found.list {
        if run.sent + run.failed >= limit {
            break;
        }
        looked += 1;
        let Some(offer_url) = offer_url_for(&offer, candidate) else {
            run.skipped += 1;
            continue;
        };
        let token = random_token()?;
        let send_id = fr_core::ids::new_id("wbs_", 16, &crate::apps::random_bytes()?);
        if !lifecycle::insert_send(
            client,
            &lifecycle::NewSend {
                id: &send_id,
                campaign_id: &campaign.id,
                project_id,
                customer_id: &candidate.customer_id,
                email: &candidate.email,
                token: &token,
                offer_url: &offer_url,
                sent_at: now,
            },
        )
        .await?
        {
            run.skipped += 1;
            continue;
        }
        let mail = render_for(campaign, &project_name, base, &token);
        let unsubscribe = format!("{base}/v1/winback/u/{token}");
        let ok = send_mail(
            state,
            &candidate.email,
            mail,
            Some(&app_name),
            reply_to.as_deref(),
            &unsubscribe,
        )
        .await;
        if ok {
            run.sent += 1;
        } else {
            run.failed += 1;
            lifecycle::fail_send(client, &send_id).await?;
        }
    }
    run.done = limit <= 0 || (found.complete && looked >= found.list.len());
    Ok(run)
}

/// `runDueCampaigns`: active campaigns run once a day, at or after their UTC hour. A run with more
/// candidates than the tick's budget goes on in the next ticks, until everyone eligible got the
/// email or the campaign sent [`WINBACK_MAX_PER_RUN`] that day. Returns the emails sent.
pub(crate) async fn run_due_campaigns(
    state: &AppState,
    client: &fr_db::Client,
    now: DateTime<Utc>,
) -> Result<i64, V2Error> {
    let active = lifecycle::active_campaigns(client).await?;
    let mut total = 0;
    let mut budget = WINBACK_SENDS_PER_TICK;
    let mut looked = 0;
    for campaign in active {
        if budget <= 0 || looked >= WINBACK_CAMPAIGNS_PER_TICK {
            break;
        }
        let Some(slot) = now
            .date_naive()
            .and_hms_opt(u32::try_from(campaign.send_hour_utc).unwrap_or(0), 0, 0)
            .map(|slot| slot.and_utc())
        else {
            continue;
        };
        if now < slot || campaign.last_run_at.is_some_and(|last| last >= slot) {
            continue;
        }
        let base = state.public_url().map(str::to_owned).or_else(|| {
            campaign
                .email
                .get("link_base")
                .and_then(Value::as_str)
                .filter(|base| !base.is_empty())
                .map(str::to_owned)
        });
        let Some(base) = base else {
            continue;
        };
        let base = base.trim_end_matches('/').to_owned();
        looked += 1;
        let outcome = async {
            let sent_today = lifecycle::campaign_sends_since(client, &campaign.id, slot).await?;
            let left = WINBACK_MAX_PER_RUN - sent_today;
            if left <= 0 {
                return Ok::<_, V2Error>(None);
            }
            Ok(Some((
                run_campaign(state, client, &campaign, &base, budget.min(left), now).await?,
                left,
            )))
        }
        .await;
        let finish = match outcome {
            Ok(None) => true,
            Ok(Some((run, left))) => {
                budget -= run.sent + run.failed;
                total += run.sent;
                run.done || run.sent + run.failed >= left
            }
            Err(error) => {
                eprintln!(
                    "win-back campaign {} failed: {}",
                    campaign.id, error.message
                );
                true
            }
        };
        if finish {
            lifecycle::mark_campaign_run(client, &campaign.id, now).await?;
        }
    }
    Ok(total)
}

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod tests;

fn random_token() -> Result<String, V2Error> {
    use base64::Engine;
    let bytes = crate::apps::random_bytes()?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}
