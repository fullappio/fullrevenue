//! SDK keys: `resolveKey` (`apps/server/src/services/auth.ts`) and the subscriber-token pin of the
//! SDK middleware (`pinSubscriber` in `apps/server/src/routes/sdk.ts`).
//!
//! - A key is a subscriber token when it starts with `frat_` (v2 `authenticate`) or is shaped like a
//!   compact JWT (the access tokens of FullRevenue Auth sign-in). Both are looked up by SHA-256 in
//!   `subscriber_tokens`; a JWT's claims are never read. `sk_` keys are secret keys; anything else
//!   is an app public key.
//! - A subscriber token speaks for one app user id of its app, for one hour. [`subscriber_gate`]
//!   runs before every SDK route (not the health bodies): an unknown or revoked token, an expired
//!   one, a path or a body naming another app user id are all 401 `7224`, so an SDK in token mode
//!   refreshes or signs in again.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::AppState;
use crate::error::SdkError;
use crate::sdk;

pub(crate) const SUBSCRIBER_TOKEN_PREFIX: &str = "frat_";

/// `isSubscriberToken`: `frat_…`, or `/^eyJ[A-Za-z0-9_-]*\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/`.
pub(crate) fn is_subscriber_token(key: &str) -> bool {
    if key.starts_with(SUBSCRIBER_TOKEN_PREFIX) {
        return true;
    }
    let url_safe = |part: &str| {
        part.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    };
    let mut parts = key.split('.');
    let (Some(head), Some(payload), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    head.strip_prefix("eyJ").is_some_and(url_safe)
        && !payload.is_empty()
        && url_safe(payload)
        && !signature.is_empty()
        && url_safe(signature)
}

/// What `resolveKey` found for a key.
#[derive(Debug, Clone)]
pub(crate) enum ResolvedKey {
    /// An app public key (`appl_`, `goog_`, `test_`, …).
    Public(fr_db::models::AppRow),
    /// A secret key (`sk_…`).
    Secret(fr_db::models::ApiKeyRow),
    /// A subscriber token, pinned to `app_user_id` of `app`; expired when `expires_at <= now`.
    Subscriber(fr_db::models::SubscriberTokenRow),
}

impl ResolvedKey {
    /// `auth.projectId`: a subscriber token answers with its own project.
    pub(crate) fn project_id(&self) -> &str {
        match self {
            Self::Public(app) => &app.project_id,
            Self::Secret(key) => &key.project_id,
            Self::Subscriber(token) => &token.project_id,
        }
    }
}

/// `resolveKey`: subscriber tokens first, then secret keys by hash, then app public keys. An empty
/// key is unknown.
pub(crate) async fn resolve_key(
    client: &fr_db::Client,
    key: &str,
) -> Result<Option<ResolvedKey>, fr_db::models::QueryError> {
    if key.is_empty() {
        return Ok(None);
    }
    let hash = || fr_db::models::sha256_hex(key);
    if is_subscriber_token(key) {
        return Ok(fr_db::models::subscriber_token_by_hash(client, &hash())
            .await?
            .map(ResolvedKey::Subscriber));
    }
    if key.starts_with("sk_") {
        return Ok(fr_db::models::api_key_by_hash(client, &hash())
            .await?
            .map(ResolvedKey::Secret));
    }
    Ok(fr_db::models::app_by_public_key(client, key)
        .await?
        .map(ResolvedKey::Public))
}

/// The answer for a subscriber-shaped key `resolveKey` does not know (unknown or revoked).
pub(crate) fn unknown_token() -> SdkError {
    SdkError::InvalidAuthToken("The access token is not valid. Sign in again.".to_owned())
}

fn expired_token() -> SdkError {
    SdkError::InvalidAuthToken(
        "The access token has expired. Ask your server for a new one.".to_owned(),
    )
}

pub(crate) fn other_user() -> SdkError {
    SdkError::InvalidAuthToken("The access token belongs to another app user id.".to_owned())
}

/// The SDK middleware's unauthenticated paths (signature-verified health calls).
fn is_unauthenticated(path: &str) -> bool {
    path == "/v1/health"
        || path == "/v1/health/connectivity"
        || path.ends_with("/health_report_availability")
}

/// `USERLESS_POSTS`: POSTs whose path segment after `subscribers/` or `customercenter/` is no user.
const USERLESS_POSTS: [&str; 3] = [
    "/v1/subscribers/identify",
    "/v1/subscribers/redeem_purchase",
    "/v1/customercenter/support/create-ticket",
];

/// `BODY_USER_POSTS`, plus `/v1/subscribers/{id}/alias`: POSTs whose body names an app user id.
const BODY_USER_POSTS: [&str; 4] = [
    "/v1/receipts",
    "/v1/subscribers/identify",
    "/v1/subscribers/redeem_purchase",
    "/v1/offers",
];

/// `safeDecode`: `decodeURIComponent`, or the value as sent when it is malformed.
fn safe_decode(value: &str) -> String {
    crate::offerings::decode_uri_component(value).unwrap_or_else(|_| value.to_owned())
}

/// The `[^/]+` segment of `^/(?:rcbilling/)?v1/(?:subscribers|customercenter)/([^/]+)`.
fn user_segment(path: &str) -> Option<&str> {
    let rest = path
        .strip_prefix("/rcbilling/v1/")
        .or_else(|| path.strip_prefix("/v1/"))?;
    let rest = rest
        .strip_prefix("subscribers/")
        .or_else(|| rest.strip_prefix("customercenter/"))?;
    let segment = rest.split('/').next().unwrap_or("");
    (!segment.is_empty()).then_some(segment)
}

/// The path half of `pinSubscriber`: a subscriber or Customer Center path names another app user
/// id. The segment is decoded twice, the way the routes read it (the router, then `userId()`).
pub(crate) fn path_names_another_user(path: &str, post: bool, app_user_id: &str) -> bool {
    let Some(segment) = user_segment(path) else {
        return false;
    };
    if post && USERLESS_POSTS.contains(&path) {
        return false;
    }
    safe_decode(&safe_decode(segment)) != app_user_id
}

/// `^/v1/subscribers/[^/]+/alias$`.
fn is_alias_path(path: &str) -> bool {
    path.strip_prefix("/v1/subscribers/")
        .and_then(|rest| rest.strip_suffix("/alias"))
        .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}

/// The body half of `pinSubscriber`: `app_user_id` or `new_app_user_id` present (null included) and,
/// as `String(value)` decoded once, another app user id. identify and alias would merge, or answer
/// for, the customer named by `new_app_user_id`.
pub(crate) fn body_names_another_user(body: &Value, app_user_id: &str) -> bool {
    let Value::Object(map) = body else {
        return false;
    };
    ["app_user_id", "new_app_user_id"].iter().any(|key| {
        map.get(*key).is_some_and(|value| {
            let text = match value {
                Value::Null => "null".to_owned(),
                other => sdk::js_string(other),
            };
            safe_decode(&text) != app_user_id
        })
    })
}

/// The largest body the pin reads (axum's default body limit, which the handlers apply too).
const BODY_LIMIT: usize = 2 * 1024 * 1024;

/// The SDK middleware's subscriber-token half: every other key passes through untouched (the
/// handlers authenticate it with [`sdk::authorize`]).
pub(crate) async fn subscriber_gate(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let key = sdk::bearer(request.headers()).to_owned();
    if !is_subscriber_token(&key) || is_unauthenticated(request.uri().path()) {
        return next.run(request).await;
    }
    let now = state.now();
    match pin(&state, request, &key, now).await {
        Ok(request) => next.run(request).await,
        Err(Refusal::Sdk(error)) => {
            let mut response = error.into_response();
            sdk::set_request_time(&mut response, now);
            response
        }
        Err(Refusal::TooLarge) => {
            (StatusCode::PAYLOAD_TOO_LARGE, "length limit exceeded").into_response()
        }
    }
}

enum Refusal {
    Sdk(SdkError),
    TooLarge,
}

impl From<SdkError> for Refusal {
    fn from(error: SdkError) -> Self {
        Self::Sdk(error)
    }
}

/// `resolveKey` + `pinSubscriber`: the token must be known, unexpired, and every app user id the
/// request names must be its own.
async fn pin(
    state: &AppState,
    request: Request,
    key: &str,
    now: DateTime<Utc>,
) -> Result<Request, Refusal> {
    let database_url = state.database_url().ok_or(SdkError::MissingDatabase)?;
    let client = fr_db::connect(database_url)
        .await
        .map_err(SdkError::Connect)?;
    let resolved = resolve_key(&client, key).await.map_err(SdkError::from)?;
    drop(client);
    let Some(ResolvedKey::Subscriber(token)) = resolved else {
        return Err(unknown_token().into());
    };
    if token.expires_at <= now {
        return Err(expired_token().into());
    }
    let path = request.uri().path().to_owned();
    let post = request.method() == Method::POST;
    if path_names_another_user(&path, post, &token.app_user_id) {
        return Err(other_user().into());
    }
    if post && (BODY_USER_POSTS.contains(&path.as_str()) || is_alias_path(&path)) {
        let (parts, body) = request.into_parts();
        let bytes = axum::body::to_bytes(body, BODY_LIMIT)
            .await
            .map_err(|_| Refusal::TooLarge)?;
        if body_names_another_user(&sdk::parse_body(&bytes), &token.app_user_id) {
            return Err(other_user().into());
        }
        return Ok(Request::from_parts(parts, Body::from(bytes)));
    }
    Ok(request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn subscriber_tokens_follow_the_typescript_pattern() {
        assert!(is_subscriber_token("frat_abc"));
        assert!(is_subscriber_token(
            "eyJhbGciOiJFZERTQSJ9.eyJzdWIiOiJ4In0.c2ln"
        ));
        assert!(is_subscriber_token("eyJ.a.b"));
        assert!(!is_subscriber_token("eyJ.a."));
        assert!(!is_subscriber_token("eyJ..b"));
        assert!(!is_subscriber_token("eyJ=.a.b"));
        assert!(!is_subscriber_token("eyJa.b.c.d"));
        assert!(!is_subscriber_token("abc.def.ghi"));
        assert!(!is_subscriber_token("appl_key"));
        assert!(!is_subscriber_token("sk_key"));
    }

    #[test]
    fn the_path_pin_reads_ids_the_way_the_routes_do() {
        let other = |path: &str, post: bool| path_names_another_user(path, post, "pinned");
        assert!(!other("/v1/subscribers/pinned", false));
        assert!(!other("/v1/subscribers/pinned/offerings", false));
        assert!(!other("/rcbilling/v1/subscribers/pinned/products", false));
        assert!(!other("/v1/subscribers/%2570inned", false));
        assert!(other("/v1/subscribers/someone_else", false));
        assert!(other("/v1/customercenter/support", false));
        assert!(other("/v1/subscribers/identify", false));
        assert!(!other("/v1/subscribers/identify", true));
        assert!(!other("/v1/customercenter/support/create-ticket", true));
        assert!(!other("/v1/customer", false));
        assert!(!other("/v1/receipts", true));
        assert!(is_alias_path("/v1/subscribers/x/alias"));
        assert!(!is_alias_path("/v1/subscribers//alias"));
        assert!(!is_alias_path("/v1/subscribers/a/b/alias"));
    }

    #[test]
    fn the_body_pin_compares_string_values_decoded_once() {
        let other = |body: Value| body_names_another_user(&body, "pinned");
        assert!(!other(json!({ "app_user_id": "pinned" })));
        assert!(!other(json!({ "app_user_id": "pin%6Eed" })));
        assert!(!other(json!({ "fetch_token": "x" })));
        assert!(!other(json!(null)));
        assert!(!other(json!(["app_user_id"])));
        assert!(other(json!({ "app_user_id": "someone_else" })));
        assert!(other(json!({ "app_user_id": null })));
        assert!(other(
            json!({ "app_user_id": "pinned", "new_app_user_id": "z" })
        ));
    }
}
