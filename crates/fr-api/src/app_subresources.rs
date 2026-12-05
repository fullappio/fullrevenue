//! App sub-resources the dashboard's app pages call: the update (`POST …/apps/{id}`), a subscriber
//! access token (`POST …/apps/{id}/authenticate`) and the non-secret store setup state
//! (`GET …/apps/{id}/store_settings`). The store's product list lives in [`crate::store_products`].
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/apps.ts` (`AppUpdate`, `splitDetails`, `checkStoreFields`,
//!   `forwardUrl`, the credentials merge and re-seal, the Stripe Connect conflict);
//! - `apps/server/src/routes/v2/subscriber-auth.ts` (`Authenticate`, `issueSubscriberToken`);
//! - `apps/server/src/routes/v2/setup.ts` (`store_settings`, `apiOriginOf`, `notificationHealth`,
//!   `programOf`);
//! - `apps/server/src/routes/v2/shapes.ts` (`*KeyConfigured`, `paddleIsSandbox`, `stripeModeOf`);
//! - `apps/server/src/services/store-secrets.ts` (`storeSecretHintOf`, `secretText`);
//! - `apps/server/src/services/sample-apps/index.ts` (`SAMPLE_APPS`, `samplePlatformsFor`).
//!
//! Wire rules kept exactly:
//! - an update may only carry the app's own store details (another store's is a 400 on its key);
//!   a null credential clears it, another value replaces it; a secret change re-seals `apps.secrets`;
//!   a connected Stripe app refuses a new restricted key or webhook secret (409);
//! - `store_settings` never returns a secret: `{configured, hint}` and the non-secret ids only;
//! - `authenticate` answers `{object: "authentication", access_token: "frat_…", expires_at}` (one
//!   hour) scoped to that app user id;
//!
//! Known gaps versus the TypeScript (recorded in the block report): "Connect with Stripe"
//! (`GET/POST …/stripe_connect`) is not in this module.

use std::collections::BTreeMap;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use fr_db::catalog_v2::AppCatalogRow;
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::apps::APP_TYPES;
use crate::v2::{self, V2Error, authorize, database, read_json, utf16_len, zod_issue, zod_type};

/// The routes this module owns (merged by `crate::router_with_state`).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/apps/{app_id}", post(update_app))
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/authenticate",
            post(authenticate),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/store_settings",
            get(store_settings),
        )
}

// ---- Update ---------------------------------------------------------------------------------

async fn update_app(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match update_app_answer(&state, &project_id, &app_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn update_app_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read_write",
    )
    .await?;
    let current = fr_db::catalog_v2::app(&client, project_id, app_id)
        .await?
        .ok_or_else(|| v2::not_found("App"))?;
    let input = parse_app_update(&read_json(body)?)?;
    for app_type in APP_TYPES {
        if app_type != current.app_type
            && input
                .details
                .get(app_type)
                .is_some_and(|details| details.is_some())
        {
            return Err(V2Error::param(
                format!("{app_type} details can only be sent for {app_type} apps."),
                app_type,
            ));
        }
    }
    let own = input
        .details
        .get(&current.app_type)
        .and_then(|details| details.as_ref());
    let (bundle_id, mut rest) = crate::apps::split_details(&current.app_type, own)?;
    // `notification_forward_url`: absent keeps, null or "" turns it off, else the URL.
    let forward = forward_url_update(&mut rest)?;
    crate::apps::check_store_fields(&current.app_type, &mut rest)?;
    let secret_update = crate::store_secrets::take_store_secrets(&current.app_type, &mut rest);
    if current.app_type == "stripe"
        && stripe_connected(&current)
        && (secret_update.contains_key("stripe_secret_key")
            || secret_update.contains_key("stripe_webhook_secret"))
    {
        return Err(V2Error::new(
            StatusCode::CONFLICT,
            "resource_already_exists",
            "This app is connected with Stripe Connect. Disconnect it before adding a restricted key or a webhook signing secret.",
        )
        .with_param("stripe.stripe_secret_key"));
    }
    // A null credential clears it; another value replaces it.
    let mut credentials: Map<String, Value> =
        current.credentials.as_object().cloned().unwrap_or_default();
    for (key, value) in &rest {
        if value.is_null() {
            credentials.remove(key);
        } else {
            credentials.insert(key.clone(), value.clone());
        }
    }
    // Store secrets are (re)sealed when one changes, or one is still plain in `credentials`.
    let mut sealed: Option<(Option<String>, BTreeMap<String, String>)> = None;
    if !secret_update.is_empty()
        || fr_secrets::store_secret_fields(&current.app_type)
            .iter()
            .any(|field| credentials.contains_key(*field))
    {
        let key = state.store_secret_key().map_err(V2Error::internal)?;
        let sealed_credentials = crate::store_secrets::seal_store_secrets(
            &current.app_type,
            &Value::Object(credentials.clone()),
            current.secrets.as_deref(),
            &current.secret_hints,
            &secret_update,
            key.as_ref(),
        )?;
        credentials = sealed_credentials
            .credentials
            .as_object()
            .cloned()
            .unwrap_or_default();
        let hints: BTreeMap<String, String> = sealed_credentials
            .secret_hints
            .as_object()
            .map(|hints| {
                hints
                    .iter()
                    .filter_map(|(key, value)| {
                        value.as_str().map(|value| (key.clone(), value.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        sealed = Some((sealed_credentials.secrets, hints));
    }
    // New credentials (or package name) are checked with the store on the next tick.
    let recheck = bundle_id.is_some()
        || rest.keys().any(|key| !key.starts_with("small_business_"))
        || !secret_update.is_empty();
    let hints = sealed.as_ref().map(|(_, hints)| {
        serde_json::to_value(hints).unwrap_or_else(|_| Value::Object(Map::new()))
    });
    let updated = fr_db::apps::apply_update(
        &client,
        project_id,
        &current.id,
        &fr_db::apps::AppUpdate {
            name: input.name.as_deref().filter(|name| !name.is_empty()),
            bundle_id: bundle_id.as_deref().filter(|id| !id.is_empty()),
            notification_forward_url: forward.as_ref().map(|url| url.as_deref()),
            credentials: &Value::Object(credentials),
            secrets: sealed.as_ref().and_then(|(secrets, _)| secrets.as_deref()),
            secret_hints: hints.as_ref(),
            recheck,
        },
    )
    .await?;
    if !updated {
        return Err(V2Error::internal("the app update matched no row"));
    }
    let row = fr_db::catalog_v2::app(&client, project_id, app_id)
        .await?
        .ok_or_else(|| V2Error::internal("the app updated a moment ago is gone"))?;
    Ok(crate::catalog::app_json(&row))
}

/// `forwardUrl`: `None` absent (unchanged), `Some(None)` off, `Some(Some(url))` an http(s) URL.
fn forward_url_update(rest: &mut Map<String, Value>) -> Result<Option<Option<String>>, V2Error> {
    let Some(value) = rest.remove("notification_forward_url") else {
        return Ok(None);
    };
    if value.is_null() || matches!(&value, Value::String(text) if text.is_empty()) {
        return Ok(Some(None));
    }
    let Value::String(text) = &value else {
        return Err(V2Error::param(
            "notification_forward_url must be an http(s) URL.",
            "notification_forward_url",
        ));
    };
    let trimmed = text.trim();
    let rest_after_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"));
    if utf16_len(text) > 2048
        || rest_after_scheme
            .is_none_or(|rest| rest.split(['/', '?', '#']).next().unwrap_or("").is_empty())
    {
        return Err(V2Error::param(
            "notification_forward_url must be an http(s) URL.",
            "notification_forward_url",
        ));
    }
    Ok(Some(Some(trimmed.to_owned())))
}

fn stripe_connected(app: &AppCatalogRow) -> bool {
    app.credentials.get("stripe_connected") == Some(&Value::Bool(true))
}

// ---- Authenticate ---------------------------------------------------------------------------

async fn authenticate(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match authenticate_answer(&state, &project_id, &app_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn authenticate_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "iam:authorization:issue_token",
    )
    .await?;
    let app = fr_db::catalog_v2::app(&client, project_id, app_id)
        .await?
        .ok_or_else(|| v2::not_found("App"))?;
    let input = parse_authenticate(&read_json(body)?)?;
    // `crypto.randomUUID()` without the dashes is 32 hex characters after `frat_`.
    let raw = crate::apps::random_bytes()?;
    let token = format!("frat_{}", hex(&raw));
    let now = state.now();
    let expires_at = now + chrono::Duration::hours(1);
    fr_db::project_auth::issue_subscriber_token(
        &client,
        &app.project_id,
        &app.id,
        &input.app_user_id,
        &token,
        expires_at,
        now,
    )
    .await?;
    Ok(json!({
        "object": "authentication",
        "access_token": token,
        "expires_at": expires_at.timestamp_millis(),
    }))
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[derive(Debug, Clone)]
struct AuthenticateInput {
    app_user_id: String,
}

fn parse_authenticate(body: &Value) -> Result<AuthenticateInput, V2Error> {
    let object = body
        .as_object()
        .ok_or_else(|| zod_issue("", format!("Expected object, received {}", zod_type(body))))?;
    let app_user_id = match object.get("app_user_id") {
        None => return Err(zod_issue("app_user_id", "Required")),
        Some(Value::String(text)) => text,
        Some(other) => {
            return Err(zod_issue(
                "app_user_id",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    let length = utf16_len(app_user_id);
    if length < 1 {
        return Err(zod_issue(
            "app_user_id",
            "String must contain at least 1 character(s)",
        ));
    }
    if length > 100 {
        return Err(zod_issue(
            "app_user_id",
            "String must contain at most 100 character(s)",
        ));
    }
    Ok(AuthenticateInput {
        app_user_id: app_user_id.clone(),
    })
}

// ---- Store settings -------------------------------------------------------------------------

const SAMPLE_APPS: [(&str, &str, &str); 5] = [
    ("ios", "iOS (SwiftUI)", "mobile/ios-swiftui"),
    (
        "android",
        "Android (Jetpack Compose)",
        "mobile/android-compose",
    ),
    ("flutter", "Flutter", "mobile/flutter"),
    (
        "react_native",
        "React Native (Expo)",
        "mobile/react-native-expo",
    ),
    ("web", "Web (purchases-js)", "web/purchases-js-vite"),
];

/// `samplePlatformsFor(type)`: which samples can buy with an app of this type.
fn sample_platforms_for(app_type: &str) -> Vec<&'static str> {
    match app_type {
        "test_store" => vec!["ios", "android", "flutter", "react_native", "web"],
        "app_store" => vec!["ios", "flutter", "react_native"],
        "play_store" => vec!["android", "flutter", "react_native"],
        "rc_billing" => vec!["web"],
        _ => Vec::new(),
    }
}

/// `PADDLE_EVENTS` (`stores/paddle/sync.ts`): what Apply in Paddle subscribes to.
pub(crate) const PADDLE_EVENTS: [&str; 17] = [
    "subscription.created",
    "subscription.activated",
    "subscription.trialing",
    "subscription.updated",
    "subscription.past_due",
    "subscription.paused",
    "subscription.resumed",
    "subscription.canceled",
    "subscription.imported",
    "transaction.completed",
    "transaction.paid",
    "transaction.past_due",
    "transaction.payment_failed",
    "transaction.billed",
    "transaction.updated",
    "adjustment.created",
    "adjustment.updated",
];

async fn store_settings(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match store_settings_answer(&state, &project_id, &app_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

fn s(credentials: &Value, key: &str) -> Option<String> {
    credentials
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

async fn store_settings_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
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
    let app = fr_db::catalog_v2::app(&client, project_id, app_id)
        .await?
        .ok_or_else(|| v2::not_found("App"))?;
    let cr = &app.credentials;
    let origin = crate::setup::api_origin(state, headers, uri);
    let store = crate::setup::notification_store_of(&app.app_type);
    let forward_url = fr_db::setup::notification_forward_url(&client, project_id, &app.id).await?;
    let last_forward = fr_db::setup::latest_forward(&client, &app.id).await?;
    let setup_app = fr_db::setup::apps(&client, project_id)
        .await?
        .into_iter()
        .find(|row| row.id == app.id)
        .ok_or_else(|| V2Error::internal("the app disappeared while reading its settings"))?;
    let newest = fr_db::setup::latest_notification(&client, &app.id).await?;
    let failed = fr_db::setup::latest_failed_notification(&client, &app.id).await?;
    let since_24h = state.now() - chrono::Duration::hours(24);
    let rejected_count = fr_db::setup::rejected_count_since(&client, &app.id, since_24h).await?;
    let last_rejected = if rejected_count > 0 {
        fr_db::setup::latest_rejected(&client, &app.id).await?
    } else {
        None
    };
    let health = crate::setup::notification_health(
        &setup_app,
        newest.as_ref(),
        failed.as_ref(),
        rejected_count,
        last_rejected,
    );
    let mut out = Map::new();
    out.insert("object".to_owned(), json!("app_store_settings"));
    out.insert("app_id".to_owned(), json!(app.id));
    out.insert("type".to_owned(), json!(app.app_type));
    out.insert("api_origin".to_owned(), json!(origin));
    out.insert(
        "notification_url".to_owned(),
        match store {
            Some(store) => json!(format!("{origin}/v1/notifications/{store}/{}", app.id)),
            None => Value::Null,
        },
    );
    out.insert("notification_forward_url".to_owned(), json!(forward_url));
    out.insert(
        "sample_apps".to_owned(),
        Value::Array(
            sample_platforms_for(&app.app_type)
                .into_iter()
                .map(|platform| {
                    let (_, name, example) = SAMPLE_APPS
                        .iter()
                        .find(|(key, _, _)| *key == platform)
                        .copied()
                        .unwrap_or((platform, "", ""));
                    json!({ "platform": platform, "name": name, "example": example })
                })
                .collect(),
        ),
    );
    let notification_status = health
        .get("notification_status")
        .cloned()
        .unwrap_or(Value::Null);
    let last_notification_error = if notification_status == json!("failing") {
        health
            .get("last_notification_error")
            .and_then(|error| error.get("message"))
            .cloned()
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    for (key, value) in health {
        if key == "last_notification_error" {
            continue;
        }
        out.insert(key, value);
    }
    out.insert(
        "last_notification_error".to_owned(),
        last_notification_error,
    );
    out.insert(
        "last_forward".to_owned(),
        match last_forward {
            Some(forward) => json!({
                "status": forward.status,
                "at": forward.received_at.timestamp_millis(),
            }),
            None => Value::Null,
        },
    );
    out.insert(
        "track_new_purchases".to_owned(),
        json!(cr.get("track_new_purchases") == Some(&Value::Bool(true))),
    );
    out.insert(
        "allow_unsigned_receipts".to_owned(),
        json!(cr.get("allow_unsigned_receipts") == Some(&Value::Bool(true))),
    );
    let google_client_email = google_key_configured(&app)
        .then(|| {
            [
                secret_hint_of(&app, "play_service_account_credentials_json"),
                secret_hint_of(&app, "service_account"),
            ]
            .into_iter()
            .flatten()
            .find(|hint| hint != "set")
        })
        .flatten();
    let credentials = json!({
        "subscription_key": {
            "configured": apple_key_configured(&app),
            "key_id": s(cr, "subscription_key_id"),
            "issuer_id": s(cr, "subscription_key_issuer"),
        },
        "app_store_connect_api_key": {
            "configured": store_secret_set(&app, "app_store_connect_api_key"),
            "key_id": s(cr, "app_store_connect_api_key_id"),
            "issuer_id": s(cr, "app_store_connect_api_key_issuer"),
            "vendor_number": s(cr, "app_store_connect_vendor_number"),
        },
        "shared_secret": { "configured": (app.app_type == "app_store" || app.app_type == "mac_app_store") && store_secret_set(&app, "shared_secret") },
        "play_service_account": { "configured": google_key_configured(&app), "client_email": google_client_email },
        "xcode_certificate": { "configured": s(cr, "xcode_certificate").is_some() },
        "amazon_shared_secret": { "configured": store_secret_set(&app, "shared_secret") },
        "stripe_secret_key": stripe_key_hint(&app),
        "stripe_webhook_secret": { "configured": store_secret_set(&app, "stripe_webhook_secret") },
        "paddle_api_key": paddle_key_hint(&app),
        "paddle_webhook_secret": { "configured": store_secret_set(&app, "paddle_webhook_secret") },
        "roku_api_key": { "configured": store_secret_set(&app, "roku_api_key") },
        "galaxy_service_account": { "configured": galaxy_key_configured(&app), "service_account_id": s(cr, "galaxy_service_account_id") },
        "galaxy_iap_public_key": { "configured": s(cr, "galaxy_iap_public_key").is_some() },
    });
    out.insert("credentials".to_owned(), credentials);
    out.insert(
        "sns_topic_arn".to_owned(),
        if app.app_type == "amazon" {
            json!(s(cr, "sns_topic_arn").or_else(|| s(cr, "sns_topic_arn_auto")))
        } else {
            Value::Null
        },
    );
    out.insert(
        "stripe".to_owned(),
        if app.app_type == "stripe" {
            json!({
                "stripe_account_id": s(cr, "stripe_account_id"),
                "app_user_id_source": s(cr, "app_user_id_source").unwrap_or_else(|| "metadata".to_owned()),
                "app_user_id_metadata_key": s(cr, "app_user_id_metadata_key").unwrap_or_else(|| "app_user_id".to_owned()),
                "register_on": if cr.get("register_on") == Some(&json!("invoice_created")) { "invoice_created" } else { "invoice_paid" },
                "configured": stripe_key_configured(&app),
                "connection": if stripe_connected(&app) {
                    json!("stripe_connect")
                } else if store_secret_set(&app, "stripe_secret_key") {
                    json!("restricted_key")
                } else {
                    Value::Null
                },
                "connected_account": if stripe_connected(&app) { secret_hint_of(&app, "stripe_connect_account_id") } else { None },
                "mode": stripe_mode(&app),
            })
        } else {
            Value::Null
        },
    );
    out.insert(
        "small_business_program".to_owned(),
        if app.app_type == "app_store"
            || app.app_type == "mac_app_store"
            || app.app_type == "amazon"
        {
            program_of(&client, &app).await?
        } else {
            Value::Null
        },
    );
    out.insert(
        "paddle".to_owned(),
        if app.app_type == "paddle" {
            json!({
                "environment": if paddle_is_sandbox(&app) { "sandbox" } else { "live" },
                "paddle_is_sandbox": cr.get("paddle_is_sandbox") == Some(&Value::Bool(true)),
                "app_user_id_source": if cr.get("app_user_id_source") == Some(&json!("anonymous")) { "anonymous" } else { "custom_data" },
                "app_user_id_custom_data_key": s(cr, "app_user_id_custom_data_key").unwrap_or_else(|| "app_user_id".to_owned()),
                "notification_setting_id": s(cr, "paddle_notification_setting_id"),
                "events": PADDLE_EVENTS,
                "configured": store_secret_set(&app, "paddle_api_key"),
            })
        } else {
            Value::Null
        },
    );
    out.insert(
        "roku".to_owned(),
        if app.app_type == "roku" {
            json!({
                "roku_channel_id": s(cr, "roku_channel_id"),
                "roku_channel_name": s(cr, "roku_channel_name"),
                "configured": store_secret_set(&app, "roku_api_key"),
            })
        } else {
            Value::Null
        },
    );
    out.insert(
        "galaxy".to_owned(),
        if app.app_type == "galaxy" {
            json!({
                "package_name": app.bundle_id,
                "service_account_id": s(cr, "galaxy_service_account_id"),
                "configured": galaxy_key_configured(&app),
                "iap_public_key_configured": s(cr, "galaxy_iap_public_key").is_some(),
            })
        } else {
            Value::Null
        },
    );
    Ok(Value::Object(out))
}

fn store_secret_set(app: &AppCatalogRow, field: &str) -> bool {
    crate::setup::store_secret_set(&app.credentials, &app.secret_hints, field)
}

fn secret_hint_of(app: &AppCatalogRow, field: &str) -> Option<String> {
    if let Some(hint) = app.secret_hints.get(field).and_then(Value::as_str)
        && !hint.is_empty()
    {
        return Some(hint.to_owned());
    }
    crate::setup::secret_text(app.credentials.get(field))
        .map(|value| fr_secrets::store_secret_hint(field, &value))
}

fn apple_key_configured(app: &AppCatalogRow) -> bool {
    let cr = &app.credentials;
    (store_secret_set(app, "subscription_private_key") || store_secret_set(app, "private_key"))
        && (s(cr, "subscription_key_id").is_some() || s(cr, "key_id").is_some())
        && (s(cr, "subscription_key_issuer").is_some() || s(cr, "issuer_id").is_some())
}

fn google_key_configured(app: &AppCatalogRow) -> bool {
    store_secret_set(app, "play_service_account_credentials_json")
        || store_secret_set(app, "service_account")
        || s(&app.credentials, "service_account").is_some()
}

fn galaxy_key_configured(app: &AppCatalogRow) -> bool {
    store_secret_set(app, "galaxy_service_account_private_key")
        && s(&app.credentials, "galaxy_service_account_id").is_some()
}

fn stripe_key_configured(app: &AppCatalogRow) -> bool {
    store_secret_set(app, "stripe_secret_key") || stripe_connected(app)
}

fn stripe_key_hint(app: &AppCatalogRow) -> Value {
    let hint = secret_hint_of(app, "stripe_secret_key");
    let hint = fr_secrets::stripe_key_hint_of(hint.as_deref());
    json!({
        "configured": hint.configured,
        "mode": hint.mode.map(|mode| match mode {
            fr_secrets::StripeMode::Test => "test",
            fr_secrets::StripeMode::Live => "live",
        }),
        "kind": hint.kind.map(|kind| match kind {
            fr_secrets::StripeKeyKind::Restricted => "restricted",
            fr_secrets::StripeKeyKind::Secret => "secret",
            fr_secrets::StripeKeyKind::Other => "other",
        }),
        "last4": hint.last4,
    })
}

fn paddle_key_hint(app: &AppCatalogRow) -> Value {
    let hint = fr_secrets::paddle_key_hint_of(secret_hint_of(app, "paddle_api_key").as_deref());
    json!({
        "configured": hint.configured,
        "environment": hint.environment.map(|environment| match environment {
            fr_secrets::PaddleEnvironment::Sandbox => "sandbox",
            fr_secrets::PaddleEnvironment::Live => "live",
        }),
        "last4": hint.last4,
    })
}

fn stripe_mode(app: &AppCatalogRow) -> Option<&'static str> {
    if stripe_connected(app) {
        return Some(
            if app.credentials.get("stripe_connect_mode") == Some(&json!("test")) {
                "test"
            } else {
                "live"
            },
        );
    }
    fr_secrets::stripe_key_hint_of(secret_hint_of(app, "stripe_secret_key").as_deref())
        .mode
        .map(|mode| match mode {
            fr_secrets::StripeMode::Test => "test",
            fr_secrets::StripeMode::Live => "live",
        })
}

fn paddle_is_sandbox(app: &AppCatalogRow) -> bool {
    let hint = app
        .secret_hints
        .get("paddle_api_key")
        .and_then(Value::as_str)
        .unwrap_or("");
    if hint.starts_with("pdl_sdbx_") {
        return true;
    }
    if hint.starts_with("pdl_live_") {
        return false;
    }
    app.credentials.get("paddle_is_sandbox") == Some(&Value::Bool(true))
}

/// `programOf`: the saved commission program of this app and the dates on its sibling apps.
async fn program_of(client: &fr_db::Client, app: &AppCatalogRow) -> Result<Value, V2Error> {
    let field = if app.app_type == "amazon" {
        "small_business_accelerator"
    } else {
        "small_business_program"
    };
    let read = |credentials: &Value| {
        let value = credentials.get(field);
        let periods = value
            .and_then(|value| value.get("periods"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let enrolled = value.is_some_and(|value| {
            value.get("enrolled") != Some(&Value::Bool(false)) && !periods.is_empty()
        });
        json!({ "enrolled": enrolled, "periods": periods })
    };
    let mut this = read(&app.credentials);
    let siblings: Vec<Value> = fr_db::catalog_v2::apps(client, &app.project_id)
        .await?
        .into_iter()
        .filter(|sibling| {
            sibling.id != app.id
                && if app.app_type == "amazon" {
                    sibling.app_type == "amazon"
                } else {
                    sibling.app_type == "app_store" || sibling.app_type == "mac_app_store"
                }
        })
        .filter_map(|sibling| {
            let read = read(&sibling.credentials);
            read["periods"]
                .as_array()
                .is_some_and(|periods| !periods.is_empty())
                .then(|| {
                    json!({
                        "app_id": sibling.id,
                        "name": sibling.name,
                        "enrolled": read["enrolled"],
                        "periods": read["periods"],
                    })
                })
        })
        .collect();
    this["program"] = json!(if app.app_type == "amazon" {
        "amazon_small_business_accelerator"
    } else {
        "app_store_small_business_program"
    });
    this["rate"] = json!(if app.app_type == "amazon" { 0.2 } else { 0.15 });
    this["standard_rate"] = json!(0.3);
    this["other_apps"] = Value::Array(siblings);
    Ok(this)
}

// ---- `AppUpdate` ----------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct AppUpdateInput {
    name: Option<String>,
    details: BTreeMap<String, Option<Map<String, Value>>>,
}

fn parse_app_update(body: &Value) -> Result<AppUpdateInput, V2Error> {
    let object = body
        .as_object()
        .ok_or_else(|| zod_issue("", format!("Expected object, received {}", zod_type(body))))?;
    let name = match object.get("name") {
        None => None,
        Some(Value::String(text)) => {
            let trimmed = crate::webhooks_write::js_trim(text);
            let length = utf16_len(&trimmed);
            if length < 1 {
                return Err(zod_issue(
                    "name",
                    "String must contain at least 1 character(s)",
                ));
            }
            if length > 255 {
                return Err(zod_issue(
                    "name",
                    "String must contain at most 255 character(s)",
                ));
            }
            Some(trimmed)
        }
        Some(other) => {
            return Err(zod_issue(
                "name",
                format!("Expected string, received {}", zod_type(other)),
            ));
        }
    };
    let mut details = BTreeMap::new();
    for member in crate::apps::DETAIL_MEMBERS {
        let Some(value) = object.get(member) else {
            continue;
        };
        match value {
            Value::Object(map) => {
                details.insert(member.to_owned(), Some(map.clone()));
            }
            other => {
                return Err(zod_issue(
                    member,
                    format!("Expected object, received {}", zod_type(other)),
                ));
            }
        }
    }
    Ok(AppUpdateInput { name, details })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn app(app_type: &str, credentials: Value, hints: Value) -> AppCatalogRow {
        AppCatalogRow {
            id: "app_1".to_owned(),
            project_id: "proj".to_owned(),
            name: "App".to_owned(),
            app_type: app_type.to_owned(),
            bundle_id: Some("com.example.app".to_owned()),
            public_key: "appl_x".to_owned(),
            credentials,
            secrets: None,
            secret_hints: hints,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn the_update_body_checks_name_and_store_objects() {
        let error = parse_app_update(&json!({"name": "  "})).unwrap_err();
        assert_eq!(
            error.message,
            "name: String must contain at least 1 character(s)"
        );
        let error = parse_app_update(&json!({"stripe": null})).unwrap_err();
        assert_eq!(error.message, "stripe: Expected object, received null");
        let input =
            parse_app_update(&json!({"name": " New ", "stripe": {"stripe_account_id": "acct_1"}}))
                .unwrap();
        assert_eq!(input.name.as_deref(), Some("New"));
        assert!(input.details["stripe"].is_some());
    }

    #[test]
    fn the_forward_url_distinguishes_absent_null_and_a_value() {
        let mut rest = Map::new();
        assert_eq!(forward_url_update(&mut rest).unwrap(), None);
        let mut rest = json!({"notification_forward_url": null})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(forward_url_update(&mut rest).unwrap(), Some(None));
        let mut rest = json!({"notification_forward_url": " https://example.com/x "})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(
            forward_url_update(&mut rest).unwrap(),
            Some(Some("https://example.com/x".to_owned()))
        );
        let mut rest = json!({"notification_forward_url": "ftp://example.com"})
            .as_object()
            .unwrap()
            .clone();
        assert!(forward_url_update(&mut rest).is_err());
    }

    #[test]
    fn authenticate_requires_one_to_one_hundred_characters() {
        let error = parse_authenticate(&json!({})).unwrap_err();
        assert_eq!(error.message, "app_user_id: Required");
        let error = parse_authenticate(&json!({"app_user_id": ""})).unwrap_err();
        assert_eq!(
            error.message,
            "app_user_id: String must contain at least 1 character(s)"
        );
        let long = "x".repeat(101);
        let error = parse_authenticate(&json!({"app_user_id": long})).unwrap_err();
        assert_eq!(
            error.message,
            "app_user_id: String must contain at most 100 character(s)"
        );
    }

    #[test]
    fn store_key_helpers_read_the_hints_and_the_plain_credentials() {
        let stripe = app("stripe", json!({"stripe_connected": true}), json!({}));
        assert!(stripe_key_configured(&stripe));
        let hint = stripe_key_hint(&app(
            "stripe",
            json!({}),
            json!({"stripe_secret_key": "rk_test_abcd"}),
        ));
        assert_eq!(
            hint,
            json!({"configured": true, "mode": "test", "kind": "restricted", "last4": "abcd"})
        );
        let paddle = paddle_key_hint(&app(
            "paddle",
            json!({}),
            json!({"paddle_api_key": "pdl_sdbx_apikey_1234"}),
        ));
        assert_eq!(
            paddle,
            json!({"configured": true, "environment": "sandbox", "last4": "1234"})
        );
        assert!(paddle_is_sandbox(&app(
            "paddle",
            json!({}),
            json!({"paddle_api_key": "pdl_sdbx_apikey_1234"}),
        )));
    }

    #[test]
    fn sample_apps_follow_the_store() {
        assert_eq!(sample_platforms_for("test_store").len(), 5);
        assert_eq!(
            sample_platforms_for("app_store"),
            vec!["ios", "flutter", "react_native"]
        );
        assert_eq!(sample_platforms_for("stripe"), Vec::<&str>::new());
    }
}
