//! SCIM 2.0 provisioning routes (`ee/server/scim/routes.ts`): bearer-token authentication, the
//! discovery documents, Users and Groups CRUD with filters, pagination and ETags, role mappings and
//! deprovisioning, plus the dashboard routes that manage tokens.
//!
//! Wire rules kept exactly:
//! - identity providers send `Authorization: Bearer rdscim_…`; only a SHA-256 hash is stored, the
//!   prefix is shown, and `last_used_at` moves at most once a minute;
//! - a token of an organization whose plan no longer includes SCIM answers 403 until the plan comes
//!   back; a missing, malformed or revoked token answers 401 with `WWW-Authenticate: Bearer`;
//! - responses are `application/scim+json`, carry `ETag: W/"<version>"`, `POST` adds `Location`,
//!   `GET` honours `If-None-Match` (304) and writes honour `If-Match` (412);
//! - a User must map to an address on a domain the organization verified, so an identity provider
//!   can never claim someone else's account; `active: false` or `DELETE` deprovisions (every
//!   membership in the organization's projects, every session) and never deactivates the last owner;
//! - group changes re-apply role mappings immediately, renames included.
//!
//! Spec: `prd/enterprise/PRD.md` §6-§7.

use std::collections::BTreeSet;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use fr_ee::scim::{
    self, CONTENT_TYPE, GroupRecord, ListParams, MAX_BODY, ResourceRef, USER_SCHEMA, UserInput,
    UserRecord, UserWritePlan, check_if_match, display_name_of, email_of, error_body, etag,
    filter_all, group_input, group_resource, is_scim_token, list_response, not_modified,
    parse_list_params, project, resource_types, schema_doc, schema_docs, service_provider_config,
    simple_eq, user_input, user_resource, user_write_plan, wants_members,
};

use crate::AppState;
use crate::ee;
use crate::organizations::{self, MemberContext};
use crate::v2::{V2Error, database, list_of, read_json, request_now, utf16_len, zod_issue};
use crate::web::type_error;
use fr_db::Executor;

/// `W/"<n>"` for a row's version.
fn version_of(version: i64) -> i64 {
    version
}

/// The routes this module owns, mounted when the enterprise extension includes `scim`.
pub(crate) fn routes(state: &AppState) -> Router<AppState> {
    let Some(enterprise) = state.enterprise() else {
        return Router::new();
    };
    if !enterprise.enabled() || !enterprise.has_feature("scim") {
        return Router::new();
    }
    Router::new()
        .route(
            "/v2/organizations/{org_id}/scim/tokens",
            get(tokens_list).post(token_create),
        )
        .route(
            "/v2/organizations/{org_id}/scim/tokens/{token_id}",
            axum::routing::delete(token_revoke),
        )
        .route(
            "/v2/organizations/{org_id}/scim/groups",
            get(scim_groups_list),
        )
        .route(
            "/scim/v2/ServiceProviderConfig",
            get(service_provider_config_route),
        )
        .route("/scim/v2/ResourceTypes", get(resource_types_route))
        .route("/scim/v2/ResourceTypes/{name}", get(resource_type_route))
        .route("/scim/v2/Schemas", get(schemas_route))
        .route("/scim/v2/Schemas/{id}", get(schema_route))
        .route("/scim/v2/Users", get(users_list).post(user_create))
        .route(
            "/scim/v2/Users/{id}",
            get(user_show)
                .put(user_replace)
                .patch(user_patch)
                .delete(user_delete),
        )
        .route("/scim/v2/Groups", get(groups_list).post(group_create))
        .route(
            "/scim/v2/Groups/{id}",
            get(group_show)
                .put(group_replace)
                .patch(group_patch)
                .delete(group_delete),
        )
        .route("/scim/v2/{*rest}", axum::routing::any(scim_unknown))
}

// ---- Error and response helpers ----------------------------------------------------------------

fn answer(result: Result<Response, scim::ScimError>) -> Response {
    match result {
        Ok(response) => response,
        Err(error) => scim_error_response(&error),
    }
}

fn scim_error_response(error: &scim::ScimError) -> Response {
    let status = StatusCode::from_u16(error.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = error_body(
        error.status,
        &error.message,
        error.scim_type.map(|scim_type| scim_type.as_str()),
    );
    let mut response = (
        status,
        [
            (header::CONTENT_TYPE, CONTENT_TYPE.to_owned()),
            (
                header::CACHE_CONTROL,
                if status == StatusCode::UNAUTHORIZED {
                    "no-store".to_owned()
                } else {
                    String::new()
                },
            ),
        ],
        serde_json::to_vec(&body).expect("error body serializes"),
    )
        .into_response();
    // The cache header above is only meaningful for the 401; drop the empty one.
    if response
        .headers()
        .get(header::CACHE_CONTROL)
        .is_some_and(|value| value.is_empty())
    {
        response.headers_mut().remove(header::CACHE_CONTROL);
    }
    if status == StatusCode::UNAUTHORIZED {
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Bearer realm=\"FullRevenue SCIM\""),
        );
    }
    response
}

/// A SCIM answer: `application/scim+json`, compact JSON, and the headers the routes add.
fn scim_json(body: &Value, status: StatusCode, extra: &[(&str, String)]) -> Response {
    let mut response = (
        status,
        [(header::CONTENT_TYPE, CONTENT_TYPE)],
        serde_json::to_vec(body).expect("SCIM body serializes"),
    )
        .into_response();
    for (name, value) in extra {
        if let (Ok(name), Ok(value)) = (
            header::HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            response.headers_mut().insert(name, value);
        }
    }
    response
}

fn scim_empty(status: StatusCode) -> Response {
    status.into_response()
}

// ---- Authentication ---------------------------------------------------------------------------

struct ScimAuth {
    org_id: String,
    token_id: String,
}

/// `r.use("/scim/v2/*")`: the bearer token, the organization it belongs to, and the plan gate.
async fn authenticate(state: &AppState, headers: &HeaderMap) -> Result<ScimAuth, scim::ScimError> {
    let raw = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    let Some(token) = raw.and_then(bearer_value) else {
        return Err(scim::ScimError::new(
            401,
            "Send the SCIM token as Authorization: Bearer <token>.",
            None,
        ));
    };
    if !is_scim_token(token) {
        return Err(scim::ScimError::new(
            401,
            "This SCIM token is not valid.",
            None,
        ));
    }
    let client = database(state)
        .await
        .map_err(|error| scim::ScimError::new(500, error.message, None))?;
    let hash = fr_db::models::sha256_hex(token);
    let Some(row) = fr_db::ee_scim::scim_token_by_hash(&client, &hash)
        .await
        .map_err(internal)?
    else {
        return Err(scim::ScimError::new(
            401,
            "This SCIM token is not valid or was revoked.",
            None,
        ));
    };
    if row.revoked_at.is_some() {
        return Err(scim::ScimError::new(
            401,
            "This SCIM token is not valid or was revoked.",
            None,
        ));
    }
    let enterprise = organizations::enabled(state).map_err(v2_internal)?;
    let features = ee::org_features(&client, enterprise, &row.org_id)
        .await
        .map_err(v2_internal)?;
    if !features.iter().any(|feature| feature == "scim") {
        return Err(scim::ScimError::new(
            403,
            "SCIM provisioning is not part of this organization's FullRevenue plan. Contact sales \
             at https://github.com/fullappio/fullrevenue/issues.",
            None,
        ));
    }
    let now = request_now(state);
    if row
        .last_used_at
        .is_none_or(|at| now.timestamp_millis() - at.timestamp_millis() >= 60_000)
    {
        fr_db::ee_scim::touch_scim_token(&client, &row.id, now)
            .await
            .map_err(internal)?;
    }
    Ok(ScimAuth {
        org_id: row.org_id,
        token_id: row.id,
    })
}

/// `/^Bearer\s+(\S+)\s*$/i`.
fn bearer_value(raw: &str) -> Option<&str> {
    let trimmed = raw.trim_end();
    let prefix = trimmed.get(..6)?;
    if !prefix.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let rest = &trimmed[6..];
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let token = rest.trim_start();
    (!token.is_empty() && !token.chars().any(char::is_whitespace)).then_some(token)
}

fn internal(error: impl std::fmt::Display) -> scim::ScimError {
    eprintln!("scim error: {error}");
    scim::ScimError::new(500, "There was an internal server error.", None)
}

fn v2_internal(error: V2Error) -> scim::ScimError {
    scim::ScimError::new(error.status.as_u16(), error.message, None)
}

/// The dashboard routes answer v2 error documents; a SCIM-shaped error becomes one.
fn from_scim(error: scim::ScimError) -> V2Error {
    V2Error::new(
        StatusCode::from_u16(error.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        if error.status >= 500 {
            "server_error"
        } else {
            "authorization_error"
        },
        error.message,
    )
}

/// The HTTP body rules of `readBody`: at most 1 MB, not empty, valid JSON.
fn read_scim_body(body: &[u8]) -> Result<Value, scim::ScimError> {
    if body.len() > MAX_BODY {
        return Err(scim::ScimError::new(
            413,
            "The request body is larger than 1 MB.",
            None,
        ));
    }
    let text = String::from_utf8_lossy(body);
    if text.trim().is_empty() {
        return Err(scim::ScimError::new(
            400,
            "The request body is empty.",
            Some(scim::ScimType::InvalidSyntax),
        ));
    }
    serde_json::from_str(&text).map_err(|_| {
        scim::ScimError::new(
            400,
            "The request body is not valid JSON.",
            Some(scim::ScimType::InvalidSyntax),
        )
    })
}

fn query_param<'a>(query: &'a [(String, String)], name: &str) -> Option<&'a str> {
    query
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn list_params(query: &[(String, String)]) -> Result<ListParams, scim::ScimError> {
    parse_list_params(
        query_param(query, "startIndex"),
        query_param(query, "count"),
        query_param(query, "filter"),
        query_param(query, "attributes"),
        query_param(query, "excludedAttributes"),
    )
    .map_err(|error| scim::ScimError::invalid_filter(&error))
}

fn header_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// One `ee_org_audit_logs` row of the SCIM routes.
#[allow(clippy::too_many_arguments)]
async fn audit(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    org_id: &str,
    action: &str,
    actor_id: &str,
    target_type: &str,
    target_id: Option<&str>,
    data: Value,
) -> Result<(), scim::ScimError> {
    let id = fr_core::ids::new_id(
        "oal_",
        16,
        &crate::apps::random_bytes().map_err(v2_internal)?,
    );
    fr_db::ee::insert_org_audit(
        client,
        &fr_db::ee::OrgAudit {
            id: &id,
            org_id,
            action,
            actor_type: "scim",
            actor_id: Some(actor_id),
            target_type,
            target_id,
            data: &data,
            occurred_at: now,
        },
    )
    .await
    .map_err(internal)?;
    Ok(())
}

// ---- Dashboard: tokens and groups -------------------------------------------------------------

async fn scim_admin_gate(
    state: &AppState,
    headers: &HeaderMap,
    method: &Method,
    org_id: &str,
) -> Result<(MemberContext, fr_db::Client), V2Error> {
    let enterprise = organizations::enabled(state)?;
    if !enterprise.is_cloud() && *method != Method::DELETE {
        ee::need_feature(enterprise, "scim", &enterprise.features)?;
    }
    let client = database(state).await?;
    let context = organizations::admin_context(&client, state, headers, method, org_id).await?;
    if *method != Method::DELETE {
        ee::need_feature(enterprise, "scim", &context.features)?;
    }
    Ok((context, client))
}

fn token_shape(row: &fr_db::ee_scim::ScimTokenRow) -> Value {
    json!({
        "object": "scim_token",
        "id": row.id,
        "name": row.name,
        "prefix": row.prefix,
        "created_by": row.created_by,
        "created_at": row.created_at.timestamp_millis(),
        "last_used_at": row.last_used_at.map(|at| at.timestamp_millis()),
        "revoked_at": row.revoked_at.map(|at| at.timestamp_millis()),
    })
}

async fn tokens_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let result = async {
        let (context, client) = scim_admin_gate(&state, &headers, &Method::GET, &org_id).await?;
        let rows = fr_db::ee_scim::scim_tokens(&client, &context.org.id).await?;
        Ok::<Value, V2Error>(list_of(
            &uri,
            &query,
            rows.iter().map(token_shape).collect(),
            None,
        ))
    }
    .await;
    match result {
        Ok(body) => (StatusCode::OK, axum::Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn token_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    uri: Uri,
    body: Bytes,
) -> Response {
    let result = async {
        let (context, client) = scim_admin_gate(&state, &headers, &Method::POST, &org_id).await?;
        let parsed = read_json(&body)?;
        let object = parsed
            .as_object()
            .ok_or_else(|| zod_issue("", "Expected object, received null"))?;
        let Some(value) = object.get("name") else {
            return Err(zod_issue("name", "Required"));
        };
        let Value::String(text) = value else {
            return Err(type_error(value, "string", "name"));
        };
        let name = text.trim().to_owned();
        if name.is_empty() {
            return Err(zod_issue("name", "must not be empty"));
        }
        if utf16_len(&name) > 100 {
            return Err(zod_issue(
                "name",
                "String must contain at most 100 character(s)",
            ));
        }
        let token = format!(
            "{}:{}",
            "rdscim_",
            crate::apps::random_bytes().map(|bytes| hex(&bytes))?
        )
        .replace(':', "");
        let now = request_now(&state);
        let hash = fr_db::models::sha256_hex(&token);
        let id = fr_core::ids::new_id("sct_", 12, &crate::apps::random_bytes()?);
        let prefix: String = token.chars().take(13).collect();
        let row = fr_db::ee_scim::insert_scim_token(
            &client,
            &fr_db::ee_scim::NewScimToken {
                id: &id,
                org_id: &context.org.id,
                name: &name,
                token_hash: &hash,
                prefix: &prefix,
                created_by: Some(&context.user.id),
                now,
            },
        )
        .await?;
        audit(
            &client,
            now,
            &context.org.id,
            "scim_token_created",
            &context.user.id,
            "scim_token",
            Some(&row.id),
            json!({ "name": name, "prefix": row.prefix }),
        )
        .await
        .map_err(from_scim)?;
        let mut shape = token_shape(&row);
        shape["token"] = json!(token);
        shape["base_url"] = json!(format!(
            "{}/scim/v2",
            crate::sso::public_base(&state, &headers, &uri)
        ));
        Ok::<Value, V2Error>(shape)
    }
    .await;
    match result {
        Ok(body) => (StatusCode::CREATED, axum::Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

async fn token_revoke(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((org_id, token_id)): Path<(String, String)>,
) -> Response {
    let result = async {
        let (context, client) = scim_admin_gate(&state, &headers, &Method::DELETE, &org_id).await?;
        let Some(row) = fr_db::ee_scim::scim_token(&client, &context.org.id, &token_id).await?
        else {
            return Err(V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "SCIM token not found.",
            ));
        };
        if row.revoked_at.is_some() {
            return Ok::<Value, V2Error>(token_shape(&row));
        }
        let now = request_now(&state);
        let Some(revoked) = fr_db::ee_scim::revoke_scim_token(&client, &row.id, now).await? else {
            return Err(V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "SCIM token not found.",
            ));
        };
        audit(
            &client,
            now,
            &context.org.id,
            "scim_token_revoked",
            &context.user.id,
            "scim_token",
            Some(&row.id),
            json!({ "name": row.name, "prefix": row.prefix }),
        )
        .await
        .map_err(from_scim)?;
        Ok(token_shape(&revoked))
    }
    .await;
    match result {
        Ok(body) => (StatusCode::OK, axum::Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn scim_groups_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    let result = async {
        let (context, client) = scim_admin_gate(&state, &headers, &Method::GET, &org_id).await?;
        let rows = fr_db::ee_scim::scim_groups_with_counts(&client, &context.org.id).await?;
        let items = rows
            .iter()
            .map(|(group, count)| {
                json!({
                    "object": "scim_group",
                    "id": group.id,
                    "display_name": group.display_name,
                    "external_id": group.external_id,
                    "member_count": count,
                    "created_at": group.created_at.timestamp_millis(),
                    "updated_at": group.updated_at.timestamp_millis(),
                })
            })
            .collect();
        Ok::<Value, V2Error>(list_of(&uri, &query, items, None))
    }
    .await;
    match result {
        Ok(body) => (StatusCode::OK, axum::Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

// ---- Discovery --------------------------------------------------------------------------------

fn discovery_base(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    format!("{}/scim/v2", crate::sso::public_base(state, headers, uri))
}

async fn service_provider_config_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    answer(
        async {
            authenticate(&state, &headers).await?;
            let body = service_provider_config(&discovery_base(&state, &headers, &uri));
            Ok(scim_json(&body, StatusCode::OK, &[]))
        }
        .await,
    )
}

async fn resource_types_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    answer(
        async {
            authenticate(&state, &headers).await?;
            let all = resource_types(&discovery_base(&state, &headers, &uri));
            let body = json!({
                "schemas": [scim::LIST_SCHEMA],
                "totalResults": all.len(),
                "startIndex": 1,
                "itemsPerPage": all.len(),
                "Resources": all,
            });
            Ok(scim_json(&body, StatusCode::OK, &[]))
        }
        .await,
    )
}

async fn resource_type_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    uri: Uri,
) -> Response {
    answer(
        async {
            authenticate(&state, &headers).await?;
            let found = resource_types(&discovery_base(&state, &headers, &uri))
                .into_iter()
                .find(|resource| {
                    resource
                        .get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| id.eq_ignore_ascii_case(&name))
                });
            match found {
                Some(body) => Ok(scim_json(&body, StatusCode::OK, &[])),
                None => Err(scim::ScimError::new(404, "Resource type not found.", None)),
            }
        }
        .await,
    )
}

async fn schemas_route(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    answer(
        async {
            authenticate(&state, &headers).await?;
            let all = schema_docs(&discovery_base(&state, &headers, &uri));
            let body = json!({
                "schemas": [scim::LIST_SCHEMA],
                "totalResults": all.len(),
                "startIndex": 1,
                "itemsPerPage": all.len(),
                "Resources": all,
            });
            Ok(scim_json(&body, StatusCode::OK, &[]))
        }
        .await,
    )
}

async fn schema_route(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    uri: Uri,
) -> Response {
    answer(
        async {
            authenticate(&state, &headers).await?;
            match schema_doc(&discovery_base(&state, &headers, &uri), &id) {
                Some(body) => Ok(scim_json(&body, StatusCode::OK, &[])),
                None => Err(scim::ScimError::new(404, "Schema not found.", None)),
            }
        }
        .await,
    )
}

/// `r.all(`${S}/*`)`: Bulk and /Me are not supported.
async fn scim_unknown() -> Response {
    answer(Err(scim::ScimError::new(
        404,
        "This SCIM endpoint does not exist. Bulk and /Me are not supported.",
        None,
    )))
}

// ---- Users ------------------------------------------------------------------------------------

fn user_record(row: &fr_db::ee_scim::ScimUserRow) -> UserRecord {
    UserRecord {
        id: row.id.clone(),
        external_id: row.external_id.clone(),
        user_name: row.user_name.clone(),
        active: row.active,
        data: row.data.clone(),
        version: version_of(row.version),
        created_at: fr_core::dates::format_iso_ms(row.created_at),
        updated_at: fr_core::dates::format_iso_ms(row.updated_at),
    }
}

fn group_record(row: &fr_db::ee_scim::ScimGroupRow) -> GroupRecord {
    GroupRecord {
        id: row.id.clone(),
        external_id: row.external_id.clone(),
        display_name: row.display_name.clone(),
        version: version_of(row.version),
        created_at: fr_core::dates::format_iso_ms(row.created_at),
        updated_at: fr_core::dates::format_iso_ms(row.updated_at),
    }
}

/// The `groups` attribute of a User, loaded for the requested accounts.
async fn groups_of_users(
    client: &fr_db::Client,
    org_id: &str,
    user_ids: Option<&[String]>,
) -> Result<std::collections::BTreeMap<String, Vec<ResourceRef>>, scim::ScimError> {
    let rows = fr_db::ee_scim::scim_user_groups(client, org_id, user_ids)
        .await
        .map_err(internal)?;
    Ok(rows
        .into_iter()
        .map(|(user_id, groups)| {
            (
                user_id,
                groups
                    .into_iter()
                    .map(|(value, display)| ResourceRef { value, display })
                    .collect(),
            )
        })
        .collect())
}

/// The `members` attribute of Groups, loaded for the requested groups.
async fn members_of_groups(
    client: &fr_db::Client,
    org_id: &str,
    group_ids: Option<&[String]>,
) -> Result<std::collections::BTreeMap<String, Vec<ResourceRef>>, scim::ScimError> {
    let rows = fr_db::ee_scim::scim_group_members(client, org_id, group_ids)
        .await
        .map_err(internal)?;
    Ok(rows
        .into_iter()
        .map(|(group_id, members)| {
            (
                group_id,
                members
                    .into_iter()
                    .map(|(value, display)| ResourceRef { value, display })
                    .collect(),
            )
        })
        .collect())
}

async fn find_user(
    client: &fr_db::Client,
    org_id: &str,
    id: &str,
) -> Result<fr_db::ee_scim::ScimUserRow, scim::ScimError> {
    fr_db::ee_scim::scim_user(client, org_id, id)
        .await
        .map_err(internal)?
        .ok_or_else(|| scim::ScimError::new(404, "User not found.", None))
}

async fn send_user(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    query: &[(String, String)],
    row: &fr_db::ee_scim::ScimUserRow,
    status: StatusCode,
) -> Result<Response, scim::ScimError> {
    let groups = groups_of_users(client, &row.org_id, Some(std::slice::from_ref(&row.id)))
        .await?
        .remove(&row.id)
        .unwrap_or_default();
    let base = discovery_base(state, headers, uri);
    let resource = user_resource(&base, &user_record(row), &groups);
    // `sendUser` projects with the request's `attributes`/`excludedAttributes`, on every verb.
    let resource = project(
        &resource,
        USER_SCHEMA,
        query_param(query, "attributes"),
        query_param(query, "excludedAttributes"),
    )?;
    let etag = etag(row.version);
    let mut extra = vec![("ETag", etag.clone())];
    if status == StatusCode::CREATED {
        extra.push(("Location", format!("{base}/Users/{}", row.id)));
    }
    Ok(scim_json(&resource, status, &extra))
}

/// The address an input resolves to, on a domain the organization verified (`verifiedEmail`).
async fn verified_email(
    client: &fr_db::Client,
    org_id: &str,
    input: &UserInput,
) -> Result<String, scim::ScimError> {
    let Some(email) = email_of(input) else {
        return Err(scim::ScimError::new(
            400,
            "A FullRevenue account needs an email address: send emails[].value, or a userName that \
             is an email address.",
            Some(scim::ScimType::InvalidValue),
        ));
    };
    if !fr_db::ee_sso::domain_verified_for(client, org_id, &email)
        .await
        .map_err(internal)?
    {
        let email = fr_ee::sso::norm_email(&email);
        return Err(scim::ScimError::new(
            400,
            format!(
                "{email} is not on a domain this organization verified. Verify the domain in the \
                 FullRevenue dashboard (Organization settings, Single sign-on) first."
            ),
            Some(scim::ScimType::InvalidValue),
        ));
    }
    Ok(fr_ee::sso::norm_email(&email))
}

/// Refuses to deactivate the organization's last active owner.
async fn guard_last_owner(
    client: &fr_db::Client,
    org_id: &str,
    user_id: &str,
) -> Result<(), scim::ScimError> {
    let Some((role, active)) = fr_db::ee_sso::member_role(client, org_id, user_id)
        .await
        .map_err(internal)?
    else {
        return Ok(());
    };
    if role != "owner" || !active {
        return Ok(());
    }
    if fr_db::ee_sso::active_owner_count(client, org_id)
        .await
        .map_err(internal)?
        <= 1
    {
        return Err(scim::ScimError::new(
            400,
            "This person is the organization's only owner; make someone else an owner in \
             FullRevenue before deactivating them.",
            Some(scim::ScimType::Mutability),
        ));
    }
    Ok(())
}

async fn users_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    answer(
        async {
            let auth = authenticate(&state, &headers).await?;
            let client = database(&state).await.map_err(v2_internal)?;
            let params = list_params(&query)?;
            let equality = params.filter.as_ref().and_then(simple_eq);
            let user_name_key = equality
                .filter(|eq| eq.attr.eq_ignore_ascii_case("userName"))
                .and_then(|eq| match eq.value {
                    scim::FilterValue::String(value) => Some(value.to_lowercase()),
                    _ => None,
                });
            let external_id = equality
                .filter(|eq| eq.attr.eq_ignore_ascii_case("externalId"))
                .and_then(|eq| match eq.value {
                    scim::FilterValue::String(value) => Some(value.clone()),
                    _ => None,
                });
            let id = equality
                .filter(|eq| eq.attr.eq_ignore_ascii_case("id"))
                .and_then(|eq| match eq.value {
                    scim::FilterValue::String(value) => Some(value.clone()),
                    _ => None,
                });
            let rows = fr_db::ee_scim::scim_users_narrowed(
                &client,
                &auth.org_id,
                &fr_db::ee_scim::ScimUserNarrow {
                    user_name_key: user_name_key.as_deref(),
                    external_id: external_id.as_deref(),
                    id: id.as_deref(),
                },
            )
            .await
            .map_err(internal)?;
            let ids: Option<Vec<String>> =
                (rows.len() <= 500).then(|| rows.iter().map(|row| row.id.clone()).collect());
            let groups = groups_of_users(&client, &auth.org_id, ids.as_deref()).await?;
            let base = discovery_base(&state, &headers, &uri);
            let mut all: Vec<Value> = rows
                .iter()
                .map(|row| {
                    user_resource(
                        &base,
                        &user_record(row),
                        groups.get(&row.id).map(Vec::as_slice).unwrap_or(&[]),
                    )
                })
                .collect();
            all = filter_all(all, params.filter.as_ref(), USER_SCHEMA);
            let body = list_response(&all, &params, USER_SCHEMA)?;
            Ok(scim_json(&body, StatusCode::OK, &[]))
        }
        .await,
    )
}

async fn user_show(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    answer(
        async {
            let auth = authenticate(&state, &headers).await?;
            let client = database(&state).await.map_err(v2_internal)?;
            let row = find_user(&client, &auth.org_id, &id).await?;
            if not_modified(header_value(&headers, "if-none-match"), row.version) {
                let mut response = scim_empty(StatusCode::NOT_MODIFIED);
                response.headers_mut().insert(
                    header::ETAG,
                    HeaderValue::from_str(&etag(row.version)).expect("etag is a header value"),
                );
                return Ok(response);
            }
            send_user(
                &client,
                &state,
                &headers,
                &uri,
                &query,
                &row,
                StatusCode::OK,
            )
            .await
        }
        .await,
    )
}

async fn user_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
    body: Bytes,
) -> Response {
    answer(
        async {
            let auth = authenticate(&state, &headers).await?;
            let client = database(&state).await.map_err(v2_internal)?;
            let input = user_input(&read_scim_body(&body)?)?;
            let key = input.user_name_key();
            if fr_db::ee_scim::scim_user_name_taken(&client, &auth.org_id, &key, None)
                .await
                .map_err(internal)?
            {
                return Err(scim::ScimError::new(
                    409,
                    format!(
                        "A user with userName \"{}\" already exists in this organization.",
                        input.user_name
                    ),
                    Some(scim::ScimType::Uniqueness),
                ));
            }
            let email = verified_email(&client, &auth.org_id, &input).await?;
            let now = request_now(&state);
            let new_id = fr_core::ids::new_id(
                "usr_",
                16,
                &crate::apps::random_bytes().map_err(v2_internal)?,
            );
            let ensured = fr_db::ee_sso::ensure_user(
                &client,
                &new_id,
                &email,
                display_name_of(&input).as_deref(),
                now,
                &auth.org_id,
            )
            .await
            .map_err(internal)?;
            if let Some(linked) =
                fr_db::ee_scim::scim_user_for_account(&client, &auth.org_id, &ensured.id)
                    .await
                    .map_err(internal)?
            {
                return Err(scim::ScimError::new(
                    409,
                    format!(
                        "Another SCIM user in this organization ({linked}) already uses {email}."
                    ),
                    Some(scim::ScimType::Uniqueness),
                ));
            }
            if !input.active {
                guard_last_owner(&client, &auth.org_id, &ensured.id).await?;
            }
            let id = fr_core::ids::new_id(
                "scu_",
                16,
                &crate::apps::random_bytes().map_err(v2_internal)?,
            );
            let row = fr_db::ee_scim::insert_scim_user(
                &client,
                &fr_db::ee_scim::NewScimUser {
                    id: &id,
                    org_id: &auth.org_id,
                    user_id: &ensured.id,
                    user_name: &input.user_name,
                    user_name_key: &key,
                    external_id: input.external_id.as_deref(),
                    active: input.active,
                    data: &input.data,
                    now,
                },
            )
            .await
            .map_err(|error| {
                if fr_db::ee_scim::is_unique_violation(&error) {
                    scim::ScimError::new(
                        409,
                        format!(
                            "A user with userName \"{}\" or email {email} already exists in this \
                         organization.",
                            input.user_name
                        ),
                        Some(scim::ScimType::Uniqueness),
                    )
                } else {
                    internal(error)
                }
            })?;
            if input.active {
                fr_db::ee_sso::ensure_org_member(
                    &client,
                    &auth.org_id,
                    &ensured.id,
                    "scim",
                    None,
                    None,
                )
                .await
                .map_err(internal)?;
            } else {
                fr_db::ee_sso::deprovision(&client, &auth.org_id, &ensured.id)
                    .await
                    .map_err(internal)?;
            }
            audit(
                &client,
                now,
                &auth.org_id,
                "scim_user_created",
                &auth.token_id,
                "scim_user",
                Some(&row.id),
                json!({
                    "scim_user_id": row.id,
                    "user_id": ensured.id,
                    "user_name": row.user_name,
                    "email": email,
                    "active": row.active,
                    "account_created": ensured.created,
                }),
            )
            .await?;
            send_user(
                &client,
                &state,
                &headers,
                &uri,
                &query,
                &row,
                StatusCode::CREATED,
            )
            .await
        }
        .await,
    )
}

/// Saves a full User (`PUT`, or a `PATCH`'s result) and applies what changed.
async fn save_user(
    state: &AppState,
    client: &fr_db::Client,
    auth: &ScimAuth,
    row: &fr_db::ee_scim::ScimUserRow,
    input: &UserInput,
    now: DateTime<Utc>,
) -> Result<fr_db::ee_scim::ScimUserRow, scim::ScimError> {
    let key = input.user_name_key();
    if key != row.user_name_key
        && fr_db::ee_scim::scim_user_name_taken(client, &auth.org_id, &key, Some(&row.id))
            .await
            .map_err(internal)?
    {
        return Err(scim::ScimError::new(
            409,
            format!(
                "A user with userName \"{}\" already exists in this organization.",
                input.user_name
            ),
            Some(scim::ScimType::Uniqueness),
        ));
    }
    let record = user_record(row);
    let plan: UserWritePlan = user_write_plan(&record, input);
    let account = client
        .query_opt(
            "select id, email from users where id = $1 limit 1",
            &[&row.user_id],
        )
        .await
        .map_err(internal)?;
    let (account_email, account_id): (Option<String>, Option<String>) = match &account {
        Some(account) => (Some(account.get("email")), Some(account.get("id"))),
        None => (None, None),
    };
    let resolved = email_of(input);
    let unchanged = resolved
        .as_deref()
        .zip(account_email.as_deref())
        .is_some_and(|(resolved, account)| {
            fr_ee::sso::norm_email(resolved) == fr_ee::sso::norm_email(account)
        });
    let email = match (&resolved, unchanged, plan.reactivating) {
        (Some(resolved), true, false) => fr_ee::sso::norm_email(resolved),
        _ => verified_email(client, &auth.org_id, input).await?,
    };
    if plan.deactivating {
        guard_last_owner(client, &auth.org_id, &row.user_id).await?;
    }
    let mut email_changed: Option<String> = None;
    if let Some(account_email) = account_email.as_deref()
        && fr_ee::sso::norm_email(account_email) != email
        && fr_db::ee_sso::domain_verified_for(client, &auth.org_id, account_email)
            .await
            .map_err(internal)?
    {
        let taken = client
            .query_opt("select id from users where email = $1 limit 1", &[&email])
            .await
            .map_err(internal)?
            .is_some();
        if !taken {
            client
                .execute(
                    "update users set email = $2 where id = $1",
                    &[&account_id, &email],
                )
                .await
                .map_err(internal)?;
            email_changed = Some(account_email.to_owned());
        }
    }
    let saved = fr_db::ee_scim::update_scim_user(
        client,
        &row.id,
        &fr_db::ee_scim::ScimUserUpdate {
            user_name: &input.user_name,
            user_name_key: &key,
            external_id: input.external_id.as_deref(),
            active: input.active,
            data: &input.data,
            from_version: row.version,
        },
        now,
    )
    .await
    .map_err(|error| {
        if fr_db::ee_scim::is_unique_violation(&error) {
            scim::ScimError::new(
                409,
                format!(
                    "A user with userName \"{}\" already exists in this organization.",
                    input.user_name
                ),
                Some(scim::ScimType::Uniqueness),
            )
        } else {
            internal(error)
        }
    })?
    .ok_or_else(|| {
        scim::ScimError::new(
            412,
            "The resource changed while this request ran; read it again and retry.",
            None,
        )
    })?;
    match plan.effect {
        Some(scim::MembershipEffect::Deprovision) => {
            fr_db::ee_sso::deprovision(client, &auth.org_id, &row.user_id)
                .await
                .map_err(internal)?;
        }
        Some(scim::MembershipEffect::Ensure) => {
            fr_db::ee_sso::ensure_org_member(
                client,
                &auth.org_id,
                &row.user_id,
                "scim",
                None,
                None,
            )
            .await
            .map_err(internal)?;
        }
        None => {}
    }
    let target = Some(row.id.as_str());
    let ids = json!({
        "scim_user_id": row.id,
        "user_id": row.user_id,
        "user_name": saved.user_name,
    });
    if plan.deactivating {
        audit(
            client,
            now,
            &auth.org_id,
            "scim_user_deactivated",
            &auth.token_id,
            "scim_user",
            target,
            ids.clone(),
        )
        .await?;
    }
    if plan.reactivating {
        audit(
            client,
            now,
            &auth.org_id,
            "scim_user_reactivated",
            &auth.token_id,
            "scim_user",
            target,
            ids.clone(),
        )
        .await?;
    }
    let attributes_changed = row.data != saved.data;
    let mut changed: Vec<&str> = Vec::new();
    if row.user_name != saved.user_name {
        changed.push("userName");
    }
    if row.external_id != saved.external_id {
        changed.push("externalId");
    }
    if attributes_changed {
        changed.push("attributes");
    }
    if email_changed.is_some() {
        changed.push("email");
    }
    if !changed.is_empty() {
        let mut data = ids;
        data["changed"] = json!(changed);
        if let Some(from) = &email_changed {
            data["email_from"] = json!(from);
            data["email_to"] = json!(email);
        }
        audit(
            client,
            now,
            &auth.org_id,
            "scim_user_updated",
            &auth.token_id,
            "scim_user",
            target,
            data,
        )
        .await?;
    }
    let _ = state;
    Ok(saved)
}

async fn user_replace(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
    body: Bytes,
) -> Response {
    answer(
        async {
            let auth = authenticate(&state, &headers).await?;
            let client = database(&state).await.map_err(v2_internal)?;
            let row = find_user(&client, &auth.org_id, &id).await?;
            check_if_match(header_value(&headers, "if-match"), row.version)?;
            let input = user_input(&read_scim_body(&body)?)?;
            let now = request_now(&state);
            let saved = save_user(&state, &client, &auth, &row, &input, now).await?;
            send_user(
                &client,
                &state,
                &headers,
                &uri,
                &query,
                &saved,
                StatusCode::OK,
            )
            .await
        }
        .await,
    )
}

async fn user_patch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
    body: Bytes,
) -> Response {
    answer(
        async {
            let auth = authenticate(&state, &headers).await?;
            let client = database(&state).await.map_err(v2_internal)?;
            let row = find_user(&client, &auth.org_id, &id).await?;
            check_if_match(header_value(&headers, "if-match"), row.version)?;
            let record = user_record(&row);
            let input = scim::patch_user(&record, &read_scim_body(&body)?)?;
            let now = request_now(&state);
            let saved = save_user(&state, &client, &auth, &row, &input, now).await?;
            send_user(
                &client,
                &state,
                &headers,
                &uri,
                &query,
                &saved,
                StatusCode::OK,
            )
            .await
        }
        .await,
    )
}

async fn user_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    answer(
        async {
            let auth = authenticate(&state, &headers).await?;
            let client = database(&state).await.map_err(v2_internal)?;
            let row = find_user(&client, &auth.org_id, &id).await?;
            check_if_match(header_value(&headers, "if-match"), row.version)?;
            if row.active {
                guard_last_owner(&client, &auth.org_id, &row.user_id).await?;
            }
            fr_db::ee_sso::deprovision(&client, &auth.org_id, &row.user_id)
                .await
                .map_err(internal)?;
            fr_db::ee_scim::delete_scim_user(&client, &row.id)
                .await
                .map_err(internal)?;
            let now = request_now(&state);
            audit(
                &client,
                now,
                &auth.org_id,
                "scim_user_deleted",
                &auth.token_id,
                "scim_user",
                Some(&row.id),
                json!({
                    "scim_user_id": row.id,
                    "user_id": row.user_id,
                    "user_name": row.user_name,
                }),
            )
            .await?;
            Ok(scim_empty(StatusCode::NO_CONTENT))
        }
        .await,
    )
}

// ---- Groups -----------------------------------------------------------------------------------

async fn find_group(
    client: &fr_db::Client,
    org_id: &str,
    id: &str,
) -> Result<fr_db::ee_scim::ScimGroupRow, scim::ScimError> {
    fr_db::ee_scim::scim_group(client, org_id, id)
        .await
        .map_err(internal)?
        .ok_or_else(|| scim::ScimError::new(404, "Group not found.", None))
}

async fn send_group(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    query: &[(String, String)],
    row: &fr_db::ee_scim::ScimGroupRow,
    status: StatusCode,
) -> Result<Response, scim::ScimError> {
    // `wantsMembers(c)`: the single-resource answers honour `excludedAttributes=members` only.
    let wants = wants_members(query_param(query, "excludedAttributes"), None);
    let members = if wants {
        Some(
            members_of_groups(client, &row.org_id, Some(std::slice::from_ref(&row.id)))
                .await?
                .remove(&row.id)
                .unwrap_or_default(),
        )
    } else {
        None
    };
    let base = discovery_base(state, headers, uri);
    let resource = group_resource(&base, &group_record(row), members.as_deref());
    let resource = project(
        &resource,
        scim::GROUP_SCHEMA,
        query_param(query, "attributes"),
        query_param(query, "excludedAttributes"),
    )?;
    let mut extra = vec![("ETag", etag(row.version))];
    if status == StatusCode::CREATED {
        extra.push(("Location", format!("{base}/Groups/{}", row.id)));
    }
    Ok(scim_json(&resource, status, &extra))
}

/// Creates or replaces a group with its members, then re-applies role mappings for everyone whose
/// groups changed (`saveGroup`).
async fn save_group(
    state: &AppState,
    client: &fr_db::Client,
    auth: &ScimAuth,
    row: Option<&fr_db::ee_scim::ScimGroupRow>,
    input: &scim::GroupInput,
    now: DateTime<Utc>,
) -> Result<fr_db::ee_scim::ScimGroupRow, scim::ScimError> {
    let key = input.display_name_key();
    if (row.is_none() || row.is_some_and(|row| key != row.display_key))
        && let Some(duplicate) =
            fr_db::ee_scim::scim_group_by_display_key(client, &auth.org_id, &key)
                .await
                .map_err(internal)?
        && row.is_none_or(|row| duplicate != row.id)
    {
        return Err(scim::ScimError::new(
            409,
            format!(
                "A group named \"{}\" already exists in this organization.",
                input.display_name
            ),
            Some(scim::ScimType::Uniqueness),
        ));
    }
    let known = fr_db::ee_scim::scim_users_by_ids(client, &auth.org_id, &input.members)
        .await
        .map_err(internal)?;
    let unknown: Vec<&String> = input
        .members
        .iter()
        .filter(|member| !known.iter().any(|(id, _)| id == *member))
        .collect();
    if !unknown.is_empty() {
        let listed: Vec<&str> = unknown.iter().take(5).map(|id| id.as_str()).collect();
        return Err(scim::ScimError::new(
            400,
            format!(
                "Unknown member{}: {}. Members must be SCIM Users of this organization.",
                if unknown.len() > 1 { "s" } else { "" },
                listed.join(", ")
            ),
            Some(scim::ScimType::InvalidValue),
        ));
    }
    let saved = match row {
        Some(row) => fr_db::ee_scim::update_scim_group(
            client,
            &row.id,
            &fr_db::ee_scim::ScimGroupUpdate {
                display_name: &input.display_name,
                display_key: &key,
                external_id: input.external_id.as_deref(),
                from_version: row.version,
            },
            now,
        )
        .await
        .map_err(|error| {
            if fr_db::ee_scim::is_unique_violation(&error) {
                scim::ScimError::new(
                    409,
                    format!(
                        "A group named \"{}\" already exists in this organization.",
                        input.display_name
                    ),
                    Some(scim::ScimType::Uniqueness),
                )
            } else {
                internal(error)
            }
        })?
        .ok_or_else(|| {
            scim::ScimError::new(
                412,
                "The resource changed while this request ran; read it again and retry.",
                None,
            )
        })?,
        None => {
            let id = fr_core::ids::new_id(
                "scg_",
                16,
                &crate::apps::random_bytes().map_err(v2_internal)?,
            );
            fr_db::ee_scim::insert_scim_group(
                client,
                &fr_db::ee_scim::NewScimGroup {
                    id: &id,
                    org_id: &auth.org_id,
                    display_name: &input.display_name,
                    display_key: &key,
                    external_id: input.external_id.as_deref(),
                    now,
                },
            )
            .await
            .map_err(|error| {
                if fr_db::ee_scim::is_unique_violation(&error) {
                    scim::ScimError::new(
                        409,
                        format!(
                            "A group named \"{}\" already exists in this organization.",
                            input.display_name
                        ),
                        Some(scim::ScimType::Uniqueness),
                    )
                } else {
                    internal(error)
                }
            })?
        }
    };
    let before: Vec<String> = match row {
        Some(_) => fr_db::ee_scim::scim_group_member_ids(client, &saved.id)
            .await
            .map_err(internal)?,
        None => Vec::new(),
    };
    let want: BTreeSet<&String> = input.members.iter().collect();
    let removed: Vec<String> = before
        .iter()
        .filter(|member| !want.contains(member))
        .cloned()
        .collect();
    let added: Vec<String> = input
        .members
        .iter()
        .filter(|member| !before.contains(member))
        .cloned()
        .collect();
    fr_db::ee_scim::remove_scim_group_members(client, &saved.id, &removed)
        .await
        .map_err(internal)?;
    fr_db::ee_scim::add_scim_group_members(client, &saved.id, &added)
        .await
        .map_err(internal)?;
    let renamed = row.is_some_and(|row| row.display_key != key);
    let mut affected: BTreeSet<String> = BTreeSet::new();
    affected.extend(removed.iter().cloned());
    affected.extend(added.iter().cloned());
    if renamed {
        affected.extend(before.iter().cloned());
        affected.extend(input.members.iter().cloned());
    }
    let affected: Vec<String> = affected.into_iter().collect();
    let changed = reconcile_scim_users(client, &auth.org_id, &affected).await?;
    let target = Some(saved.id.as_str());
    if row.is_none() {
        audit(
            client,
            now,
            &auth.org_id,
            "scim_group_created",
            &auth.token_id,
            "scim_group",
            target,
            json!({
                "scim_group_id": saved.id,
                "display_name": saved.display_name,
                "members": input.members.len(),
                "memberships_changed": changed,
            }),
        )
        .await?;
    } else if let Some(previous) = row {
        let renamed = previous.display_key != key;
        if renamed
            || previous.display_name != saved.display_name
            || previous.external_id != saved.external_id
            || !removed.is_empty()
            || !added.is_empty()
        {
            let mut data = json!({
                "scim_group_id": saved.id,
                "display_name": saved.display_name,
                "members_added": added,
                "members_removed": removed,
                "memberships_changed": changed,
            });
            if previous.display_name != saved.display_name {
                data["display_name_from"] = json!(previous.display_name);
            }
            audit(
                client,
                now,
                &auth.org_id,
                "scim_group_updated",
                &auth.token_id,
                "scim_group",
                target,
                data,
            )
            .await?;
        }
    }
    let _ = state;
    Ok(saved)
}

/// Re-applies role mappings for these SCIM users' accounts. Returns how many memberships changed.
async fn reconcile_scim_users(
    client: &fr_db::Client,
    org_id: &str,
    scim_user_ids: &[String],
) -> Result<usize, scim::ScimError> {
    if scim_user_ids.is_empty() {
        return Ok(0);
    }
    let rows = fr_db::ee_scim::scim_users_by_ids(client, org_id, scim_user_ids)
        .await
        .map_err(internal)?;
    let mut changed = 0usize;
    for (_, user_id) in rows {
        changed += fr_db::ee::reconcile_member(client, org_id, &user_id)
            .await
            .map_err(internal)?;
    }
    Ok(changed)
}

async fn groups_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    answer(
        async {
            let auth = authenticate(&state, &headers).await?;
            let client = database(&state).await.map_err(v2_internal)?;
            let params = list_params(&query)?;
            let equality = params.filter.as_ref().and_then(simple_eq);
            let display_key = equality
                .filter(|eq| eq.attr.eq_ignore_ascii_case("displayName"))
                .and_then(|eq| match eq.value {
                    scim::FilterValue::String(value) => Some(value.to_lowercase()),
                    _ => None,
                });
            let external_id = equality
                .filter(|eq| eq.attr.eq_ignore_ascii_case("externalId"))
                .and_then(|eq| match eq.value {
                    scim::FilterValue::String(value) => Some(value.clone()),
                    _ => None,
                });
            let id = equality
                .filter(|eq| eq.attr.eq_ignore_ascii_case("id"))
                .and_then(|eq| match eq.value {
                    scim::FilterValue::String(value) => Some(value.clone()),
                    _ => None,
                });
            let rows = fr_db::ee_scim::scim_groups_narrowed(
                &client,
                &auth.org_id,
                &fr_db::ee_scim::ScimGroupNarrow {
                    display_key: display_key.as_deref(),
                    external_id: external_id.as_deref(),
                    id: id.as_deref(),
                },
            )
            .await
            .map_err(internal)?;
            let wants = wants_members(
                query_param(&query, "excludedAttributes"),
                params.filter.as_ref(),
            );
            let members = if wants {
                let ids: Option<Vec<String>> =
                    (rows.len() <= 500).then(|| rows.iter().map(|row| row.id.clone()).collect());
                Some(members_of_groups(&client, &auth.org_id, ids.as_deref()).await?)
            } else {
                None
            };
            let base = discovery_base(&state, &headers, &uri);
            let mut all: Vec<Value> = rows
                .iter()
                .map(|row| {
                    group_resource(
                        &base,
                        &group_record(row),
                        members
                            .as_ref()
                            .map(|members| members.get(&row.id).cloned().unwrap_or_default())
                            .as_deref(),
                    )
                })
                .collect();
            all = filter_all(all, params.filter.as_ref(), scim::GROUP_SCHEMA);
            let body = list_response(&all, &params, scim::GROUP_SCHEMA)?;
            Ok(scim_json(&body, StatusCode::OK, &[]))
        }
        .await,
    )
}

async fn group_show(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    answer(
        async {
            let auth = authenticate(&state, &headers).await?;
            let client = database(&state).await.map_err(v2_internal)?;
            let row = find_group(&client, &auth.org_id, &id).await?;
            if not_modified(header_value(&headers, "if-none-match"), row.version) {
                let mut response = scim_empty(StatusCode::NOT_MODIFIED);
                response.headers_mut().insert(
                    header::ETAG,
                    HeaderValue::from_str(&etag(row.version)).expect("etag is a header value"),
                );
                return Ok(response);
            }
            send_group(
                &client,
                &state,
                &headers,
                &uri,
                &query,
                &row,
                StatusCode::OK,
            )
            .await
        }
        .await,
    )
}

async fn group_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
    body: Bytes,
) -> Response {
    answer(
        async {
            let auth = authenticate(&state, &headers).await?;
            let client = database(&state).await.map_err(v2_internal)?;
            let input = group_input(&read_scim_body(&body)?)?;
            let now = request_now(&state);
            let saved = save_group(&state, &client, &auth, None, &input, now).await?;
            send_group(
                &client,
                &state,
                &headers,
                &uri,
                &query,
                &saved,
                StatusCode::CREATED,
            )
            .await
        }
        .await,
    )
}

async fn group_replace(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
    body: Bytes,
) -> Response {
    answer(
        async {
            let auth = authenticate(&state, &headers).await?;
            let client = database(&state).await.map_err(v2_internal)?;
            let row = find_group(&client, &auth.org_id, &id).await?;
            check_if_match(header_value(&headers, "if-match"), row.version)?;
            let input = group_input(&read_scim_body(&body)?)?;
            let now = request_now(&state);
            let saved = save_group(&state, &client, &auth, Some(&row), &input, now).await?;
            send_group(
                &client,
                &state,
                &headers,
                &uri,
                &query,
                &saved,
                StatusCode::OK,
            )
            .await
        }
        .await,
    )
}

async fn group_patch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
    body: Bytes,
) -> Response {
    answer(
        async {
            let auth = authenticate(&state, &headers).await?;
            let client = database(&state).await.map_err(v2_internal)?;
            let row = find_group(&client, &auth.org_id, &id).await?;
            check_if_match(header_value(&headers, "if-match"), row.version)?;
            let members =
                members_of_groups(&client, &auth.org_id, Some(std::slice::from_ref(&row.id)))
                    .await?
                    .remove(&row.id)
                    .unwrap_or_default();
            let member_ids: Vec<String> = members.into_iter().map(|member| member.value).collect();
            let input =
                scim::patch_group(&group_record(&row), &member_ids, &read_scim_body(&body)?)?;
            let now = request_now(&state);
            let saved = save_group(&state, &client, &auth, Some(&row), &input, now).await?;
            send_group(
                &client,
                &state,
                &headers,
                &uri,
                &query,
                &saved,
                StatusCode::OK,
            )
            .await
        }
        .await,
    )
}

async fn group_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    answer(
        async {
            let auth = authenticate(&state, &headers).await?;
            let client = database(&state).await.map_err(v2_internal)?;
            let row = find_group(&client, &auth.org_id, &id).await?;
            check_if_match(header_value(&headers, "if-match"), row.version)?;
            let former = fr_db::ee_scim::scim_group_member_ids(&client, &row.id)
                .await
                .map_err(internal)?;
            fr_db::ee_scim::delete_scim_group(&client, &row.id)
                .await
                .map_err(internal)?;
            let changed = reconcile_scim_users(&client, &auth.org_id, &former).await?;
            let now = request_now(&state);
            audit(
                &client,
                now,
                &auth.org_id,
                "scim_group_deleted",
                &auth.token_id,
                "scim_group",
                Some(&row.id),
                json!({
                    "scim_group_id": row.id,
                    "display_name": row.display_name,
                    "members": former.len(),
                    "memberships_changed": changed,
                }),
            )
            .await?;
            Ok(scim_empty(StatusCode::NO_CONTENT))
        }
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_ee::scim::{GroupRecord as Record, project};

    #[test]
    fn bearer_values_match_the_typescript_regex() {
        assert_eq!(bearer_value("Bearer rdscim_abc"), Some("rdscim_abc"));
        assert_eq!(bearer_value("bearer\trdscim_abc  "), Some("rdscim_abc"));
        assert_eq!(bearer_value("Bearer  rdscim_abc"), Some("rdscim_abc"));
        assert_eq!(bearer_value("Bearer"), None);
        assert_eq!(bearer_value("Bearer a b"), None);
        assert_eq!(bearer_value("Basic rdscim_abc"), None);
        assert_eq!(bearer_value(""), None);
    }

    #[test]
    fn records_carry_the_rfc3339_millisecond_timestamps() {
        let at = DateTime::parse_from_rfc3339("2026-01-02T03:04:05.678Z")
            .unwrap()
            .with_timezone(&Utc);
        let record = Record {
            id: "scg_1".into(),
            external_id: None,
            display_name: "Engineering".into(),
            version: 2,
            created_at: fr_core::dates::format_iso_ms(at),
            updated_at: fr_core::dates::format_iso_ms(at),
        };
        let resource = group_resource("https://dash.example.com/scim/v2", &record, Some(&[]));
        assert_eq!(resource["meta"]["created"], "2026-01-02T03:04:05.678Z");
        assert_eq!(resource["meta"]["version"], "W/\"2\"");
        assert_eq!(resource["members"], json!([]));

        let user = user_resource(
            "https://dash.example.com/scim/v2",
            &UserRecord {
                id: "scu_1".into(),
                user_name: "alice@acme.test".into(),
                active: true,
                created_at: "2026-01-02T03:04:05.678Z".into(),
                updated_at: "2026-01-02T03:04:05.678Z".into(),
                version: 1,
                ..UserRecord::default()
            },
            &[],
        );
        assert_eq!(user["meta"]["resourceType"], "User");
    }

    #[test]
    fn the_projection_of_one_attribute_keeps_schemas_and_id() {
        let resource = json!({
            "schemas": [USER_SCHEMA],
            "id": "scu_1",
            "userName": "alice@acme.test",
            "emails": [{ "value": "alice@acme.test" }],
            "active": true,
        });
        let projected =
            project(&resource, USER_SCHEMA, Some("userName,emails.value"), None).unwrap();
        let mut keys: Vec<&str> = projected
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["emails", "id", "schemas", "userName"]);
    }
}
