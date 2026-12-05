#![recursion_limit = "512"]

//! Secret API keys and app setup writes against a real database.
//!
//! It opens a temp SQLite file with the generated schema, seeds [`SEED`] (two projects, one user
//! per role, the sessions and secret keys the dashboard sends, four apps and one product) and calls
//! the axum router with `tower::ServiceExt::oneshot`, exactly like the Worker adapter.
//!
//! What it proves, against full-document golden JSON:
//! - `GET …/api_keys`: `keyShape` (never the key or the hash), the list envelope, `limit` clamping,
//!   the page cursor, an unknown cursor (400);
//! - `POST …/api_keys`: 201 with the plaintext key once, the `key_…` id and `sk_…` prefix derived
//!   from it, the SHA-256 hash in `api_keys.hash`, trimmed names, `permissions` defaulting to
//!   `["*"]`, the escalation rule (403 for a grant the caller does not hold, wildcards included),
//!   the Cloud confirmed-email rule, and every zod validation message;
//! - `DELETE …/api_keys/{id}`: the exact `deleted_at` body, the row gone, 404 for a missing or
//!   another project's key, and the role/scope refusals;
//! - `last_used_at`: recorded on the next request when it is null or older than a minute, left
//!   alone inside that minute;
//! - `GET …/apps/{id}/public_api_keys`: the one-item list, `production`/`sandbox`, 404s and scopes;
//! - `POST …/apps`: the 201 `appShape`, the identifier field in `bundle_id`, non-secret credentials,
//!   the normalized Small Business Program, `notification_forward_url`, the store field checks
//!   (Stripe key, Paddle token, SNS ARN, Roku channel id, Galaxy service account), a store secret
//!   sealed into `apps.secrets` (never `credentials`), every zod message and the role/scope refusals;
//! - `DELETE …/apps/{id}`: the exact `deleted_at` body, the cascade onto products and listings.
//!
//! Fixed clock: `2026-09-01T12:00:00Z`.

use axum::Router;
use axum::body::Body;
use chrono::{DateTime, Utc};
use http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use fr_api::{AppState, Edition};
use fr_db::Client;
use fr_db::Executor;

use fr_test_support::{TestDb as TestDatabase, connect_ready};

/// The fixed request time: `2026-09-01T12:00:00.000Z`.
const NOW: &str = "2026-09-01T12:00:00Z";

const SEED: &str = include_str!("sqlite/api_keys_seed.sql");

fn ts(value: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(value)
        .unwrap_or_else(|error| panic!("{value}: {error}"))
        .with_timezone(&Utc)
}

fn ms(value: &str) -> i64 {
    ts(value).timestamp_millis()
}

// ---- HTTP helpers ---------------------------------------------------------------------------

/// One request; a body is sent as JSON. Returns the status and the decoded JSON document.
async fn call(
    router: &Router,
    method: Method,
    path: &str,
    cookie: Option<&str>,
    authorization: Option<&str>,
    body: Option<&Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(http::header::COOKIE, cookie);
    }
    if let Some(authorization) = authorization {
        request = request.header(http::header::AUTHORIZATION, authorization);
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

async fn get_with_key(router: &Router, path: &str, key: &str) -> (StatusCode, Value) {
    call(
        router,
        Method::GET,
        path,
        None,
        Some(&format!("Bearer {key}")),
        None,
    )
    .await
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

async fn delete_with_key(router: &Router, path: &str, key: &str) -> (StatusCode, Value) {
    call(
        router,
        Method::DELETE,
        path,
        None,
        Some(&format!("Bearer {key}")),
        None,
    )
    .await
}

const ADMIN: Option<&str> = Some("fr_session=sess_keys_admin");
const VIEWER: Option<&str> = Some("fr_session=sess_keys_viewer");
const DEVELOPER: Option<&str> = Some("fr_session=sess_keys_dev");

fn path(project: &str, route: &str) -> String {
    format!("/v2/projects/{project}/{route}")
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

/// One `keyShape` document.
fn key_json(
    id: &str,
    name: &str,
    prefix: &str,
    permissions: Value,
    created_at: i64,
    last_used_at: Option<i64>,
) -> Value {
    json!({
        "object": "api_key",
        "id": id,
        "name": name,
        "prefix": prefix,
        "permissions": permissions,
        "created_at": created_at,
        "last_used_at": last_used_at,
    })
}

async fn count_by(client: &Client, sql: &str, value: &str) -> i64 {
    client
        .query_one(sql, &[&value])
        .await
        .expect("count")
        .get(0)
}

// ---- The test -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn api_keys_and_app_setup_match_the_typescript() {
    let database = TestDatabase::start(SEED).await;
    let url = database.url();

    let client = connect_ready(&url).await;
    let router = fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)));
    let cloud =
        fr_api::router_with_state(AppState::with_clock(&url, ts(NOW)).with_edition(Edition::Cloud));

    // ---- 1. The list: keyShape, order, envelope. ---------------------------------------------
    let (status, body) = get(&router, &path("proj_keys", "api_keys"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let read = key_json(
        "key_read",
        "Read only",
        "sk_keys",
        json!(["project_configuration:api_keys:read"]),
        ms("2026-01-01T00:00:00Z"),
        None,
    );
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [
                read,
                key_json("key_write", "Write", "sk_keys", json!(["project_configuration:api_keys:read_write"]), ms("2026-01-02T00:00:00Z"), None),
                key_json("key_all", "Everything", "sk_keys", json!(["*"]), ms("2026-01-03T00:00:00Z"), None),
                key_json("key_none", "Nothing", "sk_keys", json!([]), ms("2026-01-04T00:00:00Z"), None),
                key_json("key_apps", "Apps read", "sk_keys", json!(["project_configuration:apps:read"]), ms("2026-01-05T00:00:00Z"), None),
                key_json("key_apps_write", "Apps write", "sk_keys", json!(["project_configuration:apps:read_write"]), ms("2026-01-06T00:00:00Z"), None),
                key_json("key_stale", "Stale usage", "sk_keys", json!(["project_configuration:api_keys:read"]), ms("2026-01-07T00:00:00Z"), Some(ms("2026-08-01T00:00:00Z"))),
                key_json("key_recent", "Recent usage", "sk_keys", json!(["project_configuration:api_keys:read"]), ms("2026-01-08T00:00:00Z"), Some(ms("2026-09-01T11:59:30Z"))),
            ],
            "next_page": null,
            "url": "/v2/projects/proj_keys/api_keys"
        })
    );

    // Pagination: limit clamps, the cursor keeps the other parameters and appends `starting_after`.
    let (status, page) = get(&router, &path("proj_keys", "api_keys?limit=1"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"][0]["id"], json!("key_read"));
    assert_eq!(
        page["next_page"],
        json!("/v2/projects/proj_keys/api_keys?limit=1&starting_after=key_read")
    );
    let (status, page) = get(
        &router,
        &path("proj_keys", "api_keys?limit=0&starting_after=key_read"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"][0]["id"], json!("key_write"));
    let (status, page) = get(
        &router,
        &path("proj_keys", "api_keys?limit=100&starting_after=key_recent"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["items"], json!([]));
    assert_eq!(page["next_page"], json!(null));
    let (status, body) = get(
        &router,
        &path("proj_keys", "api_keys?starting_after=nope"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        with_param(
            error_body(
                "parameter_error",
                "starting_after does not match an object in this list.",
                StatusCode::BAD_REQUEST
            ),
            "starting_after"
        )
    );

    // ---- 2. Reads: roles, scopes, other project, expired and missing sessions. ---------------
    let (status, body) = get(&router, &path("proj_keys", "api_keys"), VIEWER).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = get(&router, &path("proj_keys", "api_keys"), DEVELOPER).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = get(
        &router,
        &path("proj_keys", "api_keys"),
        Some("fr_session=sess_keys_member"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Your role in this project (member) does not allow this. Ask a project admin.",
            StatusCode::FORBIDDEN
        )
    );
    for cookie in [
        Some("fr_session=sess_keys_expired"),
        Some("fr_session=unknown"),
        None,
    ] {
        let (status, body) = get(&router, &path("proj_keys", "api_keys"), cookie).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{cookie:?} {body}");
        assert_eq!(
            body,
            error_body(
                "authentication_error",
                "Missing API key. Send Authorization: Bearer <secret key>.",
                StatusCode::UNAUTHORIZED
            )
        );
    }
    // A signed-in non-member is a 404, like another project's id; the session itself is valid.
    let (status, body) = get(
        &router,
        &path("proj_keys", "api_keys"),
        Some("fr_session=sess_keys_outsider"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Project not found.",
            StatusCode::NOT_FOUND
        )
    );
    let (status, body) = get(
        &router,
        &path("proj_keys_other", "api_keys"),
        Some("fr_session=sess_keys_admin"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "Project not found.",
            StatusCode::NOT_FOUND
        )
    );

    let (status, body) =
        get_with_key(&router, &path("proj_keys", "api_keys"), "sk_keys_read").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for (key, scope) in [
        ("sk_keys_none", "project_configuration:api_keys:read"),
        ("sk_keys_apps", "project_configuration:api_keys:read"),
    ] {
        let (status, body) = get_with_key(&router, &path("proj_keys", "api_keys"), key).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{key}");
        assert_eq!(
            body,
            error_body(
                "authorization_error",
                &format!("This API key is missing the permission(s): {scope}."),
                StatusCode::FORBIDDEN
            )
        );
    }
    let (status, body) =
        get_with_key(&router, &path("proj_keys", "api_keys"), "sk_keys_other").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = get_with_key(&router, &path("proj_keys", "api_keys"), "sk_unknown").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(
        body,
        error_body(
            "authentication_error",
            "Invalid API key.",
            StatusCode::UNAUTHORIZED
        )
    );

    // ---- 3. Create: the plaintext once, the derived id and prefix, the hash. ------------------
    let (status, created) = post(
        &router,
        &path("proj_keys", "api_keys"),
        ADMIN,
        json!({ "name": "  Backend  " }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let key = created["key"].as_str().expect("plaintext key");
    let id = created["id"].as_str().expect("id");
    assert!(key.starts_with("sk_"));
    assert_eq!(key.len(), 51);
    assert!(key[3..].bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(id, format!("key_{}", &key[3..13]));
    assert_eq!(created["object"], json!("api_key"));
    assert_eq!(created["name"], json!("Backend"));
    assert_eq!(created["prefix"], json!(&key[..7]));
    assert_eq!(created["permissions"], json!(["*"]));
    assert_eq!(created["last_used_at"], json!(null));
    assert!(created["created_at"].as_i64().expect("created_at") > 0);
    let stored_hash: String = client
        .query_one("select hash from api_keys where id = $1", &[&id])
        .await
        .expect("the created key row")
        .get(0);
    assert_eq!(stored_hash, fr_db::models::sha256_hex(key));
    let version: i32 = client
        .query_one("select version from api_keys where id = $1", &[&id])
        .await
        .unwrap()
        .get(0);
    assert_eq!(version, 2);

    // The list now shows it, with its permissions and a null last use.
    let (status, list) = get(&router, &path("proj_keys", "api_keys?limit=100"), ADMIN).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let row = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == json!(id))
        .expect("the created key in the list")
        .clone();
    assert_eq!(row["name"], json!("Backend"));
    assert_eq!(row["prefix"], created["prefix"]);
    assert_eq!(row["permissions"], json!(["*"]));
    assert_eq!(row["created_at"], created["created_at"]);
    assert_eq!(row["last_used_at"], json!(null));

    // Custom permissions, in the order given.
    let (status, body) = post(
        &router,
        &path("proj_keys", "api_keys"),
        ADMIN,
        json!({"name": "Reports", "permissions": ["charts_metrics:overview:read", "customer_information:customers:read"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["permissions"],
        json!([
            "charts_metrics:overview:read",
            "customer_information:customers:read"
        ])
    );

    // ---- 4. Create validation: every zod message. --------------------------------------------
    let cases = [
        (json!({}), "name: Required", Some("name")),
        (
            json!({"name": ""}),
            "name: String must contain at least 1 character(s)",
            Some("name"),
        ),
        (
            json!({"name": "x".repeat(101)}),
            "name: String must contain at most 100 character(s)",
            Some("name"),
        ),
        (
            json!({"name": "ok", "permissions": []}),
            "permissions: Array must contain at least 1 element(s)",
            Some("permissions"),
        ),
        (
            json!({"name": "ok", "permissions": [""]}),
            "permissions.0: String must contain at least 1 character(s)",
            Some("permissions.0"),
        ),
        (
            json!({"name": "ok", "permissions": [1]}),
            "permissions.0: Expected string, received number",
            Some("permissions.0"),
        ),
        (
            json!({"name": "ok", "permissions": "nope"}),
            "permissions: Expected array, received string",
            Some("permissions"),
        ),
        (
            json!({"name": "ok", "permissions": ["x".repeat(201)]}),
            "permissions.0: String must contain at most 200 character(s)",
            Some("permissions.0"),
        ),
    ];
    for (payload, message, param) in cases {
        let (status, body) = post(
            &router,
            &path("proj_keys", "api_keys"),
            ADMIN,
            payload.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{payload} {body}");
        let expected = error_body("parameter_error", message, StatusCode::BAD_REQUEST);
        assert_eq!(body, with_param(expected, param.unwrap()), "{payload}");
    }
    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_keys", "api_keys"),
        ADMIN,
        None,
        Some(&json!([])),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        error_body(
            "parameter_error",
            "Expected object, received array",
            StatusCode::BAD_REQUEST
        )
    );
    let (status, body) =
        post_raw(&router, &path("proj_keys", "api_keys"), ADMIN, "{not json").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        error_body(
            "invalid_request",
            "The request body is not valid JSON.",
            StatusCode::BAD_REQUEST
        )
    );

    // ---- 5. Create: role, scope and escalation rules. ----------------------------------------
    for cookie in [DEVELOPER, VIEWER] {
        let (status, body) = post(
            &router,
            &path("proj_keys", "api_keys"),
            cookie,
            json!({"name": "nope"}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let role = if cookie == DEVELOPER {
            "developer"
        } else {
            "viewer"
        };
        assert_eq!(
            body,
            error_body(
                "authorization_error",
                &format!(
                    "Your role in this project ({role}) does not allow this. Ask a project admin."
                ),
                StatusCode::FORBIDDEN
            )
        );
    }
    // A key without `*` cannot hand out a wildcard, even one it could otherwise read.
    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_keys", "api_keys"),
        None,
        Some("Bearer sk_keys_write"),
        Some(&json!({"name": "root", "permissions": ["*"]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "authorization_error",
                "You cannot grant permissions you do not have: *.",
                StatusCode::FORBIDDEN
            ),
            "permissions"
        )
    );
    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_keys", "api_keys"),
        None,
        Some("Bearer sk_keys_write"),
        Some(&json!({"name": "apps", "permissions": ["project_configuration:apps:read", "project_configuration:api_keys:read"]})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        with_param(
            error_body(
                "authorization_error",
                "You cannot grant permissions you do not have: project_configuration:apps:read.",
                StatusCode::FORBIDDEN
            ),
            "permissions"
        )
    );
    // The same key may grant the scope it holds.
    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_keys", "api_keys"),
        None,
        Some("Bearer sk_keys_write"),
        Some(&json!({"name": "limited", "permissions": ["project_configuration:api_keys:read"]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(
        body["permissions"],
        json!(["project_configuration:api_keys:read"])
    );
    // A key holding `*` may grant anything.
    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_keys", "api_keys"),
        None,
        Some("Bearer sk_keys_all"),
        Some(&json!({"name": "all", "permissions": ["customer_information:*"]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // An admin may grant a wildcard too.
    let (status, body) = post(
        &router,
        &path("proj_keys", "api_keys"),
        ADMIN,
        json!({"name": "customer", "permissions": ["customer_information:*"]}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // ---- 6. The Cloud confirmed-email rule. --------------------------------------------------
    let (status, body) = post(
        &cloud,
        &path("proj_keys", "api_keys"),
        Some("fr_session=sess_keys_unverified"),
        json!({"name": "cloud"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Confirm your email address before creating secret API keys. We sent you a link when you \
             signed up; you can send a new one from the banner.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, body) = post(
        &cloud,
        &path("proj_keys", "api_keys"),
        Some("fr_session=sess_keys_verified"),
        json!({"name": "cloud"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // Self-hosted does not check the address.
    let (status, body) = post(
        &router,
        &path("proj_keys", "api_keys"),
        Some("fr_session=sess_keys_unverified"),
        json!({"name": "self-hosted"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // ---- 7. last_used_at: stale moves to now, recent (inside a minute) stays. ----------------
    let (status, body) =
        get_with_key(&router, &path("proj_keys", "api_keys"), "sk_keys_stale").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let stale: Option<DateTime<Utc>> = client
        .query_one(
            "select last_used_at from api_keys where id = 'key_stale'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(stale, Some(ts(NOW)));
    let (status, body) =
        get_with_key(&router, &path("proj_keys", "api_keys"), "sk_keys_recent").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let recent: Option<DateTime<Utc>> = client
        .query_one(
            "select last_used_at from api_keys where id = 'key_recent'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(recent, Some(ts("2026-09-01T11:59:30Z")));
    // A request on another project's id counts as usage before the 404, like the TypeScript.
    let (status, _) = get_with_key(
        &router,
        &path("proj_keys_other", "api_keys"),
        "sk_keys_read",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let read_used: Option<DateTime<Utc>> = client
        .query_one(
            "select last_used_at from api_keys where id = 'key_read'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(read_used, Some(ts(NOW)));

    // ---- 8. Revoke. --------------------------------------------------------------------------
    let (status, body) = delete(
        &router,
        &path("proj_keys", &format!("api_keys/{id}")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"object": "api_key", "id": id, "deleted_at": ms(NOW)})
    );
    assert_eq!(
        count_by(&client, "select count(*) from api_keys where id = $1", id).await,
        0
    );
    let (status, body) = delete(
        &router,
        &path("proj_keys", &format!("api_keys/{id}")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body(
            "resource_missing",
            "API key not found.",
            StatusCode::NOT_FOUND
        )
    );
    // Another project's key id on this project, and another project's route with this session.
    let (status, body) = delete(&router, &path("proj_keys", "api_keys/key_other"), ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _) = delete(
        &router,
        &path("proj_keys", "api_keys/key_read"),
        Some("fr_session=sess_keys_outsider"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for (cookie, role) in [(DEVELOPER, "developer"), (VIEWER, "viewer")] {
        let (status, body) = delete(&router, &path("proj_keys", "api_keys/key_read"), cookie).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(
            body,
            error_body(
                "authorization_error",
                &format!(
                    "Your role in this project ({role}) does not allow this. Ask a project admin."
                ),
                StatusCode::FORBIDDEN
            )
        );
    }
    let (status, body) = delete_with_key(
        &router,
        &path("proj_keys", "api_keys/key_read"),
        "sk_keys_read",
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): project_configuration:api_keys:read_write.",
            StatusCode::FORBIDDEN
        )
    );
    // A key holding the write scope can create and revoke one.
    let (status, created) = call(
        &router,
        Method::POST,
        &path("proj_keys", "api_keys"),
        None,
        Some("Bearer sk_keys_write"),
        Some(&json!({"name": "temp", "permissions": ["project_configuration:api_keys:read"]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let temp_id = created["id"].as_str().unwrap();
    let (status, body) = delete_with_key(
        &router,
        &path("proj_keys", &format!("api_keys/{temp_id}")),
        "sk_keys_write",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], json!(temp_id));

    // ---- 9. Public API keys. -----------------------------------------------------------------
    let (status, body) = get(
        &router,
        &path("proj_keys", "apps/app_keys_ios/public_api_keys"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "object": "list",
            "items": [{
                "object": "public_api_key",
                "id": "pk_app_keys_ios",
                "key": "appl_0123456789abcdee",
                "environment": "production",
                "app_id": "app_keys_ios",
                "created_at": ms("2026-02-01T00:00:00Z")
            }],
            "next_page": null,
            "url": "/v2/projects/proj_keys/apps/app_keys_ios/public_api_keys"
        })
    );
    let (status, body) = get(
        &router,
        &path("proj_keys", "apps/app_keys_test/public_api_keys"),
        VIEWER,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"][0]["environment"], json!("sandbox"));
    let (status, body) = get(
        &router,
        &path("proj_keys", "apps/nope/public_api_keys"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body("resource_missing", "App not found.", StatusCode::NOT_FOUND)
    );
    let (status, body) = get(
        &router,
        &path("proj_keys", "apps/app_keys_other/public_api_keys"),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = get_with_key(
        &router,
        &path("proj_keys", "apps/app_keys_ios/public_api_keys"),
        "sk_keys_apps",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = get_with_key(
        &router,
        &path("proj_keys", "apps/app_keys_ios/public_api_keys"),
        "sk_keys_read",
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): project_configuration:apps:read.",
            StatusCode::FORBIDDEN
        )
    );

    // ---- 10. Create an app: Test Store, and the shape it answers. ----------------------------
    let (status, test_app) = post(
        &router,
        &path("proj_keys", "apps"),
        ADMIN,
        json!({"name": "Test Store", "type": "test_store"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{test_app}");
    let test_id = test_app["id"].as_str().unwrap().to_owned();
    assert!(test_id.starts_with("app"), "{test_id}");
    assert_eq!(test_id.len(), 11);
    assert!(
        test_id[3..]
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    );
    let (status, test_keys) = get(
        &router,
        &path("proj_keys", &format!("apps/{test_id}/public_api_keys")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{test_keys}");
    let test_public_key = test_keys["items"][0]["key"].as_str().unwrap().to_owned();
    assert!(test_public_key.starts_with("test_"));
    assert_eq!(test_public_key.len(), 37);
    assert!(
        test_public_key[5..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    );
    assert_eq!(
        test_app,
        json!({
            "object": "app",
            "id": test_id,
            "name": "Test Store",
            "created_at": ms(NOW),
            "type": "test_store",
            "project_id": "proj_keys",
            "custom_url_scheme": format!("rc-{}", &test_public_key[5..15]),
        })
    );
    let (status, detail) = get(
        &router,
        &path("proj_keys", &format!("apps/{test_id}")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert_eq!(detail, test_app);
    assert_eq!(
        test_keys,
        json!({
            "object": "list",
            "items": [{
                "object": "public_api_key",
                "id": format!("pk_{test_id}"),
                "key": test_public_key,
                "environment": "sandbox",
                "app_id": test_id,
                "created_at": ms(NOW)
            }],
            "next_page": null,
            "url": format!("/v2/projects/proj_keys/apps/{test_id}/public_api_keys")
        })
    );
    // The columns: no identifier, empty non-secret credentials, no sealed secrets.
    let (bundle, credentials, secrets, hints): (Option<String>, Value, Option<String>, Value) = {
        let row = client
            .query_one(
                "select bundle_id, credentials, secrets, secret_hints from apps where id = $1",
                &[&test_id],
            )
            .await
            .expect("the created app");
        (row.get(0), row.get(1), row.get(2), row.get(3))
    };
    assert_eq!(bundle, None);
    assert_eq!(credentials, json!({}));
    assert_eq!(secrets, None);
    assert_eq!(hints, json!({}));

    // ---- 11. Create an app with credentials and a forwarding URL. ---------------------------
    let (status, play_app) = post(
        &router,
        &path("proj_keys", "apps"),
        ADMIN,
        json!({
            "name": "Scanner Android",
            "type": "play_store",
            "play_store": {
                "package_name": "com.example.android",
                "track_new_purchases": true,
                "notification_forward_url": "  https://hooks.example.com/fullrevenue  "
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{play_app}");
    let play_id = play_app["id"].as_str().unwrap();
    assert_eq!(
        play_app["play_store"],
        json!({
            "package_name": "com.example.android",
            "play_service_account_credentials_configured": false
        })
    );
    let row = client
        .query_one(
            "select bundle_id, credentials, notification_forward_url, public_key from apps where id = $1",
            &[&play_id],
        )
        .await
        .unwrap();
    assert_eq!(
        row.get::<_, Option<String>>(0).as_deref(),
        Some("com.example.android")
    );
    assert_eq!(row.get::<_, Value>(1), json!({"track_new_purchases": true}));
    assert_eq!(
        row.get::<_, Option<String>>(2).as_deref(),
        Some("https://hooks.example.com/fullrevenue")
    );
    assert!(row.get::<_, String>(3).starts_with("goog_"));

    // The App Store: key ids are non-secret credentials; the Small Business Program is normalized
    // (sorted periods, `enrolled` false without them), and no secret is set from an API body.
    let (status, apple_app) = post(
        &router,
        &path("proj_keys", "apps"),
        ADMIN,
        json!({
            "name": "Scanner iOS",
            "type": "app_store",
            "app_store": {
                "bundle_id": "com.example.ios",
                "subscription_key_id": "KEY9",
                "subscription_key_issuer": "ISS9",
                "small_business_program": {
                    "enrolled": true,
                    "periods": [
                        {"entry_date": "2025-01-01", "exit_date": null},
                        {"entry_date": "2024-01-01", "exit_date": "2024-12-31"}
                    ]
                }
            }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{apple_app}");
    assert_eq!(
        apple_app["app_store"],
        json!({
            "bundle_id": "com.example.ios",
            "app_store_connect_api_key_configured": false,
            "subscription_key_configured": false,
            "app_store_connect_vendor_number": null
        })
    );
    let credentials: Value = client
        .query_one(
            "select credentials from apps where id = $1",
            &[&apple_app["id"].as_str().unwrap()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(
        credentials,
        json!({
            "subscription_key_id": "KEY9",
            "subscription_key_issuer": "ISS9",
            "small_business_program": {
                "enrolled": true,
                "periods": [
                    {"entry_date": "2024-01-01", "exit_date": "2024-12-31"},
                    {"entry_date": "2025-01-01", "exit_date": null}
                ]
            }
        })
    );

    // Null credentials are dropped by the insert, a nullable store member is accepted, and the
    // zod object strips members it does not define (there is no `test_store` details member).
    let (status, scratch) = post(
        &router,
        &path("proj_keys", "apps"),
        ADMIN,
        json!({"name": "Scratch", "type": "amazon", "amazon": {"package_name": "com.example.fire", "sns_topic_arn": null, "track_new_purchases": true}, "test_store": {"bar": "x"}, "rc_billing": null}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{scratch}");
    let credentials: Value = client
        .query_one(
            "select credentials from apps where id = $1",
            &[&scratch["id"].as_str().unwrap()],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(credentials, json!({"track_new_purchases": true}));

    // ---- 12. Create an app: every validation message. ---------------------------------------
    let app_errors: Vec<(Value, StatusCode, Value)> = vec![
        (
            json!({}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body("parameter_error", "name: Required", StatusCode::BAD_REQUEST),
                "name",
            ),
        ),
        (
            json!({"name": "x"}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body("parameter_error", "type: Required", StatusCode::BAD_REQUEST),
                "type",
            ),
        ),
        (
            json!({"name": "x", "type": "web"}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body(
                    "parameter_error",
                    "type: Invalid enum value. Expected 'amazon' | 'app_store' | 'mac_app_store' | \
                     'play_store' | 'stripe' | 'rc_billing' | 'roku' | 'paddle' | 'test_store' | \
                     'galaxy', received 'web'",
                    StatusCode::BAD_REQUEST,
                ),
                "type",
            ),
        ),
        (
            json!({"name": "x", "type": "play_store"}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body(
                    "parameter_error",
                    "play_store.package_name is required for play_store apps.",
                    StatusCode::BAD_REQUEST,
                ),
                "play_store.package_name",
            ),
        ),
        (
            json!({"name": "x", "type": "play_store", "play_store": {"package_name": ""}}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body(
                    "parameter_error",
                    "play_store.package_name must be a non-empty string.",
                    StatusCode::BAD_REQUEST,
                ),
                "play_store.package_name",
            ),
        ),
        (
            json!({"name": "x", "type": "app_store", "app_store": []}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body(
                    "parameter_error",
                    "app_store: Expected object, received array",
                    StatusCode::BAD_REQUEST,
                ),
                "app_store",
            ),
        ),
        (
            json!({"name": "x", "type": "play_store", "play_store": {"package_name": "com.example.x", "notification_forward_url": "ftp://example.com"}}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body(
                    "parameter_error",
                    "notification_forward_url must be an http(s) URL.",
                    StatusCode::BAD_REQUEST,
                ),
                "notification_forward_url",
            ),
        ),
        (
            json!({"name": "x", "type": "stripe", "stripe": {"stripe_secret_key": "pk_live_123"}}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body(
                    "parameter_error",
                    "stripe.stripe_secret_key is a publishable key (pk_…). Use a restricted key \
                     (rk_…) or a secret key (sk_…).",
                    StatusCode::BAD_REQUEST,
                ),
                "stripe.stripe_secret_key",
            ),
        ),
        (
            json!({"name": "x", "type": "stripe", "stripe": {"stripe_connect_account_id": "acct_1"}}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body(
                    "parameter_error",
                    "stripe.stripe_connect_account_id is set by Connect with Stripe, not through \
                     the API.",
                    StatusCode::BAD_REQUEST,
                ),
                "stripe.stripe_connect_account_id",
            ),
        ),
        (
            json!({"name": "x", "type": "amazon", "amazon": {"sns_topic_arn": "arn:aws:sns:us-east-1:42:topic"}}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body(
                    "parameter_error",
                    "amazon.sns_topic_arn must be an SNS topic ARN such as \
                     arn:aws:sns:us-east-1:123456789012:topic.",
                    StatusCode::BAD_REQUEST,
                ),
                "amazon.sns_topic_arn",
            ),
        ),
        (
            json!({"name": "x", "type": "paddle", "paddle": {"paddle_api_key": "live_abc123"}}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body(
                    "parameter_error",
                    "paddle.paddle_api_key is a client-side token (live_… or test_…). Use a \
                     server-side API key (pdl_live_apikey_… or pdl_sdbx_apikey_…) from Paddle → \
                     Developer tools → Authentication.",
                    StatusCode::BAD_REQUEST,
                ),
                "paddle.paddle_api_key",
            ),
        ),
        (
            json!({"name": "x", "type": "roku", "roku": {"roku_channel_id": "bad id"}}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body(
                    "parameter_error",
                    "roku.roku_channel_id must be the channel id shown on the Roku channel page.",
                    StatusCode::BAD_REQUEST,
                ),
                "roku.roku_channel_id",
            ),
        ),
        (
            json!({"name": "x", "type": "galaxy", "galaxy": {"galaxy_service_account_id": "no"}}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body(
                    "parameter_error",
                    "galaxy.galaxy_service_account_id must be the service account id shown in \
                     Seller Portal → Assistance → API Service.",
                    StatusCode::BAD_REQUEST,
                ),
                "galaxy.galaxy_service_account_id",
            ),
        ),
        (
            json!({"name": "x".repeat(256), "type": "test_store"}),
            StatusCode::BAD_REQUEST,
            with_param(
                error_body(
                    "parameter_error",
                    "name: String must contain at most 255 character(s)",
                    StatusCode::BAD_REQUEST,
                ),
                "name",
            ),
        ),
    ];
    for (payload, expected_status, expected_body) in app_errors {
        let (status, body) =
            post(&router, &path("proj_keys", "apps"), ADMIN, payload.clone()).await;
        assert_eq!(status, expected_status, "{payload} {body}");
        assert_eq!(body, expected_body, "{payload}");
    }

    // A store secret is sealed into `apps.secrets`, never stored in clear. This router has no
    // FULLREVENUE_ENCRYPTION_KEY / FULLREVENUE_SIGNING_KEY, so the TypeScript's no-key behaviour
    // applies: `plain:`, which the API still never returns.
    let (status, body) = post(
        &router,
        &path("proj_keys", "apps"),
        ADMIN,
        json!({"name": "Amazon", "type": "amazon", "amazon": {"package_name": "com.example.fire", "shared_secret": "abc123"}}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["type"], json!("amazon"));
    assert_eq!(body["amazon"]["package_name"], json!("com.example.fire"));
    assert!(
        body.get("secrets").is_none(),
        "a secret never leaves the API: {body}"
    );
    let row = client
        .query_one(
            "select credentials, secrets, secret_hints from apps \
             where project_id = 'proj_keys' and name = 'Amazon'",
            &[],
        )
        .await
        .expect("the app row");
    let credentials: Value = row.get("credentials");
    assert_eq!(
        credentials.get("shared_secret"),
        None,
        "a store secret is not kept in credentials: {credentials}"
    );
    let secrets: Option<String> = row.get("secrets");
    assert!(
        secrets
            .as_deref()
            .is_some_and(|value| value.starts_with("plain:")),
        "{secrets:?}"
    );
    let hints: Value = row.get("secret_hints");
    assert_eq!(hints, json!({"shared_secret": "set"}));

    // Roles and scopes: a developer may create an app, a viewer may not, and the app scopes hold.
    let (status, body) = post(
        &router,
        &path("proj_keys", "apps"),
        DEVELOPER,
        json!({"name": "Developer app", "type": "test_store"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = post(
        &router,
        &path("proj_keys", "apps"),
        VIEWER,
        json!({"name": "Viewer app", "type": "test_store"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Your role in this project (viewer) does not allow this. Ask a project admin.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_keys", "apps"),
        None,
        Some("Bearer sk_keys_apps"),
        Some(&json!({"name": "Read key app", "type": "test_store"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "This API key is missing the permission(s): project_configuration:apps:read_write.",
            StatusCode::FORBIDDEN
        )
    );
    let (status, body) = call(
        &router,
        Method::POST,
        &path("proj_keys", "apps"),
        None,
        Some("Bearer sk_keys_apps_write"),
        Some(&json!({"name": "Write key app", "type": "test_store"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // ---- 13. Delete an app: the body, the 404s and the cascade. ------------------------------
    let doomed_id = body["id"].as_str().unwrap().to_owned();
    let doomed_product = format!("prod_doomed_{}", &doomed_id[3..]);
    client
        .execute(
            "insert into products (id, project_id, app_id, store_identifier, type, state, created_at) \
             values ($1, 'proj_keys', $2, 'doomed_monthly', 'subscription', 'active', $3)",
            &[&doomed_product, &doomed_id, &ts(NOW)],
        )
        .await
        .expect("insert a product for the app");
    client
        .execute(
            "insert into store_listings (app_id, project_id, store_identifier, type, refreshed_at) \
             values ($1, 'proj_keys', 'doomed_monthly', 'subscription', $2)",
            &[&doomed_id, &ts(NOW)],
        )
        .await
        .expect("insert a listing for the app");
    let (status, deleted) = delete(
        &router,
        &path("proj_keys", &format!("apps/{doomed_id}")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(
        deleted,
        json!({"object": "app", "id": doomed_id, "deleted_at": ms(NOW)})
    );
    assert_eq!(
        count_by(
            &client,
            "select count(*) from apps where id = $1",
            &doomed_id
        )
        .await,
        0
    );
    assert_eq!(
        count_by(
            &client,
            "select count(*) from products where app_id = $1",
            &doomed_id
        )
        .await,
        0
    );
    assert_eq!(
        count_by(
            &client,
            "select count(*) from store_listings where app_id = $1",
            &doomed_id
        )
        .await,
        0
    );
    let (status, body) = get(
        &router,
        &path("proj_keys", &format!("apps/{doomed_id}")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body("resource_missing", "App not found.", StatusCode::NOT_FOUND)
    );
    let (status, body) = delete(
        &router,
        &path("proj_keys", &format!("apps/{doomed_id}")),
        ADMIN,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        body,
        error_body("resource_missing", "App not found.", StatusCode::NOT_FOUND)
    );
    let (status, body) = delete(&router, &path("proj_keys", "apps/app_keys_other"), ADMIN).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = delete(&router, &path("proj_keys", "apps/app_keys_ios"), VIEWER).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        error_body(
            "authorization_error",
            "Your role in this project (viewer) does not allow this. Ask a project admin.",
            StatusCode::FORBIDDEN
        )
    );

    drop(client);
}
