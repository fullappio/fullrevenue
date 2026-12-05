#![recursion_limit = "512"]

//! Organizations, members, seats, organization projects and custom roles against a real database.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`](organizations_seed.sql)
//! and calls the axum router with `tower::ServiceExt::oneshot`, exactly like the Worker adapter.
//!
//! What it proves, against full-document golden JSON:
//! - `GET /v2/organizations`: the list envelope and every field of `orgShape` (role, region,
//!   selectable regions, seats, member and project counts, features, locked);
//! - `GET /v2/organizations/{id}`: owner, admin and member reads, 404 for another organization, an
//!   inactive member and an outsider, and enforced single sign-on (403 for a password session, 200
//!   for an SSO session, owners keep break-glass);
//! - `POST /v2/organizations` (201, audit row, owner membership), validation and every Cloud plan
//!   gate; `POST /{id}` (name, seats, billing email, region, retention, SSO) and `DELETE /{id}`
//!   (422 while it has projects, owners only);
//! - members: list shape, add (201/404/409), role change (owner rules and the last owner), removal
//!   (project memberships end, a member may leave);
//! - projects: list (member counts and `your_role`), move in (members become organization members,
//!   seats follow, org admins become project admins), move out (custom roles become Viewer), data
//!   location, and project members with built-in and custom role names;
//! - custom roles: the 33-scope catalogue, create (sorted, deduplicated scopes), 409 duplicates,
//!   admin-only and unknown scopes, project ownership, update, delete (members become Viewers) and
//!   the licence/plan gates;
//! - scope enforcement in `v2`: a custom role's scopes are the caller's permissions (products read
//!   yes, customers no, API keys no) and the 403 names "a custom role";
//! - Cloud plan reads: `GET /v2/enterprise` and `orgShape.features/locked/plan` for none, pro,
//!   enterprise and the old "standard" name, plus every locked message.
//!
//! Fixed clock: `2026-09-01T12:00:00Z`.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::{AppState, Edition, EeConfig};
use fr_db::Client;

use fr_db::Executor;
use fr_db::connect;
use fr_test_support::{TestDb as TestDatabase, connect_ready};

const NOW_STR: &str = "2026-09-01T12:00:00Z";
const SEED: &str = include_str!("sqlite/organizations_seed.sql");

const OWNER: Option<&str> = Some("fr_session=sess_org_owner");
const ADMIN: Option<&str> = Some("fr_session=sess_org_admin");
const MEMBER: Option<&str> = Some("fr_session=sess_org_member");
const DEVELOPER: Option<&str> = Some("fr_session=sess_org_dev");
const OUTSIDER: Option<&str> = Some("fr_session=sess_org_outsider");
const INACTIVE: Option<&str> = Some("fr_session=sess_org_inactive");
const ENFORCED: Option<&str> = Some("fr_session=sess_org_enforced");
const ENFORCED_SSO: Option<&str> = Some("fr_session=sess_org_enforced_sso");
const PLAN_NONE: Option<&str> = Some("fr_session=sess_org_plan_none");
const PLAN_PRO: Option<&str> = Some("fr_session=sess_org_plan_pro");
const PLAN_ENTERPRISE: Option<&str> = Some("fr_session=sess_org_plan_ent");
const PLAN_STANDARD: Option<&str> = Some("fr_session=sess_org_plan_standard");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn ms(value: &str) -> i64 {
    ts(value).timestamp_millis()
}

// ---- HTTP helpers ---------------------------------------------------------------------------

async fn call(
    router: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    sec_fetch_site: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(site) = sec_fetch_site {
        request = request.header("sec-fetch-site", site);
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
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("JSON body")
    };
    (status, parsed)
}

async fn get(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    call(router, Method::GET, path, cookie, None, None).await
}

async fn post(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: Value,
) -> (StatusCode, Value) {
    call(router, Method::POST, path, cookie, None, Some(&body)).await
}

async fn post_raw(
    router: &Router,
    path: &str,
    cookie: Option<&str>,
    body: &str,
) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(path)
                .header(http::header::CONTENT_TYPE, "application/json")
                .header(http::header::COOKIE, cookie.unwrap_or(""))
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).expect("JSON body"))
}

async fn delete(router: &Router, path: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    call(router, Method::DELETE, path, cookie, None, None).await
}

/// The v2 error document without a `param`.
fn error_body(kind: &str, message: &str, status: StatusCode) -> Value {
    json!({
        "object": "error",
        "type": kind,
        "message": message,
        "doc_url": format!("https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}", kind.replace('_', "-")),
        "retryable": status.is_server_error(),
    })
}

fn with_param(mut body: Value, param: &str) -> Value {
    body["param"] = json!(param);
    body
}

fn not_found(message: &str) -> Value {
    error_body("resource_missing", message, StatusCode::NOT_FOUND)
}

fn forbidden(message: &str) -> Value {
    error_body("authorization_error", message, StatusCode::FORBIDDEN)
}

fn param_error(message: &str, param: &str) -> Value {
    with_param(
        error_body("parameter_error", message, StatusCode::BAD_REQUEST),
        param,
    )
}

fn locked(feature: &str, plan: &str) -> Value {
    json!({ "feature": feature, "plan": plan })
}

/// The seven enterprise features in `FEATURES` order.
const ALL_FEATURES: [&str; 7] = [
    "organizations",
    "custom_roles",
    "sso",
    "scim",
    "data_location",
    "audit_retention",
    "compliance_exports",
];

fn all_features() -> Vec<Value> {
    ALL_FEATURES.iter().map(|f| json!(f)).collect()
}

fn locked_none() -> Vec<Value> {
    vec![
        locked("organizations", "pro"),
        locked("custom_roles", "pro"),
        locked("sso", "pro"),
        locked("scim", "enterprise"),
        locked("data_location", "enterprise"),
        locked("audit_retention", "enterprise"),
        locked("compliance_exports", "enterprise"),
    ]
}

fn locked_pro() -> Vec<Value> {
    vec![
        locked("scim", "enterprise"),
        locked("data_location", "enterprise"),
        locked("audit_retention", "enterprise"),
        locked("compliance_exports", "enterprise"),
    ]
}

/// `orgShape` for a self-hosted development-mode server.
#[allow(clippy::too_many_arguments)]
fn self_hosted_org(
    id: &str,
    name: &str,
    role: &str,
    retention: Option<i64>,
    sso: bool,
    seats: Option<i64>,
    billing_email: Option<&str>,
    member_count: i64,
    project_count: i64,
    seats_used: i64,
    created: &str,
    updated: &str,
) -> Value {
    json!({
        "object": "organization",
        "id": id,
        "name": name,
        "your_role": role,
        "region": "us",
        "region_name": "United States",
        "selectable_regions": ["us", "eu"],
        "region_enforced": false,
        "cloud": false,
        "audit_retention_days": retention,
        "sso_enforced": sso,
        "seats": { "purchased": seats, "used": seats_used },
        "billing_email": billing_email,
        "member_count": member_count,
        "project_count": project_count,
        "features": all_features(),
        "locked": [],
        "created_at": ms(created),
        "updated_at": ms(updated),
    })
}

/// `orgShape` on FullRevenue Cloud, where the plan decides the features.
#[allow(clippy::too_many_arguments)]
fn cloud_org(
    id: &str,
    name: &str,
    role: &str,
    seats_used: i64,
    features: &[&str],
    plan: &str,
    locked: Vec<Value>,
    created: &str,
) -> Value {
    json!({
        "object": "organization",
        "id": id,
        "name": name,
        "your_role": role,
        "region": "us",
        "region_name": "United States",
        "selectable_regions": ["us"],
        "region_enforced": false,
        "cloud": true,
        "audit_retention_days": null,
        "sso_enforced": false,
        "seats": { "purchased": null, "used": seats_used },
        "billing_email": null,
        "member_count": 1,
        "project_count": 0,
        "features": features,
        "plan": plan,
        "locked": locked,
        "created_at": ms(created),
        "updated_at": ms(created),
    })
}

#[allow(clippy::too_many_arguments)]
fn member_doc(
    user_id: &str,
    email: &str,
    name: &str,
    role: &str,
    source: &str,
    active: bool,
    password_sign_in: bool,
    created: &str,
) -> Value {
    json!({
        "object": "organization_member",
        "user_id": user_id,
        "email": email,
        "name": name,
        "role": role,
        "source": source,
        "active": active,
        "sso_groups": [],
        "last_sso_at": null,
        "password_sign_in": password_sign_in,
        "created_at": ms(created),
    })
}

async fn count(client: &Client, sql: &str, params: &[&dyn fr_db::Param]) -> i64 {
    client.query_one(sql, params).await.expect("count").get(0)
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn organizations_roles_and_plan_gates_match_the_typescript() {
    let database = TestDatabase::start_enterprise(SEED).await;
    let url = database.url();

    let client = connect_ready(&url).await;
    drop(client);

    let now = ts(NOW_STR);
    let state = AppState::new(Some(url.clone()), move || now)
        .with_enterprise(Some(EeConfig::development()));
    let app = fr_api::router_with_state(state);

    // ---- Auth ---------------------------------------------------------------------------------

    let (status, body) = get(&app, "/v2/organizations", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body,
        error_body(
            "authentication_error",
            "Not signed in.",
            StatusCode::UNAUTHORIZED
        )
    );
    let (status, _) = get(
        &app,
        "/v2/organizations",
        Some("fr_session=sess_org_expired"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = call(
        &app,
        Method::POST,
        "/v2/organizations",
        OWNER,
        Some("same-site"),
        Some(&json!({ "name": "Cross site" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden("Dashboard requests must come from the dashboard.")
    );

    // ---- The organization list ----------------------------------------------------------------

    let (status, body) = get(&app, "/v2/organizations", OWNER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], "list");
    assert_eq!(body["url"], "/v2/organizations");
    assert_eq!(body["next_page"], Value::Null);
    let items = body["items"].as_array().expect("items");
    let ids: Vec<&str> = items
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["org_acme", "org_empty", "org_enforced"]);
    assert_eq!(
        items[0],
        self_hosted_org(
            "org_acme",
            "Acme Inc.",
            "owner",
            Some(90),
            false,
            Some(25),
            Some("billing@example.com"),
            4,
            2,
            5,
            "2026-01-01T00:00:00Z",
            "2026-01-02T00:00:00Z",
        )
    );
    assert_eq!(
        items[1],
        self_hosted_org(
            "org_empty",
            "Empty",
            "owner",
            None,
            false,
            None,
            None,
            1,
            0,
            1,
            "2026-01-03T00:00:00Z",
            "2026-01-03T00:00:00Z",
        )
    );

    // ---- One organization, by role ------------------------------------------------------------

    let (status, body) = get(&app, "/v2/organizations/org_acme", ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["your_role"], "admin");
    let (status, body) = get(&app, "/v2/organizations/org_acme", MEMBER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["your_role"], "member");
    let (status, body) = get(&app, "/v2/organizations/org_acme", OUTSIDER).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, not_found("Organization not found."));
    let (status, body) = get(&app, "/v2/organizations/org_acme", INACTIVE).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, not_found("Organization not found."));
    let (status, body) = get(&app, "/v2/organizations/org_other", OWNER).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, not_found("Organization not found."));

    // Enforced single sign-on: a password session is refused, an SSO session is not, and the owner
    // keeps break-glass.
    let (status, body) = get(&app, "/v2/organizations/org_enforced", ENFORCED).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden("This organization requires single sign-on. Sign out, then sign in with SSO.")
    );
    let (status, _) = get(&app, "/v2/organizations/org_enforced", ENFORCED_SSO).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = get(&app, "/v2/organizations/org_enforced", OWNER).await;
    assert_eq!(status, StatusCode::OK);

    // ---- The overview the dashboard opens the organization with -------------------------------

    let (status, body) = get(&app, "/v2/organizations/org_acme/overview", MEMBER).await;
    assert_eq!(status, StatusCode::OK);
    let mut expected = self_hosted_org(
        "org_acme",
        "Acme Inc.",
        "member",
        Some(90),
        false,
        Some(25),
        Some("billing@example.com"),
        4,
        2,
        5,
        "2026-01-01T00:00:00Z",
        "2026-01-02T00:00:00Z",
    );
    expected["object"] = json!("organization_overview");
    expected["sso"] = json!({ "connections": 0, "enabled": 0, "verified_domains": [] });
    expected["scim"] = json!({ "active_tokens": 0 });
    assert_eq!(body, expected);
    let (status, body) = get(&app, "/v2/organizations/org_enforced/overview", OWNER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], "organization_overview");
    assert_eq!(
        body["sso"],
        json!({ "connections": 1, "enabled": 1, "verified_domains": ["example.com"] })
    );
    assert_eq!(body["scim"], json!({ "active_tokens": 0 }));

    // ---- Members ------------------------------------------------------------------------------

    let (status, body) = get(&app, "/v2/organizations/org_acme/members", MEMBER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["url"], "/v2/organizations/org_acme/members");
    assert_eq!(
        body["items"],
        json!([
            member_doc(
                "usr_org_owner",
                "owner@example.com",
                "Owner",
                "owner",
                "manual",
                true,
                true,
                "2026-01-01T00:00:00Z"
            ),
            member_doc(
                "usr_org_admin",
                "admin@example.com",
                "Admin",
                "admin",
                "manual",
                true,
                false,
                "2026-01-01T00:01:00Z"
            ),
            member_doc(
                "usr_org_member",
                "member@example.com",
                "Member",
                "member",
                "manual",
                true,
                false,
                "2026-01-01T00:02:00Z"
            ),
            member_doc(
                "usr_org_dev",
                "dev@example.com",
                "Dev",
                "member",
                "project",
                true,
                true,
                "2026-01-01T00:03:00Z"
            ),
            member_doc(
                "usr_org_inactive",
                "inactive@example.com",
                "Inactive",
                "member",
                "manual",
                false,
                true,
                "2026-01-01T00:04:00Z"
            ),
        ])
    );
    let (status, _) = get(&app, "/v2/organizations/org_other/members", OWNER).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // ---- Organization projects ----------------------------------------------------------------

    let (status, body) = get(&app, "/v2/organizations/org_acme/projects", MEMBER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["items"],
        json!([
            {
                "object": "organization_project",
                "id": "proj_org_a",
                "name": "Scanner",
                "region": "us",
                "region_name": "United States",
                "member_count": 5,
                "your_role": "viewer",
                "added_at": ms("2026-01-10T00:00:00Z"),
            },
            {
                "object": "organization_project",
                "id": "proj_org_b",
                "name": "Second",
                "region": "us",
                "region_name": "United States",
                "member_count": 2,
                "your_role": null,
                "added_at": ms("2026-01-11T00:00:00Z"),
            },
        ])
    );

    let (status, body) = get(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_a/members",
        MEMBER,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["items"],
        json!([
            { "object": "project_member", "user_id": "usr_org_owner", "email": "owner@example.com", "name": "Owner", "role": "admin", "role_name": "Admin", "source": "manual" },
            { "object": "project_member", "user_id": "usr_org_admin", "email": "admin@example.com", "name": "Admin", "role": "admin", "role_name": "Admin", "source": "manual" },
            { "object": "project_member", "user_id": "usr_org_member", "email": "member@example.com", "name": "Member", "role": "viewer", "role_name": "Viewer", "source": "manual" },
            { "object": "project_member", "user_id": "usr_org_dev", "email": "dev@example.com", "name": "Dev", "role": "role_catalog", "role_name": "Catalog viewer", "source": "manual" },
            { "object": "project_member", "user_id": "usr_org_inactive", "email": "inactive@example.com", "name": "Inactive", "role": "viewer", "role_name": "Viewer", "source": "manual" },
        ])
    );

    // ---- Scope catalogue and custom roles -----------------------------------------------------

    let (status, body) = get(&app, "/v2/organizations/org_acme/scopes", MEMBER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], "scope_catalogue");
    let groups = body["groups"].as_array().expect("groups");
    let names: Vec<&str> = groups
        .iter()
        .map(|g| g["group"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Customers",
            "Product catalog",
            "Targeting",
            "Charts",
            "Project"
        ]
    );
    let counts: Vec<usize> = groups
        .iter()
        .map(|g| g["scopes"].as_array().unwrap().len())
        .collect();
    assert_eq!(counts, [7, 12, 2, 3, 9]);
    assert_eq!(
        groups[4]["scopes"][8],
        json!({ "scope": "project_configuration:api_keys:read", "label": "View API keys" })
    );

    let (status, body) = get(&app, "/v2/organizations/org_acme/roles", MEMBER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["items"],
        json!([
            {
                "object": "custom_role",
                "id": "role_catalog",
                "name": "Catalog viewer",
                "description": "Reads products and entitlements",
                "scopes": [
                    "project_configuration:entitlements:read",
                    "project_configuration:entitlements:read_write",
                    "project_configuration:products:read"
                ],
                "project_id": null,
                "member_count": 1,
                "created_at": ms("2026-01-12T00:00:00Z"),
                "updated_at": ms("2026-01-12T00:00:00Z"),
            },
            {
                "object": "custom_role",
                "id": "role_project",
                "name": "B only",
                "description": null,
                "scopes": ["charts_metrics:overview:read"],
                "project_id": "proj_org_b",
                "member_count": 1,
                "created_at": ms("2026-01-13T00:00:00Z"),
                "updated_at": ms("2026-01-13T00:00:00Z"),
            },
        ])
    );
    let (status, body) = get(
        &app,
        "/v2/organizations/org_acme/roles/role_catalog",
        MEMBER,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["member_count"], 1);
    let (status, body) = get(&app, "/v2/organizations/org_acme/roles/nope", MEMBER).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, not_found("Role not found."));
    // Another organization's role is not found through this organization's path.
    let (status, _) = get(&app, "/v2/organizations/org_acme/roles/role_other", OWNER).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A member reads roles; a member cannot create one.
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/roles",
        MEMBER,
        json!({ "name": "Nope", "scopes": [] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden("Only organization owners and admins can do this.")
    );

    // ---- Scope enforcement through the v2 project principal ------------------------------------

    let (status, _) = get(&app, "/v2/projects/proj_org_a/products", DEVELOPER).await;
    assert_eq!(status, StatusCode::OK, "the role holds products:read");
    let (status, body) = get(&app, "/v2/projects/proj_org_a/customers", DEVELOPER).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden(
            "Your role in this project (a custom role) does not allow this. Ask a project admin."
        )
    );
    let (status, _) = get(&app, "/v2/projects/proj_org_a/api_keys", DEVELOPER).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // A role narrowed to one project gives nothing in the other.
    let (status, _) = get(&app, "/v2/projects/proj_org_b/metrics/overview", DEVELOPER).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "role_project holds charts_metrics:overview:read"
    );
    let (status, body) = get(&app, "/v2/projects/proj_org_a/metrics/overview", DEVELOPER).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden(
            "Your role in this project (a custom role) does not allow this. Ask a project admin."
        )
    );
    let (status, _) = get(&app, "/v2/projects/proj_org_a/api_keys", ADMIN).await;
    assert_eq!(status, StatusCode::OK);
    // A Viewer may read (every read scope), but not write.
    let (status, _) = get(&app, "/v2/projects/proj_org_a/customers", MEMBER).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = post(
        &app,
        "/v2/projects/proj_org_a/audiences",
        MEMBER,
        json!({ "name": "Nope" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden("Your role in this project (viewer) does not allow this. Ask a project admin.")
    );

    // ---- Validation on writes (no rows created) ------------------------------------------------

    let (status, body) = post(&app, "/v2/organizations", OWNER, json!([])).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        error_body(
            "parameter_error",
            "Expected object, received array",
            StatusCode::BAD_REQUEST
        )
    );
    let (status, body) = post(&app, "/v2/organizations", OWNER, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, param_error("name: Required", "name"));
    let (status, body) = post(&app, "/v2/organizations", OWNER, json!({ "name": "  " })).await;
    assert_eq!(body, param_error("name: must not be empty", "name"));
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = post(
        &app,
        "/v2/organizations",
        OWNER,
        json!({ "name": "Acme", "region": "apac" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "region: Invalid enum value. Expected 'us' | 'eu', received 'apac'",
            "region"
        )
    );
    let (status, body) = post_raw(&app, "/v2/organizations", OWNER, "{not json").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        error_body(
            "invalid_request",
            "The request body is not valid JSON.",
            StatusCode::BAD_REQUEST
        )
    );
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/members",
        OWNER,
        json!({ "email": "nobody@example.com" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        with_param(
            not_found(
                "No account uses nobody@example.com. People join through single sign-on or SCIM, \
                 or invite them to a project first."
            ),
            "email"
        )
    );
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/members",
        OWNER,
        json!({ "email": "member@example.com" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        with_param(
            error_body(
                "resource_already_exists",
                "member@example.com is already a member.",
                StatusCode::CONFLICT
            ),
            "email"
        )
    );
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/roles",
        OWNER,
        json!({ "name": "Bad", "scopes": ["project_configuration:api_keys:read_write"] }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "Unknown or admin-only scope(s): project_configuration:api_keys:read_write.",
            "scopes"
        )
    );
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/roles",
        OWNER,
        json!({ "name": "Bad", "scopes": [], "project_id": "proj_org_other" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "project_id must be a project of this organization.",
            "project_id"
        )
    );
    let (status, body) = post(
        &app,
        "/v2/organizations/org_empty",
        MEMBER,
        json!({ "name": "Nope" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, not_found("Organization not found."));

    // ---- Organization writes ------------------------------------------------------------------

    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme",
        MEMBER,
        json!({ "name": "Nope" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden("Only organization owners and admins can do this.")
    );
    // Seats and billing email are owners only, even for an admin.
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme",
        ADMIN,
        json!({ "seats": 40 }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, forbidden("Only organization owners can do this."));
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme",
        OWNER,
        json!({
            "name": "  Acme Renamed  ",
            "seats": 40,
            "billing_email": " Billing@Example.com ",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "Acme Renamed");
    assert_eq!(body["seats"], json!({ "purchased": 40, "used": 5 }));
    assert_eq!(body["billing_email"], "billing@example.com");
    assert_eq!(body["updated_at"], json!(now.timestamp_millis()));
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme",
        OWNER,
        json!({ "audit_retention_days": null, "sso_enforced": true }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body,
        with_param(
            error_body(
                "unprocessable_entity_error",
                "Turn on a single sign-on connection and verify at least one email domain before \
                 you require single sign-on.",
                StatusCode::UNPROCESSABLE_ENTITY
            ),
            "sso_enforced"
        )
    );
    // The SSO settings themselves save.
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme",
        OWNER,
        json!({ "audit_retention_days": 30, "sso_enforced": false }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["audit_retention_days"], 30);
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme",
        OWNER,
        json!({ "region": "eu" }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a self-hosted server records either region"
    );
    assert_eq!(body["region"], "eu");
    assert_eq!(body["region_name"], "European Union");
    // Every write left an audit row.
    let client = connect(&url).await.expect("connect");
    let actions: Vec<String> = client
        .query(
            "select action from ee_org_audit_logs where org_id = 'org_acme' order by occurred_at, action",
            &[],
        )
        .await
        .expect("audit rows")
        .iter()
        .map(|row| row.get("action"))
        .collect();
    assert_eq!(
        actions,
        [
            "organization_updated",
            "organization_updated",
            "organization_updated"
        ]
    );
    assert_eq!(
        count(
            &client,
            "select count(*) from ee_org_audit_logs where org_id = 'org_acme' \
             and action = 'organization_updated' and data->>'name' = 'Acme Renamed'",
            &[]
        )
        .await,
        1
    );

    // ---- Members: add, promote, last owner, remove ---------------------------------------------

    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/members",
        ADMIN,
        json!({ "email": " Invitee@Example.com " }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["user_id"], "usr_org_invitee");
    assert_eq!(body["email"], "invitee@example.com");
    assert_eq!(body["role"], "member");
    assert_eq!(body["source"], "manual");
    assert_eq!(body["created_at"], json!(now.timestamp_millis()));
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/members/usr_org_invitee",
        ADMIN,
        json!({ "role": "developer" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "role: Invalid enum value. Expected 'owner' | 'admin' | 'member', received 'developer'",
            "role"
        )
    );
    // Only owners make owners.
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/members/usr_org_invitee",
        ADMIN,
        json!({ "role": "owner" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, forbidden("Only organization owners can do this."));
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/members/usr_org_invitee",
        ADMIN,
        json!({ "role": "admin" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["role"], "admin");
    // An organization admin is an Admin of every organization project.
    let role: String = client
        .query_one(
            "select role from memberships where user_id = 'usr_org_invitee' and project_id = 'proj_org_a'",
            &[],
        )
        .await
        .expect("membership")
        .get(0);
    assert_eq!(role, "admin");
    // The last owner cannot be demoted.
    let (status, body) = post(
        &app,
        "/v2/organizations/org_empty/members/usr_org_owner",
        OWNER,
        json!({ "role": "member" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "An organization needs at least one owner. Make someone else an owner first.",
            "role"
        )
    );
    // A member cannot remove someone else; they can leave.
    let (status, body) = delete(
        &app,
        "/v2/organizations/org_acme/members/usr_org_invitee",
        MEMBER,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden("Only organization owners and admins can do this.")
    );
    let (status, body) = delete(
        &app,
        "/v2/organizations/org_acme/members/usr_org_invitee",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], "organization_member");
    assert_eq!(body["user_id"], "usr_org_invitee");
    assert_eq!(body["deleted_at"], json!(now.timestamp_millis()));
    assert_eq!(
        count(
            &client,
            "select count(*) from memberships where user_id = 'usr_org_invitee'",
            &[]
        )
        .await,
        0
    );
    // The last owner cannot leave either.
    let (status, body) = delete(
        &app,
        "/v2/organizations/org_empty/members/usr_org_owner",
        OWNER,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body,
        error_body(
            "unprocessable_entity_error",
            "An organization needs at least one owner.",
            StatusCode::UNPROCESSABLE_ENTITY
        )
    );
    // A deprovisioned member is not a member: they cannot read the organization, let alone leave it.
    let (status, body) = delete(
        &app,
        "/v2/organizations/org_acme/members/usr_org_inactive",
        INACTIVE,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, not_found("Organization not found."));

    // A group role mapping provisions a membership (SCIM groups and SSO groups both match).
    let (status, _) = post(
        &app,
        "/v2/organizations/org_acme/members",
        ADMIN,
        json!({ "email": "invitee2@example.com" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    client
        .execute(
            "update ee_org_members set sso_groups = '{team-a}' \
             where org_id = 'org_acme' and user_id = 'usr_org_invitee2'",
            &[],
        )
        .await
        .expect("groups");
    client
        .execute(
            "insert into ee_role_mappings (id, org_id, group_name, group_key, project_id, role, created_at) \
             values ('map_team', 'org_acme', 'team-a', 'team-a', 'proj_org_a', 'developer', $1)",
            &[&now],
        )
        .await
        .expect("mapping");
    // Any membership write reconciles the organization member's groups.
    let (status, _) = post(
        &app,
        "/v2/organizations/org_acme/members/usr_org_invitee2",
        ADMIN,
        json!({ "role": "member" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (role, source): (String, String) = {
        let row = client
            .query_one(
                "select m.role, s.source from memberships m \
                 join ee_membership_sources s on s.project_id = m.project_id and s.user_id = m.user_id \
                 where m.user_id = 'usr_org_invitee2' and m.project_id = 'proj_org_a'",
                &[],
            )
            .await
            .expect("provisioned membership");
        (row.get(0), row.get(1))
    };
    assert_eq!((role.as_str(), source.as_str()), ("developer", "idp"));
    let (status, _) = delete(
        &app,
        "/v2/organizations/org_acme/members/usr_org_invitee2",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        count(
            &client,
            "select count(*) from memberships where user_id = 'usr_org_invitee2'",
            &[]
        )
        .await,
        0
    );
    client
        .execute("delete from ee_role_mappings where id = 'map_team'", &[])
        .await
        .expect("cleanup");

    // ---- Projects: move in, seats, move out, regions ------------------------------------------

    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects",
        ADMIN,
        json!({ "project_id": "proj_org_other" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        with_param(not_found("Project not found."), "project_id")
    );
    // Only a project admin can move it in (the organization admin is not on the project).
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects",
        ADMIN,
        json!({ "project_id": "proj_org_free" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden("Only an admin of the project can move it into an organization.")
    );
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects",
        OWNER,
        json!({ "project_id": "proj_org_free" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        body,
        json!({
            "object": "organization_project",
            "id": "proj_org_free",
            "name": "Free",
            "region": "us",
        })
    );
    // Everyone on the project became an organization member, and the admin is an admin of it.
    let source: String = client
        .query_one(
            "select source from ee_org_members where org_id = 'org_acme' and user_id = 'usr_org_outsider'",
            &[],
        )
        .await
        .expect("org member")
        .get(0);
    assert_eq!(source, "project");
    let (_, body) = get(&app, "/v2/organizations/org_acme", OWNER).await;
    assert_eq!(body["member_count"], 5);
    assert_eq!(body["project_count"], 3);
    assert_eq!(body["seats"]["used"], 5);
    // Another organization cannot take it while Acme has it.
    let (status, body) = post(
        &app,
        "/v2/organizations/org_other/projects",
        OUTSIDER,
        json!({ "project_id": "proj_org_free" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        with_param(
            error_body(
                "resource_already_exists",
                "The project belongs to another organization. Move it out there first.",
                StatusCode::CONFLICT
            ),
            "project_id"
        )
    );
    // Already in this organization.
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects",
        OWNER,
        json!({ "project_id": "proj_org_free" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        with_param(
            error_body(
                "resource_already_exists",
                "The project is already in this organization.",
                StatusCode::CONFLICT
            ),
            "project_id"
        )
    );
    // Moving a project out turns the custom roles that no longer apply into Viewer.
    let (status, body) = delete(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_b",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], "organization_project");
    assert_eq!(body["id"], "proj_org_b");
    assert_eq!(body["deleted_at"], json!(now.timestamp_millis()));
    let role: String = client
        .query_one(
            "select role from memberships where user_id = 'usr_org_dev' and project_id = 'proj_org_b'",
            &[],
        )
        .await
        .expect("membership")
        .get(0);
    assert_eq!(role, "viewer");
    // The demoted developer is a Viewer now: read scopes still work.
    let (status, _) = get(&app, "/v2/projects/proj_org_b/metrics/overview", DEVELOPER).await;
    assert_eq!(status, StatusCode::OK);
    // Data location: a self-hosted server records either region.
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_a/region",
        ADMIN,
        json!({ "region": "eu" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "object": "organization_project", "id": "proj_org_a", "region": "eu" })
    );
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_a/region",
        ADMIN,
        json!({ "region": "us" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "object": "organization_project", "id": "proj_org_a", "region": "us" })
    );
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_a/region",
        ADMIN,
        json!({ "region": "us" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({ "object": "organization_project", "id": "proj_org_a", "region": "us" })
    );
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_a/region",
        ADMIN,
        json!({ "region": "apac" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "region: Invalid enum value. Expected 'us' | 'eu', received 'apac'",
            "region"
        )
    );
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_other/region",
        ADMIN,
        json!({ "region": "eu" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, not_found("Project not found."));

    // ---- Project member roles -----------------------------------------------------------------

    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_a/members/usr_org_member",
        ADMIN,
        json!({ "role": "role_catalog" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "object": "project_member",
            "user_id": "usr_org_member",
            "project_id": "proj_org_a",
            "role": "role_catalog",
            "role_name": "Catalog viewer",
        })
    );
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_a/members/usr_org_member",
        ADMIN,
        json!({ "role": "role_project" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, param_error("Unknown role for this project.", "role"));
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_a/members/nobody",
        ADMIN,
        json!({ "role": "viewer" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        not_found("Collaborator not found. Invite them to the project first.")
    );
    // The project owner must stay an Admin (there are two admins).
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_a/members/usr_org_owner",
        ADMIN,
        json!({ "role": "viewer" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body,
        with_param(
            error_body(
                "unprocessable_entity_error",
                "The project owner must stay an Admin.",
                StatusCode::UNPROCESSABLE_ENTITY
            ),
            "role"
        )
    );
    // Viewers cannot change roles; project admins can.
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_a/members/usr_org_member",
        MEMBER,
        json!({ "role": "viewer" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden("Only organization admins and project admins can change roles.")
    );

    // A member leaves: their project memberships end, and seats follow.
    let (status, body) = delete(
        &app,
        "/v2/organizations/org_acme/members/usr_org_member",
        MEMBER,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["user_id"], "usr_org_member");
    assert_eq!(
        count(
            &client,
            "select count(*) from memberships where user_id = 'usr_org_member'",
            &[]
        )
        .await,
        0
    );
    let (_, body) = get(&app, "/v2/organizations/org_acme", OWNER).await;
    assert_eq!(body["member_count"], 4);
    assert_eq!(body["seats"]["used"], 4);

    // ---- Custom role writes -------------------------------------------------------------------

    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/roles",
        ADMIN,
        json!({
            "name": " Support ",
            "description": " Refunds only ",
            "scopes": [
                "customer_information:subscriptions:read_write",
                "customer_information:subscriptions:read",
                "customer_information:subscriptions:read_write"
            ],
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let role_id = body["id"].as_str().expect("role id");
    assert!(role_id.starts_with("role_"));
    assert_eq!(role_id.len(), "role_".len() + 12);
    assert_eq!(body["name"], "Support");
    assert_eq!(body["description"], "Refunds only");
    assert_eq!(
        body["scopes"],
        json!([
            "customer_information:subscriptions:read",
            "customer_information:subscriptions:read_write"
        ])
    );
    assert_eq!(body["member_count"], 0);
    assert_eq!(body["created_at"], json!(now.timestamp_millis()));
    let (status, body) = post(
        &app,
        "/v2/organizations/org_acme/roles",
        ADMIN,
        json!({ "name": "Support", "scopes": [] }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        body,
        with_param(
            error_body(
                "resource_already_exists",
                "A role named Support already exists.",
                StatusCode::CONFLICT
            ),
            "name"
        )
    );
    let (status, body) = post(
        &app,
        &format!("/v2/organizations/org_acme/roles/{role_id}"),
        ADMIN,
        json!({ "scopes": ["charts_metrics:charts:read"], "project_id": "proj_org_a" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["scopes"], json!(["charts_metrics:charts:read"]));
    assert_eq!(body["project_id"], "proj_org_a");
    // Assign it, then a project change is refused while it is in use.
    let (status, _) = post(
        &app,
        "/v2/organizations/org_acme/projects/proj_org_a/members/usr_org_dev",
        ADMIN,
        json!({ "role": role_id }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = post(
        &app,
        &format!("/v2/organizations/org_acme/roles/{role_id}"),
        ADMIN,
        json!({ "project_id": null }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        param_error(
            "A role in use cannot change its project. Create a new role instead.",
            "project_id"
        )
    );
    let (status, body) = delete(
        &app,
        &format!("/v2/organizations/org_acme/roles/{role_id}"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], "custom_role");
    assert_eq!(body["id"], role_id);
    let role: String = client
        .query_one(
            "select role from memberships where user_id = 'usr_org_dev' and project_id = 'proj_org_a'",
            &[],
        )
        .await
        .expect("membership")
        .get(0);
    assert_eq!(role, "viewer");

    // ---- Deleting organizations ---------------------------------------------------------------

    let (status, body) = delete(&app, "/v2/organizations/org_acme", ADMIN).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, forbidden("Only organization owners can do this."));
    let (status, body) = delete(&app, "/v2/organizations/org_acme", OWNER).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body,
        error_body(
            "unprocessable_entity_error",
            "Move every project out of the organization before you delete it.",
            StatusCode::UNPROCESSABLE_ENTITY
        )
    );
    let (status, body) = delete(&app, "/v2/organizations/org_empty", OWNER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["object"], "organization");
    assert_eq!(body["id"], "org_empty");
    assert_eq!(body["deleted_at"], json!(now.timestamp_millis()));
    let (status, body) = get(&app, "/v2/organizations/org_empty", OWNER).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, not_found("Organization not found."));

    // ---- Creating an organization -------------------------------------------------------------

    let (status, body) = post(
        &app,
        "/v2/organizations",
        OWNER,
        json!({ "name": " Fresh ", "region": "eu" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let fresh_id = body["id"].as_str().expect("org id");
    assert!(fresh_id.starts_with("org_"));
    assert_eq!(fresh_id.len(), "org_".len() + 12);
    assert_eq!(body["name"], "Fresh");
    assert_eq!(body["your_role"], "owner");
    assert_eq!(body["region"], "eu");
    assert_eq!(body["region_name"], "European Union");
    assert_eq!(body["member_count"], 1);
    assert_eq!(body["seats"], json!({ "purchased": null, "used": 1 }));
    assert_eq!(body["created_at"], json!(now.timestamp_millis()));
    assert_eq!(
        count(
            &client,
            "select count(*) from ee_org_members where org_id = $1 and role = 'owner'",
            &[&fresh_id]
        )
        .await,
        1
    );

    // Every write recorded its action in the organization log.
    let actions: Vec<String> = client
        .query("select distinct action from ee_org_audit_logs", &[])
        .await
        .expect("audit actions")
        .iter()
        .map(|row| row.get("action"))
        .collect();
    for action in [
        "organization_created",
        "organization_updated",
        "member_added",
        "member_role_changed",
        "member_removed",
        "project_added",
        "project_removed",
        "project_region_changed",
        "project_role_changed",
        "role_created",
        "role_updated",
        "role_deleted",
    ] {
        assert!(
            actions.contains(&action.to_owned()),
            "missing audit action {action}"
        );
    }

    // ---- FullRevenue Cloud: the plan decides ------------------------------------------------

    let cloud_state = AppState::new(Some(url.clone()), move || now)
        .with_edition(Edition::Cloud)
        .with_enterprise(Some(EeConfig::cloud(fr_ee::plans::default_plans())));
    let cloud = fr_api::router_with_state(cloud_state);

    let (status, body) = get(&cloud, "/v2/enterprise", PLAN_NONE).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "object": "enterprise",
            "mode": "cloud",
            "features": [],
            "licensee": null,
            "expires_at": null,
            "message": null,
            "plan": "none",
            "locked": locked_none(),
        })
    );
    let (status, body) = get(&cloud, "/v2/enterprise", PLAN_PRO).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["features"],
        json!(["organizations", "custom_roles", "sso"])
    );
    assert_eq!(body["plan"], "pro");
    assert_eq!(body["locked"], json!(locked_pro()));
    let (status, body) = get(&cloud, "/v2/enterprise", PLAN_ENTERPRISE).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["features"], json!(all_features()));
    assert_eq!(body["locked"], json!([]));
    assert_eq!(body["plan"], "enterprise");
    // "standard" is read as Pro.
    let (status, body) = get(&cloud, "/v2/enterprise", PLAN_STANDARD).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["plan"], "pro");

    let (status, body) = get(&cloud, "/v2/organizations/org_plan_none", PLAN_NONE).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        cloud_org(
            "org_plan_none",
            "None plan",
            "owner",
            1,
            &[],
            "none",
            locked_none(),
            "2026-01-06T00:00:00Z",
        )
    );
    let (status, body) = get(&cloud, "/v2/organizations/org_plan_pro", PLAN_PRO).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        cloud_org(
            "org_plan_pro",
            "Pro plan",
            "owner",
            1,
            &["organizations", "custom_roles", "sso"],
            "pro",
            locked_pro(),
            "2026-01-07T00:00:00Z",
        )
    );
    let (status, body) = get(&cloud, "/v2/organizations/org_plan_ent", PLAN_ENTERPRISE).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        cloud_org(
            "org_plan_ent",
            "Enterprise plan",
            "owner",
            1,
            &[
                "organizations",
                "custom_roles",
                "sso",
                "scim",
                "data_location",
                "audit_retention",
                "compliance_exports"
            ],
            "enterprise",
            vec![],
            "2026-01-08T00:00:00Z",
        )
    );

    // No plan: creating is locked with the Pro message.
    let organizations_locked = forbidden(
        "Organizations are part of Pro, which costs $0 until your apps make $10,000 a month. \
         Start Pro in Billing.",
    );
    let custom_roles_locked = forbidden(
        "Custom roles are part of Pro, which costs $0 until your apps make $10,000 a month. \
         Start Pro in Billing.",
    );
    let (status, body) = post(
        &cloud,
        "/v2/organizations",
        PLAN_NONE,
        json!({ "name": "Nope" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, organizations_locked);
    // A downgraded organization can still be read and deleted, but not changed (the plan gate runs
    // before the handler's body validation).
    let (status, _) = get(&cloud, "/v2/organizations/org_plan_none", PLAN_NONE).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = post(
        &cloud,
        "/v2/organizations/org_plan_none",
        PLAN_NONE,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, organizations_locked);
    let (status, body) = get(&cloud, "/v2/organizations/org_plan_none/roles", PLAN_NONE).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, custom_roles_locked);
    let (status, body) = post(
        &cloud,
        "/v2/organizations/org_plan_none/roles",
        PLAN_NONE,
        json!({ "name": "Nope", "scopes": [] }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, organizations_locked);
    // Pro: organizations and roles work; data location and audit retention need Enterprise.
    let (status, body) = get(&cloud, "/v2/organizations/org_plan_pro/roles", PLAN_PRO).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"], json!([]));
    let (status, body) = post(
        &cloud,
        "/v2/organizations/org_plan_pro",
        PLAN_PRO,
        json!({ "region": "eu" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden(
            "Data location is part of Enterprise. Contact sales at \
             https://github.com/fullappio/fullrevenue/issues."
        )
    );
    let (status, body) = post(
        &cloud,
        "/v2/organizations/org_plan_pro",
        PLAN_PRO,
        json!({ "audit_retention_days": 90 }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden(
            "Audit log retention is part of Enterprise. Contact sales at \
             https://github.com/fullappio/fullrevenue/issues."
        )
    );
    let (status, body) = post(
        &cloud,
        "/v2/organizations/org_plan_pro/roles",
        PLAN_PRO,
        json!({ "name": "Cloud role", "scopes": ["charts_metrics:charts:read"] }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let cloud_role_id = body["id"].as_str().expect("role id");
    let (status, _) = delete(
        &cloud,
        &format!("/v2/organizations/org_plan_pro/roles/{cloud_role_id}"),
        PLAN_PRO,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Enterprise: everything, including audit retention.
    let (status, body) = post(
        &cloud,
        "/v2/organizations/org_plan_ent",
        PLAN_ENTERPRISE,
        json!({ "audit_retention_days": 90 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["audit_retention_days"], 90);

    // ---- The licence gates a self-hosted server ----------------------------------------------

    let licensed_state = AppState::new(Some(url.clone()), move || now)
        .with_enterprise(Some(EeConfig::licensed(vec!["organizations".into()])));
    let licensed = fr_api::router_with_state(licensed_state);
    let (status, body) = get(&licensed, "/v2/organizations/org_acme/roles", OWNER).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden("Your FullRevenue Enterprise licence does not include custom roles.")
    );
    let (status, body) = post(
        &licensed,
        "/v2/organizations/org_acme",
        OWNER,
        json!({ "region": "eu" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden("Your FullRevenue Enterprise licence does not include data location.")
    );
    // Reading the organization still works.
    let (status, _) = get(&licensed, "/v2/organizations/org_acme", OWNER).await;
    assert_eq!(status, StatusCode::OK);
    // The licence's organization cap.
    let capped_state = AppState::new(Some(url.clone()), move || now).with_enterprise(Some(
        EeConfig::licensed(vec!["organizations".into()]).with_max_orgs(Some(1)),
    ));
    let capped = fr_api::router_with_state(capped_state);
    let (status, body) = post(
        &capped,
        "/v2/organizations",
        OWNER,
        json!({ "name": "Capped" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        forbidden("Your FullRevenue Enterprise licence covers 1 organization on this server.")
    );
    // Deleting a role stays possible without the feature (its members would become Viewers).
    let (status, _) = delete(
        &licensed,
        "/v2/organizations/org_acme/roles/role_catalog",
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let role: String = client
        .query_one(
            "select role from memberships where user_id = 'usr_org_dev' and project_id = 'proj_org_a'",
            &[],
        )
        .await
        .expect("membership")
        .get(0);
    assert_eq!(role, "viewer");

    // ---- The status route on a self-hosted server --------------------------------------------

    let (status, body) = get(&app, "/v2/enterprise", OWNER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({
            "object": "enterprise",
            "mode": "development",
            "features": all_features(),
            "licensee": null,
            "expires_at": null,
            "message": "Development mode: for development and testing only, not for production \
                        (ee/LICENSE).",
            "locked": [],
        })
    );
    let (status, _) = get(&app, "/v2/enterprise", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // An invalid licence: the status route answers, the organization routes are not mounted.
    let invalid_state = AppState::new(Some(url.clone()), move || now).with_enterprise(Some(
        EeConfig::from_env(
            &|name| (name == "FULLREVENUE_LICENSE_KEY").then(|| "nope".to_owned()),
            Edition::SelfHosted,
            0,
        )
        .expect("the key asks for the extension"),
    ));
    let invalid = fr_api::router_with_state(invalid_state);
    let (status, body) = get(&invalid, "/v2/enterprise", OWNER).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["mode"], "invalid");
    assert_eq!(body["features"], json!([]));
    assert_eq!(
        body["message"],
        "The licence key is not in the expected format (frl1_…)."
    );
    assert_eq!(body["locked"].as_array().expect("locked").len(), 7);
    let (status, _) = get(&invalid, "/v2/organizations", OWNER).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A server that never loaded the extension has no enterprise routes at all.
    let plain = fr_api::router_with_state(AppState::new(Some(url.clone()), move || now));
    let (status, _) = get(&plain, "/v2/enterprise", OWNER).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = get(&plain, "/v2/organizations", OWNER).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
