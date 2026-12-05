//! The Overview across every project the signed-in person may read (`GET /v2/overview`) and the
//! transactions behind it (`GET /v2/overview/transactions`).
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/account-overview.ts` (`sumOverview`, `sumHistories`,
//!   `accessibleProjects`, `projectOf`, the two handlers and their parameters);
//! - `apps/server/src/routes/v2/metrics.ts` (`METRICS`) and `services/metric-history.ts`
//!   (`HISTORY_METRICS`), through the ported [`crate::metrics`] helpers;
//! - `apps/server/src/routes/v2/common.ts` (`listOf`, `pageParams`, `paramError`, `round2`).
//!
//! Wire rules kept exactly:
//! - the route needs a dashboard session: an API key belongs to one project and answers a 403
//!   pointing at `/v2/projects/{project_id}/metrics/overview`;
//! - every project of the person is listed with `included` and, when left out, the reason; the
//!   membership, role and the enterprise extension's checks are the same per-project check a
//!   project route runs ([`crate::v2::principal`]);
//! - `project_ids` narrows the list to at most 100 ids; another project's id is ignored, so ids
//!   cannot be probed;
//! - money is rounded to cents per value and per total; `previous_value` is only summed when every
//!   project has one, and a daily series only when every project has one;
//! - the transactions page is newest first, carries `projects` too, and a `starting_after` that is
//!   not a transaction of these projects is a 400.
//!
//! Known gap versus the TypeScript (recorded in the block report): Cloud's go-live gate
//! (`projectGate`, the 402 `plan_required` for a paused owner) is not applied here, like every
//! other v2 route in this crate.

// Dead code until `lib.rs` merges this block's routes (the merge lines are in the block
// report); this attribute goes away with that merge.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::AppState;
use crate::metrics::{HistoryMetric, load_overview, metric_history};
use crate::v2::{
    V2Error, database, first, list_of, principal, read_json, request_now, require_scope, zod_issue,
};
use fr_db::Executor;

/// The routes this module owns (merged by [`crate::router_with_state`] after the block merge).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/overview", get(overview))
        .route("/v2/overview/transactions", get(overview_transactions))
        .route("/v2/projects", get(list_projects).post(create_project))
}

/// `METRICS` (`routes/v2/metrics.ts`): the six cards, in RevenueCat's order.
const METRICS: [(&str, &str, &str, &str, &str); 6] = [
    ("active_trials", "Active Trials", "In total", "#", "P0D"),
    (
        "active_subscriptions",
        "Active Subscriptions",
        "In total",
        "#",
        "P0D",
    ),
    ("mrr", "MRR", "Monthly Recurring Revenue", "$", "P28D"),
    ("revenue", "Revenue", "Last 28 days", "$", "P28D"),
    (
        "new_customers",
        "New Customers",
        "Last 28 days",
        "#",
        "P28D",
    ),
    (
        "active_users",
        "Active Customers",
        "Last 28 days",
        "#",
        "P28D",
    ),
];

/// `HISTORY_METRICS` (`services/metric-history.ts`).
const HISTORY_METRICS: [&str; 6] = [
    "active_trials",
    "active_subscriptions",
    "mrr",
    "revenue",
    "new_customers",
    "active_users",
];

/// `round2`: `Math.round(n * 100) / 100`, with `-0` written as `0`.
fn round2(n: f64) -> f64 {
    let rounded = fr_core::js::js_round(n * 100.0) / 100.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// The JSON number `JSON.stringify` writes: an integer when the value has no fraction.
fn number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// One project of the answer (`ProjectAccess`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProjectAccess {
    id: String,
    name: String,
    included: bool,
    reason: Option<String>,
}

impl ProjectAccess {
    fn json(&self) -> Value {
        let mut out = json!({
            "id": self.id,
            "name": self.name,
            "included": self.included,
        });
        if let Some(reason) = &self.reason {
            out["reason"] = json!(reason);
        }
        out
    }
}

// ---- Handlers ---------------------------------------------------------------------------------

async fn overview(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match overview_answer(&state, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn overview_answer(
    state: &AppState,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    // The `/v2/*` middleware: a key or the session cookie, before the route's own parameters.
    let (user_id, is_key) = dashboard_user(&client, state, headers).await?;
    let now = request_now(state);
    let environment = environment_of(query)?;
    let sandbox = environment == "sandbox";
    let days = match first(query, "days") {
        None => 28,
        Some(raw) => match crate::v2::js_number(raw) {
            Some(value) if value.fract() == 0.0 && (1.0..=366.0).contains(&value) => value as i64,
            _ => {
                return Err(V2Error::param(
                    "days must be a whole number from 1 to 366.",
                    "days",
                ));
            }
        },
    };
    let currency = first(query, "currency").unwrap_or("USD");
    if currency != "USD" {
        return Err(V2Error::param("Only USD is supported for now.", "currency"));
    }
    if is_key {
        return Err(api_key_refusal());
    }
    let projects = accessible_projects(
        &client,
        state,
        headers,
        &user_id,
        "charts_metrics:overview:read",
        query,
    )
    .await?;
    let included: Vec<&ProjectAccess> =
        projects.iter().filter(|project| project.included).collect();

    let mut totals = [0.0_f64; 6];
    let mut histories: Vec<Vec<Option<crate::metrics::MetricHistory>>> = Vec::new();
    for project in &included {
        let values = load_overview(&client, &project.id, now, sandbox).await?;
        let mut per = Vec::new();
        for metric in HISTORY_METRICS {
            let metric = HistoryMetric::parse(metric).expect("a history metric");
            per.push(Some(
                metric_history(&client, &project.id, now, metric, days, sandbox).await?,
            ));
        }
        for (index, (id, _, _, _, _)) in METRICS.iter().enumerate() {
            totals[index] += values.metric(id).unwrap_or(0.0);
        }
        histories.push(per);
    }
    totals[2] = round2(totals[2]);
    totals[3] = round2(totals[3]);

    let metrics: Vec<Value> = METRICS
        .iter()
        .enumerate()
        .map(|(index, (id, name, description, unit, period))| {
            let history = sum_histories(
                HISTORY_METRICS[index],
                days,
                &histories
                    .iter()
                    .map(|per| per[index].as_ref().expect("a history per metric"))
                    .collect::<Vec<_>>(),
            );
            json!({
                "object": "overview_metric",
                "id": id,
                "name": name,
                "description": description,
                "unit": unit,
                "period": period,
                "value": number(totals[index]),
                "history": history,
                "last_updated_at": now.timestamp_millis(),
            })
        })
        .collect();

    Ok(json!({
        "object": "account_overview",
        "currency": "USD",
        "environment": environment,
        "days": days,
        "projects": projects.iter().map(ProjectAccess::json).collect::<Vec<_>>(),
        "metrics": metrics,
        "last_updated_at": now.timestamp_millis(),
    }))
}

async fn overview_transactions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match transactions_answer(&state, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn transactions_answer(
    state: &AppState,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let (user_id, is_key) = dashboard_user(&client, state, headers).await?;
    let environment = environment_of(query)?;
    let sandbox = environment == "sandbox";
    let limit = crate::v2::page_limit(query);
    if is_key {
        return Err(api_key_refusal());
    }
    let projects = accessible_projects(
        &client,
        state,
        headers,
        &user_id,
        "customer_information:purchases:read",
        query,
    )
    .await?;
    let ids: Vec<String> = projects
        .iter()
        .filter(|project| project.included)
        .map(|project| project.id.clone())
        .collect();
    let projects_json: Vec<Value> = projects.iter().map(ProjectAccess::json).collect();
    if ids.is_empty() {
        let mut body = list_of(uri, query, Vec::new(), None);
        body["projects"] = json!(projects_json);
        return Ok(body);
    }

    let mut cursor: Option<(DateTime<Utc>, String)> = None;
    if let Some(after) = first(query, "starting_after").filter(|value| !value.is_empty()) {
        let row = client
            .query_opt(
                "select purchased_at, id from transactions where project_id = any($1) and id = $2",
                &[&ids, &after],
            )
            .await?;
        let Some(row) = row else {
            return Err(V2Error::param(
                "starting_after does not match a transaction in these projects.",
                "starting_after",
            ));
        };
        cursor = Some((row.get(0), row.get(1)));
    }

    let page = (limit + 1) as i64;
    let rows = match &cursor {
        None => {
            client
                .query(
                    "select t.id, t.project_id, c.original_app_user_id, t.app_id, t.store, \
                    t.store_transaction_id, t.product_identifier, t.kind, t.is_sandbox, \
                    t.purchased_at, t.expires_at, t.revenue_usd, t.price_amount, \
                    t.price_currency, t.country_code \
             from transactions t inner join customers c on c.id = t.customer_id \
             where t.project_id = any($1) and t.is_sandbox = $2 \
             order by t.purchased_at desc, t.id desc limit $3",
                    &[&ids, &sandbox, &page],
                )
                .await?
        }
        Some((purchased_at, id)) => {
            client
                .query(
                    "select t.id, t.project_id, c.original_app_user_id, t.app_id, t.store, \
                    t.store_transaction_id, t.product_identifier, t.kind, t.is_sandbox, \
                    t.purchased_at, t.expires_at, t.revenue_usd, t.price_amount, \
                    t.price_currency, t.country_code \
             from transactions t inner join customers c on c.id = t.customer_id \
             where t.project_id = any($1) and t.is_sandbox = $2 \
               and (t.purchased_at < $3 or (t.purchased_at = $3 and t.id < $4)) \
             order by t.purchased_at desc, t.id desc limit $5",
                    &[&ids, &sandbox, purchased_at, id, &page],
                )
                .await?
        }
    };

    let more = rows.len() > limit;
    let mut items = Vec::new();
    let mut next_cursor: Option<String> = None;
    for (index, row) in rows.iter().enumerate() {
        if index == limit {
            break;
        }
        let id: String = row.get(0);
        if more && index + 1 == limit {
            next_cursor = Some(id.clone());
        }
        let price = {
            let amount: Option<f64> = row.get(12);
            let currency: Option<String> = row.get(13);
            match (amount, currency) {
                (Some(amount), Some(currency)) => {
                    json!({ "amount": number(amount), "currency": currency })
                }
                _ => Value::Null,
            }
        };
        let expires: Option<DateTime<Utc>> = row.get(10);
        let revenue: Option<f64> = row.get(11);
        items.push(json!({
            "object": "transaction",
            "id": id,
            "project_id": row.get::<_, String>(1),
            "customer_id": row.get::<_, String>(2),
            "app_id": row.get::<_, Option<String>>(3),
            "store": row.get::<_, String>(4),
            "store_transaction_id": row.get::<_, String>(5),
            "product_identifier": row.get::<_, String>(6),
            "kind": row.get::<_, String>(7),
            "environment": if row.get::<_, bool>(8) { "sandbox" } else { "production" },
            "purchased_at": row.get::<_, DateTime<Utc>>(9).timestamp_millis(),
            "expires_at": expires.map(|at| at.timestamp_millis()),
            "revenue_in_usd": revenue.map(number),
            "price": price,
            "country": row.get::<_, Option<String>>(14),
        }));
    }
    let mut body = list_of(uri, query, items, next_cursor);
    body["projects"] = json!(projects_json);
    Ok(body)
}

/// `projectShape` (`routes/v2/shapes.ts`): what the list and the create answer with.
fn project_shape(row: &ProjectRow) -> Value {
    json!({
        "object": "project",
        "id": row.id,
        "name": row.name,
        "created_at": row.created_at.timestamp_millis(),
        "icon_url": null,
        "icon_url_large": null,
    })
}

/// One `projects` row the list reads.
struct ProjectRow {
    id: String,
    name: String,
    created_at: DateTime<Utc>,
}

async fn list_projects(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match list_projects_answer(&state, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn list_projects_answer(
    state: &AppState,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let now = request_now(state);
    // The `/v2/*` middleware's principal, without a project.
    let mut ids: Vec<String> = Vec::new();
    let authorization = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if let Some(raw) = authorization {
        let key = raw
            .strip_prefix("Bearer ")
            .or_else(|| raw.strip_prefix("bearer "))
            .unwrap_or(&raw)
            .trim();
        let row = fr_db::models::api_key_by_hash(&client, &fr_db::models::sha256_hex(key)).await?;
        let Some(row) = row else {
            // An unknown key is the middleware's 401; a public key is known but cannot call v2.
            if fr_db::models::app_by_public_key(&client, key)
                .await?
                .is_some()
            {
                return Err(V2Error::new(
                    StatusCode::FORBIDDEN,
                    "authorization_error",
                    "API v2 requires a secret API key (sk_...). Public app keys only work with the SDK endpoints.",
                ));
            }
            return Err(invalid_api_key());
        };
        if !crate::v2::allows(
            &crate::v2::Principal::Key {
                id: row.id.clone(),
                permissions: row.permissions.clone(),
            },
            "project_configuration:projects:read",
        ) {
            return Err(crate::v2::require_scope(
                &crate::v2::Principal::Key {
                    id: row.id.clone(),
                    permissions: row.permissions.clone(),
                },
                "project_configuration:projects:read",
            )
            .expect_err("a scope this key lacks"));
        }
        ids.push(row.project_id);
    } else {
        let session = crate::v2::session_cookie(headers).ok_or_else(missing_key)?;
        let user = fr_db::ee::session_user(&client, &session, now)
            .await?
            .ok_or_else(missing_key)?;
        ids = fr_db::auth::projects_for_user(&client, &user.id)
            .await?
            .into_iter()
            .map(|project| project.id)
            .collect();
    }
    let rows = if ids.is_empty() {
        Vec::new()
    } else {
        client
            .query(
                "select id, name, created_at from projects where id = any($1)",
                &[&ids],
            )
            .await?
            .iter()
            .map(|row| ProjectRow {
                id: row.get(0),
                name: row.get(1),
                created_at: row.get(2),
            })
            .collect()
    };
    let rows: Vec<ProjectRow> = rows;
    crate::v2::paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        project_shape,
    )
}

async fn create_project(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match create_project_answer(&state, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn create_project_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let authorization = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    // Creating projects needs a dashboard session: a secret key belongs to one project and could
    // not use the new one. This is the route's own 403, after the middleware.
    let session = crate::v2::session_cookie(headers);
    let now = request_now(state);
    let user = match session {
        Some(session) => fr_db::ee::session_user(&client, &session, now).await?,
        None => None,
    };
    let Some(user) = user else {
        if authorization.is_some() {
            return Err(V2Error::new(
                StatusCode::FORBIDDEN,
                "authorization_error",
                "Secret API keys are scoped to one project and cannot create projects. Sign in to \
                 the dashboard to create one.",
            ));
        }
        return Err(missing_key());
    };
    let parsed = read_json(body)?;
    let Some(map) = parsed.as_object() else {
        return Err(zod_issue("", "Expected object, received null"));
    };
    let Some(value) = map.get("name") else {
        return Err(zod_issue("name", "Required"));
    };
    let Some(name) = value.as_str() else {
        return Err(zod_issue(
            "name",
            format!("Expected string, received {}", crate::v2::zod_type(value)),
        ));
    };
    let name = name.trim();
    if name.is_empty() {
        return Err(zod_issue(
            "name",
            "String must contain at least 1 character(s)",
        ));
    }
    if crate::v2::utf16_len(name) > 100 {
        return Err(zod_issue(
            "name",
            "String must contain at most 100 character(s)",
        ));
    }
    let id = fr_core::ids::new_id("proj", 8, &crate::apps::random_bytes()?);
    let row = client
        .query_one(
            "insert into projects (id, name, owner_user_id, created_at) values ($1, $2, $3, $4) \
             returning id, name, created_at",
            &[&id, &name, &user.id, &now],
        )
        .await?;
    client
        .execute(
            "insert into memberships (user_id, project_id, role) values ($1, $2, 'admin')",
            &[&user.id, &id],
        )
        .await?;
    Ok(project_shape(&ProjectRow {
        id: row.get(0),
        name: row.get(1),
        created_at: row.get(2),
    }))
}

// ---- An account's projects --------------------------------------------------------------------

/// The `/v2/*` middleware for the two account routes: `(user id, request carried an API key)`.
async fn dashboard_user(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(String, bool), V2Error> {
    let authorization = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    if let Some(raw) = authorization {
        let key = raw
            .strip_prefix("Bearer ")
            .or_else(|| raw.strip_prefix("bearer "))
            .unwrap_or(&raw)
            .trim();
        if key.starts_with("sk_") {
            let hash = fr_db::models::sha256_hex(key);
            if fr_db::models::api_key_by_hash(client, &hash)
                .await?
                .is_none()
            {
                return Err(invalid_api_key());
            }
            return Ok((String::new(), true));
        }
        match fr_db::models::app_by_public_key(client, key).await? {
            Some(_) => {
                return Err(V2Error::new(
                    StatusCode::FORBIDDEN,
                    "authorization_error",
                    "API v2 requires a secret API key (sk_...). Public app keys only work with the SDK endpoints.",
                ));
            }
            None => return Err(invalid_api_key()),
        }
    }
    let session = crate::v2::session_cookie(headers).ok_or_else(missing_key)?;
    let user = fr_db::ee::session_user(client, &session, request_now(state))
        .await?
        .ok_or_else(missing_key)?;
    Ok((user.id, false))
}

fn missing_key() -> V2Error {
    V2Error::new(
        StatusCode::UNAUTHORIZED,
        "authentication_error",
        "Missing API key. Send Authorization: Bearer <secret key>.",
    )
}

fn invalid_api_key() -> V2Error {
    V2Error::new(
        StatusCode::UNAUTHORIZED,
        "authentication_error",
        "Invalid API key.",
    )
}

fn api_key_refusal() -> V2Error {
    V2Error::new(
        StatusCode::FORBIDDEN,
        "authorization_error",
        "The account overview needs a dashboard session. API keys belong to one project: use \
         /v2/projects/{project_id}/metrics/overview.",
    )
}

/// `envOf`: `?environment=` is production by default and refuses anything else.
fn environment_of(query: &[(String, String)]) -> Result<&'static str, V2Error> {
    match first(query, "environment").unwrap_or("production") {
        "production" => Ok("production"),
        "sandbox" => Ok("sandbox"),
        _ => Err(V2Error::param(
            "environment must be production or sandbox.",
            "environment",
        )),
    }
}

/// The `?project_ids=` list: repeated and comma separated, trimmed, at most 100.
fn wanted_project_ids(query: &[(String, String)]) -> Result<Vec<String>, V2Error> {
    let wanted: Vec<String> = query
        .iter()
        .filter(|(key, _)| key == "project_ids")
        .flat_map(|(_, value)| value.split(','))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();
    if wanted.len() > 100 {
        return Err(V2Error::param(
            "project_ids takes at most 100 ids.",
            "project_ids",
        ));
    }
    Ok(wanted)
}

/// `accessibleProjects`: every project of the person, with whether `need` may be read there. The
/// per-project check is the same one a project route runs (`v2::principal`: membership, role,
/// enterprise custom role and enforced single sign-on).
async fn accessible_projects(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    user_id: &str,
    need: &str,
    query: &[(String, String)],
) -> Result<Vec<ProjectAccess>, V2Error> {
    let wanted = wanted_project_ids(query)?;
    let now = request_now(state);
    let mut mine = fr_db::auth::projects_for_user(client, user_id).await?;
    mine.retain(|project| wanted.is_empty() || wanted.contains(&project.id));
    mine.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut out = Vec::new();
    for project in mine {
        match principal(client, state, headers, &project.id, now).await {
            Err(error) => {
                let reason = if error.status == StatusCode::NOT_FOUND {
                    "You no longer have access to this project.".to_owned()
                } else {
                    error.message.clone()
                };
                out.push(ProjectAccess {
                    id: project.id,
                    name: project.name,
                    included: false,
                    reason: Some(reason),
                });
            }
            Ok(who) => {
                if let Err(error) = require_scope(&who, need) {
                    out.push(ProjectAccess {
                        id: project.id,
                        name: project.name,
                        included: false,
                        reason: Some(
                            "Your role in this project does not include this data.".to_owned(),
                        ),
                    });
                    let _ = error;
                    continue;
                }
                out.push(ProjectAccess {
                    id: project.id,
                    name: project.name,
                    included: true,
                    reason: None,
                });
            }
        }
    }
    Ok(out)
}

// ---- Sums -------------------------------------------------------------------------------------

/// `sumHistories`: values per date, `previous_value` only when every project has one, and no daily
/// series when any project has none.
fn sum_histories(metric: &str, days: i64, list: &[&crate::metrics::MetricHistory]) -> Value {
    let money = metric == "mrr" || metric == "revenue";
    let fix = |n: f64| if money { round2(n) } else { n };
    if list.is_empty() {
        return json!({
            "object": "metric_history",
            "days": days,
            "resolution": "day",
            "value": 0,
            "previous_value": null,
            "values": null,
        });
    }
    let value = fix(list.iter().map(|history| history.value).sum());
    let previous_value = if list.iter().all(|history| history.previous_value.is_some()) {
        Some(fix(list
            .iter()
            .map(|history| history.previous_value.unwrap_or(0.0))
            .sum()))
    } else {
        None
    };
    let mut points: Option<Vec<(String, f64)>> = None;
    if list.iter().all(|history| history.values.is_some()) {
        let mut by_date: std::collections::BTreeMap<String, f64> =
            std::collections::BTreeMap::new();
        for history in list {
            for point in history.values.as_ref().expect("a daily series") {
                *by_date.entry(point.date.clone()).or_insert(0.0) += point.value;
            }
        }
        points = Some(by_date.into_iter().collect());
    }
    json!({
        "object": "metric_history",
        "days": days,
        "resolution": "day",
        "value": number(value),
        "previous_value": previous_value.map(number),
        "values": points.map(|points| points
            .into_iter()
            .map(|(date, value)| json!({ "date": date, "value": number(fix(value)) }))
            .collect::<Vec<_>>()),
    })
}

#[cfg(test)]
#[path = "account_overview_tests.rs"]
mod tests;
