//! `GET /v2/projects/{project_id}/setup_health`: the Overview's setup-health panel and the Apps page;
//! `DELETE /v2/projects/{project_id}` (the dashboard's project delete) and the `/v2/*` fallback
//! (an unknown v2 path answers v2's JSON 404 after the same auth as `routes/v2/index.ts`).
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/extensions.ts` (the route, the 24-hour webhook delivery window, the
//!   `failing` list and the SDK-version list);
//! - `apps/server/src/routes/v2/notification-health.ts` (`notificationHealth`);
//! - `apps/server/src/routes/v2/setup.ts`'s `apiOriginOf` and `shapes.ts`'s `notificationStoreOf`,
//!   `storeCredentialsConfigured` and the `*KeyConfigured` helpers (`services/store-secrets.ts`);
//! - `apps/server/src/services/sdk-versions.ts` (`sdkSupport`, `sdkCaveats`, `sdkVersionsOf`);
//! - `apps/server/src/services/webhooks.ts`'s `apiDeliveryStatus`.
//!
//! Wire rules kept exactly: `checked_at` and every timestamp are `ms()`; a notification counts for an
//! app's status only when it was not a rejected (unauthenticated) request; a failing webhook is the
//! endpoint's last **attempted** delivery ordered by `next_attempt_at`, then `created_at`; a delivery
//! being sent reads as `pending`; `delivered_percent_24h` is `Math.round(x * 1000) / 10`, null
//! without attempts.
//!
//! Scope is RevenueCat's `project_configuration:apps:read`.

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get};
use chrono::{DateTime, Utc};
use fr_db::setup::{
    NotificationRow, SdkCustomerCount, SetupAppRow, SetupDeliveryRow, SetupWebhookRow,
};
use serde_json::{Value, json};

use crate::AppState;
use crate::offerings::request_origin;
use crate::v2::{
    self, Principal, V2Error, authorize, authorize_principal, database, not_found, request_now,
};

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/setup_health", get(setup_health))
        .route("/v2/projects/{project_id}", delete(project_delete))
        // `routes/v2/index.ts`'s `r.all("/v2/*")`: an unknown v2 path answers the v2 JSON 404 (after
        // the same auth the middleware applies), instead of falling through to the public pay
        // catch-all or the bare router 404. The catch-all has the lowest priority, so every
        // registered `/v2/...` route still wins.
        .route("/v2/{*rest}", any(v2_unmatched))
}

/// `DELETE /v2/projects/:project_id`: deletes the project and everything in it. Dashboard only, and
/// only an admin (the extension in `routes/v2/setup.ts`).
async fn project_delete(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match project_delete_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn project_delete_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    let principal = authorize_principal(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:projects:read_write",
    )
    .await?;
    let project = fr_db::settings::project(&client, project_id)
        .await?
        .ok_or_else(|| not_found("Project"))?;
    match &principal {
        Principal::Key { .. } => {
            return Err(V2Error::new(
                StatusCode::FORBIDDEN,
                "authorization_error",
                "Projects can only be deleted from the dashboard by an admin.",
            ));
        }
        Principal::User { role, .. } if role != "admin" => {
            return Err(V2Error::new(
                StatusCode::FORBIDDEN,
                "authorization_error",
                "Only project admins can delete a project.",
            ));
        }
        Principal::User { .. } => {}
    }
    // `releaseVerifiedHostnames` is a no-op without Cloudflare for SaaS configured (the Rust state
    // has no such client), exactly like the TypeScript when `cloudflareSaas` is absent.
    fr_db::settings::delete_project(&client, &project.id).await?;
    Ok(json!({
        "object": "project",
        "id": project.id,
        "deleted_at": request_now(state).timestamp_millis(),
    }))
}

/// `r.all("/v2/*")`: the auth middleware of `routes/v2/index.ts`, then its JSON 404.
async fn v2_unmatched(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    match v2_unmatched_auth(&state, &method, &headers).await {
        Ok(()) => V2Error::new(
            StatusCode::NOT_FOUND,
            "resource_missing",
            "Resource not found.",
        )
        .into_response(),
        Err(error) => error.into_response(),
    }
}

/// The `/v2/*` middleware without a project: a secret key (any project) or a signed-in session, the
/// cross-origin write refusal, and the key's `last_used_at` bookkeeping.
async fn v2_unmatched_auth(
    state: &AppState,
    method: &Method,
    headers: &HeaderMap,
) -> Result<(), V2Error> {
    let client = database(state).await?;
    let now = request_now(state);
    let missing = || {
        V2Error::new(
            StatusCode::UNAUTHORIZED,
            "authentication_error",
            "Missing API key. Send Authorization: Bearer <secret key>.",
        )
    };
    let authorization = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(raw) = authorization {
        // `header.replace(/^Bearer\s+/i, "").trim()`
        let key = match raw.get(..6) {
            Some(prefix)
                if prefix.eq_ignore_ascii_case("bearer")
                    && raw[6..].starts_with(char::is_whitespace) =>
            {
                raw[6..].trim_start()
            }
            _ => raw,
        };
        if key.starts_with("sk_") {
            let hash = fr_db::models::sha256_hex(key);
            let Some(row) = fr_db::models::api_key_by_hash(&client, &hash).await? else {
                return Err(V2Error::new(
                    StatusCode::UNAUTHORIZED,
                    "authentication_error",
                    "Invalid API key.",
                ));
            };
            fr_db::api_keys::touch_last_used(&client, &row.id, now).await?;
            return Ok(());
        }
        return match fr_db::models::app_by_public_key(&client, key).await? {
            Some(_) => Err(V2Error::new(
                StatusCode::FORBIDDEN,
                "authorization_error",
                "API v2 requires a secret API key (sk_...). Public app keys only work with the SDK \
                 endpoints.",
            )),
            None => Err(V2Error::new(
                StatusCode::UNAUTHORIZED,
                "authentication_error",
                "Invalid API key.",
            )),
        };
    }
    let site = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok());
    if !matches!(method.as_str(), "GET" | "HEAD" | "OPTIONS")
        && matches!(site, Some("cross-site") | Some("same-site"))
    {
        return Err(V2Error::new(
            StatusCode::FORBIDDEN,
            "authorization_error",
            "Dashboard requests must come from the dashboard.",
        ));
    }
    let session = v2::session_cookie(headers).ok_or_else(missing)?;
    fr_db::ee::session_user(&client, &session, now)
        .await?
        .ok_or_else(missing)?;
    Ok(())
}

async fn setup_health(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match setup_health_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn setup_health_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    _query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read",
    )
    .await?;
    let now = request_now(state);
    let origin = api_origin(state, headers, uri);
    let since_24h = now - chrono::Duration::days(1);

    let mut apps = Vec::new();
    for app in fr_db::setup::apps(&client, project_id).await? {
        apps.push(app_json(&client, &app, &origin, since_24h).await?);
    }

    let hooks = fr_db::setup::webhooks(&client, project_id).await?;
    let hook_ids: Vec<String> = hooks.iter().map(|hook| hook.id.clone()).collect();
    let recent = fr_db::setup::deliveries_since(&client, &hook_ids, since_24h).await?;
    let attempted: Vec<&SetupDeliveryRow> = recent
        .iter()
        .filter(|delivery| delivery.attempts > 0)
        .collect();
    let delivered = attempted
        .iter()
        .filter(|delivery| delivery.status == "delivered")
        .count();
    let mut failing = Vec::new();
    for hook in &hooks {
        if let Some(last) = fr_db::setup::last_attempted_delivery(&client, &hook.id).await?
            && last.status != "delivered"
        {
            failing.push(failing_json(hook, &last));
        }
    }
    let webhooks = json!({
        "total": hooks.len(),
        "attempted_24h": attempted.len(),
        "delivered_24h": delivered,
        "failed_24h": attempted.iter().filter(|delivery| delivery.status == "failed").count(),
        "pending": recent
            .iter()
            .filter(|delivery| delivery.status == "pending" || delivery.status == "sending")
            .count(),
        "delivered_percent_24h": if attempted.is_empty() {
            Value::Null
        } else {
            // `Math.round((delivered / attempted.length) * 1000) / 10`
            json!((delivered as f64 / attempted.len() as f64 * 1000.0).round() / 10.0)
        },
        "failing": failing,
    });

    let versions = fr_db::setup::sdk_versions(&client, project_id).await?;
    let counts =
        fr_db::setup::sdk_customer_counts(&client, project_id, now - chrono::Duration::days(30))
            .await?;
    let sdk_versions: Vec<Value> = versions
        .iter()
        .map(|version| sdk_version_json(version, &counts))
        .collect();

    let body = json!({
        "object": "setup_health",
        "project_id": project_id,
        "checked_at": now.timestamp_millis(),
        "apps": apps,
        "webhooks": webhooks,
        "sdk_versions": sdk_versions,
    });
    drop(client);
    Ok(body)
}

/// `apiOriginOf(deps, c)`: `deps.apiUrl` (`FULLREVENUE_API_URL`) wins, else the request's origin, with
/// trailing slashes removed.
pub(crate) fn api_origin(state: &AppState, headers: &HeaderMap, uri: &Uri) -> String {
    let origin = state
        .api_url()
        .map(str::to_owned)
        .unwrap_or_else(|| request_origin(headers, uri));
    origin.trim_end_matches('/').to_owned()
}

/// One `apps` item: its identity, the notification URL of its store, `notificationHealth`, and
/// whether the store's credentials are saved.
async fn app_json(
    client: &fr_db::Client,
    app: &SetupAppRow,
    origin: &str,
    since_24h: DateTime<Utc>,
) -> Result<Value, V2Error> {
    let store = notification_store_of(&app.app_type);
    let newest = fr_db::setup::latest_notification(client, &app.id).await?;
    let failed = fr_db::setup::latest_failed_notification(client, &app.id).await?;
    let rejected_count = fr_db::setup::rejected_count_since(client, &app.id, since_24h).await?;
    // The TypeScript only looks the last one up when the 24-hour count is non-zero (`rejected?.n ? … : []`).
    let last_rejected = if rejected_count > 0 {
        fr_db::setup::latest_rejected(client, &app.id).await?
    } else {
        None
    };

    let mut out = serde_json::Map::new();
    out.insert("id".to_owned(), json!(app.id));
    out.insert("name".to_owned(), json!(app.name));
    out.insert("type".to_owned(), json!(app.app_type));
    out.insert(
        "notification_url".to_owned(),
        match store {
            Some(store) => json!(format!("{origin}/v1/notifications/{store}/{}", app.id)),
            None => Value::Null,
        },
    );
    out.extend(notification_health(
        app,
        newest.as_ref(),
        failed.as_ref(),
        rejected_count,
        last_rejected,
    ));
    out.insert(
        "credentials_configured".to_owned(),
        json!(credentials_configured(app)),
    );
    Ok(Value::Object(out))
}

/// `notificationHealth(db, app, now)`.
pub(crate) fn notification_health(
    app: &SetupAppRow,
    newest: Option<&NotificationRow>,
    failed: Option<&NotificationRow>,
    rejected_count: i64,
    last_rejected: Option<(DateTime<Utc>, Option<String>)>,
) -> serde_json::Map<String, Value> {
    let ok = app.last_notification_at;
    let failing = newest.is_some_and(|newest| {
        newest.error.is_some() && ok.is_none_or(|ok| newest.received_at >= ok)
    });
    let mut out = serde_json::Map::new();
    out.insert("last_notification_at".to_owned(), ms_or_null(ok));
    out.insert(
        "last_notification_received_at".to_owned(),
        ms_or_null(newest.map(|newest| newest.received_at)),
    );
    out.insert(
        "last_notification_error".to_owned(),
        match failed {
            Some(failed) => json!({
                "at": failed.received_at.timestamp_millis(),
                "type": failed.notification_type,
                "message": failed.error,
            }),
            None => Value::Null,
        },
    );
    out.insert(
        "notification_status".to_owned(),
        json!(if failing {
            "failing"
        } else if ok.is_some() {
            "ready"
        } else if newest.is_some() {
            "received"
        } else {
            "waiting"
        }),
    );
    out.insert(
        "rejected_requests".to_owned(),
        json!({
            "last_24h": rejected_count,
            "last": match last_rejected {
                Some((at, error)) => json!({
                    "at": at.timestamp_millis(),
                    "message": error.unwrap_or_default(),
                }),
                None => Value::Null,
            },
        }),
    );
    out
}

fn ms_or_null(value: Option<DateTime<Utc>>) -> Value {
    match value {
        Some(at) => json!(at.timestamp_millis()),
        None => Value::Null,
    }
}

/// The `failing` entry of one endpoint: its last attempted delivery's answer.
fn failing_json(hook: &SetupWebhookRow, last: &SetupDeliveryRow) -> Value {
    json!({
        "id": hook.id,
        "name": hook.name,
        "url": hook.url,
        "last_status": last.response_status,
        "last_error": last.last_error,
        "last_attempt_at": last.next_attempt_at.timestamp_millis(),
        "delivery_status": api_delivery_status(&last.status),
    })
}

/// `apiDeliveryStatus`: a delivery being sent is still pending to the API.
fn api_delivery_status(status: &str) -> &str {
    if status == "sending" {
        "pending"
    } else {
        status
    }
}

/// `sdkVersionsOf`'s item.
fn sdk_version_json(version: &fr_db::setup::SdkVersionRow, counts: &[SdkCustomerCount]) -> Value {
    let customers_30d: i64 = counts
        .iter()
        .filter(|count| {
            count.platform.as_deref() == Some(version.platform.as_str())
                && count.platform_flavor.as_deref().unwrap_or("native") == version.platform_flavor
                && count.sdk_version.as_deref() == Some(version.sdk_version.as_str())
        })
        .map(|count| count.customers)
        .sum();
    json!({
        "app_id": if version.app_id.is_empty() { Value::Null } else { json!(version.app_id) },
        "platform": version.platform,
        "platform_flavor": version.platform_flavor,
        "platform_flavor_version": if version.platform_flavor_version.is_empty() {
            Value::Null
        } else {
            json!(version.platform_flavor_version)
        },
        "sdk_version": version.sdk_version,
        "support": sdk_support(&version.platform, &version.sdk_version),
        "caveats": sdk_caveats(&version.platform, &version.platform_flavor),
        "customers_30d": customers_30d,
        "platform_version": version.last_platform_version,
        "app_version": version.last_app_version,
        "app_build": version.last_app_build,
        "bundle_id": version.last_bundle_id,
        "last_app_user_id": version.last_app_user_id,
        "first_seen_at": version.first_seen_at.timestamp_millis(),
        "last_seen_at": version.last_seen_at.timestamp_millis(),
    })
}

/// `notificationStoreOf(type)`: the `{store}` segment of `/v1/notifications/{store}/{app_id}`.
pub(crate) fn notification_store_of(app_type: &str) -> Option<&'static str> {
    match app_type {
        "app_store" | "mac_app_store" => Some("apple"),
        "play_store" => Some("google"),
        "amazon" => Some("amazon"),
        "stripe" => Some("stripe"),
        "paddle" => Some("paddle"),
        "roku" => Some("roku"),
        "galaxy" => Some("galaxy"),
        _ => None,
    }
}

/// `storeSecretSet(app, field)` (`services/store-secrets.ts`): a sealed secret whose hint exists, or a
/// value still plain in `credentials`.
pub(crate) fn store_secret_set(credentials: &Value, secret_hints: &Value, field: &str) -> bool {
    if let Value::Object(hints) = secret_hints
        && hints.contains_key(field)
    {
        return true;
    }
    secret_text(credentials.get(field)).is_some()
}

/// `secretText(v)`: a trimmed string, an object as its JSON text, anything else null.
pub(crate) fn secret_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Value::Object(_) => Some(value?.to_string()),
        _ => None,
    }
}

/// `has(cr, key)`: a non-empty string in the credentials document.
pub(crate) fn has_string(credentials: &Value, key: &str) -> bool {
    credentials
        .get(key)
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty())
}

/// `storeCredentialsConfigured(a)` (`shapes.ts`).
pub(crate) fn credentials_configured(app: &SetupAppRow) -> bool {
    let credentials = &app.credentials;
    match notification_store_of(&app.app_type) {
        Some("apple") => {
            (store_secret_set(credentials, &app.secret_hints, "subscription_private_key")
                || store_secret_set(credentials, &app.secret_hints, "private_key"))
                && (has_string(credentials, "subscription_key_id")
                    || has_string(credentials, "key_id"))
                && (has_string(credentials, "subscription_key_issuer")
                    || has_string(credentials, "issuer_id"))
        }
        Some("google") => {
            store_secret_set(
                credentials,
                &app.secret_hints,
                "play_service_account_credentials_json",
            ) || store_secret_set(credentials, &app.secret_hints, "service_account")
        }
        Some("amazon") => store_secret_set(credentials, &app.secret_hints, "shared_secret"),
        Some("stripe") => {
            store_secret_set(credentials, &app.secret_hints, "stripe_secret_key")
                || store_secret_set(credentials, &app.secret_hints, "stripe_connect_account_id")
        }
        Some("paddle") => store_secret_set(credentials, &app.secret_hints, "paddle_api_key"),
        Some("roku") => store_secret_set(credentials, &app.secret_hints, "roku_api_key"),
        Some("galaxy") => {
            store_secret_set(
                credentials,
                &app.secret_hints,
                "galaxy_service_account_private_key",
            ) && credentials
                .get("galaxy_service_account_id")
                .and_then(Value::as_str)
                // `!!a.credentials.galaxy_service_account_id`: any non-empty string, spaces included.
                .is_some_and(|value| !value.is_empty())
        }
        _ => {
            app.app_type == "test_store"
                || credentials.as_object().is_some_and(|map| !map.is_empty())
        }
    }
}

/// `family(platform)`: the SDK family whose verified majors we track.
fn sdk_family(platform: &str) -> Option<&'static str> {
    let platform = platform.to_ascii_lowercase();
    match platform.as_str() {
        "ios" | "watchos" | "tvos" | "macos" | "uikitformac" | "visionos" => Some("ios"),
        "android" | "amazon" => Some("android"),
        _ => None,
    }
}

/// `sdkSupport(platform, sdkVersion)`: `verified` for the majors the contract fixtures cover.
fn sdk_support(platform: &str, sdk_version: &str) -> &'static str {
    let Some(family) = sdk_family(platform) else {
        return "untested";
    };
    // `/^(\d+)\./`: the major version, and only when a dot follows it.
    let major = major_of(sdk_version);
    let verified: &[i64] = if family == "ios" { &[5] } else { &[9, 10] };
    match major {
        Some(major) if verified.contains(&major) => "verified",
        _ => "untested",
    }
}

/// `Number(/^(\d+)\./.exec(version)?.[1])`.
fn major_of(version: &str) -> Option<i64> {
    let (digits, _) = version.split_once('.')?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// `sdkCaveats(platform, flavor)`.
fn sdk_caveats(platform: &str, flavor: &str) -> Vec<&'static str> {
    let mut out = vec![
        "Trusted Entitlements: the stock SDK checks RevenueCat's signing key, so keep entitlement \
         verification off (the default) or switch to the FullRevenue fork.",
    ];
    if sdk_family(platform) == Some("android") {
        out.push(
            "Paywall and ad events from the stock Android SDK still go to RevenueCat, not to this \
             server.",
        );
    }
    if flavor.to_ascii_lowercase().contains("flutter") && sdk_family(platform).is_none() {
        out.push(
            "Flutter web ignores setProxyURL in the stock SDK; use the FullRevenue fork on the web.",
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(app_type: &str, credentials: Value, hints: Value) -> SetupAppRow {
        SetupAppRow {
            id: "app_1".to_owned(),
            name: "App".to_owned(),
            app_type: app_type.to_owned(),
            credentials,
            secret_hints: hints,
            last_notification_at: None,
            created_at: DateTime::from_timestamp_millis(0).unwrap(),
        }
    }

    #[test]
    fn notification_store_matches_the_typescript() {
        assert_eq!(notification_store_of("app_store"), Some("apple"));
        assert_eq!(notification_store_of("mac_app_store"), Some("apple"));
        assert_eq!(notification_store_of("play_store"), Some("google"));
        assert_eq!(notification_store_of("amazon"), Some("amazon"));
        assert_eq!(notification_store_of("stripe"), Some("stripe"));
        assert_eq!(notification_store_of("paddle"), Some("paddle"));
        assert_eq!(notification_store_of("roku"), Some("roku"));
        assert_eq!(notification_store_of("galaxy"), Some("galaxy"));
        assert_eq!(notification_store_of("test_store"), None);
        assert_eq!(notification_store_of("rc_billing"), None);
    }

    #[test]
    fn credentials_configured_follows_each_store() {
        assert!(!credentials_configured(&app(
            "app_store",
            json!({"subscription_private_key": "-----BEGIN", "subscription_key_id": "K"}),
            json!({}),
        )));
        assert!(credentials_configured(&app(
            "app_store",
            json!({
                "subscription_private_key": "-----BEGIN", "subscription_key_id": "K",
                "subscription_key_issuer": "I",
            }),
            json!({}),
        )));
        // A sealed secret is known by its hint.
        assert!(credentials_configured(&app(
            "app_store",
            json!({"subscription_key_id": "K", "subscription_key_issuer": "I"}),
            json!({"subscription_private_key": "hint"}),
        )));
        assert!(credentials_configured(&app(
            "play_store",
            json!({"service_account": {"client_email": "x@y"}}),
            json!({}),
        )));
        assert!(!credentials_configured(&app(
            "play_store",
            json!({}),
            json!({}),
        )));
        assert!(credentials_configured(&app(
            "stripe",
            json!({}),
            json!({"stripe_secret_key": "rk_live_…"}),
        )));
        assert!(credentials_configured(&app(
            "paddle",
            json!({"paddle_api_key": "pdl_live_x"}),
            json!({}),
        )));
        assert!(credentials_configured(&app(
            "test_store",
            json!({}),
            json!({})
        )));
        assert!(!credentials_configured(&app(
            "rc_billing",
            json!({}),
            json!({})
        )));
        assert!(credentials_configured(&app(
            "rc_billing",
            json!({"stripe_account_id": "acct_1"}),
            json!({}),
        )));
        assert!(credentials_configured(&app(
            "galaxy",
            json!({"galaxy_service_account_id": "id"}),
            json!({"galaxy_service_account_private_key": "hint"}),
        )));
        assert!(!credentials_configured(&app(
            "galaxy",
            json!({}),
            json!({"galaxy_service_account_private_key": "hint"}),
        )));
        // An empty object is not a saved secret.
        assert!(!store_secret_set(&json!({"k": ""}), &json!({}), "k"));
        assert!(store_secret_set(&json!({"k": "v"}), &json!({}), "k"));
    }

    #[test]
    fn sdk_support_counts_the_verified_majors() {
        assert_eq!(sdk_support("iOS", "5.92.0"), "verified");
        assert_eq!(sdk_support("iOS", "6.0.0"), "untested");
        assert_eq!(sdk_support("android", "10.24.0"), "verified");
        assert_eq!(sdk_support("Android", "9.0"), "verified");
        assert_eq!(sdk_support("android", "11.0"), "untested");
        assert_eq!(sdk_support("amazon", "9.5"), "verified");
        // No dot: `Number(undefined)` is NaN, so the build is untested.
        assert_eq!(sdk_support("ios", "10"), "untested");
        assert_eq!(sdk_support("flutter", "5.92.0"), "untested");
        assert_eq!(sdk_support("iOS", "x.1"), "untested");
    }

    #[test]
    fn sdk_caveats_are_the_typescripts() {
        assert_eq!(
            sdk_caveats("ios", "native"),
            vec![
                "Trusted Entitlements: the stock SDK checks RevenueCat's signing key, so keep \
                 entitlement verification off (the default) or switch to the FullRevenue fork."
            ]
        );
        assert_eq!(sdk_caveats("android", "native").len(), 2);
        // A hybrid SDK speaks the native protocol: no Flutter-web caveat.
        assert_eq!(sdk_caveats("android", "flutter").len(), 2);
        assert_eq!(sdk_caveats("flutter", "flutter").len(), 2);
        assert_eq!(sdk_caveats("web", "flutter").len(), 2);
        assert_eq!(sdk_caveats("web", "native").len(), 1);
    }

    #[test]
    fn delivery_status_maps_sending_to_pending() {
        assert_eq!(api_delivery_status("sending"), "pending");
        assert_eq!(api_delivery_status("pending"), "pending");
        assert_eq!(api_delivery_status("delivered"), "delivered");
        assert_eq!(api_delivery_status("failed"), "failed");
    }

    #[test]
    fn notification_health_matches_the_status_rules() {
        let mut row = app("app_store", json!({}), json!({}));
        let recent = DateTime::from_timestamp_millis(1_700_000_000_000).unwrap();
        let older = DateTime::from_timestamp_millis(1_600_000_000_000).unwrap();
        let ok = NotificationRow {
            received_at: older,
            error: None,
            notification_type: Some("DID_RENEW".to_owned()),
        };
        // Nothing yet: waiting.
        let empty = notification_health(&row, None, None, 0, None);
        assert_eq!(empty["notification_status"], json!("waiting"));
        assert_eq!(empty["last_notification_at"], Value::Null);
        assert_eq!(empty["rejected_requests"]["last_24h"], json!(0));
        // Received but never processed: received.
        let received = notification_health(&row, Some(&ok), None, 0, None);
        assert_eq!(received["notification_status"], json!("received"));
        // Processed: ready.
        row.last_notification_at = Some(older);
        assert_eq!(
            notification_health(&row, Some(&ok), None, 0, None)["notification_status"],
            json!("ready")
        );
        // An error after the last success: failing, with the error block.
        let failed = NotificationRow {
            received_at: recent,
            error: Some("bad bundle id".to_owned()),
            notification_type: Some("DID_RENEW".to_owned()),
        };
        let failing =
            notification_health(&row, Some(&failed), Some(&failed), 2, Some((recent, None)));
        assert_eq!(failing["notification_status"], json!("failing"));
        assert_eq!(
            failing["last_notification_error"],
            json!({"at": 1_700_000_000_000_i64, "type": "DID_RENEW", "message": "bad bundle id"})
        );
        assert_eq!(
            failing["rejected_requests"],
            json!({"last_24h": 2, "last": {"at": 1_700_000_000_000_i64, "message": ""}})
        );
        // A newer success after the error: ready again, the error block still shows the last failure.
        row.last_notification_at = Some(recent);
        let recovered = notification_health(&row, Some(&ok), Some(&failed), 0, None);
        assert_eq!(recovered["notification_status"], json!("ready"));
        assert!(recovered["last_notification_error"].is_object());
    }

    #[test]
    fn sdk_version_json_sums_the_customer_counts() {
        let version = fr_db::setup::SdkVersionRow {
            app_id: String::new(),
            platform: "iOS".to_owned(),
            platform_flavor: "native".to_owned(),
            platform_flavor_version: String::new(),
            sdk_version: "5.92.0".to_owned(),
            last_platform_version: Some("18.0".to_owned()),
            last_app_version: None,
            last_app_build: None,
            last_bundle_id: Some("com.example".to_owned()),
            last_app_user_id: Some("user_1".to_owned()),
            first_seen_at: DateTime::from_timestamp_millis(1_600_000_000_000).unwrap(),
            last_seen_at: DateTime::from_timestamp_millis(1_700_000_000_000).unwrap(),
        };
        let counts = vec![
            SdkCustomerCount {
                platform: Some("iOS".to_owned()),
                platform_flavor: None,
                sdk_version: Some("5.92.0".to_owned()),
                customers: 2,
            },
            SdkCustomerCount {
                platform: Some("iOS".to_owned()),
                platform_flavor: Some("flutter".to_owned()),
                sdk_version: Some("5.92.0".to_owned()),
                customers: 5,
            },
            SdkCustomerCount {
                platform: None,
                platform_flavor: None,
                sdk_version: None,
                customers: 9,
            },
        ];
        let json = sdk_version_json(&version, &counts);
        assert_eq!(json["app_id"], Value::Null);
        assert_eq!(json["platform_flavor_version"], Value::Null);
        assert_eq!(json["customers_30d"], json!(2));
        assert_eq!(json["support"], json!("verified"));
        assert_eq!(json["platform_version"], json!("18.0"));
    }
}
