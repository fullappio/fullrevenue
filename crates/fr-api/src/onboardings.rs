//! Adapty-style Onboardings API:
//! - Management v2 (`/v2/projects/{project_id}/onboardings…`, templates, validate, publish, analytics)
//! - SDK v1 (`/v1/subscribers/{id}/onboardings`, `/v1/subscribers/{id}/onboardings/{oid}/events`)

use std::collections::BTreeMap;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Duration};
use fr_db::onboardings::{NewOnboarding, NewOnboardingEvent, OnboardingRow};
use fr_onboardings::{
    FunnelEventInput, TEMPLATES, build_template, compute_funnel_report, extract_paywall_variables,
    extract_subscriber_attributes, normalize_for_sdk, validate_onboarding,
};
use serde_json::{Value, json};

use crate::AppState;
use crate::error::SdkError;
use crate::sdk;
use crate::v2::{
    self, V2Error, authorize, database, first, not_found, paginate, read_json, request_now,
};

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/onboarding_templates",
            get(templates_list),
        )
        .route(
            "/v2/projects/{project_id}/onboardings",
            get(onboardings_list).post(onboarding_create),
        )
        .route(
            "/v2/projects/{project_id}/onboardings/{onboarding_id}",
            get(onboarding_detail)
                .post(onboarding_update)
                .delete(onboarding_delete),
        )
        .route(
            "/v2/projects/{project_id}/onboardings/{onboarding_id}/actions/validate",
            post(onboarding_validate),
        )
        .route(
            "/v2/projects/{project_id}/onboardings/{onboarding_id}/actions/publish",
            post(onboarding_publish),
        )
        .route(
            "/v2/projects/{project_id}/onboardings/{onboarding_id}/actions/unpublish",
            post(onboarding_unpublish),
        )
        .route(
            "/v2/projects/{project_id}/onboardings/{onboarding_id}/analytics",
            get(onboarding_analytics),
        )
}

/// SDK v1 onboarding routes (mounted inside the SDK CORS + subscriber-gate layer).
pub(crate) fn sdk_routes() -> Router<AppState> {
    Router::new()
        .route("/v1/subscribers/{id}/onboardings", get(sdk_get_onboarding))
        .route(
            "/v1/subscribers/{id}/onboardings/{onboarding_id}/events",
            post(sdk_post_events),
        )
}

fn new_id(prefix: &str) -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::getrandom(&mut bytes);
    fr_core::ids::new_id(prefix, 12, &bytes)
}

fn shape(row: &OnboardingRow, include_docs: bool) -> Value {
    let mut obj = json!({
        "object": "onboarding",
        "id": row.id,
        "project_id": row.project_id,
        "identifier": row.identifier,
        "name": row.name,
        "placement": row.placement,
        "status": row.status,
        "revision": row.revision,
        "audience_id": row.audience_id,
        "priority": row.priority,
        "has_published": row.published.is_some() && row.status == "published",
        "published_at": row.published_at.map(|t| t.timestamp_millis()),
        "created_at": row.created_at.timestamp_millis(),
        "updated_at": row.updated_at.timestamp_millis(),
    });
    if include_docs && let Some(map) = obj.as_object_mut() {
        map.insert("draft".to_owned(), row.draft.clone().unwrap_or(Value::Null));
        map.insert(
            "published".to_owned(),
            row.published.clone().unwrap_or(Value::Null),
        );
    }
    obj
}

// ---- Management v2 handlers ------------------------------------------------------------------

async fn templates_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read",
        )
        .await?;
        Ok::<Value, V2Error>(json!({
            "object": "list",
            "items": TEMPLATES,
            "next_page": null,
        }))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn onboardings_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read",
        )
        .await?;
        let rows = fr_db::onboardings::list(&client, &project_id).await?;
        let include_docs = v2::expands(&query).contains("doc");
        paginate(
            &uri,
            &query,
            &rows,
            |r| r.id.clone(),
            |r| r.created_at.timestamp_millis(),
            |r| shape(r, include_docs),
        )
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn onboarding_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read_write",
        )
        .await?;
        let payload = read_json(&body)?;
        let Some(obj) = payload.as_object() else {
            return Err(V2Error::param(
                "Request body must be a JSON object.",
                "body",
            ));
        };
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| V2Error::param("name is required.", "name"))?;
        let raw_ident = obj
            .get("identifier")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let identifier = match raw_ident {
            Some(s) => s.to_owned(),
            None => slugify_identifier(name),
        };
        if fr_db::onboardings::find_by_identifier(&client, &project_id, &identifier)
            .await?
            .is_some()
        {
            return Err(V2Error::new(
                StatusCode::CONFLICT,
                "resource_already_exists",
                format!("An onboarding with identifier '{identifier}' already exists."),
            ));
        }
        let placement = obj
            .get("placement")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let audience_id = obj
            .get("audience_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let priority = obj
            .get("priority")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .clamp(-1000, 1000) as i32;
        let paywall_offering_id = obj
            .get("paywall_offering_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let draft = if let Some(doc) = obj.get("draft").filter(|v| !v.is_null()) {
            doc.clone()
        } else {
            let tpl = obj
                .get("template_id")
                .and_then(Value::as_str)
                .unwrap_or("simple_welcome");
            build_template(tpl, paywall_offering_id).ok_or_else(|| {
                V2Error::param(format!("Unknown template_id '{tpl}'."), "template_id")
            })?
        };

        let now = request_now(&state);
        let id = new_id("onb");
        let row = fr_db::onboardings::insert(
            &client,
            &NewOnboarding {
                id: &id,
                project_id: &project_id,
                identifier: &identifier,
                name,
                placement,
                audience_id,
                priority,
                draft: Some(&draft),
                now,
            },
        )
        .await?;
        let ver_id = new_id("onbv");
        fr_db::onboardings::insert_version(
            &client,
            &ver_id,
            &row.id,
            &project_id,
            1,
            "draft",
            &draft,
            now,
        )
        .await?;
        Ok::<Value, V2Error>(shape(&row, true))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn onboarding_detail(
    State(state): State<AppState>,
    Path((project_id, onboarding_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read",
        )
        .await?;
        let row = fr_db::onboardings::find(&client, &project_id, &onboarding_id)
            .await?
            .ok_or_else(|| not_found("Onboarding"))?;
        let versions = fr_db::onboardings::list_versions(&client, &project_id, &row.id).await?;
        let mut out = shape(&row, true);
        if let Some(map) = out.as_object_mut() {
            map.insert(
                "versions".to_owned(),
                json!(
                    versions
                        .into_iter()
                        .map(|v| json!({
                            "id": v.id,
                            "revision": v.revision,
                            "state": v.state,
                            "created_at": v.created_at.timestamp_millis(),
                        }))
                        .collect::<Vec<_>>()
                ),
            );
            if let Some(draft) = &row.draft {
                map.insert("validation".to_owned(), json!(validate_onboarding(draft)));
            }
        }
        Ok::<Value, V2Error>(out)
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn onboarding_update(
    State(state): State<AppState>,
    Path((project_id, onboarding_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read_write",
        )
        .await?;
        let mut row = fr_db::onboardings::find(&client, &project_id, &onboarding_id)
            .await?
            .ok_or_else(|| not_found("Onboarding"))?;
        let payload = read_json(&body)?;
        let Some(obj) = payload.as_object() else {
            return Err(V2Error::param(
                "Request body must be a JSON object.",
                "body",
            ));
        };
        if let Some(name) = obj.get("name").and_then(Value::as_str).map(str::trim) {
            if name.is_empty() {
                return Err(V2Error::param("name cannot be empty.", "name"));
            }
            row.name = name.to_owned();
        }
        if let Some(ident) = obj.get("identifier").and_then(Value::as_str).map(str::trim) {
            if ident.is_empty() {
                return Err(V2Error::param("identifier cannot be empty.", "identifier"));
            }
            if ident != row.identifier
                && fr_db::onboardings::find_by_identifier(&client, &project_id, ident)
                    .await?
                    .is_some()
            {
                return Err(V2Error::new(
                    StatusCode::CONFLICT,
                    "resource_already_exists",
                    format!("An onboarding with identifier '{ident}' already exists."),
                ));
            }
            row.identifier = ident.to_owned();
        }
        if let Some(val) = obj.get("placement") {
            row.placement = val
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        if let Some(val) = obj.get("audience_id") {
            row.audience_id = val
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        if let Some(prio) = obj.get("priority").and_then(Value::as_i64) {
            row.priority = prio.clamp(-1000, 1000) as i32;
        }
        let now = request_now(&state);
        if let Some(draft) = obj.get("draft") {
            if !draft.is_object() {
                return Err(V2Error::param("draft must be a JSON object.", "draft"));
            }
            row.draft = Some(draft.clone());
            row.revision += 1;
            let ver_id = new_id("onbv");
            fr_db::onboardings::insert_version(
                &client,
                &ver_id,
                &row.id,
                &project_id,
                row.revision,
                "draft",
                draft,
                now,
            )
            .await?;
        }
        row.updated_at = now;
        let saved = fr_db::onboardings::save(&client, &row).await?;
        Ok::<Value, V2Error>(shape(&saved, true))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn onboarding_delete(
    State(state): State<AppState>,
    Path((project_id, onboarding_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read_write",
        )
        .await?;
        if !fr_db::onboardings::delete(&client, &project_id, &onboarding_id).await? {
            return Err(not_found("Onboarding"));
        }
        let now = request_now(&state);
        Ok::<Value, V2Error>(json!({
            "object": "onboarding",
            "id": onboarding_id,
            "deleted_at": now.timestamp_millis(),
        }))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn onboarding_validate(
    State(state): State<AppState>,
    Path((project_id, onboarding_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read",
        )
        .await?;
        let doc = if body.is_empty() {
            let row = fr_db::onboardings::find(&client, &project_id, &onboarding_id)
                .await?
                .ok_or_else(|| not_found("Onboarding"))?;
            row.draft
                .or(row.published)
                .ok_or_else(|| V2Error::param("Onboarding has no draft document.", "draft"))?
        } else {
            read_json(&body)?
        };
        Ok::<Value, V2Error>(json!(validate_onboarding(&doc)))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn onboarding_publish(
    State(state): State<AppState>,
    Path((project_id, onboarding_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read_write",
        )
        .await?;
        let mut row = fr_db::onboardings::find(&client, &project_id, &onboarding_id)
            .await?
            .ok_or_else(|| not_found("Onboarding"))?;
        let draft = row
            .draft
            .clone()
            .ok_or_else(|| V2Error::param("Onboarding has no draft to publish.", "draft"))?;
        let validation = validate_onboarding(&draft);
        if !validation.valid {
            return Ok((
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({
                    "object": "error",
                    "type": "unprocessable_entity_error",
                    "message": "Onboarding failed validation and cannot be published.",
                    "validation": validation,
                }),
            ));
        }
        let now = request_now(&state);
        row.revision += 1;
        row.published = Some(draft.clone());
        row.status = "published".to_owned();
        row.published_at = Some(now);
        row.updated_at = now;
        let saved = fr_db::onboardings::save(&client, &row).await?;
        let ver_id = new_id("onbv");
        fr_db::onboardings::insert_version(
            &client,
            &ver_id,
            &saved.id,
            &project_id,
            saved.revision,
            "published",
            &draft,
            now,
        )
        .await?;
        Ok::<(StatusCode, Value), V2Error>((StatusCode::OK, shape(&saved, true)))
    }
    .await;
    match answer {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn onboarding_unpublish(
    State(state): State<AppState>,
    Path((project_id, onboarding_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read_write",
        )
        .await?;
        let mut row = fr_db::onboardings::find(&client, &project_id, &onboarding_id)
            .await?
            .ok_or_else(|| not_found("Onboarding"))?;
        let now = request_now(&state);
        row.status = "draft".to_owned();
        row.updated_at = now;
        let saved = fr_db::onboardings::save(&client, &row).await?;
        Ok::<Value, V2Error>(shape(&saved, true))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

async fn onboarding_analytics(
    State(state): State<AppState>,
    Path((project_id, onboarding_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read",
        )
        .await?;
        let row = fr_db::onboardings::find(&client, &project_id, &onboarding_id)
            .await?
            .ok_or_else(|| not_found("Onboarding"))?;
        let days = first(&query, "days")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(30)
            .clamp(1, 365);
        let env = first(&query, "environment");
        let since = request_now(&state) - Duration::days(days);
        let events =
            fr_db::onboardings::list_events(&client, &project_id, &row.id, Some(since), env)
                .await?;
        let inputs: Vec<FunnelEventInput> = events
            .into_iter()
            .map(|e| FunnelEventInput {
                session_id: e.session_id,
                event_type: e.event_type,
                screen_id: e.screen_id,
                payload: e.payload,
            })
            .collect();
        let doc = row.published.as_ref().or(row.draft.as_ref());
        let report = compute_funnel_report(doc, &inputs);
        Ok::<Value, V2Error>(json!({
            "object": "onboarding_analytics",
            "onboarding_id": row.id,
            "days": days,
            "report": report,
        }))
    }
    .await;
    match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    }
}

// ---- SDK v1 handlers -------------------------------------------------------------------------

async fn sdk_get_onboarding(
    State(state): State<AppState>,
    Path(raw_user_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    let now = state.now();
    let answer = async {
        let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
        let client = fr_db::connect(database_url)
            .await
            .map_err(|_| SdkError::MissingDatabase)?;
        let auth = sdk::authorize(&client, &headers).await?;
        let app_user_id = sdk::path_app_user_id(&raw_user_id)?;
        let _customer =
            fr_db::models::get_or_create_customer(&client, &auth.project_id, &app_user_id, now)
                .await?;
        let placement = first(&query, "placement");
        let locale =
            first(&query, "locale").or_else(|| sdk::header_str(&headers, "accept-language"));

        let published =
            fr_db::onboardings::list_published(&client, &auth.project_id, placement).await?;
        let chosen = published.into_iter().next();
        match chosen {
            None => Ok::<Value, SdkError>(json!({
                "onboarding": null,
                "placement": placement,
            })),
            Some(row) => {
                let normalized = row
                    .published
                    .as_ref()
                    .map(|doc| normalize_for_sdk(doc, locale))
                    .unwrap_or(Value::Null);
                Ok(json!({
                    "onboarding": {
                        "id": row.id,
                        "identifier": row.identifier,
                        "name": row.name,
                        "placement": row.placement,
                        "revision": row.revision,
                        "document": normalized,
                    },
                    "placement": placement,
                }))
            }
        }
    }
    .await;
    let mut response = match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    };
    sdk::set_request_time(&mut response, now);
    response
}

async fn sdk_post_events(
    State(state): State<AppState>,
    Path((raw_user_id, onboarding_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let now = state.now();
    let answer = async {
        let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
        let client = fr_db::connect(database_url)
            .await
            .map_err(|_| SdkError::MissingDatabase)?;
        let auth = sdk::authorize(&client, &headers).await?;
        let app_user_id = sdk::path_app_user_id(&raw_user_id)?;
        let (customer, _) =
            fr_db::models::get_or_create_customer(&client, &auth.project_id, &app_user_id, now)
                .await?;
        let onboarding = fr_db::onboardings::find(&client, &auth.project_id, &onboarding_id)
            .await?
            .ok_or_else(|| SdkError::BadRequest("Onboarding not found.".to_owned()))?;
        let parsed = sdk::parse_body(&body);
        let environment = if sdk::header_str(&headers, "x-is-sandbox") == Some("true")
            || auth.app_type.as_deref() == Some("test_store")
        {
            "sandbox"
        } else {
            "production"
        };

        let mut recorded = 0u64;
        if let Some(events) = parsed.get("events").and_then(Value::as_array) {
            for ev in events.iter().take(100) {
                let Some(obj) = ev.as_object() else {
                    continue;
                };
                let ev_type = obj
                    .get("type")
                    .or_else(|| obj.get("event_type"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if ev_type.is_empty() {
                    continue;
                }
                let ev_id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| new_id("onbe"));
                let session_id = obj
                    .get("session_id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&app_user_id);
                let screen_id = obj.get("screen_id").and_then(Value::as_str);
                let payload = obj.get("payload").cloned().unwrap_or_else(|| json!({}));
                let occurred_at = obj
                    .get("timestamp_ms")
                    .and_then(Value::as_i64)
                    .and_then(DateTime::from_timestamp_millis)
                    .unwrap_or(now);
                let inserted = fr_db::onboardings::insert_event(
                    &client,
                    &NewOnboardingEvent {
                        id: &ev_id,
                        project_id: &auth.project_id,
                        app_id: auth.app_id.as_deref(),
                        onboarding_id: &onboarding.id,
                        revision: Some(onboarding.revision),
                        customer_id: Some(&customer.id),
                        app_user_id: &app_user_id,
                        session_id,
                        event_type: ev_type,
                        screen_id,
                        payload: &payload,
                        environment,
                        occurred_at,
                        created_at: now,
                    },
                )
                .await?;
                if inserted {
                    recorded += 1;
                }
            }
        }

        // Automatically sync quiz answers to subscriber attributes & return paywall custom variables.
        let mut synced_attributes = BTreeMap::new();
        let mut paywall_variables = BTreeMap::new();
        if let Some(answers_obj) = parsed.get("answers").and_then(Value::as_object) {
            let answers: BTreeMap<String, Value> = answers_obj
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            paywall_variables = extract_paywall_variables(&answers);
            if let Some(doc) = onboarding.published.as_ref().or(onboarding.draft.as_ref()) {
                synced_attributes = extract_subscriber_attributes(doc, &answers);
                let ts_ms = now.timestamp_millis();
                for (k, v) in &synced_attributes {
                    fr_db::deep_links::upsert_customer_attribute(
                        &client,
                        &customer.id,
                        k,
                        v,
                        ts_ms,
                    )
                    .await?;
                }
            }
        }

        Ok::<Value, SdkError>(json!({
            "recorded": recorded,
            "synced_attributes": synced_attributes,
            "paywall_custom_variables": paywall_variables,
        }))
    }
    .await;
    let mut response = match answer {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(err) => err.into_response(),
    };
    sdk::set_request_time(&mut response, now);
    response
}

fn slugify_identifier(name: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        new_id("onb")
    } else {
        trimmed.to_owned()
    }
}
