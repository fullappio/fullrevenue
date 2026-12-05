//! Secret API keys: the dashboard's API keys page (`GET`, `POST` and `DELETE`).
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/extensions.ts` (`keyShape`, the three routes, the escalation rule,
//!   the Cloud confirmed-email rule, `KeyCreate`);
//! - `apps/server/src/services/auth.ts` (`createSecretKey`: 24 random bytes as hex, `sk_…`,
//!   `key_` + its first ten characters, the SHA-256 hash as the stored value, the first seven
//!   characters as `prefix`);
//! - `apps/server/src/routes/v2/index.ts` (`last_used_at`, recorded by the middleware and read here).
//!
//! Wire rules kept exactly:
//! - the list is `{object:"list", items, next_page, url}` with in-memory `(created_at, id)` paging,
//!   `limit` clamped to 1..100, an unknown cursor answering 400 (never a silent restart);
//! - `keyShape` is `{object:"api_key", id, name, prefix, permissions, created_at, last_used_at}`, and
//!   only `POST` adds `key`: the plaintext is returned once and never stored;
//! - `permissions` defaults to `["*"]`; a caller cannot grant what it does not hold (a wildcard
//!   needs a dashboard user or a key holding `*`; any other permission needs `allows`);
//! - a validation failure is the zod one: `${path}: ${message}` as the parameter_error message, the
//!   path as `param` (`name`, `permissions.0`), a non-object body having no `param`.
//!
//! Scope: `project_configuration:api_keys:read` for the list and `…:read_write` for the writes,
//! which the `developer` role lacks, exactly like RevenueCat's.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde_json::{Value, json};

use crate::AppState;
use crate::state::Edition;
use crate::v2::{
    self, Principal, V2Error, allows, authorize, authorize_principal, database, paginate,
    read_json, utf16_len, zod_issue, zod_type,
};

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/api_keys", get(list).post(create))
        .route(
            "/v2/projects/{project_id}/api_keys/{key_id}",
            axum::routing::delete(revoke),
        )
}

// ---- Handlers -------------------------------------------------------------------------------

async fn list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn list_answer(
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
        "project_configuration:api_keys:read",
    )
    .await?;
    let rows = fr_db::api_keys::list(&client, project_id).await?;
    let body = paginate(
        uri,
        query,
        &rows,
        |row| row.id.clone(),
        |row| row.created_at.timestamp_millis(),
        key_json,
    )?;
    drop(client);
    Ok(body)
}

async fn create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match create_answer(&state, &project_id, &headers, &body).await {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<(StatusCode, Value), V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:api_keys:read_write",
    )
    .await?;
    let parsed = parse_key_create(&read_json(body)?)?;
    let permissions = parsed.permissions.unwrap_or_else(|| vec!["*".to_owned()]);

    // FullRevenue Cloud: secret keys need a confirmed email address.
    if let Principal::User { user_id, .. } = &principal
        && state.edition() == Edition::Cloud
        && fr_db::api_keys::email_verified_at(&client, user_id)
            .await?
            .is_none()
    {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Confirm your email address before creating secret API keys. We sent you a link when you \
             signed up; you can send a new one from the banner.",
        ));
    }

    // A key can only mint keys with permissions it holds itself. A wildcard needs the caller to
    // hold `*` (for a key) or to be a dashboard user; anything else is checked with `allows`.
    let escalates: Vec<&str> = permissions
        .iter()
        .filter(|permission| {
            if permission.as_str() == "*" || permission.ends_with(":*") {
                matches!(
                    &principal,
                    Principal::Key { permissions, .. }
                        if !permissions.iter().any(|held| held == "*")
                )
            } else {
                !allows(&principal, permission)
            }
        })
        .map(String::as_str)
        .collect();
    if !escalates.is_empty() {
        return Err(V2Error {
            status: StatusCode::FORBIDDEN,
            kind: "authorization_error",
            message: format!(
                "You cannot grant permissions you do not have: {}.",
                escalates.join(", ")
            ),
            param: Some("permissions".to_owned()),
            retryable: false,
        });
    }

    let (id, key) = secret_key()?;
    fr_db::api_keys::insert(
        &client,
        &fr_db::api_keys::NewApiKey {
            id: &id,
            project_id,
            name: &parsed.name,
            hash: &fr_db::models::sha256_hex(&key),
            prefix: &key[..7],
            permissions: &permissions,
        },
    )
    .await?;
    let row = fr_db::api_keys::find(&client, project_id, &id)
        .await?
        .ok_or_else(|| V2Error::internal("the key inserted a moment ago is gone"))?;
    let mut answer = key_json(&row);
    answer["key"] = json!(key);
    drop(client);
    Ok((StatusCode::CREATED, answer))
}

async fn revoke(
    State(state): State<AppState>,
    Path((project_id, key_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match revoke_answer(&state, &project_id, &key_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn revoke_answer(
    state: &AppState,
    project_id: &str,
    key_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:api_keys:read_write",
    )
    .await?;
    let row = fr_db::api_keys::find(&client, project_id, key_id)
        .await?
        .ok_or_else(|| v2::not_found("API key"))?;
    fr_db::api_keys::delete(&client, project_id, &row.id).await?;
    let now = v2::request_now(state);
    drop(client);
    Ok(json!({
        "object": "api_key",
        "id": row.id,
        "deleted_at": now.timestamp_millis(),
    }))
}

// ---- `keyShape` -----------------------------------------------------------------------------

/// `keyShape`: never the key, never the hash; the plaintext is added by [`create_answer`] alone.
fn key_json(row: &fr_db::api_keys::ApiKeyListRow) -> Value {
    json!({
        "object": "api_key",
        "id": row.id,
        "name": row.name,
        "prefix": row.prefix,
        "permissions": row.permissions,
        "created_at": row.created_at.timestamp_millis(),
        "last_used_at": row.last_used_at.map(|used| used.timestamp_millis()),
    })
}

// ---- `KeyCreate` and `createSecretKey` ------------------------------------------------------

/// `KeyCreate` after zod: the trimmed name and the optional permissions.
#[derive(Debug)]
pub(crate) struct KeyCreate {
    pub(crate) name: String,
    pub(crate) permissions: Option<Vec<String>>,
}

/// `body(c, KeyCreate)` with zod's issue order and messages.
pub(crate) fn parse_key_create(body: &Value) -> Result<KeyCreate, V2Error> {
    let Some(object) = body.as_object() else {
        return Err(zod_issue(
            "",
            format!("Expected object, received {}", zod_type(body)),
        ));
    };

    // `z.string().trim().min(1).max(100)`: trim runs first, then the length checks.
    let name = match object.get("name") {
        None => return Err(zod_issue("name", "Required")),
        Some(Value::String(text)) => text.trim().to_owned(),
        Some(other) => {
            return Err(zod_issue(
                "name",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    let name_len = utf16_len(&name);
    if name_len < 1 {
        return Err(zod_issue(
            "name",
            "String must contain at least 1 character(s)",
        ));
    }
    if name_len > 100 {
        return Err(zod_issue(
            "name",
            "String must contain at most 100 character(s)",
        ));
    }

    // `z.array(z.string().min(1).max(200)).min(1).max(100).optional()`: zod checks the array's own
    // length first, then parses the items in order.
    let permissions = match object.get("permissions") {
        None => None,
        Some(Value::Array(items)) => {
            // zod checks the array's own length before parsing the items.
            if items.is_empty() {
                return Err(zod_issue(
                    "permissions",
                    "Array must contain at least 1 element(s)",
                ));
            }
            if items.len() > 100 {
                return Err(zod_issue(
                    "permissions",
                    "Array must contain at most 100 element(s)",
                ));
            }
            let mut values = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let Value::String(text) = item else {
                    return Err(zod_issue(
                        &format!("permissions.{index}"),
                        format!("Expected string, received {}", zod_type(item)),
                    ));
                };
                let len = utf16_len(text);
                if len < 1 {
                    return Err(zod_issue(
                        &format!("permissions.{index}"),
                        "String must contain at least 1 character(s)",
                    ));
                }
                if len > 200 {
                    return Err(zod_issue(
                        &format!("permissions.{index}"),
                        "String must contain at most 200 character(s)",
                    ));
                }
                values.push(text.clone());
            }
            Some(values)
        }
        Some(other) => {
            return Err(zod_issue(
                "permissions",
                format!("Expected array, received {}", zod_type(other)),
            ));
        }
    };

    Ok(KeyCreate { name, permissions })
}

/// `createSecretKey`: `sk_` + 24 random bytes as hex; the id is `key_` + its first ten characters.
fn secret_key() -> Result<(String, String), V2Error> {
    let mut bytes = [0u8; 24];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| V2Error::internal(format!("no randomness: {error}")))?;
    let raw: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok((format!("key_{}", &raw[..10]), format!("sk_{raw}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_shape_is_the_typescript_one() {
        let row = fr_db::api_keys::ApiKeyListRow {
            id: "key_0123456789".to_owned(),
            name: "Backend".to_owned(),
            prefix: "sk_ab12".to_owned(),
            permissions: vec!["*".to_owned()],
            last_used_at: None,
            created_at: chrono::DateTime::from_timestamp_millis(1_767_225_600_000).unwrap(),
        };
        assert_eq!(
            key_json(&row),
            json!({
                "object": "api_key",
                "id": "key_0123456789",
                "name": "Backend",
                "prefix": "sk_ab12",
                "permissions": ["*"],
                "created_at": 1_767_225_600_000i64,
                "last_used_at": null,
            })
        );
        let mut used = row;
        used.last_used_at =
            Some(chrono::DateTime::from_timestamp_millis(1_767_225_660_000).unwrap());
        assert_eq!(key_json(&used)["last_used_at"], json!(1_767_225_660_000i64));
    }

    #[test]
    fn validation_messages_match_zod() {
        let issue = |body: Value| {
            let error = parse_key_create(&body).expect_err("invalid body");
            (error.status, error.message, error.param)
        };
        assert_eq!(
            issue(json!([])),
            (
                StatusCode::BAD_REQUEST,
                "Expected object, received array".to_owned(),
                None
            )
        );
        assert_eq!(
            issue(json!({})),
            (
                StatusCode::BAD_REQUEST,
                "name: Required".to_owned(),
                Some("name".to_owned())
            )
        );
        assert_eq!(
            issue(json!({"name": null})).1,
            "name: Expected string, received null"
        );
        assert_eq!(
            issue(json!({"name": "   "})).1,
            "name: String must contain at least 1 character(s)"
        );
        assert_eq!(
            issue(json!({"name": "x".repeat(101)})).1,
            "name: String must contain at most 100 character(s)"
        );
        // Trim runs before the length checks: 101 characters with padding is 100 after the trim.
        let padded = format!(" {} ", "x".repeat(100));
        assert_eq!(
            parse_key_create(&json!({"name": padded}))
                .unwrap()
                .name
                .len(),
            100
        );
        assert_eq!(
            issue(json!({"name": "ok", "permissions": []})),
            (
                StatusCode::BAD_REQUEST,
                "permissions: Array must contain at least 1 element(s)".to_owned(),
                Some("permissions".to_owned())
            )
        );
        assert_eq!(
            issue(json!({"name": "ok", "permissions": [""]})).1,
            "permissions.0: String must contain at least 1 character(s)"
        );
        assert_eq!(
            issue(json!({"name": "ok", "permissions": [1]})).1,
            "permissions.0: Expected string, received number"
        );
        assert_eq!(
            issue(json!({"name": "ok", "permissions": ["x".repeat(201)]})).1,
            "permissions.0: String must contain at most 200 character(s)"
        );
        assert_eq!(
            issue(json!({"name": "ok", "permissions": [1, ""]})).1,
            "permissions.0: Expected string, received number"
        );
        let many = Value::Array((0..101).map(|i| json!(format!("p{i}"))).collect());
        assert_eq!(
            issue(json!({"name": "ok", "permissions": many})).1,
            "permissions: Array must contain at most 100 element(s)"
        );
        // zod checks the array's length before parsing its items.
        let mut mixed = vec![json!(1)];
        mixed.extend((0..100).map(|i| json!(format!("p{i}"))));
        assert_eq!(
            issue(json!({"name": "ok", "permissions": Value::Array(mixed)})).1,
            "permissions: Array must contain at most 100 element(s)"
        );
        assert_eq!(
            issue(json!({"name": "ok", "permissions": null})).1,
            "permissions: Expected array, received null"
        );
        // Unknown members are stripped by the zod object, not rejected.
        let parsed = parse_key_create(&json!({"name": " key ", "extra": true})).unwrap();
        assert_eq!(parsed.name, "key");
        assert!(parsed.permissions.is_none());
    }

    #[test]
    fn secret_keys_are_random_and_shaped_like_create_secret_key() {
        let (id, key) = secret_key().unwrap();
        assert!(key.starts_with("sk_"), "{key}");
        assert_eq!(key.len(), 51);
        assert!(key[3..].bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(id, format!("key_{}", &key[3..13]));
        assert_ne!(secret_key().unwrap().1, key);
    }
}
