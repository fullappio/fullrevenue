//! Project settings, audit logs, compliance exports, collaborators and role mappings (v2).
//!
//! Sources:
//! - `apps/server/src/routes/v2/setup.ts` and `project-settings.ts` (project root, brand, blocked
//!   customers, Verified Metrics);
//! - `apps/server/src/routes/v2/members.ts`, `services/members.ts`, `services/account-email.ts`
//!   (collaborators and invites);
//! - `apps/server/src/routes/v2/audit.ts`, `apps/server/src/routes/v2/paywalls.ts` (media assets and
//!   fonts), `ee/server/orgs.ts` (organization audit log, role mappings), `ee/server/exports.ts` and
//!   `ee/server/retention.ts` (signed compliance exports and the retention purge).
//!
//! Wire rules kept exactly: the list envelope and `(time, id)` cursors, the zod validation messages
//! (`${path}: ${message}` with the path as `param`), the dashboard-session rules for collaborators,
//! the 409s on duplicate slugs/domains and the signed export headers.
//!
//! Merge line: `.merge(v2::settings::routes())` in `router_with_state` while this module is
//! declared under `v2`; `.merge(settings::routes())` once it moves to the crate root.
//!
//! Known gaps versus the TypeScript (deliberate, recorded for the merge):
//! - Cloudflare for SaaS certificates for the verified-metrics domain go through the deployment's
//!   Cloudflare gateway: a verified domain gets a custom hostname, a changed or failed one loses it.
//!   Without a gateway the document reports the manual certificate mode.
//! - The DNS check reads records through the configured SSO transport (the only outbound HTTP seam
//!   on `AppState`); a deployment without one reports "DNS could not be checked".
//! - `PATCH /v2/projects/{id}` is an alias for the TypeScript's `POST` update (the dashboard sends
//!   `POST`; the task asked for `PATCH` too).
//! - The audit middleware that writes `audit_logs` rows is `crate::v2::audit`; this module has the
//!   reads, exports and the retention purge.
//! - The retention tick (`enterpriseTick`) is `crate::ee::run_enterprise_tick`, run every minute by
//!   the Worker cron and the self-hosted archive tick.

use std::collections::{BTreeMap, BTreeSet};

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::metrics::{self, HistoryMetric};
use crate::organizations::{admin_context, role_name, role_names};
use crate::v2::{
    self, Principal, V2Error, authorize, authorize_principal, database, first, js_number, list_of,
    not_found, page_limit, read_json, request_now, utf16_len, zod_issue, zod_type,
};

/// The routes this module owns. The merge line in `router_with_state` is
/// `.merge(settings::routes())`.
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}",
            get(project_get).post(project_patch).patch(project_patch),
        )
        .route(
            "/v2/projects/{project_id}/brand",
            get(brand_get).post(brand_post),
        )
        .route(
            "/v2/projects/{project_id}/blocked_customers",
            get(blocked_list).post(blocked_create),
        )
        .route(
            "/v2/projects/{project_id}/blocked_customers/{app_user_id}",
            get(blocked_show).delete(blocked_delete),
        )
        .route(
            "/v2/projects/{project_id}/verified_metrics",
            get(verified_get).post(verified_save),
        )
        .route(
            "/v2/projects/{project_id}/verified_metrics/slug_availability",
            get(verified_slug_availability),
        )
        .route(
            "/v2/projects/{project_id}/verified_metrics/actions/publish",
            post(verified_publish),
        )
        .route(
            "/v2/projects/{project_id}/verified_metrics/actions/unpublish",
            post(verified_unpublish),
        )
        .route(
            "/v2/projects/{project_id}/verified_metrics/monthly_history",
            get(verified_monthly_history),
        )
        .route(
            "/v2/projects/{project_id}/verified_metrics/domain",
            put(verified_domain_set),
        )
        .route(
            "/v2/projects/{project_id}/verified_metrics/domain/actions/verify",
            post(verified_domain_verify),
        )
        .route(
            "/v2/projects/{project_id}/collaborators",
            get(collaborators_list),
        )
        .route(
            "/v2/projects/{project_id}/collaborators/{user_id}",
            post(collaborator_update).delete(collaborator_delete),
        )
        .route(
            "/v2/projects/{project_id}/invites",
            get(invites_list).post(invite_create),
        )
        .route(
            "/v2/projects/{project_id}/invites/{invite_id}",
            delete(invite_revoke),
        )
        .route(
            "/v2/projects/{project_id}/invites/{invite_id}/actions/resend",
            post(invite_resend),
        )
        .route("/v2/projects/{project_id}/audit_logs", get(audit_list))
        .route(
            "/v2/projects/{project_id}/media_assets",
            get(media_assets_list).post(media_asset_create),
        )
        .route(
            "/v2/projects/{project_id}/fonts",
            get(fonts_list).post(font_create),
        )
        .route(
            "/v2/projects/{project_id}/fonts/{font_id}",
            delete(font_delete),
        )
        .route("/v2/organizations/{org_id}/audit_logs", get(org_audit_list))
        .route(
            "/v2/organizations/{org_id}/exports/public_key",
            get(export_public_key),
        )
        .route("/v2/organizations/{org_id}/exports/{kind}", get(export_get))
        .route(
            "/v2/organizations/{org_id}/role_mappings",
            get(role_mappings_list).post(role_mappings_save),
        )
        .route(
            "/v2/organizations/{org_id}/role_mappings/{mapping_id}",
            delete(role_mappings_delete),
        )
}

// ---- Answers ----------------------------------------------------------------------------------

fn ok(result: Result<Value, V2Error>) -> Response {
    match result {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

fn created(result: Result<Value, V2Error>) -> Response {
    match result {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

// ---- Project root -----------------------------------------------------------------------------

/// `projectSettingsShape`: the project shape `GET/POST /v2/projects/:id` and the ownership transfer
/// answer with.
pub(crate) fn project_settings_json(
    row: &fr_db::settings::ProjectRow,
    owner: Option<&fr_db::settings::UserRow>,
) -> Value {
    project_shape(row, owner)
}

fn project_shape(
    row: &fr_db::settings::ProjectRow,
    owner: Option<&fr_db::settings::UserRow>,
) -> Value {
    json!({
        "object": "project",
        "id": row.id,
        "name": row.name,
        "created_at": row.created_at.timestamp_millis(),
        "icon_url": null,
        "icon_url_large": null,
        "transfer_behavior": row.transfer_behavior,
        "sandbox_transfer_behavior": row.sandbox_transfer_behavior,
        "sandbox_testing_access": row.sandbox_testing_access,
        "sandbox_testers": row.sandbox_testers,
        "owner": owner.map(|user| json!({ "id": user.id, "email": user.email, "name": user.name })),
    })
}

async fn project_get(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    ok(project_get_answer(&state, &project_id, &headers).await)
}

async fn project_get_answer(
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
    let row = fr_db::settings::project(&client, project_id)
        .await?
        .ok_or_else(|| not_found("Project"))?;
    let owner = match &row.owner_user_id {
        Some(id) => fr_db::settings::user(&client, id).await?,
        None => None,
    };
    Ok(project_shape(&row, owner.as_ref()))
}

async fn project_patch(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    ok(project_patch_answer(&state, &project_id, &headers, &body).await)
}

async fn project_patch_answer(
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
    let body = read_json(body)?;
    let parsed = parse_project_update(&body)?;
    let row = fr_db::settings::project(&client, project_id)
        .await?
        .ok_or_else(|| not_found("Project"))?;
    if parsed.is_empty() {
        let owner = match &row.owner_user_id {
            Some(id) => fr_db::settings::user(&client, id).await?,
            None => None,
        };
        return Ok(project_shape(&row, owner.as_ref()));
    }
    let update = fr_db::settings::ProjectUpdate {
        name: parsed.name.as_deref(),
        transfer_behavior: parsed.transfer_behavior.as_deref(),
        sandbox_transfer_behavior: parsed
            .sandbox_transfer_behavior
            .as_ref()
            .map(|value| value.as_deref()),
        sandbox_testing_access: parsed.sandbox_testing_access.as_deref(),
        sandbox_testers: parsed.sandbox_testers.as_deref(),
    };
    let row = fr_db::settings::update_project(&client, project_id, &update)
        .await?
        .ok_or_else(|| not_found("Project"))?;
    let owner = match &row.owner_user_id {
        Some(id) => fr_db::settings::user(&client, id).await?,
        None => None,
    };
    Ok(project_shape(&row, owner.as_ref()))
}

const TRANSFER_BEHAVIORS: [&str; 4] = ["transfer", "transfer_if_no_active", "keep", "share"];
const SANDBOX_ACCESS: [&str; 3] = ["anybody", "allowlist", "nobody"];

#[derive(Default)]
struct ProjectUpdateInput {
    name: Option<String>,
    transfer_behavior: Option<String>,
    sandbox_transfer_behavior: Option<Option<String>>,
    sandbox_testing_access: Option<String>,
    sandbox_testers: Option<Vec<String>>,
}

impl ProjectUpdateInput {
    fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.transfer_behavior.is_none()
            && self.sandbox_transfer_behavior.is_none()
            && self.sandbox_testing_access.is_none()
            && self.sandbox_testers.is_none()
    }
}

fn object(body: &Value) -> Result<&Map<String, Value>, V2Error> {
    body.as_object()
        .ok_or_else(|| zod_issue("", format!("Expected object, received {}", zod_type(body))))
}

fn parse_project_update(body: &Value) -> Result<ProjectUpdateInput, V2Error> {
    let map = object(body)?;
    let mut out = ProjectUpdateInput::default();
    if let Some(value) = map.get("name") {
        let Some(name) = value.as_str() else {
            return Err(zod_issue(
                "name",
                format!("Expected string, received {}", zod_type(value)),
            ));
        };
        let name = name.trim();
        let len = utf16_len(name);
        if len == 0 {
            return Err(zod_issue("name", "must not be empty"));
        }
        if len > 100 {
            return Err(zod_issue(
                "name",
                "String must contain at most 100 character(s)",
            ));
        }
        out.name = Some(name.to_owned());
    }
    if let Some(value) = map.get("transfer_behavior") {
        let behavior = enum_field(value, "transfer_behavior", &TRANSFER_BEHAVIORS)?;
        out.transfer_behavior = Some(behavior);
    }
    if let Some(value) = map.get("sandbox_transfer_behavior") {
        if value.is_null() {
            out.sandbox_transfer_behavior = Some(None);
        } else {
            let behavior = enum_field(value, "sandbox_transfer_behavior", &TRANSFER_BEHAVIORS)?;
            out.sandbox_transfer_behavior = Some(Some(behavior));
        }
    }
    if let Some(value) = map.get("sandbox_testing_access") {
        let access = enum_field(value, "sandbox_testing_access", &SANDBOX_ACCESS)?;
        out.sandbox_testing_access = Some(access);
    }
    if let Some(value) = map.get("sandbox_testers") {
        let Some(items) = value.as_array() else {
            return Err(zod_issue(
                "sandbox_testers",
                format!("Expected array, received {}", zod_type(value)),
            ));
        };
        if items.len() > 500 {
            return Err(zod_issue(
                "sandbox_testers",
                "Array must contain at most 500 element(s)",
            ));
        }
        let mut testers: Vec<String> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let Some(text) = item.as_str() else {
                return Err(zod_issue(
                    &format!("sandbox_testers.{index}"),
                    format!("Expected string, received {}", zod_type(item)),
                ));
            };
            let text = text.trim();
            if utf16_len(text) > 100 {
                return Err(zod_issue(
                    &format!("sandbox_testers.{index}"),
                    "String must contain at most 100 character(s)",
                ));
            }
            if !text.is_empty() {
                testers.push(text.to_owned());
            }
        }
        let mut seen = BTreeSet::new();
        testers.retain(|tester| seen.insert(tester.clone()));
        out.sandbox_testers = Some(testers);
    }
    Ok(out)
}

fn enum_field(value: &Value, param: &str, allowed: &[&str]) -> Result<String, V2Error> {
    let Some(text) = value.as_str() else {
        return Err(zod_issue(
            param,
            format!("Expected string, received {}", zod_type(value)),
        ));
    };
    if !allowed.contains(&text) {
        return Err(zod_issue(
            param,
            format!(
                "Invalid enum value. Expected {}, received '{}'",
                allowed
                    .iter()
                    .map(|item| format!("'{item}'"))
                    .collect::<Vec<_>>()
                    .join(" | "),
                text
            ),
        ));
    }
    Ok(text.to_owned())
}

// ---- Brand ------------------------------------------------------------------------------------

/// `brandOf`: a stored value that no longer validates reads as empty, like the TypeScript's
/// `safeParse(...).success ? data : {}`.
#[derive(Clone, PartialEq)]
struct Brand {
    color_presets: Vec<ColorPreset>,
    gradient_presets: Vec<GradientPreset>,
}

#[derive(Clone, PartialEq)]
struct ColorPreset {
    key: String,
    name: String,
    light: String,
    dark: Option<String>,
}

#[derive(Clone, PartialEq)]
struct GradientPoint {
    color: String,
    percent: i64,
}

#[derive(Clone, PartialEq)]
struct GradientPreset {
    key: String,
    name: String,
    kind: String,
    degrees: Option<i64>,
    points: Vec<GradientPoint>,
    dark_points: Option<Vec<GradientPoint>>,
}

impl Brand {
    fn to_json(&self) -> Value {
        json!({
            "color_presets": self.color_presets.iter().map(|preset| json!({
                "key": preset.key, "name": preset.name, "light": preset.light, "dark": preset.dark,
            })).collect::<Vec<_>>(),
            "gradient_presets": self.gradient_presets.iter().map(|preset| {
                let mut value = json!({
                    "key": preset.key, "name": preset.name, "type": preset.kind,
                    "points": preset.points.iter().map(|point| json!({ "color": point.color, "percent": point.percent })).collect::<Vec<_>>(),
                    "dark_points": preset.dark_points.as_ref().map(|points| points.iter().map(|point| json!({ "color": point.color, "percent": point.percent })).collect::<Vec<_>>()),
                });
                if preset.kind == "linear" {
                    value["degrees"] = json!(preset.degrees.unwrap_or(180));
                }
                value
            }).collect::<Vec<_>>(),
        })
    }
}

fn norm_hex(hex: &str) -> String {
    if hex.len() == 7 {
        format!("{hex}ff").to_lowercase()
    } else {
        hex.to_lowercase()
    }
}

fn hex_problem(value: &Value, param: &str) -> Result<String, V2Error> {
    let Some(text) = value.as_str() else {
        return Err(zod_issue(
            param,
            format!("Expected string, received {}", zod_type(value)),
        ));
    };
    let text = text.trim();
    let bytes = text.as_bytes();
    let valid = (bytes.len() == 7 || bytes.len() == 9)
        && bytes[0] == b'#'
        && bytes[1..].iter().all(u8::is_ascii_hexdigit);
    if !valid {
        return Err(zod_issue(param, "must be a #RRGGBB or #RRGGBBAA colour"));
    }
    Ok(text.to_owned())
}

fn int_in(value: &Value, param: &str, min: i64, max: i64) -> Result<i64, V2Error> {
    let number = match value {
        Value::Number(number) => number.as_f64(),
        _ => None,
    };
    let Some(number) = number.filter(|number| number.is_finite()) else {
        return Err(zod_issue(
            param,
            format!("Expected number, received {}", zod_type(value)),
        ));
    };
    if number.fract() != 0.0 {
        return Err(zod_issue(param, "Expected integer, received float"));
    }
    let number = number as i64;
    if number < min {
        return Err(zod_issue(
            param,
            format!("Number must be greater than or equal to {min}"),
        ));
    }
    if number > max {
        return Err(zod_issue(
            param,
            format!("Number must be less than or equal to {max}"),
        ));
    }
    Ok(number)
}

fn string_limit(value: &Value, param: &str, min: usize, max: usize) -> Result<String, V2Error> {
    let Some(text) = value.as_str() else {
        return Err(zod_issue(
            param,
            format!("Expected string, received {}", zod_type(value)),
        ));
    };
    let text = text.trim();
    let len = utf16_len(text);
    if len < min {
        return Err(zod_issue(
            param,
            format!("String must contain at least {min} character(s)"),
        ));
    }
    if len > max {
        return Err(zod_issue(
            param,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(text.to_owned())
}

fn parse_point(value: &Value, param: &str) -> Result<GradientPoint, V2Error> {
    let map = value.as_object().ok_or_else(|| {
        zod_issue(
            param,
            format!("Expected object, received {}", zod_type(value)),
        )
    })?;
    let color = hex_problem(
        map.get("color").unwrap_or(&Value::Null),
        &format!("{param}.color"),
    )?;
    let percent = int_in(
        map.get("percent").unwrap_or(&Value::Null),
        &format!("{param}.percent"),
        0,
        100,
    )?;
    Ok(GradientPoint { color, percent })
}

fn parse_points(value: &Value, param: &str) -> Result<Vec<GradientPoint>, V2Error> {
    let Some(items) = value.as_array() else {
        return Err(zod_issue(
            param,
            format!("Expected array, received {}", zod_type(value)),
        ));
    };
    if items.len() < 2 {
        return Err(zod_issue(param, "Array must contain at least 2 element(s)"));
    }
    if items.len() > 10 {
        return Err(zod_issue(param, "Array must contain at most 10 element(s)"));
    }
    items
        .iter()
        .enumerate()
        .map(|(index, item)| parse_point(item, &format!("{param}.{index}")))
        .collect()
}

fn parse_brand(body: &Value) -> Result<Brand, V2Error> {
    let map = object(body)?;
    let mut color_presets = Vec::new();
    let mut gradient_presets = Vec::new();
    if let Some(value) = map.get("color_presets") {
        let Some(items) = value.as_array() else {
            return Err(zod_issue(
                "color_presets",
                format!("Expected array, received {}", zod_type(value)),
            ));
        };
        if items.len() > 50 {
            return Err(zod_issue(
                "color_presets",
                "Array must contain at most 50 element(s)",
            ));
        }
        for (index, item) in items.iter().enumerate() {
            let path = format!("color_presets.{index}");
            let preset = item.as_object().ok_or_else(|| {
                zod_issue(
                    &path,
                    format!("Expected object, received {}", zod_type(item)),
                )
            })?;
            let key = string_limit(
                preset.get("key").unwrap_or(&Value::Null),
                &format!("{path}.key"),
                1,
                40,
            )?;
            if !key
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            {
                return Err(zod_issue(
                    &format!("{path}.key"),
                    "must use a-z, 0-9 and _ only",
                ));
            }
            let name = string_limit(
                preset.get("name").unwrap_or(&Value::Null),
                &format!("{path}.name"),
                1,
                60,
            )?;
            let light = hex_problem(
                preset.get("light").unwrap_or(&Value::Null),
                &format!("{path}.light"),
            )?;
            let dark = match preset.get("dark") {
                None | Some(Value::Null) => None,
                Some(value) => Some(hex_problem(value, &format!("{path}.dark"))?),
            };
            color_presets.push(ColorPreset {
                key,
                name,
                light: norm_hex(&light),
                dark: dark.map(|hex| norm_hex(&hex)),
            });
        }
    }
    if let Some(value) = map.get("gradient_presets") {
        let Some(items) = value.as_array() else {
            return Err(zod_issue(
                "gradient_presets",
                format!("Expected array, received {}", zod_type(value)),
            ));
        };
        if items.len() > 50 {
            return Err(zod_issue(
                "gradient_presets",
                "Array must contain at most 50 element(s)",
            ));
        }
        for (index, item) in items.iter().enumerate() {
            let path = format!("gradient_presets.{index}");
            let preset = item.as_object().ok_or_else(|| {
                zod_issue(
                    &path,
                    format!("Expected object, received {}", zod_type(item)),
                )
            })?;
            let key = string_limit(
                preset.get("key").unwrap_or(&Value::Null),
                &format!("{path}.key"),
                1,
                40,
            )?;
            if !key
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            {
                return Err(zod_issue(
                    &format!("{path}.key"),
                    "must use a-z, 0-9 and _ only",
                ));
            }
            let name = string_limit(
                preset.get("name").unwrap_or(&Value::Null),
                &format!("{path}.name"),
                1,
                60,
            )?;
            let kind = enum_field(
                preset.get("type").unwrap_or(&Value::Null),
                &format!("{path}.type"),
                &["linear", "radial"],
            )?;
            let degrees = match preset.get("degrees") {
                None => None,
                Some(value) => Some(int_in(value, &format!("{path}.degrees"), 0, 360)?),
            };
            let points = parse_points(
                preset.get("points").unwrap_or(&Value::Null),
                &format!("{path}.points"),
            )?;
            let dark_points = match preset.get("dark_points") {
                None | Some(Value::Null) => None,
                Some(value) => Some(parse_points(value, &format!("{path}.dark_points"))?),
            };
            gradient_presets.push(GradientPreset {
                key,
                name,
                kind,
                degrees,
                points,
                dark_points,
            });
        }
    }
    // The two lists share one key space (both become `ui_config.app.colors`).
    let mut seen = BTreeSet::new();
    for (list, keys) in [
        (
            "color_presets",
            color_presets
                .iter()
                .map(|preset| preset.key.clone())
                .collect::<Vec<_>>(),
        ),
        (
            "gradient_presets",
            gradient_presets
                .iter()
                .map(|preset| preset.key.clone())
                .collect::<Vec<_>>(),
        ),
    ] {
        for (index, key) in keys.iter().enumerate() {
            if !seen.insert(key.clone()) {
                let param = format!("{list}.{index}.key");
                return Err(V2Error {
                    status: StatusCode::BAD_REQUEST,
                    kind: "parameter_error",
                    message: format!(
                        "{param}: the key {key} is used twice. Colour and gradient presets share one set of keys."
                    ),
                    param: Some(list.to_owned()),
                    retryable: false,
                });
            }
        }
    }
    Ok(Brand {
        color_presets,
        gradient_presets,
    })
}

fn brand_of(raw: Option<&Value>) -> Brand {
    match raw {
        Some(value) if value.is_object() => parse_brand(value).unwrap_or(Brand {
            color_presets: Vec::new(),
            gradient_presets: Vec::new(),
        }),
        _ => Brand {
            color_presets: Vec::new(),
            gradient_presets: Vec::new(),
        },
    }
}

async fn brand_get(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    ok(brand_get_answer(&state, &project_id, &headers).await)
}

async fn brand_get_answer(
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
    let raw = fr_db::settings::project_brand(&client, project_id).await?;
    let mut body = json!({ "object": "brand" });
    let value = brand_of(raw.as_ref()).to_json();
    if let (Some(target), Some(source)) = (body.as_object_mut(), value.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    Ok(body)
}

async fn brand_post(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    ok(brand_post_answer(&state, &project_id, &headers, &body).await)
}

async fn brand_post_answer(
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
    let body = read_json(body)?;
    let parsed = parse_brand(&body)?;
    let current = fr_db::settings::project_brand(&client, project_id).await?;
    let previous = brand_of(current.as_ref());
    let map = object(&body)?;
    let merged = Brand {
        color_presets: if map.contains_key("color_presets") {
            parsed.color_presets
        } else {
            previous.color_presets
        },
        gradient_presets: if map.contains_key("gradient_presets") {
            parsed.gradient_presets
        } else {
            previous.gradient_presets
        },
    };
    // The two lists share one key space: validate them together, also when only one was sent.
    let merged = parse_brand(&merged.to_json())?;
    let value = merged.to_json();
    fr_db::settings::set_project_brand(&client, project_id, &value).await?;
    let mut answer = json!({ "object": "brand" });
    if let (Some(target), Some(source)) = (answer.as_object_mut(), value.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    Ok(answer)
}
// ---- Blocked customers ------------------------------------------------------------------------

fn blocked_json(
    row: &fr_db::settings::BlockedRow,
    users: &[(String, String)],
    known: &[String],
) -> Value {
    let blocked_by = row.blocked_by.as_deref().map(|actor| {
        if let Some(key_id) = actor.strip_prefix("key:") {
            json!({ "type": "api_key", "id": key_id, "email": null })
        } else {
            json!({
                "type": "user",
                "id": actor,
                "email": users.iter().find(|(id, _)| id == actor).map(|(_, email)| email.clone()),
            })
        }
    });
    json!({
        "object": "blocked_customer",
        "id": row.app_user_id,
        "app_user_id": row.app_user_id,
        "note": row.note,
        "blocked_at": row.blocked_at.timestamp_millis(),
        "blocked_by": blocked_by,
        "customer_exists": known.iter().any(|id| id == &row.app_user_id),
    })
}

async fn blocked_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    ok(blocked_list_answer(&state, &project_id, &headers, &query, &uri).await)
}

async fn blocked_list_answer(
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
        .filter(|s| !s.is_empty());
    let mut rows = fr_db::settings::blocked_customers(&client, project_id, search).await?;
    let limit = page_limit(query);
    let start = match first(query, "starting_after").filter(|value| !value.is_empty()) {
        None => 0,
        Some(cursor) => rows
            .iter()
            .position(|row| row.app_user_id == cursor)
            .map(|index| index + 1)
            .ok_or_else(|| {
                V2Error::param(
                    "starting_after does not match a blocked customer.",
                    "starting_after",
                )
            })?,
    };
    let more = start + limit < rows.len();
    let page: Vec<fr_db::settings::BlockedRow> =
        rows.drain(start.min(rows.len())..).take(limit).collect();
    let (users, known) = fr_db::settings::blocked_extras(&client, project_id, &page).await?;
    let items = page
        .iter()
        .map(|row| blocked_json(row, &users, &known))
        .collect();
    let cursor = if more {
        page.last().map(|row| row.app_user_id.clone())
    } else {
        None
    };
    Ok(list_of(uri, query, items, cursor))
}

async fn blocked_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    blocked_create_answer(&state, &project_id, &headers, &body).await
}

async fn blocked_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Response {
    let result: Result<(StatusCode, Value), V2Error> = async {
        let client = database(state).await?;
        let principal = authorize_principal(
            &client,
            state,
            headers,
            project_id,
            "customer_information:customers:read_write",
        )
        .await?;
        let body = read_json(body)?;
        let map = object(&body)?;
        let app_user_id = string_limit(
            map.get("app_user_id").unwrap_or(&Value::Null),
            "app_user_id",
            1,
            100,
        )?;
        let note = match map.get("note") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let Some(text) = value.as_str() else {
                    return Err(zod_issue(
                        "note",
                        format!("Expected string, received {}", zod_type(value)),
                    ));
                };
                let text = text.trim();
                if utf16_len(text) > 500 {
                    return Err(zod_issue(
                        "note",
                        "String must contain at most 500 character(s)",
                    ));
                }
                Some(text.to_owned())
            }
        };
        if let Some(existing) =
            fr_db::settings::blocked_customer(&client, project_id, &app_user_id).await?
        {
            let (users, known) = fr_db::settings::blocked_extras(
                &client,
                project_id,
                std::slice::from_ref(&existing),
            )
            .await?;
            return Ok((StatusCode::OK, blocked_json(&existing, &users, &known)));
        }
        let actor = match &principal {
            Principal::User { user_id, .. } => user_id.clone(),
            Principal::Key { id, .. } => format!("key:{id}"),
        };
        let row = fr_db::settings::insert_blocked(
            &client,
            project_id,
            &app_user_id,
            note.as_deref(),
            Some(&actor),
            request_now(state),
        )
        .await?;
        let (users, known) =
            fr_db::settings::blocked_extras(&client, project_id, std::slice::from_ref(&row))
                .await?;
        Ok((StatusCode::CREATED, blocked_json(&row, &users, &known)))
    }
    .await;
    match result {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn blocked_show(
    State(state): State<AppState>,
    Path((project_id, app_user_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:customers:read",
        )
        .await?;
        let row = fr_db::settings::blocked_customer(&client, &project_id, &app_user_id)
            .await?
            .ok_or_else(|| not_found("Blocked customer"))?;
        let (users, known) =
            fr_db::settings::blocked_extras(&client, &project_id, std::slice::from_ref(&row))
                .await?;
        Ok(blocked_json(&row, &users, &known))
    }
    .await)
}

async fn blocked_delete(
    State(state): State<AppState>,
    Path((project_id, app_user_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "customer_information:customers:read_write",
        )
        .await?;
        let row = fr_db::settings::blocked_customer(&client, &project_id, &app_user_id)
            .await?
            .ok_or_else(|| not_found("Blocked customer"))?;
        fr_db::settings::delete_blocked(&client, &project_id, &row.app_user_id).await?;
        Ok(json!({
            "object": "blocked_customer",
            "id": row.app_user_id,
            "app_user_id": row.app_user_id,
            "unblocked_at": request_now(&state).timestamp_millis(),
        }))
    }
    .await)
}

// ---- Verified Metrics -------------------------------------------------------------------------

const CHART_TYPES: [&str; 3] = ["number_sparkline", "numbers_only", "line"];
const LINE_MONTHS: i64 = 12;
const METRIC_IDS: [&str; 6] = [
    "mrr",
    "revenue",
    "active_subscriptions",
    "active_trials",
    "new_customers",
    "active_users",
];

fn default_metrics() -> Value {
    Value::Array(
        METRIC_IDS
            .iter()
            .map(|id| json!({ "id": id, "visible": true }))
            .collect(),
    )
}

fn slug_problem(slug: &str) -> Option<&'static str> {
    const RESERVED: [&str; 34] = [
        "about",
        "account",
        "admin",
        "api",
        "app",
        "assets",
        "auth",
        "billing",
        "blog",
        "dashboard",
        "docs",
        "help",
        "login",
        "new",
        "official",
        "pricing",
        "privacy",
        "revenuecat",
        "fullrevenue",
        "security",
        "settings",
        "signup",
        "static",
        "status",
        "support",
        "terms",
        "verified",
        "www",
        "contact",
        "careers",
        "legal",
        "cookies",
        "press",
        "download",
    ];
    let length = utf16_len(slug);
    if !(3..=40).contains(&length) {
        return Some("must be 3 to 40 characters");
    }
    if !slug
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Some("may use only a-z, 0-9 and -");
    }
    if slug.starts_with('-') || slug.ends_with('-') || slug.contains("--") {
        return Some("must not start or end with - or contain --");
    }
    if RESERVED.contains(&slug) {
        return Some("is reserved");
    }
    None
}

fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = true;
    for character in name.to_lowercase().chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    trimmed
        .chars()
        .take(40)
        .collect::<String>()
        .trim_end_matches('-')
        .to_string()
}

fn page_draft_slug(project_id: &str) -> String {
    let suffix = project_id
        .strip_prefix("proj")
        .unwrap_or(project_id)
        .to_lowercase();
    format!("app-{suffix}")
}

async fn draft_slug(client: &fr_db::Client, project_id: &str) -> Result<(String, String), V2Error> {
    let project = fr_db::settings::project(client, project_id)
        .await?
        .ok_or_else(|| not_found("Project"))?;
    let name = project.name;
    let mut base = slugify(&name);
    if slug_problem(&base).is_some() {
        base = page_draft_slug(project_id);
    }
    let mut slug = base.clone();
    let mut index = 2;
    while fr_db::settings::verified_slug_taken(client, &slug, project_id).await? {
        let prefix: String = base.chars().take(36).collect();
        slug = format!("{prefix}-{index}");
        index += 1;
    }
    let display_name: String = name.chars().take(60).collect();
    Ok((slug, display_name))
}

fn api_origin(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    state
        .api_url()
        .map(|url| url.trim_end_matches('/').to_owned())
        .unwrap_or_else(|| crate::offerings::request_origin(headers, uri))
}

fn cname_target(state: &AppState, origin: &str) -> String {
    if let Some(target) = state.custom_domain_target() {
        return target
            .trim()
            .to_lowercase()
            .trim_end_matches('.')
            .to_owned();
    }
    url::Url::parse(origin)
        .ok()
        .and_then(|url| url.host_str().map(str::to_lowercase))
        .unwrap_or_else(|| "localhost".to_owned())
}

fn verified_page_json(
    page: Option<&fr_db::settings::VerifiedPageRow>,
    slug: &str,
    display_name: &str,
    origin: &str,
    state: &AppState,
) -> Value {
    let domain = page.and_then(|page| page.custom_domain.as_deref()).map(|domain| {
        let verified = page.is_some_and(|page| page.domain_status == "verified");
        let certificate = if state.cloudflare_gateway().is_some() {
            json!({ "managed": "automatic",
                    "status": page
                        .and_then(|page| page.domain_ssl_status.clone())
                        .map(Value::String)
                        .unwrap_or(if verified { json!("pending") } else { Value::Null }),
                    "note": null })
        } else if state.edition() == crate::Edition::Cloud {
            json!({ "managed": "manual", "status": null,
                    "note": "FullRevenue adds the TLS certificate for your domain after it is verified, usually within one business day. Until then the page stays on its FullRevenue URL." })
        } else {
            json!({ "managed": "self_hosted", "status": null,
                    "note": "Serve this server over HTTPS for the domain (your proxy or load balancer holds its certificate)." })
        };
        json!({
            "domain": domain,
            "status": page.map(|page| page.domain_status.clone()).unwrap_or_else(|| "none".to_owned()),
            "url": if verified { json!(format!("https://{domain}")) } else { Value::Null },
            "verified_at": page.and_then(|page| page.domain_verified_at).map(|at| at.timestamp_millis()),
            "checked_at": page.and_then(|page| page.domain_checked_at).map(|at| at.timestamp_millis()),
            "error": page.and_then(|page| page.domain_error.clone()),
            "dns": [
                { "type": "CNAME", "name": domain, "value": cname_target(state, origin) },
                { "type": "TXT", "name": format!("_fullrevenue.{domain}"),
                  "value": format!("fullrevenue-verify={}", page.and_then(|page| page.domain_token.clone()).unwrap_or_default()) },
            ],
            "certificate": certificate,
        })
    });
    json!({
        "object": "verified_metrics",
        "status": page.map(|page| page.status.clone()).unwrap_or_else(|| "never_published".to_owned()),
        "slug": page.map(|page| page.slug.clone()).unwrap_or_else(|| slug.to_owned()),
        "display_name": page.map(|page| page.display_name.clone()).unwrap_or_else(|| display_name.to_owned()),
        "chart_type": page.map(|page| page.chart_type.clone()).unwrap_or_else(|| "number_sparkline".to_owned()),
        "metrics": page.map(|page| page.metrics.clone()).unwrap_or_else(default_metrics),
        "show_icon": page.map(|page| page.show_icon).unwrap_or(false),
        "icon_asset_id": page.and_then(|page| page.icon_asset_id.clone()),
        "show_store_links": page.map(|page| page.show_store_links).unwrap_or(false),
        "app_store_url": page.and_then(|page| page.app_store_url.clone()),
        "play_store_url": page.and_then(|page| page.play_store_url.clone()),
        "url": format!("{origin}/verified/{}", page.map(|page| page.slug.clone()).unwrap_or_else(|| slug.to_owned())),
        "published_at": page.and_then(|page| page.published_at).map(|at| at.timestamp_millis()),
        "updated_at": page.map(|page| page.updated_at.timestamp_millis()),
        "custom_domain": domain,
    })
}

async fn verified_get(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:projects:read",
        )
        .await?;
        let page = fr_db::settings::verified_page(&client, &project_id).await?;
        let (slug, display_name) = match &page {
            Some(page) => (page.slug.clone(), page.display_name.clone()),
            None => draft_slug(&client, &project_id).await?,
        };
        Ok(verified_page_json(
            page.as_ref(),
            &slug,
            &display_name,
            &api_origin(&state, &headers, &uri),
            &state,
        ))
    }
    .await)
}

async fn verified_slug_availability(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:projects:read",
        )
        .await?;
        let slug = first(&query, "slug").unwrap_or("").trim().to_lowercase();
        if let Some(problem) = slug_problem(&slug) {
            return Ok(json!({
                "object": "slug_availability", "slug": slug, "available": false,
                "reason": format!("The slug {problem}."),
            }));
        }
        let taken = fr_db::settings::verified_slug_taken(&client, &slug, &project_id).await?;
        Ok(json!({
            "object": "slug_availability", "slug": slug, "available": !taken,
            "reason": if taken { json!("Another project uses this slug.") } else { Value::Null },
        }))
    }
    .await)
}

#[derive(Default)]
struct VerifiedInput {
    slug: Option<String>,
    display_name: Option<String>,
    chart_type: Option<String>,
    metrics: Option<Value>,
    show_icon: Option<bool>,
    icon_asset_id: Option<Option<String>>,
    show_store_links: Option<bool>,
    app_store_url: Option<Option<String>>,
    play_store_url: Option<Option<String>>,
}

fn optional_bool(map: &Map<String, Value>, key: &str) -> Result<Option<bool>, V2Error> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(value) => Err(zod_issue(
            key,
            format!("Expected boolean, received {}", zod_type(value)),
        )),
    }
}

fn store_url(value: &Value, param: &str, host: &str) -> Result<Option<String>, V2Error> {
    if value.is_null() {
        return Ok(None);
    }
    let Some(text) = value.as_str() else {
        return Err(zod_issue(
            param,
            format!("Expected string, received {}", zod_type(value)),
        ));
    };
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if utf16_len(text) > 300 {
        return Err(zod_issue(
            param,
            "String must contain at most 300 character(s)",
        ));
    }
    let parsed = url::Url::parse(text).ok();
    let valid = parsed.is_some_and(|url| {
        url.scheme() == "https" && url.host_str().is_some_and(|actual| actual == host)
    });
    if !valid {
        return Err(zod_issue(param, "must be an https link to the store page"));
    }
    Ok(Some(text.to_owned()))
}

fn parse_verified(body: &Value) -> Result<VerifiedInput, V2Error> {
    let map = object(body)?;
    let mut out = VerifiedInput::default();
    if let Some(value) = map.get("slug") {
        let Some(text) = value.as_str() else {
            return Err(zod_issue(
                "slug",
                format!("Expected string, received {}", zod_type(value)),
            ));
        };
        let text = text.trim().to_lowercase();
        if utf16_len(&text) > 40 {
            return Err(zod_issue(
                "slug",
                "String must contain at most 40 character(s)",
            ));
        }
        out.slug = Some(text);
    }
    if let Some(value) = map.get("display_name") {
        out.display_name = Some(string_limit(value, "display_name", 1, 60)?);
    }
    if let Some(value) = map.get("chart_type") {
        out.chart_type = Some(enum_field(value, "chart_type", &CHART_TYPES)?);
    }
    if let Some(value) = map.get("metrics") {
        let Some(items) = value.as_array() else {
            return Err(zod_issue(
                "metrics",
                format!("Expected array, received {}", zod_type(value)),
            ));
        };
        if items.len() != 6 {
            return Err(zod_issue(
                "metrics",
                "Array must contain exactly 6 element(s)",
            ));
        }
        let mut metrics = Vec::new();
        let mut ids = BTreeSet::new();
        for (index, item) in items.iter().enumerate() {
            let path = format!("metrics.{index}");
            let entry = item.as_object().ok_or_else(|| {
                zod_issue(
                    &path,
                    format!("Expected object, received {}", zod_type(item)),
                )
            })?;
            let id = enum_field(
                entry.get("id").unwrap_or(&Value::Null),
                &format!("{path}.id"),
                &METRIC_IDS,
            )?;
            let Some(visible) = entry.get("visible").and_then(Value::as_bool) else {
                return Err(zod_issue(
                    &format!("{path}.visible"),
                    "Expected boolean, received null",
                ));
            };
            if !ids.insert(id.clone()) {
                return Err(zod_issue("metrics", "must list each of the 6 metrics once"));
            }
            metrics.push(json!({ "id": id, "visible": visible }));
        }
        out.metrics = Some(Value::Array(metrics));
    }
    out.show_icon = optional_bool(map, "show_icon")?;
    if let Some(value) = map.get("icon_asset_id") {
        if value.is_null() {
            out.icon_asset_id = Some(None);
        } else {
            let Some(text) = value.as_str() else {
                return Err(zod_issue(
                    "icon_asset_id",
                    format!("Expected string, received {}", zod_type(value)),
                ));
            };
            if utf16_len(text) > 100 {
                return Err(zod_issue(
                    "icon_asset_id",
                    "String must contain at most 100 character(s)",
                ));
            }
            out.icon_asset_id = Some(Some(text.to_owned()));
        }
    }
    out.show_store_links = optional_bool(map, "show_store_links")?;
    if let Some(value) = map.get("app_store_url") {
        out.app_store_url = Some(store_url(value, "app_store_url", "apps.apple.com")?);
    }
    if let Some(value) = map.get("play_store_url") {
        out.play_store_url = Some(store_url(value, "play_store_url", "play.google.com")?);
    }
    Ok(out)
}

async fn save_verified(
    client: &fr_db::Client,
    project_id: &str,
    input: &VerifiedInput,
    status: Option<&str>,
    now: DateTime<Utc>,
) -> Result<fr_db::settings::VerifiedPageRow, V2Error> {
    let current = fr_db::settings::verified_page(client, project_id).await?;
    let (draft_slug, draft_name) = match &current {
        Some(_) => (String::new(), String::new()),
        None => draft_slug(client, project_id).await?,
    };
    let slug = input
        .slug
        .clone()
        .or_else(|| current.as_ref().map(|page| page.slug.clone()))
        .unwrap_or(draft_slug);
    if let Some(problem) = slug_problem(&slug) {
        return Err(zod_issue("slug", format!("slug {problem}.")));
    }
    if fr_db::settings::verified_slug_taken(client, &slug, project_id).await? {
        return Err(V2Error {
            status: StatusCode::CONFLICT,
            kind: "resource_already_exists",
            message: "Another project uses this slug. Pick another one.".to_owned(),
            param: Some("slug".to_owned()),
            retryable: false,
        });
    }
    if let Some(Some(icon)) = &input.icon_asset_id
        && !icon.is_empty()
        && !fr_db::settings::verified_icon_exists(client, project_id, icon).await?
    {
        return Err(zod_issue(
            "icon_asset_id",
            "icon_asset_id is not an image uploaded to this project.",
        ));
    }
    let display_name = input
        .display_name
        .clone()
        .or_else(|| current.as_ref().map(|page| page.display_name.clone()))
        .unwrap_or(draft_name);
    let chart_type = input
        .chart_type
        .clone()
        .or_else(|| current.as_ref().map(|page| page.chart_type.clone()))
        .unwrap_or_else(|| "number_sparkline".to_owned());
    let metrics = input
        .metrics
        .clone()
        .or_else(|| current.as_ref().map(|page| page.metrics.clone()))
        .unwrap_or_else(default_metrics);
    let show_icon = input
        .show_icon
        .or_else(|| current.as_ref().map(|page| page.show_icon))
        .unwrap_or(false);
    let icon_asset_id = match &input.icon_asset_id {
        Some(value) => value.clone(),
        None => current.as_ref().and_then(|page| page.icon_asset_id.clone()),
    };
    let show_store_links = input
        .show_store_links
        .or_else(|| current.as_ref().map(|page| page.show_store_links))
        .unwrap_or(false);
    let app_store_url = match &input.app_store_url {
        Some(value) => value.clone(),
        None => current.as_ref().and_then(|page| page.app_store_url.clone()),
    };
    let play_store_url = match &input.play_store_url {
        Some(value) => value.clone(),
        None => current
            .as_ref()
            .and_then(|page| page.play_store_url.clone()),
    };
    let next_status = status
        .map(str::to_owned)
        .or_else(|| current.as_ref().map(|page| page.status.clone()))
        .unwrap_or_else(|| "never_published".to_owned());
    let published_at = if status == Some("published") {
        Some(now)
    } else {
        current.as_ref().and_then(|page| page.published_at)
    };
    let values = fr_db::settings::VerifiedValues {
        slug: &slug,
        display_name: &display_name,
        chart_type: &chart_type,
        metrics: &metrics,
        show_icon,
        icon_asset_id: icon_asset_id.as_deref(),
        show_store_links,
        app_store_url: app_store_url.as_deref(),
        play_store_url: play_store_url.as_deref(),
        status: &next_status,
        published_at,
        updated_at: now,
    };
    match fr_db::settings::upsert_verified(client, project_id, &values, current.is_some()).await {
        Ok(row) => Ok(row),
        Err(error) => {
            let text = error.to_string();
            if text.contains("verified_pages_slug") || text.contains("duplicate key") {
                Err(V2Error {
                    status: StatusCode::CONFLICT,
                    kind: "resource_already_exists",
                    message: "Another project uses this slug. Pick another one.".to_owned(),
                    param: Some("slug".to_owned()),
                    retryable: false,
                })
            } else {
                Err(error.into())
            }
        }
    }
}

async fn verified_save(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:projects:read_write",
        )
        .await?;
        let input = parse_verified(&read_json(&body)?)?;
        let row = save_verified(&client, &project_id, &input, None, request_now(&state)).await?;
        Ok(verified_page_json(
            Some(&row),
            &row.slug,
            &row.display_name,
            &api_origin(&state, &headers, &uri),
            &state,
        ))
    }
    .await)
}

async fn verified_publish(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:projects:read_write",
        )
        .await?;
        let input = parse_verified(&read_json(&body)?)?;
        let row = save_verified(
            &client,
            &project_id,
            &input,
            Some("published"),
            request_now(&state),
        )
        .await?;
        Ok(verified_page_json(
            Some(&row),
            &row.slug,
            &row.display_name,
            &api_origin(&state, &headers, &uri),
            &state,
        ))
    }
    .await)
}

async fn verified_unpublish(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:projects:read_write",
        )
        .await?;
        let page = fr_db::settings::verified_page(&client, &project_id).await?;
        if page.as_ref().is_none_or(|page| page.status != "published") {
            return Err(V2Error::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_entity_error",
                "The page is not published.",
            ));
        }
        let row = save_verified(
            &client,
            &project_id,
            &VerifiedInput::default(),
            Some("inactive"),
            request_now(&state),
        )
        .await?;
        Ok(verified_page_json(
            Some(&row),
            &row.slug,
            &row.display_name,
            &api_origin(&state, &headers, &uri),
            &state,
        ))
    }
    .await)
}

async fn verified_monthly_history(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:projects:read",
        )
        .await?;
        let metrics = [
            HistoryMetric::ActiveTrials,
            HistoryMetric::ActiveSubscriptions,
            HistoryMetric::Mrr,
            HistoryMetric::Revenue,
            HistoryMetric::NewCustomers,
            HistoryMetric::ActiveUsers,
        ];
        let histories = metrics::monthly_histories(
            &client,
            &project_id,
            request_now(&state),
            &metrics,
            LINE_MONTHS,
            false,
        )
        .await?;
        Ok(json!({
            "object": "verified_metrics_monthly_history",
            "months": LINE_MONTHS,
            "metrics": histories,
        }))
    }
    .await)
}

fn domain_valid(domain: &str) -> bool {
    let length = domain.len();
    if !(4..=253).contains(&length) {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return false;
        }
    }
    let tld = labels.last().unwrap_or(&"");
    tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_lowercase())
}

async fn verified_domain_set(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:projects:read_write",
        )
        .await?;
        let body = read_json(&body)?;
        let map = object(&body)?;
        let raw = map.get("custom_domain").unwrap_or(&Value::Null);
        let domain = if raw.is_null() {
            None
        } else {
            let Some(text) = raw.as_str() else {
                return Err(zod_issue(
                    "custom_domain",
                    format!("Expected string, received {}", zod_type(raw)),
                ));
            };
            let text = text.trim().to_lowercase();
            if utf16_len(&text) > 253 {
                return Err(zod_issue(
                    "custom_domain",
                    "String must contain at most 253 character(s)",
                ));
            }
            let text = text.trim_end_matches('.').to_owned();
            if text.is_empty() {
                None
            } else {
                Some(text)
            }
        };
        if let Some(domain) = &domain {
            if !domain_valid(domain) {
                return Err(zod_issue(
                    "custom_domain",
                    "custom_domain must be a domain such as metrics.yourapp.com.",
                ));
            }
            let mut own = Vec::new();
            for url in [
                state.api_url(),
                state.public_url(),
                Some(state.pay_url().unwrap_or("")),
            ]
            .into_iter()
            .flatten()
            {
                if let Ok(parsed) = url::Url::parse(url)
                    && let Some(host) = parsed.host_str()
                {
                    own.push(host.to_lowercase());
                }
            }
            if own.iter().any(|host| host == domain)
                || domain == "vocostar.com"
                || domain.ends_with(".vocostar.com")
            {
                return Err(zod_issue(
                    "custom_domain",
                    "Use a domain you own, such as metrics.yourapp.com.",
                ));
            }
            let page_taken = fr_db::settings::verified_slug_taken(&client, "", &project_id)
                .await
                .unwrap_or(false);
            let _ = page_taken;
            if fr_db::settings::verified_domain_taken(&client, domain, &project_id).await? {
                let web = fr_db::settings::web_domain_owns(&client, domain).await?;
                return Err(V2Error {
                    status: StatusCode::CONFLICT,
                    kind: "resource_already_exists",
                    message: if web {
                        "This domain serves hosted web pages. Use another subdomain, such as metrics.yourapp.com."
                    } else {
                        "This domain is used by another project's verified page."
                    }
                    .to_owned(),
                    param: Some("custom_domain".to_owned()),
                    retryable: false,
                });
            }
        }
        let current = match fr_db::settings::verified_page(&client, &project_id).await? {
            Some(page) => page,
            None => {
                save_verified(
                    &client,
                    &project_id,
                    &VerifiedInput::default(),
                    None,
                    request_now(&state),
                )
                .await?
            }
        };
        if current.custom_domain == domain {
            return Ok(verified_page_json(
                Some(&current),
                &current.slug,
                &current.display_name,
                &api_origin(&state, &headers, &uri),
                &state,
            ));
        }
        // The old domain's hostname (and certificate) goes with it.
        if current.domain_hostname_id.is_some()
            && let (Some(gateway), Some(old)) =
                (state.cloudflare_gateway(), current.custom_domain.as_deref())
            && let Err(error) = gateway.delete_custom_hostname(old).await
        {
            eprintln!("Removing the custom hostname {old} failed: {error}");
        }
        let token = domain.as_ref().map(|_| {
            fr_core::ids::new_id("", 24, &crate::apps::random_bytes().unwrap_or([7; 32]))
        });
        let row = fr_db::settings::set_verified_domain(
            &client,
            &project_id,
            &fr_db::settings::DomainUpdate {
                domain: domain.as_deref(),
                token: token.as_deref(),
                status: if domain.is_some() { "pending" } else { "none" },
                now: request_now(&state),
            },
        )
        .await?;
        Ok(verified_page_json(
            Some(&row),
            &row.slug,
            &row.display_name,
            &api_origin(&state, &headers, &uri),
            &state,
        ))
    }
    .await)
}

async fn dns_records(state: &AppState, name: &str, kind: &str) -> Result<Vec<String>, String> {
    let transport = state
        .sso_transport()
        .ok_or_else(|| "no DNS transport configured".to_owned())?;
    let request = crate::SsoHttpRequest::get(format!(
        "https://cloudflare-dns.com/dns-query?name={}&type={}",
        crate::v2::encode_uri_component(name),
        kind
    ))
    .with_header("accept", "application/dns-json");
    let response = transport.send(request).await?;
    if response.status != 200 {
        return Err(format!("The DNS resolver answered {}.", response.status));
    }
    let value: Value = serde_json::from_slice(&response.body)
        .map_err(|_| "The DNS resolver answered an unreadable document.".to_owned())?;
    let code = if kind == "CNAME" { 5 } else { 16 };
    Ok(value
        .get("Answer")
        .and_then(Value::as_array)
        .map(|answers| {
            answers
                .iter()
                .filter(|answer| answer.get("type").and_then(Value::as_u64) == Some(code))
                .filter_map(|answer| answer.get("data").and_then(Value::as_str))
                .map(|data| {
                    data.trim_matches('"')
                        .replace("\" \"", "")
                        .trim()
                        .to_owned()
                })
                .collect()
        })
        .unwrap_or_default())
}

async fn verified_domain_verify(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:projects:read_write",
        )
        .await?;
        let current = fr_db::settings::verified_page(&client, &project_id)
            .await?
            .ok_or_else(|| zod_issue("custom_domain", "Set a custom domain first."))?;
        let (Some(domain), Some(token)) = (&current.custom_domain, &current.domain_token) else {
            return Err(zod_issue("custom_domain", "Set a custom domain first."));
        };
        let now = request_now(&state);
        if !fr_db::rate_limit::hit(
            &client,
            &format!("verified-domain-verify:{project_id}"),
            6,
            60_000,
            now,
        )
        .await?
        {
            return Err(V2Error {
                status: StatusCode::TOO_MANY_REQUESTS,
                kind: "rate_limit_error",
                message: "Wait a minute before checking again.".to_owned(),
                param: None,
                retryable: true,
            });
        }
        let target = cname_target(&state, &api_origin(&state, &headers, &uri));
        let mut found: (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        match (
            dns_records(&state, domain, "CNAME").await,
            dns_records(&state, &format!("_fullrevenue.{domain}"), "TXT").await,
        ) {
            (Ok(cname), Ok(txt)) => {
                found = (cname, txt);
            }
            (Err(error), _) | (_, Err(error)) => {
                let message = format!("DNS could not be checked: {error} Try again in a minute.");
                let row = fr_db::settings::finish_verified_domain(
                    &client,
                    &project_id,
                    &fr_db::settings::DomainCheck {
                        ok: false,
                        error: Some(&message),
                        now,
                    },
                )
                .await?;
                let page = verified_page_json(
                    Some(&row),
                    &row.slug,
                    &row.display_name,
                    &api_origin(&state, &headers, &uri),
                    &state,
                );
                let mut body = page;
                body["found"] = json!({ "cname": found.0, "txt": found.1 });
                return Ok(body);
            }
        };
        let (cname, txt) = found;
        let want = format!("fullrevenue-verify={token}");
        let error = if !txt.iter().any(|value| value == &want) {
            Some(format!(
                "The TXT record _fullrevenue.{domain} must be \"{want}\"{}.",
                if txt.is_empty() {
                    " and was not found".to_owned()
                } else {
                    format!(
                        "; it is {}",
                        txt.iter()
                            .map(|value| format!("\"{value}\""))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            ))
        } else {
            let hosts: Vec<String> = cname
                .iter()
                .map(|value| value.to_lowercase().trim_end_matches('.').to_owned())
                .collect();
            if !hosts.iter().any(|host| host == &target) {
                Some(format!(
                    "{domain} must be a CNAME to {target}{}. Use a subdomain such as pay.yourapp.com.",
                    if hosts.is_empty() {
                        " and no CNAME was found".to_owned()
                    } else {
                        format!("; it points to {}", hosts.join(", "))
                    }
                ))
            } else {
                None
            }
        };
        let ok = error.is_none();
        let taken = if ok {
            fr_db::settings::verified_domain_taken(&client, domain, &project_id).await?
        } else {
            false
        };
        let error = if taken {
            Some("This domain is used by another project's verified page.".to_owned())
        } else {
            error
        };
        // A domain that no longer proves itself loses its hostname, so its traffic stops reaching
        // this server.
        if (!ok || taken)
            && current.domain_hostname_id.is_some()
            && let Some(gateway) = state.cloudflare_gateway()
            && let Err(error) = gateway.delete_custom_hostname(domain).await
        {
            eprintln!("Removing the custom hostname {domain} failed: {error}");
        }
        let mut row = fr_db::settings::finish_verified_domain(
            &client,
            &project_id,
            &fr_db::settings::DomainCheck {
                ok: ok && !taken,
                error: error.as_deref(),
                now,
            },
        )
        .await?;
        // The certificate: Cloudflare for SaaS adds the hostname once DNS proves the domain, then
        // reports its status.
        if row.domain_status == "verified"
            && let Some(gateway) = state.cloudflare_gateway()
        {
            let hostname = if current.domain_hostname_id.is_some() {
                match gateway.get_custom_hostname(domain).await {
                    // Removed in Cloudflare since: add it again.
                    Err(error) if error.status == 404 => {
                        gateway.create_custom_hostname(domain).await
                    }
                    other => other,
                }
            } else {
                gateway.create_custom_hostname(domain).await
            };
            row = match hostname {
                Ok(custom) => {
                    fr_db::settings::set_verified_hostname(
                        &client,
                        &project_id,
                        Some(&custom.id),
                        Some(custom.ssl_status.as_deref().unwrap_or(&custom.status)),
                        custom.error.as_deref(),
                    )
                    .await?
                }
                Err(error) => {
                    let message = if error.status == 0 {
                        eprintln!("Cloudflare custom hostname failed: {error}");
                        "The certificate could not be requested. Try again in a minute."
                            .to_owned()
                    } else {
                        format!("The certificate could not be requested: {}", error.message)
                    };
                    fr_db::settings::set_verified_hostname(
                        &client,
                        &project_id,
                        None,
                        None,
                        Some(&message),
                    )
                    .await?
                }
            };
        }
        let mut body = verified_page_json(
            Some(&row),
            &row.slug,
            &row.display_name,
            &api_origin(&state, &headers, &uri),
            &state,
        );
        body["found"] = json!({ "cname": cname, "txt": txt });
        Ok(body)
    }
    .await)
}

// ---- Collaborators and invites ----------------------------------------------------------------

/// RevenueCat's collaborator role names: `viewer` reads as `read_only`.
fn api_role(role: &str) -> String {
    if role == "viewer" {
        "read_only".to_owned()
    } else {
        role.to_owned()
    }
}

fn collaborator_json(row: &fr_db::settings::CollaboratorRow) -> Value {
    json!({
        "object": "collaborator",
        "id": row.user_id,
        "name": row.name,
        "email": row.email,
        "role": api_role(&row.role),
        "accepted_at": row.created_at.timestamp_millis(),
        "has_mfa": row.totp_enabled_at.is_some() && row.totp_secret.is_some(),
    })
}

async fn collaborators_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:collaborators:read",
        )
        .await?;
        let mut rows = fr_db::settings::collaborators(&client, &project_id).await?;
        rows.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.user_id.cmp(&b.user_id))
        });
        Ok(list_of(
            &uri,
            &[],
            rows.iter().map(collaborator_json).collect(),
            None,
        ))
    }
    .await)
}

fn signed_in_only(principal: &Principal) -> Result<&str, V2Error> {
    match principal {
        Principal::User { user_id, .. } => Ok(user_id),
        Principal::Key { .. } => Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Members and invites are managed from the dashboard. Secret API keys cannot change them.",
        )),
    }
}

async fn admin_user(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    project_id: &str,
) -> Result<(fr_db::settings::UserRow, Principal), V2Error> {
    let principal = authorize_principal(
        client,
        state,
        headers,
        project_id,
        "project_configuration:collaborators:read_write",
    )
    .await?;
    let user_id = signed_in_only(&principal)?.to_owned();
    let role = match &principal {
        Principal::User { role, .. } => role.clone(),
        Principal::Key { .. } => String::new(),
    };
    if role != "admin" {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Only project admins can manage members and invites.",
        ));
    }
    let user = fr_db::settings::user(client, &user_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                StatusCode::UNAUTHORIZED,
                "authentication_error",
                "Not signed in.",
            )
        })?;
    Ok((user, principal))
}

async fn collaborator_update(
    State(state): State<AppState>,
    Path((project_id, user_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        let (_, _) = admin_user(&client, &state, &headers, &project_id).await?;
        let Some(current) = fr_db::settings::membership_role(&client, &project_id, &user_id).await?
        else {
            return Err(not_found("Collaborator"));
        };
        let body = read_json(&body)?;
        let map = object(&body)?;
        let role = enum_field(
            map.get("role").unwrap_or(&Value::Null),
            "role",
            &["admin", "developer", "viewer"],
        )?;
        if current == "admin"
            && role != "admin"
            && fr_db::settings::admin_count(&client, &project_id).await? <= 1
        {
            return Err(zod_issue(
                "role",
                "A project needs at least one admin. Make someone else an admin first.",
            ));
        }
        let owner = fr_db::settings::project(&client, &project_id)
            .await?
            .and_then(|project| project.owner_user_id);
        if role != "admin" && owner.as_deref() == Some(user_id.as_str()) {
            return Err(V2Error {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                kind: "unprocessable_entity_error",
                message: "The project owner must stay an Admin. The owner can transfer ownership first in Project settings.".to_owned(),
                param: Some("role".to_owned()),
                retryable: false,
            });
        }
        fr_db::settings::set_membership_role(&client, &project_id, &user_id, &role).await?;
        let row = fr_db::settings::collaborators(&client, &project_id)
            .await?
            .into_iter()
            .find(|row| row.user_id == user_id);
        match row {
            Some(row) => Ok(collaborator_json(&row)),
            None => Ok(json!({ "object": "collaborator", "id": user_id, "name": null, "email": null, "role": api_role(&role), "accepted_at": null, "has_mfa": false })),
        }
    }
    .await)
}

async fn collaborator_delete(
    State(state): State<AppState>,
    Path((project_id, user_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        let principal = authorize_principal(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:collaborators:read_write",
        )
        .await?;
        let actor = signed_in_only(&principal)?.to_owned();
        let Some(role) = fr_db::settings::membership_role(&client, &project_id, &user_id).await?
        else {
            return Err(not_found("Collaborator"));
        };
        // Anyone may leave; removing someone else takes an admin.
        if user_id != actor {
            let _ = admin_user(&client, &state, &headers, &project_id).await?;
        }
        if role == "admin" && fr_db::settings::admin_count(&client, &project_id).await? <= 1 {
            return Err(V2Error::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_entity_error",
                if user_id == actor {
                    "You are the only admin. Make someone else an admin before you leave, or delete the project."
                } else {
                    "A project needs at least one admin."
                },
            ));
        }
        let owner = fr_db::settings::project(&client, &project_id)
            .await?
            .and_then(|project| project.owner_user_id);
        if owner.as_deref() == Some(user_id.as_str()) {
            return Err(V2Error::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_entity_error",
                if user_id == actor {
                    "You own this project. Transfer ownership to another admin in Project settings before you leave."
                } else {
                    "The project owner cannot be removed. The owner can transfer ownership first in Project settings."
                },
            ));
        }
        fr_db::settings::delete_membership(&client, &project_id, &user_id).await?;
        Ok(json!({
            "object": "collaborator", "id": user_id,
            "deleted_at": request_now(&state).timestamp_millis(),
        }))
    }
    .await)
}

fn invite_json(row: &fr_db::settings::InviteRow, now: DateTime<Utc>, sent: Option<bool>) -> Value {
    let status = if row.accepted_at.is_some() {
        "accepted"
    } else if row.revoked_at.is_some() {
        "revoked"
    } else if row.expires_at <= now {
        "expired"
    } else {
        "pending"
    };
    let mut body = json!({
        "object": "invite", "id": row.id, "email": row.email, "role": row.role, "status": status,
        "invited_by": row.invited_by, "created_at": row.created_at.timestamp_millis(),
        "last_sent_at": row.last_sent_at.timestamp_millis(), "expires_at": row.expires_at.timestamp_millis(),
    });
    if let Some(sent) = sent {
        body["email_sent"] = json!(sent);
    }
    body
}

fn invite_token() -> String {
    let bytes = crate::apps::random_bytes().unwrap_or([9; 32]);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn link_base(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    if let Some(public) = state.public_url() {
        return public.trim_end_matches('/').to_owned();
    }
    crate::offerings::request_origin(headers, uri)
        .trim_end_matches('/')
        .to_owned()
}

async fn send_invite_mail(
    state: &AppState,
    row: &fr_db::settings::InviteRow,
    token: &str,
    base: &str,
    inviter: &str,
) -> bool {
    let Some(mailer) = state.mailer() else {
        return false;
    };
    let url = format!(
        "{base}/invite?token={}",
        crate::v2::encode_uri_component(token)
    );
    let text = format!(
        "{inviter} invited you to the project {}. Your role: {}. Accept the invite: {url}\n\
         The invite expires in 7 days.",
        row.project_id, row.role
    );
    let html = format!(
        "<p>{inviter} invited you to a project on FullRevenue.</p><p>Your role: {}. </p>\
         <p><a href=\"{url}\">Accept invite</a></p><p>The invite expires in 7 days.</p>",
        row.role
    );
    mailer
        .send(crate::OutgoingMail {
            to: row.email.clone(),
            subject: format!("{inviter} invited you to a project on FullRevenue"),
            text,
            html,
            reply_to: None,
            headers: Vec::new(),
            from_name: None,
            from: None,
        })
        .await
        .unwrap_or(false)
}

const INVITE_PER_PROJECT: i64 = 50;
const INVITE_WINDOW_MS: i64 = 86_400_000;

async fn invites_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        let principal = authorize_principal(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:collaborators:read",
        )
        .await?;
        signed_in_only(&principal)?;
        let now = request_now(&state);
        let mut rows = fr_db::settings::open_invites(&client, &project_id).await?;
        rows.sort_by_key(|row| row.created_at);
        Ok(list_of(
            &uri,
            &[],
            rows.iter().map(|row| invite_json(row, now, None)).collect(),
            None,
        ))
    }
    .await)
}

async fn invite_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    created(async move {
        let client = database(&state).await?;
        let (user, _) = admin_user(&client, &state, &headers, &project_id).await?;
        if state.edition() == crate::Edition::Cloud && user.email_verified_at.is_none() {
            return Err(V2Error::new(
                StatusCode::FORBIDDEN,
                "authorization_error",
                "Confirm your email address before inviting people. We sent you a link when you signed up; you can send a new one from the banner.",
            ));
        }
        let body = read_json(&body)?;
        let map = object(&body)?;
        let Some(email_value) = map.get("email") else {
            return Err(zod_issue("email", "Required"));
        };
        let Some(email_text) = email_value.as_str() else {
            return Err(zod_issue(
                "email",
                format!("Expected string, received {}", zod_type(email_value)),
            ));
        };
        let email = email_text.trim().to_lowercase();
        if utf16_len(&email) > 320 {
            return Err(zod_issue(
                "email",
                "String must contain at most 320 character(s)",
            ));
        }
        if !valid_email(&email) {
            return Err(zod_issue("email", "must be a valid email address"));
        }
        let role = enum_field(
            map.get("role").unwrap_or(&Value::Null),
            "role",
            &["admin", "developer", "viewer"],
        )?;
        if fr_db::settings::member_by_email(&client, &project_id, &email)
            .await?
            .is_some()
        {
            return Err(V2Error {
                status: StatusCode::CONFLICT,
                kind: "resource_already_exists",
                message: format!("{email} is already a member of this project."),
                param: Some("email".to_owned()),
                retryable: false,
            });
        }
        let now = request_now(&state);
        if !fr_db::rate_limit::hit(
            &client,
            &format!("invite:project:{project_id}"),
            INVITE_PER_PROJECT,
            INVITE_WINDOW_MS,
            now,
        )
        .await?
        {
            return Err(V2Error {
                status: StatusCode::TOO_MANY_REQUESTS,
                kind: "rate_limit_error",
                message: "This project sent too many invites today. Try again tomorrow.".to_owned(),
                param: None,
                retryable: true,
            });
        }
        let token = invite_token();
        let hash = fr_db::models::sha256_hex(&token);
        let expires = now + chrono::Duration::days(7);
        let open = fr_db::settings::open_invites(&client, &project_id)
            .await?
            .into_iter()
            .find(|invite| invite.email == email);
        let row = match open {
            Some(invite) => {
                fr_db::settings::update_invite(
                    &client,
                    &invite.id,
                    Some(&role),
                    &hash,
                    expires,
                    now,
                    Some(&user.id),
                )
                .await?
            }
            None => {
                let id = fr_core::ids::new_id(
                    "inv_",
                    12,
                    &crate::apps::random_bytes().unwrap_or([3; 32]),
                );
                fr_db::settings::insert_invite(
                    &client,
                    &fr_db::settings::NewInvite {
                        id: &id,
                        project_id: &project_id,
                        email: &email,
                        role: &role,
                        token_hash: &hash,
                        invited_by: Some(&user.id),
                        expires_at: expires,
                        last_sent_at: now,
                        created_at: now,
                    },
                )
                .await?
            }
        };
        let base = link_base(&state, &headers, &uri);
        let inviter = user.name.clone().unwrap_or_else(|| user.email.clone());
        let sent = send_invite_mail(&state, &row, &token, &base, &inviter).await;
        Ok(invite_json(&row, now, Some(sent)))
    }
    .await)
}

fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.rsplit_once('@') else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || !domain.contains('.') {
        return false;
    }
    !email.chars().any(char::is_whitespace) && domain.split('.').all(|part| !part.is_empty())
}

async fn find_invite(
    client: &fr_db::Client,
    project_id: &str,
    invite_id: &str,
) -> Result<fr_db::settings::InviteRow, V2Error> {
    let row = fr_db::settings::invite(client, project_id, invite_id)
        .await?
        .filter(|row| row.accepted_at.is_none() && row.revoked_at.is_none())
        .ok_or_else(|| not_found("Invite"))?;
    Ok(row)
}

async fn invite_resend(
    State(state): State<AppState>,
    Path((project_id, invite_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        let (user, _) = admin_user(&client, &state, &headers, &project_id).await?;
        let invite = find_invite(&client, &project_id, &invite_id).await?;
        let now = request_now(&state);
        if !fr_db::rate_limit::hit(
            &client,
            &format!("invite:project:{}", invite.project_id),
            INVITE_PER_PROJECT,
            INVITE_WINDOW_MS,
            now,
        )
        .await?
        {
            return Err(V2Error {
                status: StatusCode::TOO_MANY_REQUESTS,
                kind: "rate_limit_error",
                message: "This project sent too many invites today. Try again tomorrow.".to_owned(),
                param: None,
                retryable: true,
            });
        }
        let token = invite_token();
        let hash = fr_db::models::sha256_hex(&token);
        let row = fr_db::settings::update_invite(
            &client,
            &invite.id,
            None,
            &hash,
            now + chrono::Duration::days(7),
            now,
            None,
        )
        .await?;
        let base = link_base(&state, &headers, &uri);
        let inviter = user.name.clone().unwrap_or_else(|| user.email.clone());
        let sent = send_invite_mail(&state, &row, &token, &base, &inviter).await;
        Ok(invite_json(&row, now, Some(sent)))
    }
    .await)
}

async fn invite_revoke(
    State(state): State<AppState>,
    Path((project_id, invite_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        let _ = admin_user(&client, &state, &headers, &project_id).await?;
        let invite = find_invite(&client, &project_id, &invite_id).await?;
        let now = request_now(&state);
        fr_db::settings::revoke_invite(&client, &invite.id, now).await?;
        Ok(json!({ "object": "invite", "id": invite.id, "deleted_at": now.timestamp_millis() }))
    }
    .await)
}

// ---- Audit log --------------------------------------------------------------------------------

fn audit_json(row: &fr_db::settings::AuditRow) -> Value {
    json!({
        "object": "audit_log",
        "id": row.id,
        "project_id": row.project_id,
        "action_type": row.action_type,
        "target_type": row.target_type,
        "target_identifier": row.target_identifier,
        "actor_type": row.actor_type,
        "actor_identifier": row.actor_identifier,
        "occurred_at": row.occurred_at.timestamp_millis(),
        "additional_data": row.additional_data,
    })
}

type DateRange = (Option<DateTime<Utc>>, Option<DateTime<Utc>>);

/// `start_date`/`end_date`: `YYYY-MM-DD`, a 400 otherwise; `end_date` is inclusive (its midnight + 1 day).
fn day_range(query: &[(String, String)]) -> Result<DateRange, V2Error> {
    let parse = |name: &str| -> Result<Option<DateTime<Utc>>, V2Error> {
        let Some(value) = first(query, name) else {
            return Ok(None);
        };
        let bytes = value.as_bytes();
        let shape = bytes.len() == 10
            && bytes[4] == b'-'
            && bytes[7] == b'-'
            && bytes[..4].iter().all(u8::is_ascii_digit)
            && bytes[5..7].iter().all(u8::is_ascii_digit)
            && bytes[8..].iter().all(u8::is_ascii_digit);
        let parsed = shape
            .then(|| format!("{value}T00:00:00Z"))
            .and_then(|iso| DateTime::parse_from_rfc3339(&iso).ok())
            .map(|at| at.with_timezone(&Utc));
        parsed
            .map(Some)
            .ok_or_else(|| zod_issue(name, format!("{name} must be a date such as 2026-01-31.")))
    };
    let from = parse("start_date")?;
    let to = parse("end_date")?.map(|at| at + chrono::Duration::days(1));
    Ok((from, to))
}

async fn audit_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:audit_logs:read",
        )
        .await?;
        let (from, to) = day_range(&query)?;
        let rows = fr_db::settings::project_audit_rows(&client, &project_id, from, to).await?;
        let limit = page_limit(&query);
        let start = match first(&query, "starting_after").filter(|value| !value.is_empty()) {
            None => 0,
            Some(cursor) => rows
                .iter()
                .position(|row| row.id == cursor)
                .map(|index| index + 1)
                .ok_or_else(|| {
                    V2Error::param(
                        "starting_after does not match a log entry in this project.",
                        "starting_after",
                    )
                })?,
        };
        let page: Vec<_> = rows.iter().skip(start).take(limit + 1).collect();
        let more = page.len() > limit;
        let items: Vec<Value> = page.iter().take(limit).map(|row| audit_json(row)).collect();
        let cursor = if more {
            page.get(limit - 1).map(|row| row.id.clone())
        } else {
            None
        };
        Ok(list_of(&uri, &query, items, cursor))
    }
    .await)
}

// ---- Media assets and fonts -------------------------------------------------------------------

const ASSET_LIMIT: i64 = 200;
const IMAGE_TYPES: [&str; 6] = [
    "image/jpeg",
    "image/png",
    "image/avif",
    "image/heic",
    "image/heif",
    "image/webp",
];

fn asset_origin(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    api_origin(state, headers, uri)
}

fn media_json(row: &fr_db::settings::MediaAssetRow, base: &str) -> Value {
    let size_kb = (row.size as f64 / 1024.0).ceil() as i64;
    json!({
        "object": "media_asset",
        "id": row.id,
        "object_name": row.object_name,
        "original_name": row.original_name,
        "original_size": size_kb,
        "original_width": row.width,
        "original_height": row.height,
        "formats": { "original": {
            "object": "media_asset_format", "object_name": row.object_name,
            "size": size_kb, "width": row.width, "height": row.height,
        }},
        "alt_text": row.alt_text,
        "is_decorative": false,
        "asset_base_url": base,
        "asset_type": "image",
        "video_metadata": null,
        "transcoding_status": null,
    })
}

fn font_json(row: &fr_db::settings::MediaAssetRow, base: &str) -> Value {
    json!({
        "object": "font",
        "id": row.id,
        "name": row.meta.get("name").and_then(Value::as_str).unwrap_or(""),
        "family_name": row.meta.get("family_name").and_then(Value::as_str).unwrap_or(""),
        "style": row.meta.get("style").and_then(Value::as_str).unwrap_or("normal"),
        "weight": row.meta.get("weight").and_then(Value::as_i64).unwrap_or(400),
        "url": format!("{base}/{}", row.object_name),
        "font_key": format!("font_{}", row.id),
    })
}

fn decode_base64(value: &str) -> Option<Vec<u8>> {
    B64.decode(value.trim()).ok()
}

fn ascii(bytes: &[u8], from: usize, to: usize) -> Option<String> {
    if to > bytes.len() {
        return None;
    }
    Some(bytes[from..to].iter().map(|byte| *byte as char).collect())
}

fn image_matches(bytes: &[u8], content_type: &str) -> bool {
    match content_type {
        "image/png" => {
            bytes.len() > 8 && bytes[0] == 0x89 && ascii(bytes, 1, 4).as_deref() == Some("PNG")
        }
        "image/jpeg" => bytes.len() > 3 && bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff,
        "image/webp" => {
            bytes.len() > 12
                && ascii(bytes, 0, 4).as_deref() == Some("RIFF")
                && ascii(bytes, 8, 12).as_deref() == Some("WEBP")
        }
        "image/avif" | "image/heic" | "image/heif" => {
            bytes.len() > 12 && ascii(bytes, 4, 8).as_deref() == Some("ftyp")
        }
        _ => false,
    }
}

fn u16_at(bytes: &[u8], at: usize, big: bool) -> Option<u16> {
    let slice = bytes.get(at..at + 2)?;
    Some(if big {
        u16::from_be_bytes([slice[0], slice[1]])
    } else {
        u16::from_le_bytes([slice[0], slice[1]])
    })
}

fn u32_at(bytes: &[u8], at: usize, big: bool) -> Option<u32> {
    let slice = bytes.get(at..at + 4)?;
    Some(if big {
        u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]])
    } else {
        u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])
    })
}

/// `imageSize`: PNG, JPEG and WebP dimensions, nulls elsewhere.
fn image_size(bytes: &[u8]) -> (Option<i32>, Option<i32>) {
    if bytes.len() > 24
        && bytes[0] == 0x89
        && bytes[1] == 0x50
        && bytes[2] == 0x4e
        && bytes[3] == 0x47
        && let (Some(width), Some(height)) = (u32_at(bytes, 16, true), u32_at(bytes, 20, true))
    {
        return (Some(width as i32), Some(height as i32));
    }
    if bytes.len() > 4 && bytes[0] == 0xff && bytes[1] == 0xd8 {
        let mut index = 2usize;
        while index + 9 < bytes.len() {
            if bytes[index] != 0xff {
                index += 1;
                continue;
            }
            let marker = bytes[index + 1];
            if (0xc0..=0xcf).contains(&marker)
                && ![0xc4, 0xc8, 0xcc].contains(&marker)
                && let (Some(height), Some(width)) = (
                    u16_at(bytes, index + 5, true),
                    u16_at(bytes, index + 7, true),
                )
            {
                return (Some(i32::from(width)), Some(i32::from(height)));
            }
            let Some(length) = u16_at(bytes, index + 2, true) else {
                break;
            };
            index += 2 + usize::from(length);
        }
        return (None, None);
    }
    if bytes.len() > 30
        && ascii(bytes, 0, 4).as_deref() == Some("RIFF")
        && ascii(bytes, 8, 12).as_deref() == Some("WEBP")
    {
        match ascii(bytes, 12, 16).as_deref() {
            Some("VP8X") => {
                let (Some(b24), Some(b25), Some(b26), Some(b27), Some(b28), Some(b29)) = (
                    bytes.get(24),
                    bytes.get(25),
                    bytes.get(26),
                    bytes.get(27),
                    bytes.get(28),
                    bytes.get(29),
                ) else {
                    return (None, None);
                };
                let width =
                    1 + (i64::from(*b24) | (i64::from(*b25) << 8) | (i64::from(*b26) << 16));
                let height =
                    1 + (i64::from(*b27) | (i64::from(*b28) << 8) | (i64::from(*b29) << 16));
                return (Some(width as i32), Some(height as i32));
            }
            Some("VP8 ") => {
                if let (Some(width), Some(height)) =
                    (u16_at(bytes, 26, false), u16_at(bytes, 28, false))
                {
                    return (
                        Some(i32::from(width & 0x3fff)),
                        Some(i32::from(height & 0x3fff)),
                    );
                }
            }
            Some("VP8L") => {
                if let Some(bits) = u32_at(bytes, 21, false) {
                    return (
                        Some(((bits & 0x3fff) + 1) as i32),
                        Some((((bits >> 14) & 0x3fff) + 1) as i32),
                    );
                }
            }
            _ => {}
        }
    }
    (None, None)
}

/// UTF-16 big endian bytes to a string (the `name` table's platform 0/3 encoding).
fn utf16be(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| *byte as char).collect()
}

struct FontInfo {
    name: String,
    family_name: String,
    style: &'static str,
    weight: i64,
}

/// `fontInfo`: PostScript name, family, style and weight from the `name` and `OS/2` tables.
fn font_info(bytes: &[u8]) -> Option<FontInfo> {
    if bytes.len() < 12 {
        return None;
    }
    let tag = ascii(bytes, 0, 4)?;
    if !["\u{0}\u{1}\u{0}\u{0}", "OTTO", "true"].contains(&tag.as_str()) {
        return None;
    }
    let count = u16_at(bytes, 4, true)?;
    let mut tables: BTreeMap<String, usize> = BTreeMap::new();
    for index in 0..count {
        let at = 12 + usize::from(index) * 16;
        if at + 16 > bytes.len() {
            return None;
        }
        let name = ascii(bytes, at, at + 4)?;
        let offset = u32_at(bytes, at + 8, true)? as usize;
        tables.insert(name, offset);
    }
    let name_at = *tables.get("name")?;
    if name_at + 6 > bytes.len() {
        return None;
    }
    let count = u16_at(bytes, name_at + 2, true)?;
    let strings = name_at + usize::from(u16_at(bytes, name_at + 4, true)?);
    let mut names: BTreeMap<u16, (u16, String)> = BTreeMap::new();
    for index in 0..count {
        let at = name_at + 6 + usize::from(index) * 12;
        if at + 12 > bytes.len() {
            break;
        }
        let platform = u16_at(bytes, at, true)?;
        let id = u16_at(bytes, at + 6, true)?;
        let length = u16_at(bytes, at + 8, true)?;
        let offset = strings + usize::from(u16_at(bytes, at + 10, true)?);
        if ![1, 2, 4, 6, 16, 17].contains(&id) || offset + usize::from(length) > bytes.len() {
            continue;
        }
        if names.contains_key(&id) && platform != 3 {
            continue;
        }
        let raw = &bytes[offset..offset + usize::from(length)];
        let value = if platform == 3 || platform == 0 {
            utf16be(raw)
        } else {
            latin1(raw)
        };
        names.insert(id, (platform, value));
    }
    let family = names
        .get(&16)
        .or_else(|| names.get(&1))
        .map(|(_, value)| value.clone())?;
    let postscript = names.get(&6).map(|(_, value)| value.clone())?;
    let mut weight = 400i64;
    let mut italic = names
        .get(&17)
        .or_else(|| names.get(&2))
        .is_some_and(|(_, value)| {
            let value = value.to_lowercase();
            value.contains("italic") || value.contains("oblique")
        });
    if let Some(offset) = tables.get("OS/2")
        && offset + 64 <= bytes.len()
    {
        weight = i64::from(u16_at(bytes, offset + 4, true).unwrap_or(400));
        italic = italic || (u16_at(bytes, offset + 62, true).unwrap_or(0) & 1) == 1;
    }
    Some(FontInfo {
        name: postscript,
        family_name: family,
        style: if italic { "italic" } else { "normal" },
        weight,
    })
}

/// MD5 as hex (the SDKs verify downloaded fonts against it). Plain code: no MD5 in the digest crates
/// this workspace already builds.
fn md5_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    const R: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let length = input.len();
    let mut padded = vec![0u8; ((length + 8) >> 6 << 6) + 64];
    padded[..length].copy_from_slice(input);
    padded[length] = 0x80;
    let bits = (length as u64).wrapping_mul(8);
    let tail = padded.len() - 8;
    padded[tail..].copy_from_slice(&bits.to_le_bytes());
    let (mut a0, mut b0, mut c0, mut d0) =
        (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for offset in (0..padded.len()).step_by(64) {
        let mut m = [0u32; 16];
        for (index, slot) in m.iter_mut().enumerate() {
            let at = offset + index * 4;
            *slot =
                u32::from_le_bytes([padded[at], padded[at + 1], padded[at + 2], padded[at + 3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for index in 0..64 {
            let (mut f, g) = if index < 16 {
                ((b & c) | (!b & d), index)
            } else if index < 32 {
                ((d & b) | (!d & c), (5 * index + 1) % 16)
            } else if index < 48 {
                (b ^ c ^ d, (3 * index + 5) % 16)
            } else {
                (c ^ (b | !d), (7 * index) % 16)
            };
            f = f.wrapping_add(a).wrapping_add(K[index]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(R[index]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = String::with_capacity(32);
    for word in [a0, b0, c0, d0] {
        for byte in word.to_le_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

async fn check_asset_room(client: &fr_db::Client, project_id: &str) -> Result<(), V2Error> {
    if fr_db::settings::media_asset_count(client, project_id).await? >= ASSET_LIMIT {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            format!("A project can hold {ASSET_LIMIT} images and fonts."),
        ));
    }
    Ok(())
}

async fn media_assets_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read",
        )
        .await?;
        let rows = fr_db::settings::media_assets(&client, &project_id, "image").await?;
        let base = format!(
            "{}/assets/{project_id}",
            asset_origin(&state, &headers, &uri)
        );
        let body = v2::paginate(
            &uri,
            &query,
            &rows,
            |row| row.id.clone(),
            |row| row.created_at.timestamp_millis(),
            |row| media_json(row, &base),
        )?;
        Ok(body)
    }
    .await)
}

async fn media_asset_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    created(
        async move {
            let client = database(&state).await?;
            authorize(
                &client,
                &state,
                &headers,
                &project_id,
                "project_configuration:offerings:read_write",
            )
            .await?;
            let body = read_json(&body)?;
            let map = object(&body)?;
            let filename = string_limit(
                map.get("filename").unwrap_or(&Value::Null),
                "filename",
                1,
                255,
            )?;
            let content_type = enum_field(
                map.get("content_type").unwrap_or(&Value::Null),
                "content_type",
                &IMAGE_TYPES,
            )?;
            let data = string_limit(
                map.get("file_data_base64").unwrap_or(&Value::Null),
                "file_data_base64",
                1,
                2_796_204,
            )?;
            let Some(bytes) = decode_base64(&data) else {
                return Err(zod_issue(
                    "file_data_base64",
                    "file_data_base64 is not valid base64.",
                ));
            };
            if !image_matches(&bytes, &content_type) {
                return Err(zod_issue(
                    "file_data_base64",
                    format!(
                        "The file is not a {} image.",
                        content_type[6..].to_uppercase()
                    ),
                ));
            }
            check_asset_room(&client, &project_id).await?;
            let (width, height) = image_size(&bytes);
            let id =
                fr_core::ids::new_id("ma", 14, &crate::apps::random_bytes().unwrap_or([5; 32]));
            let extension = match content_type.as_str() {
                "image/jpeg" => "jpg",
                "image/png" => "png",
                "image/avif" => "avif",
                "image/heic" => "heic",
                "image/heif" => "heif",
                _ => "webp",
            };
            let object_name = format!("{id}.{extension}");
            let row = fr_db::settings::insert_media_asset(
                &client,
                &fr_db::settings::NewMediaAsset {
                    id: &id,
                    project_id: &project_id,
                    kind: "image",
                    object_name: &object_name,
                    original_name: &filename,
                    content_type: &content_type,
                    size: bytes.len() as i32,
                    width,
                    height,
                    meta: &json!({}),
                    data_base64: &data,
                    created_at: request_now(&state),
                },
            )
            .await?;
            let base = format!(
                "{}/assets/{project_id}",
                asset_origin(&state, &headers, &uri)
            );
            Ok(media_json(&row, &base))
        }
        .await,
    )
}

async fn fonts_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read",
        )
        .await?;
        let rows = fr_db::settings::media_assets(&client, &project_id, "font").await?;
        let base = format!(
            "{}/assets/{project_id}",
            asset_origin(&state, &headers, &uri)
        );
        v2::paginate(
            &uri,
            &query,
            &rows,
            |row| row.id.clone(),
            |row| row.created_at.timestamp_millis(),
            |row| font_json(row, &base),
        )
    }
    .await)
}

async fn font_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    created(
        async move {
            let client = database(&state).await?;
            authorize(
                &client,
                &state,
                &headers,
                &project_id,
                "project_configuration:offerings:read_write",
            )
            .await?;
            let body = read_json(&body)?;
            let map = object(&body)?;
            let filename = string_limit(
                map.get("filename").unwrap_or(&Value::Null),
                "filename",
                1,
                255,
            )?;
            let lower = filename.to_lowercase();
            if !(lower.ends_with(".ttf") || lower.ends_with(".otf")) {
                return Err(zod_issue("filename", "filename must end in .ttf or .otf."));
            }
            let content_type = enum_field(
                map.get("content_type").unwrap_or(&Value::Null),
                "content_type",
                &["font/ttf", "font/otf"],
            )?;
            let data = string_limit(
                map.get("file_data_base64").unwrap_or(&Value::Null),
                "file_data_base64",
                1,
                6_990_508,
            )?;
            let Some(bytes) = decode_base64(&data) else {
                return Err(zod_issue(
                    "file_data_base64",
                    "file_data_base64 is not valid base64.",
                ));
            };
            let Some(info) = font_info(&bytes) else {
                return Err(zod_issue(
                    "file_data_base64",
                    "The file is not a readable TrueType or OpenType font.",
                ));
            };
            check_asset_room(&client, &project_id).await?;
            let id =
                fr_core::ids::new_id("fnt", 14, &crate::apps::random_bytes().unwrap_or([6; 32]));
            let extension = if content_type == "font/ttf" {
                "ttf"
            } else {
                "otf"
            };
            let object_name = format!("{id}.{extension}");
            let meta = json!({
                "name": info.name,
                "family_name": info.family_name,
                "style": info.style,
                "weight": info.weight,
                "hash": md5_hex(&bytes),
            });
            let row = fr_db::settings::insert_media_asset(
                &client,
                &fr_db::settings::NewMediaAsset {
                    id: &id,
                    project_id: &project_id,
                    kind: "font",
                    object_name: &object_name,
                    original_name: &filename,
                    content_type: &content_type,
                    size: bytes.len() as i32,
                    width: None,
                    height: None,
                    meta: &meta,
                    data_base64: &data,
                    created_at: request_now(&state),
                },
            )
            .await?;
            let base = format!(
                "{}/assets/{project_id}",
                asset_origin(&state, &headers, &uri)
            );
            Ok(font_json(&row, &base))
        }
        .await,
    )
}

async fn font_delete(
    State(state): State<AppState>,
    Path((project_id, font_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        authorize(
            &client,
            &state,
            &headers,
            &project_id,
            "project_configuration:offerings:read_write",
        )
        .await?;
        let deleted = fr_db::settings::delete_font(&client, &project_id, &font_id)
            .await?
            .ok_or_else(|| not_found("Font"))?;
        Ok(json!({
            "object": "font", "id": deleted,
            "deleted_at": request_now(&state).timestamp_millis(),
        }))
    }
    .await)
}

// ---- Organization audit log, compliance exports and role mappings -----------------------------

fn org_audit_json(row: &fr_db::settings::OrgAuditRow, email: Option<&String>) -> Value {
    json!({
        "object": "organization_audit_log",
        "id": row.id,
        "action": row.action,
        "actor": { "type": row.actor_type, "id": row.actor_id, "email": row.actor_id.as_ref().and(email) },
        "target": { "type": row.target_type, "id": row.target_id },
        "data": row.data,
        "occurred_at": row.occurred_at.timestamp_millis(),
    })
}

async fn org_audit_list(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        let _ = admin_context(&client, &state, &headers, &Method::GET, &org_id).await?;
        let parse = |name: &str| -> Option<DateTime<Utc>> {
            let raw = first(&query, name).filter(|value| !value.is_empty())?;
            let value = js_number(raw)?;
            DateTime::from_timestamp_millis(value as i64)
        };
        let from = parse("start_time");
        let to = parse("end_time");
        let rows = fr_db::settings::org_audit_rows(&client, &org_id, from, to).await?;
        let limit = page_limit(&query);
        let start = match first(&query, "starting_after").filter(|value| !value.is_empty()) {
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
        let page: Vec<_> = rows.iter().skip(start).take(limit + 1).collect();
        let more = page.len() > limit;
        let actor_ids: Vec<String> = page
            .iter()
            .take(limit)
            .filter_map(|row| row.actor_id.clone())
            .collect();
        let emails: BTreeMap<String, String> = fr_db::settings::emails_for(&client, &actor_ids)
            .await?
            .into_iter()
            .collect();
        let items = page
            .iter()
            .take(limit)
            .map(|row| org_audit_json(row, row.actor_id.as_ref().and_then(|id| emails.get(id))))
            .collect();
        let cursor = if more {
            page.get(limit - 1).map(|row| row.id.clone())
        } else {
            None
        };
        Ok(list_of(&uri, &query, items, cursor))
    }
    .await)
}

fn export_key(state: &AppState) -> Option<fr_ee::exports::ExportKey> {
    match state.export_key_material() {
        Some((signing, encryption)) => fr_ee::exports::export_key(Some(signing), Some(encryption)),
        None => fr_ee::exports::export_key(None, None),
    }
}

async fn export_public_key(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        let context = admin_context(&client, &state, &headers, &Method::GET, &org_id).await?;
        let ee = crate::organizations::enabled(&state)?;
        crate::ee::need_feature(ee, "compliance_exports", &context.features)?;
        let key = export_key(&state);
        Ok(json!({
            "object": "export_signing_key",
            "algorithm": "Ed25519",
            "public_key": key.as_ref().map(|key| key.public_key.clone()),
            "key_id": key.as_ref().map(|key| key.key_id.clone()),
            "signs": key.is_some(),
        }))
    }
    .await)
}

const AUDIT_COLUMNS: [&str; 11] = [
    "occurred_at",
    "scope",
    "project_id",
    "project_name",
    "action",
    "actor_type",
    "actor_id",
    "actor_email",
    "target_type",
    "target_id",
    "details",
];
const ACCESS_COLUMNS: [&str; 16] = [
    "user_id",
    "email",
    "name",
    "organization_role",
    "organization_member_source",
    "active",
    "project_id",
    "project_name",
    "project_role",
    "project_role_name",
    "permissions",
    "granted_by",
    "password_sign_in",
    "last_sso_sign_in",
    "scim_provisioned",
    "scim_active",
];

struct AccessPerson {
    user_id: String,
    email: String,
    name: String,
    organization_role: String,
    organization_member_source: String,
    active: bool,
    has_password: bool,
    last_sso: Option<DateTime<Utc>>,
    scim: Option<bool>,
}

fn iso(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

async fn access_review(
    client: &fr_db::Client,
    org_id: &str,
    projects: &[fr_db::ee::OrgProjectRow],
) -> Result<Vec<Value>, V2Error> {
    let project_ids: Vec<String> = projects
        .iter()
        .map(|project| project.project_id.clone())
        .collect();
    let members = fr_db::settings::org_members(client, org_id).await?;
    let memberships = fr_db::settings::memberships_for_projects(client, &project_ids).await?;
    let sources: BTreeMap<(String, String), String> =
        fr_db::settings::membership_sources(client, &project_ids)
            .await?
            .into_iter()
            .map(|(project, user, source)| ((project, user), source))
            .collect();
    let roles: BTreeMap<String, (String, Vec<String>)> = fr_db::ee::custom_roles(client, org_id)
        .await?
        .into_iter()
        .map(|role| (role.id, (role.name, role.scopes)))
        .collect();
    let scim: BTreeMap<String, bool> = fr_db::settings::scim_user_activity(client, org_id)
        .await?
        .into_iter()
        .collect();
    let sso: BTreeMap<String, DateTime<Utc>> = fr_db::settings::last_sso_by_user(client, org_id)
        .await?
        .into_iter()
        .collect();
    let member_of: BTreeMap<String, &fr_db::settings::OrgMemberRow> = members
        .iter()
        .map(|member| (member.user_id.clone(), member))
        .collect();
    let person =
        |user_id: &str, email: &str, name: Option<&str>, has_password: bool| -> AccessPerson {
            let member = member_of.get(user_id);
            let last = [
                member.and_then(|member| member.last_sso_at),
                sso.get(user_id).copied(),
            ]
            .into_iter()
            .flatten()
            .max();
            AccessPerson {
                user_id: user_id.to_owned(),
                email: email.to_owned(),
                name: name.unwrap_or("").to_owned(),
                organization_role: member.map(|member| member.role.clone()).unwrap_or_default(),
                organization_member_source: member
                    .map(|member| member.source.clone())
                    .unwrap_or_default(),
                active: member.map(|member| member.active).unwrap_or(true),
                has_password,
                last_sso: last,
                scim: scim.get(user_id).copied(),
            }
        };
    let mut rows: Vec<Value> = Vec::new();
    for membership in &memberships {
        let custom = roles.get(&membership.role);
        let role_name = custom.map(|(name, _)| name.clone()).unwrap_or_else(|| {
            match membership.role.as_str() {
                "admin" => "Admin".to_owned(),
                "developer" => "Developer".to_owned(),
                "viewer" => "Viewer".to_owned(),
                _ => "No access (role removed)".to_owned(),
            }
        });
        let permissions = custom
            .map(|(_, scopes)| scopes.join(" "))
            .unwrap_or_else(|| match membership.role.as_str() {
                "admin" => "everything, including members and secret API keys".to_owned(),
                "developer" => "everything except members and secret API keys".to_owned(),
                "viewer" => "read only".to_owned(),
                _ => "none".to_owned(),
            });
        let who = person(
            &membership.user_id,
            &membership.email,
            membership.name.as_deref(),
            membership.has_password,
        );
        rows.push(json!({
            "user_id": who.user_id,
            "email": who.email,
            "name": who.name,
            "organization_role": who.organization_role,
            "organization_member_source": who.organization_member_source,
            "active": if member_of.contains_key(&membership.user_id) { json!(who.active) } else { json!(true) },
            "project_id": membership.project_id,
            "project_name": membership.project_name,
            "project_role": membership.role,
            "project_role_name": role_name,
            "permissions": permissions,
            "granted_by": sources.get(&(membership.project_id.clone(), membership.user_id.clone())).cloned().unwrap_or_else(|| "manual".to_owned()),
            "password_sign_in": who.has_password,
            "last_sso_sign_in": who.last_sso.map(iso).unwrap_or_default(),
            "scim_provisioned": who.scim.is_some(),
            "scim_active": who.scim.map(|active| json!(active)).unwrap_or_else(|| json!("")),
        }));
    }
    let with_access: BTreeSet<String> = memberships
        .iter()
        .map(|membership| membership.user_id.clone())
        .collect();
    for member in &members {
        if with_access.contains(&member.user_id) {
            continue;
        }
        let who = person(
            &member.user_id,
            &member.email,
            member.name.as_deref(),
            member.has_password,
        );
        rows.push(json!({
            "user_id": who.user_id, "email": who.email, "name": who.name,
            "organization_role": who.organization_role,
            "organization_member_source": who.organization_member_source,
            "active": who.active, "project_id": "", "project_name": "",
            "project_role": "", "project_role_name": "", "permissions": "",
            "granted_by": "",
            "password_sign_in": who.has_password,
            "last_sso_sign_in": who.last_sso.map(iso).unwrap_or_default(),
            "scim_provisioned": who.scim.is_some(),
            "scim_active": who.scim.map(|active| json!(active)).unwrap_or_else(|| json!("")),
        }));
    }
    rows.sort_by(|a, b| {
        let email = a
            .get("email")
            .and_then(Value::as_str)
            .unwrap_or("")
            .cmp(b.get("email").and_then(Value::as_str).unwrap_or(""));
        email.then_with(|| {
            a.get("project_name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .cmp(b.get("project_name").and_then(Value::as_str).unwrap_or(""))
        })
    });
    Ok(rows)
}

async fn export_get(
    State(state): State<AppState>,
    Path((org_id, kind)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match export_get_answer(&state, &org_id, &kind, &headers, &query).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn export_get_answer(
    state: &AppState,
    org_id: &str,
    kind: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Response, V2Error> {
    let client = database(state).await?;
    let context = admin_context(&client, state, headers, &Method::GET, org_id).await?;
    let ee = crate::organizations::enabled(state)?;
    crate::ee::need_feature(ee, "compliance_exports", &context.features)?;
    if !fr_ee::exports::EXPORT_KINDS.contains(&kind) {
        return Err(zod_issue(
            "kind",
            "kind must be audit_logs or access_review.",
        ));
    }
    let format = first(query, "format").unwrap_or("csv");
    if format != "csv" && format != "json" {
        return Err(zod_issue("format", "format must be csv or json."));
    }
    let now = request_now(state);
    let projects = fr_db::ee::org_projects(&client, org_id).await?;
    let project_names: BTreeMap<String, String> = projects
        .iter()
        .map(|project| (project.project_id.clone(), project.name.clone()))
        .collect();
    let mut range = (None, None);
    let values: Vec<Value>;
    let columns: &[&str];
    if kind == "audit_logs" {
        let parse = |name: &str| -> Result<Option<DateTime<Utc>>, V2Error> {
            let Some(raw) = first(query, name).filter(|value| !value.is_empty()) else {
                return Ok(None);
            };
            let Some(number) = js_number(raw).filter(|number| number.is_finite()) else {
                return Err(zod_issue(
                    name,
                    format!("{name} must be milliseconds since 1970."),
                ));
            };
            Ok(DateTime::from_timestamp_millis(number as i64))
        };
        let from = parse("start_time")?;
        let to = parse("end_time")?;
        range = (from, to);
        let own = fr_db::settings::org_audit_rows(&client, org_id, from, to).await?;
        let ids: Vec<String> = projects
            .iter()
            .map(|project| project.project_id.clone())
            .collect();
        let project_rows = fr_db::settings::audits_for_projects(&client, &ids, from, to).await?;
        if own.len() + project_rows.len() > fr_ee::exports::EXPORT_MAX_ROWS {
            return Err(zod_issue(
                "start_time",
                "More than 200,000 rows; choose a shorter date range.",
            ));
        }
        let actor_ids: Vec<String> = own
            .iter()
            .filter_map(|row| row.actor_id.clone())
            .chain(
                project_rows
                    .iter()
                    .filter(|row| row.actor_type == "user" || row.actor_type == "assistant")
                    .map(|row| row.actor_identifier.clone()),
            )
            .collect();
        let emails: BTreeMap<String, String> = fr_db::settings::emails_for(&client, &actor_ids)
            .await?
            .into_iter()
            .collect();
        let mut combined: Vec<(i64, Value)> = Vec::new();
        for row in &own {
            combined.push((
                row.occurred_at.timestamp_millis(),
                json!({
                    "occurred_at": iso(row.occurred_at),
                    "scope": "organization",
                    "project_id": "",
                    "project_name": "",
                    "action": row.action,
                    "actor_type": row.actor_type,
                    "actor_id": row.actor_id.clone().unwrap_or_default(),
                    "actor_email": row.actor_id.as_ref().and_then(|id| emails.get(id)).cloned().unwrap_or_default(),
                    "target_type": row.target_type,
                    "target_id": row.target_id.clone().unwrap_or_default(),
                    "details": row.data,
                }),
            ));
        }
        for row in &project_rows {
            combined.push((
                row.occurred_at.timestamp_millis(),
                json!({
                    "occurred_at": iso(row.occurred_at),
                    "scope": "project",
                    "project_id": row.project_id,
                    "project_name": project_names.get(&row.project_id).cloned().unwrap_or_default(),
                    "action": row.action_type,
                    "actor_type": row.actor_type,
                    "actor_id": row.actor_identifier,
                    "actor_email": emails.get(&row.actor_identifier).cloned().unwrap_or_default(),
                    "target_type": row.target_type,
                    "target_id": row.target_identifier,
                    "details": row.additional_data,
                }),
            ));
        }
        combined.sort_by_key(|(at, _)| *at);
        values = combined.into_iter().map(|(_, row)| row).collect();
        columns = &AUDIT_COLUMNS;
    } else {
        values = access_review(&client, org_id, &projects).await?;
        columns = &ACCESS_COLUMNS;
    }
    let generated_at = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let text = if format == "csv" {
        fr_ee::exports::to_csv(columns, &values)
    } else {
        serde_json::to_string_pretty(&json!({
            "object": "compliance_export",
            "kind": kind,
            "organization": { "id": context.org.id, "name": context.org.name },
            "generated_at": generated_at,
            "generated_by": context.user.email,
            "start_time": range.0.map(iso),
            "end_time": range.1.map(iso),
            "row_count": values.len(),
            "columns": columns,
            "rows": values,
        }))
        .unwrap_or_default()
    };
    let bytes = text.into_bytes();
    let digest = fr_ee::exports::sha256_hex(&bytes);
    let key = export_key(state);
    let signature = key.as_ref().map(|key| key.signature(&bytes));
    let id = fr_core::ids::new_id("oal_", 16, &crate::apps::random_bytes().unwrap_or([8; 32]));
    fr_db::ee::insert_org_audit(
        &client,
        &fr_db::ee::OrgAudit {
            id: &id,
            org_id,
            action: "compliance_export_created",
            actor_type: "user",
            actor_id: Some(&context.user.id),
            target_type: "export",
            target_id: Some(kind),
            data: &json!({
                "format": format,
                "rows": values.len(),
                "sha256": digest,
                "signed": signature.is_some(),
                "start_time": range.0.map(iso),
                "end_time": range.1.map(iso),
            }),
            occurred_at: now,
        },
    )
    .await?;
    let stamp = generated_at[..19].replace([':', 'T'], "-");
    let mut response = Response::new(axum::body::Body::from(bytes));
    let content_type = if format == "csv" {
        "text/csv; charset=utf-8"
    } else {
        "application/json; charset=utf-8"
    };
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static(content_type),
    );
    response.headers_mut().insert(
        axum::http::header::CONTENT_DISPOSITION,
        axum::http::HeaderValue::from_str(&format!(
            "attachment; filename=\"fullrevenue-{}-{}-{}.{}\"",
            kind.replace('_', "-"),
            org_id,
            stamp,
            format
        ))
        .map_err(|_| V2Error::internal("invalid content disposition"))?,
    );
    response.headers_mut().insert(
        fr_ee::exports::DIGEST_HEADER,
        axum::http::HeaderValue::from_str(&digest)
            .map_err(|_| V2Error::internal("invalid digest"))?,
    );
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response.headers_mut().insert(
        axum::http::header::ACCESS_CONTROL_EXPOSE_HEADERS,
        axum::http::HeaderValue::from_static(
            "X-FullRevenue-Signature, X-FullRevenue-Key-Id, X-FullRevenue-Content-SHA256",
        ),
    );
    if let (Some(signature), Some(key)) = (signature, key) {
        response.headers_mut().insert(
            fr_ee::exports::SIGNATURE_HEADER,
            axum::http::HeaderValue::from_str(&signature)
                .map_err(|_| V2Error::internal("invalid signature"))?,
        );
        response.headers_mut().insert(
            fr_ee::exports::KEY_ID_HEADER,
            axum::http::HeaderValue::from_str(&key.key_id)
                .map_err(|_| V2Error::internal("invalid key id"))?,
        );
    }
    Ok(response)
}

fn role_mapping_json(
    row: &fr_db::ee::RoleMappingRow,
    names: &BTreeMap<String, String>,
    changed: Option<usize>,
) -> Value {
    let mut body = json!({
        "object": "role_mapping",
        "id": row.id,
        "group": row.group_name,
        "project_id": row.project_id,
        "project_name": row.project_name,
        "role": row.role,
        "role_name": role_name(names, &row.role),
        "created_at": row.created_at.timestamp_millis(),
    });
    if let Some(changed) = changed {
        body["memberships_changed"] = json!(changed);
    }
    body
}

async fn role_mappings_list(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        let _ =
            crate::organizations::member_context(&client, &state, &headers, &Method::GET, &org_id)
                .await?;
        let names = role_names(&client, &org_id).await?;
        let rows = fr_db::ee::role_mappings(&client, &org_id).await?;
        Ok(list_of(
            &uri,
            &[],
            rows.iter()
                .map(|row| role_mapping_json(row, &names, None))
                .collect(),
            None,
        ))
    }
    .await)
}

async fn role_mappings_save(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match role_mappings_save_answer(&state, &org_id, &headers, &body).await {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn role_mappings_save_answer(
    state: &AppState,
    org_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<(StatusCode, Value), V2Error> {
    let client = database(state).await?;
    let context = admin_context(&client, state, headers, &Method::POST, org_id).await?;
    let ee = crate::organizations::enabled(state)?;
    crate::ee::need_feature(ee, "organizations", &context.features)?;
    let body = read_json(body)?;
    let map = object(&body)?;
    let group = string_limit(map.get("group").unwrap_or(&Value::Null), "group", 1, 256)?;
    let project_id = string_limit(
        map.get("project_id").unwrap_or(&Value::Null),
        "project_id",
        1,
        100,
    )?;
    let role = string_limit(map.get("role").unwrap_or(&Value::Null), "role", 1, 100)?;
    if fr_db::ee::org_project(&client, org_id, &project_id)
        .await?
        .is_none()
    {
        return Err(zod_issue(
            "project_id",
            "project_id must be a project of this organization.",
        ));
    }
    if !fr_ee::access::is_builtin(&role) {
        crate::ee::need_feature(ee, "custom_roles", &context.features)?;
        let custom = fr_db::ee::custom_role(&client, org_id, &role).await?;
        if custom.is_none_or(|custom| {
            custom.project_id.is_some() && custom.project_id.as_deref() != Some(&project_id)
        }) {
            return Err(zod_issue("role", "Unknown role for this project."));
        }
    }
    let key = group.trim().to_lowercase();
    let id = fr_core::ids::new_id("map_", 12, &crate::apps::random_bytes().unwrap_or([4; 32]));
    let now = request_now(state);
    let (row, existed) = fr_db::ee::upsert_role_mapping(
        &client,
        &fr_db::ee::RoleMappingWrite {
            id: &id,
            org_id,
            group_name: group.trim(),
            group_key: &key,
            project_id: &project_id,
            role: &role,
            created_at: now,
        },
    )
    .await?;
    let changed = fr_db::ee::reconcile_org(&client, org_id).await?;
    let audit_id =
        fr_core::ids::new_id("oal_", 16, &crate::apps::random_bytes().unwrap_or([9; 32]));
    fr_db::ee::insert_org_audit(
        &client,
        &fr_db::ee::OrgAudit {
            id: &audit_id,
            org_id,
            action: "role_mapping_saved",
            actor_type: "user",
            actor_id: Some(&context.user.id),
            target_type: "role_mapping",
            target_id: Some(&row.id),
            data: &json!({
                "group": row.group_name,
                "project_id": row.project_id,
                "role": row.role,
                "memberships_changed": changed,
            }),
            occurred_at: now,
        },
    )
    .await?;
    let names = role_names(&client, org_id).await?;
    let body = role_mapping_json(&row, &names, Some(changed));
    Ok((
        if existed {
            StatusCode::OK
        } else {
            StatusCode::CREATED
        },
        body,
    ))
}

async fn role_mappings_delete(
    State(state): State<AppState>,
    Path((org_id, mapping_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    ok(async move {
        let client = database(&state).await?;
        let context = admin_context(&client, &state, &headers, &Method::DELETE, &org_id).await?;
        let row = fr_db::ee::delete_role_mapping(&client, &org_id, &mapping_id)
            .await?
            .ok_or_else(|| {
                V2Error::new(
                    StatusCode::NOT_FOUND,
                    "resource_missing",
                    "Role mapping not found.",
                )
            })?;
        let changed = fr_db::ee::reconcile_org(&client, &org_id).await?;
        let now = request_now(&state);
        let audit_id =
            fr_core::ids::new_id("oal_", 16, &crate::apps::random_bytes().unwrap_or([2; 32]));
        fr_db::ee::insert_org_audit(
            &client,
            &fr_db::ee::OrgAudit {
                id: &audit_id,
                org_id: &org_id,
                action: "role_mapping_deleted",
                actor_type: "user",
                actor_id: Some(&context.user.id),
                target_type: "role_mapping",
                target_id: Some(&row.id),
                data: &json!({
                    "group": row.group_name,
                    "project_id": row.project_id,
                    "memberships_changed": changed,
                }),
                occurred_at: now,
            },
        )
        .await?;
        Ok(json!({
            "object": "role_mapping", "id": row.id,
            "deleted_at": now.timestamp_millis(), "memberships_changed": changed,
        }))
    }
    .await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_db::Executor;
    use fr_test_support::{TestDb, connect_ready};

    use axum::Router;
    use axum::body::Body;
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD as B64;
    use chrono::{DateTime, Utc};
    use http::{Method, Request, StatusCode};
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use crate::{AppState, Edition, EeConfig};

    const SEED: &str = include_str!("../tests/sqlite/settings_seed.sql");
    const NOW: &str = "2026-09-01T12:00:00Z";
    const OWNER: Option<&str> = Some("fr_session=sess_set_owner");
    const ADMIN: Option<&str> = Some("fr_session=sess_set_admin");
    const DEV: Option<&str> = Some("fr_session=sess_set_dev");
    const VIEWER: Option<&str> = Some("fr_session=sess_set_viewer");
    const DEVELOPER: Option<&str> = Some("fr_session=sess_set_dev");
    const OUTSIDER: Option<&str> = Some("fr_session=sess_set_outsider");

    fn ts(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap_or_else(|error| panic!("{value}: {error}"))
            .with_timezone(&Utc)
    }

    async fn call(
        router: &Router,
        method: Method,
        path: &str,
        cookie: Option<&str>,
        body: Option<&Value>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(cookie) = cookie {
            request = request.header(http::header::COOKIE, cookie);
        }
        let body = match body {
            Some(body) => {
                request = request.header(http::header::CONTENT_TYPE, "application/json");
                Body::from(serde_json::to_vec(body).unwrap())
            }
            None => Body::empty(),
        };
        let response = router
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap();
        let parsed = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    async fn get(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
        call(router, Method::GET, path, cookie, None).await
    }

    async fn post(
        router: &Router,
        path: &str,
        cookie: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        call(router, Method::POST, path, cookie, Some(&body)).await
    }

    async fn patch(
        router: &Router,
        path: &str,
        cookie: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        call(router, Method::PATCH, path, cookie, Some(&body)).await
    }

    async fn put(
        router: &Router,
        path: &str,
        cookie: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        call(router, Method::PUT, path, cookie, Some(&body)).await
    }

    async fn delete(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
        call(router, Method::DELETE, path, cookie, None).await
    }

    fn error_body(kind: &str, message: &str, status: StatusCode) -> Value {
        json!({
            "object": "error", "type": kind, "message": message,
            "doc_url": format!("https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}", kind.replace('_', "-")),
            "retryable": status.is_server_error(),
        })
    }

    fn param_error(mut body: Value, param: &str) -> Value {
        body["param"] = json!(param);
        body
    }

    /// A minimal TrueType/OpenType font with a `name` and an `OS/2` table (the fixture the
    /// TypeScript contract test builds).
    fn tiny_font(family: &str, postscript: &str, weight: u16, italic: bool) -> Vec<u8> {
        fn u16b(value: u16) -> [u8; 2] {
            value.to_be_bytes()
        }
        fn u32b(value: u32) -> [u8; 4] {
            value.to_be_bytes()
        }
        fn utf16(text: &str) -> Vec<u8> {
            text.encode_utf16().flat_map(u16b).collect()
        }
        let names: [(u16, Vec<u8>); 3] = [
            (1, utf16(family)),
            (2, utf16(if italic { "Italic" } else { "Regular" })),
            (6, utf16(postscript)),
        ];
        let mut offset = 0u16;
        let mut records = Vec::new();
        let mut strings = Vec::new();
        for (id, value) in &names {
            records.extend_from_slice(&u16b(3));
            records.extend_from_slice(&u16b(1));
            records.extend_from_slice(&u16b(0x409));
            records.extend_from_slice(&u16b(*id));
            records.extend_from_slice(&u16b(value.len() as u16));
            records.extend_from_slice(&u16b(offset));
            offset += value.len() as u16;
            strings.extend_from_slice(value);
        }
        let mut name_table = Vec::new();
        name_table.extend_from_slice(&u16b(0));
        name_table.extend_from_slice(&u16b(3));
        name_table.extend_from_slice(&u16b(6 + 3 * 12));
        name_table.extend_from_slice(&records);
        name_table.extend_from_slice(&strings);
        let mut os2 = vec![0u8; 78];
        os2[4..6].copy_from_slice(&u16b(weight));
        os2[62] = 0;
        os2[63] = u8::from(italic);
        let tables: [(&[u8; 4], Vec<u8>); 2] = [(b"OS/2", os2), (b"name", name_table)];
        let directory_length = 12 + tables.len() * 16;
        let mut position = directory_length as u32;
        let mut directory = Vec::new();
        for (tag, data) in &tables {
            directory.extend_from_slice(*tag);
            directory.extend_from_slice(&u32b(0));
            directory.extend_from_slice(&u32b(position));
            directory.extend_from_slice(&u32b(data.len() as u32));
            position += data.len() as u32;
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"OTTO");
        bytes.extend_from_slice(&u16b(tables.len() as u16));
        bytes.extend_from_slice(&u16b(0));
        bytes.extend_from_slice(&u16b(0));
        bytes.extend_from_slice(&u16b(0));
        bytes.extend_from_slice(&directory);
        for (_, data) in &tables {
            bytes.extend_from_slice(data);
        }
        bytes
    }

    #[test]
    fn md5_matches_the_rfc_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"The quick brown fox jumps over the lazy dog"),
            "9e107d9d372bb6826bd81d3542a419d6"
        );
    }

    #[test]
    fn image_size_reads_png_and_rejects_other_types() {
        let png = B64
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/l8WnWQAAAABJRU5ErkJggg==")
            .unwrap();
        assert_eq!(image_size(&png), (Some(1), Some(1)));
        assert!(image_matches(&png, "image/png"));
        assert!(!image_matches(&png, "image/jpeg"));
        assert_eq!(image_size(b"nope"), (None, None));
    }

    #[test]
    fn slugs_and_domains_follow_the_typescript_rules() {
        assert_eq!(slugify("Scanner Pro!"), "scanner-pro");
        assert_eq!(slugify("  --Hello   World--  "), "hello-world");
        assert_eq!(slug_problem("ab"), Some("must be 3 to 40 characters"));
        assert_eq!(
            slug_problem("a--b"),
            Some("must not start or end with - or contain --")
        );
        assert_eq!(slug_problem("docs"), Some("is reserved"));
        assert!(slug_problem("scanner-pro").is_none());
        assert!(domain_valid("metrics.yourapp.com"));
        assert!(!domain_valid("yourapp"));
        assert!(!domain_valid("-bad.example.com"));
        assert!(!domain_valid("bad..example.com"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn settings_audit_exports_and_role_mappings_match_the_typescript() {
        let database = TestDb::start(SEED).await;
        let url = database.url();

        let now = ts(NOW);
        let state = AppState::new(Some(url.clone()), move || now)
            .with_edition(Edition::Cloud)
            .with_api_url(Some("https://up.vocostar.com".to_owned()))
            .with_public_url(Some("https://dash.example.com".to_owned()))
            .with_enterprise(Some(EeConfig::development()))
            .with_signing_key("BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=")
            .expect("signing key");
        let app = crate::router_with_state(state.clone());

        // ---- Auth and the project root ------------------------------------------------------
        let (status, body) = get(&app, "/v2/projects/proj_set", None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(
            body,
            error_body(
                "authentication_error",
                "Missing API key. Send Authorization: Bearer <secret key>.",
                StatusCode::UNAUTHORIZED
            )
        );
        let (status, body) = get(&app, "/v2/projects/proj_set", OUTSIDER).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["type"], "resource_missing");

        let (status, body) = get(&app, "/v2/projects/proj_set", OWNER).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body,
            json!({
                "object": "project", "id": "proj_set", "name": "Scanner Pro",
                "created_at": body["created_at"], "icon_url": null, "icon_url_large": null,
                "transfer_behavior": "transfer", "sandbox_transfer_behavior": "keep",
                "sandbox_testing_access": "allowlist", "sandbox_testers": ["tester-1", "tester-2"],
                "owner": { "id": "usr_set_owner", "email": "owner@example.com", "name": "Owner" },
            })
        );
        let (status, body) = patch(
            &app,
            "/v2/projects/proj_set",
            VIEWER,
            json!({"name": "Nope"}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["type"], "authorization_error");
        let (status, body) = patch(
            &app,
            "/v2/projects/proj_set",
            DEVELOPER,
            json!({"name": "Nope"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["name"], "Nope");
        let _ = status;
        let (status, body) =
            patch(&app, "/v2/projects/proj_set", ADMIN, json!({"name": "   "})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            body,
            param_error(
                error_body(
                    "parameter_error",
                    "name: must not be empty",
                    StatusCode::BAD_REQUEST
                ),
                "name"
            )
        );
        let (status, body) = patch(
            &app,
            "/v2/projects/proj_set",
            ADMIN,
            json!({"name":"Scanner Pro","sandbox_testers":[" a ","a","b","b"],"sandbox_transfer_behavior":null}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["sandbox_testers"], json!(["a", "b"]));
        assert_eq!(body["sandbox_transfer_behavior"], Value::Null);

        // ---- Brand -------------------------------------------------------------------------
        let (status, body) = get(&app, "/v2/projects/proj_set/brand", VIEWER).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({"object":"brand","color_presets":[],"gradient_presets":[]})
        );
        let color = json!({"color_presets":[{"key":"primary","name":"Primary","light":"#112233","dark":"#445566"}]});
        let (status, _body) =
            post(&app, "/v2/projects/proj_set/brand", VIEWER, color.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = post(&app, "/v2/projects/proj_set/brand", ADMIN, color).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["color_presets"][0]["light"], "#112233ff");
        let gradient = json!({"gradient_presets":[{"key":"hero","name":"Hero","type":"linear","degrees":90,"points":[{"color":"#000000","percent":0},{"color":"#FFFFFF","percent":100}]}]});
        let (status, body) = post(&app, "/v2/projects/proj_set/brand", ADMIN, gradient).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["color_presets"][0]["key"], "primary");
        assert_eq!(body["gradient_presets"][0]["degrees"], 90);
        let duplicate = json!({
            "color_presets":[{"key":"x","name":"X","light":"#000000"}],
            "gradient_presets":[{"key":"x","name":"X","type":"radial","points":[{"color":"#000000","percent":0},{"color":"#ffffff","percent":100}]}],
        });
        let (status, body) = post(&app, "/v2/projects/proj_set/brand", ADMIN, duplicate).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["param"], "gradient_presets");
        assert!(
            body["message"].as_str().unwrap().contains("used twice"),
            "{body}"
        );

        // ---- Blocked customers -------------------------------------------------------------
        let (status, body) = get(&app, "/v2/projects/proj_set/blocked_customers", VIEWER).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["items"][0]["app_user_id"], "blocked_user");
        assert_eq!(body["items"][0]["customer_exists"], true);
        assert_eq!(body["items"][0]["blocked_by"]["email"], "owner@example.com");
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/blocked_customers",
            ADMIN,
            json!({"app_user_id":"nope","note":"  "}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["note"], "");
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/blocked_customers",
            ADMIN,
            json!({"app_user_id":"nope"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["customer_exists"], false);
        let (status, _) = post(
            &app,
            "/v2/projects/proj_set/blocked_customers",
            VIEWER,
            json!({"app_user_id":"x"}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/blocked_customers",
            ADMIN,
            json!({"app_user_id":""}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["param"], "app_user_id");
        let (status, body) = get(&app, "/v2/projects/proj_set/blocked_customers/nope", OWNER).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["app_user_id"], "nope");
        let (status, body) =
            delete(&app, "/v2/projects/proj_set/blocked_customers/nope", ADMIN).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["object"], "blocked_customer");
        let (status, body) = get(&app, "/v2/projects/proj_set/blocked_customers/nope", OWNER).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["message"], "Blocked customer not found.");

        // ---- Verified Metrics --------------------------------------------------------------
        let (status, body) = get(&app, "/v2/projects/proj_set/verified_metrics", VIEWER).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "never_published");
        assert_eq!(body["slug"], "scanner-pro");
        assert_eq!(body["url"], "https://up.vocostar.com/verified/scanner-pro");
        assert_eq!(body["metrics"].as_array().unwrap().len(), 6);
        let (status, body) = get(
            &app,
            "/v2/projects/proj_set/verified_metrics/slug_availability?slug=taken",
            VIEWER,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["available"], false);
        assert_eq!(body["reason"], "Another project uses this slug.");
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/verified_metrics",
            ADMIN,
            json!({"slug":"ab"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["message"], "slug: slug must be 3 to 40 characters.");
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/verified_metrics/actions/publish",
            ADMIN,
            json!({"slug":"scanner","display_name":"Scanner"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["status"], "published");
        assert!(body["published_at"].as_i64().unwrap() > 0);
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/verified_metrics/actions/publish",
            ADMIN,
            json!({"slug":"taken"}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["param"], "slug");
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/verified_metrics/actions/unpublish",
            ADMIN,
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "inactive");
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/verified_metrics/actions/unpublish",
            ADMIN,
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["message"], "The page is not published.");
        let (status, body) = get(
            &app,
            "/v2/projects/proj_set/verified_metrics/monthly_history",
            VIEWER,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["object"], "verified_metrics_monthly_history");
        assert_eq!(body["months"], 12);
        assert_eq!(body["metrics"].as_object().unwrap().len(), 6);
        assert_eq!(body["metrics"]["active_users"], Value::Null);
        let (status, body) = put(
            &app,
            "/v2/projects/proj_set/verified_metrics/domain",
            ADMIN,
            json!({"custom_domain":"metrics.example.com"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["custom_domain"]["domain"], "metrics.example.com");
        assert_eq!(body["custom_domain"]["status"], "pending");
        assert_eq!(body["custom_domain"]["dns"][0]["value"], "up.vocostar.com");
        assert!(
            body["custom_domain"]["dns"][1]["value"]
                .as_str()
                .unwrap()
                .starts_with("fullrevenue-verify=")
        );
        let (status, body) = put(
            &app,
            "/v2/projects/proj_set/verified_metrics/domain",
            ADMIN,
            json!({"custom_domain":"up.vocostar.com"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["param"], "custom_domain");
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/verified_metrics/domain/actions/verify",
            ADMIN,
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["custom_domain"]["status"], "failed");
        assert!(
            body["custom_domain"]["error"]
                .as_str()
                .unwrap()
                .contains("DNS could not be checked")
        );
        let (status, body) = put(
            &app,
            "/v2/projects/proj_set/verified_metrics/domain",
            ADMIN,
            json!({"custom_domain":null}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["custom_domain"], Value::Null);

        // ---- Collaborators and invites -----------------------------------------------------
        let (status, body) = get(&app, "/v2/projects/proj_set/collaborators", VIEWER).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["items"].as_array().unwrap().len(), 4);
        assert!(
            body["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["role"] == "read_only")
        );
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/collaborators/usr_set_viewer",
            ADMIN,
            json!({"role":"developer"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["role"], "developer");
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/collaborators/usr_set_owner",
            ADMIN,
            json!({"role":"viewer"}),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(body["param"], "role");
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/collaborators/usr_set_missing",
            ADMIN,
            json!({"role":"viewer"}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["message"], "Collaborator not found.");
        let (status, _) = post(
            &app,
            "/v2/projects/proj_set/collaborators/usr_set_viewer",
            VIEWER,
            json!({"role":"admin"}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = delete(
            &app,
            "/v2/projects/proj_set/collaborators/usr_set_viewer",
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["object"], "collaborator");
        let (status, body) = delete(
            &app,
            "/v2/projects/proj_set/collaborators/usr_set_owner",
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            body["message"],
            "The project owner cannot be removed. The owner can transfer ownership first in Project settings."
        );

        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/invites",
            ADMIN,
            json!({"email":"new@example.com","role":"developer"}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["email"], "new@example.com");
        assert_eq!(body["status"], "pending");
        assert_eq!(body["email_sent"], false);
        let invite_id = body["id"].as_str().unwrap().to_owned();
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/invites",
            ADMIN,
            json!({"email":"owner@example.com","role":"admin"}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["param"], "email");
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/invites",
            ADMIN,
            json!({"email":"nope","role":"admin"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["param"], "email");
        let (status, _) = post(
            &app,
            "/v2/projects/proj_set/invites",
            DEV,
            json!({"email":"x@example.com","role":"viewer"}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = get(&app, "/v2/projects/proj_set/invites", DEV).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["items"].as_array().unwrap().len() >= 3);
        assert!(
            body["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["status"] == "expired")
        );
        let old_expiry = body["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == invite_id)
            .unwrap()["expires_at"]
            .clone();
        let (status, body) = post(
            &app,
            &format!("/v2/projects/proj_set/invites/{invite_id}/actions/resend"),
            ADMIN,
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["expires_at"], old_expiry);
        let (status, body) = delete(
            &app,
            &format!("/v2/projects/proj_set/invites/{invite_id}"),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["object"], "invite");
        let (status, _) = delete(
            &app,
            &format!("/v2/projects/proj_set/invites/{invite_id}"),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // ---- Audit log ---------------------------------------------------------------------
        // The writes above were recorded by the audit layer (`crate::v2::audit`), newest first and
        // all at the frozen clock, before the seeded rows.
        let (status, body) = get(&app, "/v2/projects/proj_set/audit_logs?limit=100", DEV).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let items = body["items"].as_array().unwrap();
        let recorded = |action: &str| {
            items
                .iter()
                .filter(|item| item["action_type"] == action)
                .collect::<Vec<_>>()
        };
        // Refused writes (403, 404) left no row: one invite deletion, by the admin.
        let deleted = recorded("invite_deleted");
        assert_eq!(deleted.len(), 1, "{body}");
        assert_eq!(deleted[0]["target_type"], "invite");
        assert_eq!(deleted[0]["target_identifier"], invite_id.as_str());
        assert_eq!(deleted[0]["actor_type"], "user");
        assert_eq!(deleted[0]["actor_identifier"], "usr_set_admin");
        assert_eq!(
            deleted[0]["additional_data"],
            json!({"method": "DELETE", "status": 200})
        );
        // A creation is named by the id in its answer; an action and a singleton by the path.
        assert_eq!(
            recorded("invite_created")[0]["target_identifier"],
            invite_id.as_str()
        );
        assert_eq!(
            recorded("invite_resend")[0]["target_identifier"],
            invite_id.as_str()
        );
        assert_eq!(
            recorded("brand_updated")[0]["target_identifier"],
            "proj_set"
        );
        assert_eq!(
            recorded("collaborator_deleted")[0]["target_identifier"],
            "usr_set_viewer"
        );
        let first_seeded = items
            .iter()
            .position(|item| item["id"] == "log_set_3")
            .unwrap();
        assert!(
            items[..first_seeded]
                .iter()
                .all(|item| item["occurred_at"] == now.timestamp_millis())
        );
        let seeded: Vec<&str> = items
            .iter()
            .filter_map(|item| item["id"].as_str())
            .filter(|id| id.starts_with("log_set_"))
            .collect();
        assert_eq!(
            seeded,
            vec!["log_set_3", "log_set_2", "log_set_1", "log_set_old"]
        );
        let (status, body) = get(
            &app,
            "/v2/projects/proj_set/audit_logs?start_date=2026-08-31&end_date=2026-08-31",
            OWNER,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["items"].as_array().unwrap().len(), 1);
        assert_eq!(body["items"][0]["id"], "log_set_2");
        let (status, body) = get(
            &app,
            "/v2/projects/proj_set/audit_logs?start_date=bad",
            OWNER,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["param"], "start_date");
        let (status, body) = get(
            &app,
            "/v2/projects/proj_set/audit_logs?end_date=2026-08-31&limit=1",
            OWNER,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["items"].as_array().unwrap().len(), 1);
        assert!(
            body["next_page"]
                .as_str()
                .unwrap()
                .contains("starting_after=log_set_2")
        );
        let (status, body) = get(
            &app,
            "/v2/projects/proj_set/audit_logs?starting_after=nope",
            OWNER,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["param"], "starting_after");

        // ---- Media assets and fonts --------------------------------------------------------
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/l8WnWQAAAABJRU5ErkJggg==";
        let (status, body) = post(
            &app,
            "/v2/projects/proj_set/media_assets",
            ADMIN,
            json!({"filename":"icon.png","content_type":"image/png","file_data_base64":png}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["object"], "media_asset");
        assert_eq!(body["original_width"], 1);
        assert_eq!(body["original_height"], 1);
        assert_eq!(body["formats"]["original"]["size"], 1);
        assert!(
            body["asset_base_url"]
                .as_str()
                .unwrap()
                .ends_with("/assets/proj_set")
        );
        let (status, body) = get(&app, "/v2/projects/proj_set/media_assets", DEV).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["items"].as_array().unwrap().len(), 1);
        let (status, body) = post(&app, "/v2/projects/proj_set/media_assets", ADMIN, json!({"filename":"x.png","content_type":"image/png","file_data_base64":B64.encode(b"<html>")})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            body["message"],
            "file_data_base64: The file is not a PNG image."
        );
        let font = tiny_font("Brand Sans", "BrandSans-Regular", 400, false);
        let (status, body) = post(&app, "/v2/projects/proj_set/fonts", ADMIN, json!({"filename":"Brand.ttf","content_type":"font/ttf","file_data_base64":B64.encode(&font)})).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["object"], "font");
        assert_eq!(body["family_name"], "Brand Sans");
        assert_eq!(body["name"], "BrandSans-Regular");
        assert_eq!(body["weight"], 400);
        assert_eq!(
            body["font_key"],
            format!("font_{}", body["id"].as_str().unwrap())
        );
        assert_eq!(
            body["url"],
            format!(
                "https://up.vocostar.com/assets/proj_set/{}.ttf",
                body["id"].as_str().unwrap()
            )
        );
        let font_id = body["id"].as_str().unwrap().to_owned();
        let (status, body) = get(&app, "/v2/projects/proj_set/fonts", DEV).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["items"].as_array().unwrap().len(), 1);
        let (status, body) = post(&app, "/v2/projects/proj_set/fonts", ADMIN, json!({"filename":"Bad.woff","content_type":"font/ttf","file_data_base64":B64.encode(&font)})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["param"], "filename");
        let (status, body) = post(&app, "/v2/projects/proj_set/fonts", ADMIN, json!({"filename":"Bad.ttf","content_type":"font/ttf","file_data_base64":B64.encode(b"not a font")})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            body["message"],
            "file_data_base64: The file is not a readable TrueType or OpenType font."
        );
        let (status, body) = delete(
            &app,
            &format!("/v2/projects/proj_set/fonts/{font_id}"),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, _) = delete(
            &app,
            &format!("/v2/projects/proj_set/fonts/{font_id}"),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // ---- Organization audit log, exports and role mappings ------------------------------
        let (status, body) = get(&app, "/v2/organizations/org_set/audit_logs", OWNER).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["items"][0]["object"], "organization_audit_log");
        assert_eq!(body["items"][0]["actor"]["email"], "owner@example.com");
        let (status, _) = get(&app, "/v2/organizations/org_set/audit_logs", DEV).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = get(&app, "/v2/organizations/org_set/audit_logs", OUTSIDER).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, body) = get(&app, "/v2/organizations/org_set/exports/public_key", OWNER).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["algorithm"], "Ed25519");
        assert_eq!(body["signs"], true);
        assert_eq!(body["key_id"].as_str().unwrap().len(), 16);
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/organizations/org_set/exports/audit_logs?format=csv")
                    .header(http::header::COOKIE, OWNER.unwrap())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()["content-type"],
            "text/csv; charset=utf-8"
        );
        assert!(
            response.headers()["content-disposition"]
                .to_str()
                .unwrap()
                .starts_with("attachment; filename=\"fullrevenue-audit-logs-org_set-")
        );
        let digest = response.headers()["x-fullrevenue-content-sha256"]
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(digest.len(), 64);
        assert!(
            response.headers()["x-fullrevenue-signature"]
                .to_str()
                .unwrap()
                .starts_with("ed25519=")
        );
        assert_eq!(
            response.headers()["x-fullrevenue-key-id"]
                .to_str()
                .unwrap()
                .len(),
            16
        );
        let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let csv = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(csv.starts_with("occurred_at,scope,project_id,project_name,action,actor_type,actor_id,actor_email,target_type,target_id,details\r\n"));
        assert!(csv.contains("organization,,,"), "{csv}");
        assert!(csv.contains("project,proj_set,Scanner Pro"), "{csv}");
        let (status, body) = get(
            &app,
            "/v2/organizations/org_set/exports/access_review?format=json",
            OWNER,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["object"], "compliance_export");
        assert_eq!(body["kind"], "access_review");
        assert_eq!(body["generated_by"], "owner@example.com");
        assert!(body["row_count"].as_u64().unwrap() >= 4);
        assert!(
            body["rows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["project_role_name"] == "Developer")
        );
        let (status, body) = get(&app, "/v2/organizations/org_set/exports/nope", OWNER).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["param"], "kind");
        let (status, body) = get(
            &app,
            "/v2/organizations/org_set/exports/audit_logs?format=xml",
            OWNER,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["param"], "format");

        let (status, body) = get(&app, "/v2/organizations/org_set/role_mappings", DEV).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["items"], json!([]));
        let (status, body) = post(
            &app,
            "/v2/organizations/org_set/role_mappings",
            ADMIN,
            json!({"group":" Engineering ","project_id":"proj_set","role":"developer"}),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["group"], "Engineering");
        assert_eq!(body["role_name"], "Developer");
        assert_eq!(body["memberships_changed"], 0);
        let mapping_id = body["id"].as_str().unwrap().to_owned();
        let (status, body) = post(
            &app,
            "/v2/organizations/org_set/role_mappings",
            ADMIN,
            json!({"group":"engineering","project_id":"proj_set","role":"role_set_support"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["id"], mapping_id);
        assert_eq!(body["role_name"], "Support");
        let (status, body) = post(
            &app,
            "/v2/organizations/org_set/role_mappings",
            ADMIN,
            json!({"group":"x","project_id":"proj_missing","role":"viewer"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["param"], "project_id");
        let (status, body) = post(
            &app,
            "/v2/organizations/org_set/role_mappings",
            ADMIN,
            json!({"group":"x","project_id":"proj_set","role":"role_unknown"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["param"], "role");
        let (status, _) = post(
            &app,
            "/v2/organizations/org_set/role_mappings",
            DEV,
            json!({"group":"x","project_id":"proj_set","role":"viewer"}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, body) = get(&app, "/v2/organizations/org_set/role_mappings", DEV).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["items"].as_array().unwrap().len(), 1);
        let (status, body) = delete(
            &app,
            &format!("/v2/organizations/org_set/role_mappings/{mapping_id}"),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["object"], "role_mapping");
        let (status, body) = delete(
            &app,
            &format!("/v2/organizations/org_set/role_mappings/{mapping_id}"),
            ADMIN,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["message"], "Role mapping not found.");

        // ---- Retention purge ---------------------------------------------------------------
        let client = connect_ready(&url).await;
        let (deleted, more) = fr_db::settings::purge_audit_logs(&client, now, 5000, None)
            .await
            .expect("purge");
        assert_eq!(
            deleted, 2,
            "the project and organization rows older than 90 days"
        );
        assert!(!more);
        let old: i64 = client
            .query_one(
                "select count(*) from audit_logs where id = 'log_set_old'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(old, 0);
        let purged: i64 = client
            .query_one(
                "select count(*) from ee_org_audit_logs where action = 'audit_logs_purged'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(purged, 1);
        assert!(
            fr_db::settings::due(&client, "audit_retention", now, 3_600_000)
                .await
                .unwrap()
        );
        assert!(
            !fr_db::settings::due(&client, "audit_retention", now, 3_600_000)
                .await
                .unwrap()
        );
    }
}
