//! Organizations, members, organization projects, seats and custom roles (`ee/server/orgs.ts`,
//! `ee/server/access.ts`, `ee/server/plans.ts`, `ee/server/util.ts`).
//!
//! Wire rules kept exactly:
//! - dashboard session only (`fr_session`); writes must come from the dashboard's own origin;
//! - every handler checks the caller's organization membership, and another organization's id
//!   answers 404 so ids cannot be probed; owners and admins manage, members read, and a member can
//!   always leave;
//! - on FullRevenue Cloud the organization's plan decides whether anything may change (GET and
//!   DELETE stay possible after a downgrade, so projects can move out and the organization can be
//!   deleted); a self-hosted server uses the licence;
//! - the response shapes are the TypeScript's `organization`, `organization_member`,
//!   `organization_project`, `project_member`, `custom_role` and `scope_catalogue` documents;
//! - every write adds an `ee_org_audit_logs` row with the actor and the changed values.
//!
//! `POST` is the update verb: the dashboard's General and Data location pages send `POST
//! /v2/organizations/{id}` and the TypeScript registers no `PATCH`, so adding one here would answer
//! a request the TS server 404s.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::ee::{self, EeConfig};
use crate::v2::{
    self, V2Error, database, list_of, read_json, request_now, utf16_len, zod_issue, zod_type,
};
use crate::web::{enum_member, type_error};
use fr_db::Executor;

/// Organization roles (`ORG_ROLES`).
const ORG_ROLES: &[&str] = &["owner", "admin", "member"];
/// Data locations (`REGIONS`).
const REGIONS: &[&str] = &["us", "eu"];
/// Retention an organization may choose, in days (`retention.ts`).
const RETENTION_MIN_DAYS: i32 = 30;
const RETENTION_MAX_DAYS: i32 = 3650;
/// The longest organization or role name, and the other string limits of `orgs.ts`.
const NAME_MAX: usize = 100;
const DESCRIPTION_MAX: usize = 500;
const EMAIL_MAX: usize = 320;
const SCOPES_MAX: usize = 200;

/// The routes this module owns (merged by [`crate::router_with_state`] when the enterprise extension
/// is loaded; the organization routes only when it has features).
pub(crate) fn routes(state: &AppState) -> Router<AppState> {
    let router = Router::new().route("/v2/enterprise", get(enterprise_status));
    let Some(ee) = state.enterprise() else {
        return router;
    };
    if !ee.enabled() {
        return router;
    }
    router
        .route(
            "/v2/organizations",
            get(organizations_list).post(organizations_create),
        )
        .route(
            "/v2/organizations/{org_id}",
            get(organization_show)
                .post(organization_update)
                .delete(organization_delete),
        )
        .route(
            "/v2/organizations/{org_id}/members",
            get(members_list).post(member_add),
        )
        .route(
            "/v2/organizations/{org_id}/members/{user_id}",
            post(member_set_role).delete(member_remove),
        )
        .route(
            "/v2/organizations/{org_id}/projects",
            get(projects_list).post(project_move_in),
        )
        .route(
            "/v2/organizations/{org_id}/projects/{project_id}",
            axum::routing::delete(project_move_out),
        )
        .route(
            "/v2/organizations/{org_id}/projects/{project_id}/region",
            post(project_set_region),
        )
        .route(
            "/v2/organizations/{org_id}/projects/{project_id}/members",
            get(project_members_list),
        )
        .route(
            "/v2/organizations/{org_id}/projects/{project_id}/members/{user_id}",
            post(project_member_set_role),
        )
        .route("/v2/organizations/{org_id}/scopes", get(scopes_list))
        .route(
            "/v2/organizations/{org_id}/overview",
            get(organization_overview),
        )
        .route(
            "/v2/organizations/{org_id}/roles",
            get(roles_list).post(role_create),
        )
        .route(
            "/v2/organizations/{org_id}/roles/{role_id}",
            get(role_show).post(role_update).delete(role_delete),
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

// ---- Enterprise status ------------------------------------------------------------------------

async fn enterprise_status(State(state): State<AppState>, headers: HeaderMap) -> Response {
    ok(enterprise_status_answer(&state, &headers).await)
}

async fn enterprise_status_answer(state: &AppState, headers: &HeaderMap) -> Result<Value, V2Error> {
    let Some(ee) = state.enterprise() else {
        return Err(v2::not_found("Enterprise"));
    };
    let client = database(state).await?;
    let signed = signed_in(&client, state, headers, &Method::GET).await?;
    let body = ee::status_json(&client, ee, &signed.user.id).await?;
    drop(client);
    Ok(body)
}

// ---- Sign-in and membership -------------------------------------------------------------------

pub(crate) struct SignedIn {
    pub(crate) user: fr_db::ee::UserRow,
    pub(crate) session_id: String,
}

/// `signedIn`: the dashboard cookie, and the origin rule every write keeps.
pub(crate) async fn signed_in(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    method: &Method,
) -> Result<SignedIn, V2Error> {
    let site = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok());
    if !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
        && matches!(site, Some("cross-site") | Some("same-site"))
    {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Dashboard requests must come from the dashboard.",
        ));
    }
    let session_id = v2::session_cookie(headers).ok_or_else(not_signed_in)?;
    let user = fr_db::ee::session_user(client, &session_id, request_now(state))
        .await?
        .ok_or_else(not_signed_in)?;
    Ok(SignedIn { user, session_id })
}

fn not_signed_in() -> V2Error {
    V2Error::new(
        StatusCode::UNAUTHORIZED,
        "authentication_error",
        "Not signed in.",
    )
}

fn not_found_organization() -> V2Error {
    V2Error::new(
        StatusCode::NOT_FOUND,
        "resource_missing",
        "Organization not found.",
    )
}

pub(crate) struct MemberContext {
    pub(crate) user: fr_db::ee::UserRow,
    pub(crate) org: fr_db::ee::OrganizationRow,
    pub(crate) role: String,
    pub(crate) features: Vec<String>,
}

/// `member(c)`: an active member of the organization in the path, with its features. Other
/// organizations answer 404; required single sign-on denies a password session (owners keep
/// break-glass).
pub(crate) async fn member_context(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    method: &Method,
    org_id: &str,
) -> Result<MemberContext, V2Error> {
    let ee = enabled(state)?;
    let signed = signed_in(client, state, headers, method).await?;
    let features = ee::org_features(client, ee, org_id).await?;
    let Some((org, member)) = fr_db::ee::membership(client, org_id, &signed.user.id).await? else {
        return Err(not_found_organization());
    };
    if !member.active {
        return Err(not_found_organization());
    }
    if org.sso_enforced && features.iter().any(|feature| feature == "sso") && member.role != "owner"
    {
        let domain = fr_ee::sso::email_domain(&signed.user.email);
        let domains = fr_db::ee::verified_domains(client, org_id).await?;
        if domains.iter().any(|verified| verified == &domain)
            && !fr_db::ee::sso_session_exists(client, &signed.session_id, org_id).await?
        {
            return Err(V2Error::new(
                StatusCode::FORBIDDEN,
                "authorization_error",
                "This organization requires single sign-on. Sign out, then sign in with SSO.",
            ));
        }
    }
    Ok(MemberContext {
        user: signed.user,
        org,
        role: member.role,
        features,
    })
}

/// `admin(c)`.
pub(crate) async fn admin_context(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    method: &Method,
    org_id: &str,
) -> Result<MemberContext, V2Error> {
    let context = member_context(client, state, headers, method, org_id).await?;
    require_org_admin(&context.role)?;
    Ok(context)
}

pub(crate) fn enabled(state: &AppState) -> Result<&EeConfig, V2Error> {
    state
        .enterprise()
        .filter(|ee| ee.enabled())
        .ok_or_else(|| v2::not_found("Organization"))
}

fn is_org_admin(role: &str) -> bool {
    role == "owner" || role == "admin"
}

fn require_org_admin(role: &str) -> Result<(), V2Error> {
    if is_org_admin(role) {
        return Ok(());
    }
    Err(V2Error::new(
        StatusCode::FORBIDDEN,
        "authorization_error",
        "Only organization owners and admins can do this.",
    ))
}

fn require_owner(role: &str) -> Result<(), V2Error> {
    if role == "owner" {
        return Ok(());
    }
    Err(V2Error::new(
        StatusCode::FORBIDDEN,
        "authorization_error",
        "Only organization owners can do this.",
    ))
}

/// The Cloud gate for an existing organization: changing anything needs a plan that includes
/// organizations; reading and deleting stay possible after a downgrade.
async fn organization_write_gate(
    client: &fr_db::Client,
    ee: &EeConfig,
    org_id: &str,
    method: &Method,
) -> Result<(), V2Error> {
    if ee.is_cloud() && !matches!(*method, Method::GET | Method::HEAD | Method::DELETE) {
        let features = ee::org_features(client, ee, org_id).await?;
        ee::need_feature(ee, "organizations", &features)?;
    }
    Ok(())
}

/// One `ee_org_audit_logs` row. Never stores secrets: callers pass ids and names only.
#[allow(clippy::too_many_arguments)]
async fn audit(
    client: &fr_db::Client,
    now: chrono::DateTime<chrono::Utc>,
    org_id: &str,
    actor_id: &str,
    action: &str,
    target_type: &str,
    target_id: Option<&str>,
    data: Value,
) -> Result<(), V2Error> {
    let id = fr_core::ids::new_id("oal_", 16, &crate::apps::random_bytes()?);
    fr_db::ee::insert_org_audit(
        client,
        &fr_db::ee::OrgAudit {
            id: &id,
            org_id,
            action,
            actor_type: "user",
            actor_id: Some(actor_id),
            target_type,
            target_id,
            data: &data,
            occurred_at: now,
        },
    )
    .await?;
    Ok(())
}

// ---- JSON shapes ------------------------------------------------------------------------------

/// `orgShape`.
async fn org_shape(
    client: &fr_db::Client,
    ee: &EeConfig,
    org: &fr_db::ee::OrganizationRow,
    role: &str,
    features: &[String],
) -> Result<Value, V2Error> {
    let projects = fr_db::ee::org_projects(client, &org.id).await?;
    let member_count = fr_db::ee::active_member_count(client, &org.id).await?;
    let seats_used = fr_db::ee::seats_used(client, &org.id).await?;
    let plan = if ee.is_cloud() {
        Some(ee::org_plan(client, &org.id).await?)
    } else {
        None
    };
    let mut body = json!({
        "object": "organization",
        "id": org.id,
        "name": org.name,
        "your_role": role,
        "region": org.region,
        "region_name": ee::region_name(&org.region),
        "selectable_regions": ee::selectable_regions(ee),
        "region_enforced": ee.regions.enforced(),
        "cloud": ee.is_cloud(),
        "audit_retention_days": org.audit_retention_days,
        "sso_enforced": org.sso_enforced,
        "seats": { "purchased": org.seats, "used": seats_used },
        "billing_email": org.billing_email,
        "member_count": member_count,
        "project_count": projects.len(),
        "features": features,
    });
    if let (Some(object), Value::Object(plan_fields)) =
        (body.as_object_mut(), ee::plan_fields(ee, plan, features))
    {
        object.extend(plan_fields);
    }
    body["created_at"] = json!(org.created_at.timestamp_millis());
    body["updated_at"] = json!(org.updated_at.timestamp_millis());
    Ok(body)
}

/// `memberShape`.
fn member_shape(member: &fr_db::ee::OrgMemberRow, user: &fr_db::ee::UserRow) -> Value {
    json!({
        "object": "organization_member",
        "user_id": user.id,
        "email": user.email,
        "name": user.name,
        "role": member.role,
        "source": member.source,
        "active": member.active,
        "sso_groups": member.sso_groups,
        "last_sso_at": member.last_sso_at.map(|at| at.timestamp_millis()),
        "password_sign_in": user.password_hash.is_some(),
        "created_at": member.created_at.timestamp_millis(),
    })
}

/// `roleShape`.
fn role_shape(role: &fr_db::ee::CustomRoleRow, member_count: i64) -> Value {
    json!({
        "object": "custom_role",
        "id": role.id,
        "name": role.name,
        "description": role.description,
        "scopes": role.scopes,
        "project_id": role.project_id,
        "member_count": member_count,
        "created_at": role.created_at.timestamp_millis(),
        "updated_at": role.updated_at.timestamp_millis(),
    })
}

fn project_member_shape(
    role: &str,
    user: &fr_db::ee::UserRow,
    role_name: &str,
    source: &str,
) -> Value {
    json!({
        "object": "project_member",
        "user_id": user.id,
        "email": user.email,
        "name": user.name,
        "role": role,
        "role_name": role_name,
        "source": source,
    })
}

// ---- Organizations ----------------------------------------------------------------------------

async fn organizations_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    ok(organizations_list_answer(&state, &headers, &query, &uri).await)
}

async fn organizations_list_answer(
    state: &AppState,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let ee = enabled(state)?;
    let client = database(state).await?;
    let signed = signed_in(&client, state, headers, &Method::GET).await?;
    let rows = fr_db::ee::organizations_for_user(&client, &signed.user.id).await?;
    let mut items = Vec::with_capacity(rows.len());
    for (org, role) in &rows {
        let features = ee::org_features(&client, ee, &org.id).await?;
        items.push(org_shape(&client, ee, org, role, &features).await?);
    }
    drop(client);
    Ok(list_of(uri, query, items, None))
}

async fn organizations_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    created(organizations_create_answer(&state, &headers, &body).await)
}

async fn organizations_create_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let ee = enabled(state)?;
    let client = database(state).await?;
    let signed = signed_in(&client, state, headers, &Method::POST).await?;
    let parsed = parse_org_create(&read_json(body)?)?;
    // Cloud: creating an organization needs a plan that includes organizations (Pro or Enterprise).
    let mine = ee::user_features(&client, ee, &signed.user.id).await?;
    if ee.is_cloud() {
        ee::need_feature(ee, "organizations", &mine)?;
    }
    if let Some(region) = &parsed.region
        && region != &ee.regions.current
    {
        ee::need_feature(ee, "data_location", &mine)?;
        if !ee::selectable_regions(ee).iter().any(|r| r == region) {
            return Err(V2Error::param(
                format!(
                    "New organizations on this server are created in the {} region.",
                    ee::region_name(&ee.regions.current)
                ),
                "region",
            ));
        }
    }
    if let Some(max) = ee.max_orgs
        && fr_db::ee::organization_count(&client).await? >= max
    {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            format!(
                "Your FullRevenue Enterprise licence covers {max} organization{} on this server.",
                if max == 1 { "" } else { "s" }
            ),
        ));
    }
    let now = request_now(state);
    let org_id = fr_core::ids::new_id("org_", 12, &crate::apps::random_bytes()?);
    let region = parsed
        .region
        .clone()
        .unwrap_or_else(|| ee.regions.current.clone());
    fr_db::ee::insert_organization(
        &client,
        &fr_db::ee::NewOrganization {
            id: &org_id,
            name: &parsed.name,
            region: &region,
            created_by: &signed.user.id,
            now,
        },
    )
    .await?;
    fr_db::ee::insert_member_if_missing(
        &client,
        &org_id,
        &signed.user.id,
        "owner",
        "manual",
        Some(now),
    )
    .await?;
    audit(
        &client,
        now,
        &org_id,
        &signed.user.id,
        "organization_created",
        "organization",
        Some(&org_id),
        json!({ "name": parsed.name }),
    )
    .await?;
    let org = fr_db::ee::organization_by_id(&client, &org_id)
        .await?
        .ok_or_else(|| V2Error::internal("the organization inserted a moment ago is gone"))?;
    let features = ee::org_features(&client, ee, &org.id).await?;
    let body = org_shape(&client, ee, &org, "owner", &features).await?;
    drop(client);
    Ok(body)
}

async fn organization_show(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    ok(organization_show_answer(&state, &org_id, &headers).await)
}

async fn organization_show_answer(
    state: &AppState,
    org_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let ee = enabled(state)?;
    let client = database(state).await?;
    let context = member_context(&client, state, headers, &Method::GET, org_id).await?;
    let body = org_shape(&client, ee, &context.org, &context.role, &context.features).await?;
    drop(client);
    Ok(body)
}

async fn organization_update(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    ok(organization_update_answer(&state, &org_id, &headers, &body).await)
}

async fn organization_update_answer(
    state: &AppState,
    org_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let ee = enabled(state)?;
    let client = database(state).await?;
    organization_write_gate(&client, ee, org_id, &Method::POST).await?;
    let context = admin_context(&client, state, headers, &Method::POST, org_id).await?;
    let parsed = parse_org_update(&read_json(body)?)?;
    let mut update = fr_db::ee::OrganizationUpdate::default();
    let mut changed = Map::new();
    if let Some(name) = parsed.name {
        changed.insert("name".into(), json!(name));
        update.name = Some(name);
    }
    if let Some(region) = parsed.region {
        ee::need_feature(ee, "data_location", &context.features)?;
        if !ee::selectable_regions(ee).iter().any(|r| r == &region) {
            return Err(V2Error::param(
                format!(
                    "New projects of this organization are created in the {} region on this server. \
                     Use the {} dashboard for projects stored there.",
                    ee::region_name(&ee.regions.current),
                    ee::region_name(&region)
                ),
                "region",
            ));
        }
        changed.insert("region".into(), json!(region));
        update.region = Some(region);
    }
    if let Some(retention) = parsed.audit_retention_days {
        ee::need_feature(ee, "audit_retention", &context.features)?;
        // Shortening retention deletes history for good, so only owners may change it.
        require_owner(&context.role)?;
        changed.insert("audit_retention_days".into(), json!(retention));
        update.audit_retention_days = Some(retention);
    }
    if let Some(enforced) = parsed.sso_enforced {
        ee::need_feature(ee, "sso", &context.features)?;
        if enforced
            && (!fr_db::ee::has_enabled_sso_connection(&client, org_id).await?
                || !fr_db::ee::has_verified_domain(&client, org_id).await?)
        {
            return Err(V2Error::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_entity_error",
                "Turn on a single sign-on connection and verify at least one email domain before \
                 you require single sign-on.",
            )
            .with_param("sso_enforced"));
        }
        changed.insert("sso_enforced".into(), json!(enforced));
        update.sso_enforced = Some(enforced);
    }
    if let Some(seats) = parsed.seats {
        require_owner(&context.role)?;
        changed.insert("seats".into(), json!(seats));
        update.seats = Some(seats);
    }
    if let Some(billing_email) = parsed.billing_email {
        require_owner(&context.role)?;
        changed.insert("billing_email".into(), json!(billing_email));
        update.billing_email = Some(billing_email);
    }
    let now = request_now(state);
    let org = fr_db::ee::update_organization(&client, org_id, &update, now)
        .await?
        .ok_or_else(not_found_organization)?;
    if !changed.is_empty() {
        audit(
            &client,
            now,
            org_id,
            &context.user.id,
            "organization_updated",
            "organization",
            Some(org_id),
            Value::Object(changed),
        )
        .await?;
    }
    let body = org_shape(&client, ee, &org, &context.role, &context.features).await?;
    drop(client);
    Ok(body)
}

async fn organization_delete(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    ok(organization_delete_answer(&state, &org_id, &headers).await)
}

async fn organization_delete_answer(
    state: &AppState,
    org_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let context = member_context(&client, state, headers, &Method::DELETE, org_id).await?;
    require_owner(&context.role)?;
    if !fr_db::ee::org_projects(&client, org_id).await?.is_empty() {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            "Move every project out of the organization before you delete it.",
        ));
    }
    fr_db::ee::delete_organization(&client, org_id).await?;
    let body = json!({
        "object": "organization",
        "id": org_id,
        "deleted_at": request_now(state).timestamp_millis(),
    });
    drop(client);
    Ok(body)
}

// ---- Members ----------------------------------------------------------------------------------

async fn members_list(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    ok(members_list_answer(&state, &org_id, &headers, &query, &uri).await)
}

async fn members_list_answer(
    state: &AppState,
    org_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    member_context(&client, state, headers, &Method::GET, org_id).await?;
    let rows = fr_db::ee::org_members(&client, org_id).await?;
    let items = rows
        .iter()
        .map(|(member, user)| member_shape(member, user))
        .collect();
    drop(client);
    Ok(list_of(uri, query, items, None))
}

async fn member_add(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    created(member_add_answer(&state, &org_id, &headers, &body).await)
}

async fn member_add_answer(
    state: &AppState,
    org_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let ee = enabled(state)?;
    let client = database(state).await?;
    organization_write_gate(&client, ee, org_id, &Method::POST).await?;
    let context = admin_context(&client, state, headers, &Method::POST, org_id).await?;
    let parsed = parse_member_add(&read_json(body)?)?;
    if parsed.role == "owner" {
        require_owner(&context.role)?;
    }
    let Some(user) = fr_db::ee::user_by_email(&client, &parsed.email).await? else {
        return Err(V2Error::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            format!(
                "No account uses {}. People join through single sign-on or SCIM, or invite them \
                 to a project first.",
                parsed.email
            ),
        )
        .with_param("email"));
    };
    if let Some(existing) = fr_db::ee::member_row(&client, org_id, &user.id).await?
        && existing.active
    {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_already_exists",
            format!("{} is already a member.", user.email),
        )
        .with_param("email"));
    }
    let now = request_now(state);
    fr_db::ee::upsert_member(&client, org_id, &user.id, &parsed.role, now).await?;
    fr_db::ee::reconcile_member(&client, org_id, &user.id).await?;
    audit(
        &client,
        now,
        org_id,
        &context.user.id,
        "member_added",
        "user",
        Some(&user.id),
        json!({ "email": user.email, "role": parsed.role }),
    )
    .await?;
    let (member, user) = fr_db::ee::find_member(&client, org_id, &user.id)
        .await?
        .ok_or_else(|| V2Error::internal("the member inserted a moment ago is gone"))?;
    let body = member_shape(&member, &user);
    drop(client);
    Ok(body)
}

async fn member_set_role(
    State(state): State<AppState>,
    Path((org_id, user_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    ok(member_set_role_answer(&state, &org_id, &user_id, &headers, &body).await)
}

async fn member_set_role_answer(
    state: &AppState,
    org_id: &str,
    user_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let ee = enabled(state)?;
    let client = database(state).await?;
    organization_write_gate(&client, ee, org_id, &Method::POST).await?;
    let context = admin_context(&client, state, headers, &Method::POST, org_id).await?;
    let parsed = parse_member_role(&read_json(body)?)?;
    let (target, target_user) = fr_db::ee::find_member(&client, org_id, user_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Member not found.",
            )
        })?;
    // Owners are made and unmade by owners only.
    if parsed.role == "owner" || target.role == "owner" {
        require_owner(&context.role)?;
    }
    if target.role == "owner"
        && parsed.role != "owner"
        && fr_db::ee::owner_ids(&client, org_id).await?.len() <= 1
    {
        return Err(V2Error::param(
            "An organization needs at least one owner. Make someone else an owner first.",
            "role",
        ));
    }
    fr_db::ee::set_member_role(&client, org_id, &target_user.id, &parsed.role).await?;
    fr_db::ee::reconcile_member(&client, org_id, &target_user.id).await?;
    audit(
        &client,
        request_now(state),
        org_id,
        &context.user.id,
        "member_role_changed",
        "user",
        Some(&target_user.id),
        json!({
            "email": target_user.email,
            "from": target.role,
            "to": parsed.role,
        }),
    )
    .await?;
    let (member, user) = fr_db::ee::find_member(&client, org_id, &target_user.id)
        .await?
        .ok_or_else(|| V2Error::internal("the member updated a moment ago is gone"))?;
    let body = member_shape(&member, &user);
    drop(client);
    Ok(body)
}

async fn member_remove(
    State(state): State<AppState>,
    Path((org_id, user_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    ok(member_remove_answer(&state, &org_id, &user_id, &headers).await)
}

async fn member_remove_answer(
    state: &AppState,
    org_id: &str,
    user_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let context = member_context(&client, state, headers, &Method::DELETE, org_id).await?;
    let (target, target_user) = fr_db::ee::find_member(&client, org_id, user_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Member not found.",
            )
        })?;
    if target_user.id != context.user.id {
        require_org_admin(&context.role)?;
    }
    if target.role == "owner" {
        if target_user.id != context.user.id {
            require_owner(&context.role)?;
        }
        if fr_db::ee::owner_ids(&client, org_id).await?.len() <= 1 {
            return Err(V2Error::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_entity_error",
                "An organization needs at least one owner.",
            ));
        }
    }
    // Leaving ends access to every organization project, hand-added memberships included. The
    // memberships go first, so a request of theirs running meanwhile cannot add them back.
    fr_db::ee::remove_from_org_projects(&client, org_id, &target_user.id).await?;
    fr_db::ee::delete_member(&client, org_id, &target_user.id).await?;
    audit(
        &client,
        request_now(state),
        org_id,
        &context.user.id,
        "member_removed",
        "user",
        Some(&target_user.id),
        json!({ "email": target_user.email }),
    )
    .await?;
    let body = json!({
        "object": "organization_member",
        "user_id": target_user.id,
        "deleted_at": request_now(state).timestamp_millis(),
    });
    drop(client);
    Ok(body)
}

// ---- Organization projects --------------------------------------------------------------------

async fn projects_list(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    ok(projects_list_answer(&state, &org_id, &headers, &query, &uri).await)
}

async fn projects_list_answer(
    state: &AppState,
    org_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let context = member_context(&client, state, headers, &Method::GET, org_id).await?;
    let rows = fr_db::ee::org_projects(&client, org_id).await?;
    let ids: Vec<String> = rows.iter().map(|row| row.project_id.clone()).collect();
    let counts = fr_db::ee::project_member_counts(&client, &ids).await?;
    let mine = fr_db::ee::memberships_for_user(&client, &context.user.id).await?;
    let items = rows
        .iter()
        .map(|row| {
            json!({
                "object": "organization_project",
                "id": row.project_id,
                "name": row.name,
                "region": row.region,
                "region_name": ee::region_name(&row.region),
                "member_count": counts.get(&row.project_id).copied().unwrap_or(0),
                "your_role": mine.get(&row.project_id),
                "added_at": row.added_at.timestamp_millis(),
            })
        })
        .collect();
    drop(client);
    Ok(list_of(uri, query, items, None))
}

async fn project_move_in(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    created(project_move_in_answer(&state, &org_id, &headers, &body).await)
}

async fn project_move_in_answer(
    state: &AppState,
    org_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let ee = enabled(state)?;
    let client = database(state).await?;
    organization_write_gate(&client, ee, org_id, &Method::POST).await?;
    let context = admin_context(&client, state, headers, &Method::POST, org_id).await?;
    let parsed = parse_project_move(&read_json(body)?)?;
    let role =
        fr_db::metrics::membership_role(&client, &context.user.id, &parsed.project_id).await?;
    let Some(role) = role else {
        return Err(V2Error::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            "Project not found.",
        )
        .with_param("project_id"));
    };
    if role != "admin" {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Only an admin of the project can move it into an organization.",
        ));
    }
    match fr_db::ee::org_of_project(&client, &parsed.project_id).await? {
        Some(owner) if owner == org_id => {
            return Err(V2Error::new(
                StatusCode::CONFLICT,
                "resource_already_exists",
                "The project is already in this organization.",
            )
            .with_param("project_id"));
        }
        Some(_) => {
            return Err(V2Error::new(
                StatusCode::CONFLICT,
                "resource_already_exists",
                "The project belongs to another organization. Move it out there first.",
            )
            .with_param("project_id"));
        }
        None => {}
    }
    let now = request_now(state);
    let current = ee.regions.current.clone();
    fr_db::ee::add_org_project(&client, org_id, &parsed.project_id, &current, now).await?;
    // Everyone who already works on the project becomes an organization member, so seats and
    // access reviews see them.
    for (_role, user_id, _user) in fr_db::ee::project_members(&client, &parsed.project_id).await? {
        fr_db::ee::insert_member_if_missing(
            &client,
            org_id,
            &user_id,
            "member",
            "project",
            Some(now),
        )
        .await?;
    }
    fr_db::ee::reconcile_org(&client, org_id).await?;
    let name = fr_db::ee::project_name(&client, &parsed.project_id)
        .await?
        .unwrap_or_default();
    audit(
        &client,
        now,
        org_id,
        &context.user.id,
        "project_added",
        "project",
        Some(&parsed.project_id),
        json!({ "name": &name }),
    )
    .await?;
    let body = json!({
        "object": "organization_project",
        "id": parsed.project_id,
        "name": name,
        "region": current,
    });
    drop(client);
    Ok(body)
}

async fn project_move_out(
    State(state): State<AppState>,
    Path((org_id, project_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    ok(project_move_out_answer(&state, &org_id, &project_id, &headers).await)
}

async fn project_move_out_answer(
    state: &AppState,
    org_id: &str,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let context = admin_context(&client, state, headers, &Method::DELETE, org_id).await?;
    let project = fr_db::ee::org_project(&client, org_id, project_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Project not found.",
            )
        })?;
    fr_db::ee::remove_org_project(&client, &project.project_id).await?;
    // Memberships stay; custom roles of this organization no longer apply, so they become Viewer.
    fr_db::ee::demote_roles(&client, std::slice::from_ref(&project.project_id), None).await?;
    audit(
        &client,
        request_now(state),
        org_id,
        &context.user.id,
        "project_removed",
        "project",
        Some(&project.project_id),
        json!({}),
    )
    .await?;
    let body = json!({
        "object": "organization_project",
        "id": project.project_id,
        "deleted_at": request_now(state).timestamp_millis(),
    });
    drop(client);
    Ok(body)
}

async fn project_set_region(
    State(state): State<AppState>,
    Path((org_id, project_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    ok(project_set_region_answer(&state, &org_id, &project_id, &headers, &body).await)
}

async fn project_set_region_answer(
    state: &AppState,
    org_id: &str,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let ee = enabled(state)?;
    let client = database(state).await?;
    organization_write_gate(&client, ee, org_id, &Method::POST).await?;
    let context = admin_context(&client, state, headers, &Method::POST, org_id).await?;
    let project = fr_db::ee::org_project(&client, org_id, project_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Project not found.",
            )
        })?;
    ee::need_feature(ee, "data_location", &context.features)?;
    let parsed = parse_region_set(&read_json(body)?)?;
    if parsed.region == project.region {
        let body = json!({
            "object": "organization_project",
            "id": project.project_id,
            "region": project.region,
        });
        drop(client);
        return Ok(body);
    }
    if !ee::selectable_regions(ee)
        .iter()
        .any(|r| r == &parsed.region)
    {
        let there = ee.regions.regions.get(&parsed.region);
        let message = match there {
            Some(there) => format!(
                "A project's data stays in the region where it was created. Create projects for \
                 the {} region at {}, or ask FullRevenue support (GitHub issues) to move \
                 this one.",
                ee::region_name(&parsed.region),
                there.app
            ),
            None => format!(
                "The {} region is not available yet.",
                ee::region_name(&parsed.region)
            ),
        };
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            message,
        )
        .with_param("region"));
    }
    fr_db::ee::set_org_project_region(&client, &project.project_id, &parsed.region).await?;
    audit(
        &client,
        request_now(state),
        org_id,
        &context.user.id,
        "project_region_changed",
        "project",
        Some(&project.project_id),
        json!({ "from": &project.region, "to": &parsed.region }),
    )
    .await?;
    let body = json!({
        "object": "organization_project",
        "id": project.project_id,
        "region": &parsed.region,
    });
    drop(client);
    Ok(body)
}

async fn project_members_list(
    State(state): State<AppState>,
    Path((org_id, project_id)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    ok(project_members_list_answer(&state, &org_id, &project_id, &headers, &query, &uri).await)
}

async fn project_members_list_answer(
    state: &AppState,
    org_id: &str,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    member_context(&client, state, headers, &Method::GET, org_id).await?;
    let project = fr_db::ee::org_project(&client, org_id, project_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Project not found.",
            )
        })?;
    let names = role_names(&client, org_id).await?;
    let sources = fr_db::ee::project_membership_sources(&client, &project.project_id).await?;
    let rows = fr_db::ee::project_members(&client, &project.project_id).await?;
    let items = rows
        .iter()
        .map(|(role, _, user)| {
            project_member_shape(
                role,
                user,
                &role_name(&names, role),
                sources
                    .get(&user.id)
                    .map(String::as_str)
                    .unwrap_or("manual"),
            )
        })
        .collect();
    drop(client);
    Ok(list_of(uri, query, items, None))
}

async fn project_member_set_role(
    State(state): State<AppState>,
    Path((org_id, project_id, user_id)): Path<(String, String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    ok(
        project_member_set_role_answer(&state, &org_id, &project_id, &user_id, &headers, &body)
            .await,
    )
}

async fn project_member_set_role_answer(
    state: &AppState,
    org_id: &str,
    project_id: &str,
    user_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let ee = enabled(state)?;
    let client = database(state).await?;
    organization_write_gate(&client, ee, org_id, &Method::POST).await?;
    let context = member_context(&client, state, headers, &Method::POST, org_id).await?;
    let project = fr_db::ee::org_project(&client, org_id, project_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Project not found.",
            )
        })?;
    if !is_org_admin(&context.role) {
        let mine =
            fr_db::metrics::membership_role(&client, &context.user.id, &project.project_id).await?;
        if mine.as_deref() != Some("admin") {
            return Err(V2Error::new(
                StatusCode::FORBIDDEN,
                "authorization_error",
                "Only organization admins and project admins can change roles.",
            ));
        }
    }
    let parsed = parse_project_member_role(&read_json(body)?)?;
    if !fr_ee::access::is_builtin(&parsed.role) {
        ee::need_feature(enabled(state)?, "custom_roles", &context.features)?;
        let role = fr_db::ee::custom_role(&client, org_id, &parsed.role).await?;
        let applies = role.as_ref().is_some_and(|role| {
            role.project_id
                .as_deref()
                .is_none_or(|id| id == project.project_id)
        });
        if !applies {
            return Err(V2Error::param("Unknown role for this project.", "role"));
        }
    }
    let current = fr_db::metrics::membership_role(&client, user_id, &project.project_id).await?;
    let Some(current) = current else {
        return Err(V2Error::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            "Collaborator not found. Invite them to the project first.",
        ));
    };
    if current == "admin" && parsed.role != "admin" {
        if fr_db::ee::project_admin_ids(&client, &project.project_id)
            .await?
            .len()
            <= 1
        {
            return Err(V2Error::param(
                "A project needs at least one admin. Make someone else an admin first.",
                "role",
            ));
        }
        if fr_db::ee::project_owner(&client, &project.project_id)
            .await?
            .as_deref()
            == Some(user_id)
        {
            return Err(V2Error::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "unprocessable_entity_error",
                "The project owner must stay an Admin.",
            )
            .with_param("role"));
        }
    }
    set_project_role(&client, &project.project_id, user_id, &parsed.role).await?;
    fr_db::ee::delete_membership_source(&client, user_id, &project.project_id).await?;
    audit(
        &client,
        request_now(state),
        org_id,
        &context.user.id,
        "project_role_changed",
        "user",
        Some(user_id),
        json!({ "project_id": &project.project_id, "from": &current, "to": &parsed.role }),
    )
    .await?;
    let names = role_names(&client, org_id).await?;
    let body = json!({
        "object": "project_member",
        "user_id": user_id,
        "project_id": project.project_id,
        "role": parsed.role,
        "role_name": role_name(&names, &parsed.role),
    });
    drop(client);
    Ok(body)
}

async fn set_project_role(
    client: &fr_db::Client,
    project_id: &str,
    user_id: &str,
    role: &str,
) -> Result<(), V2Error> {
    client
        .execute(
            "update memberships set role = $3 where user_id = $1 and project_id = $2",
            &[&user_id, &project_id, &role],
        )
        .await
        .map_err(fr_db::models::QueryError::from)?;
    Ok(())
}

/// Built-in role names, then the organization's custom role names; an unknown role id reads as
/// "No access (role removed)".
pub(crate) async fn role_names(
    client: &fr_db::Client,
    org_id: &str,
) -> Result<BTreeMap<String, String>, V2Error> {
    let mut names = BTreeMap::from([
        ("admin".to_owned(), "Admin".to_owned()),
        ("developer".to_owned(), "Developer".to_owned()),
        ("viewer".to_owned(), "Viewer".to_owned()),
    ]);
    for role in fr_db::ee::custom_roles(client, org_id).await? {
        names.insert(role.id, role.name);
    }
    Ok(names)
}

pub(crate) fn role_name(names: &BTreeMap<String, String>, role: &str) -> String {
    names
        .get(role)
        .cloned()
        .unwrap_or_else(|| "No access (role removed)".to_owned())
}

/// `GET /{org_id}/overview`: the organization shape plus the SSO and SCIM counts the dashboard
/// shows (the token routes themselves live in the SCIM block).
async fn organization_overview(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    ok(organization_overview_answer(&state, &org_id, &headers).await)
}

async fn organization_overview_answer(
    state: &AppState,
    org_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let ee = enabled(state)?;
    let client = database(state).await?;
    let context = member_context(&client, state, headers, &Method::GET, org_id).await?;
    let mut body = org_shape(&client, ee, &context.org, &context.role, &context.features).await?;
    let (connections, enabled_connections) =
        fr_db::ee::sso_connection_counts(&client, org_id).await?;
    let domains = fr_db::ee::verified_domains(&client, org_id).await?;
    let tokens = fr_db::ee::active_scim_token_count(&client, org_id).await?;
    body["object"] = json!("organization_overview");
    body["sso"] = json!({
        "connections": connections,
        "enabled": enabled_connections,
        "verified_domains": domains,
    });
    body["scim"] = json!({ "active_tokens": tokens });
    drop(client);
    Ok(body)
}

// ---- Custom roles -----------------------------------------------------------------------------

async fn scopes_list(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    ok(scopes_list_answer(&state, &org_id, &headers).await)
}

async fn scopes_list_answer(
    state: &AppState,
    org_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    member_context(&client, state, headers, &Method::GET, org_id).await?;
    let groups: Vec<Value> = fr_ee::access::SCOPE_GROUPS
        .iter()
        .map(|group| {
            json!({
                "group": group.group,
                "scopes": group.scopes.iter().map(|scope| json!({
                    "scope": scope.scope,
                    "label": scope.label,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    drop(client);
    Ok(json!({ "object": "scope_catalogue", "groups": groups }))
}

async fn roles_list(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    ok(roles_list_answer(&state, &org_id, &headers, &query, &uri).await)
}

async fn roles_list_answer(
    state: &AppState,
    org_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let context = member_context(&client, state, headers, &Method::GET, org_id).await?;
    ee::need_feature(enabled(state)?, "custom_roles", &context.features)?;
    let rows = fr_db::ee::custom_roles(&client, org_id).await?;
    let ids: Vec<String> = rows.iter().map(|row| row.id.clone()).collect();
    let use_counts = fr_db::ee::role_use(&client, &ids).await?;
    let items = rows
        .iter()
        .map(|row| role_shape(row, use_counts.get(&row.id).copied().unwrap_or(0)))
        .collect();
    drop(client);
    Ok(list_of(uri, query, items, None))
}

async fn role_create(
    State(state): State<AppState>,
    Path(org_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    created(role_create_answer(&state, &org_id, &headers, &body).await)
}

async fn role_create_answer(
    state: &AppState,
    org_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let ee = enabled(state)?;
    let client = database(state).await?;
    organization_write_gate(&client, ee, org_id, &Method::POST).await?;
    let context = admin_context(&client, state, headers, &Method::POST, org_id).await?;
    ee::need_feature(enabled(state)?, "custom_roles", &context.features)?;
    let parsed = parse_role_body(&read_json(body)?)?;
    check_role_project(
        &client,
        org_id,
        parsed.project_id.as_ref().and_then(|id| id.as_deref()),
    )
    .await?;
    let scopes = check_scopes(&parsed.scopes)?;
    if fr_db::ee::role_id_by_name(&client, org_id, &parsed.name)
        .await?
        .is_some()
    {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_already_exists",
            format!("A role named {} already exists.", parsed.name),
        )
        .with_param("name"));
    }
    let now = request_now(state);
    let id = fr_core::ids::new_id("role_", 12, &crate::apps::random_bytes()?);
    let role = fr_db::ee::insert_custom_role(
        &client,
        &fr_db::ee::NewCustomRole {
            id: &id,
            org_id,
            project_id: parsed.project_id.as_ref().and_then(|id| id.as_deref()),
            name: &parsed.name,
            description: parsed
                .description
                .as_ref()
                .and_then(|description| description.as_deref()),
            scopes: &scopes,
            now,
        },
    )
    .await?;
    audit(
        &client,
        now,
        org_id,
        &context.user.id,
        "role_created",
        "custom_role",
        Some(&role.id),
        json!({ "name": role.name, "scopes": role.scopes }),
    )
    .await?;
    let body = role_shape(&role, 0);
    drop(client);
    Ok(body)
}

async fn role_show(
    State(state): State<AppState>,
    Path((org_id, role_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    ok(role_show_answer(&state, &org_id, &role_id, &headers).await)
}

async fn role_show_answer(
    state: &AppState,
    org_id: &str,
    role_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let context = member_context(&client, state, headers, &Method::GET, org_id).await?;
    ee::need_feature(enabled(state)?, "custom_roles", &context.features)?;
    let role = fr_db::ee::custom_role(&client, org_id, role_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(StatusCode::NOT_FOUND, "resource_missing", "Role not found.")
        })?;
    let use_counts = fr_db::ee::role_use(&client, std::slice::from_ref(&role.id)).await?;
    let body = role_shape(&role, use_counts.get(&role.id).copied().unwrap_or(0));
    drop(client);
    Ok(body)
}

async fn role_update(
    State(state): State<AppState>,
    Path((org_id, role_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    ok(role_update_answer(&state, &org_id, &role_id, &headers, &body).await)
}

async fn role_update_answer(
    state: &AppState,
    org_id: &str,
    role_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let ee = enabled(state)?;
    let client = database(state).await?;
    organization_write_gate(&client, ee, org_id, &Method::POST).await?;
    let context = admin_context(&client, state, headers, &Method::POST, org_id).await?;
    ee::need_feature(enabled(state)?, "custom_roles", &context.features)?;
    let role = fr_db::ee::custom_role(&client, org_id, role_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(StatusCode::NOT_FOUND, "resource_missing", "Role not found.")
        })?;
    let parsed = parse_role_update(&read_json(body)?)?;
    let mut update = fr_db::ee::CustomRoleUpdate::default();
    if let Some(name) = &parsed.name
        && name != &role.name
    {
        if fr_db::ee::role_id_by_name(&client, org_id, name)
            .await?
            .is_some()
        {
            return Err(V2Error::new(
                StatusCode::CONFLICT,
                "resource_already_exists",
                format!("A role named {name} already exists."),
            )
            .with_param("name"));
        }
        update.name = Some(name.clone());
    }
    if let Some(description) = &parsed.description {
        update.description = Some(description.clone());
    }
    if let Some(scopes) = &parsed.scopes {
        update.scopes = Some(check_scopes(scopes)?);
    }
    if let Some(project_id) = &parsed.project_id
        && project_id != &role.project_id
    {
        // Narrowing a role to one project would leave members elsewhere with a role that no longer
        // applies.
        let used = fr_db::ee::role_use(&client, std::slice::from_ref(&role.id))
            .await?
            .get(&role.id)
            .copied()
            .unwrap_or(0);
        if used > 0 {
            return Err(V2Error::param(
                "A role in use cannot change its project. Create a new role instead.",
                "project_id",
            ));
        }
        check_role_project(&client, org_id, project_id.as_deref()).await?;
        update.project_id = Some(project_id.clone());
    }
    let role = fr_db::ee::update_custom_role(&client, org_id, role_id, &update, request_now(state))
        .await?;
    audit(
        &client,
        request_now(state),
        org_id,
        &context.user.id,
        "role_updated",
        "custom_role",
        Some(&role.id),
        json!({ "name": role.name, "scopes": role.scopes }),
    )
    .await?;
    let use_counts = fr_db::ee::role_use(&client, std::slice::from_ref(&role.id)).await?;
    let body = role_shape(&role, use_counts.get(&role.id).copied().unwrap_or(0));
    drop(client);
    Ok(body)
}

async fn role_delete(
    State(state): State<AppState>,
    Path((org_id, role_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    ok(role_delete_answer(&state, &org_id, &role_id, &headers).await)
}

async fn role_delete_answer(
    state: &AppState,
    org_id: &str,
    role_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    // Deleting a role stays possible after a downgrade (its members become Viewers).
    let context = admin_context(&client, state, headers, &Method::DELETE, org_id).await?;
    let role = fr_db::ee::custom_role(&client, org_id, role_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(StatusCode::NOT_FOUND, "resource_missing", "Role not found.")
        })?;
    let projects: Vec<String> = fr_db::ee::org_projects(&client, org_id)
        .await?
        .iter()
        .map(|project| project.project_id.clone())
        .collect();
    fr_db::ee::demote_roles(&client, &projects, Some(std::slice::from_ref(&role.id))).await?;
    fr_db::ee::delete_role_mappings_for(&client, org_id, &role.id).await?;
    fr_db::ee::delete_custom_role(&client, org_id, &role.id).await?;
    fr_db::ee::reconcile_org(&client, org_id).await?;
    audit(
        &client,
        request_now(state),
        org_id,
        &context.user.id,
        "role_deleted",
        "custom_role",
        Some(&role.id),
        json!({ "name": role.name }),
    )
    .await?;
    let body = json!({
        "object": "custom_role",
        "id": role.id,
        "deleted_at": request_now(state).timestamp_millis(),
    });
    drop(client);
    Ok(body)
}

/// `checkRoleProject`: a project id must be one of this organization's (otherwise a 400 with the
/// `project_id` parameter, never the 404 of a probe).
async fn check_role_project(
    client: &fr_db::Client,
    org_id: &str,
    project_id: Option<&str>,
) -> Result<(), V2Error> {
    let Some(project_id) = project_id.filter(|id| !id.is_empty()) else {
        return Ok(());
    };
    if fr_db::ee::org_project(client, org_id, project_id)
        .await?
        .is_none()
    {
        return Err(V2Error::param(
            "project_id must be a project of this organization.",
            "project_id",
        ));
    }
    Ok(())
}

/// `checkScopes`: rejects unknown and admin-only scopes, then deduplicates and sorts.
fn check_scopes(scopes: &[String]) -> Result<Vec<String>, V2Error> {
    let bad = fr_ee::access::rejected_scopes(scopes);
    if !bad.is_empty() {
        return Err(V2Error::param(
            format!("Unknown or admin-only scope(s): {}.", bad.join(", ")),
            "scopes",
        ));
    }
    Ok(fr_ee::access::normalize_scopes(scopes))
}

// ---- Validation -------------------------------------------------------------------------------

fn object(body: &Value) -> Result<&Map<String, Value>, V2Error> {
    body.as_object()
        .ok_or_else(|| zod_issue("", format!("Expected object, received {}", zod_type(body))))
}

/// `z.string().trim().min(1, "must not be empty").max(100)`.
fn parse_name(value: &Value, path: &str) -> Result<String, V2Error> {
    let Value::String(text) = value else {
        return Err(type_error(value, "string", path));
    };
    let text = text.trim().to_owned();
    if utf16_len(&text) < 1 {
        return Err(zod_issue(path, "must not be empty"));
    }
    if utf16_len(&text) > NAME_MAX {
        return Err(zod_issue(
            path,
            format!("String must contain at most {NAME_MAX} character(s)"),
        ));
    }
    Ok(text)
}

/// `z.string().min(1).max(100)`: no trim, like the TypeScript's `ProjectMove` and member role.
fn parse_untrimmed_string(
    object: &Map<String, Value>,
    key: &str,
    max: usize,
) -> Result<String, V2Error> {
    let Some(value) = object.get(key) else {
        return Err(zod_issue(key, "Required"));
    };
    let Value::String(text) = value else {
        return Err(type_error(value, "string", key));
    };
    if utf16_len(text) < 1 {
        return Err(zod_issue(
            key,
            "String must contain at least 1 character(s)",
        ));
    }
    if utf16_len(text) > max {
        return Err(zod_issue(
            key,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(text.clone())
}

struct OrgCreate {
    name: String,
    region: Option<String>,
}

fn parse_org_create(body: &Value) -> Result<OrgCreate, V2Error> {
    let object = object(body)?;
    let Some(name) = object.get("name") else {
        return Err(zod_issue("name", "Required"));
    };
    let name = parse_name(name, "name")?;
    let region = enum_member(object, "region", "", REGIONS)?;
    Ok(OrgCreate { name, region })
}

#[derive(Default)]
struct OrgUpdate {
    name: Option<String>,
    region: Option<String>,
    audit_retention_days: Option<Option<i32>>,
    sso_enforced: Option<bool>,
    seats: Option<Option<i32>>,
    billing_email: Option<Option<String>>,
}

fn parse_org_update(body: &Value) -> Result<OrgUpdate, V2Error> {
    let object = object(body)?;
    let mut update = OrgUpdate::default();
    if let Some(name) = object.get("name") {
        update.name = Some(parse_name(name, "name")?);
    }
    update.region = enum_member(object, "region", "", REGIONS)?;
    update.audit_retention_days = nullable_int(
        object,
        "audit_retention_days",
        RETENTION_MIN_DAYS,
        RETENTION_MAX_DAYS,
        Some("must be at least 30"),
        Some("must be at most 3650"),
    )?;
    if let Some(value) = object.get("sso_enforced") {
        match value {
            Value::Bool(enforced) => update.sso_enforced = Some(*enforced),
            other => return Err(type_error(other, "boolean", "sso_enforced")),
        }
    }
    update.seats = nullable_int(object, "seats", 1, 100_000, None, None)?;
    update.billing_email = nullable_email(object, "billing_email")?;
    Ok(update)
}

/// `z.number().int().min(…).max(…).nullable().optional()`.
fn nullable_int(
    object: &Map<String, Value>,
    key: &str,
    min: i32,
    max: i32,
    min_message: Option<&str>,
    max_message: Option<&str>,
) -> Result<Option<Option<i32>>, V2Error> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(Some(None));
    }
    let Some(number) = value.as_f64() else {
        return Err(type_error(value, "number", key));
    };
    if !number.is_finite() || number.fract() != 0.0 {
        return Err(zod_issue(key, "Expected integer, received float"));
    }
    if number < min as f64 {
        return Err(zod_issue(
            key,
            min_message
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Number must be greater than or equal to {min}")),
        ));
    }
    if number > max as f64 {
        return Err(zod_issue(
            key,
            max_message
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Number must be less than or equal to {max}")),
        ));
    }
    Ok(Some(Some(number as i32)))
}

/// `z.string().trim().email(…).max(320).nullable().optional()`.
fn nullable_email(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<Option<String>>, V2Error> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(Some(None));
    }
    let Value::String(text) = value else {
        return Err(type_error(value, "string", key));
    };
    let text = text.trim().to_owned();
    if !crate::web::is_email(&text) {
        return Err(zod_issue(key, "must be a valid email address"));
    }
    if utf16_len(&text) > EMAIL_MAX {
        return Err(zod_issue(
            key,
            format!("String must contain at most {EMAIL_MAX} character(s)"),
        ));
    }
    Ok(Some(Some(text.to_lowercase())))
}

struct MemberAdd {
    email: String,
    role: String,
}

fn parse_member_add(body: &Value) -> Result<MemberAdd, V2Error> {
    let object = object(body)?;
    let Some(email) = object.get("email") else {
        return Err(zod_issue("email", "Required"));
    };
    let Value::String(email) = email else {
        return Err(type_error(email, "string", "email"));
    };
    let email = email.trim().to_owned();
    if !crate::web::is_email(&email) {
        return Err(zod_issue("email", "must be a valid email address"));
    }
    if utf16_len(&email) > EMAIL_MAX {
        return Err(zod_issue(
            "email",
            format!("String must contain at most {EMAIL_MAX} character(s)"),
        ));
    }
    let role = enum_member(object, "role", "", ORG_ROLES)?.unwrap_or_else(|| "member".to_owned());
    Ok(MemberAdd {
        email: email.to_lowercase(),
        role,
    })
}

struct MemberRole {
    role: String,
}

fn parse_member_role(body: &Value) -> Result<MemberRole, V2Error> {
    let object = object(body)?;
    let role =
        enum_member(object, "role", "", ORG_ROLES)?.ok_or_else(|| zod_issue("role", "Required"))?;
    Ok(MemberRole { role })
}

struct ProjectMove {
    project_id: String,
}

fn parse_project_move(body: &Value) -> Result<ProjectMove, V2Error> {
    let object = object(body)?;
    let project_id = parse_untrimmed_string(object, "project_id", 100)?;
    Ok(ProjectMove { project_id })
}

struct RegionSet {
    region: String,
}

fn parse_region_set(body: &Value) -> Result<RegionSet, V2Error> {
    let object = object(body)?;
    let region = enum_member(object, "region", "", REGIONS)?
        .ok_or_else(|| zod_issue("region", "Required"))?;
    Ok(RegionSet { region })
}

struct RoleBody {
    name: String,
    description: Option<Option<String>>,
    scopes: Vec<String>,
    project_id: Option<Option<String>>,
}

fn parse_role_body(body: &Value) -> Result<RoleBody, V2Error> {
    let object = object(body)?;
    let Some(name) = object.get("name") else {
        return Err(zod_issue("name", "Required"));
    };
    let name = parse_name(name, "name")?;
    let description = nullable_description(object)?;
    let scopes = required_scopes(object)?;
    let project_id = nullable_project_id(object)?;
    Ok(RoleBody {
        name,
        description,
        scopes,
        project_id,
    })
}

#[derive(Default)]
struct RoleUpdate {
    name: Option<String>,
    description: Option<Option<String>>,
    scopes: Option<Vec<String>>,
    project_id: Option<Option<String>>,
}

fn parse_role_update(body: &Value) -> Result<RoleUpdate, V2Error> {
    let object = object(body)?;
    let mut update = RoleUpdate::default();
    if let Some(name) = object.get("name") {
        update.name = Some(parse_name(name, "name")?);
    }
    update.description = nullable_description(object)?;
    if object.contains_key("scopes") {
        update.scopes = Some(required_scopes(object)?);
    }
    update.project_id = nullable_project_id(object)?;
    Ok(update)
}

/// `z.string().trim().max(500).nullable().optional()`.
fn nullable_description(object: &Map<String, Value>) -> Result<Option<Option<String>>, V2Error> {
    let Some(value) = object.get("description") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(Some(None));
    }
    let Value::String(text) = value else {
        return Err(type_error(value, "string", "description"));
    };
    let text = text.trim().to_owned();
    if utf16_len(&text) > DESCRIPTION_MAX {
        return Err(zod_issue(
            "description",
            format!("String must contain at most {DESCRIPTION_MAX} character(s)"),
        ));
    }
    Ok(Some(Some(text)))
}

/// `z.array(z.string()).max(200)`.
fn required_scopes(object: &Map<String, Value>) -> Result<Vec<String>, V2Error> {
    let Some(value) = object.get("scopes") else {
        return Err(zod_issue("scopes", "Required"));
    };
    let Value::Array(items) = value else {
        return Err(type_error(value, "array", "scopes"));
    };
    // zod checks the array's length before parsing items.
    if items.len() > SCOPES_MAX {
        return Err(zod_issue(
            "scopes",
            format!("Array must contain at most {SCOPES_MAX} element(s)"),
        ));
    }
    let mut scopes = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Value::String(scope) = item else {
            return Err(type_error(item, "string", &format!("scopes.{index}")));
        };
        scopes.push(scope.clone());
    }
    Ok(scopes)
}

/// `z.string().max(100).nullable().optional()` (no trim, like the TypeScript).
fn nullable_project_id(object: &Map<String, Value>) -> Result<Option<Option<String>>, V2Error> {
    let Some(value) = object.get("project_id") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(Some(None));
    }
    let Value::String(text) = value else {
        return Err(type_error(value, "string", "project_id"));
    };
    if utf16_len(text) > 100 {
        return Err(zod_issue(
            "project_id",
            "String must contain at most 100 character(s)",
        ));
    }
    Ok(Some(Some(text.clone())))
}

struct ProjectMemberRole {
    role: String,
}

/// `z.string().min(1).max(100)` (no trim).
fn parse_project_member_role(body: &Value) -> Result<ProjectMemberRole, V2Error> {
    let object = object(body)?;
    let role = parse_untrimmed_string(object, "role", 100)?;
    Ok(ProjectMemberRole { role })
}

// ---- Unit tests for the validation shapes -----------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(body: Value, parse: fn(&Value) -> Result<(), V2Error>) -> (String, Option<String>) {
        let error = parse(&body).expect_err("invalid body");
        (error.message, error.param)
    }

    fn org_create(body: &Value) -> Result<(), V2Error> {
        parse_org_create(body).map(|_| ())
    }

    fn org_update(body: &Value) -> Result<(), V2Error> {
        parse_org_update(body).map(|_| ())
    }

    fn member_add(body: &Value) -> Result<(), V2Error> {
        parse_member_add(body).map(|_| ())
    }

    fn role_body(body: &Value) -> Result<(), V2Error> {
        parse_role_body(body).map(|_| ())
    }

    #[test]
    fn organization_create_validates_like_zod() {
        assert_eq!(
            issue(json!([]), org_create),
            ("Expected object, received array".into(), None)
        );
        assert_eq!(
            issue(json!({}), org_create),
            ("name: Required".into(), Some("name".into()))
        );
        assert_eq!(
            issue(json!({ "name": "   " }), org_create),
            ("name: must not be empty".into(), Some("name".into()))
        );
        assert_eq!(
            issue(json!({ "name": "x".repeat(101) }), org_create),
            (
                "name: String must contain at most 100 character(s)".into(),
                Some("name".into())
            )
        );
        assert_eq!(
            issue(json!({ "name": "Acme", "region": "apac" }), org_create),
            (
                "region: Invalid enum value. Expected 'us' | 'eu', received 'apac'".into(),
                Some("region".into())
            )
        );
        let parsed =
            parse_org_create(&json!({ "name": "  Acme  ", "region": "eu" })).expect("valid");
        assert_eq!(parsed.name, "Acme");
        assert_eq!(parsed.region.as_deref(), Some("eu"));
    }

    #[test]
    fn organization_update_keeps_null_and_absent_apart() {
        let parsed = parse_org_update(&json!({
            "name": " Acme ",
            "audit_retention_days": null,
            "seats": 25,
            "billing_email": " Billing@Example.com ",
            "sso_enforced": false,
        }))
        .expect("valid");
        assert_eq!(parsed.name.as_deref(), Some("Acme"));
        assert_eq!(parsed.audit_retention_days, Some(None));
        assert_eq!(parsed.seats, Some(Some(25)));
        assert_eq!(
            parsed.billing_email,
            Some(Some("billing@example.com".into()))
        );
        assert_eq!(parsed.sso_enforced, Some(false));
        assert_eq!(parse_org_update(&json!({})).expect("valid").seats, None);

        assert_eq!(
            issue(json!({ "audit_retention_days": 29 }), org_update),
            (
                "audit_retention_days: must be at least 30".into(),
                Some("audit_retention_days".into())
            )
        );
        assert_eq!(
            issue(json!({ "audit_retention_days": 30.5 }), org_update),
            (
                "audit_retention_days: Expected integer, received float".into(),
                Some("audit_retention_days".into())
            )
        );
        assert_eq!(
            issue(json!({ "seats": 0 }), org_update),
            (
                "seats: Number must be greater than or equal to 1".into(),
                Some("seats".into())
            )
        );
        assert_eq!(
            issue(json!({ "seats": 100_001 }), org_update),
            (
                "seats: Number must be less than or equal to 100000".into(),
                Some("seats".into())
            )
        );
        assert_eq!(
            issue(json!({ "billing_email": "nope" }), org_update),
            (
                "billing_email: must be a valid email address".into(),
                Some("billing_email".into())
            )
        );
        assert_eq!(
            issue(json!({ "sso_enforced": "yes" }), org_update),
            (
                "sso_enforced: Expected boolean, received string".into(),
                Some("sso_enforced".into())
            )
        );
    }

    #[test]
    fn member_add_defaults_the_role_and_checks_the_address() {
        let parsed = parse_member_add(&json!({ "email": " Dev@Example.com " })).expect("valid");
        assert_eq!(parsed.email, "dev@example.com");
        assert_eq!(parsed.role, "member");
        assert_eq!(
            issue(json!({}), member_add),
            ("email: Required".into(), Some("email".into()))
        );
        assert_eq!(
            issue(json!({ "email": "nope" }), member_add),
            (
                "email: must be a valid email address".into(),
                Some("email".into())
            )
        );
        assert_eq!(
            issue(
                json!({ "email": "a@b.co", "role": "superuser" }),
                member_add
            ),
            (
                "role: Invalid enum value. Expected 'owner' | 'admin' | 'member', received \
                 'superuser'"
                    .into(),
                Some("role".into())
            )
        );
    }

    #[test]
    fn role_scopes_are_checked_before_the_items_and_then_sorted() {
        assert_eq!(
            issue(json!({ "name": "R" }), role_body),
            ("scopes: Required".into(), Some("scopes".into()))
        );
        assert_eq!(
            issue(json!({ "name": "R", "scopes": "nope" }), role_body),
            (
                "scopes: Expected array, received string".into(),
                Some("scopes".into())
            )
        );
        assert_eq!(
            issue(json!({ "name": "R", "scopes": [1] }), role_body),
            (
                "scopes.0: Expected string, received number".into(),
                Some("scopes.0".into())
            )
        );
        let mut long = vec![Value::from(1)];
        long.extend(std::iter::repeat_n(Value::from("p"), 200));
        assert_eq!(
            issue(json!({ "name": "R", "scopes": long }), role_body),
            (
                "scopes: Array must contain at most 200 element(s)".into(),
                Some("scopes".into())
            )
        );
        let parsed = parse_role_body(&json!({
            "name": " Catalog ",
            "description": " Reads products ",
            "scopes": [
                "project_configuration:products:read",
                "charts_metrics:charts:read",
                "project_configuration:products:read"
            ],
        }))
        .expect("valid");
        assert_eq!(parsed.name, "Catalog");
        assert_eq!(parsed.description, Some(Some("Reads products".into())));
        assert_eq!(
            check_scopes(&parsed.scopes).expect("valid scopes"),
            [
                "charts_metrics:charts:read".to_owned(),
                "project_configuration:products:read".to_owned()
            ]
        );
    }

    #[test]
    fn admin_only_scopes_are_the_parameter_error_of_the_route() {
        let error = check_scopes(&[
            "project_configuration:api_keys:read_write".to_owned(),
            "nope".to_owned(),
        ])
        .expect_err("refused");
        assert_eq!(
            error.message,
            "Unknown or admin-only scope(s): project_configuration:api_keys:read_write, nope."
        );
        assert_eq!(error.param.as_deref(), Some("scopes"));
    }
}
