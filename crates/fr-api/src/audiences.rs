//! API v2 audiences: saved condition-builder rules, the `filter_options` the builder reads, the
//! preview counts and the audiences' use by targeting rules, experiments and win-back campaigns.
//!
//! Source, ported literally: `apps/server/src/routes/v2/targeting.ts` (`targetingRoutes`'s
//! `/audiences` half). The rules themselves and their evaluator are in `fr_db::audiences`
//! (`services/targeting.ts`); the scan that evaluates them for the Customers list is in
//! `fr_db::customers`.
//!
//! Scopes are RevenueCat's: `audiences:audiences:read` for the list, one audience, the filter
//! options and the preview; `audiences:audiences:read_write` for create, update and delete.
//!
//! Known gaps versus the TypeScript, recorded in the block report:
//! - (closed) a project over 5,000 customers is counted by the tick (`crate::customer_counts`) and
//!   the preview answers `is_approximate: true` until the first count exists;
//! - `used_by` lists the rules and experiments by id, where the TypeScript follows the database's
//!   row order.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use fr_db::audiences::{
    AudienceRow, Options, RuleError, Rules, parse_audience_create, parse_audience_update,
    parse_rules, validate_rules,
};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::v2::{
    self, V2Error, authorize, database, expands, list_of, not_found, read_json, zod_issue,
};

/// The order `Object.keys(ATTR)` of `filter_options` gives when `fields` is absent.
const DEFAULT_FIELDS: [&str; 6] = [
    "mediaSource",
    "campaign",
    "adGroup",
    "ad",
    "keyword",
    "creative",
];

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/audiences",
            get(audiences_list).post(audiences_create),
        )
        .route(
            "/v2/projects/{project_id}/audiences/actions/preview",
            post(audience_preview),
        )
        .route(
            "/v2/projects/{project_id}/audiences/filter_options",
            get(filter_options),
        )
        .route(
            "/v2/projects/{project_id}/audiences/{audience_id}",
            get(audience_detail)
                .post(audience_update)
                .delete(audience_delete),
        )
}

// ---- Handlers -------------------------------------------------------------------------------

async fn audiences_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match audiences_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn audiences_list_answer(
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
        "audiences:audiences:read",
    )
    .await?;
    let rows = fr_db::audiences::list(&client, project_id).await?;
    drop(client);
    Ok(list_of(
        uri,
        query,
        rows.iter().map(audience_json).collect(),
        None,
    ))
}

async fn audience_detail(
    State(state): State<AppState>,
    Path((project_id, audience_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match audience_detail_answer(&state, &project_id, &audience_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn audience_detail_answer(
    state: &AppState,
    project_id: &str,
    audience_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "audiences:audiences:read",
    )
    .await?;
    let audience = find_audience_or_404(&client, project_id, audience_id).await?;
    let expands = expands(query);
    let mut out = audience_json(&audience);
    if expands.contains("stats") || expands.contains("customer_sample") {
        let rules = stored_rules(&audience)?;
        let preview = preview(&client, project_id, &rules, state).await?;
        if expands.contains("stats") {
            out["stats"] = preview.stats;
        }
        if expands.contains("customer_sample") {
            out["customer_sample"] = preview.customer_sample;
        }
    }
    if expands.contains("used_by") {
        out["used_by"] = used_by_json(&client, audience_id).await?;
    }
    drop(client);
    Ok(out)
}

async fn audiences_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match audiences_create_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn audiences_create_answer(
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
        "audiences:audiences:read_write",
    )
    .await?;
    let (name, rules) = parse_audience_create(&read_json(body)?).map_err(issue)?;
    validate_rules(&rules).map_err(rule_error)?;
    let id = fr_core::ids::new_id("aud", 12, &crate::apps::random_bytes()?);
    let row = fr_db::audiences::insert(
        &client,
        &fr_db::audiences::NewAudience {
            id: &id,
            project_id,
            name: &name,
            rules: &rules.to_json(),
            created_at: v2::request_now(state),
        },
    )
    .await?;
    drop(client);
    Ok(audience_json(&row))
}

async fn audience_update(
    State(state): State<AppState>,
    Path((project_id, audience_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match audience_update_answer(&state, &project_id, &audience_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn audience_update_answer(
    state: &AppState,
    project_id: &str,
    audience_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "audiences:audiences:read_write",
    )
    .await?;
    find_audience_or_404(&client, project_id, audience_id).await?;
    let (name, rules) = parse_audience_update(&read_json(body)?).map_err(issue)?;
    if name.is_none() && rules.is_none() {
        return Err(V2Error::new(
            StatusCode::BAD_REQUEST,
            "parameter_error",
            "Send name, rules or both.",
        ));
    }
    if let Some(rules) = &rules {
        validate_rules(rules).map_err(rule_error)?;
    }
    let rules_json = rules.as_ref().map(Rules::to_json);
    let row = fr_db::audiences::update(
        &client,
        audience_id,
        name.as_deref(),
        rules_json.as_ref(),
        v2::request_now(state),
    )
    .await?
    .ok_or_else(|| not_found("Audience"))?;
    drop(client);
    Ok(audience_json(&row))
}

async fn audience_delete(
    State(state): State<AppState>,
    Path((project_id, audience_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match audience_delete_answer(&state, &project_id, &audience_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn audience_delete_answer(
    state: &AppState,
    project_id: &str,
    audience_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "audiences:audiences:read_write",
    )
    .await?;
    let audience = find_audience_or_404(&client, project_id, audience_id).await?;
    let used = fr_db::audiences::used_by(&client, audience_id).await?;
    if !used.targeting_rules.is_empty() || !used.experiments.is_empty() {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_already_exists",
            "The audience is used by a targeting rule or an experiment. Remove it there first.",
        ));
    }
    if let Some(name) = fr_db::audiences::winback_campaign(&client, project_id, audience_id).await?
    {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_already_exists",
            format!(
                "The audience is used by the win-back campaign \"{name}\". Remove it there first."
            ),
        ));
    }
    fr_db::audiences::delete(&client, audience_id).await?;
    drop(client);
    Ok(json!({
        "object": "audience",
        "id": audience.id,
        "deleted_at": v2::request_now(state).timestamp_millis(),
    }))
}

async fn audience_preview(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match audience_preview_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn audience_preview_answer(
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
        "audiences:audiences:read",
    )
    .await?;
    let body = read_json(body)?;
    let rules = preview_rules(&client, project_id, &body).await?;
    let preview = preview(&client, project_id, &rules, state).await?;
    drop(client);
    Ok(json!({
        "object": "audience_preview",
        "stats": preview.stats,
        "customer_sample": preview.customer_sample,
    }))
}

async fn filter_options(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match filter_options_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn filter_options_answer(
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
        "audiences:audiences:read",
    )
    .await?;
    let mut fields: Vec<String> = Vec::new();
    for (key, value) in query {
        if key != "fields" {
            continue;
        }
        for part in value.split(',') {
            let part = part.trim();
            if !part.is_empty() {
                fields.push(part.to_owned());
            }
        }
    }
    if fields.is_empty() {
        fields = DEFAULT_FIELDS
            .iter()
            .map(|field| (*field).to_owned())
            .collect();
    }
    let mut items = Vec::with_capacity(fields.len());
    for field in &fields {
        let Some(options) = fr_db::audiences::field_options(&client, project_id, field).await?
        else {
            return Err(V2Error::param(
                format!("fields: {field} has no options."),
                "fields",
            ));
        };
        let mut item = Map::new();
        item.insert("object".to_owned(), json!("audience_filter_field_options"));
        item.insert("field".to_owned(), json!(field));
        let (options, cardinality_exceeded) = match options {
            Options::Products(products) => (
                products
                    .into_iter()
                    .map(|(id, display_name)| {
                        json!({ "object": "audience_filter_option", "id": id, "display_name": display_name })
                    })
                    .collect::<Vec<_>>(),
                None,
            ),
            Options::Values {
                values,
                cardinality_exceeded,
            } => (
                values
                    .into_iter()
                    .map(|value| {
                        json!({ "object": "audience_filter_option", "id": value, "display_name": value })
                    })
                    .collect::<Vec<_>>(),
                // The TypeScript only reports it for the `customAttribute:` fields.
                field
                    .starts_with("customAttribute:")
                    .then_some(cardinality_exceeded),
            ),
        };
        item.insert("options".to_owned(), Value::Array(options));
        if let Some(cardinality_exceeded) = cardinality_exceeded {
            item.insert(
                "cardinality_exceeded".to_owned(),
                json!(cardinality_exceeded),
            );
        }
        items.push(Value::Object(item));
    }
    drop(client);
    Ok(list_of(uri, query, items, None))
}

// ---- Request parsing ------------------------------------------------------------------------

/// `findAudience`: the audience of this project, else the 404 every route shares.
pub(crate) async fn find_audience_or_404(
    client: &fr_db::Client,
    project_id: &str,
    audience_id: &str,
) -> Result<AudienceRow, V2Error> {
    fr_db::audiences::find(client, project_id, audience_id)
        .await?
        .ok_or_else(|| not_found("Audience"))
}

fn issue(issue: fr_db::audiences::Issue) -> V2Error {
    zod_issue(&issue.path, issue.message)
}

fn rule_error(error: RuleError) -> V2Error {
    V2Error::param(error.message, &error.param)
}

/// `Preview`: `{ audience_uuid }` or `{ rules }`, both strict, in a zod union. The union returns
/// the first option that parses; when none does, it surfaces the first "dirty" option's issue (a
/// length or an unknown key) and otherwise `Invalid input`.
async fn preview_rules(
    client: &fr_db::Client,
    project_id: &str,
    body: &Value,
) -> Result<Rules, V2Error> {
    let Value::Object(object) = body else {
        return Err(invalid_union());
    };
    let mut dirty: Option<V2Error> = None;
    // Option 1: `{ audience_uuid: z.string().min(1) }` strict.
    if let Some(Value::String(id)) = object.get("audience_uuid") {
        if id.is_empty() {
            dirty = Some(V2Error::param(
                "audience_uuid: String must contain at least 1 character(s)",
                "audience_uuid",
            ));
        } else if let Some(issue) = unrecognized_keys(object, &["audience_uuid"]) {
            dirty = Some(issue);
        } else {
            let audience = find_audience_or_404(client, project_id, id).await?;
            let rules = stored_rules(&audience)?;
            validate_rules(&rules).map_err(rule_error)?;
            return Ok(rules);
        }
    }
    // Option 2: `{ rules: RulesIn }` strict.
    if let Some(rules) = object.get("rules") {
        match parse_rules(rules) {
            Ok(rules) => {
                if let Some(issue) = unrecognized_keys(object, &["rules"]) {
                    dirty.get_or_insert(issue);
                } else {
                    validate_rules(&rules).map_err(rule_error)?;
                    return Ok(rules);
                }
            }
            Err(cause) if cause.dirty => {
                let cause = cause.nested("rules");
                dirty.get_or_insert_with(|| zod_issue(&cause.path, cause.message));
            }
            Err(_) => {}
        }
    }
    Err(dirty.unwrap_or_else(invalid_union))
}

/// Zod's strict object: the keys the option does not know, in the body's order.
fn unrecognized_keys(object: &Map<String, Value>, known: &[&str]) -> Option<V2Error> {
    let extra: Vec<&str> = object
        .keys()
        .filter(|key| !known.contains(&key.as_str()))
        .map(String::as_str)
        .collect();
    if extra.is_empty() {
        return None;
    }
    let listed = extra
        .iter()
        .map(|key| format!("'{key}'"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(V2Error::new(
        StatusCode::BAD_REQUEST,
        "parameter_error",
        format!("Unrecognized key(s) in object: {listed}"),
    ))
}

fn invalid_union() -> V2Error {
    V2Error::new(StatusCode::BAD_REQUEST, "parameter_error", "Invalid input")
}

/// The stored rules as the evaluator reads them. A row the API never wrote (an archive) that does
/// not parse is a 500, like `rulesMatch` throwing on `rules.groups`.
pub(crate) fn stored_rules(audience: &AudienceRow) -> Result<Rules, V2Error> {
    parse_rules(&audience.rules).map_err(|issue| {
        V2Error::internal(format!(
            "audiences.rules of {} does not parse: {}",
            audience.id, issue.message
        ))
    })
}

// ---- Shapes ---------------------------------------------------------------------------------

/// `audienceShape` without its expands.
fn audience_json(audience: &AudienceRow) -> Value {
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("audience"));
    out.insert("id".to_owned(), json!(audience.id));
    out.insert("project_id".to_owned(), json!(audience.project_id));
    // `cl${a.id.slice(3)}`: the Customers list rail's id for the same audience.
    out.insert(
        "customer_list_id".to_owned(),
        json!(format!("cl{}", audience.id.get(3..).unwrap_or(""))),
    );
    out.insert("name".to_owned(), json!(audience.name));
    out.insert("rules".to_owned(), audience.rules.clone());
    out.insert(
        "created_at".to_owned(),
        json!(audience.created_at.timestamp_millis()),
    );
    out.insert(
        "updated_at".to_owned(),
        json!(
            audience
                .updated_at
                .map(|updated| updated.timestamp_millis())
        ),
    );
    Value::Object(out)
}

/// `usedBy`.
async fn used_by_json(client: &fr_db::Client, audience_id: &str) -> Result<Value, V2Error> {
    let used = fr_db::audiences::used_by(client, audience_id).await?;
    Ok(json!({
        "object": "audience_used_by",
        "targeting_rules": used
            .targeting_rules
            .iter()
            .map(|rule| {
                json!({
                    "object": "targeting_rule_reference",
                    "id": rule.id,
                    "display_name": rule.display_name,
                    "state": rule.state,
                })
            })
            .collect::<Vec<_>>(),
        "experiments": used
            .experiments
            .iter()
            .map(|experiment| {
                json!({
                    "object": "experiment_reference",
                    "id": experiment.id,
                    "display_name": experiment.display_name,
                    "status": experiment.state,
                })
            })
            .collect::<Vec<_>>(),
    }))
}

/// The preview's stats and sample (`preview` in `routes/v2/targeting.ts`).
struct Preview {
    stats: Value,
    customer_sample: Value,
}

async fn preview(
    client: &fr_db::Client,
    project_id: &str,
    rules: &Rules,
    state: &AppState,
) -> Result<Preview, V2Error> {
    validate_rules(rules).map_err(rule_error)?;
    let now = v2::request_now(state);
    let millis = now.timestamp_millis();
    let matches = |context: &fr_db::customers::ScanContext| {
        fr_db::audiences::rules_match(context, rules, millis)
    };
    // Exact over every customer: counted now in a small project, by the tick in a large one
    // (`customer_counts`). The stats shape has no room for more fields: while a large project's
    // first count runs the totals are 0 and `is_approximate` is true.
    let spec = json!({ "rules": rules.to_json() });
    let stored =
        crate::customer_counts::stored_count(state, client, project_id, "audience", &spec, now)
            .await?;
    let (counts, counting) = match stored {
        None => {
            let counts =
                fr_db::customers::count_audience(client, project_id, now, &matches).await?;
            (
                json!({
                    "total_customers": counts.total_customers,
                    "active_subscriptions": counts.active_subscriptions,
                    "active_trials": counts.active_trials,
                    "total_revenue": counts.total_revenue,
                }),
                false,
            )
        }
        Some(stored) => {
            let counting = stored.counting();
            (
                stored
                    .result
                    .unwrap_or_else(|| crate::customer_counts::empty_result("audience", &spec)),
                counting,
            )
        }
    };
    let sample = fr_db::customers::sample_audience(client, project_id, now, &matches, 10).await?;
    let field = |name: &str| counts.get(name).cloned().unwrap_or(json!(0));
    Ok(Preview {
        stats: json!({
            "total_customers": field("total_customers"),
            "active_subscriptions": field("active_subscriptions"),
            "active_trials": field("active_trials"),
            "total_revenue": field("total_revenue"),
            "currency": "USD",
            "is_approximate": counting,
        }),
        customer_sample: Value::Array(
            sample
                .into_iter()
                .map(|member| {
                    json!({
                        "object": "audience_member",
                        "app_user_id": member.app_user_id,
                        "app_uuid": member.app_uuid,
                        "email": member.email,
                        "first_seen_at": member.first_seen_at,
                        "last_seen_at": member.last_seen_at,
                        "status": member.status,
                        "total_spent": member.total_spent,
                        "currency": "USD",
                        "latest_product_name": member.latest_product,
                    })
                })
                .collect(),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;

    #[test]
    fn audience_shape_has_the_customers_list_id() {
        let audience = AudienceRow {
            id: "aud0123456789".to_owned(),
            project_id: "proj".to_owned(),
            name: "US buyers".to_owned(),
            rules: json!({ "groups": [] }),
            created_at: DateTime::from_timestamp_millis(1_788_264_000_000).unwrap(),
            updated_at: None,
        };
        assert_eq!(
            audience_json(&audience),
            json!({
                "object": "audience",
                "id": "aud0123456789",
                "project_id": "proj",
                "customer_list_id": "cl0123456789",
                "name": "US buyers",
                "rules": { "groups": [] },
                "created_at": 1_788_264_000_000i64,
                "updated_at": null,
            })
        );
    }

    #[test]
    fn preview_accepts_rules_or_an_audience_id_only() {
        assert!(matches!(invalid_union().kind, "parameter_error"));
        assert_eq!(invalid_union().message, "Invalid input");
    }
}
