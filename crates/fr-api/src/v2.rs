//! API v2 plumbing the first dashboard routes need: the RevenueCat error body, the two principals
//! and the project check.
//!
//! Sources: `apps/server/src/routes/v2/index.ts` (the `/v2/*` auth middleware),
//! `apps/server/src/routes/v2/project-access.ts` (membership and role),
//! `apps/server/src/routes/v2/common.ts` (`V2Error`, `v2ErrorBody`, `allows` and `scope`) and
//! `apps/server/src/services/sessions.ts` (`sessionUser`, `SESSION_COOKIE`).
//!
//! Two callers, exactly like the TypeScript:
//! - `Authorization: Bearer sk_…`: a secret key bound to one project, checked against `api_keys`;
//!   another project's id is a 404 so ids cannot be probed.
//! - the dashboard session cookie `fr_session`: a session row that has not expired, then the user's
//!   membership in the project. A missing or expired session is the same 401 as a missing key.
//!
//! Scope checks: a key's `permissions` hold `*`, an exact scope, a `read_write` scope (which implies
//! `read`) or a prefix wildcard (`customer_information:*`). Dashboard roles: `viewer` gets read
//! scopes, `developer` everything except creating secret keys, `admin` everything; any other role is
//! refused, exactly like `allows`.
//!
//! Enterprise extensions (custom roles, enforced single sign-on, organization membership) are
//! applied to the dashboard principal exactly like `userProjectPrincipal` calls the `ee/` extension:
//! the project's organization is checked, a person who joined through a project invite becomes an
//! organization member, enforced single sign-on denies a password session, and a custom role id
//! replaces the built-in role's scopes with the role's own.
//!
//! The Cloud go-live gate (`live_gate.rs`, 402 `plan_required` for a paused project) is one layer
//! `crate::router_with_state` mounts over every `/v2/projects/{id}/…` request.
//!
//! Known gaps versus the TypeScript (recorded in the block report): the audit log, subscriber tokens
//! (`frat_…` answers 401 here, 403 in TypeScript) and OAuth keys' extra columns.

use std::collections::BTreeSet;

use axum::Json;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::AppState;
use fr_db::DbError;

/// A failure with the exact v2 error body (`v2ErrorBody` in `routes/v2/common.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct V2Error {
    pub(crate) status: StatusCode,
    /// The `type` string: `parameter_error`, `authentication_error`, …
    pub(crate) kind: &'static str,
    pub(crate) message: String,
    pub(crate) param: Option<String>,
    /// `V2Error`'s fifth constructor argument: true for a 5xx and for the retry route's 409.
    pub(crate) retryable: bool,
}

impl V2Error {
    pub(crate) fn new(status: StatusCode, kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            kind,
            message: message.into(),
            param: None,
            retryable: status.is_server_error(),
        }
    }

    pub(crate) fn param(message: impl Into<String>, param: &str) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            kind: "parameter_error",
            message: message.into(),
            param: Some(param.to_owned()),
            retryable: false,
        }
    }

    /// `new V2Error(409, "resource_locked_error", …, undefined, true)`: the retry route's answer
    /// while a job run holds the delivery's lease.
    pub(crate) fn locked(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            kind: "resource_locked_error",
            message: message.into(),
            param: None,
            retryable: true,
        }
    }

    /// `new V2Error(status, type, message, param)`, the form the test event's pause uses.
    pub(crate) fn with_param(mut self, param: &str) -> Self {
        self.param = Some(param.to_owned());
        self
    }

    /// `v2ErrorResponse`'s answer to an unexpected failure: a generic body, retryable, logged.
    pub(crate) fn internal(cause: impl std::fmt::Display) -> Self {
        eprintln!("v2 error: {cause}");
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            kind: "server_error",
            message: "There was an internal server error.".to_owned(),
            param: None,
            retryable: true,
        }
    }

    pub(crate) fn body(&self) -> Value {
        let mut body = json!({
            "object": "error",
            "type": self.kind,
            "message": self.message,
        });
        if let Some(param) = &self.param {
            body["param"] = json!(param);
        }
        body["doc_url"] = json!(format!(
            "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#{}",
            self.kind.replace('_', "-")
        ));
        body["retryable"] = json!(self.retryable);
        // The go-live gate (`live-gate.ts`): where the owner starts Pro.
        if self.kind == "plan_required" {
            body["upgrade_url"] = json!("https://up.vocostar.com/account/billing");
        }
        body
    }
}

impl IntoResponse for V2Error {
    fn into_response(self) -> Response {
        (self.status, Json(self.body())).into_response()
    }
}

impl From<DbError> for V2Error {
    fn from(error: DbError) -> Self {
        // A raw query's failure (the import's SQL, the account overview's page): the message never
        // leaves the server, the caller gets the generic retryable body.
        Self::internal(error)
    }
}

impl From<fr_db::ConnectError> for V2Error {
    fn from(error: fr_db::ConnectError) -> Self {
        Self::internal(error)
    }
}

impl From<fr_db::models::QueryError> for V2Error {
    fn from(error: fr_db::models::QueryError) -> Self {
        // Print the database's own message so a production log names the failing statement.
        if let fr_db::models::QueryError::Database(database) = &error {
            eprintln!("v2 db error: {}", database.message());
        }
        Self::internal(error)
    }
}

/// The dashboard cookie (`SESSION_COOKIE` in `services/sessions.ts`).
const SESSION_COOKIE: &str = "fr_session";

/// Who is calling, reduced to what the scope check reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Principal {
    Key {
        /// `api_keys.id`, for the `last_used_at` bookkeeping.
        id: String,
        permissions: Vec<String>,
    },
    User {
        user_id: String,
        role: String,
        /// A custom role's permissions (`projectAccess`): `None` for a built-in role, `Some` — possibly
        /// empty — when an enterprise extension gave the principal an explicit list. Checked like a
        /// key's permissions.
        permissions: Option<Vec<String>>,
    },
}

/// Resolves the caller and checks the project, in the middleware's order:
/// key (with `projectId`), then the session cookie, then the project membership.
pub(crate) async fn principal(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<Principal, V2Error> {
    // FullRevenue AI's own API calls (`ASSISTANT_CTX`): only from this process, only for the
    // project and person the assistant acts for.
    if let Some(value) = headers.get(IN_PROCESS_HEADER) {
        let parsed = value.to_str().ok().and_then(parse_in_process);
        let Some((project, user_id)) = parsed.filter(|(project, _)| *project == project_id) else {
            return Err(V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Project not found.",
            ));
        };
        let role = fr_db::metrics::membership_role(client, user_id, project)
            .await?
            .ok_or_else(|| {
                V2Error::new(
                    StatusCode::NOT_FOUND,
                    "resource_missing",
                    "Project not found.",
                )
            })?;
        return Ok(Principal::User {
            user_id: user_id.to_owned(),
            role,
            permissions: None,
        });
    }

    let authorization = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty());

    if let Some(raw) = authorization {
        let key = bearer_value(raw);
        if key.starts_with("sk_") {
            let hash = fr_db::models::sha256_hex(key);
            let Some(row) = fr_db::models::api_key_by_hash(client, &hash).await? else {
                return Err(V2Error::new(
                    StatusCode::UNAUTHORIZED,
                    "authentication_error",
                    "Invalid API key.",
                ));
            };
            // Record usage at most once a minute per key, before the project check, like the
            // TypeScript middleware (a request on another project's id still counts as usage).
            fr_db::api_keys::touch_last_used(client, &row.id, now).await?;
            if row.project_id != project_id {
                return Err(V2Error::new(
                    StatusCode::NOT_FOUND,
                    "resource_missing",
                    "Project not found.",
                ));
            }
            return Ok(Principal::Key {
                id: row.id,
                permissions: row.permissions,
            });
        }
        // A public app key (or a subscriber token) is known but cannot call v2; an unknown key is a
        // 401, like `resolveKey` returning null.
        match crate::sdk::sdk_auth::resolve_key(client, key).await? {
            Some(_) => {
                return Err(V2Error::new(
                    StatusCode::FORBIDDEN,
                    "authorization_error",
                    "API v2 requires a secret API key (sk_...). Public app keys only work with the \
                     SDK endpoints.",
                ));
            }
            None => {
                return Err(V2Error::new(
                    StatusCode::UNAUTHORIZED,
                    "authentication_error",
                    "Invalid API key.",
                ));
            }
        }
    }

    let session_id = session_cookie(headers).ok_or_else(missing_key)?;
    let user = fr_db::ee::session_user(client, &session_id, now)
        .await?
        .ok_or_else(missing_key)?;
    let role = fr_db::metrics::membership_role(client, &user.id, project_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Project not found.",
            )
        })?;
    let permissions =
        project_permissions(client, state, &user, &session_id, project_id, &role).await?;
    Ok(Principal::User {
        user_id: user.id,
        role,
        permissions,
    })
}

/// `userProjectPrincipal`'s enterprise step: the project's organization, enforced single sign-on and
/// custom roles. `None` keeps the built-in role's scopes; `Some` replaces them.
async fn project_permissions(
    client: &fr_db::Client,
    state: &AppState,
    user: &fr_db::ee::UserRow,
    session_id: &str,
    project_id: &str,
    role: &str,
) -> Result<Option<Vec<String>>, V2Error> {
    let Some(ee) = state.enterprise().filter(|ee| ee.enabled()) else {
        return Ok(None);
    };
    let Some((org_id, sso_enforced)) = fr_db::ee::project_organization(client, project_id).await?
    else {
        // A project outside any organization: built-in roles only.
        return Ok(if fr_ee::access::is_builtin(role) {
            None
        } else {
            Some(Vec::new())
        });
    };
    let features = crate::ee::org_features(client, ee, &org_id).await?;
    let member = fr_db::ee::member_row(client, &org_id, &user.id).await?;
    // Deprovisioned people keep no access, even through a membership added later by hand.
    if member.as_ref().is_some_and(|member| !member.active) {
        return Err(V2Error::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            "Project not found.",
        ));
    }
    // Someone who joined an organization project through a project invite becomes an organization
    // member, so the member list, seats and access reviews include them. The insert only lands while
    // the project membership still exists, so a request that raced their removal cannot add them back.
    if member.is_none() {
        fr_db::ee::insert_member_from_project(client, &org_id, &user.id, project_id).await?;
    }
    let owner = member.as_ref().is_some_and(|member| member.role == "owner");
    if sso_enforced
        && features.iter().any(|feature| feature == "sso")
        && !owner
        && must_use_sso(client, &org_id, &user.email).await?
        && !fr_db::ee::sso_session_exists(client, session_id, &org_id).await?
    {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "This project's organization requires single sign-on. Sign out, then sign in with SSO.",
        ));
    }
    if fr_ee::access::is_builtin(role) {
        return Ok(None);
    }
    let custom = if features.iter().any(|feature| feature == "custom_roles") {
        fr_db::ee::custom_role_for(client, project_id, role).await?
    } else {
        None
    };
    Ok(Some(
        custom
            .map(|role| {
                role.scopes
                    .into_iter()
                    .filter(|scope| {
                        !fr_ee::access::ADMIN_ONLY_SCOPES
                            .iter()
                            .any(|admin| admin == scope)
                    })
                    .collect()
            })
            .unwrap_or_default(),
    ))
}

/// `mustUseSso`: required single sign-on covers people whose email domain the organization verified.
pub(crate) async fn must_use_sso(
    client: &fr_db::Client,
    org_id: &str,
    email: &str,
) -> Result<bool, V2Error> {
    let domain = fr_ee::sso::email_domain(email);
    if domain.is_empty() {
        return Ok(false);
    }
    let domains = fr_db::ee::verified_domains(client, org_id).await?;
    Ok(domains.iter().any(|verified| verified == &domain))
}

fn missing_key() -> V2Error {
    V2Error::new(
        StatusCode::UNAUTHORIZED,
        "authentication_error",
        "Missing API key. Send Authorization: Bearer <secret key>.",
    )
}

/// The header FullRevenue AI's in-process API calls carry (the TypeScript keeps the actor in a
/// `WeakMap` keyed by the request object instead): `<process secret>:<project id>:<user id>`.
/// The secret is random per process and never leaves it, so a request from outside cannot carry a
/// valid value.
pub(crate) const IN_PROCESS_HEADER: &str = "x-fullrevenue-in-process";

fn in_process_secret() -> &'static str {
    static SECRET: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SECRET.get_or_init(|| {
        let mut bytes = [0u8; 32];
        // Without randomness the header can never verify: an empty secret is refused below.
        if getrandom::getrandom(&mut bytes).is_err() {
            return String::new();
        }
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    })
}

/// The header value for one in-process call made for `user_id` in `project_id`.
pub(crate) fn in_process_value(project_id: &str, user_id: &str) -> String {
    format!("{}:{project_id}:{user_id}", in_process_secret())
}

fn parse_in_process(value: &str) -> Option<(&str, &str)> {
    use subtle::ConstantTimeEq;
    let secret = in_process_secret();
    let (given, rest) = value.split_once(':')?;
    let same: bool = given.as_bytes().ct_eq(secret.as_bytes()).into();
    if secret.is_empty() || !same {
        return None;
    }
    let (project, user) = rest.split_once(':')?;
    (!project.is_empty() && !user.is_empty()).then_some((project, user))
}

/// `header.replace(/^Bearer\s+/i, "").trim()`.
fn bearer_value(raw: &str) -> &str {
    let trimmed = raw.trim();
    // `get` keeps a multi-byte character from splitting at byte 6.
    if let Some(prefix) = trimmed.get(..6)
        && prefix.eq_ignore_ascii_case("bearer")
    {
        let rest = &trimmed[6..];
        if rest.starts_with(char::is_whitespace) {
            return rest.trim_start();
        }
    }
    trimmed
}

/// `getCookie(c, "fr_session")`: the first cookie with that name, decoded as the browser sent it.
pub(crate) fn session_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| {
            let (name, value) = pair.trim().split_once('=')?;
            // `cookie` (Hono's parser) unquotes a quoted value.
            (name == SESSION_COOKIE).then(|| value.trim_matches('"').to_owned())
        })
        .next()
}

/// `scope(...)`: 403 with the caller-specific message when the scope is missing.
pub(crate) fn require_scope(principal: &Principal, scope: &str) -> Result<(), V2Error> {
    if allows(principal, scope) {
        return Ok(());
    }
    Err(V2Error::new(
        StatusCode::FORBIDDEN,
        "authorization_error",
        match principal {
            Principal::User {
                role, permissions, ..
            } => format!(
                "Your role in this project ({}) does not allow this. Ask a project admin.",
                if permissions.is_some() {
                    "a custom role".to_owned()
                } else {
                    role.clone()
                }
            ),
            Principal::Key { .. } => {
                format!("This API key is missing the permission(s): {scope}.")
            }
        },
    ))
}

/// `scope(...scopes)`: every scope is required and the message lists the missing ones, like the
/// TypeScript middleware's `scopes.filter((s) => !allows(p, s))`.
pub(crate) fn require_scopes(principal: &Principal, scopes: &[&str]) -> Result<(), V2Error> {
    let missing: Vec<&str> = scopes
        .iter()
        .copied()
        .filter(|scope| !allows(principal, scope))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(V2Error::new(
        StatusCode::FORBIDDEN,
        "authorization_error",
        match principal {
            Principal::User {
                role, permissions, ..
            } => format!(
                "Your role in this project ({}) does not allow this. Ask a project admin.",
                if permissions.is_some() {
                    "a custom role".to_owned()
                } else {
                    role.clone()
                }
            ),
            Principal::Key { .. } => {
                format!(
                    "This API key is missing the permission(s): {}.",
                    missing.join(", ")
                )
            }
        },
    ))
}

/// `allows(p, scope)`.
pub(crate) fn allows(principal: &Principal, scope: &str) -> bool {
    match principal {
        Principal::User {
            role, permissions, ..
        } => match permissions {
            // A custom role's scopes are checked like a key's permissions.
            Some(permissions) => allows_key(permissions, scope),
            None => match role.as_str() {
                "viewer" => scope.ends_with(":read"),
                "developer" => scope != "project_configuration:api_keys:read_write",
                "admin" => true,
                _ => false,
            },
        },
        Principal::Key { permissions, .. } => allows_key(permissions, scope),
    }
}

/// `allows(p, scope)` for a key's permission list.
fn allows_key(permissions: &[String], scope: &str) -> bool {
    if permissions.iter().any(|p| p == "*" || p == scope) {
        return true;
    }
    if let Some(read) = scope.strip_suffix(":read")
        && permissions
            .iter()
            .any(|p| p == &format!("{read}:read_write"))
    {
        return true;
    }
    permissions
        .iter()
        .any(|p| p.ends_with(":*") && scope.starts_with(&p[..p.len() - 1]))
}

/// The request time truncated to milliseconds: JS `Date` has no finer precision, and the TypeScript
/// clock (`deps.now()`) is a `Date`.
pub(crate) fn request_now(state: &AppState) -> DateTime<Utc> {
    let now = state.now();
    DateTime::from_timestamp_millis(now.timestamp_millis()).unwrap_or(now)
}

/// `notFound(what)` (`routes/v2/common.ts`): a 404 whose message names the object.
pub(crate) fn not_found(what: &str) -> V2Error {
    V2Error::new(
        StatusCode::NOT_FOUND,
        "resource_missing",
        format!("{what} not found."),
    )
}

/// `Number(value)`, including the forms `f64::from_str` rejects: `""` is 0, `0x10` is 16 and so on.
/// `None` when JavaScript would answer `NaN` or an infinity.
pub(crate) fn js_number(value: &str) -> Option<f64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Some(0.0);
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(digits) = trimmed.strip_prefix(prefix) {
            return i64::from_str_radix(digits, radix).ok().map(|n| n as f64);
        }
    }
    fr_core::js::parse_js_number(trimmed)
}

/// Project settings, audit, exports, collaborators and role mappings (self-contained until the
/// router merge). `#[path]` keeps the module declared without editing `lib.rs`.
#[path = "settings.rs"]
pub(crate) mod settings;

/// FullRevenue AI conversations and the self-host SSE chat runtime (self-contained until the router
/// merge). Declared here so the block needs no `lib.rs` edit.
pub(crate) mod assistant;
pub(crate) mod insights;

/// Scheduled data exports (CSV files of transactions, customers, subscriptions, events, paywall
/// events and the virtual-currency ledger, on a schedule, to a bucket or by email). Declared here
/// so the block needs no `lib.rs` edit; `crate::exports::routes` merges it.
#[path = "data_exports.rs"]
pub(crate) mod data_exports;

/// The account-wide Overview: `GET /v2/overview` and `/v2/overview/transactions`. Declared here so
/// the block needs no `lib.rs` edit; `lib.rs` merges `v2::account_overview::routes()`.
#[path = "account_overview.rs"]
pub(crate) mod account_overview;

/// App setup actions (credential checks, mass extension, StoreKit configuration, store product
/// import): `crate::apps_setup` next to this file, declared here for the same reason.
#[path = "apps_setup.rs"]
pub(crate) mod apps_setup;

/// The migration import (`fullrevenue-cli import`): customers, an app's public key, status.
#[path = "import_v2.rs"]
pub(crate) mod import_v2;

/// The Cloud go-live gate on `/v2/projects/{id}/…` (`routes/v2/live-gate.ts`), mounted as one
/// layer by `crate::router_with_state`.
pub(crate) mod live_gate;

/// The project audit log's writer (`routes/v2/audit.ts` `auditMiddleware`), mounted as one layer by
/// `crate::router_with_state`.
pub(crate) mod audit;

// ---- Shared v2 plumbing ----------------------------------------------------------------

/// The request's database client, one per request (the D1 binding on Workers).
pub(crate) async fn database(state: &AppState) -> Result<fr_db::Client, V2Error> {
    let database_url = state
        .database_url()
        .ok_or_else(|| V2Error::internal("no database URL configured"))?;
    Ok(fr_db::connect(database_url).await?)
}

/// The v2 principal and the project membership, then the route's scope: the Hono middleware order.
pub(crate) async fn authorize(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    project_id: &str,
    scope: &str,
) -> Result<(), V2Error> {
    authorize_principal(client, state, headers, project_id, scope)
        .await
        .map(|_| ())
}

/// A route that requires more than one scope (`scope(READ, "audiences:audiences:read")`).
pub(crate) async fn authorize_scopes(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    project_id: &str,
    scopes: &[&str],
) -> Result<(), V2Error> {
    let now = request_now(state);
    let principal = principal(client, state, headers, project_id, now).await?;
    require_scopes(&principal, scopes)
}

/// [`authorize`] keeping the principal: a handler that checks what a caller may grant needs it.
pub(crate) async fn authorize_principal(
    client: &fr_db::Client,
    state: &AppState,
    headers: &HeaderMap,
    project_id: &str,
    scope: &str,
) -> Result<Principal, V2Error> {
    let now = request_now(state);
    let principal = principal(client, state, headers, project_id, now).await?;
    require_scope(&principal, scope)?;
    Ok(principal)
}

// ---- Request bodies -------------------------------------------------------------------------

/// `readJson`: a missing body is `{}`, malformed JSON is a 400 `invalid_request`.
pub(crate) fn read_json(body: &[u8]) -> Result<Value, V2Error> {
    let text = String::from_utf8_lossy(body);
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&text).map_err(|_| {
        V2Error::new(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "The request body is not valid JSON.",
        )
    })
}

/// One validation failure in the shape `body(c, schema)` turns a zod issue into: the parameter path
/// (`permissions.0`) and the message, joined as `${param}: ${message}`.
pub(crate) fn zod_issue(param: &str, message: impl Into<String>) -> V2Error {
    let message = message.into();
    if param.is_empty() {
        V2Error::new(StatusCode::BAD_REQUEST, "parameter_error", message)
    } else {
        V2Error {
            status: StatusCode::BAD_REQUEST,
            kind: "parameter_error",
            message: format!("{param}: {message}"),
            param: Some(param.to_owned()),
            retryable: false,
        }
    }
}

/// The zod/JavaScript name of a JSON value, for `Expected string, received number`.
pub(crate) fn zod_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// `s.length`: UTF-16 code units, what zod's `min`/`max` on strings count.
pub(crate) fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

/// The first value of a query parameter (`c.req.query(name)`).
pub(crate) fn first<'a>(query: &'a [(String, String)], name: &str) -> Option<&'a str> {
    query
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// `expands(c)`: every `expand` value, repeated or comma separated, trimmed, non-empty.
pub(crate) fn expands(query: &[(String, String)]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (key, value) in query {
        if key != "expand" {
            continue;
        }
        for part in value.split(',') {
            let part = part.trim();
            if !part.is_empty() {
                out.insert(part.to_owned());
            }
        }
    }
    out
}

/// `pageParams`: `Number("limit")` clamped to 1..100, 20 when absent or not finite.
pub(crate) fn page_limit(query: &[(String, String)]) -> usize {
    match first(query, "limit") {
        None => 20,
        Some(raw) => match js_number(raw) {
            Some(value) if value.is_finite() => value.trunc().clamp(1.0, 100.0) as usize,
            _ => 20,
        },
    }
}

/// `paginate`: sort by (created, id), find the cursor, slice, one page.
pub(crate) fn paginate<T>(
    uri: &Uri,
    query: &[(String, String)],
    rows: &[T],
    key: impl Fn(&T) -> String,
    created: impl Fn(&T) -> i64,
    mapper: impl Fn(&T) -> Value,
) -> Result<Value, V2Error> {
    let mut sorted: Vec<(i64, String, &T)> = rows
        .iter()
        .map(|row| (created(row), key(row), row))
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let start = match first(query, "starting_after").filter(|value| !value.is_empty()) {
        None => 0,
        Some(cursor) => sorted
            .iter()
            .position(|(_, key, _)| key == cursor)
            .map(|index| index + 1)
            .ok_or_else(|| {
                V2Error::param(
                    "starting_after does not match an object in this list.",
                    "starting_after",
                )
            })?,
    };
    let limit = page_limit(query);
    let end = (start + limit).min(sorted.len());
    let page = &sorted[start.min(sorted.len())..end];
    let more = start + limit < sorted.len();
    let next_cursor = if more && !page.is_empty() {
        Some(page[page.len() - 1].1.clone())
    } else {
        None
    };
    let items = page.iter().map(|(_, _, row)| mapper(row)).collect();
    Ok(list_of(uri, query, items, next_cursor))
}

/// `listOf`: the request path, and a `next_page` that keeps every other query parameter and appends
/// `starting_after` last, like `URLSearchParams.set`.
pub(crate) fn list_of(
    uri: &Uri,
    query: &[(String, String)],
    items: Vec<Value>,
    next_cursor: Option<String>,
) -> Value {
    let path = uri.path();
    let next_page = next_cursor.map(|cursor| {
        let mut params: Vec<(String, String)> = query
            .iter()
            .filter(|(key, _)| key != "starting_after")
            .cloned()
            .collect();
        params.push(("starting_after".to_owned(), cursor));
        format!("{path}?{}", form_encode(&params))
    });
    json!({
        "object": "list",
        "items": items,
        "next_page": next_page,
        "url": path,
    })
}

/// `embeddedList`: one page, no next page.
pub(crate) fn embedded_list(url: &str, items: Vec<Value>) -> Value {
    json!({
        "object": "list",
        "items": items,
        "next_page": null,
        "url": url,
    })
}

/// `URLSearchParams.toString()`: `+` for a space, and only `A-Za-z0-9*-._` kept as they are.
pub(crate) fn form_encode(params: &[(String, String)]) -> String {
    params
        .iter()
        .map(|(key, value)| format!("{}={}", form_component(key), form_component(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn form_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b' ' => out.push('+'),
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// `encodeURIComponent`: everything except `A-Za-z0-9-_.!~*'()` percent-encoded (UTF-8 bytes).
pub(crate) fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => out.push(*byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// `base(projectId)`: the canonical prefix embedded lists carry.
pub(crate) fn project_base(project_id: &str) -> String {
    format!("/v2/projects/{}", encode_uri_component(project_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bearer_prefix_is_case_insensitive_and_whitespace_tolerant() {
        assert_eq!(bearer_value("Bearer sk_abc"), "sk_abc");
        assert_eq!(bearer_value("bearer\tsk_abc"), "sk_abc");
        assert_eq!(bearer_value("  Bearer   sk_abc  "), "sk_abc");
        assert_eq!(bearer_value("sk_abc"), "sk_abc");
        assert_eq!(bearer_value("Bearer"), "Bearer");
        assert_eq!(bearer_value("Bearerx sk_abc"), "Bearerx sk_abc");
        // Multi-byte characters at the prefix boundary must not panic.
        assert_eq!(bearer_value("Béar"), "Béar");
        assert_eq!(bearer_value("Béarer sk_abc"), "Béarer sk_abc");
    }

    #[test]
    fn reads_the_first_session_cookie() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            "theme=dark; fr_session=abc123; other=1".parse().unwrap(),
        );
        assert_eq!(session_cookie(&headers).as_deref(), Some("abc123"));
        let mut other = HeaderMap::new();
        other.insert(header::COOKIE, "theme=dark".parse().unwrap());
        assert_eq!(session_cookie(&other), None);
        let mut quoted = HeaderMap::new();
        quoted.insert(header::COOKIE, "fr_session=\"abc123\"".parse().unwrap());
        assert_eq!(session_cookie(&quoted).as_deref(), Some("abc123"));
    }

    #[test]
    fn scope_rules_match_the_typescript_allows() {
        let key = |p: &[&str]| Principal::Key {
            id: "key_test".to_owned(),
            permissions: p.iter().map(|x| (*x).to_owned()).collect(),
        };
        assert!(require_scope(&key(&["*"]), "charts_metrics:overview:read").is_ok());
        assert!(require_scope(&key(&["charts_metrics:*"]), "charts_metrics:overview:read").is_ok());
        assert!(
            require_scope(
                &key(&["charts_metrics:overview:read_write"]),
                "charts_metrics:overview:read"
            )
            .is_ok()
        );
        assert!(
            require_scope(
                &key(&["customer_information:*"]),
                "charts_metrics:overview:read"
            )
            .is_err()
        );
        for role in ["viewer", "developer", "admin"] {
            assert!(
                require_scope(
                    &Principal::User {
                        user_id: "usr_test".to_owned(),
                        role: role.to_owned(),
                        permissions: None,
                    },
                    "charts_metrics:overview:read"
                )
                .is_ok(),
                "{role}"
            );
        }
        assert!(
            require_scope(
                &Principal::User {
                    user_id: "usr_test".to_owned(),
                    role: "member".to_owned(),
                    permissions: None,
                },
                "charts_metrics:overview:read"
            )
            .is_err()
        );
    }

    #[test]
    fn error_body_matches_v2_error_body() {
        let body = V2Error::param("Only USD is supported for now.", "currency").body();
        assert_eq!(
            body,
            json!({
                "object": "error",
                "type": "parameter_error",
                "message": "Only USD is supported for now.",
                "param": "currency",
                "doc_url": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#parameter-error",
                "retryable": false,
            })
        );
        let internal = V2Error::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "There was an internal server error.",
        )
        .body();
        assert_eq!(internal["retryable"], json!(true));
        assert_eq!(
            internal["doc_url"],
            json!(
                "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/api/errors.md#server-error"
            )
        );
    }
}
