//! API v2 project Auth: the settings switch, Firebase/OpenID Connect providers, the token test,
//! and the identities the providers signed in.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/auth.ts` (`Settings`, `ProviderIn`, `ProviderUpdate`, `TestToken`,
//!   `settingsOut`, `providerOut`, `columns`, `urlCheck`, `linkOut`, every route);
//! - `apps/server/src/services/identity/verify.ts` (`FIREBASE_JWKS`, `firebaseIssuer`,
//!   `verifyIdToken` and its claim rules);
//! - `apps/server/src/services/identity/sessions.ts` (`revokeSessions`);
//! - `apps/server/src/services/outbound.ts` (`outboundUrlProblem`, shared with the integrations
//!   module through [`crate::integrations_partners::outbound_problem`]);
//! - `apps/server/src/routes/v2/common.ts` (`paginate`, `listOf`, `pageParams`).
//!
//! Wire rules kept exactly:
//! - settings is `{object, enabled, allow_anonymous}`, false until written; a write merges over the
//!   current document and stores it whole;
//! - a Firebase provider derives its issuer (`https://securetoken.google.com/{id}`) and audience
//!   from the project id; an OIDC provider keeps the issuer exactly as entered (Auth0's ends in a
//!   slash) and needs at least one audience; the key URL is checked by the outbound guard, https
//!   only on Cloud;
//! - a project has at most 10 providers (422 otherwise); deleting one ends its sign-in sessions;
//! - the token test verifies the way a sign-in would and stores nothing; a bad token is a 200 with
//!   `valid: false` and the reason, never a 4xx;
//! - the identity list pages on `(last_login_at, provider_id, subject)` descending with a
//!   `provider_id/subject` cursor; one identity answers the customer's active entitlements and
//!   currency balances.
//!
//! Known gaps versus the TypeScript (recorded in the block report): the JWKS/discovery cache is the
//! enterprise single-sign-on one (ten minutes) rather than the per-response `max-age` the identity
//! verifier honours; `iat` is required by that verifier where the TypeScript only checks it when
//! present. Both only change how often keys are fetched, not the answer.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, Utc};
use fr_db::project_auth::{
    AuthProviderRow, AuthSettings, IdentityFilter, IdentityLinkRow, NewProvider, ProviderUpdate,
};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::v2::{
    self, V2Error, authorize, database, first, list_of, page_limit, read_json, utf16_len,
    zod_issue, zod_type,
};

/// The routes this module owns (merged by `crate::router_with_state`).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/auth/settings",
            get(settings).post(update_settings),
        )
        .route(
            "/v2/projects/{project_id}/auth/providers",
            get(providers).post(create_provider),
        )
        .route(
            "/v2/projects/{project_id}/auth/providers/{provider_id}",
            get(provider).post(update_provider).delete(delete_provider),
        )
        .route(
            "/v2/projects/{project_id}/auth/providers/{provider_id}/actions/test",
            axum::routing::post(test_token),
        )
        .route("/v2/projects/{project_id}/auth/identities", get(identities))
        .route(
            "/v2/projects/{project_id}/auth/identities/{provider_id}/{subject}",
            get(identity).delete(delete_identity),
        )
}

/// `FIREBASE_JWKS`: Google's published keys for Firebase ID tokens.
const FIREBASE_JWKS: &str =
    "https://www.googleapis.com/service_accounts/v1/jwk/securetoken@system.gserviceaccount.com";
const MAX_PROVIDERS: i64 = 10;
/// `LEEWAY_S`: clock skew accepted on `exp`, `nbf`, `iat` and Firebase's `auth_time`.
const LEEWAY_S: i64 = 60;
const MAX_TOKEN: usize = 16_384;

fn firebase_issuer(project_id: &str) -> String {
    format!("https://securetoken.google.com/{project_id}")
}

fn settings_json(settings: &AuthSettings) -> Value {
    json!({
        "object": "auth_settings",
        "enabled": settings.enabled,
        "allow_anonymous": settings.allow_anonymous,
    })
}

fn provider_json(provider: &AuthProviderRow) -> Value {
    let jwks_url = provider
        .jwks_url
        .clone()
        .or_else(|| (provider.kind == "firebase").then(|| FIREBASE_JWKS.to_owned()));
    let jwks_source = if provider.jwks_url.is_some() {
        "configured"
    } else if provider.kind == "firebase" {
        "firebase"
    } else {
        "discovery"
    };
    json!({
        "object": "auth_provider",
        "id": provider.id,
        "kind": provider.kind,
        "name": provider.name,
        "issuer": provider.issuer,
        "audiences": provider.audiences,
        "firebase_project_id": provider.firebase_project_id,
        "jwks_url": jwks_url,
        "jwks_source": jwks_source,
        "app_user_id_claim": provider.app_user_id_claim,
        "app_user_id_prefix": provider.app_user_id_prefix,
        "enabled": provider.enabled,
        "created_at": provider.created_at.timestamp_millis(),
        "updated_at": provider.updated_at.timestamp_millis(),
    })
}

fn link_json(link: &IdentityLinkRow) -> Value {
    json!({
        "object": "auth_identity",
        "provider_id": link.provider_id,
        "subject": link.subject,
        "app_user_id": link.app_user_id,
        "logins": link.logins,
        "last_login_at": link.last_login_at.timestamp_millis(),
        "created_at": link.created_at.timestamp_millis(),
    })
}

// ---- Settings -------------------------------------------------------------------------------

async fn settings(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match settings_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn settings_answer(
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
    let settings = fr_db::project_auth::auth_settings(&client, project_id)
        .await?
        .unwrap_or_default();
    Ok(settings_json(&settings))
}

async fn update_settings(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match update_settings_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn update_settings_answer(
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
    let input = parse_settings(&read_json(body)?)?;
    let current = fr_db::project_auth::auth_settings(&client, project_id)
        .await?
        .unwrap_or_default();
    let next = AuthSettings {
        enabled: input.enabled.unwrap_or(current.enabled),
        allow_anonymous: input.allow_anonymous.unwrap_or(current.allow_anonymous),
    };
    fr_db::project_auth::update_auth_settings(&client, project_id, &next).await?;
    Ok(settings_json(&next))
}

// ---- Providers ------------------------------------------------------------------------------

async fn providers(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match providers_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn providers_answer(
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
        "project_configuration:projects:read",
    )
    .await?;
    let rows = fr_db::project_auth::providers(&client, project_id).await?;
    let start = match first(query, "starting_after").filter(|value| !value.is_empty()) {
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
    let limit = page_limit(query);
    let end = (start + limit).min(rows.len());
    let page = &rows[start.min(rows.len())..end];
    let more = start + limit < rows.len();
    let next = if more {
        page.last().map(|row| row.id.clone())
    } else {
        None
    };
    Ok(list_of(
        uri,
        query,
        page.iter().map(provider_json).collect(),
        next,
    ))
}

async fn provider(
    State(state): State<AppState>,
    Path((project_id, provider_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match provider_answer(&state, &project_id, &provider_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn provider_answer(
    state: &AppState,
    project_id: &str,
    provider_id: &str,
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
    let provider = find_provider(&client, project_id, provider_id).await?;
    Ok(provider_json(&provider))
}

async fn create_provider(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match create_provider_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn create_provider_answer(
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
    let input = parse_provider(&read_json(body)?, true)?;
    if fr_db::project_auth::provider_count(&client, project_id).await? >= MAX_PROVIDERS {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            format!("A project can have {MAX_PROVIDERS} Auth providers."),
        ));
    }
    let kind = input.kind.as_deref().unwrap_or("oidc");
    let columns = provider_columns(state, &input, kind, None)?;
    let now = state.now();
    let id = fr_core::ids::new_id("idp", 12, &crate::apps::random_bytes()?);
    let claim = input
        .app_user_id_claim
        .as_deref()
        .unwrap_or("sub")
        .to_owned();
    let prefix = input.app_user_id_prefix.clone().unwrap_or_default();
    let row = fr_db::project_auth::insert_provider(
        &client,
        &NewProvider {
            id: &id,
            project_id,
            kind,
            name: &columns.name,
            issuer: &columns.issuer,
            audiences: &columns.audiences,
            jwks_url: columns.jwks_url.as_deref(),
            firebase_project_id: columns.firebase_project_id.as_deref(),
            app_user_id_claim: &claim,
            app_user_id_prefix: &prefix,
            enabled: input.enabled.unwrap_or(true),
            created_at: now,
            updated_at: now,
        },
    )
    .await?;
    Ok(provider_json(&row))
}

async fn update_provider(
    State(state): State<AppState>,
    Path((project_id, provider_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match update_provider_answer(&state, &project_id, &provider_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn update_provider_answer(
    state: &AppState,
    project_id: &str,
    provider_id: &str,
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
    let current = find_provider(&client, project_id, provider_id).await?;
    let input = parse_provider(&read_json(body)?, false)?;
    let columns = provider_columns(state, &input, &current.kind, Some(&current))?;
    let row = fr_db::project_auth::update_provider(
        &client,
        &current.id,
        &ProviderUpdate {
            name: Some(&columns.name),
            issuer: Some(&columns.issuer),
            audiences: Some(&columns.audiences),
            jwks_url: Some(columns.jwks_url.as_deref()),
            firebase_project_id: Some(columns.firebase_project_id.as_deref()),
            app_user_id_claim: input.app_user_id_claim.as_deref(),
            app_user_id_prefix: input.app_user_id_prefix.as_deref(),
            enabled: input.enabled,
            updated_at: state.now(),
        },
    )
    .await?
    .ok_or_else(|| V2Error::internal("the provider update matched no row"))?;
    Ok(provider_json(&row))
}

async fn delete_provider(
    State(state): State<AppState>,
    Path((project_id, provider_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match delete_provider_answer(&state, &project_id, &provider_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn delete_provider_answer(
    state: &AppState,
    project_id: &str,
    provider_id: &str,
    headers: &HeaderMap,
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
    let current = find_provider(&client, project_id, provider_id).await?;
    fr_db::project_auth::revoke_sessions_for_provider(&client, &current.project_id, &current.id)
        .await?;
    fr_db::project_auth::delete_provider(&client, &current.id).await?;
    Ok(json!({
        "object": "auth_provider",
        "id": current.id,
        "deleted_at": state.now().timestamp_millis(),
    }))
}

async fn find_provider(
    client: &fr_db::Client,
    project_id: &str,
    provider_id: &str,
) -> Result<AuthProviderRow, V2Error> {
    fr_db::project_auth::provider(client, project_id, provider_id)
        .await?
        .ok_or_else(|| v2::not_found("Auth provider"))
}

/// The stored columns `columns(kind, body, current)` builds.
struct Columns {
    name: String,
    issuer: String,
    audiences: Vec<String>,
    jwks_url: Option<String>,
    firebase_project_id: Option<String>,
}

fn provider_columns(
    state: &AppState,
    input: &ProviderInput,
    kind: &str,
    current: Option<&AuthProviderRow>,
) -> Result<Columns, V2Error> {
    if kind == "firebase" {
        let firebase_project_id = input
            .firebase_project_id
            .clone()
            .or_else(|| current.and_then(|row| row.firebase_project_id.clone()))
            .ok_or_else(|| {
                V2Error::param(
                    "firebase_project_id is required for a Firebase provider.",
                    "firebase_project_id",
                )
            })?;
        return Ok(Columns {
            name: input
                .name
                .clone()
                .or_else(|| current.map(|row| row.name.clone()))
                .unwrap_or_else(|| format!("Firebase ({firebase_project_id})")),
            issuer: firebase_issuer(&firebase_project_id),
            audiences: vec![firebase_project_id.clone()],
            jwks_url: None,
            firebase_project_id: Some(firebase_project_id),
        });
    }
    // Kept exactly as entered: an ID token's iss must match it character for character.
    let issuer = input
        .issuer
        .clone()
        .or_else(|| current.map(|row| row.issuer.clone()))
        .unwrap_or_default()
        .trim()
        .to_owned();
    if issuer.is_empty() {
        return Err(V2Error::param(
            "issuer is required for an OpenID Connect provider.",
            "issuer",
        ));
    }
    url_check(state, &issuer, "issuer")?;
    let audiences = match input.audiences.as_ref() {
        Some(audiences) if !audiences.is_empty() => audiences.clone(),
        Some(_) => Vec::new(),
        None => current.map(|row| row.audiences.clone()).unwrap_or_default(),
    };
    if audiences.is_empty() {
        return Err(V2Error::param(
            "audiences needs at least one client ID your app's tokens are issued to.",
            "audiences",
        ));
    }
    let jwks_url = match input.jwks_url.as_ref() {
        Some(url) => url.clone().filter(|url| !url.is_empty()),
        None => current.and_then(|row| row.jwks_url.clone()),
    };
    if let Some(url) = jwks_url.as_deref() {
        url_check(state, url, "jwks_url")?;
    }
    let name = input
        .name
        .clone()
        .or_else(|| current.map(|row| row.name.clone()))
        .unwrap_or_else(|| {
            url::Url::parse(&issuer)
                .ok()
                .and_then(|url| url.host_str().map(str::to_owned))
                .unwrap_or_default()
        });
    Ok(Columns {
        name,
        issuer,
        audiences,
        jwks_url,
        firebase_project_id: None,
    })
}

fn url_check(state: &AppState, value: &str, param: &str) -> Result<(), V2Error> {
    let strict = state.edition() == crate::Edition::Cloud;
    let problem = crate::integrations_partners::outbound_problem(value, strict).or_else(|| {
        if strict && !value.to_ascii_lowercase().starts_with("https:") {
            Some("must be an https URL".to_owned())
        } else {
            None
        }
    });
    match problem {
        Some(problem) => Err(V2Error::param(format!("{param} {problem}."), param)),
        None => Ok(()),
    }
}

// ---- The token test -------------------------------------------------------------------------

async fn test_token(
    State(state): State<AppState>,
    Path((project_id, provider_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match test_token_answer(&state, &project_id, &provider_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn test_token_answer(
    state: &AppState,
    project_id: &str,
    provider_id: &str,
    headers: &HeaderMap,
    body: &[u8],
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
    let provider = find_provider(&client, project_id, provider_id).await?;
    let input = parse_test_token(&read_json(body)?)?;
    match verify_id_token(state, &provider, &input.id_token).await {
        Ok(verified) => {
            let link =
                fr_db::project_auth::link_for_subject(&client, &provider.id, &verified.subject)
                    .await?;
            let claims: Map<String, Value> = verified
                .claims
                .iter()
                .filter(|(key, _)| {
                    [
                        "iss",
                        "aud",
                        "sub",
                        "exp",
                        "iat",
                        "auth_time",
                        "email_verified",
                        "firebase",
                        "azp",
                    ]
                    .contains(&key.as_str())
                        || key.as_str() == provider.app_user_id_claim
                })
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            Ok(json!({
                "object": "auth_token_test",
                "valid": true,
                "subject": verified.subject,
                "app_user_id": link.as_ref().map(|link| link.app_user_id.clone()).unwrap_or(verified.app_user_id),
                "linked": link.is_some(),
                "claims": Value::Object(claims),
                "error": Value::Null,
            }))
        }
        Err(error) => Ok(json!({
            "object": "auth_token_test",
            "valid": false,
            "subject": Value::Null,
            "app_user_id": Value::Null,
            "linked": false,
            "claims": Value::Null,
            "error": error.message(),
        })),
    }
}

/// A verification failure with the TypeScript's message: `TokenInvalid`, `KeysUnavailable` or
/// `OutboundRefused`, all answered inside the 200.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TokenError {
    message: String,
    /// `KeysUnavailable`/`OutboundRefused`: the sign-in answers 503, not 401 (the test route does not
    /// care, it returns every verification failure inside its 200).
    unavailable: bool,
}

impl TokenError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            unavailable: false,
        }
    }

    fn unavailable(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            unavailable: true,
        }
    }

    pub(crate) fn message(&self) -> String {
        self.message.clone()
    }

    pub(crate) fn is_unavailable(&self) -> bool {
        self.unavailable
    }
}

pub(crate) struct VerifiedIdentity {
    pub(crate) subject: String,
    pub(crate) app_user_id: String,
    pub(crate) claims: Map<String, Value>,
}

/// `verifyIdToken`: the signature, then the issuer, audience, time and claim rules. Uses the
/// enterprise single-sign-on transport and its discovery/JWKS cache (one outbound seam, like
/// `deps.fetch`).
pub(crate) async fn verify_id_token(
    state: &AppState,
    provider: &AuthProviderRow,
    token: &str,
) -> Result<VerifiedIdentity, TokenError> {
    if token.is_empty() || utf16_len(token) > MAX_TOKEN {
        return Err(TokenError::new(
            "The ID token is missing or longer than 16 KB.",
        ));
    }
    let token = token.trim();
    let header =
        decode_part(token, 0).ok_or_else(|| TokenError::new("The ID token is not a JWT."))?;
    let alg = header
        .get("alg")
        .and_then(Value::as_str)
        .ok_or_else(|| TokenError::new("The ID token is not a JWT."))?;
    if !fr_ee::sso::oidc::ALLOWED_ALGORITHMS.contains(&alg) {
        return Err(TokenError::new(format!(
            "ID tokens signed with {} are not accepted.",
            Value::String(alg.to_owned())
        )));
    }
    if header.get("crit").is_some() {
        return Err(TokenError::new(
            "ID tokens with critical header parameters are not accepted.",
        ));
    }
    let now = state.now();
    let transport = state.sso_transport().ok_or_else(|| {
        TokenError::new("The provider's signing keys are not available right now.")
    })?;
    let http = TransportRef(transport);
    let mut caches = state.take_sso_caches();
    let result = verify_with(&http, &mut caches, state, provider, token, now).await;
    state.restore_sso_caches(caches);
    result
}

struct TransportRef<'a>(&'a dyn crate::sso::SsoTransport);

impl fr_ee::sso::http::HttpTransport for TransportRef<'_> {
    fn send(
        &self,
        request: fr_ee::sso::http::HttpRequest,
    ) -> impl std::future::Future<Output = Result<fr_ee::sso::http::HttpResponse, String>> + Send
    {
        self.0.send(request)
    }
}

async fn verify_with<H: fr_ee::sso::http::HttpTransport>(
    http: &H,
    caches: &mut fr_ee::sso::oidc::OidcCaches,
    state: &AppState,
    provider: &AuthProviderRow,
    token: &str,
    now: DateTime<Utc>,
) -> Result<VerifiedIdentity, TokenError> {
    use fr_ee::sso::oidc::{OidcError, discover, jwks, verify_id_token as verify};

    let strict = state.edition() == crate::Edition::Cloud;
    let keys = match provider.jwks_url.as_deref() {
        Some(url) => jwks(http, caches, url, strict, now.timestamp_millis(), false)
            .await
            .map_err(|error| map_oidc_error(&error, provider))?,
        None if provider.kind == "firebase" => jwks(
            http,
            caches,
            FIREBASE_JWKS,
            strict,
            now.timestamp_millis(),
            false,
        )
        .await
        .map_err(|error| map_oidc_error(&error, provider))?,
        None => {
            let discovery = discover(
                http,
                caches,
                &provider.issuer,
                strict,
                now.timestamp_millis(),
            )
            .await
            .map_err(|error| map_oidc_error(&error, provider))?;
            jwks(
                http,
                caches,
                &discovery.jwks_uri,
                strict,
                now.timestamp_millis(),
                false,
            )
            .await
            .map_err(|error| map_oidc_error(&error, provider))?
        }
    };
    let mut verified = None;
    for audience in &provider.audiences {
        match verify(token, &keys, &provider.issuer, audience, now.timestamp()) {
            Ok(answer) => {
                verified = Some(answer);
                break;
            }
            Err(OidcError::WrongAudience) => {}
            Err(error) => return Err(map_oidc_error(&error, provider)),
        }
    }
    if verified.is_none() {
        return Err(map_oidc_error(&OidcError::WrongAudience, provider));
    }
    let claims = decode_part(token, 1)
        .and_then(|value| value.as_object().cloned())
        .ok_or_else(|| TokenError::new("The ID token is not a JWT."))?;
    let seconds = now.timestamp();
    if claims
        .get("iat")
        .and_then(Value::as_f64)
        .is_some_and(|iat| iat - LEEWAY_S as f64 > seconds as f64)
    {
        return Err(TokenError::new("The ID token was issued in the future."));
    }
    if provider.kind == "firebase"
        && !claims
            .get("auth_time")
            .and_then(Value::as_f64)
            .is_some_and(|auth_time| auth_time - LEEWAY_S as f64 <= seconds as f64)
    {
        return Err(TokenError::new(
            "The Firebase ID token has no valid auth_time.",
        ));
    }
    let subject = claims
        .get("sub")
        .and_then(Value::as_str)
        .filter(|sub| !sub.is_empty() && utf16_len(sub) <= 255)
        .ok_or_else(|| TokenError::new("The ID token has no subject."))?
        .to_owned();
    let raw = claims.get(&provider.app_user_id_claim).and_then(|value| {
        if let Some(text) = value.as_str() {
            Some(text.to_owned())
        } else {
            value.as_f64().map(|number| {
                if number.fract() == 0.0 {
                    format!("{}", number as i64)
                } else {
                    format!("{number}")
                }
            })
        }
    });
    let raw = raw.ok_or_else(|| {
        TokenError::new(format!(
            "The ID token has no {} claim to use as the app user ID.",
            provider.app_user_id_claim
        ))
    })?;
    let app_user_id = format!("{}{raw}", provider.app_user_id_prefix);
    if app_user_id.is_empty() || utf16_len(&app_user_id) > 100 {
        return Err(TokenError::new(
            "The mapped app user ID must be 1 to 100 characters.",
        ));
    }
    if fr_core::ids::is_anonymous(&app_user_id) {
        return Err(TokenError::new(format!(
            "The mapped app user ID must not start with {}.",
            fr_core::ids::ANON_PREFIX
        )));
    }
    Ok(VerifiedIdentity {
        subject,
        app_user_id,
        claims,
    })
}

fn map_oidc_error(error: &fr_ee::sso::oidc::OidcError, provider: &AuthProviderRow) -> TokenError {
    use fr_ee::sso::oidc::OidcError;
    // Load failures are `KeysUnavailable`/`OutboundRefused` in the TypeScript: the sign-in answers
    // 503 so the app retries, while a bad token answers 401. A bad signature stays 401.
    let mut unavailable = false;
    let message = match error {
        OidcError::MalformedToken => "The ID token is not a JWT.".to_owned(),
        OidcError::UnsupportedAlgorithm(alg) => {
            format!(
                "ID tokens signed with {} are not accepted.",
                Value::String(alg.clone())
            )
        }
        OidcError::UnknownKey => "No signing key for this token's algorithm.".to_owned(),
        OidcError::InvalidSignature => "The ID token's signature does not verify.".to_owned(),
        OidcError::WrongIssuer => "The ID token's issuer is not this provider's.".to_owned(),
        OidcError::WrongAudience => {
            "The ID token's audience is not one this provider accepts.".to_owned()
        }
        OidcError::Expired => "The ID token has expired.".to_owned(),
        OidcError::NotYetValid => "The ID token is not valid yet.".to_owned(),
        OidcError::MissingClaim("sub") | OidcError::InvalidClaim("sub") => {
            "The ID token has no subject.".to_owned()
        }
        OidcError::UrlNotAllowed(problem) | OidcError::EndpointNotAllowed(problem) => {
            unavailable = true;
            format!("The key URL {problem}.")
        }
        OidcError::Redirected(status) => {
            unavailable = true;
            format!("The key URL answered with a redirect ({status}), which is not followed.")
        }
        OidcError::Unreachable { message, .. } => {
            unavailable = true;
            format!("The provider's signing keys could not be loaded: {message}")
        }
        OidcError::JwksStatus(status) => {
            unavailable = true;
            format!("The provider's signing keys could not be loaded: HTTP {status}")
        }
        OidcError::DiscoveryStatus(status) => {
            unavailable = true;
            format!("The provider's discovery document could not be loaded: HTTP {status}")
        }
        OidcError::DiscoveryIncomplete | OidcError::DiscoveryIssuerMismatch(_) => {
            unavailable = true;
            "The provider's discovery document has no jwks_uri or names a different issuer."
                .to_owned()
        }
        OidcError::JwksShape => {
            unavailable = true;
            "The provider's signing keys could not be loaded: no keys in the answer".to_owned()
        }
        other => format!("The ID token could not be verified: {other}"),
    };
    let _ = provider;
    if unavailable {
        TokenError::unavailable(message)
    } else {
        TokenError::new(message)
    }
}

fn decode_part(token: &str, index: usize) -> Option<Value> {
    let part = token.split('.').nth(index)?;
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(part)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

// ---- Identities -----------------------------------------------------------------------------

async fn identities(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match identities_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn identities_answer(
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
    let limit = page_limit(query);
    let after = match first(query, "starting_after").filter(|value| !value.is_empty()) {
        None => None,
        Some(cursor) => {
            let (provider_id, subject) = cursor.split_once('/').unwrap_or((cursor, ""));
            Some(
                fr_db::project_auth::identity_cursor(&client, project_id, provider_id, subject)
                    .await?
                    .ok_or_else(|| {
                        V2Error::param(
                            "starting_after does not match an identity.",
                            "starting_after",
                        )
                    })?,
            )
        }
    };
    let rows = fr_db::project_auth::identities(
        &client,
        project_id,
        IdentityFilter {
            provider_id: first(query, "provider_id"),
            subject: first(query, "subject"),
            app_user_id: first(query, "app_user_id"),
        },
        after.as_ref(),
        limit,
    )
    .await?;
    let more = rows.len() > limit;
    let page = &rows[..rows.len().min(limit)];
    let next = if more {
        page.last()
            .map(|row| format!("{}/{}", row.provider_id, row.subject))
    } else {
        None
    };
    Ok(list_of(
        uri,
        query,
        page.iter().map(link_json).collect(),
        next,
    ))
}

async fn identity(
    State(state): State<AppState>,
    Path((project_id, provider_id, subject)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    match identity_answer(&state, &project_id, &provider_id, &subject, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn identity_answer(
    state: &AppState,
    project_id: &str,
    provider_id: &str,
    subject: &str,
    headers: &HeaderMap,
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
    let link = fr_db::project_auth::identity(&client, project_id, provider_id, subject)
        .await?
        .ok_or_else(|| v2::not_found("Identity"))?;
    let now = state.now();
    let customer =
        fr_db::customers::find_customer(&client, &link.project_id, &link.app_user_id).await?;
    let mut entitlements: Vec<Value> = Vec::new();
    let mut currencies: Map<String, Value> = Map::new();
    if let Some(customer) = customer.as_ref() {
        let state_row =
            crate::customers::customer_state(&client, &link.project_id, customer).await?;
        let map = fr_db::models::entitlement_map(&client, &link.project_id).await?;
        entitlements = fr_core::entitlements::compute_entitlements(&state_row, &map)
            .into_iter()
            .filter(|entitlement| fr_core::entitlements::is_active(entitlement, now))
            .map(|entitlement| {
                json!({
                    "lookup_key": entitlement.identifier,
                    "expires_at": entitlement.expires_date.map(|date| date.timestamp_millis()),
                })
            })
            .collect();
        for balance in fr_db::customers::virtual_currency_balances(
            &client,
            &link.project_id,
            &customer.id,
            true,
        )
        .await?
        {
            currencies.insert(
                balance.code.clone(),
                json!({
                    "balance": balance.balance,
                    "name": balance.name,
                    "code": balance.code,
                }),
            );
        }
    }
    let mut out = link_json(&link);
    out["customer_id"] = customer
        .as_ref()
        .map(|customer| json!(customer.original_app_user_id))
        .unwrap_or(Value::Null);
    out["active_entitlements"] = Value::Array(entitlements);
    out["virtual_currencies"] = Value::Object(currencies);
    Ok(out)
}

async fn delete_identity(
    State(state): State<AppState>,
    Path((project_id, provider_id, subject)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    match delete_identity_answer(&state, &project_id, &provider_id, &subject, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn delete_identity_answer(
    state: &AppState,
    project_id: &str,
    provider_id: &str,
    subject: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "customer_information:customers:read_write",
    )
    .await?;
    let link = fr_db::project_auth::identity(&client, project_id, provider_id, subject)
        .await?
        .ok_or_else(|| v2::not_found("Identity"))?;
    let subjects = vec![link.subject.clone()];
    fr_db::project_auth::revoke_sessions_for_subjects(
        &client,
        &link.project_id,
        &link.provider_id,
        &subjects,
    )
    .await?;
    fr_db::project_auth::delete_identity(&client, &link.provider_id, &link.subject).await?;
    Ok(json!({
        "object": "auth_identity",
        "provider_id": link.provider_id,
        "subject": link.subject,
        "deleted_at": state.now().timestamp_millis(),
    }))
}

// ---- Request bodies --------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct SettingsInput {
    enabled: Option<bool>,
    allow_anonymous: Option<bool>,
}

fn parse_settings(body: &Value) -> Result<SettingsInput, V2Error> {
    let object = body
        .as_object()
        .ok_or_else(|| zod_issue("", format!("Expected object, received {}", zod_type(body))))?;
    let enabled = match object.get("enabled") {
        None => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(other) => {
            return Err(zod_issue(
                "enabled",
                format!("Expected boolean, received {}", zod_type(other)),
            ));
        }
    };
    let allow_anonymous = match object.get("allow_anonymous") {
        None => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(other) => {
            return Err(zod_issue(
                "allow_anonymous",
                format!("Expected boolean, received {}", zod_type(other)),
            ));
        }
    };
    Ok(SettingsInput {
        enabled,
        allow_anonymous,
    })
}

#[derive(Debug, Clone, Default)]
struct ProviderInput {
    kind: Option<String>,
    name: Option<String>,
    firebase_project_id: Option<String>,
    issuer: Option<String>,
    audiences: Option<Vec<String>>,
    jwks_url: Option<Option<String>>,
    app_user_id_claim: Option<String>,
    app_user_id_prefix: Option<String>,
    enabled: Option<bool>,
}

fn parse_provider(body: &Value, creating: bool) -> Result<ProviderInput, V2Error> {
    let object = body
        .as_object()
        .ok_or_else(|| zod_issue("", format!("Expected object, received {}", zod_type(body))))?;
    let kind = if creating {
        match object.get("kind") {
            None => return Err(zod_issue("kind", "Required")),
            Some(Value::String(kind)) if kind == "firebase" || kind == "oidc" => Some(kind.clone()),
            Some(other) => {
                return Err(zod_issue(
                    "kind",
                    enum_message(&["firebase", "oidc"], other),
                ));
            }
        }
    } else {
        // `ProviderUpdate = ProviderIn.omit({ kind: true })`: a `kind` member is stripped, not an
        // unknown-key error (the schema is not strict).
        None
    };
    let name = optional_trimmed(object.get("name"), "name", 1, 60)?;
    let firebase_project_id = match object.get("firebase_project_id") {
        None => None,
        Some(Value::String(value)) => {
            let trimmed = crate::webhooks_write::js_trim(value);
            let length = utf16_len(&trimmed);
            if length < 1 {
                return Err(zod_issue(
                    "firebase_project_id",
                    "String must contain at least 1 character(s)",
                ));
            }
            if length > 100 {
                return Err(zod_issue(
                    "firebase_project_id",
                    "String must contain at most 100 character(s)",
                ));
            }
            if !trimmed
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            {
                return Err(V2Error::param(
                    "firebase_project_id: must be a Firebase project ID such as my-app-1a2b3",
                    "firebase_project_id",
                ));
            }
            Some(trimmed)
        }
        Some(other) => {
            return Err(zod_issue(
                "firebase_project_id",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    let issuer = optional_trimmed(object.get("issuer"), "issuer", 0, 500)?;
    let audiences = match object.get("audiences") {
        None => None,
        Some(Value::Array(items)) => {
            if items.len() > 10 {
                return Err(zod_issue(
                    "audiences",
                    "Array must contain at most 10 element(s)",
                ));
            }
            let mut audiences = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let audience = match item {
                    Value::String(value) => crate::webhooks_write::js_trim(value),
                    other => {
                        return Err(zod_issue(
                            &format!("audiences.{index}"),
                            format!("Expected string, received {}", zod_type(other)),
                        ));
                    }
                };
                let length = utf16_len(&audience);
                if length < 1 {
                    return Err(zod_issue(
                        &format!("audiences.{index}"),
                        "String must contain at least 1 character(s)",
                    ));
                }
                if length > 500 {
                    return Err(zod_issue(
                        &format!("audiences.{index}"),
                        "String must contain at most 500 character(s)",
                    ));
                }
                audiences.push(audience);
            }
            Some(audiences)
        }
        Some(other) => {
            return Err(zod_issue(
                "audiences",
                format!("Expected array, received {}", zod_type(other)),
            ));
        }
    };
    let jwks_url = match object.get("jwks_url") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(value)) => {
            let trimmed = crate::webhooks_write::js_trim(value);
            if utf16_len(&trimmed) > 1000 {
                return Err(zod_issue(
                    "jwks_url",
                    "String must contain at most 1000 character(s)",
                ));
            }
            Some(Some(trimmed))
        }
        Some(other) => {
            return Err(zod_issue(
                "jwks_url",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    let app_user_id_claim = match object.get("app_user_id_claim") {
        None => None,
        Some(Value::String(value)) => {
            let trimmed = crate::webhooks_write::js_trim(value);
            let length = utf16_len(&trimmed);
            if length < 1 {
                return Err(zod_issue(
                    "app_user_id_claim",
                    "String must contain at least 1 character(s)",
                ));
            }
            if length > 100 {
                return Err(zod_issue(
                    "app_user_id_claim",
                    "String must contain at most 100 character(s)",
                ));
            }
            if !trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
            {
                return Err(V2Error::param(
                    "app_user_id_claim: must be a claim name such as sub or email",
                    "app_user_id_claim",
                ));
            }
            Some(trimmed)
        }
        Some(other) => {
            return Err(zod_issue(
                "app_user_id_claim",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    let app_user_id_prefix = match object.get("app_user_id_prefix") {
        None => None,
        Some(Value::String(value)) => {
            if utf16_len(value) > 40 {
                return Err(zod_issue(
                    "app_user_id_prefix",
                    "String must contain at most 40 character(s)",
                ));
            }
            if value.chars().any(char::is_whitespace) {
                return Err(V2Error::param(
                    "app_user_id_prefix: must not contain spaces",
                    "app_user_id_prefix",
                ));
            }
            Some(value.clone())
        }
        Some(other) => {
            return Err(zod_issue(
                "app_user_id_prefix",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    let enabled = match object.get("enabled") {
        None => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(other) => {
            return Err(zod_issue(
                "enabled",
                format!("Expected boolean, received {}", zod_type(other)),
            ));
        }
    };
    Ok(ProviderInput {
        kind,
        name,
        firebase_project_id,
        issuer,
        audiences,
        jwks_url,
        app_user_id_claim,
        app_user_id_prefix,
        enabled,
    })
}

/// `z.string().trim().min(min).max(max).optional()`; `min` 0 is the TypeScript's `max` only form.
fn optional_trimmed(
    value: Option<&Value>,
    name: &str,
    min: usize,
    max: usize,
) -> Result<Option<String>, V2Error> {
    let text = match value {
        None => return Ok(None),
        Some(Value::String(text)) => text,
        Some(other) => {
            return Err(zod_issue(
                name,
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    let trimmed = crate::webhooks_write::js_trim(text);
    let length = utf16_len(&trimmed);
    if length < min {
        return Err(zod_issue(
            name,
            format!("String must contain at least {min} character(s)"),
        ));
    }
    if length > max {
        return Err(zod_issue(
            name,
            format!("String must contain at most {max} character(s)"),
        ));
    }
    Ok(Some(trimmed))
}

#[derive(Debug, Clone)]
struct TestTokenInput {
    id_token: String,
}

fn parse_test_token(body: &Value) -> Result<TestTokenInput, V2Error> {
    let object = body
        .as_object()
        .ok_or_else(|| zod_issue("", format!("Expected object, received {}", zod_type(body))))?;
    let id_token = match object.get("id_token") {
        None => return Err(zod_issue("id_token", "Required")),
        Some(Value::String(token)) => token,
        Some(other) => {
            return Err(zod_issue(
                "id_token",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    if id_token.is_empty() {
        return Err(zod_issue(
            "id_token",
            "String must contain at least 1 character(s)",
        ));
    }
    if utf16_len(id_token) > MAX_TOKEN {
        return Err(zod_issue(
            "id_token",
            "String must contain at most 16384 character(s)",
        ));
    }
    Ok(TestTokenInput {
        id_token: id_token.clone(),
    })
}

fn enum_message(values: &[&str], value: &Value) -> String {
    let expected = values
        .iter()
        .map(|value| format!("'{value}'"))
        .collect::<Vec<_>>()
        .join(" | ");
    match value {
        Value::String(text) => {
            format!("Invalid enum value. Expected {expected}, received '{text}'")
        }
        other => format!("Expected {expected}, received {}", zod_type(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(kind: &str) -> AuthProviderRow {
        AuthProviderRow {
            id: "idp_1".to_owned(),
            project_id: "proj".to_owned(),
            kind: kind.to_owned(),
            name: "Provider".to_owned(),
            issuer: "https://issuer.example".to_owned(),
            audiences: vec!["aud".to_owned()],
            jwks_url: None,
            firebase_project_id: None,
            app_user_id_claim: "sub".to_owned(),
            app_user_id_prefix: String::new(),
            enabled: true,
            updated_at: DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
            created_at: DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
        }
    }

    #[test]
    fn the_settings_body_matches_the_typescript_shape() {
        let input = parse_settings(&json!({"enabled": true, "extra": 1})).unwrap();
        assert_eq!(input.enabled, Some(true));
        assert_eq!(input.allow_anonymous, None);
        let error = parse_settings(&json!({"enabled": "yes"})).unwrap_err();
        assert_eq!(error.message, "enabled: Expected boolean, received string");
        assert_eq!(
            settings_json(&AuthSettings::default()),
            json!({"object": "auth_settings", "enabled": false, "allow_anonymous": false})
        );
    }

    #[test]
    fn the_provider_body_checks_every_member() {
        let error = parse_provider(&json!({}), true).unwrap_err();
        assert_eq!(error.message, "kind: Required");
        let error = parse_provider(&json!({"kind": "nope"}), true).unwrap_err();
        assert!(error.message.starts_with(
            "kind: Invalid enum value. Expected 'firebase' | 'oidc', received 'nope'"
        ));
        let error = parse_provider(
            &json!({"kind": "oidc", "firebase_project_id": "Bad Id"}),
            true,
        )
        .unwrap_err();
        assert_eq!(
            error.message,
            "firebase_project_id: must be a Firebase project ID such as my-app-1a2b3"
        );
        let error = parse_provider(
            &json!({"kind": "oidc", "audiences": ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k"]}),
            true,
        )
        .unwrap_err();
        assert_eq!(
            error.message,
            "audiences: Array must contain at most 10 element(s)"
        );
        // `kind` is stripped on an update, not an unknown-key error.
        assert!(parse_provider(&json!({"kind": "nope"}), false).is_ok());
    }

    #[test]
    fn a_firebase_provider_derives_its_issuer_and_audience() {
        let input = parse_provider(
            &json!({"kind": "firebase", "firebase_project_id": "my-app-1a2b3"}),
            true,
        )
        .unwrap();
        assert!(provider_columns_test(&input, "firebase", None).is_ok());
    }

    fn provider_columns_test(
        input: &ProviderInput,
        kind: &str,
        current: Option<&AuthProviderRow>,
    ) -> Result<Columns, V2Error> {
        let state = crate::AppState::new(None, chrono::Utc::now);
        provider_columns(&state, input, kind, current)
    }

    #[test]
    fn provider_json_renders_the_derived_key_source() {
        let firebase = provider("firebase");
        let value = provider_json(&firebase);
        assert_eq!(value["jwks_url"], json!(FIREBASE_JWKS));
        assert_eq!(value["jwks_source"], json!("firebase"));
        let oidc = provider("oidc");
        let value = provider_json(&oidc);
        assert_eq!(value["jwks_url"], Value::Null);
        assert_eq!(value["jwks_source"], json!("discovery"));
    }

    #[test]
    fn the_token_body_is_bounded() {
        let error = parse_test_token(&json!({})).unwrap_err();
        assert_eq!(error.message, "id_token: Required");
        let long = "x".repeat(16_385);
        let error = parse_test_token(&json!({"id_token": long})).unwrap_err();
        assert_eq!(
            error.message,
            "id_token: String must contain at most 16384 character(s)"
        );
    }
}
