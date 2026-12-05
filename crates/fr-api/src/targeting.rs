//! API v2 targeting rules (the FullRevenue extension of `apps/server/src/routes/v2/targeting.ts`).
//!
//! Source, ported literally: `targetingRoutes`'s `/targeting_rules` half (audiences are in
//! [`crate::audiences`]). The rules model, the parser and `resolveOfferings`'s targeting half are in
//! `fr_db::targeting`; the SDK handler that applies them is in [`crate::offerings`].
//!
//! Wire rules:
//! - the list is `position` order, every field of `ruleShape`, no pagination (`next_page` null);
//! - `POST` answers 201; `position` is `max(position) + 1`, `state` defaults to `inactive`,
//!   `placements` to `{}`, `revision` to 1 and `created_at` to the request time;
//! - `POST …/{rule_id}` only changes the members sent (`audience_id`/`starts_at`/`ends_at` accept
//!   `null` to clear them) and always bumps `revision` by one;
//! - references are checked in the TypeScript's order: the audience (404), the offering (400
//!   `offering_id: no such offering in this project.`), then each placement's offering (400
//!   `placements.<name>: …`); an empty string is falsy there and is skipped;
//! - `DELETE` answers `{object, id, deleted_at}`;
//! - `POST …/actions/reorder` requires every rule of the project exactly once and writes the
//!   positions atomically.
//!
//! Scopes are RevenueCat's: `project_configuration:offerings:read` for the reads and
//! `project_configuration:offerings:read_write` for the writes.
//!
//! Experiments are a separate module ([`crate::experiments`]); the SDK handler applies their
//! variant overlay after the rule through `fr_db::experiments::resolve_offerings`.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Utc};
use fr_db::targeting::{
    NewRule, RulePatch, TargetingRuleRow, parse_order, parse_rule_create, parse_rule_update,
};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::audiences::find_audience_or_404;
use crate::v2::{self, V2Error, authorize, database, list_of, not_found, read_json, zod_issue};

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/targeting_rules",
            get(rules_list).post(rules_create),
        )
        .route(
            "/v2/projects/{project_id}/targeting_rules/actions/reorder",
            post(rules_reorder),
        )
        .route(
            "/v2/projects/{project_id}/targeting_rules/{rule_id}",
            get(rule_detail).post(rule_update).delete(rule_delete),
        )
}

// ---- Handlers -------------------------------------------------------------------------------

async fn rules_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match rules_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn rules_list_answer(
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
    let rows = fr_db::targeting::list(&client, project_id).await?;
    drop(client);
    Ok(list_of(
        uri,
        query,
        rows.iter().map(rule_json).collect(),
        None,
    ))
}

async fn rule_detail(
    State(state): State<AppState>,
    Path((project_id, rule_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match rule_detail_answer(&state, &project_id, &rule_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn rule_detail_answer(
    state: &AppState,
    project_id: &str,
    rule_id: &str,
    headers: &HeaderMap,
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
    let rule = find_rule_or_404(&client, project_id, rule_id).await?;
    drop(client);
    Ok(rule_json(&rule))
}

async fn rules_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match rules_create_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn rules_create_answer(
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
        "project_configuration:offerings:read_write",
    )
    .await?;
    let parsed = parse_rule_create(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    check_refs(
        &client,
        project_id,
        parsed.audience_id.as_deref(),
        Some(&parsed.offering_id),
        Some(&parsed.placements),
    )
    .await?;
    let position = fr_db::targeting::next_position(&client, project_id).await?;
    let now = v2::request_now(state);
    let id = fr_core::ids::new_id("trgt", 12, &crate::apps::random_bytes()?);
    let starts_at = date(parsed.starts_at)?;
    let ends_at = date(parsed.ends_at)?;
    let row = fr_db::targeting::insert(
        &client,
        &NewRule {
            id: &id,
            project_id,
            name: &parsed.name,
            audience_id: parsed.audience_id.as_deref(),
            offering_id: &parsed.offering_id,
            placements: &parsed.placements,
            position,
            state: &parsed.state,
            starts_at,
            ends_at,
            created_at: now,
        },
    )
    .await?;
    drop(client);
    Ok(rule_json(&row))
}

async fn rule_update(
    State(state): State<AppState>,
    Path((project_id, rule_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match rule_update_answer(&state, &project_id, &rule_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn rule_update_answer(
    state: &AppState,
    project_id: &str,
    rule_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read_write",
    )
    .await?;
    // `findRule` runs before the body is parsed, so another project's rule is a 404 even with a
    // malformed body.
    let rule = find_rule_or_404(&client, project_id, rule_id).await?;
    let patch: RulePatch = parse_rule_update(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    check_refs(
        &client,
        project_id,
        patch
            .audience_id
            .as_ref()
            .and_then(|value| value.as_deref()),
        patch.offering_id.as_deref(),
        patch.placements.as_ref(),
    )
    .await?;
    let starts_at = date(patch.starts_at.flatten())?;
    let ends_at = date(patch.ends_at.flatten())?;
    let row = fr_db::targeting::update(
        &client,
        rule_id,
        &patch,
        starts_at,
        ends_at,
        rule.revision + 1,
    )
    .await?
    .ok_or_else(|| not_found("Targeting rule"))?;
    drop(client);
    Ok(rule_json(&row))
}

async fn rule_delete(
    State(state): State<AppState>,
    Path((project_id, rule_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match rule_delete_answer(&state, &project_id, &rule_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn rule_delete_answer(
    state: &AppState,
    project_id: &str,
    rule_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:offerings:read_write",
    )
    .await?;
    let rule = find_rule_or_404(&client, project_id, rule_id).await?;
    fr_db::targeting::delete(&client, rule_id).await?;
    let now = v2::request_now(state);
    drop(client);
    Ok(json!({
        "object": "targeting_rule",
        "id": rule.id,
        "deleted_at": now.timestamp_millis(),
    }))
}

async fn rules_reorder(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match rules_reorder_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn rules_reorder_answer(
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
        "project_configuration:offerings:read_write",
    )
    .await?;
    let rule_ids =
        parse_order(&read_json(body)?).map_err(|issue| zod_issue(&issue.path, issue.message))?;
    let rows = fr_db::targeting::list(&client, project_id).await?;
    if rule_ids.len() != rows.len() || !rows.iter().all(|row| rule_ids.contains(&row.id)) {
        return Err(V2Error::param(
            "rule_ids must list every targeting rule of the project once.",
            "rule_ids",
        ));
    }
    fr_db::targeting::reorder(&client, project_id, &rule_ids).await?;
    let out = fr_db::targeting::list(&client, project_id).await?;
    drop(client);
    Ok(json!({
        "object": "list",
        "items": out.iter().map(rule_json).collect::<Vec<_>>(),
        "next_page": Value::Null,
        "url": format!("{}/targeting_rules", v2::project_base(project_id)),
    }))
}

// ---- Request parsing ------------------------------------------------------------------------

/// `findRule`: the rule of this project, else the shared 404.
async fn find_rule_or_404(
    client: &fr_db::Client,
    project_id: &str,
    rule_id: &str,
) -> Result<TargetingRuleRow, V2Error> {
    fr_db::targeting::find(client, project_id, rule_id)
        .await?
        .ok_or_else(|| not_found("Targeting rule"))
}

/// `checkRefs`: the audience, the offering and every placement's offering must belong to the
/// project. A truthy string is checked; `""` and `null` are skipped, exactly like `if (b.x)`.
async fn check_refs(
    client: &fr_db::Client,
    project_id: &str,
    audience_id: Option<&str>,
    offering_id: Option<&str>,
    placements: Option<&Value>,
) -> Result<(), V2Error> {
    if let Some(id) = audience_id.filter(|id| !id.is_empty()) {
        find_audience_or_404(client, project_id, id).await?;
    }
    let mut offerings: Option<Vec<fr_db::catalog::OfferingKeyRow>> = None;
    if let Some(id) = offering_id.filter(|id| !id.is_empty()) {
        check_offering(client, project_id, id, "offering_id", &mut offerings).await?;
    }
    if let Some(Value::Object(entries)) = placements {
        for (placement, value) in entries {
            if let Value::String(id) = value
                && !id.is_empty()
            {
                let param = format!("placements.{placement}");
                check_offering(client, project_id, id, &param, &mut offerings).await?;
            }
        }
    }
    Ok(())
}

/// `checkOffering`: `paramError` naming the member, never a 404.
async fn check_offering(
    client: &fr_db::Client,
    project_id: &str,
    offering_id: &str,
    param: &str,
    cache: &mut Option<Vec<fr_db::catalog::OfferingKeyRow>>,
) -> Result<(), V2Error> {
    if cache.is_none() {
        *cache = Some(fr_db::catalog::offering_keys(client, project_id).await?);
    }
    let found = cache
        .as_ref()
        .is_some_and(|rows| rows.iter().any(|row| row.id == offering_id));
    if found {
        return Ok(());
    }
    Err(V2Error::param(
        format!("{param}: no such offering in this project."),
        param,
    ))
}

/// `date(v)`: epoch milliseconds to a `Date`. A value JavaScript cannot represent is the
/// TypeScript's 500 (it throws when the row is serialized).
fn date(ms: Option<f64>) -> Result<Option<DateTime<Utc>>, V2Error> {
    match ms {
        None => Ok(None),
        Some(ms) => DateTime::from_timestamp_millis(ms as i64)
            .map(Some)
            .ok_or_else(|| V2Error::internal(format!("a rule timestamp is not a Date: {ms}"))),
    }
}

// ---- Shapes ---------------------------------------------------------------------------------

/// `ruleShape`: every column the API exposes, dates as epoch milliseconds.
fn rule_json(rule: &TargetingRuleRow) -> Value {
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("targeting_rule"));
    out.insert("id".to_owned(), json!(rule.id));
    out.insert("project_id".to_owned(), json!(rule.project_id));
    out.insert("name".to_owned(), json!(rule.name));
    out.insert("audience_id".to_owned(), json!(rule.audience_id));
    out.insert("offering_id".to_owned(), json!(rule.offering_id));
    out.insert("placements".to_owned(), rule.placements.clone());
    out.insert("position".to_owned(), json!(rule.position));
    out.insert("state".to_owned(), json!(rule.state));
    out.insert(
        "starts_at".to_owned(),
        json!(rule.starts_at.map(|date| date.timestamp_millis())),
    );
    out.insert(
        "ends_at".to_owned(),
        json!(rule.ends_at.map(|date| date.timestamp_millis())),
    );
    out.insert("revision".to_owned(), json!(rule.revision));
    out.insert(
        "created_at".to_owned(),
        json!(rule.created_at.timestamp_millis()),
    );
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_shape_is_the_typescript_rule_shape() {
        let rule = TargetingRuleRow {
            id: "trgtus00000001".to_owned(),
            project_id: "proj".to_owned(),
            name: "US first".to_owned(),
            audience_id: Some("audus0000000001".to_owned()),
            offering_id: "ofrng_default".to_owned(),
            placements: json!({ "gate": "ofrng_trial", "none": null }),
            position: 2,
            state: "active".to_owned(),
            starts_at: Some(DateTime::from_timestamp_millis(1_788_264_000_000).unwrap()),
            ends_at: None,
            revision: 3,
            created_at: DateTime::from_timestamp_millis(1_788_000_000_000).unwrap(),
        };
        assert_eq!(
            rule_json(&rule),
            json!({
                "object": "targeting_rule",
                "id": "trgtus00000001",
                "project_id": "proj",
                "name": "US first",
                "audience_id": "audus0000000001",
                "offering_id": "ofrng_default",
                "placements": { "gate": "ofrng_trial", "none": null },
                "position": 2,
                "state": "active",
                "starts_at": 1_788_264_000_000i64,
                "ends_at": null,
                "revision": 3,
                "created_at": 1_788_000_000_000i64,
            })
        );
    }

    #[test]
    fn dates_outside_the_javascript_range_are_internal_errors() {
        assert_eq!(date(None), Ok(None));
        assert_eq!(
            date(Some(1_788_264_000_000.0)),
            Ok(Some(
                DateTime::from_timestamp_millis(1_788_264_000_000).unwrap()
            ))
        );
        assert_eq!(
            date(Some(1e30)).unwrap_err().status,
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }
}
