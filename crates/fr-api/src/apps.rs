//! App setup writes the dashboard's Apps page uses: create an app, read its public SDK key and
//! delete it.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/apps.ts` (`AppCreate`, `splitDetails`, `checkStoreFields`,
//!   `forwardUrl`, `randomKey`, `KEY_PREFIX`, the insert and `DELETE`, `public_api_keys`);
//! - `packages/core/src/ids.ts` / `fr-core::ids` (`newId("app", 8)`);
//! - `apps/server/src/services/store-secrets.ts` (`storeSecretFields` and the secret-field split).
//!
//! Wire rules kept exactly:
//! - zod validates the body in shape order (`name`, `type`, then one member per store type); an
//!   invalid enum answers zod's `Invalid enum value. Expected '…' | …, received '…'`;
//! - the store's identifier field (`bundle_id` or `package_name`) must be a non-empty string and is
//!   required for the stores that have one; the other members are stored as credentials;
//! - `notification_forward_url` is a FullRevenue extension: absent keeps (null on create), null or
//!   `""` turns it off, anything else must be an http(s) URL of at most 2048 characters;
//! - `checkStoreFields` rejects a publishable Stripe key, a Paddle client-side token, a malformed
//!   SNS topic ARN, a bad Roku channel id and the other field checks, and normalizes the Small
//!   Business Program periods (sorted, non-overlapping, `enrolled` false without periods);
//! - the public key is the store's SDK prefix plus 32 hex characters, and only a Test Store app's
//!   key is `sandbox`; `GET …/public_api_keys` is a one-item list envelope.
//!
//! Known gap versus the TypeScript (recorded in the block report): `POST …/apps/{app_id}` (the
//! update surface: credentials merge, secret re-sealing, the Stripe Connect conflict) is not ported.
//! The sealing rules it uses are already ported and tested in [`crate::store_secrets`]; the create
//! below seals a body's secret fields into `apps.secrets` exactly like `POST …/apps`.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::catalog::app_json;
use crate::v2::{
    self, V2Error, authorize, database, list_of, read_json, utf16_len, zod_issue, zod_type,
};

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/apps", post(create_app))
        .route(
            "/v2/projects/{project_id}/apps/{app_id}",
            axum::routing::delete(delete_app),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/public_api_keys",
            get(public_api_keys),
        )
}

/// `APP_TYPES` (`apps.ts`), in the enum's order (zod's message lists them in it).
pub(crate) const APP_TYPES: [&str; 10] = [
    "amazon",
    "app_store",
    "mac_app_store",
    "play_store",
    "stripe",
    "rc_billing",
    "roku",
    "paddle",
    "test_store",
    "galaxy",
];

/// The store details members `AppCreate` accepts, in schema order (rc_billing, roku and paddle are
/// nullable; the others reject null like `optional()` does).
pub(crate) const DETAIL_MEMBERS: [&str; 9] = [
    "app_store",
    "mac_app_store",
    "play_store",
    "amazon",
    "stripe",
    "rc_billing",
    "roku",
    "paddle",
    "galaxy",
];

/// `KEY_PREFIX`: the public SDK key prefix the RevenueCat SDKs expect per store.
fn key_prefix(app_type: &str) -> &'static str {
    match app_type {
        "app_store" => "appl_",
        "mac_app_store" => "mac_",
        "play_store" => "goog_",
        "amazon" => "amzn_",
        "stripe" => "strp_",
        "rc_billing" => "rcb_",
        "roku" => "roku_",
        "paddle" => "pdl_",
        "test_store" => "test_",
        "galaxy" => "galx_",
        _ => "",
    }
}

/// `ID_FIELD`: the identifier field each store's details carry (stored in `apps.bundle_id`).
fn id_field(app_type: &str) -> Option<&'static str> {
    match app_type {
        "app_store" | "mac_app_store" => Some("bundle_id"),
        "play_store" | "amazon" | "galaxy" => Some("package_name"),
        _ => None,
    }
}

// ---- Handlers -------------------------------------------------------------------------------

async fn public_api_keys(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match public_api_keys_answer(&state, &project_id, &app_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn public_api_keys_answer(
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
    drop(client);
    Ok(list_of(uri, &[], vec![public_api_key_json(&app)], None))
}

/// One `public_api_key` (the app's own key; the id is derived so it is stable across reads).
fn public_api_key_json(app: &fr_db::catalog_v2::AppCatalogRow) -> Value {
    json!({
        "object": "public_api_key",
        "id": format!("pk_{}", app.id),
        "key": app.public_key,
        "environment": if app.app_type == "test_store" { "sandbox" } else { "production" },
        "app_id": app.id,
        "created_at": app.created_at.timestamp_millis(),
    })
}

async fn create_app(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match create_app_answer(&state, &project_id, &headers, &body).await {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn create_app_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<(StatusCode, Value), V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read_write",
    )
    .await?;
    let parsed = parse_app_create(&read_json(body)?)?;
    let (bundle_id, mut rest) = split_details(&parsed.app_type, parsed.details.as_ref())?;
    let forward_url = forward_url(&mut rest)?;
    check_store_fields(&parsed.app_type, &mut rest)?;

    // Store secrets (Apple .p8/shared secret, Play service account, Stripe/Paddle/Roku/Galaxy keys)
    // are sealed into `apps.secrets`, never stored in `credentials`; the hints are what the dashboard
    // may show. A create has nothing saved, so the save can never refuse an unopenable field here.
    let secret_update = crate::store_secrets::take_store_secrets(&parsed.app_type, &mut rest);
    let sealed = if fr_secrets::store_secret_fields(&parsed.app_type).is_empty() {
        // A Test Store, RevenueCat Billing or unknown type has no sealed field: the TypeScript does
        // not even resolve the key, so a bad key setting cannot fail this create.
        crate::store_secrets::SealedStoreSecrets {
            secrets: None,
            secret_hints: json!({}),
            credentials: Value::Object(rest.clone()),
        }
    } else {
        let key = state.store_secret_key().map_err(|error| {
            V2Error::internal(format!("the store secrets key is unusable: {error}"))
        })?;
        crate::store_secrets::seal_store_secrets(
            &parsed.app_type,
            &Value::Object(rest.clone()),
            None,
            &json!({}),
            &secret_update,
            key.as_ref(),
        )?
    };
    rest = sealed.credentials.as_object().cloned().unwrap_or_default();
    rest.retain(|_, value| !value.is_null());

    if let Some(field) = id_field(&parsed.app_type)
        && bundle_id.is_none()
    {
        return Err(V2Error::param(
            format!(
                "{}.{field} is required for {} apps.",
                parsed.app_type, parsed.app_type
            ),
            &format!("{}.{field}", parsed.app_type),
        ));
    }

    let now = v2::request_now(state);
    let id = fr_core::ids::new_id("app", 8, &random_bytes()?);
    let public_key = format!(
        "{}{}",
        key_prefix(&parsed.app_type),
        random_bytes()?
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let credentials = Value::Object(rest);
    fr_db::apps::insert(
        &client,
        &fr_db::apps::NewApp {
            id: &id,
            project_id,
            name: &parsed.name,
            app_type: &parsed.app_type,
            bundle_id: bundle_id.as_deref(),
            public_key: &public_key,
            credentials: &credentials,
            secrets: sealed.secrets.as_deref(),
            secret_hints: &sealed.secret_hints,
            notification_forward_url: forward_url.as_deref(),
            created_at: now,
        },
    )
    .await?;
    let row = fr_db::catalog_v2::app(&client, project_id, &id)
        .await?
        .ok_or_else(|| V2Error::internal("the app inserted a moment ago is gone"))?;
    drop(client);
    Ok((StatusCode::CREATED, app_json(&row)))
}

async fn delete_app(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match delete_app_answer(&state, &project_id, &app_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn delete_app_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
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
    let app = fr_db::catalog_v2::app(&client, project_id, app_id)
        .await?
        .ok_or_else(|| v2::not_found("App"))?;
    fr_db::apps::delete(&client, project_id, &app.id).await?;
    let now = v2::request_now(state);
    drop(client);
    Ok(json!({
        "object": "app",
        "id": app.id,
        "deleted_at": now.timestamp_millis(),
    }))
}

// ---- `AppCreate` ----------------------------------------------------------------------------

/// `AppCreate` after zod: the trimmed name, the store type and its details object.
#[derive(Debug)]
pub(crate) struct AppCreate {
    pub(crate) name: String,
    pub(crate) app_type: String,
    pub(crate) details: Option<Map<String, Value>>,
}

/// `body(c, AppCreate)` with zod's issue order and messages.
pub(crate) fn parse_app_create(body: &Value) -> Result<AppCreate, V2Error> {
    let Some(object) = body.as_object() else {
        return Err(zod_issue(
            "",
            format!("Expected object, received {}", zod_type(body)),
        ));
    };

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
    if name_len > 255 {
        return Err(zod_issue(
            "name",
            "String must contain at most 255 character(s)",
        ));
    }

    let app_type = match object.get("type") {
        None => return Err(zod_issue("type", "Required")),
        Some(Value::String(text)) => {
            if !APP_TYPES.contains(&text.as_str()) {
                let expected = APP_TYPES
                    .iter()
                    .map(|value| format!("'{value}'"))
                    .collect::<Vec<_>>()
                    .join(" | ");
                return Err(zod_issue(
                    "type",
                    format!(
                        "Invalid enum value. Expected {expected}, received '{}'",
                        text
                    ),
                ));
            }
            text.clone()
        }
        Some(other) => {
            let expected = APP_TYPES
                .iter()
                .map(|value| format!("'{value}'"))
                .collect::<Vec<_>>()
                .join(" | ");
            return Err(zod_issue(
                "type",
                format!("Expected {expected}, received {}", zod_type(other)),
            ));
        }
    };

    let mut details = None;
    for member in DETAIL_MEMBERS {
        let Some(value) = object.get(member) else {
            continue;
        };
        if value.is_null() && matches!(member, "rc_billing" | "roku" | "paddle") {
            continue;
        }
        let Value::Object(map) = value else {
            return Err(zod_issue(
                member,
                format!("Expected object, received {}", zod_type(value)),
            ));
        };
        if member == app_type {
            details = Some(map.clone());
        }
    }

    Ok(AppCreate {
        name,
        app_type,
        details,
    })
}

/// `splitDetails`: the identifier field out, every other member into `credentials`.
pub(crate) fn split_details(
    app_type: &str,
    details: Option<&Map<String, Value>>,
) -> Result<(Option<String>, Map<String, Value>), V2Error> {
    let mut rest = Map::new();
    let mut id = None;
    for (key, value) in details.into_iter().flatten() {
        if id_field(app_type) == Some(key.as_str()) {
            let Value::String(text) = value else {
                return Err(V2Error::param(
                    format!("{app_type}.{key} must be a non-empty string."),
                    &format!("{app_type}.{key}"),
                ));
            };
            if text.is_empty() {
                return Err(V2Error::param(
                    format!("{app_type}.{key} must be a non-empty string."),
                    &format!("{app_type}.{key}"),
                ));
            }
            id = Some(text.clone());
            continue;
        }
        rest.insert(key.clone(), value.clone());
    }
    Ok((id, rest))
}

/// `forwardUrl`: absent is unchanged (null on create), null or `""` is off, else an http(s) URL.
fn forward_url(rest: &mut Map<String, Value>) -> Result<Option<String>, V2Error> {
    let Some(value) = rest.remove("notification_forward_url") else {
        return Ok(None);
    };
    if value.is_null() || matches!(&value, Value::String(text) if text.is_empty()) {
        return Ok(None);
    }
    let Value::String(text) = &value else {
        return Err(V2Error::param(
            "notification_forward_url must be an http(s) URL.",
            "notification_forward_url",
        ));
    };
    if utf16_len(text) > 2048 || !is_http_url(text) {
        return Err(V2Error::param(
            "notification_forward_url must be an http(s) URL.",
            "notification_forward_url",
        ));
    }
    Ok(Some(text.trim().to_owned()))
}

/// `/^https?:\/\/[^\s/]+/i`: a scheme, then a host with at least one non-space, non-slash char.
fn is_http_url(value: &str) -> bool {
    let trimmed = value.trim();
    let rest = if trimmed
        .get(..8)
        .is_some_and(|head| head.eq_ignore_ascii_case("https://"))
    {
        &trimmed[8..]
    } else if trimmed
        .get(..7)
        .is_some_and(|head| head.eq_ignore_ascii_case("http://"))
    {
        &trimmed[7..]
    } else {
        return false;
    };
    rest.chars()
        .next()
        .is_some_and(|first| !first.is_whitespace() && first != '/')
}

// ---- `checkStoreFields` ---------------------------------------------------------------------

/// The `bad(field, msg)` helper: `<type>.<field> <message>` with that path as the parameter.
fn bad(app_type: &str, field: &str, message: &str) -> V2Error {
    V2Error::param(
        format!("{app_type}.{field} {message}"),
        &format!("{app_type}.{field}"),
    )
}

/// `val(k)`: undefined and null read as null.
fn val<'a>(rest: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    rest.get(key).filter(|value| !value.is_null())
}

/// `text(k, max)`: the trimmed non-empty string, or the field's error. `None` when absent or null.
fn text(
    app_type: &str,
    rest: &Map<String, Value>,
    key: &str,
    max: usize,
) -> Result<Option<String>, V2Error> {
    let Some(value) = val(rest, key) else {
        return Ok(None);
    };
    let Value::String(text) = value else {
        return Err(bad(app_type, key, "must be a non-empty string."));
    };
    let trimmed = text.trim();
    if trimmed.is_empty() || utf16_len(text) > max {
        return Err(bad(app_type, key, "must be a non-empty string."));
    }
    Ok(Some(trimmed.to_owned()))
}

/// `bool(k)`: true or false, or the field's error. `None` when absent or null.
fn boolean(app_type: &str, rest: &Map<String, Value>, key: &str) -> Result<(), V2Error> {
    if let Some(value) = val(rest, key)
        && !value.is_boolean()
    {
        return Err(bad(app_type, key, "must be true or false."));
    }
    Ok(())
}

/// `checkStoreFields`: identifier and credential fields checked before they are stored, and the
/// Small Business Program dates normalized.
pub(crate) fn check_store_fields(
    app_type: &str,
    rest: &mut Map<String, Value>,
) -> Result<(), V2Error> {
    if app_type == "amazon" {
        text(app_type, rest, "shared_secret", 500)?;
        if let Some(arn) = text(app_type, rest, "sns_topic_arn", 256)?
            && !is_sns_topic_arn(&arn)
        {
            return Err(bad(
                app_type,
                "sns_topic_arn",
                "must be an SNS topic ARN such as arn:aws:sns:us-east-1:123456789012:topic.",
            ));
        }
        boolean(app_type, rest, "track_new_purchases")?;
    }
    if app_type == "stripe" {
        // Set only by "Connect with Stripe" (services/stripe-connect.ts).
        for key in [
            "stripe_connect_account_id",
            "stripe_connect_mode",
            "stripe_connected",
        ] {
            if rest.contains_key(key) {
                return Err(bad(
                    app_type,
                    key,
                    "is set by Connect with Stripe, not through the API.",
                ));
            }
        }
        if let Some(key) = text(app_type, rest, "stripe_secret_key", 500)? {
            if key.starts_with("pk_") {
                return Err(bad(
                    app_type,
                    "stripe_secret_key",
                    "is a publishable key (pk_…). Use a restricted key (rk_…) or a secret key (sk_…).",
                ));
            }
            if !is_stripe_key(&key) {
                return Err(bad(
                    app_type,
                    "stripe_secret_key",
                    "must be a Stripe restricted key (rk_live_… or rk_test_…) or secret key (sk_…).",
                ));
            }
        }
        if let Some(secret) = text(app_type, rest, "stripe_webhook_secret", 500)?
            && !is_prefixed_body(&secret, "whsec_", |c| {
                c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')
            })
        {
            return Err(bad(
                app_type,
                "stripe_webhook_secret",
                "must be the endpoint's signing secret (whsec_…).",
            ));
        }
        if let Some(account) = text(app_type, rest, "stripe_account_id", 100)?
            && !is_prefixed_body(&account, "acct_", |c| c.is_ascii_alphanumeric())
        {
            return Err(bad(
                app_type,
                "stripe_account_id",
                "must be a Stripe account id (acct_…).",
            ));
        }
        if let Some(source) = val(rest, "app_user_id_source")
            && !matches!(
                source.as_str(),
                Some("metadata" | "customer_id" | "anonymous")
            )
        {
            return Err(bad(
                app_type,
                "app_user_id_source",
                "must be metadata, customer_id or anonymous.",
            ));
        }
        if let Some(key) = text(app_type, rest, "app_user_id_metadata_key", 40)?
            && !is_word_dot_dash(&key)
        {
            return Err(bad(
                app_type,
                "app_user_id_metadata_key",
                "must be a Stripe metadata key (letters, digits, _ . -; at most 40).",
            ));
        }
        if let Some(register_on) = val(rest, "register_on")
            && !matches!(
                register_on.as_str(),
                Some("invoice_paid" | "invoice_created")
            )
        {
            return Err(bad(
                app_type,
                "register_on",
                "must be invoice_paid or invoice_created.",
            ));
        }
        boolean(app_type, rest, "track_new_purchases")?;
    }

    // Store commission programs: App Store Small Business Program and Amazon Small Business
    // Accelerator, as RevenueCat's entry and exit dates.
    let program = match app_type {
        "app_store" | "mac_app_store" => Some("small_business_program"),
        "amazon" => Some("small_business_accelerator"),
        _ => None,
    };
    if let Some(field) = program {
        check_program(app_type, rest, field)?;
    }

    if app_type == "paddle" {
        if let Some(key) = text(app_type, rest, "paddle_api_key", 200)? {
            if is_paddle_client_token(&key) {
                return Err(bad(
                    app_type,
                    "paddle_api_key",
                    "is a client-side token (live_… or test_…). Use a server-side API key \
                     (pdl_live_apikey_… or pdl_sdbx_apikey_…) from Paddle → Developer tools → \
                     Authentication.",
                ));
            }
            if !is_paddle_key(&key) {
                return Err(bad(
                    app_type,
                    "paddle_api_key",
                    "must be a Paddle API key (pdl_live_apikey_… or pdl_sdbx_apikey_…, 69 characters).",
                ));
            }
        }
        if let Some(secret) = text(app_type, rest, "paddle_webhook_secret", 200)?
            && !is_prefixed_body(&secret, "pdl_ntfset_", |c| {
                c.is_ascii_alphanumeric() || c == '_'
            })
        {
            return Err(bad(
                app_type,
                "paddle_webhook_secret",
                "must be the notification destination's secret key (pdl_ntfset_…).",
            ));
        }
        if let Some(setting) = text(app_type, rest, "paddle_notification_setting_id", 100)?
            && !is_prefixed_body(&setting, "ntfset_", |c| {
                c.is_ascii_lowercase() || c.is_ascii_digit()
            })
        {
            return Err(bad(
                app_type,
                "paddle_notification_setting_id",
                "must be a Paddle notification setting id (ntfset_…).",
            ));
        }
        boolean(app_type, rest, "paddle_is_sandbox")?;
        if let Some(source) = val(rest, "app_user_id_source")
            && !matches!(source.as_str(), Some("custom_data" | "anonymous"))
        {
            return Err(bad(
                app_type,
                "app_user_id_source",
                "must be custom_data or anonymous.",
            ));
        }
        if let Some(key) = text(app_type, rest, "app_user_id_custom_data_key", 40)?
            && !is_word_dot_dash(&key)
        {
            return Err(bad(
                app_type,
                "app_user_id_custom_data_key",
                "must be a custom_data key (letters, digits, _ . -; at most 40).",
            ));
        }
        boolean(app_type, rest, "track_new_purchases")?;
    }
    if app_type == "roku" {
        if let Some(Value::Number(number)) = rest.get("roku_channel_id") {
            let text = number.to_string();
            rest.insert("roku_channel_id".to_owned(), Value::String(text));
        }
        if let Some(key) = text(app_type, rest, "roku_api_key", 100)? {
            let ok =
                (20..=64).contains(&key.len()) && key.chars().all(|c| c.is_ascii_alphanumeric());
            if !ok {
                return Err(bad(
                    app_type,
                    "roku_api_key",
                    "must be the Roku Pay web services API key (letters and digits, from the Roku \
                     developer dashboard).",
                ));
            }
        }
        if let Some(channel) = text(app_type, rest, "roku_channel_id", 20)? {
            let len = channel.len();
            if !(1..=20).contains(&len)
                || !channel
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(bad(
                    app_type,
                    "roku_channel_id",
                    "must be the channel id shown on the Roku channel page.",
                ));
            }
        }
        text(app_type, rest, "roku_channel_name", 30)?;
        boolean(app_type, rest, "track_new_purchases")?;
    }
    if app_type == "galaxy" {
        if let Some(id) = text(app_type, rest, "galaxy_service_account_id", 100)? {
            let len = id.chars().count();
            if !(4..=100).contains(&len)
                || !id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '@' | ':' | '-'))
            {
                return Err(bad(
                    app_type,
                    "galaxy_service_account_id",
                    "must be the service account id shown in Seller Portal → Assistance → API Service.",
                ));
            }
        }
        if let Some(key) = text(app_type, rest, "galaxy_service_account_private_key", 10_000)?
            && !key.contains("PRIVATE KEY-----")
            && !is_base64_blob(&key, 100)
        {
            return Err(bad(
                app_type,
                "galaxy_service_account_private_key",
                "must be the service account's private key file (-----BEGIN PRIVATE KEY-----).",
            ));
        }
        if let Some(key) = text(app_type, rest, "galaxy_iap_public_key", 5_000)?
            && !key.contains("PUBLIC KEY-----")
            && !is_base64_blob(&key, 100)
        {
            return Err(bad(
                app_type,
                "galaxy_iap_public_key",
                "must be the IAP public key from Seller Portal (an RSA public key).",
            ));
        }
        boolean(app_type, rest, "track_new_purchases")?;
    }

    Ok(())
}

/// `checkStoreFields`' Small Business Program block: object with `enrolled` and at most ten
/// ordered, non-overlapping `{entry_date, exit_date}` periods; `enrolled` ends up true only with
/// periods and without an explicit `false`.
fn check_program(
    app_type: &str,
    rest: &mut Map<String, Value>,
    field: &str,
) -> Result<(), V2Error> {
    let Some(value) = rest.get(field) else {
        return Ok(());
    };
    if value.is_null() {
        return Ok(());
    }
    let Value::Object(program) = value else {
        return Err(bad(
            app_type,
            field,
            "must be an object { enrolled, periods }.",
        ));
    };
    if let Some(enrolled) = program.get("enrolled")
        && !enrolled.is_boolean()
    {
        return Err(bad(
            app_type,
            &format!("{field}.enrolled"),
            "must be true or false.",
        ));
    }
    let periods = match program.get("periods") {
        None => Vec::new(),
        Some(Value::Array(periods)) => periods.clone(),
        Some(_) => {
            return Err(bad(
                app_type,
                &format!("{field}.periods"),
                "must be a list of at most 10 { entry_date, exit_date } periods.",
            ));
        }
    };
    if periods.len() > 10 {
        return Err(bad(
            app_type,
            &format!("{field}.periods"),
            "must be a list of at most 10 { entry_date, exit_date } periods.",
        ));
    }
    let mut parsed: Vec<(String, Option<String>)> = Vec::with_capacity(periods.len());
    for (index, period) in periods.iter().enumerate() {
        let Value::Object(period) = period else {
            return Err(bad(
                app_type,
                &format!("{field}.periods[{index}]"),
                "must be { entry_date, exit_date }.",
            ));
        };
        let entry = match period.get("entry_date") {
            Some(Value::String(entry)) if is_day(entry) => entry.clone(),
            _ => {
                return Err(bad(
                    app_type,
                    &format!("{field}.periods[{index}].entry_date"),
                    "is required: a date such as 2024-01-01 (needed for an exit date too).",
                ));
            }
        };
        let exit = match period.get("exit_date") {
            None | Some(Value::Null) => None,
            Some(Value::String(exit)) if is_day(exit) => Some(exit.clone()),
            Some(_) => {
                return Err(bad(
                    app_type,
                    &format!("{field}.periods[{index}].exit_date"),
                    "must be a date such as 2025-06-30, or null while still enrolled.",
                ));
            }
        };
        if let Some(exit) = &exit
            && exit.as_str() <= entry.as_str()
        {
            return Err(bad(
                app_type,
                &format!("{field}.periods[{index}].exit_date"),
                "must be after the entry date.",
            ));
        }
        parsed.push((entry, exit));
    }
    parsed.sort_by(|a, b| a.0.cmp(&b.0));
    for index in 1..parsed.len() {
        let previous = &parsed[index - 1];
        if previous.1.is_none() || previous.1.as_deref() > Some(parsed[index].0.as_str()) {
            return Err(bad(
                app_type,
                &format!("{field}.periods"),
                "must not overlap: each period must end before the next one starts.",
            ));
        }
    }
    let enrolled = program.get("enrolled") != Some(&Value::Bool(false)) && !parsed.is_empty();
    rest.insert(
        field.to_owned(),
        json!({
            "enrolled": enrolled,
            "periods": parsed
                .iter()
                .map(|(entry, exit)| json!({ "entry_date": entry, "exit_date": exit }))
                .collect::<Vec<_>>(),
        }),
    );
    Ok(())
}

// ---- Field formats --------------------------------------------------------------------------

/// `\w`: ASCII letters, digits and underscore (`\w` in a JavaScript regex without the `u` flag).
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `/^[\w.-]+$/`.
fn is_word_dot_dash(value: &str) -> bool {
    !value.is_empty() && value.chars().all(|c| is_word(c) || c == '.' || c == '-')
}

/// `<prefix>` then at least one character accepted by `allowed`.
fn is_prefixed_body(value: &str, prefix: &str, allowed: impl Fn(char) -> bool) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(allowed))
}

/// `/^(rk|sk)_(live|test)_[A-Za-z0-9]+$/`.
fn is_stripe_key(value: &str) -> bool {
    let rest = value
        .strip_prefix("rk_")
        .or_else(|| value.strip_prefix("sk_"));
    let Some(rest) = rest else {
        return false;
    };
    let rest = rest
        .strip_prefix("live_")
        .or_else(|| rest.strip_prefix("test_"));
    rest.is_some_and(|body| !body.is_empty() && body.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// `PADDLE_KEY_RE`: `pdl_(live|sdbx)_apikey_<26 lower alnum>_<22 alnum>_<3 alnum>`, or 50 lowercase
/// alphanumerics.
fn is_paddle_key(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("pdl_") else {
        return value.len() == 50
            && value
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    };
    let rest = rest
        .strip_prefix("live_")
        .or_else(|| rest.strip_prefix("sdbx_"));
    let Some(rest) = rest.and_then(|rest| rest.strip_prefix("apikey_")) else {
        return false;
    };
    let parts: Vec<&str> = rest.split('_').collect();
    parts.len() == 3
        && parts[0].len() == 26
        && parts[0]
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && parts[1].len() == 22
        && parts[1].chars().all(|c| c.is_ascii_alphanumeric())
        && parts[2].len() == 3
        && parts[2].chars().all(|c| c.is_ascii_alphanumeric())
}

/// `/^(live|test)_[a-z0-9]+$/`: Paddle's client-side token, never a server-side key.
fn is_paddle_client_token(value: &str) -> bool {
    let rest = value
        .strip_prefix("live_")
        .or_else(|| value.strip_prefix("test_"));
    rest.is_some_and(|body| {
        !body.is_empty()
            && body
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    })
}

/// `^arn:aws(-cn|-us-gov)?:sns:[a-z0-9-]+:\d{12}:[\w.-]+$`.
fn is_sns_topic_arn(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("arn:aws") else {
        return false;
    };
    let rest = rest
        .strip_prefix("-cn")
        .or_else(|| rest.strip_prefix("-us-gov"))
        .unwrap_or(rest);
    let Some(rest) = rest.strip_prefix(":sns:") else {
        return false;
    };
    let mut parts = rest.splitn(3, ':');
    let region = parts.next().unwrap_or_default();
    let account = parts.next().unwrap_or_default();
    let topic = parts.next().unwrap_or_default();
    !region.is_empty()
        && region
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && account.len() == 12
        && account.chars().all(|c| c.is_ascii_digit())
        && is_word_dot_dash(topic)
}

/// `^[A-Za-z0-9+/=\s]{100,}$`: an unarmored base64 key body.
fn is_base64_blob(value: &str, min: usize) -> bool {
    value.chars().count() >= min
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=') || c.is_whitespace())
}

/// `^\d{4}-\d{2}-\d{2}$` and `!Number.isNaN(Date.parse(value))`. V8's ISO parser accepts month
/// 1..12 and day 1..31 whatever the month (`2024-02-30` rolls to March 1), so this does too.
fn is_day(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
    {
        return false;
    }
    let month: u32 = value[5..7].parse().unwrap_or(0);
    let day: u32 = value[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

/// 32 bytes from the platform CSPRNG (`crypto.getRandomValues` in the TypeScript).
pub(crate) fn random_bytes() -> Result<[u8; 32], V2Error> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes)
        .map_err(|error| V2Error::internal(format!("no randomness: {error}")))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(body: Value) -> (StatusCode, String, Option<String>) {
        let error = parse_app_create(&body).expect_err("invalid body");
        (error.status, error.message, error.param)
    }

    #[test]
    fn create_body_matches_zod() {
        assert_eq!(issue(json!([])).1, "Expected object, received array");
        assert_eq!(issue(json!({})).1, "name: Required");
        assert_eq!(
            issue(json!({"name": "x", "type": "web"})).1,
            "type: Invalid enum value. Expected 'amazon' | 'app_store' | 'mac_app_store' | \
             'play_store' | 'stripe' | 'rc_billing' | 'roku' | 'paddle' | 'test_store' | \
             'galaxy', received 'web'"
        );
        assert_eq!(
            issue(json!({"name": "x", "type": 3})).1,
            "type: Expected 'amazon' | 'app_store' | 'mac_app_store' | 'play_store' | 'stripe' | \
             'rc_billing' | 'roku' | 'paddle' | 'test_store' | 'galaxy', received number"
        );
        assert_eq!(
            issue(json!({"name": "x", "type": "amazon", "stripe": "nope"})).1,
            "stripe: Expected object, received string"
        );
        // rc_billing, roku and paddle accept null.
        let parsed = parse_app_create(&json!({
            "name": "  Web  ", "type": "rc_billing", "rc_billing": null
        }))
        .unwrap();
        assert_eq!(parsed.name, "Web");
        assert!(parsed.details.is_none());
        // Details of another store type are stripped, not rejected; the matching one is kept.
        let parsed = parse_app_create(&json!({
            "name": "App", "type": "play_store",
            "play_store": {"package_name": "com.example.a"},
            "app_store": {"bundle_id": "com.example.b"}
        }))
        .unwrap();
        assert_eq!(
            parsed.details.unwrap().get("package_name"),
            Some(&json!("com.example.a"))
        );
    }

    #[test]
    fn split_details_takes_the_identifier_and_checks_it() {
        let parsed = parse_app_create(&json!({
            "name": "App", "type": "app_store",
            "app_store": {"bundle_id": "com.example.a", "subscription_key_id": "KEY"}
        }))
        .unwrap();
        let (id, rest) = split_details(&parsed.app_type, parsed.details.as_ref()).unwrap();
        assert_eq!(id.as_deref(), Some("com.example.a"));
        assert_eq!(rest.get("subscription_key_id"), Some(&json!("KEY")));
        assert_eq!(rest.get("bundle_id"), None);

        let error = split_details(
            "app_store",
            Some(&Map::from_iter([("bundle_id".to_owned(), json!(""))])),
        )
        .expect_err("empty bundle id");
        assert_eq!(
            error.message,
            "app_store.bundle_id must be a non-empty string."
        );
        assert_eq!(error.param.as_deref(), Some("app_store.bundle_id"));

        // Stores without an identifier keep every member as credentials.
        let (id, rest) = split_details(
            "test_store",
            Some(&Map::from_iter([("bundle_id".to_owned(), json!("x"))])),
        )
        .unwrap();
        assert_eq!(id, None);
        assert_eq!(rest.get("bundle_id"), Some(&json!("x")));
    }

    #[test]
    fn forward_url_rules_match_the_typescript() {
        let mut rest = Map::new();
        assert_eq!(forward_url(&mut rest).unwrap(), None);
        rest.insert("notification_forward_url".to_owned(), Value::Null);
        assert_eq!(forward_url(&mut rest).unwrap(), None);
        rest.insert("notification_forward_url".to_owned(), json!(""));
        assert_eq!(forward_url(&mut rest).unwrap(), None);
        rest.insert(
            "notification_forward_url".to_owned(),
            json!("  https://example.com/hook  "),
        );
        assert_eq!(
            forward_url(&mut rest).unwrap().as_deref(),
            Some("https://example.com/hook")
        );
        for bad in [
            json!("ftp://example.com"),
            json!("https://"),
            json!("https:///path"),
            json!(5),
        ] {
            rest.insert("notification_forward_url".to_owned(), bad.clone());
            let error = forward_url(&mut rest).expect_err("invalid url");
            assert_eq!(
                error.message, "notification_forward_url must be an http(s) URL.",
                "{bad}"
            );
        }
        // The pattern only requires the start: a space later in the URL passes, as in JavaScript.
        rest.insert(
            "notification_forward_url".to_owned(),
            json!("https://exa mple.com"),
        );
        assert_eq!(
            forward_url(&mut rest).unwrap().as_deref(),
            Some("https://exa mple.com")
        );
        let long = format!("https://example.com/{}", "x".repeat(2048));
        rest.insert("notification_forward_url".to_owned(), json!(long));
        assert!(forward_url(&mut rest).is_err());
    }

    #[test]
    fn store_field_checks_catch_the_pasted_keys() {
        let error = |kind: &str, body: Value| {
            let mut rest = body.as_object().unwrap().clone();
            check_store_fields(kind, &mut rest).expect_err("invalid field")
        };
        assert_eq!(
            error("stripe", json!({"stripe_secret_key": "pk_live_123"})).message,
            "stripe.stripe_secret_key is a publishable key (pk_…). Use a restricted key (rk_…) \
             or a secret key (sk_…)."
        );
        assert_eq!(
            error("stripe", json!({"stripe_secret_key": "sk_live_"}))
                .param
                .as_deref(),
            Some("stripe.stripe_secret_key")
        );
        assert!(
            error("stripe", json!({"stripe_secret_key": "bad"}))
                .message
                .contains("must be a Stripe restricted key")
        );
        assert_eq!(
            error("stripe", json!({"stripe_connect_account_id": "acct_1"})).message,
            "stripe.stripe_connect_account_id is set by Connect with Stripe, not through the API."
        );
        assert_eq!(
            error("stripe", json!({"app_user_id_source": "email"})).message,
            "stripe.app_user_id_source must be metadata, customer_id or anonymous."
        );
        assert_eq!(
            error("paddle", json!({"paddle_api_key": "live_abc123"})).message,
            "paddle.paddle_api_key is a client-side token (live_… or test_…). Use a server-side API \
             key (pdl_live_apikey_… or pdl_sdbx_apikey_…) from Paddle → Developer tools → \
             Authentication."
        );
        assert_eq!(
            error(
                "amazon",
                json!({"sns_topic_arn": "arn:aws:sns:us-east-1:42:topic"})
            )
            .message,
            "amazon.sns_topic_arn must be an SNS topic ARN such as \
             arn:aws:sns:us-east-1:123456789012:topic."
        );
        assert_eq!(
            error("roku", json!({"roku_channel_id": "bad id"})).message,
            "roku.roku_channel_id must be the channel id shown on the Roku channel page."
        );
        assert_eq!(
            error("galaxy", json!({"galaxy_service_account_id": "no"})).message,
            "galaxy.galaxy_service_account_id must be the service account id shown in Seller \
             Portal → Assistance → API Service."
        );
        // Valid values pass, and a numeric Roku channel id becomes a string.
        let mut rest = json!({
            "stripe_secret_key": "rk_test_51abc",
            "stripe_webhook_secret": "whsec_abc+/=",
            "stripe_account_id": "acct_1Abc",
            "track_new_purchases": true
        })
        .as_object()
        .unwrap()
        .clone();
        check_store_fields("stripe", &mut rest).unwrap();
        let mut rest = json!({"roku_api_key": "abcdefghijklmnopqrst", "roku_channel_id": 12345})
            .as_object()
            .unwrap()
            .clone();
        check_store_fields("roku", &mut rest).unwrap();
        assert_eq!(rest["roku_channel_id"], json!("12345"));
        let mut rest = Map::new();
        check_store_fields("amazon", &mut rest).unwrap();
    }

    #[test]
    fn small_business_periods_are_sorted_and_non_overlapping() {
        let mut rest = json!({
            "small_business_program": {
                "enrolled": true,
                "periods": [
                    {"entry_date": "2025-01-01", "exit_date": null},
                    {"entry_date": "2024-01-01", "exit_date": "2024-12-31"}
                ]
            }
        })
        .as_object()
        .unwrap()
        .clone();
        check_store_fields("app_store", &mut rest).unwrap();
        assert_eq!(
            rest["small_business_program"],
            json!({
                "enrolled": true,
                "periods": [
                    {"entry_date": "2024-01-01", "exit_date": "2024-12-31"},
                    {"entry_date": "2025-01-01", "exit_date": null}
                ]
            })
        );
        // No periods: enrolled false, whatever the flag said.
        let mut rest = json!({"small_business_program": {"enrolled": true, "periods": []}})
            .as_object()
            .unwrap()
            .clone();
        check_store_fields("app_store", &mut rest).unwrap();
        assert_eq!(
            rest["small_business_program"],
            json!({"enrolled": false, "periods": []})
        );
        // An open period blocks the next one; an exit must be after its entry.
        let mut rest = json!({"small_business_program": {"periods": [
            {"entry_date": "2024-01-01"},
            {"entry_date": "2025-01-01", "exit_date": "2025-06-30"}
        ]}})
        .as_object()
        .unwrap()
        .clone();
        assert_eq!(
            check_store_fields("app_store", &mut rest)
                .unwrap_err()
                .message,
            "app_store.small_business_program.periods must not overlap: each period must end \
             before the next one starts."
        );
        let mut rest = json!({"small_business_program": {"periods": [
            {"entry_date": "2024-01-01", "exit_date": "2024-01-01"}
        ]}})
        .as_object()
        .unwrap()
        .clone();
        assert_eq!(
            check_store_fields("app_store", &mut rest)
                .unwrap_err()
                .message,
            "app_store.small_business_program.periods[0].exit_date must be after the entry date."
        );
        let mut rest = json!({"small_business_program": {"periods": [
            {"entry_date": "2024-01-32"}
        ]}})
        .as_object()
        .unwrap()
        .clone();
        assert!(check_store_fields("app_store", &mut rest).is_err());
    }

    #[test]
    fn create_secrets_are_taken_out_of_the_body() {
        let mut rest = json!({
            "shared_secret": "abc",
            "track_new_purchases": true,
            "stripe_connect_account_id": "acct_1Abc"
        })
        .as_object()
        .unwrap()
        .clone();
        let update = crate::store_secrets::take_store_secrets("amazon", &mut rest);
        assert_eq!(
            update.get("shared_secret"),
            Some(&fr_secrets::SecretUpdate::Set("abc".to_owned()))
        );
        assert!(!rest.contains_key("shared_secret"));
        assert_eq!(rest.get("track_new_purchases"), Some(&json!(true)));
        // A Test Store app has no secret fields.
        assert!(crate::store_secrets::take_store_secrets("test_store", &mut rest).is_empty());
        // null and "" clear; a number is not a secret.
        let mut rest = json!({
            "stripe_secret_key": null,
            "stripe_webhook_secret": "",
            "stripe_connect_account_id": "acct_1Abc"
        })
        .as_object()
        .unwrap()
        .clone();
        let update = crate::store_secrets::take_store_secrets("stripe", &mut rest);
        assert_eq!(
            update.get("stripe_secret_key"),
            Some(&fr_secrets::SecretUpdate::Clear)
        );
        assert_eq!(
            update.get("stripe_webhook_secret"),
            Some(&fr_secrets::SecretUpdate::Clear)
        );
        assert!(!update.contains_key("stripe_connect_account_id"));
        assert!(rest.is_empty());
    }

    #[test]
    fn field_formats_match_their_regexes() {
        assert!(is_stripe_key("rk_live_51Abc"));
        assert!(is_stripe_key("sk_test_abc123"));
        assert!(!is_stripe_key("sk_live_"));
        assert!(!is_stripe_key("pk_live_abc"));
        assert!(is_paddle_key(concat!(
            "pdl_live_",
            "apikey_01234567890123456789012345_0123456789012345678901_abc"
        )));
        assert!(!is_paddle_key("pdl_live_apikey_short"));
        assert!(is_paddle_key(&"a".repeat(50)));
        assert!(!is_paddle_key(&"A".repeat(50)));
        assert!(is_paddle_client_token("test_abc123"));
        assert!(!is_paddle_client_token("pdl_test_apikey_x"));
        assert!(is_sns_topic_arn("arn:aws:sns:us-east-1:123456789012:topic"));
        assert!(is_sns_topic_arn(
            "arn:aws-us-gov:sns:eu-west-1:123456789012:a.b-c"
        ));
        assert!(!is_sns_topic_arn("arn:aws:sns:us-east-1:12345:topic"));
        assert!(!is_sns_topic_arn(
            "arn:aws:sns:US-EAST-1:123456789012:topic"
        ));
        assert!(is_day("2024-02-29"));
        // V8 accepts a day past the month's end and rolls it over; it does not accept day 32.
        assert!(is_day("2024-02-30"));
        assert!(!is_day("2024-01-32"));
        assert!(!is_day("2024-2-29"));
        assert!(!is_day("2024-13-01"));
        assert!(!is_day("2024-00-10"));
        assert!(!is_day("2024-01-00"));
        assert!(is_word_dot_dash("a.b-c_1"));
        assert!(!is_word_dot_dash("a b"));
        assert!(!is_word_dot_dash(""));
        assert!(is_base64_blob(&"A".repeat(100), 100));
        assert!(!is_base64_blob("short", 100));
    }
}
