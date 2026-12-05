//! Single sign-on routes (`ee/server/sso/{routes,domains}.ts`): SAML 2.0 and OpenID Connect
//! connections and verified email domains, the public sign-in routes, just-in-time provisioning and
//! forced single sign-on for password sign-in.
//!
//! Wire rules kept exactly:
//! - dashboard routes use the `fr_session` cookie, writes must come from the dashboard's own origin,
//!   only organization owners and admins manage them, and the organization's plan (Cloud) or the
//!   licence (self-host) must include `sso`; removing a connection or a domain stays possible after
//!   a downgrade;
//! - failures of the public routes redirect (303) to `/login?sso_error=<code>`, never with text, and
//!   the precise reason goes to the organization's audit log;
//! - the `fr_sso` cookie binds a sign-in to the browser that started it (login CSRF defence): the
//!   OIDC state or the SAML request id must come back from the same browser, and an answer from
//!   another browser does not consume them;
//! - a person is only signed in on an address whose domain the organization verified, and JIT off
//!   means an existing member only; a deactivated member is refused;
//! - a sign-in creates the account when needed, the organization membership (`source = "sso"`,
//!   groups from the claim), the session (`method = "sso"`) and the `ee_sso_sessions` row.
//!
//! SAML (`ee/server/sso/saml.ts`): the start redirects to the identity provider with a deflated
//! `AuthnRequest` whose id is stored in `ee_sso_requests` with the return path; the assertion
//! consumer verifies the response in `fr_ee::sso::saml` (signature, times, audience, recipient,
//! issuer), takes the request the signed `InResponseTo` answers (single use), refuses a replayed
//! assertion id (`ee_saml_assertions`), then signs the person in like OIDC.
//!
//! Spec: `prd/enterprise/PRD.md` §5.

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::ee::{self, EeConfig};
use crate::organizations::{self, MemberContext};
use crate::v2::{
    self, V2Error, database, list_of, read_json, request_now, utf16_len, zod_issue, zod_type,
};
use crate::web::{enum_member, type_error};

/// The cookie that binds a sign-in to the browser that started it.
const BIND_COOKIE: &str = "fr_sso";
/// Ten minutes, enough to finish at the identity provider.
const BIND_MAX_AGE_SECS: i64 = 600;
/// The dashboard session cookie, same name and age as `services/sessions.ts`.
const SESSION_COOKIE: &str = "fr_session";
const SESSION_MAX_AGE_SECS: i64 = 30 * 86_400;
/// One sign-in start per IP per minute for each of these.
const START_LIMIT: i64 = 30;
const DOMAIN_VERIFY_LIMIT: i64 = 10;
const RATE_WINDOW_MS: i64 = 60_000;
/// The dashboard origin: `FULLREVENUE_PUBLIC_URL` when set, else the request's own origin.
pub(crate) fn public_base(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    if let Some(public_url) = state.public_url() {
        return public_url.trim_end_matches('/').to_owned();
    }
    crate::offerings::request_origin(headers, uri)
}

/// The outbound HTTP seam of the identity provider and DNS-over-HTTPS calls. The Worker adapter
/// implements it with `worker::Fetch`, the self-hosted one with `reqwest`, and tests with a fake.
pub trait SsoTransport: Send + Sync {
    fn send<'a>(&'a self, request: SsoHttpRequest) -> SsoFuture<'a>;
}

pub type SsoFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<SsoHttpResponse, String>> + Send + 'a>,
>;

/// The SSO request and response types, re-exported so a deployment adapter implements
/// [`SsoTransport`] without depending on `fr-ee` directly.
pub use fr_ee::sso::http::{
    HttpMethod as SsoHttpMethod, HttpRequest as SsoHttpRequest, HttpResponse as SsoHttpResponse,
};

/// The transport as the `fr-ee` modules take it (their trait is not object-safe).
struct TransportRef<'a>(&'a dyn SsoTransport);

impl fr_ee::sso::http::HttpTransport for TransportRef<'_> {
    fn send(
        &self,
        request: fr_ee::sso::http::HttpRequest,
    ) -> impl std::future::Future<Output = Result<fr_ee::sso::http::HttpResponse, String>> + Send
    {
        self.0.send(request)
    }
}

fn transport(state: &AppState) -> Result<TransportRef<'_>, V2Error> {
    state.sso_transport().map(TransportRef).ok_or_else(|| {
        V2Error::internal("no outbound HTTP transport configured for single sign-on")
    })
}

/// The routes this module owns, mounted when the enterprise extension includes `sso` (exactly
/// `if (features.has("sso")) app.route("/", ssoRoutes(ctx))`).
pub(crate) fn routes(state: &AppState) -> Router<AppState> {
    let Some(enterprise) = state.enterprise() else {
        return Router::new();
    };
    if !enterprise.enabled() || !enterprise.has_feature("sso") {
        return Router::new();
    }
    let connections = "/v2/organizations/{org_id}/sso/connections";
    let domains = "/v2/organizations/{org_id}/sso/domains";
    Router::new()
        .route(connections, get(connections_list).post(connection_create))
        .route(
            &format!("{connections}/{{connection_id}}"),
            get(connection_show)
                .post(connection_update)
                .delete(connection_delete),
        )
        .route(domains, get(domains_list).post(domain_add))
        .route(
            &format!("{domains}/{{domain}}/actions/verify"),
            post(domain_verify),
        )
        .route(
            &format!("{domains}/{{domain}}"),
            axum::routing::delete(domain_remove),
        )
        .route("/sso/lookup", post(sso_lookup))
        .route("/sso/start", get(sso_start))
        .route("/sso/connections/{id}/start", get(sso_connection_start))
        .route("/sso/saml/{id}/metadata", get(saml_metadata))
        .route("/sso/saml/{id}/acs", post(saml_acs))
        .route("/sso/oidc/{id}/callback", get(oidc_callback))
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

fn fail(code: fr_ee::sso::FailCode) -> Response {
    redirect(&format!("/login?sso_error={code}"), Vec::new())
}

fn redirect(location: &str, cookies: Vec<String>) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    if let Ok(value) = HeaderValue::from_str(location) {
        response.headers_mut().insert(header::LOCATION, value);
    }
    append_cookies(&mut response, cookies);
    response
}

fn append_cookies(response: &mut Response, cookies: Vec<String>) {
    for cookie in cookies {
        if let Ok(value) = HeaderValue::from_str(&cookie) {
            response.headers_mut().append(header::SET_COOKIE, value);
        }
    }
}

fn plain(status: StatusCode, message: &str) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, "text/plain; charset=UTF-8")],
        message.to_owned(),
    )
        .into_response()
}

/// `getCookie(c, name)`: the first cookie with that name, unquoted.
fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| {
            let (key, value) = pair.trim().split_once('=')?;
            (key == name).then(|| value.trim_matches('"').to_owned())
        })
        .next()
}

/// `clientIp`: the edge header first, then the first forwarded address.
fn client_ip(headers: &HeaderMap) -> String {
    let value = headers
        .get("cf-connecting-ip")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
        .or_else(|| {
            headers
                .get("x-forwarded-for")
                .and_then(|value| value.to_str().ok())
                .map(|value| value.split(',').next().unwrap_or("").trim().to_owned())
        })
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        });
    value
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

fn is_https(state: &AppState, headers: &HeaderMap, uri: &Uri) -> bool {
    public_base(state, headers, uri).starts_with("https:")
}

fn session_cookie(session_id: &str, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!(
        "{SESSION_COOKIE}={session_id}; Max-Age={SESSION_MAX_AGE_SECS}; Path=/; HttpOnly{secure}; \
         SameSite=Lax"
    )
}

/// The bind cookie of `bind`: the new key first, then the previous ones (at most five).
fn bind_cookie(headers: &HeaderMap, key: &str, secure: bool) -> String {
    let mut keys = vec![key.to_owned()];
    if let Some(existing) = cookie_value(headers, BIND_COOKIE) {
        for candidate in existing.split('.') {
            if (8..=80).contains(&candidate.len())
                && candidate
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                keys.push(candidate.to_owned());
            }
        }
    }
    keys.truncate(5);
    let same_site = if secure {
        "; SameSite=None; Secure"
    } else {
        "; SameSite=Lax"
    };
    format!(
        "{BIND_COOKIE}={}; Max-Age={BIND_MAX_AGE_SECS}; Path=/sso; HttpOnly{same_site}",
        keys.join(".")
    )
}

fn bound(headers: &HeaderMap, key: Option<&str>) -> bool {
    key.filter(|key| !key.is_empty()).is_some_and(|key| {
        cookie_value(headers, BIND_COOKIE)
            .is_some_and(|cookie| cookie.split('.').any(|candidate| candidate == key))
    })
}

// ---- Admin gate -------------------------------------------------------------------------------

/// `admin(c)`: the plan or licence gate first (never for DELETE), then the session, the
/// organization membership, the owner/admin role and the organization's own feature set.
async fn admin_gate(
    state: &AppState,
    headers: &HeaderMap,
    method: &Method,
    org_id: &str,
) -> Result<(MemberContext, fr_db::Client), V2Error> {
    let enterprise = organizations::enabled(state)?;
    if !enterprise.is_cloud() && *method != Method::DELETE {
        ee::need_feature(enterprise, "sso", &enterprise.features)?;
    }
    let client = database(state).await?;
    let context = organizations::admin_context(&client, state, headers, method, org_id).await?;
    if *method != Method::DELETE {
        ee::need_feature(enterprise, "sso", &context.features)?;
    }
    Ok((context, client))
}

/// One `ee_org_audit_logs` row of the SSO routes. Never stores a token or a secret.
#[allow(clippy::too_many_arguments)]
async fn audit(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    org_id: &str,
    action: &str,
    actor_type: &str,
    actor_id: Option<&str>,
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
            actor_type,
            actor_id,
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

/// `samlConfigFrom`'s stored object, read leniently so a row written by another server still renders.
fn saml_config_view(config: &Value) -> fr_ee::sso::saml_config::SamlConfig {
    serde_json::from_value(config.clone()).unwrap_or_else(|_| {
        let object = config.as_object();
        let string = |key: &str| {
            object
                .and_then(|object| object.get(key))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        let optional = |key: &str| {
            object
                .and_then(|object| object.get(key))
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        fr_ee::sso::saml_config::SamlConfig {
            idp_entity_id: string("idp_entity_id"),
            idp_sso_url: string("idp_sso_url"),
            idp_certificates: object
                .and_then(|object| object.get("idp_certificates"))
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            allow_idp_initiated: object
                .and_then(|object| object.get("allow_idp_initiated"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            email_attribute: optional("email_attribute"),
            first_name_attribute: optional("first_name_attribute"),
            last_name_attribute: optional("last_name_attribute"),
            groups_attribute: optional("groups_attribute"),
        }
    })
}

fn oidc_config_view(config: &Value) -> fr_ee::sso::oidc::OidcConfig {
    serde_json::from_value(config.clone()).unwrap_or_else(|_| {
        let object = config.as_object();
        let string = |key: &str| {
            object
                .and_then(|object| object.get(key))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        fr_ee::sso::oidc::OidcConfig {
            issuer: string("issuer"),
            client_id: string("client_id"),
            scopes: object
                .and_then(|object| object.get("scopes"))
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                }),
            groups_claim: object
                .and_then(|object| object.get("groups_claim"))
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_owned),
        }
    })
}

fn connection_shape(base: &str, row: &fr_db::ee_sso::SsoConnectionRow) -> Value {
    let mut shape = json!({
        "object": "sso_connection",
        "id": row.id,
        "org_id": row.org_id,
        "kind": row.kind,
        "name": row.name,
        "enabled": row.enabled,
        "jit": row.jit,
        "created_at": row.created_at.timestamp_millis(),
        "updated_at": row.updated_at.timestamp_millis(),
    });
    if row.kind == "saml" {
        let config = saml_config_view(&row.config);
        let urls = fr_ee::sso::saml_config::saml_urls(base, &row.id);
        shape["saml"] = json!({
            "idp_entity_id": config.idp_entity_id,
            "idp_sso_url": config.idp_sso_url,
            "idp_certificates": config.idp_certificates,
            "allow_idp_initiated": config.allow_idp_initiated,
            "email_attribute": config.email_attribute,
            "first_name_attribute": config.first_name_attribute,
            "last_name_attribute": config.last_name_attribute,
            "groups_attribute": config.groups_attribute,
        });
        shape["sp"] = serde_json::to_value(urls).expect("SP URLs serialize");
    } else {
        let config = oidc_config_view(&row.config);
        let urls = fr_ee::sso::oidc::oidc_urls(base, &row.id);
        shape["oidc"] = json!({
            "issuer": config.issuer,
            "client_id": config.client_id,
            "scopes": config.scopes.unwrap_or_else(|| {
                fr_ee::sso::oidc::DEFAULT_SCOPES
                    .iter()
                    .map(|scope| (*scope).to_owned())
                    .collect()
            }),
            "groups_claim": config.groups_claim,
            "has_client_secret": row.secret.is_some(),
        });
        shape["sp"] = serde_json::to_value(urls).expect("OIDC URLs serialize");
    }
    shape
}

/// `domainShape` on the row's epoch-millisecond clock.
fn domain_shape(row: &fr_db::ee_sso::SsoDomainRow) -> Value {
    let pure = fr_ee::sso::domains::SsoDomainRow {
        domain: row.domain.clone(),
        org_id: row.org_id.clone(),
        token: row.token.clone(),
        verified_at: row.verified_at.map(|at| at.timestamp_millis()),
        last_checked_at: row.last_checked_at.map(|at| at.timestamp_millis()),
        last_error: row.last_error.clone(),
        created_at: row.created_at.timestamp_millis(),
    };
    serde_json::to_value(fr_ee::sso::domains::domain_shape(&pure)).expect("domain shape serializes")
}

// ---- Body validation ---------------------------------------------------------------------------

fn object(body: &Value) -> Result<&Map<String, Value>, V2Error> {
    body.as_object()
        .ok_or_else(|| zod_issue("", format!("Expected object, received {}", zod_type(body))))
}

/// `z.string().trim().min(1).max(max)`; `message` is the `min` message.
fn trimmed_string(
    object: &Map<String, Value>,
    key: &str,
    max: usize,
    min_message: &str,
) -> Result<Option<String>, V2Error> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let Value::String(text) = value else {
        return Err(type_error(value, "string", key));
    };
    let text = text.trim().to_owned();
    if utf16_len(&text) < 1 {
        return Err(zod_issue(key, min_message));
    }
    if utf16_len(&text) > max {
        return Err(zod_issue(
            key,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(Some(text))
}

/// `z.string().trim().max(max).nullable().optional()`: absent and null both mean "no value".
fn nullable_attribute(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<Option<String>>, V2Error> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(Some(None)),
        Value::String(text) => {
            let text = text.trim().to_owned();
            if utf16_len(&text) > 256 {
                return Err(zod_issue(
                    key,
                    "String must contain at most 256 character(s)",
                ));
            }
            Ok(Some((!text.is_empty()).then_some(text)))
        }
        other => Err(type_error(other, "string", key)),
    }
}

fn bool_member(object: &Map<String, Value>, key: &str) -> Result<Option<bool>, V2Error> {
    match object.get(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(other) => Err(type_error(other, "boolean", key)),
    }
}

/// The `saml` object of a body (`SamlBody`), validated like zod before `samlConfigFrom` runs.
fn saml_patch(value: &Value) -> Result<fr_ee::sso::saml_config::SamlConfigPatch, V2Error> {
    let object = object(value)?;
    let metadata_xml = match object.get("metadata_xml") {
        None => None,
        Some(Value::String(text)) => {
            if utf16_len(text) > 500_000 {
                return Err(zod_issue(
                    "saml.metadata_xml",
                    "String must contain at most 500000 character(s)",
                ));
            }
            Some(text.clone())
        }
        Some(other) => return Err(type_error(other, "string", "saml.metadata_xml")),
    };
    let idp_entity_id = trimmed_string(
        object,
        "idp_entity_id",
        1024,
        "String must contain at least 1 character(s)",
    )?;
    let idp_sso_url = trimmed_string(
        object,
        "idp_sso_url",
        2048,
        "String must contain at least 1 character(s)",
    )?;
    let idp_certificates = match object.get("idp_certificates") {
        None => None,
        Some(Value::Array(items)) => {
            if items.is_empty() {
                return Err(zod_issue(
                    "saml.idp_certificates",
                    "Array must contain at least 1 element(s)",
                ));
            }
            if items.len() > 5 {
                return Err(zod_issue(
                    "saml.idp_certificates",
                    "Array must contain at most 5 element(s)",
                ));
            }
            let mut certificates = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let Value::String(text) = item else {
                    return Err(type_error(
                        item,
                        "string",
                        &format!("saml.idp_certificates.{index}"),
                    ));
                };
                if utf16_len(text) > 20_000 {
                    return Err(zod_issue(
                        &format!("saml.idp_certificates.{index}"),
                        "String must contain at most 20000 character(s)",
                    ));
                }
                certificates.push(text.clone());
            }
            Some(certificates)
        }
        Some(other) => return Err(type_error(other, "array", "saml.idp_certificates")),
    };
    Ok(fr_ee::sso::saml_config::SamlConfigPatch {
        metadata_xml,
        idp_entity_id,
        idp_sso_url,
        idp_certificates,
        allow_idp_initiated: bool_member(object, "allow_idp_initiated")?,
        email_attribute: nullable_attribute(object, "email_attribute")?,
        first_name_attribute: nullable_attribute(object, "first_name_attribute")?,
        last_name_attribute: nullable_attribute(object, "last_name_attribute")?,
        groups_attribute: nullable_attribute(object, "groups_attribute")?,
    })
}

/// The `oidc` object of a body (`OidcBody`), plus its client secret.
#[derive(Debug)]
struct OidcBody {
    patch: fr_ee::sso::oidc::OidcConfigPatch,
    /// `None`: the key was absent; `Some(None)`: null; `Some(Some(_))`: a value.
    client_secret: Option<Option<String>>,
}

fn oidc_scope(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty()
        && text.len() <= 100
        && text.bytes().all(|byte| {
            byte == 0x21 || (0x23..=0x5b).contains(&byte) || (0x5d..=0x7e).contains(&byte)
        })
}

fn oidc_body(value: &Value) -> Result<OidcBody, V2Error> {
    let object = object(value)?;
    let issuer = trimmed_string(
        object,
        "issuer",
        2048,
        "String must contain at least 1 character(s)",
    )?;
    let client_id = trimmed_string(
        object,
        "client_id",
        512,
        "String must contain at least 1 character(s)",
    )?;
    let scopes = match object.get("scopes") {
        None => None,
        Some(Value::Array(items)) => {
            if items.len() > 30 {
                return Err(zod_issue(
                    "oidc.scopes",
                    "Array must contain at most 30 element(s)",
                ));
            }
            let mut scopes = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let Value::String(text) = item else {
                    return Err(type_error(item, "string", &format!("oidc.scopes.{index}")));
                };
                if !oidc_scope(text) {
                    return Err(zod_issue(
                        &format!("oidc.scopes.{index}"),
                        "must be a scope name",
                    ));
                }
                scopes.push(text.clone());
            }
            Some(scopes)
        }
        Some(other) => return Err(type_error(other, "array", "oidc.scopes")),
    };
    let groups_claim = nullable_attribute(object, "groups_claim")?;
    let client_secret = match object.get("client_secret") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(text)) => {
            if utf16_len(text) > 4096 {
                return Err(zod_issue(
                    "oidc.client_secret",
                    "String must contain at most 4096 character(s)",
                ));
            }
            Some(Some(text.clone()))
        }
        Some(other) => return Err(type_error(other, "string", "oidc.client_secret")),
    };
    Ok(OidcBody {
        patch: fr_ee::sso::oidc::OidcConfigPatch {
            issuer,
            client_id,
            scopes,
            groups_claim,
        },
        client_secret,
    })
}

/// `ConnCreate` / `ConnUpdate`'s shared optional members.
#[derive(Debug)]
struct ConnectionBody {
    name: Option<String>,
    enabled: Option<bool>,
    jit: Option<bool>,
    /// The keys of the `saml` object as sent (the audit log's `changed` list).
    saml_keys: Vec<String>,
    saml: Option<fr_ee::sso::saml_config::SamlConfigPatch>,
    oidc_keys: Vec<String>,
    oidc: Option<OidcBody>,
}

fn connection_body(body: &Value, require_name: bool) -> Result<ConnectionBody, V2Error> {
    let object = object(body)?;
    let name = trimmed_string(object, "name", 100, "must not be empty")?;
    if require_name && name.is_none() {
        return Err(zod_issue("name", "Required"));
    }
    let mut saml_keys = Vec::new();
    let mut saml = None;
    if let Some(value) = object.get("saml") {
        let parsed = saml_patch(value)?;
        if let Value::Object(map) = value {
            saml_keys = map.keys().cloned().collect();
        }
        saml = Some(parsed);
    }
    let mut oidc_keys = Vec::new();
    let mut oidc = None;
    if let Some(value) = object.get("oidc") {
        oidc = Some(oidc_body(value)?);
        if let Value::Object(map) = value {
            oidc_keys = map.keys().cloned().collect();
        }
    }
    Ok(ConnectionBody {
        name,
        enabled: bool_member(object, "enabled")?,
        jit: bool_member(object, "jit")?,
        saml_keys,
        saml,
        oidc_keys,
        oidc,
    })
}

/// The sealed `{ client_secret }` map, exactly like `seal({ client_secret }, key)`.
fn seal_client_secret(state: &AppState, secret: &str) -> Result<Option<String>, V2Error> {
    let key = state.store_secret_key().map_err(|error| {
        V2Error::internal(format!("the sealing key could not be read: {error}"))
    })?;
    let mut map = fr_secrets::SecretMap::new();
    map.insert("client_secret".to_owned(), secret.to_owned());
    fr_secrets::seal_secrets(&map, key.as_ref()).map_err(|error| {
        V2Error::internal(format!("the client secret could not be sealed: {error}"))
    })
}

/// The unsealed `client_secret` of a connection, when the server can open it.
fn open_client_secret(state: &AppState, sealed: Option<&str>) -> Result<Option<String>, V2Error> {
    let Some(sealed) = sealed.filter(|sealed| !sealed.is_empty()) else {
        return Ok(None);
    };
    let key = state.store_secret_key().map_err(|error| {
        V2Error::internal(format!("the sealing key could not be read: {error}"))
    })?;
    let map = fr_secrets::unseal(Some(sealed), key.as_ref()).map_err(|error| {
        V2Error::internal(format!("the client secret could not be opened: {error}"))
    })?;
    Ok(map
        .get("client_secret")
        .cloned()
        .filter(|value| !value.is_empty()))
}

// ---- Connections ------------------------------------------------------------------------------

async fn connections_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    ok(connections_list_answer(&state, &headers, &org_id, &query, &uri).await)
}

async fn connections_list_answer(
    state: &AppState,
    headers: &HeaderMap,
    org_id: &str,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let (context, client) = admin_gate(state, headers, &Method::GET, org_id).await?;
    let rows = fr_db::ee_sso::sso_connections(&client, &context.org.id).await?;
    let base = public_base(state, headers, uri);
    let items = rows
        .iter()
        .map(|row| connection_shape(&base, row))
        .collect();
    Ok(list_of(uri, query, items, None))
}

async fn connection_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    uri: Uri,
    body: Bytes,
) -> Response {
    created(connection_create_answer(&state, &headers, &org_id, &uri, &body).await)
}

async fn connection_create_answer(
    state: &AppState,
    headers: &HeaderMap,
    org_id: &str,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let (context, client) = admin_gate(state, headers, &Method::POST, org_id).await?;
    let parsed = read_json(body)?;
    let object = object(&parsed)?;
    let Some(kind) = enum_member(object, "kind", "", &["saml", "oidc"])? else {
        return Err(zod_issue("kind", "Required"));
    };
    let body = connection_body(&parsed, true)?;
    let name = body.name.clone().expect("required name");
    let enterprise = organizations::enabled(state)?;
    let cloud = enterprise.is_cloud();
    let now = request_now(state);
    let (config, secret) = if kind == "saml" {
        let Some(patch) = &body.saml else {
            return Err(V2Error::param(
                "saml is required for a SAML connection.",
                "saml",
            ));
        };
        let config =
            fr_ee::sso::saml_config::merge_saml_config(None, patch, cloud).map_err(config_error)?;
        (
            serde_json::to_value(config).expect("SAML config serializes"),
            None,
        )
    } else {
        let Some(oidc) = &body.oidc else {
            return Err(V2Error::param(
                "oidc is required for an OpenID Connect connection.",
                "oidc",
            ));
        };
        let config =
            fr_ee::sso::oidc::merge_oidc_config(None, &oidc.patch, cloud).map_err(config_error)?;
        let secret = match &oidc.client_secret {
            Some(Some(secret)) if !secret.is_empty() => Some(
                seal_client_secret(state, secret)?
                    .ok_or_else(|| V2Error::internal("the client secret was not sealed"))?,
            ),
            _ => None,
        };
        (
            serde_json::to_value(config).expect("OIDC config serializes"),
            secret,
        )
    };
    let id = fr_core::ids::new_id("ssoc_", 12, &crate::apps::random_bytes()?);
    let row = fr_db::ee_sso::insert_sso_connection(
        &client,
        &fr_db::ee_sso::NewSsoConnection {
            id: &id,
            org_id: &context.org.id,
            kind: &kind,
            name: &name,
            enabled: body.enabled.unwrap_or(false),
            jit: body.jit.unwrap_or(true),
            config: &config,
            secret: secret.as_deref(),
            now,
        },
    )
    .await?;
    audit(
        &client,
        now,
        &context.org.id,
        "sso_connection_created",
        "user",
        Some(&context.user.id),
        "sso_connection",
        Some(&row.id),
        json!({ "name": row.name, "kind": row.kind, "enabled": row.enabled, "jit": row.jit }),
    )
    .await?;
    Ok(connection_shape(&public_base(state, headers, uri), &row))
}

/// A refused setting becomes `paramError(message, field)`.
fn config_error(error: fr_ee::sso::oidc::ConfigError) -> V2Error {
    V2Error::param(error.message, &error.field)
}

async fn connection_show(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((org_id, connection_id)): Path<(String, String)>,
    uri: Uri,
) -> Response {
    ok(connection_show_answer(&state, &headers, &org_id, &connection_id, &uri).await)
}

async fn connection_show_answer(
    state: &AppState,
    headers: &HeaderMap,
    org_id: &str,
    connection_id: &str,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let (context, client) = admin_gate(state, headers, &Method::GET, org_id).await?;
    let row = owned_connection(&client, &context.org.id, connection_id).await?;
    Ok(connection_shape(&public_base(state, headers, uri), &row))
}

async fn owned_connection(
    client: &fr_db::Client,
    org_id: &str,
    connection_id: &str,
) -> Result<fr_db::ee_sso::SsoConnectionRow, V2Error> {
    fr_db::ee_sso::sso_connection_owned(client, org_id, connection_id)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Connection not found.",
            )
        })
}

async fn connection_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((org_id, connection_id)): Path<(String, String)>,
    uri: Uri,
    body: Bytes,
) -> Response {
    ok(connection_update_answer(&state, &headers, &org_id, &connection_id, &uri, &body).await)
}

async fn connection_update_answer(
    state: &AppState,
    headers: &HeaderMap,
    org_id: &str,
    connection_id: &str,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let (context, client) = admin_gate(state, headers, &Method::POST, org_id).await?;
    let row = owned_connection(&client, &context.org.id, connection_id).await?;
    let parsed = read_json(body)?;
    let body = connection_body(&parsed, false)?;
    let enterprise = organizations::enabled(state)?;
    let cloud = enterprise.is_cloud();
    let now = request_now(state);
    let mut update = fr_db::ee_sso::SsoConnectionUpdate {
        name: body.name.clone(),
        enabled: body.enabled,
        jit: body.jit,
        config: None,
        secret: None,
    };
    let mut changed: Vec<String> = Vec::new();
    if body.name.is_some() {
        changed.push("name".to_owned());
    }
    if body.jit.is_some() {
        changed.push("jit".to_owned());
    }
    if let Some(enabled) = body.enabled {
        if !enabled {
            keeps_enforcement_working(&client, &context.org, &row).await?;
        }
        update.enabled = Some(enabled);
        changed.push("enabled".to_owned());
    }
    if let Some(patch) = &body.saml {
        if row.kind != "saml" {
            return Err(V2Error::param(
                "This is an OpenID Connect connection; send oidc.",
                "saml",
            ));
        }
        let previous = saml_config_view(&row.config);
        let config = fr_ee::sso::saml_config::merge_saml_config(Some(&previous), patch, cloud)
            .map_err(config_error)?;
        update.config = Some(serde_json::to_value(config).expect("SAML config serializes"));
        changed.extend(body.saml_keys.iter().map(|key| format!("saml.{key}")));
    }
    if let Some(oidc) = &body.oidc {
        if row.kind != "oidc" {
            return Err(V2Error::param(
                "This is a SAML connection; send saml.",
                "oidc",
            ));
        }
        let previous = oidc_config_view(&row.config);
        let config = fr_ee::sso::oidc::merge_oidc_config(Some(&previous), &oidc.patch, cloud)
            .map_err(config_error)?;
        update.config = Some(serde_json::to_value(config).expect("OIDC config serializes"));
        changed.extend(body.oidc_keys.iter().map(|key| format!("oidc.{key}")));
        if let Some(secret) = &oidc.client_secret {
            update.secret = Some(
                match secret.as_deref().filter(|secret| !secret.is_empty()) {
                    Some(secret) => seal_client_secret(state, secret)?,
                    None => None,
                },
            );
        }
    }
    let Some(updated) =
        fr_db::ee_sso::update_sso_connection(&client, &context.org.id, &row.id, &update, now)
            .await?
    else {
        return Err(V2Error::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            "Connection not found.",
        ));
    };
    audit(
        &client,
        now,
        &context.org.id,
        "sso_connection_updated",
        "user",
        Some(&context.user.id),
        "sso_connection",
        Some(&updated.id),
        json!({
            "name": updated.name,
            "changed": changed,
            "enabled": updated.enabled,
            "jit": updated.jit,
        }),
    )
    .await?;
    Ok(connection_shape(
        &public_base(state, headers, uri),
        &updated,
    ))
}

/// An organization that requires SSO keeps at least one enabled connection, or nobody could sign
/// in.
async fn keeps_enforcement_working(
    client: &fr_db::Client,
    org: &fr_db::ee::OrganizationRow,
    row: &fr_db::ee_sso::SsoConnectionRow,
) -> Result<(), V2Error> {
    if !org.sso_enforced || !row.enabled {
        return Ok(());
    }
    if !fr_db::ee_sso::other_enabled_sso_connection(client, &org.id, &row.id).await? {
        return Err(V2Error {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            kind: "unprocessable_entity_error",
            message: "This organization requires single sign-on and this is its only enabled \
                      connection. Turn off required single sign-on first."
                .to_owned(),
            param: Some("enabled".to_owned()),
            retryable: false,
        });
    }
    Ok(())
}

async fn connection_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((org_id, connection_id)): Path<(String, String)>,
) -> Response {
    ok(connection_delete_answer(&state, &headers, &org_id, &connection_id).await)
}

async fn connection_delete_answer(
    state: &AppState,
    headers: &HeaderMap,
    org_id: &str,
    connection_id: &str,
) -> Result<Value, V2Error> {
    let (context, client) = admin_gate(state, headers, &Method::DELETE, org_id).await?;
    let row = owned_connection(&client, &context.org.id, connection_id).await?;
    keeps_enforcement_working(&client, &context.org, &row).await?;
    fr_db::ee_sso::delete_sso_connection(&client, &context.org.id, &row.id).await?;
    let now = request_now(state);
    audit(
        &client,
        now,
        &context.org.id,
        "sso_connection_deleted",
        "user",
        Some(&context.user.id),
        "sso_connection",
        Some(&row.id),
        json!({ "name": row.name, "kind": row.kind }),
    )
    .await?;
    Ok(json!({ "object": "sso_connection", "id": row.id, "deleted": true }))
}

// ---- Domains ----------------------------------------------------------------------------------

async fn domains_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    ok(domains_list_answer(&state, &headers, &org_id, &query, &uri).await)
}

async fn domains_list_answer(
    state: &AppState,
    headers: &HeaderMap,
    org_id: &str,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let (context, client) = admin_gate(state, headers, &Method::GET, org_id).await?;
    let rows = fr_db::ee_sso::sso_domains(&client, &context.org.id).await?;
    let items = rows.iter().map(domain_shape).collect();
    Ok(list_of(uri, query, items, None))
}

async fn domain_add(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
    body: Bytes,
) -> Response {
    match domain_add_answer(&state, &headers, &org_id, &body).await {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn domain_add_answer(
    state: &AppState,
    headers: &HeaderMap,
    org_id: &str,
    body: &[u8],
) -> Result<(StatusCode, Value), V2Error> {
    let (context, client) = admin_gate(state, headers, &Method::POST, org_id).await?;
    let parsed = read_json(body)?;
    let object = object(&parsed)?;
    let Some(raw) = object.get("domain") else {
        return Err(zod_issue("domain", "Required"));
    };
    let Value::String(raw) = raw else {
        return Err(type_error(raw, "string", "domain"));
    };
    let raw = raw.trim().to_owned();
    if utf16_len(&raw) < 1 {
        return Err(zod_issue(
            "domain",
            "String must contain at least 1 character(s)",
        ));
    }
    if utf16_len(&raw) > 253 {
        return Err(zod_issue(
            "domain",
            "String must contain at most 253 character(s)",
        ));
    }
    let prepared = fr_ee::sso::domains::prepare_domain(&context.org.id, &raw)
        .map_err(|error| V2Error::param(error.to_string(), error.field()))?;
    let now = request_now(state);
    if let Some(existing) = fr_db::ee_sso::sso_domain(&client, &prepared.domain).await? {
        if existing.org_id == context.org.id {
            return Ok((StatusCode::OK, domain_shape(&existing)));
        }
        if existing.verified_at.is_some() {
            return Err(V2Error::new(
                StatusCode::CONFLICT,
                "resource_already_exists",
                fr_ee::sso::domains::DOMAIN_TAKEN_VERIFIED,
            )
            .with_param("domain"));
        }
        fr_db::ee_sso::delete_sso_domain(&client, &existing.domain, &existing.org_id).await?;
    }
    let Some(row) = fr_db::ee_sso::insert_sso_domain(
        &client,
        &prepared.domain,
        &context.org.id,
        &prepared.token,
        now,
    )
    .await?
    else {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_already_exists",
            fr_ee::sso::domains::DOMAIN_ADDED_CONCURRENTLY,
        )
        .with_param("domain"));
    };
    audit(
        &client,
        now,
        &context.org.id,
        "sso_domain_added",
        "user",
        Some(&context.user.id),
        "sso_domain",
        Some(&row.domain),
        json!({}),
    )
    .await?;
    Ok((StatusCode::CREATED, domain_shape(&row)))
}

async fn domain_verify(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((org_id, domain)): Path<(String, String)>,
) -> Response {
    ok(domain_verify_answer(&state, &headers, &org_id, &domain).await)
}

async fn domain_verify_answer(
    state: &AppState,
    headers: &HeaderMap,
    org_id: &str,
    domain: &str,
) -> Result<Value, V2Error> {
    let (context, client) = admin_gate(state, headers, &Method::POST, org_id).await?;
    let name = fr_ee::sso::domains::norm_domain(domain);
    let row = fr_db::ee_sso::sso_domain_owned(&client, &context.org.id, &name)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Domain not found.",
            )
        })?;
    let now = request_now(state);
    let key = format!("sso-domain-verify:{}", context.org.id);
    if !fr_db::rate_limit::hit(&client, &key, DOMAIN_VERIFY_LIMIT, RATE_WINDOW_MS, now).await? {
        return Err(V2Error {
            status: StatusCode::TOO_MANY_REQUESTS,
            kind: "rate_limit_error",
            message: "Wait a minute before checking again.".to_owned(),
            param: None,
            retryable: true,
        });
    }
    let transport = transport(state)?;
    let check = fr_ee::sso::domains::check_sso_domain(&transport, &row.domain, &row.token).await;
    let pure_row = fr_ee::sso::domains::SsoDomainRow {
        domain: row.domain.clone(),
        org_id: row.org_id.clone(),
        token: row.token.clone(),
        verified_at: row.verified_at.map(|at| at.timestamp_millis()),
        last_checked_at: row.last_checked_at.map(|at| at.timestamp_millis()),
        last_error: row.last_error.clone(),
        created_at: row.created_at.timestamp_millis(),
    };
    let verification =
        fr_ee::sso::domains::apply_verification(&pure_row, now.timestamp_millis(), check);
    let verified_at = verification
        .verified_at
        .and_then(DateTime::from_timestamp_millis);
    let Some(updated) = fr_db::ee_sso::update_sso_domain_check(
        &client,
        &row.domain,
        &context.org.id,
        verified_at,
        now,
        verification.last_error.as_deref(),
    )
    .await?
    else {
        return Err(V2Error::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            "Domain not found.",
        ));
    };
    if verification.newly_verified {
        audit(
            &client,
            now,
            &context.org.id,
            "sso_domain_verified",
            "user",
            Some(&context.user.id),
            "sso_domain",
            Some(&updated.domain),
            json!({}),
        )
        .await?;
    }
    let mut shape = domain_shape(&updated);
    shape["found"] = json!({ "txt": verification.found });
    Ok(shape)
}

async fn domain_remove(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((org_id, domain)): Path<(String, String)>,
) -> Response {
    ok(domain_remove_answer(&state, &headers, &org_id, &domain).await)
}

async fn domain_remove_answer(
    state: &AppState,
    headers: &HeaderMap,
    org_id: &str,
    domain: &str,
) -> Result<Value, V2Error> {
    let (context, client) = admin_gate(state, headers, &Method::DELETE, org_id).await?;
    let name = fr_ee::sso::domains::norm_domain(domain);
    let row = fr_db::ee_sso::sso_domain_owned(&client, &context.org.id, &name)
        .await?
        .ok_or_else(|| {
            V2Error::new(
                StatusCode::NOT_FOUND,
                "resource_missing",
                "Domain not found.",
            )
        })?;
    fr_db::ee_sso::delete_sso_domain(&client, &row.domain, &context.org.id).await?;
    let now = request_now(state);
    audit(
        &client,
        now,
        &context.org.id,
        "sso_domain_removed",
        "user",
        Some(&context.user.id),
        "sso_domain",
        Some(&row.domain),
        json!({ "was_verified": row.verified_at.is_some() }),
    )
    .await?;
    Ok(json!({ "object": "sso_domain", "domain": row.domain, "deleted": true }))
}

// ---- Public sign-in ---------------------------------------------------------------------------

/// Whether the organization's licence or plan still includes single sign-on (`ssoOn`).
async fn sso_on(state: &AppState, client: &fr_db::Client, org_id: &str) -> Result<bool, V2Error> {
    let enterprise = organizations::enabled(state)?;
    Ok(ee::org_features(client, enterprise, org_id)
        .await?
        .iter()
        .any(|feature| feature == "sso"))
}

/// The enabled connection for an address on a verified domain, if any (`connectionForEmail`).
async fn connection_for_email(
    state: &AppState,
    client: &fr_db::Client,
    email: &str,
) -> Result<Option<fr_db::ee_sso::SsoConnectionRow>, V2Error> {
    let Some(org_id) = fr_db::ee_sso::org_for_email(client, email).await? else {
        return Ok(None);
    };
    if !sso_on(state, client, &org_id).await? {
        return Ok(None);
    }
    Ok(fr_db::ee_sso::first_enabled_sso_connection(client, &org_id).await?)
}

fn start_url(email: &str, next: &str) -> String {
    let mut url = format!("/sso/start?email={}", v2::encode_uri_component(email));
    if next != "/" {
        url.push_str(&format!("&next={}", v2::encode_uri_component(next)));
    }
    url
}

async fn sso_lookup(State(state): State<AppState>, body: Bytes) -> Response {
    ok(sso_lookup_answer(&state, &body).await)
}

async fn sso_lookup_answer(state: &AppState, body: &[u8]) -> Result<Value, V2Error> {
    let parsed = read_json(body)?;
    let object = object(&parsed)?;
    let Some(email) = object.get("email") else {
        return Err(zod_issue("email", "Required"));
    };
    let Value::String(email) = email else {
        return Err(type_error(email, "string", "email"));
    };
    let email = email.trim().to_owned();
    if utf16_len(&email) > 320 {
        return Err(zod_issue(
            "email",
            "String must contain at most 320 character(s)",
        ));
    }
    let next = match object.get("next") {
        None => None,
        Some(Value::String(text)) => {
            if utf16_len(text) > 2000 {
                return Err(zod_issue(
                    "next",
                    "String must contain at most 2000 character(s)",
                ));
            }
            Some(text.clone())
        }
        Some(other) => return Err(type_error(other, "string", "next")),
    };
    let normalized = fr_ee::sso::norm_email(&email);
    let connection = if normalized.contains('@') {
        let client = database(state).await?;
        connection_for_email(state, &client, &normalized).await?
    } else {
        None
    };
    Ok(match connection {
        Some(_) => json!({
            "sso": true,
            "url": start_url(&normalized, &fr_ee::sso::safe_next(next.as_deref())),
        }),
        None => json!({ "sso": false }),
    })
}

async fn sso_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match sso_start_answer(&state, &headers, &query, &uri).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn sso_start_answer(
    state: &AppState,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Response, V2Error> {
    let raw = v2::first(query, "email").unwrap_or("");
    let email: String = fr_ee::sso::norm_email(raw).chars().take(320).collect();
    let connection = if email.contains('@') {
        let client = database(state).await?;
        connection_for_email(state, &client, &email).await?
    } else {
        None
    };
    let next = v2::first(query, "next");
    let email = (!email.is_empty()).then_some(email);
    sign_in_start(state, headers, uri, connection, next, email.as_deref()).await
}

async fn sso_connection_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match sso_connection_start_answer(&state, &headers, &id, &query, &uri).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn sso_connection_start_answer(
    state: &AppState,
    headers: &HeaderMap,
    id: &str,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Response, V2Error> {
    let client = database(state).await?;
    let connection = fr_db::ee_sso::sso_connection(&client, id).await?;
    sign_in_start(
        state,
        headers,
        uri,
        connection,
        v2::first(query, "next"),
        None,
    )
    .await
}

/// `start(c, conn, next, email)`: rate limit, connection checks, the identity provider URL, the
/// bind cookie and the redirect.
async fn sign_in_start(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
    connection: Option<fr_db::ee_sso::SsoConnectionRow>,
    next_raw: Option<&str>,
    email: Option<&str>,
) -> Result<Response, V2Error> {
    let now = request_now(state);
    let client = database(state).await?;
    let key = format!("sso-start:ip:{}", client_ip(headers));
    if !fr_db::rate_limit::hit(&client, &key, START_LIMIT, RATE_WINDOW_MS, now).await? {
        return Ok(fail(fr_ee::sso::FailCode::RateLimited));
    }
    let Some(connection) = connection else {
        return Ok(fail(fr_ee::sso::FailCode::NotSetUp));
    };
    if !connection.enabled || !sso_on(state, &client, &connection.org_id).await? {
        return Ok(fail(fr_ee::sso::FailCode::ConnectionOff));
    }
    let next = fr_ee::sso::safe_next(next_raw);
    let base = public_base(state, headers, uri);
    if connection.kind == "saml" {
        return saml_start(state, &client, headers, uri, &connection, &base, &next, now).await;
    }
    let config = oidc_config_view(&connection.config);
    let started = match oidc_start(state, &base, &connection.id, &config, &next, email, now).await {
        Ok(started) => started,
        Err(error) => {
            audit_failure(&client, now, &connection, &format!("start: {error}"), None).await?;
            return Ok(fail(fr_ee::sso::FailCode::Failed));
        }
    };
    if fr_db::ee_sso::insert_sso_request(
        &client,
        &started.state,
        &connection.id,
        &fr_ee::sso::oidc::state_value(&started.nonce, &started.verifier),
        Some(&next),
        DateTime::from_timestamp_millis(started.expires_at_ms).unwrap_or(now),
        now,
    )
    .await?
    .is_none()
    {
        audit_failure(
            &client,
            now,
            &connection,
            "start: the state could not be stored",
            None,
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::Failed));
    }
    let cookie = bind_cookie(headers, &started.state, is_https(state, headers, uri));
    Ok(redirect(&started.url, vec![cookie]))
}

#[allow(clippy::too_many_arguments)]
async fn oidc_start(
    state: &AppState,
    base: &str,
    connection_id: &str,
    config: &fr_ee::sso::oidc::OidcConfig,
    next: &str,
    email: Option<&str>,
    now: DateTime<Utc>,
) -> Result<fr_ee::sso::oidc::StartedSignIn, String> {
    let transport = state
        .sso_transport()
        .ok_or_else(|| "no outbound HTTP transport is configured".to_owned())?;
    let strict = organizations::enabled(state)
        .map(EeConfig::is_cloud)
        .unwrap_or(false);
    let mut random = |bytes: &mut [u8]| {
        let _ = getrandom::getrandom(bytes);
    };
    let mut caches = state.take_sso_caches();
    let result = fr_ee::sso::oidc::start(
        &TransportRef(transport),
        &mut caches,
        fr_ee::sso::oidc::StartRequest {
            base,
            connection_id,
            config,
            next,
            login_hint: email,
            strict,
            now_ms: now.timestamp_millis(),
        },
        &mut random,
    )
    .await;
    state.restore_sso_caches(caches);
    result.map_err(|error| error.to_string())
}

async fn audit_failure(
    client: &fr_db::Client,
    now: DateTime<Utc>,
    connection: &fr_db::ee_sso::SsoConnectionRow,
    reason: &str,
    email: Option<&str>,
) -> Result<(), V2Error> {
    let mut data =
        json!({ "reason": reason.chars().take(300).collect::<String>(), "kind": connection.kind });
    if let Some(email) = email {
        data["email"] = json!(email);
    }
    audit(
        client,
        now,
        &connection.org_id,
        "sso_sign_in_failed",
        "sso",
        Some(&connection.id),
        "sso_connection",
        Some(&connection.id),
        data,
    )
    .await
}

async fn saml_metadata(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    uri: Uri,
) -> Response {
    let answer = async {
        let client = database(&state).await?;
        let Some(connection) = fr_db::ee_sso::sso_connection(&client, &id).await? else {
            return Ok(None);
        };
        if connection.kind != "saml" {
            return Ok(None);
        }
        Ok::<_, V2Error>(Some(fr_ee::sso::saml::metadata_xml(
            &fr_ee::sso::saml_config::saml_urls(
                &public_base(&state, &headers, &uri),
                &connection.id,
            ),
        )))
    };
    match answer.await {
        Ok(Some(xml)) => (
            StatusCode::OK,
            [(
                header::CONTENT_TYPE,
                "application/samlmetadata+xml; charset=utf-8",
            )],
            xml,
        )
            .into_response(),
        Ok(None) => plain(StatusCode::NOT_FOUND, "Not found."),
        Err(error) => error.into_response(),
    }
}

/// SAML's half of `start`: a request id stored with the return path, the deflated `AuthnRequest`
/// redirect, and the bind cookie.
#[allow(clippy::too_many_arguments)]
async fn saml_start(
    state: &AppState,
    client: &fr_db::Client,
    headers: &HeaderMap,
    uri: &Uri,
    connection: &fr_db::ee_sso::SsoConnectionRow,
    base: &str,
    next: &str,
    now: DateTime<Utc>,
) -> Result<Response, V2Error> {
    let config = saml_config_view(&connection.config);
    let urls = fr_ee::sso::saml_config::saml_urls(base, &connection.id);
    let mut random = |bytes: &mut [u8]| {
        let _ = getrandom::getrandom(bytes);
    };
    let request_id = fr_ee::sso::saml::new_request_id(&mut random);
    let (url, value) = match fr_ee::sso::saml::start_url(
        &urls,
        &config,
        &request_id,
        next,
        now.timestamp_millis(),
    ) {
        Ok(started) => started,
        Err(error) => {
            audit_failure(client, now, connection, &format!("start: {error}"), None).await?;
            return Ok(fail(fr_ee::sso::FailCode::Failed));
        }
    };
    let expires_at = now + chrono::Duration::milliseconds(fr_ee::sso::saml::REQUEST_TTL_MS);
    if fr_db::ee_sso::insert_sso_request(
        client,
        &request_id,
        &connection.id,
        &value,
        Some(next),
        expires_at,
        now,
    )
    .await?
    .is_none()
    {
        audit_failure(
            client,
            now,
            connection,
            "start: the request could not be stored",
            None,
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::Failed));
    }
    let cookie = bind_cookie(headers, &request_id, is_https(state, headers, uri));
    Ok(redirect(&url, vec![cookie]))
}

/// `POST /sso/saml/{id}/acs`: the assertion consumer (HTTP-POST binding).
async fn saml_acs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    uri: Uri,
    body: Bytes,
) -> Response {
    match saml_acs_answer(&state, &headers, &id, &uri, &body).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn saml_acs_answer(
    state: &AppState,
    headers: &HeaderMap,
    id: &str,
    uri: &Uri,
    body: &[u8],
) -> Result<Response, V2Error> {
    let now = request_now(state);
    let client = database(state).await?;
    let Some(connection) = fr_db::ee_sso::sso_connection(&client, id).await? else {
        return Ok(fail(fr_ee::sso::FailCode::Failed));
    };
    if connection.kind != "saml" {
        return Ok(fail(fr_ee::sso::FailCode::Failed));
    }
    if !connection.enabled || !sso_on(state, &client, &connection.org_id).await? {
        return Ok(fail(fr_ee::sso::FailCode::ConnectionOff));
    }
    let form: Vec<(String, String)> = url::form_urlencoded::parse(body).into_owned().collect();
    let field = |name: &str| {
        form.iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    let relay_state = field("RelayState");
    let Some(saml_response) = field("SAMLResponse").filter(|response| {
        !response.is_empty() && response.len() <= fr_ee::sso::saml::RESPONSE_MAX
    }) else {
        audit_failure(
            &client,
            now,
            &connection,
            "the POST has no SAMLResponse",
            None,
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::Failed));
    };
    // Refuse an answer to a request this browser did not start before it is checked, so it cannot
    // use up the request.
    if let Some(claimed) = fr_ee::sso::saml::response_in_response_to(saml_response)
        && !bound(headers, Some(&claimed))
    {
        audit_failure(
            &client,
            now,
            &connection,
            "the sign-in was started in another browser (login CSRF defence)",
            None,
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::OtherBrowser));
    }
    let config = saml_config_view(&connection.config);
    let urls =
        fr_ee::sso::saml_config::saml_urls(&public_base(state, headers, uri), &connection.id);
    let verified = match fr_ee::sso::saml::verify_response(
        &config,
        &urls,
        saml_response,
        now.timestamp_millis(),
    ) {
        Ok(verified) => verified,
        Err(reason) => {
            audit_failure(&client, now, &connection, &reason, None).await?;
            return Ok(fail(fr_ee::sso::FailCode::Failed));
        }
    };
    // node-saml looks the Response's InResponseTo up among the requests in flight (ifPresent);
    // the request is single use.
    let mut return_to = None;
    if let Some(irt) = verified.response_in_response_to.as_deref() {
        let request = fr_db::ee_sso::take_sso_request(&client, irt, &connection.id)
            .await?
            .filter(|request| request.expires_at > now);
        let Some(request) = request else {
            audit_failure(
                &client,
                now,
                &connection,
                "InResponseTo does not match a sign-in started here",
                None,
            )
            .await?;
            return Ok(fail(fr_ee::sso::FailCode::Failed));
        };
        return_to = request.return_to;
    }
    let idp_initiated = verified.signed_in_response_to.is_none();
    if let Some(signed) = verified.signed_in_response_to.as_deref() {
        // node-saml consults the request store only when the unsigned Response carries
        // InResponseTo, so require that it did, for this very id.
        if verified.response_in_response_to.as_deref() != Some(signed) {
            audit_failure(
                &client,
                now,
                &connection,
                "InResponseTo does not match a sign-in started here",
                None,
            )
            .await?;
            return Ok(fail(fr_ee::sso::FailCode::Failed));
        }
    } else if !config.allow_idp_initiated {
        // Without a signed InResponseTo the assertion is IdP-initiated, whatever the unsigned
        // Response says.
        audit_failure(
            &client,
            now,
            &connection,
            "IdP-initiated sign-in is turned off for this connection",
            None,
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::Failed));
    }
    let expires_at = DateTime::from_timestamp_millis(verified.replay_expires_at_ms).unwrap_or(now);
    if !fr_db::ee_sso::insert_saml_assertion(
        &client,
        &connection.id,
        &verified.assertion_id,
        expires_at,
    )
    .await?
    {
        audit_failure(
            &client,
            now,
            &connection,
            &format!(
                "assertion {} was already used (replay)",
                verified.assertion_id.chars().take(100).collect::<String>()
            ),
            None,
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::Failed));
    }
    if !idp_initiated && !bound(headers, verified.signed_in_response_to.as_deref()) {
        audit_failure(
            &client,
            now,
            &connection,
            "the sign-in was started in another browser (login CSRF defence)",
            None,
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::OtherBrowser));
    }
    let next = if idp_initiated {
        fr_ee::sso::safe_next(relay_state)
    } else {
        fr_ee::sso::safe_next(return_to.as_deref())
    };
    finish_sign_in(
        state,
        &client,
        headers,
        uri,
        &connection,
        verified.identity,
        &next,
        json!({ "idp_initiated": idp_initiated, "assertion_id": verified.assertion_id }),
    )
    .await
}

// ---- OIDC callback ----------------------------------------------------------------------------

async fn oidc_callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match oidc_callback_answer(&state, &headers, &id, &query, &uri).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn oidc_callback_answer(
    state: &AppState,
    headers: &HeaderMap,
    id: &str,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Response, V2Error> {
    let now = request_now(state);
    let client = database(state).await?;
    let Some(connection) = fr_db::ee_sso::sso_connection(&client, id).await? else {
        return Ok(fail(fr_ee::sso::FailCode::Failed));
    };
    if connection.kind != "oidc" {
        return Ok(fail(fr_ee::sso::FailCode::Failed));
    }
    if !connection.enabled || !sso_on(state, &client, &connection.org_id).await? {
        return Ok(fail(fr_ee::sso::FailCode::ConnectionOff));
    }
    let state_param = v2::first(query, "state").unwrap_or("");
    if !bound(headers, Some(state_param)) {
        audit_failure(
            &client,
            now,
            &connection,
            "the sign-in was started in another browser (login CSRF defence)",
            None,
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::OtherBrowser));
    }
    let row = if fr_ee::sso::oidc::valid_state_param(state_param) {
        fr_db::ee_sso::take_sso_request(&client, state_param, &connection.id).await?
    } else {
        None
    };
    let taken = fr_ee::sso::oidc::take_state(
        row.map(|row| fr_ee::sso::oidc::SsoRequestRow {
            id: row.id,
            connection_id: row.connection_id,
            value: row.value,
            return_to: row.return_to,
            expires_at_ms: row.expires_at.timestamp_millis(),
        }),
        &connection.id,
        now.timestamp_millis(),
    );
    let Some(taken) = taken else {
        audit_failure(
            &client,
            now,
            &connection,
            "the state is unknown, expired or already used",
            None,
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::Failed));
    };
    if let Some(error) = v2::first(query, "error").filter(|error| !error.is_empty()) {
        audit_failure(
            &client,
            now,
            &connection,
            &format!(
                "the identity provider returned error {}",
                error.chars().take(100).collect::<String>()
            ),
            None,
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::IdpError));
    }
    let Some(code) = v2::first(query, "code").filter(|code| !code.is_empty()) else {
        audit_failure(&client, now, &connection, "the callback has no code", None).await?;
        return Ok(fail(fr_ee::sso::FailCode::Failed));
    };
    let config = oidc_config_view(&connection.config);
    let secret = open_client_secret(state, connection.secret.as_deref())?;
    let identity = match oidc_finish(
        state,
        &connection.id,
        &config,
        secret.as_deref(),
        code,
        &taken.nonce,
        &taken.verifier,
        now,
        uri,
        headers,
    )
    .await
    {
        Ok(identity) => identity,
        Err(reason) => {
            audit_failure(&client, now, &connection, &reason, None).await?;
            return Ok(fail(fr_ee::sso::FailCode::Failed));
        }
    };
    let next = fr_ee::sso::safe_next(taken.next.as_deref());
    finish_sign_in(
        state,
        &client,
        headers,
        uri,
        &connection,
        identity,
        &next,
        json!({}),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn oidc_finish(
    state: &AppState,
    connection_id: &str,
    config: &fr_ee::sso::oidc::OidcConfig,
    client_secret: Option<&str>,
    code: &str,
    nonce: &str,
    verifier: &str,
    now: DateTime<Utc>,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<fr_ee::sso::SsoIdentity, String> {
    let transport = state
        .sso_transport()
        .ok_or_else(|| "no outbound HTTP transport is configured".to_owned())?;
    let strict = organizations::enabled(state)
        .map(EeConfig::is_cloud)
        .unwrap_or(false);
    let base = public_base(state, headers, uri);
    let mut caches = state.take_sso_caches();
    let result = fr_ee::sso::oidc::finish(
        &TransportRef(transport),
        &mut caches,
        fr_ee::sso::oidc::FinishRequest {
            base: &base,
            connection_id,
            config,
            client_secret,
            code,
            nonce,
            verifier,
            strict,
            now_ms: now.timestamp_millis(),
        },
    )
    .await;
    state.restore_sso_caches(caches);
    result.map_err(|error| error.to_string().chars().take(300).collect())
}

/// `finish`: domain, membership and JIT checks, then the account, the membership, the session and
/// the audit row.
#[allow(clippy::too_many_arguments)]
async fn finish_sign_in(
    state: &AppState,
    client: &fr_db::Client,
    headers: &HeaderMap,
    uri: &Uri,
    connection: &fr_db::ee_sso::SsoConnectionRow,
    identity: fr_ee::sso::SsoIdentity,
    next: &str,
    extra: Value,
) -> Result<Response, V2Error> {
    let now = request_now(state);
    let email = fr_ee::sso::norm_email(&identity.email);
    if !fr_db::ee_sso::domain_verified_for(client, &connection.org_id, &email).await? {
        audit_failure(
            client,
            now,
            connection,
            &format!(
                "email domain {} is not verified by this organization",
                fr_ee::sso::email_domain(&email)
            ),
            Some(&email),
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::DomainNotVerified));
    }
    let (_account, member) =
        fr_db::ee_sso::account_and_member(client, &connection.org_id, &email).await?;
    if member.as_ref().is_some_and(|member| !member.active) {
        audit_failure(
            client,
            now,
            connection,
            "the person was deactivated in this organization",
            Some(&email),
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::AccessRemoved));
    }
    if !connection.jit && member.is_none() {
        audit_failure(
            client,
            now,
            connection,
            "just-in-time provisioning is off and the person is not an organization member",
            Some(&email),
        )
        .await?;
        return Ok(fail(fr_ee::sso::FailCode::NotAMember));
    }
    let new_id = fr_core::ids::new_id("usr_", 16, &crate::apps::random_bytes()?);
    let ensured = fr_db::ee_sso::ensure_user(
        client,
        &new_id,
        &email,
        identity.name.as_deref(),
        now,
        &connection.org_id,
    )
    .await?;
    fr_db::ee_sso::ensure_org_member(
        client,
        &connection.org_id,
        &ensured.id,
        "sso",
        Some(&identity.groups),
        Some(now),
    )
    .await?;
    // Labelled "Single sign-on" in Account settings → Security; such sessions never ask for a
    // two-factor code.
    let session_id = crate::auth::new_session_id()
        .map_err(|error| V2Error::internal(format!("no randomness: {error}")))?;
    let ip = client_ip(headers);
    let user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.chars().take(400).collect::<String>());
    fr_db::auth::create_session(
        client,
        fr_db::auth::NewSession {
            id: &session_id,
            user_id: &ensured.id,
            now,
            expires_at: now + chrono::Duration::days(30),
            user_agent: user_agent.as_deref(),
            ip: (ip != "unknown").then_some(ip.as_str()),
            method: "sso",
        },
    )
    .await?;
    fr_db::ee_sso::insert_sso_session(
        client,
        &session_id,
        &connection.org_id,
        &connection.id,
        &ensured.id,
        now,
    )
    .await?;
    let groups: Vec<String> = identity.groups.iter().take(50).cloned().collect();
    let mut data = json!({
        "connection_id": connection.id,
        "kind": connection.kind,
        "email": email,
        "account_created": ensured.created,
        "groups": groups,
    });
    if let (Some(object), Value::Object(extra)) = (data.as_object_mut(), extra) {
        object.extend(extra);
    }
    audit(
        client,
        now,
        &connection.org_id,
        "sso_sign_in",
        "sso",
        Some(&connection.id),
        "user",
        Some(&ensured.id),
        data,
    )
    .await?;
    let cookie = session_cookie(&session_id, is_https(state, headers, uri));
    Ok(redirect(next, vec![cookie]))
}

// ---- Password policy (`ssoPasswordPolicy`) ----------------------------------------------------

/// What a refused password sign-in tells the sign-in page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PasswordRefusal {
    pub message: String,
    pub sso_url: String,
}

/// Password sign-in for an address on a domain verified by an organization that requires SSO (and
/// has an enabled connection) is refused, except for that organization's active owners
/// (break-glass).
pub(crate) async fn password_refusal(
    client: &fr_db::Client,
    state: &AppState,
    email: &str,
) -> Result<Option<PasswordRefusal>, V2Error> {
    if !state
        .enterprise()
        .is_some_and(|enterprise| enterprise.enabled() && enterprise.has_feature("sso"))
    {
        return Ok(None);
    }
    let email = fr_ee::sso::norm_email(email);
    let domain = fr_ee::sso::email_domain(&email);
    if domain.is_empty() {
        return Ok(None);
    }
    let Some((org_id, name, enforced)) =
        fr_db::ee_sso::enforced_org_for_domain(client, &domain).await?
    else {
        return Ok(None);
    };
    if !enforced {
        return Ok(None);
    }
    // An organization whose plan no longer includes single sign-on does not enforce it (Cloud
    // downgrades).
    if !sso_on(state, client, &org_id).await? {
        return Ok(None);
    }
    if !fr_db::ee::has_enabled_sso_connection(client, &org_id).await? {
        return Ok(None);
    }
    if fr_db::ee_sso::is_active_owner(client, &org_id, &email).await? {
        return Ok(None);
    }
    Ok(Some(PasswordRefusal {
        message: format!("{name} requires single sign-on for @{domain} addresses."),
        sso_url: format!("/sso/start?email={}", v2::encode_uri_component(&email)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bind_cookie_keeps_five_well_formed_keys() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            "fr_sso=st_aaaaaaaa.bbbbbbbb.cccccccc.dddddddd.eeeeeeee.ffffffff; other=1"
                .parse()
                .unwrap(),
        );
        let cookie = bind_cookie(&headers, "st_new", false);
        assert!(cookie.starts_with("fr_sso=st_new.st_aaaaaaaa."));
        assert_eq!(cookie.matches('.').count(), 4);
        assert!(cookie.contains("Max-Age=600"));
        assert!(cookie.contains("Path=/sso"));
        assert!(cookie.contains("SameSite=Lax"));
        assert!(!cookie.contains("Secure"));
        assert!(!cookie.contains("ffffffff"), "{cookie}");
        let secure = bind_cookie(&headers, "st_new", true);
        assert!(secure.contains("SameSite=None; Secure"));
        assert!(bound(&headers, Some("bbbbbbbb")));
        assert!(!bound(&headers, Some("zzzzzzzz")));
        assert!(!bound(&headers, Some("")));
    }

    #[test]
    fn a_session_cookie_is_http_only_and_lax() {
        let cookie = session_cookie("abc", true);
        assert!(cookie.starts_with("fr_session=abc; Max-Age=2592000; Path=/; HttpOnly"));
        assert!(cookie.contains("Secure"));
        assert!(cookie.contains("SameSite=Lax"));
        assert!(!session_cookie("abc", false).contains("Secure"));
    }

    #[test]
    fn the_start_url_omits_the_default_next() {
        assert_eq!(
            start_url("mia@acme.test", "/"),
            "/sso/start?email=mia%40acme.test"
        );
        assert_eq!(
            start_url("mia@acme.test", "/projects"),
            "/sso/start?email=mia%40acme.test&next=%2Fprojects"
        );
    }

    #[test]
    fn a_saml_body_is_validated_like_zod() {
        let error = saml_patch(&json!({ "idp_certificates": [] })).unwrap_err();
        assert_eq!(error.param.as_deref(), Some("saml.idp_certificates"));
        assert_eq!(
            error.message,
            "saml.idp_certificates: Array must contain at least 1 element(s)"
        );
        let error = saml_patch(&json!({ "idp_certificates": ["a", 2] })).unwrap_err();
        assert_eq!(error.param.as_deref(), Some("saml.idp_certificates.1"));
        let error = saml_patch(&json!({ "email_attribute": 3 })).unwrap_err();
        assert_eq!(error.param.as_deref(), Some("email_attribute"));
        assert!(saml_patch(&json!({ "email_attribute": null })).is_ok());
    }

    #[test]
    fn scopes_reject_spaces() {
        let error = oidc_body(&json!({ "scopes": ["openid", "two words"] })).unwrap_err();
        assert_eq!(error.param.as_deref(), Some("oidc.scopes.1"));
        assert_eq!(error.message, "oidc.scopes.1: must be a scope name");
        assert!(oidc_body(&json!({ "scopes": ["openid", "email"] })).is_ok());
    }
}
