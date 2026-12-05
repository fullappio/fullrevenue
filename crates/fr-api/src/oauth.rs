//! OAuth 2.1 authorization server for MCP clients (MCP authorization spec, 2025-06-18).
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/oauth.ts` (`OAUTH_SCOPES`, `parseScope`, `redirectUriOk`,
//!   `resourceOk`, `clientDocUrlOk`, `fetchClientDoc`, `authRequest`, `page`, `signInForm`,
//!   the four routes);
//! - `apps/server/src/services/sessions.ts` (`sessionUser`, `projectsForUser`);
//! - `apps/server/src/services/auth.ts` (`createSecretKey`).
//!
//! Wire rules kept exactly:
//! - `GET /.well-known/oauth-authorization-server` (RFC 8414 metadata, CORS `*`);
//! - `POST /oauth/register` (RFC 7591, public clients only, 201);
//! - `GET /oauth/authorize` shows the consent screen (or the sign-in form) and never consumes a
//!   code; `POST /oauth/authorize` checks the CSRF hash and the project membership and redirects
//!   with a one-time code;
//! - `POST /oauth/token` consumes the code exactly once (delete-returning, whether or not the rest
//!   checks out), checks PKCE S256 and `redirect_uri`, and answers a secret key with the approved
//!   permissions and `Cache-Control: no-store`;
//! - the consent screen narrows every scope through `allows`, so a viewer or a custom role never
//!   hands out more than it holds (a lost `read_write` falls back to `read`).
//!
//! Known gaps versus the TypeScript (recorded in the block report): the client metadata document is
//! fetched without checking its `content-type` (the transport seam has no response headers); its
//! redirect/status and 10 KB cap are enforced.

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{MethodFilter, on};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Duration;
use fr_db::oauth::{NewOAuthCode, OAuthClientRow};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::v2::{self, Principal, V2Error, database};

/// The routes this module owns (merged by `crate::router_with_state`).
pub(crate) fn routes() -> axum::Router<AppState> {
    axum::Router::new()
        .route(
            "/.well-known/oauth-authorization-server",
            on(MethodFilter::GET, metadata)
                .options(preflight)
                .fallback(not_found),
        )
        .route(
            "/oauth/register",
            on(MethodFilter::POST, register)
                .options(preflight)
                .fallback(not_found),
        )
        .route(
            "/oauth/authorize",
            on(MethodFilter::GET, authorize_get)
                .on(MethodFilter::POST, authorize_post)
                .fallback(not_found),
        )
        .route(
            "/oauth/token",
            on(MethodFilter::POST, token)
                .options(preflight)
                .fallback(not_found),
        )
}

async fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "404 Not Found").into_response()
}

/// `cors({ origin: "*" })`'s preflight answer.
async fn preflight() -> Response {
    cors(StatusCode::NO_CONTENT.into_response())
}

fn cors(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        header::HeaderValue::from_static("*"),
    );
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        header::HeaderValue::from_static("*"),
    );
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        header::HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    response
}

/// `OAUTH_SCOPES` and the API v2 permissions each one becomes.
const READ: &[&str] = &[
    "project_configuration:projects:read",
    "project_configuration:apps:read",
    "project_configuration:products:read",
    "project_configuration:entitlements:read",
    "project_configuration:offerings:read",
    "project_configuration:packages:read",
    "project_configuration:integrations:read",
    "customer_information:customers:read",
    "customer_information:subscriptions:read",
    "customer_information:purchases:read",
    "charts_metrics:overview:read",
];
const WRITE: &[&str] = &[
    "project_configuration:projects:read",
    "project_configuration:apps:read_write",
    "project_configuration:products:read_write",
    "project_configuration:entitlements:read_write",
    "project_configuration:offerings:read_write",
    "project_configuration:packages:read_write",
    "project_configuration:integrations:read_write",
    "customer_information:customers:read_write",
    "customer_information:subscriptions:read",
    "customer_information:purchases:read",
    "charts_metrics:overview:read",
];
const SUPPORT_SCOPES: &[&str] = &[
    "customer_information:subscriptions:read_write",
    "customer_information:purchases:read_write",
];
const SUPPORT: &str = "project:support";
const CODE_TTL_MINUTES: i64 = 10;

fn permissions_for(level: &str, support: bool) -> Vec<String> {
    let mut out = if level == "project:read" {
        READ.to_vec()
    } else {
        WRITE.to_vec()
    };
    if support {
        out.extend(SUPPORT_SCOPES.iter().copied());
    }
    out.into_iter().map(str::to_owned).collect()
}

fn scope_string(level: &str, support: bool) -> String {
    if support {
        format!("{level} {SUPPORT}")
    } else {
        level.to_owned()
    }
}

/// `b64url`.
fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// `randomToken(32)`: 32 random bytes, base64url.
fn random_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    b64url(&bytes)
}

/// `newId(prefix, 24)`: 24 base64url characters.
fn new_id(prefix: &str) -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 18];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("{prefix}{}", b64url(&bytes))
}

/// `sha256Hex`.
fn sha256(value: &str) -> String {
    fr_db::models::sha256_hex(value)
}

/// `esc`.
pub(crate) fn esc_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// `publicOrigin` (`requestOrigin`).
fn public_origin(headers: &HeaderMap, uri: &Uri) -> String {
    crate::offerings::request_origin(headers, uri)
}

/// `redirectUriOk`: https, http on a loopback host, or a custom app scheme.
fn redirect_uri_ok(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    if url.fragment().is_some() {
        return false;
    }
    let scheme = url.scheme().to_ascii_lowercase();
    if scheme == "https" {
        return true;
    }
    if scheme == "http" {
        return matches!(
            url.host_str().unwrap_or_default(),
            "localhost" | "127.0.0.1" | "[::1]" | "::1"
        );
    }
    ![
        "javascript",
        "data",
        "file",
        "vbscript",
        "blob",
        "about",
        "ftp",
        "ws",
        "wss",
    ]
    .contains(&scheme.as_str())
}

/// `resourceOk` (RFC 8707): an absolute URI without a fragment.
fn resource_ok(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    url.fragment().is_none()
        && (url.scheme() == "https" || matches!(url.host_str(), Some("localhost" | "127.0.0.1")))
}

/// `parseScope`.
fn parse_scope(raw: Option<&str>) -> (String, bool) {
    let want: Vec<&str> = raw
        .unwrap_or_default()
        .split_whitespace()
        .filter(|part| !part.is_empty())
        .collect();
    let level =
        if !want.is_empty() && !want.contains(&"project:write") && want.contains(&"project:read") {
            "project:read"
        } else {
            "project:write"
        };
    let support = level == "project:write" && want.contains(&SUPPORT);
    (level.to_owned(), support)
}

/// `clientDocUrlOk`.
fn client_doc_url_ok(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let path = url.path();
    if path.is_empty() || path == "/" {
        return false;
    }
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    if !host.contains('.')
        || host.chars().all(|c| c.is_ascii_digit() || c == '.')
        || host.starts_with('[')
        || host == "localhost"
        || [
            ".local",
            ".localhost",
            ".internal",
            ".lan",
            ".home",
            ".test",
            ".invalid",
        ]
        .iter()
        .any(|suffix| host.ends_with(suffix))
    {
        return false;
    }
    true
}

const CLIENT_DOC_MAX_BYTES: usize = 10_240;
const CLIENT_DOC_TTL_MS: i64 = 60 * 60_000;

/// `fetchClientDoc`: the client's name and redirect URIs, or the reason it was refused.
async fn fetch_client_doc(state: &AppState, url: &str) -> Result<(String, Vec<String>), String> {
    if !client_doc_url_ok(url) {
        return Err("The client_id URL is not a public https address.".to_owned());
    }
    let Some(transport) = state.sso_transport() else {
        return Err("The client metadata document could not be read.".to_owned());
    };
    let mut request = crate::sso::SsoHttpRequest::get(url);
    request.headers = vec![("accept".to_owned(), "application/json".to_owned())];
    let response = transport
        .send(request)
        .await
        .map_err(|_| "The client metadata document could not be read.".to_owned())?;
    if (300..400).contains(&response.status) {
        return Err(
            "The client metadata document redirected; it must be served at its own URL.".to_owned(),
        );
    }
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "The client metadata document answered {}.",
            response.status
        ));
    }
    if response.body.len() > CLIENT_DOC_MAX_BYTES {
        return Err("The client metadata document is larger than 10 KB.".to_owned());
    }
    let doc: Value = serde_json::from_slice(&response.body)
        .map_err(|_| "The client metadata document could not be read.".to_owned())?;
    let Some(doc) = doc.as_object() else {
        return Err("The client metadata document must be a JSON object.".to_owned());
    };
    if doc.get("client_id").and_then(Value::as_str) != Some(url) {
        return Err("client_id in the metadata document does not equal its URL.".to_owned());
    }
    let Some(uris) = doc.get("redirect_uris").and_then(Value::as_array) else {
        return Err(
            "redirect_uris in the metadata document must be 1 to 10 allowed URLs.".to_owned(),
        );
    };
    if uris.is_empty()
        || uris.len() > 10
        || !uris.iter().all(|uri| {
            uri.as_str()
                .is_some_and(|uri| uri.len() <= 2048 && redirect_uri_ok(uri))
        })
    {
        return Err(
            "redirect_uris in the metadata document must be 1 to 10 allowed URLs.".to_owned(),
        );
    }
    let method = doc
        .get("token_endpoint_auth_method")
        .and_then(Value::as_str);
    let also_none = doc
        .get("token_endpoint_auth_methods_supported")
        .and_then(Value::as_array)
        .is_some_and(|methods| methods.iter().any(|method| method == "none"));
    if method.is_some_and(|method| method != "none") && !also_none {
        return Err(
            "Only public clients (token_endpoint_auth_method none) are supported.".to_owned(),
        );
    }
    if let Some(grants) = doc.get("grant_types").and_then(Value::as_array)
        && !grants.iter().any(|grant| grant == "authorization_code")
    {
        return Err("grant_types must include authorization_code.".to_owned());
    }
    let name = doc
        .get("client_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| name.chars().take(100).collect())
        .unwrap_or_else(|| {
            url::Url::parse(url)
                .ok()
                .and_then(|url| url.host_str().map(str::to_owned))
                .unwrap_or_default()
        });
    Ok((
        name,
        uris.iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
    ))
}

// ---- The authorization request ----------------------------------------------------------------

/// A checked authorization request (`req`).
struct AuthRequest {
    client: OAuthClientRow,
    redirect_uri: String,
    state: Option<String>,
    level: String,
    support: bool,
    resource: Option<String>,
    code_challenge: String,
    method: String,
}

enum AuthOutcome {
    Fatal(String),
    Request {
        request: Box<AuthRequest>,
        error: Option<String>,
    },
}

/// `authRequest`: reads and checks an authorization request (query on GET, form on POST).
async fn auth_request(
    state: &AppState,
    client: &fr_db::Client,
    params: &BTreeMap<String, String>,
) -> Result<AuthOutcome, V2Error> {
    let client_id = params.get("client_id").cloned().unwrap_or_default();
    let mut row = if client_id.is_empty() {
        None
    } else {
        fr_db::oauth::client(client, &client_id).await?
    };
    // A client_id that is an https URL names a client metadata document: read it, keep it an hour.
    if client_id.starts_with("https://")
        && row
            .as_ref()
            .map(|row| {
                state.now().timestamp_millis() - row.created_at.timestamp_millis()
                    > CLIENT_DOC_TTL_MS
            })
            .unwrap_or(true)
    {
        match fetch_client_doc(state, &client_id).await {
            Err(error) => {
                if row.is_none() {
                    return Ok(AuthOutcome::Fatal(format!(
                        "FullRevenue could not verify this app. {error}"
                    )));
                }
            }
            Ok((name, uris)) => {
                if row.is_some() {
                    fr_db::oauth::update_client(client, &client_id, &name, &uris, state.now())
                        .await?;
                } else {
                    fr_db::oauth::insert_client(client, &client_id, &name, &uris, state.now())
                        .await?;
                }
                row = fr_db::oauth::client(client, &client_id).await?;
            }
        }
    }
    let Some(client_row) = row else {
        return Ok(AuthOutcome::Fatal(
            "This app is not registered with FullRevenue (unknown client_id). Try connecting again \
             from the app."
                .to_owned(),
        ));
    };
    let redirect_uri = params.get("redirect_uri").cloned().unwrap_or_else(|| {
        if client_row.redirect_uris.len() == 1 {
            client_row.redirect_uris[0].clone()
        } else {
            String::new()
        }
    });
    if !client_row.redirect_uris.contains(&redirect_uri) {
        return Ok(AuthOutcome::Fatal(
            "The redirect_uri does not match one the app registered.".to_owned(),
        ));
    }
    let (level, support) = parse_scope(params.get("scope").map(String::as_str));
    let request = AuthRequest {
        client: client_row,
        redirect_uri,
        state: params.get("state").cloned(),
        level,
        support,
        resource: params
            .get("resource")
            .cloned()
            .filter(|resource| !resource.is_empty()),
        code_challenge: params.get("code_challenge").cloned().unwrap_or_default(),
        method: params
            .get("code_challenge_method")
            .cloned()
            .unwrap_or_default(),
    };
    let mut error: Option<String> = None;
    if params.get("response_type").map(String::as_str) != Some("code") {
        error = Some("response_type must be code.".to_owned());
    } else if request.code_challenge.is_empty() || request.method != "S256" {
        error = Some(
            "PKCE is required: send code_challenge with code_challenge_method=S256.".to_owned(),
        );
    } else if !valid_code_challenge(&request.code_challenge) {
        error = Some("code_challenge is not a valid S256 challenge.".to_owned());
    } else if request
        .resource
        .as_deref()
        .is_some_and(|resource| !resource_ok(resource))
    {
        error = Some("resource must be an absolute URL without a fragment.".to_owned());
    }
    Ok(AuthOutcome::Request {
        request: Box::new(request),
        error,
    })
}

/// `/^[A-Za-z0-9_-]{43,128}$/`.
fn valid_code_challenge(challenge: &str) -> bool {
    (43..=128).contains(&challenge.len())
        && challenge
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// `back`: the redirect URI with the answer's parameters.
fn back(redirect_uri: &str, params: &[(&str, Option<&str>)]) -> String {
    let Ok(mut url) = url::Url::parse(redirect_uri) else {
        return redirect_uri.to_owned();
    };
    {
        let mut query = url.query_pairs_mut();
        for (name, value) in params {
            if let Some(value) = value {
                query.append_pair(name, value);
            }
        }
    }
    url.to_string()
}

fn csrf_for(session_id: &str, client_id: &str) -> String {
    sha256(&format!("{session_id}:oauth-consent:{client_id}"))
}

/// `memberScopes`: the scopes an OAuth key for this member may hold, narrowed through `allows`.
fn narrow(principal: &Principal, scopes: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for scope in scopes {
        if v2::allows(principal, scope) {
            if !out.contains(scope) {
                out.push(scope.clone());
            }
        } else if let Some(read) = scope.strip_suffix(":read_write") {
            let read = format!("{read}:read");
            if v2::allows(principal, &read) && !out.contains(&read) {
                out.push(read);
            }
        }
    }
    out
}

/// The principal of a member in a project without a session check (the token exchange's
/// `memberScopes(..., null, true)`): custom roles and the enterprise deny, no SSO re-check.
async fn member_principal(
    state: &AppState,
    client: &fr_db::Client,
    user_id: &str,
    email: &str,
    project_id: &str,
    role: &str,
) -> Result<Option<Principal>, String> {
    let Some(ee) = state.enterprise().filter(|ee| ee.enabled()) else {
        return Ok(Some(Principal::User {
            user_id: user_id.to_owned(),
            role: role.to_owned(),
            permissions: None,
        }));
    };
    let Some((org_id, _)) = fr_db::ee::project_organization(client, project_id)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(Some(Principal::User {
            user_id: user_id.to_owned(),
            role: role.to_owned(),
            permissions: None,
        }));
    };
    let features = crate::ee::org_features(client, ee, &org_id)
        .await
        .map_err(|error| error.message)?;
    let member = fr_db::ee::member_row(client, &org_id, user_id)
        .await
        .map_err(|error| error.to_string())?;
    if member.as_ref().is_some_and(|member| !member.active) {
        return Err("This account is no longer active in the project's organization.".to_owned());
    }
    let _ = email;
    if fr_ee::access::is_builtin(role) {
        return Ok(Some(Principal::User {
            user_id: user_id.to_owned(),
            role: role.to_owned(),
            permissions: None,
        }));
    }
    let custom = if features.iter().any(|feature| feature == "custom_roles") {
        fr_db::ee::custom_role_for(client, project_id, role)
            .await
            .map_err(|error| error.to_string())?
    } else {
        None
    };
    Ok(Some(Principal::User {
        user_id: user_id.to_owned(),
        role: role.to_owned(),
        permissions: Some(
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
        ),
    }))
}

// ---- Routes -----------------------------------------------------------------------------------

fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

async fn metadata(State(_state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let origin = public_origin(&headers, &uri);
    cors(
        axum::Json(json!({
            "issuer": origin,
            "authorization_endpoint": format!("{origin}/oauth/authorize"),
            "token_endpoint": format!("{origin}/oauth/token"),
            "registration_endpoint": format!("{origin}/oauth/register"),
            "scopes_supported": ["project:read", "project:write", "project:support"],
            "response_types_supported": ["code"],
            "response_modes_supported": ["query"],
            "grant_types_supported": ["authorization_code"],
            "token_endpoint_auth_methods_supported": ["none"],
            "code_challenge_methods_supported": ["S256"],
            "client_id_metadata_document_supported": true,
            "authorization_response_iss_parameter_supported": true,
            "service_documentation": "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/connect-ai-assistants.md",
        }))
        .into_response(),
    )
}

fn register_error(description: &str, error: &str) -> Response {
    cors(
        (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({ "error": error, "error_description": description })),
        )
            .into_response(),
    )
}

async fn register(State(state): State<AppState>, body: Bytes) -> Response {
    let Ok(value) = serde_json::from_slice::<Value>(&body) else {
        return register_error("The body must be a JSON object.", "invalid_client_metadata");
    };
    let Some(object) = value.as_object() else {
        return register_error("The body must be a JSON object.", "invalid_client_metadata");
    };
    let uris: Vec<String> = match object.get("redirect_uris") {
        Some(Value::Array(items))
            if !items.is_empty()
                && items.len() <= 10
                && items
                    .iter()
                    .all(|item| item.as_str().is_some_and(|uri| uri.len() <= 2048)) =>
        {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        }
        _ => {
            return register_error(
                "redirect_uris must be a list of 1 to 10 URLs.",
                "invalid_redirect_uri",
            );
        }
    };
    if let Some(bad) = uris.iter().find(|uri| !redirect_uri_ok(uri)) {
        return register_error(
            &format!(
                "Redirect URI not allowed: {bad}. Use https, http on localhost, or an app scheme."
            ),
            "invalid_redirect_uri",
        );
    }
    let grants: Vec<String> = match object.get("grant_types") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => vec!["authorization_code".to_owned()],
    };
    if !grants.iter().any(|grant| grant == "authorization_code") {
        return register_error(
            "grant_types must include authorization_code.",
            "invalid_client_metadata",
        );
    }
    let name = object
        .get("client_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| name.chars().take(100).collect::<String>())
        .unwrap_or_else(|| "MCP client".to_owned());
    let id = new_id("oac_");
    let now = state.now();
    let Ok(client) = database(&state).await else {
        return cors(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    };
    if fr_db::oauth::insert_client(&client, &id, &name, &uris, now)
        .await
        .is_err()
    {
        return cors(StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }
    cors(
        (
            StatusCode::CREATED,
            axum::Json(json!({
                "client_id": id,
                "client_id_issued_at": now.timestamp(),
                "client_name": name,
                "redirect_uris": uris,
                "grant_types": ["authorization_code"],
                "response_types": ["code"],
                "token_endpoint_auth_method": "none",
            })),
        )
            .into_response(),
    )
}

async fn authorize_get(
    State(state): State<AppState>,
    Query(query): Query<Vec<(String, String)>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match authorize_get_answer(&state, &query, &headers, &uri).await {
        Ok(response) => response,
        Err(error) => html_error(error),
    }
}

fn html_error(error: V2Error) -> Response {
    (
        error.status,
        Html(page(
            "Cannot connect",
            &format!("<p>{}</p>", esc_html(&error.message)),
        )),
    )
        .into_response()
}

async fn authorize_get_answer(
    state: &AppState,
    query: &[(String, String)],
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Response, V2Error> {
    let params: BTreeMap<String, String> = query.iter().cloned().collect();
    let client = database(state).await?;
    let outcome = auth_request(state, &client, &params).await?;
    let (request, error) = match outcome {
        AuthOutcome::Fatal(message) => {
            return Ok((
                StatusCode::BAD_REQUEST,
                Html(page(
                    "Cannot connect",
                    &format!("<p>{}</p>", esc_html(&message)),
                )),
            )
                .into_response());
        }
        AuthOutcome::Request { request, error } => (*request, error),
    };
    let issuer = public_origin(headers, uri);
    if let Some(error) = error {
        return Ok(redirect(
            &back(
                &request.redirect_uri,
                &[
                    ("error", Some("invalid_request")),
                    ("error_description", Some(&error)),
                    ("state", request.state.as_deref()),
                    ("iss", Some(&issuer)),
                ],
            ),
            StatusCode::FOUND,
        ));
    }
    let sid = v2::session_cookie(headers);
    let user = match sid.as_deref() {
        Some(sid) => fr_db::auth::session_user(&client, sid, state.now()).await?,
        None => None,
    };
    let dash = state
        .public_url()
        .map(str::to_owned)
        .unwrap_or_else(|| public_origin(headers, uri))
        .trim_end_matches('/')
        .to_owned();
    let Some(user) = user else {
        return Ok(Html(page(
            &format!("Sign in to connect {}", request.client.name),
            &sign_in_form(&request.client.name, &dash),
        ))
        .into_response());
    };
    // Only projects this person may hand some access to.
    let projects = fr_db::auth::projects_for_user(&client, &user.id).await?;
    let mut accessible = Vec::new();
    for project in projects {
        let principal = match v2::principal(&client, state, headers, &project.id, state.now()).await
        {
            Ok(principal) => principal,
            Err(error) if error.status == StatusCode::NOT_FOUND => continue,
            Err(_) => continue,
        };
        let read = narrow(
            &principal,
            &READ.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
        );
        if !read.is_empty() {
            accessible.push(project);
        }
    }
    if accessible.is_empty() {
        return Ok(Html(page(
            "No project yet",
            &format!(
                "<p>Create a project in the FullRevenue dashboard first, then come back to {} and \
                 connect again.</p><div class=\"row\"><a class=\"btn\" href=\"{}/projects/new\" \
                 target=\"_blank\" rel=\"noopener\">Create a project</a></div>",
                esc_html(&request.client.name),
                esc_html(&dash)
            ),
        ))
        .into_response());
    }
    let hidden: String = [
        "client_id",
        "redirect_uri",
        "state",
        "scope",
        "resource",
        "code_challenge",
        "code_challenge_method",
        "response_type",
    ]
    .iter()
    .filter_map(|key| {
        params.get(*key).map(|value| {
            format!(
                "<input type=\"hidden\" name=\"{key}\" value=\"{}\">",
                esc_html(value)
            )
        })
    })
    .collect();
    let redirect_host = url::Url::parse(&request.redirect_uri)
        .ok()
        .map(|url| url.host_str().unwrap_or_default().to_owned())
        .unwrap_or_default();
    let options: String = accessible
        .iter()
        .map(|project| {
            let view_only = !matches!(project.role.as_str(), "admin" | "developer");
            format!(
                "<option value=\"{}\" data-role=\"{}\">{}{}</option>",
                esc_html(&project.id),
                esc_html(&project.role),
                esc_html(&project.name),
                if view_only { " (view only)" } else { "" }
            )
        })
        .collect();
    let csrf = csrf_for(sid.as_deref().unwrap_or_default(), &request.client.id);
    let app_address = if request.client.id.starts_with("https://") {
        url::Url::parse(&request.client.id)
            .ok()
            .map(|url| {
                format!(
                    "<p class=\"muted\">App address: {}</p>",
                    esc_html(url.host_str().unwrap_or_default())
                )
            })
            .unwrap_or_default()
    } else {
        String::new()
    };
    let body = format!(
        r##"<p><strong>{client}</strong> wants to use FullRevenue as <strong>{email}</strong>. It will get an API key for one project.</p>
      <p class="muted">Not you? <a href="#" id="switch">Use another account</a></p>
      {app_address}
      <form method="post" action="/oauth/authorize">
        {hidden}<input type="hidden" name="csrf" value="{csrf}">
        <label>Project<select name="project_id">{options}</select></label>
        <fieldset><legend>Access</legend>
          <label class="opt"><input type="radio" name="access" value="project:write"{write}> Read and change products, entitlements, offerings, customers' granted access and webhooks</label>
          <label class="opt"><input type="radio" name="access" value="project:read"{read}> Read only</label>
        </fieldset>
        <fieldset><legend>Money actions</legend>
          <label class="opt"><input type="checkbox" name="support" value="1" id="support"{support}{support_disabled}> Also allow cancelling, refunding and extending subscriptions, and Test Store purchases (needs "Read and change")</label>
        </fieldset>
        <p class="muted">You will return to {redirect_host}. Revoke access any time under API keys in the dashboard.</p>
        <div class="row"><button name="decision" value="deny" class="secondary">Cancel</button><button name="decision" value="allow">Allow access</button></div>
      </form>
      <script>
        document.getElementById("switch").addEventListener("click", async (e) => {{
          e.preventDefault();
          await fetch("/auth/logout", {{ method: "POST" }}).catch(() => {{}});
          location.reload();
        }});
        const box = document.getElementById("support");
        const sync = () => {{ const ro = document.querySelector('input[name=access][value="project:read"]').checked; box.disabled = ro; if (ro) box.checked = false; }};
        for (const r of document.querySelectorAll("input[name=access]")) r.addEventListener("change", sync);
        sync();
      </script>"##,
        client = esc_html(&request.client.name),
        email = esc_html(&user.email),
        app_address = app_address,
        hidden = hidden,
        csrf = csrf,
        options = options,
        write = if request.level == "project:write" {
            " checked"
        } else {
            ""
        },
        read = if request.level == "project:read" {
            " checked"
        } else {
            ""
        },
        support = if request.support { " checked" } else { "" },
        support_disabled = if request.level == "project:read" {
            " disabled"
        } else {
            ""
        },
        redirect_host = esc_html(&redirect_host),
    );
    Ok(Html(page(
        &format!("Connect {} to FullRevenue", request.client.name),
        &body,
    ))
    .into_response())
}

fn redirect(location: &str, status: StatusCode) -> Response {
    (status, [(header::LOCATION, location.to_owned())]).into_response()
}

async fn authorize_post(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match authorize_post_answer(&state, &headers, &uri, &body).await {
        Ok(response) => response,
        Err(error) => html_error(error),
    }
}

fn form_params(body: &[u8]) -> BTreeMap<String, String> {
    url::form_urlencoded::parse(body)
        .into_owned()
        .collect::<BTreeMap<_, _>>()
}

async fn authorize_post_answer(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Response, V2Error> {
    let params = form_params(body);
    let client = database(state).await?;
    let outcome = auth_request(state, &client, &params).await?;
    let (request, error) = match outcome {
        AuthOutcome::Fatal(message) => {
            return Ok((
                StatusCode::BAD_REQUEST,
                Html(page(
                    "Cannot connect",
                    &format!("<p>{}</p>", esc_html(&message)),
                )),
            )
                .into_response());
        }
        AuthOutcome::Request { request, error } => (*request, error),
    };
    let issuer = public_origin(headers, uri);
    if let Some(error) = error {
        return Ok(redirect(
            &back(
                &request.redirect_uri,
                &[
                    ("error", Some("invalid_request")),
                    ("error_description", Some(&error)),
                    ("state", request.state.as_deref()),
                    ("iss", Some(&issuer)),
                ],
            ),
            StatusCode::FOUND,
        ));
    }
    let sid = v2::session_cookie(headers);
    let user = match sid.as_deref() {
        Some(sid) => fr_db::auth::session_user(&client, sid, state.now()).await?,
        None => None,
    };
    let Some(user) = user else {
        return Ok((
            StatusCode::UNAUTHORIZED,
            Html(page(
                "Signed out",
                "<p>Your session ended. Go back to the app and connect again.</p>",
            )),
        )
            .into_response());
    };
    if params.get("csrf")
        != Some(&csrf_for(
            sid.as_deref().unwrap_or_default(),
            &request.client.id,
        ))
    {
        return Ok((
            StatusCode::FORBIDDEN,
            Html(page(
                "Cannot connect",
                "<p>This form expired. Go back to the app and connect again.</p>",
            )),
        )
            .into_response());
    }
    if params.get("decision").map(String::as_str) != Some("allow") {
        return Ok(redirect(
            &back(
                &request.redirect_uri,
                &[
                    ("error", Some("access_denied")),
                    ("error_description", Some("The user did not allow access.")),
                    ("state", request.state.as_deref()),
                    ("iss", Some(&issuer)),
                ],
            ),
            StatusCode::FOUND,
        ));
    }
    let project_id = params.get("project_id").cloned().unwrap_or_default();
    let projects = fr_db::auth::projects_for_user(&client, &user.id).await?;
    let Some(project) = projects.iter().find(|project| project.id == project_id) else {
        return Ok((
            StatusCode::FORBIDDEN,
            Html(page(
                "Cannot connect",
                "<p>You are not a member of that project.</p>",
            )),
        )
            .into_response());
    };
    // Viewers (and any role other than admin or developer, such as a custom role) only get read.
    let level = if !matches!(project.role.as_str(), "admin" | "developer")
        || params.get("access").map(String::as_str) == Some("project:read")
    {
        "project:read"
    } else {
        "project:write"
    };
    let support =
        level == "project:write" && params.get("support").map(String::as_str) == Some("1");
    // The same check the v2 middleware makes: membership, a custom role's scopes and the
    // organization's enforced single sign-on (`memberScopes` on the consent screen).
    let access = match v2::principal(&client, state, headers, &project.id, state.now()).await {
        Ok(principal) => principal,
        Err(error) => {
            return Ok((
                error.status,
                Html(page(
                    "Cannot connect",
                    &format!("<p>{}</p>", esc_html(&error.message)),
                )),
            )
                .into_response());
        }
    };
    let permissions = narrow(&access, &permissions_for(level, support));
    if permissions.is_empty() {
        return Ok((
            StatusCode::FORBIDDEN,
            Html(page(
                "Cannot connect",
                "<p>Your role in that project has no access an app can be given.</p>",
            )),
        )
            .into_response());
    }
    let code = random_token();
    let now = state.now();
    fr_db::oauth::insert_code(
        &client,
        &NewOAuthCode {
            hash: &sha256(&code),
            client_id: &request.client.id,
            user_id: &user.id,
            project_id: &project.id,
            redirect_uri: &request.redirect_uri,
            code_challenge: &request.code_challenge,
            scope: &scope_string(level, support),
            permissions: &permissions,
            resource: request.resource.as_deref(),
            expires_at: now + Duration::minutes(CODE_TTL_MINUTES),
        },
    )
    .await?;
    Ok(redirect(
        &back(
            &request.redirect_uri,
            &[
                ("code", Some(&code)),
                ("state", request.state.as_deref()),
                ("iss", Some(&issuer)),
            ],
        ),
        StatusCode::FOUND,
    ))
}

fn token_error(error: &str, description: &str, status: StatusCode) -> Response {
    no_store(cors(
        (
            status,
            axum::Json(json!({ "error": error, "error_description": description })),
        )
            .into_response(),
    ))
}

async fn token(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    match token_answer(&state, &headers, &body).await {
        Ok(response) => response,
        Err(response) => response,
    }
}

async fn token_answer(
    state: &AppState,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Response, Response> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let params: BTreeMap<String, String> = if content_type.contains("application/json") {
        let value: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
        value
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .filter_map(|(key, value)| {
                        value.as_str().map(|value| (key.clone(), value.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        form_params(body)
    };
    if params.get("grant_type").map(String::as_str) != Some("authorization_code") {
        return Err(token_error(
            "unsupported_grant_type",
            "Only grant_type=authorization_code is supported.",
            StatusCode::BAD_REQUEST,
        ));
    }
    let (Some(code), Some(verifier)) = (params.get("code"), params.get("code_verifier")) else {
        return Err(token_error(
            "invalid_request",
            "code and code_verifier are required.",
            StatusCode::BAD_REQUEST,
        ));
    };
    let client = database(state).await.map_err(html_error)?;
    // Single use: the row is deleted by the exchange that reads it.
    let row = fr_db::oauth::consume_code(&client, &sha256(code), state.now())
        .await
        .map_err(|error| {
            token_error(
                "server_error",
                &error.to_string(),
                StatusCode::INTERNAL_SERVER_ERROR,
            )
        })?
        .ok_or_else(|| {
            token_error(
                "invalid_grant",
                "The authorization code is invalid, expired or already used.",
                StatusCode::BAD_REQUEST,
            )
        })?;
    if let Some(client_id) = params.get("client_id")
        && client_id != &row.client_id
    {
        return Err(token_error(
            "invalid_grant",
            "The code was issued to another client.",
            StatusCode::BAD_REQUEST,
        ));
    }
    if let Some(redirect_uri) = params.get("redirect_uri")
        && redirect_uri != &row.redirect_uri
    {
        return Err(token_error(
            "invalid_grant",
            "redirect_uri does not match the authorization request.",
            StatusCode::BAD_REQUEST,
        ));
    }
    if let (Some(resource), Some(wanted)) = (params.get("resource"), row.resource.as_deref())
        && resource != wanted
    {
        return Err(token_error(
            "invalid_target",
            "resource does not match the authorization request.",
            StatusCode::BAD_REQUEST,
        ));
    }
    // `s256(code_verifier)` is the code_challenge.
    let challenge = b64url(Sha256::digest(verifier.as_bytes()).as_slice());
    if challenge != row.code_challenge {
        return Err(token_error(
            "invalid_grant",
            "code_verifier does not match the code_challenge.",
            StatusCode::BAD_REQUEST,
        ));
    }
    let membership = fr_db::oauth::membership(&client, &row.user_id, &row.project_id)
        .await
        .map_err(|error| {
            token_error(
                "server_error",
                &error.to_string(),
                StatusCode::INTERNAL_SERVER_ERROR,
            )
        })?;
    let Some(role) = membership else {
        return Err(token_error(
            "invalid_grant",
            "The user is no longer a member of the project.",
            StatusCode::BAD_REQUEST,
        ));
    };
    // A viewer who lost write access since consent only gets read.
    let level = if !matches!(role.as_str(), "admin" | "developer")
        || row.scope.starts_with("project:read")
    {
        "project:read"
    } else {
        "project:write"
    };
    let support = level == "project:write" && row.scope.contains(SUPPORT);
    let scope = scope_string(level, support);
    let user = fr_db::settings::user(&client, &row.user_id)
        .await
        .map_err(|error| {
            token_error(
                "server_error",
                &error.to_string(),
                StatusCode::INTERNAL_SERVER_ERROR,
            )
        })?;
    let Some(user) = user else {
        return Err(token_error(
            "invalid_grant",
            "The user is no longer a member of the project.",
            StatusCode::BAD_REQUEST,
        ));
    };
    let access = member_principal(
        state,
        &client,
        &row.user_id,
        &user.email,
        &row.project_id,
        &role,
    )
    .await
    .map_err(|message| token_error("invalid_grant", &message, StatusCode::BAD_REQUEST))?;
    let Some(access) = access else {
        return Err(token_error(
            "invalid_grant",
            "The user's role in the project no longer allows this access.",
            StatusCode::BAD_REQUEST,
        ));
    };
    let permissions: Vec<String> = narrow(&access, &permissions_for(level, support))
        .into_iter()
        .filter(|permission| row.permissions.contains(permission))
        .collect();
    if permissions.is_empty() {
        return Err(token_error(
            "invalid_grant",
            "The user's role in the project no longer allows this access.",
            StatusCode::BAD_REQUEST,
        ));
    }
    let client_row = fr_db::oauth::client(&client, &row.client_id)
        .await
        .ok()
        .flatten();
    let client_name = client_row
        .as_ref()
        .map(|row| row.name.clone())
        .unwrap_or_else(|| "MCP client".to_owned());
    let name: String = format!("OAuth: {client_name}").chars().take(100).collect();
    // `createSecretKey`: 24 random bytes as hex, `sk_…`, the id from its first ten characters.
    use rand::RngCore;
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    let raw: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let key = format!("sk_{raw}");
    let id = format!("key_{}", &raw[..10]);
    let prefix = &key[..7];
    fr_db::oauth::insert_secret_key(
        &client,
        &id,
        &row.project_id,
        &name,
        &sha256(&key),
        prefix,
        &permissions,
        &row.user_id,
        &row.client_id,
    )
    .await
    .map_err(|error| {
        token_error(
            "server_error",
            &error.to_string(),
            StatusCode::INTERNAL_SERVER_ERROR,
        )
    })?;
    Ok(no_store(cors(
        axum::Json(json!({
            "access_token": key,
            "token_type": "Bearer",
            "scope": scope,
            "project_id": row.project_id,
        }))
        .into_response(),
    )))
}

// ---- HTML -------------------------------------------------------------------------------------

/// The FullRevenue mark, the same as the dashboard's.
const MARK: &str = "<svg class=\"mark\" width=\"32\" height=\"32\" viewBox=\"0 0 32 32\" role=\"img\" aria-label=\"FullRevenue\"><rect width=\"32\" height=\"32\" fill=\"#0A0A0A\"/><g transform=\"translate(4.4 4) scale(.75)\"><path d=\"M8.5 25.5V6.5h7.2a5.5 5.5 0 010 11H8.5M14.6 17.5l2.2 2.6\" fill=\"none\" stroke=\"#FAFAFA\" stroke-width=\"3.4\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/><circle cx=\"22\" cy=\"23.6\" r=\"3.2\" fill=\"#F7B500\"/></g></svg>";

pub(crate) fn page(title: &str, body: &str) -> String {
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title><meta name="referrer" content="no-referrer">
<link rel="preconnect" href="https://fonts.googleapis.com"><link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
<link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Manrope:wght@400;500;600;700&display=swap">
<style>
:root{{--bg:#f7f7f8;--card:#fff;--fg:#111;--muted:#666;--line:#e3e3e6;--accent:#111;--accent-fg:#fff;--err:#b42318}}
@media (prefers-color-scheme:dark){{:root{{--bg:#0e0e10;--card:#18181b;--fg:#f2f2f3;--muted:#a0a0a8;--line:#2c2c31;--accent:#f2f2f3;--accent-fg:#111;--err:#f97066}}}}
*{{box-sizing:border-box}}body{{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 Manrope,ui-sans-serif,system-ui,-apple-system,Segoe UI,sans-serif;display:grid;place-items:center;min-height:100vh;padding:16px}}
main{{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:28px;max-width:440px;width:100%}}
h1{{font-size:19px;margin:0 0 12px}}.mark{{display:block;margin:0 0 16px}}a.btn{{display:inline-block;text-decoration:none;padding:9px 16px;border-radius:8px;background:var(--accent);color:var(--accent-fg)}}label{{display:block;margin:14px 0 4px;font-weight:500}}label.opt{{font-weight:400;display:flex;gap:8px;align-items:flex-start;margin:8px 0}}
input:disabled+*,label:has(input:disabled){{opacity:.55}}input[type=email],input[type=password],select{{display:block;width:100%;margin-top:6px;padding:9px 10px;border:1px solid var(--line);border-radius:8px;background:var(--bg);color:var(--fg);font:inherit}}
fieldset{{border:0;padding:0;margin:14px 0 0}}legend{{font-weight:500;padding:0}}.muted{{color:var(--muted);font-size:13px}}.err{{color:var(--err)}}
.row{{display:flex;gap:8px;justify-content:flex-end;margin-top:18px}}button{{font:inherit;padding:9px 16px;border-radius:8px;border:1px solid var(--accent);background:var(--accent);color:var(--accent-fg);cursor:pointer}}
button.secondary{{background:transparent;color:var(--fg);border-color:var(--line)}}
.tabs{{display:flex;gap:6px;margin:12px 0 0}}.tab{{background:transparent;color:var(--muted);border:1px solid var(--line);padding:6px 12px}}.tab.on{{background:var(--accent);color:var(--accent-fg);border-color:var(--accent)}}[hidden]{{display:none!important}}a{{color:inherit}}
</style></head><body><main>{mark}<h1>{title}</h1>{body}</main></body></html>"#,
        title = esc_html(title),
        mark = MARK,
        body = body,
    )
}

/// What a signed-out person sees at `/oauth/authorize`: sign in (the dashboard's form posts here).
fn sign_in_form(client_name: &str, dash: &str) -> String {
    format!(
        r##"<p>Sign in or create a FullRevenue account to connect {client}.</p>
    <div class="tabs" role="tablist" aria-label="Account">
      <button type="button" id="tab-signin" class="tab on" role="tab" aria-selected="true" aria-controls="signin">Sign in</button>
      <button type="button" id="tab-signup" class="tab" role="tab" aria-selected="false" aria-controls="signup" hidden>Create account</button>
    </div>
    <form id="signin" role="tabpanel" aria-labelledby="tab-signin">
      <label>Email<input name="email" type="email" autocomplete="email" required></label>
      <label>Password<input name="password" type="password" autocomplete="current-password" required></label>
      <p class="muted"><a id="forgot" href="{dash}/forgot-password" target="_blank" rel="noopener">Forgot your password?</a> It opens in a new tab; come back to this tab when you are done.</p>
      <p id="err-signin" class="err" role="alert" hidden></p>
      <div class="row"><button type="submit">Sign in</button></div>
    </form>
    <form id="twofa" aria-label="Two-factor code" hidden>
      <p>Enter the 6-digit code from your authenticator app, or one of your recovery codes.</p>
      <label>Code<input name="code" inputmode="text" autocomplete="one-time-code" maxlength="20" required></label>
      <p id="err-twofa" class="err" role="alert" hidden></p>
      <div class="row"><button type="submit">Verify</button></div>
    </form>
    <form id="signup" role="tabpanel" aria-labelledby="tab-signup" hidden>
      <label>Email<input name="email" type="email" autocomplete="email" required></label>
      <label>Password<input name="password" type="password" autocomplete="new-password" minlength="8" required></label>
      <p class="muted">At least 8 characters. We create a project called "My project" (rename it any time) and email you a link to confirm the address. By creating an account you agree to the <a href="https://github.com/fullappio/fullrevenue" target="_blank" rel="noopener">Terms</a> and <a href="https://github.com/fullappio/fullrevenue" target="_blank" rel="noopener">Privacy Policy</a>.</p>
      <p id="err-signup" class="err" role="alert" hidden></p>
      <div class="row"><button type="submit">Create account</button></div>
    </form>
    <script>
      const show = (which) => {{
        for (const id of ["signin", "signup"]) {{
          document.getElementById(id).hidden = id !== which;
          const tab = document.getElementById("tab-" + id);
          tab.classList.toggle("on", id === which);
          tab.setAttribute("aria-selected", String(id === which));
        }}
      }};
      document.getElementById("tab-signin").onclick = () => show("signin");
      document.getElementById("tab-signup").onclick = () => show("signup");
      fetch("/auth/config").then((r) => r.json()).then((c) => {{ if (c.signup === "open") document.getElementById("tab-signup").hidden = false; }}).catch(() => {{}});
      const forgot = document.getElementById("forgot");
      forgot.addEventListener("click", () => {{
        const email = document.querySelector("#signin input[name=email]").value.trim();
        forgot.href = {dash_json} + (email ? "?email=" + encodeURIComponent(email) : "");
      }});
      window.addEventListener("focus", () => {{ fetch("/auth/me").then((r) => {{ if (r.ok) location.reload(); }}).catch(() => {{}}); }});
      const submit = (id, path, body) => document.getElementById(id).addEventListener("submit", async (e) => {{
        e.preventDefault();
        const f = new FormData(e.target);
        const btn = e.target.querySelector("button[type=submit]");
        const err = document.getElementById("err-" + id);
        btn.disabled = true;
        err.hidden = true;
        try {{
          const res = await fetch(path, {{ method: "POST", headers: {{ "content-type": "application/json" }}, body: JSON.stringify(body(f)) }});
          const out = await res.json().catch(() => ({{}}));
          if (res.ok && out.two_factor_required) {{
            challenge = out.challenge;
            for (const id of ["signin", "signup"]) document.getElementById(id).hidden = true;
            document.querySelector(".tabs").hidden = true;
            document.getElementById("twofa").hidden = false;
            document.querySelector("#twofa input").focus();
            btn.disabled = false;
            return;
          }}
          if (res.ok) return location.reload();
          if (id === "twofa" && res.status === 400) {{ challenge = null; err.textContent = (out.message || "Sign in again.") + " "; setTimeout(() => location.reload(), 1500); }}
          else err.textContent = out.message || "That did not work. Try again.";
        }} catch {{
          err.textContent = "Could not reach FullRevenue. Check your connection and try again.";
        }}
        btn.disabled = false;
        err.hidden = false;
      }});
      let challenge = null;
      submit("signin", "/auth/login", (f) => ({{ email: f.get("email"), password: f.get("password") }}));
      submit("twofa", "/auth/login/2fa", (f) => ({{ challenge, code: f.get("code") }}));
      submit("signup", "/auth/signup", (f) => ({{ email: f.get("email"), password: f.get("password"), project_name: "My project" }}));
    </script>"##,
        client = esc_html(client_name),
        dash = esc_html(dash),
        dash_json = serde_json::to_string(&format!("{dash}/forgot-password"))
            .unwrap_or_default()
            .replace('<', "\\u003c"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_uris_follow_the_typescript_rules() {
        assert!(redirect_uri_ok("https://example.com/cb"));
        assert!(redirect_uri_ok("http://localhost:3000/cb"));
        assert!(redirect_uri_ok("http://127.0.0.1/cb"));
        assert!(redirect_uri_ok("cursor://anysphere.cursor-retrieval/oauth"));
        assert!(!redirect_uri_ok("http://example.com/cb"));
        assert!(!redirect_uri_ok("https://example.com/cb#frag"));
        assert!(!redirect_uri_ok("javascript:alert(1)"));
        assert!(!redirect_uri_ok("not a url"));
    }

    #[test]
    fn resources_are_absolute_and_fragment_free() {
        assert!(resource_ok("https://mcp.example.com/mcp"));
        assert!(resource_ok("http://localhost:8787/mcp"));
        assert!(!resource_ok("https://mcp.example.com/mcp#x"));
        assert!(!resource_ok("ftp://example.com"));
    }

    #[test]
    fn scopes_narrow_to_the_requested_level() {
        assert_eq!(parse_scope(None), ("project:write".to_owned(), false));
        assert_eq!(
            parse_scope(Some("project:read")),
            ("project:read".to_owned(), false)
        );
        assert_eq!(
            parse_scope(Some("project:write project:support")),
            ("project:write".to_owned(), true)
        );
        assert_eq!(
            parse_scope(Some("project:read project:support")),
            ("project:read".to_owned(), false),
            "support needs write"
        );
        assert_eq!(scope_string("project:read", false), "project:read");
        assert_eq!(
            scope_string("project:write", true),
            "project:write project:support"
        );
        let write = permissions_for("project:write", false);
        assert!(write.contains(&"project_configuration:apps:read_write".to_owned()));
        assert!(!write.contains(&"customer_information:purchases:read_write".to_owned()));
        let support = permissions_for("project:write", true);
        assert!(support.contains(&"customer_information:purchases:read_write".to_owned()));
    }

    #[test]
    fn client_document_urls_must_be_public_https() {
        assert!(client_doc_url_ok(
            "https://claude.ai/.well-known/oauth-client"
        ));
        assert!(!client_doc_url_ok("http://claude.ai/client"));
        assert!(!client_doc_url_ok("https://localhost/client"));
        assert!(!client_doc_url_ok("https://127.0.0.1/client"));
        assert!(!client_doc_url_ok("https://internal/corp"));
        assert!(!client_doc_url_ok("https://example.com/"));
        assert!(!client_doc_url_ok("https://localhost.local/client"));
    }

    #[test]
    fn code_challenges_must_be_43_to_128_base64url_characters() {
        assert!(valid_code_challenge(&"a".repeat(43)));
        assert!(valid_code_challenge(&"A-Z_9".repeat(9)));
        assert!(!valid_code_challenge(&"a".repeat(42)));
        assert!(!valid_code_challenge(&"a".repeat(129)));
        assert!(!valid_code_challenge(&"a".repeat(43).replace('a', "+")));
    }

    #[test]
    fn the_pkce_exchange_hashes_the_verifier() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = b64url(Sha256::digest(verifier.as_bytes()).as_slice());
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }
}
