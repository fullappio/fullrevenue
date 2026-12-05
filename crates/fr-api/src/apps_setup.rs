//! The dashboard's app setup actions: credential checks, the App Store mass extension, the StoreKit
//! configuration file and the sample app download. The store product import lives in
//! [`crate::store_products`].
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/setup.ts` (`Verify`, `VerifyConnectKey`, `MassExtend`,
//!   `REASON_CODES`, `appleApp`, `appleFailure`, `apiOriginOf`, `applyNotificationSettings`, the
//!   four handlers);
//! - `apps/server/src/routes/v2/customer-extras.ts` (`store_kit_config`, `ISO_TO_STOREKIT`);
//! - `apps/server/src/services/credential-health.ts` (`checkStoreCredentials`, `checkPaddle`,
//!   `recordCredentialCheck`);
//! - `apps/server/src/services/connect-key-check.ts` (`checkConnectKey`, `KEY_ID`, `ISSUER_ID`);
//! - `apps/server/src/services/sample-apps/index.ts` (`samplePlatformsFor`, `SAMPLE_APPS`);
//! - `apps/server/src/stores/apple/api.ts` (`app_store_jwt`, the 401/404/5xx classification).
//!
//! Wire rules kept exactly: a check of what is stored also records `apps.credentials_status`; a
//! check with values from the body never writes; the mass extension answers 202 with the request
//! id before Apple's status is known; Apple's 4xx other than 401/404 is a 422 `store_error` whose
//! message quotes Apple, and a 5xx stays retryable.
//!
//! `verify_credentials` checks App Store, Mac App Store, Google Play, Stripe and Paddle
//! credentials, and `apply_notification_settings` writes the Paddle notification destination; both
//! go through the deployment's `PaddleGateway`.
//!
//! Known gaps versus the TypeScript (recorded in the block report):
//! - `GET …/apps/{app_id}/sample_app` answers its parameter errors, then a 500: the bundled
//!   example apps (`examples.generated.ts`, 1.5 MB) are not ported, so no zip can be built;
//! - the Amazon, Roku and Galaxy credential checks call the store with a probe and answer `valid`,
//!   `invalid` or `unreachable` with the TypeScript's messages.

// Dead code until `lib.rs` merges this block's routes (the merge lines are in the block
// report); this attribute goes away with that merge.

use std::collections::BTreeMap;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Utc};
use fr_db::catalog_v2::{AppCatalogRow, ProductCatalogRow};
use serde_json::{Map, Value, json};

use crate::AppState;
use crate::v2::{
    self, V2Error, authorize, database, first, read_json, request_now, utf16_len, zod_type,
};

use fr_db::Executor;
/// `zod_issue` with a computed parameter path (`storefront_country_codes.4`).
fn issue(param: impl AsRef<str>, message: impl Into<String>) -> V2Error {
    crate::v2::zod_issue(param.as_ref(), message)
}

/// The routes this module owns (merged by `crate::router_with_state` after the block merge).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/actions/verify_credentials",
            post(verify_credentials),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/actions/verify_app_store_connect_key",
            post(verify_connect_key),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/actions/apply_notification_settings",
            post(apply_notification_settings),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/actions/mass_extend",
            post(mass_extend),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/mass_extensions/{request_id}",
            get(mass_extend_status),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/sample_app",
            get(sample_app),
        )
        .route(
            "/v2/projects/{project_id}/apps/{app_id}/store_kit_config",
            get(store_kit_config),
        )
}

// ---- Bodies -----------------------------------------------------------------------------------

const VERIFY_STR: usize = 20_000;

/// The nullable string members `Verify` accepts (`z.string().max(20_000).nullable().optional()`).
fn opt_str(value: Option<&Value>, param: &str, max: usize) -> Result<Option<String>, V2Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(None),
        Value::String(text) => {
            if utf16_len(text) > max {
                return Err(issue(
                    param,
                    format!("String must contain at most {max} character(s)"),
                ));
            }
            Ok(Some(text.clone()))
        }
        other => Err(issue(
            param,
            format!("Expected string, received {}", zod_type(other)),
        )),
    }
}

fn opt_bool(value: Option<&Value>, param: &str) -> Result<Option<bool>, V2Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(None),
        Value::Bool(flag) => Ok(Some(*flag)),
        other => Err(issue(
            param,
            format!("Expected boolean, received {}", zod_type(other)),
        )),
    }
}

fn object<'a>(body: &'a Value, member: &str) -> Result<Option<&'a Map<String, Value>>, V2Error> {
    match body.get(member) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(other) => Err(issue(
            member,
            format!("Expected object, received {}", zod_type(other)),
        )),
    }
}

fn required_str<'a>(
    map: Option<&'a Map<String, Value>>,
    member: &str,
    param: &str,
) -> Result<&'a str, V2Error> {
    let Some(value) = map.and_then(|map| map.get(member)) else {
        return Err(issue(param, "Required"));
    };
    match value {
        Value::String(text) => Ok(text.as_str()),
        other => Err(issue(
            param,
            format!("Expected string, received {}", zod_type(other)),
        )),
    }
}

/// One Apple entry of the body: bundle id, .p8, key id and issuer id.
type AppleDetails = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// The verified body of `POST …/actions/verify_credentials`, reduced to what each store reads.
#[derive(Debug, Default, PartialEq)]
struct VerifyBody {
    app_store: Option<AppleDetails>,
    mac_app_store: Option<AppleDetails>,
    play_store: Option<(Option<String>, Option<String>)>,
    amazon: Option<(Option<String>, Option<String>)>,
    stripe: Option<(Option<String>, Option<String>)>,
    paddle: Option<(Option<String>, Option<bool>)>,
    roku: Option<(Option<String>,)>,
    galaxy: Option<(Option<String>, Option<String>, Option<String>)>,
}

fn parse_verify(body: &Value) -> Result<VerifyBody, V2Error> {
    if !body.is_object() {
        return Err(issue("", "Expected object, received null"));
    }
    let apple = |member: &str| -> Result<_, V2Error> {
        let Some(map) = object(body, member)? else {
            return Ok(None);
        };
        let bundle = opt_str(
            map.get("bundle_id"),
            &format!("{member}.bundle_id"),
            VERIFY_STR,
        )?;
        let key = opt_str(
            map.get("subscription_private_key"),
            &format!("{member}.subscription_private_key"),
            VERIFY_STR,
        )?;
        let key_id = opt_str(
            map.get("subscription_key_id"),
            &format!("{member}.subscription_key_id"),
            VERIFY_STR,
        )?;
        let issuer = opt_str(
            map.get("subscription_key_issuer"),
            &format!("{member}.subscription_key_issuer"),
            VERIFY_STR,
        )?;
        Ok(Some((bundle, key, key_id, issuer)))
    };
    let play_store = match object(body, "play_store")? {
        None => None,
        Some(map) => {
            let package = opt_str(
                map.get("package_name"),
                "play_store.package_name",
                VERIFY_STR,
            )?;
            let credentials = match map.get("play_service_account_credentials_json") {
                None | Some(Value::Null) => None,
                Some(Value::String(text)) => {
                    if utf16_len(text) > VERIFY_STR {
                        return Err(issue(
                            "play_store.play_service_account_credentials_json",
                            format!("String must contain at most {VERIFY_STR} character(s)"),
                        ));
                    }
                    Some(text.clone())
                }
                Some(Value::Object(_)) => Some(
                    serde_json::to_string(&map["play_service_account_credentials_json"])
                        .unwrap_or_default(),
                ),
                Some(other) => {
                    return Err(issue(
                        "play_store.play_service_account_credentials_json",
                        format!(
                            "Invalid input: expected string, received {}",
                            zod_type(other)
                        ),
                    ));
                }
            };
            Some((package, credentials))
        }
    };
    let amazon = match object(body, "amazon")? {
        None => None,
        Some(map) => Some((
            opt_str(map.get("package_name"), "amazon.package_name", VERIFY_STR)?,
            opt_str(map.get("shared_secret"), "amazon.shared_secret", VERIFY_STR)?,
        )),
    };
    let stripe = match object(body, "stripe")? {
        None => None,
        Some(map) => Some((
            opt_str(
                map.get("stripe_secret_key"),
                "stripe.stripe_secret_key",
                VERIFY_STR,
            )?,
            opt_str(
                map.get("stripe_account_id"),
                "stripe.stripe_account_id",
                VERIFY_STR,
            )?,
        )),
    };
    let paddle = match object(body, "paddle")? {
        None => None,
        Some(map) => Some((
            opt_str(
                map.get("paddle_api_key"),
                "paddle.paddle_api_key",
                VERIFY_STR,
            )?,
            opt_bool(map.get("paddle_is_sandbox"), "paddle.paddle_is_sandbox")?,
        )),
    };
    let roku = match object(body, "roku")? {
        None => None,
        Some(map) => Some((opt_str(
            map.get("roku_api_key"),
            "roku.roku_api_key",
            VERIFY_STR,
        )?,)),
    };
    let galaxy = match object(body, "galaxy")? {
        None => None,
        Some(map) => Some((
            opt_str(map.get("package_name"), "galaxy.package_name", VERIFY_STR)?,
            opt_str(
                map.get("galaxy_service_account_id"),
                "galaxy.galaxy_service_account_id",
                VERIFY_STR,
            )?,
            opt_str(
                map.get("galaxy_service_account_private_key"),
                "galaxy.galaxy_service_account_private_key",
                VERIFY_STR,
            )?,
        )),
    };
    Ok(VerifyBody {
        app_store: apple("app_store")?,
        mac_app_store: apple("mac_app_store")?,
        play_store,
        amazon,
        stripe,
        paddle,
        roku,
        galaxy,
    })
}

// ---- App loading ------------------------------------------------------------------------------

async fn find_app(
    client: &fr_db::Client,
    project_id: &str,
    app_id: &str,
) -> Result<AppCatalogRow, V2Error> {
    fr_db::catalog_v2::app(client, project_id, app_id)
        .await?
        .ok_or_else(|| v2::not_found("App"))
}

fn merge_credentials(base: &Value, overrides: &[(&str, Option<&Value>)]) -> Value {
    let mut map = base.as_object().cloned().unwrap_or_default();
    for (key, value) in overrides {
        let Some(value) = value else { continue };
        if value.is_null() {
            continue;
        }
        if let Value::String(text) = value
            && text.is_empty()
        {
            continue;
        }
        map.insert((*key).to_owned(), (*value).clone());
    }
    Value::Object(map)
}

fn any_override(values: &[Option<String>]) -> bool {
    values
        .iter()
        .any(|value| value.as_deref().is_some_and(|text| !text.is_empty()))
}

// ---- verify_credentials -----------------------------------------------------------------------

async fn verify_credentials(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match verify_credentials_answer(&state, &project_id, &app_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// One credential check's answer (`CredentialCheck`).
pub(crate) struct Check {
    pub(crate) status: &'static str,
    pub(crate) message: String,
    pub(crate) extra: Value,
}

fn check(status: &'static str, message: impl Into<String>) -> Check {
    Check {
        status,
        message: message.into(),
        extra: json!({}),
    }
}

fn check_with(status: &'static str, message: impl Into<String>, extra: Value) -> Check {
    Check {
        status,
        message: message.into(),
        extra,
    }
}

async fn verify_credentials_answer(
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
        "project_configuration:apps:read",
    )
    .await?;
    let row = find_app(&client, project_id, app_id).await?;
    let parsed = read_json(body)?;
    let input = parse_verify(&parsed)?;
    let checked_at = request_now(state).timestamp_millis();

    // Sealed secrets are opened in memory for the check only. A secret this server cannot open still
    // lets a new key in the body be checked; without one the stored key is reported unusable.
    let (opened, unopened) = match crate::store_secrets::with_store_secrets(state, row.clone()) {
        Ok(app) => (app, None),
        Err(error) => (row.clone(), Some(error.to_string())),
    };

    let mut app = opened.clone();
    let mut overrides = false;
    let mut new_secret = false;
    match app.app_type.as_str() {
        "app_store" | "mac_app_store" => {
            let member = if app.app_type == "app_store" {
                input.app_store.as_ref()
            } else {
                input.mac_app_store.as_ref()
            };
            if let Some((bundle, secret, key_id, issuer)) = member {
                overrides = any_override(&[
                    bundle.clone(),
                    secret.clone(),
                    key_id.clone(),
                    issuer.clone(),
                ]);
                new_secret = secret
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty());
                if let Some(bundle) = bundle.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
                    app.bundle_id = Some(bundle.to_owned());
                }
                app.credentials = merge_credentials(
                    &app.credentials,
                    &[
                        (
                            "subscription_private_key",
                            secret
                                .as_ref()
                                .map(|text| Value::String(text.clone()))
                                .as_ref(),
                        ),
                        (
                            "subscription_key_id",
                            key_id
                                .as_ref()
                                .map(|text| Value::String(text.clone()))
                                .as_ref(),
                        ),
                        (
                            "subscription_key_issuer",
                            issuer
                                .as_ref()
                                .map(|text| Value::String(text.clone()))
                                .as_ref(),
                        ),
                    ],
                );
            }
        }
        "play_store" => {
            if let Some((package, credentials)) = input.play_store.as_ref() {
                overrides = any_override(&[package.clone(), credentials.clone()]);
                new_secret = credentials.is_some();
                if let Some(package) = package.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                    app.bundle_id = Some(package.to_owned());
                }
                app.credentials = merge_credentials(
                    &app.credentials,
                    &[(
                        "play_service_account_credentials_json",
                        credentials
                            .as_ref()
                            .map(|text| Value::String(text.clone()))
                            .as_ref(),
                    )],
                );
            }
        }
        "amazon" => {
            if let Some((package, secret)) = input.amazon.as_ref() {
                overrides = any_override(&[package.clone(), secret.clone()]);
                new_secret = secret
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty());
                if let Some(package) = package.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                    app.bundle_id = Some(package.to_owned());
                }
                app.credentials = merge_credentials(
                    &app.credentials,
                    &[(
                        "shared_secret",
                        secret
                            .as_ref()
                            .map(|text| Value::String(text.clone()))
                            .as_ref(),
                    )],
                );
            }
        }
        "stripe" | "paddle" | "roku" => {
            let (fields, key_field): (Vec<(String, Option<String>)>, &str) =
                match app.app_type.as_str() {
                    "stripe" => {
                        let (key, account) = input.stripe.clone().unwrap_or_default();
                        (
                            vec![
                                ("stripe_secret_key".to_owned(), key),
                                ("stripe_account_id".to_owned(), account),
                            ],
                            "stripe_secret_key",
                        )
                    }
                    "paddle" => {
                        let (key, sandbox) = input.paddle.clone().unwrap_or_default();
                        (
                            vec![
                                ("paddle_api_key".to_owned(), key),
                                (
                                    "paddle_is_sandbox".to_owned(),
                                    sandbox.map(|flag| flag.to_string()),
                                ),
                            ],
                            "paddle_api_key",
                        )
                    }
                    _ => {
                        let (key,) = input.roku.clone().unwrap_or_default();
                        (vec![("roku_api_key".to_owned(), key)], "roku_api_key")
                    }
                };
            overrides = any_override(&fields.iter().map(|(_, v)| v.clone()).collect::<Vec<_>>());
            new_secret = fields
                .iter()
                .find(|(name, _)| name == key_field)
                .and_then(|(_, value)| value.clone())
                .is_some_and(|text| !text.trim().is_empty());
            let mut map = app.credentials.as_object().cloned().unwrap_or_default();
            for (name, value) in fields {
                let Some(value) = value else { continue };
                if value.is_empty() {
                    continue;
                }
                let value = if name == "paddle_is_sandbox" {
                    Value::Bool(value == "true")
                } else {
                    Value::String(value)
                };
                map.insert(name, value);
            }
            app.credentials = Value::Object(map);
        }
        "galaxy" => {
            if let Some((package, account, secret)) = input.galaxy.as_ref() {
                overrides = any_override(&[package.clone(), account.clone(), secret.clone()]);
                new_secret = secret
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty());
                if let Some(package) = package.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                    app.bundle_id = Some(package.to_owned());
                }
                app.credentials = merge_credentials(
                    &app.credentials,
                    &[
                        (
                            "galaxy_service_account_id",
                            account
                                .as_ref()
                                .map(|text| Value::String(text.clone()))
                                .as_ref(),
                        ),
                        (
                            "galaxy_service_account_private_key",
                            secret
                                .as_ref()
                                .map(|text| Value::String(text.clone()))
                                .as_ref(),
                        ),
                    ],
                );
            }
        }
        other => {
            return Err(V2Error::param(
                format!("{other} apps have no store credentials to check."),
                "app_id",
            ));
        }
    }
    if let Some(message) = unopened
        && !new_secret
    {
        return Ok(check_body(&row, "invalid", &message, json!({}), checked_at));
    }

    let result = check_store_credentials(state, &app).await;
    if !overrides {
        record_credential_check(&client, &row.id, &result, request_now(state)).await?;
    }
    Ok(check_body(
        &row,
        result.status,
        &result.message,
        result.extra,
        checked_at,
    ))
}

fn check_body(
    row: &AppCatalogRow,
    status: &str,
    message: &str,
    extra: Value,
    checked_at: i64,
) -> Value {
    let mut out = json!({
        "object": "credentials_check",
        "app_id": row.id,
        "store": row.app_type,
        "status": status,
        "valid": status == "valid",
        "message": message,
        "checked_at": checked_at,
    });
    if let Value::Object(extra) = extra {
        for (key, value) in extra {
            out[key] = value;
        }
    }
    out
}

/// `recordCredentialCheck`: "unreachable" says nothing about the credentials, so only the check
/// time moves.
pub(crate) async fn record_credential_check(
    client: &fr_db::Client,
    app_id: &str,
    result: &Check,
    now: DateTime<Utc>,
) -> Result<(), V2Error> {
    if result.status == "unreachable" {
        client
            .execute(
                "update apps set credentials_checked_at = $2 where id = $1",
                &[&app_id, &now],
            )
            .await?;
        return Ok(());
    }
    let status = if result.status == "valid" {
        "ok"
    } else {
        "failing"
    };
    let error: Option<String> = if result.status == "valid" {
        None
    } else {
        Some(result.message.clone())
    };
    client
        .execute(
            "update apps set credentials_status = $2, credentials_error = $3, \
                    credentials_checked_at = $4 where id = $1",
            &[&app_id, &status, &error, &now],
        )
        .await?;
    Ok(())
}

/// `checkStoreCredentials`: one harmless request per store.
pub(crate) async fn check_store_credentials(state: &AppState, app: &AppCatalogRow) -> Check {
    match app.app_type.as_str() {
        "app_store" | "mac_app_store" => check_apple_credentials(state, app).await,
        "play_store" => check_play_credentials(state, app).await,
        "stripe" => check_stripe_credentials(state, app).await,
        "amazon" => check_amazon_credentials(state, app).await,
        "paddle" => check_paddle_credentials(state, app).await,
        "roku" => check_roku_credentials(state, app).await,
        "galaxy" => check_galaxy_credentials(state, app).await,
        other => check(
            "invalid",
            format!("{other} apps have no store credentials to check."),
        ),
    }
}

/// Amazon: a made-up user and receipt. RVS answers 496 for a wrong shared key, and 400, 410 or 497
/// when the key is right.
async fn check_amazon_credentials(state: &AppState, app: &AppCatalogRow) -> Check {
    use fr_stores::amazon::api::{AmazonEnv, AmazonErrorKind};
    let Some(secret) = fr_stores::amazon::shared_secret_of(&app.credentials) else {
        return check(
            "invalid",
            "No shared key yet. Copy it from the Amazon Developer Console → Settings → Identity → \
             Shared Key.",
        );
    };
    let unreachable = || {
        check(
            "unreachable",
            "Amazon could not be reached. Try again in a minute.",
        )
    };
    let Some(rvs) = crate::state::amazon_client::rvs(state) else {
        return unreachable();
    };
    let probe = "fullrevenue-credentials-check";
    match rvs
        .verify_in(AmazonEnv::Production, secret, probe, probe)
        .await
    {
        Ok(_) => check("valid", "Amazon accepted the shared key."),
        Err(error)
            if matches!(
                error.kind,
                AmazonErrorKind::InvalidReceipt | AmazonErrorKind::Cancelled
            ) =>
        {
            check("valid", "Amazon accepted the shared key.")
        }
        Err(error) if error.kind == AmazonErrorKind::Credentials => check(
            "invalid",
            "Amazon rejected the shared key. Copy the Shared Key from Developer Console → \
             Settings → Identity again, without spaces.",
        ),
        Err(_) => unreachable(),
    }
}

/// Roku: a made-up transaction id. Roku answers UNAUTHORIZED for a wrong key, and "not found" when
/// the key is right.
async fn check_roku_credentials(state: &AppState, app: &AppCatalogRow) -> Check {
    use crate::roku_receipts::RokuErrorKind;
    let Some(key) = crate::roku_receipts::roku_key(&app.credentials) else {
        return check(
            "invalid",
            "No Roku Pay API key yet. Copy it from the Roku developer dashboard → Roku Pay web \
             services.",
        );
    };
    match crate::roku_receipts::validate_with(state, &key, "0000000000000000000000000000000a").await
    {
        Ok(_) => check("valid", "Roku accepted the Roku Pay API key."),
        Err(error) if error.kind == RokuErrorKind::Invalid => {
            check("valid", "Roku accepted the Roku Pay API key.")
        }
        Err(error) if error.kind == RokuErrorKind::Credentials => check(
            "invalid",
            "Roku rejected the API key (UNAUTHORIZED). Copy the key from the Roku developer \
             dashboard → Roku Pay web services again.",
        ),
        Err(_) => check(
            "unreachable",
            "Roku could not be reached. Try again in a minute.",
        ),
    }
}

/// Samsung: a fresh access token, then a made-up purchase id. Samsung answers "not found" or
/// "invalid" when the account may read this app's subscriptions.
async fn check_galaxy_credentials(state: &AppState, app: &AppCatalogRow) -> Check {
    use fr_stores::galaxy::api::GalaxyErrorKind;
    let Some(package) = app.bundle_id.as_deref().filter(|id| !id.is_empty()) else {
        return check(
            "invalid",
            "Add the package name first (for example com.example.app).",
        );
    };
    if !fr_stores::galaxy::api::has_service_account(&app.credentials) {
        return check(
            "invalid",
            "No service account yet. Create one in Seller Portal → Assistance → API Service with \
             the Publishing & Item and GSS scopes, and save its id and private key.",
        );
    }
    let id = app
        .credentials
        .get("galaxy_service_account_id")
        .map(|value| match value {
            Value::String(text) => text.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        })
        .unwrap_or_default();
    let extra = json!({ "service_account_id": id });
    let unreachable = |extra: Value| {
        check_with(
            "unreachable",
            "Samsung could not be reached. Try again in a minute.",
            extra,
        )
    };
    let Some(api) = crate::state::galaxy_client::client(state) else {
        return unreachable(extra);
    };
    let credentials = match fr_stores::galaxy::api::credentials_of(&app.credentials, Some(package))
    {
        Ok(credentials) => credentials,
        Err(error) => return check("invalid", error.message),
    };
    let now = request_now(state);
    let result = match api.fresh_access_token(&credentials, now).await {
        Ok(_) => api
            .subscription(&credentials, "fullrevenue-credentials-check", now)
            .await
            .map(|_| ()),
        Err(error) => Err(error),
    };
    let valid = "Samsung accepted the service account and it can read this app's subscriptions.";
    match result {
        Ok(()) => check_with("valid", valid, extra),
        Err(error)
            if matches!(
                error.kind,
                GalaxyErrorKind::Invalid | GalaxyErrorKind::NotFound
            ) =>
        {
            check_with("valid", valid, extra)
        }
        Err(error) if error.kind == GalaxyErrorKind::Credentials => {
            let message = if error.status == 403 {
                format!(
                    "The service account works but may not read this app's purchases ({}). \
                     Give it the GSS scope and access to {package} in Seller Portal.",
                    error.message
                )
            } else {
                format!("Samsung rejected the service account: {}", error.message)
            };
            check_with("invalid", message, extra)
        }
        Err(_) => unreachable(extra),
    }
}

async fn check_apple_credentials(state: &AppState, app: &AppCatalogRow) -> Check {
    let credentials = match fr_stores::apple::apple_credentials(
        &app.credentials,
        app.bundle_id.as_deref(),
    ) {
        Ok(Some(credentials)) => credentials,
        Ok(None) => {
            return check(
                "invalid",
                "No in-app purchase key yet. Add the .p8 file, the key ID and the issuer ID.",
            );
        }
        Err(_) => {
            return check(
                "invalid",
                "The in-app purchase key is incomplete. Add the .p8 file, the key ID, the issuer ID and the bundle ID.",
            );
        }
    };
    let key_id = credentials.key_id.clone();
    let extra = json!({ "key_id": key_id });
    // Any transaction id works: Apple answers 404 or 400 when the key is accepted and 401 when it is
    // not. An app that never shipped answers 401 from production for a good key, so production's 401
    // is only final if sandbox says 401 too.
    let probe = |environment: fr_stores::apple::AppleEnv,
                 credentials: fr_stores::apple::AppleCredentials| async move {
        let token = match fr_stores::apple::app_store_jwt(
            &credentials,
            request_now(state),
            &fr_stores::apple::P256Signer,
        ) {
            Ok(token) => token,
            Err(_) => return Err(ProbeError::InvalidKey),
        };
        let Some(gateway) = state.apple_gateway() else {
            return Err(ProbeError::Unreachable);
        };
        let response = gateway
            .send(fr_stores::apple::AppleRequest {
                method: fr_stores::apple::AppleMethod::Get,
                url: format!("{}/inApps/v1/transactions/0", environment.host()),
                bearer_token: token,
                body: None,
            })
            .await;
        match response {
            Err(_) => Err(ProbeError::Unreachable),
            Ok(response) if response.status == 401 => Err(ProbeError::Rejected),
            Ok(_) => Ok(()),
        }
    };
    match probe(fr_stores::apple::AppleEnv::Production, credentials.clone()).await {
        Ok(()) => check_with("valid", "Apple accepted the in-app purchase key.", extra),
        Err(ProbeError::InvalidKey) => check(
            "invalid",
            "The private key is not a valid .p8 file. Upload the file App Store Connect gave you, unchanged.",
        ),
        Err(ProbeError::Unreachable) => check(
            "unreachable",
            "Apple could not be reached. Try again in a minute.",
        ),
        Err(ProbeError::Rejected) => {
            match probe(fr_stores::apple::AppleEnv::Sandbox, credentials).await {
                Ok(()) => check_with("valid", "Apple accepted the in-app purchase key.", extra),
                Err(ProbeError::Unreachable) => check(
                    "unreachable",
                    "Apple could not be reached. Try again in a minute.",
                ),
                Err(_) => check(
                    "invalid",
                    "Apple rejected the key. Check that the key ID and issuer ID belong to this .p8 \
                     file and that the key is an In-App Purchase key.",
                ),
            }
        }
    }
}

enum ProbeError {
    InvalidKey,
    Rejected,
    Unreachable,
}

/// `checkPaddle` (`services/credential-health.ts`): the event types prove a Billing key, then one
/// product and one subscription prove the scopes the receipt and notification paths need. A key
/// from before the prefix format carries no environment, so both are tried.
async fn check_paddle_credentials(state: &AppState, app: &AppCatalogRow) -> Check {
    use fr_stores::paddle::{
        PaddleEnv, PaddleErrorKind, is_client_token, is_legacy_key, paddle_env_of, paddle_key_of,
    };
    let Some(key) = paddle_key_of(&app.credentials) else {
        return check(
            "invalid",
            "No Paddle API key yet. Create one in Paddle → Developer tools → Authentication.",
        );
    };
    if is_client_token(&key) {
        return check(
            "invalid",
            "This is a client-side token. Use a server-side API key (pdl_live_apikey_… or \
             pdl_sdbx_apikey_…).",
        );
    }
    let Some(gateway) = state.paddle_gateway() else {
        return check(
            "unreachable",
            "Paddle could not be reached. Try again in a minute.",
        );
    };
    let legacy = is_legacy_key(&key);
    let environments: Vec<PaddleEnv> = if legacy {
        vec![PaddleEnv::Live, PaddleEnv::Sandbox]
    } else {
        vec![paddle_env_of(&app.credentials, Some(&key))]
    };
    let mut last_error: Option<fr_stores::paddle::PaddleApiError> = None;
    for env in environments {
        let reader = crate::paddle_client::PaddleReader::for_environment(&key, env, gateway);
        let extra = json!({ "environment": env.as_str() });
        match reader.event_types().await {
            Ok(_) => {}
            Err(crate::paddle_client::PaddleFailure::Api(error))
                if error.kind == PaddleErrorKind::Credentials
                    && error.code.as_deref() == Some("invalid_token") =>
            {
                last_error = Some(error);
                continue;
            }
            Err(crate::paddle_client::PaddleFailure::Api(error)) => {
                last_error = Some(error);
                break;
            }
            Err(_) => {
                return check_with(
                    "unreachable",
                    "Paddle could not be reached. Try again in a minute.",
                    extra,
                );
            }
        }
        let readable = match reader.probe_products().await {
            Ok(_) => reader.probe_subscriptions().await,
            Err(error) => Err(error),
        };
        match readable {
            Ok(_) => {
                return check_with(
                    "valid",
                    format!("Paddle accepted the {} key.", env.as_str()),
                    extra,
                );
            }
            Err(crate::paddle_client::PaddleFailure::Api(error)) => {
                let message = if error.kind == PaddleErrorKind::Credentials {
                    if error.code.as_deref() == Some("paddle_billing_not_enabled") {
                        "Paddle Billing is not enabled on this Paddle account.".to_owned()
                    } else {
                        format!(
                            "The key works but cannot read everything FullRevenue needs. Give it \
                             read access to Subscriptions, Transactions, Adjustments, Customers, \
                             Products and Prices. Paddle said: {}",
                            error.message
                        )
                    }
                } else {
                    last_error = Some(error);
                    break;
                };
                return check_with("invalid", message, extra);
            }
            Err(_) => {
                return check_with(
                    "unreachable",
                    "Paddle could not be reached. Try again in a minute.",
                    extra,
                );
            }
        }
    }
    match last_error {
        Some(error) if error.kind == PaddleErrorKind::Credentials => {
            let message = if legacy {
                "Paddle rejected the key on both the live and the sandbox API.".to_owned()
            } else {
                format!(
                    "Paddle rejected the key ({}). Check that it is a {} key and not revoked or \
                     expired.",
                    error.code_or_status(),
                    paddle_env_of(&app.credentials, Some(&key)).as_str()
                )
            };
            check("invalid", message)
        }
        Some(error) if error.kind == PaddleErrorKind::Transient => check(
            "unreachable",
            "Paddle could not be reached. Try again in a minute.",
        ),
        Some(error) => check(
            "invalid",
            format!("Paddle refused the check: {}", error.message),
        ),
        None => check(
            "unreachable",
            "Paddle could not be reached. Try again in a minute.",
        ),
    }
}

async fn check_play_credentials(state: &AppState, app: &AppCatalogRow) -> Check {
    let Some(bundle_id) = app.bundle_id.as_deref().filter(|id| !id.is_empty()) else {
        return check(
            "invalid",
            "Add the package name first (for example com.example.app).",
        );
    };
    let account = match fr_stores::google::api::service_account_of(&app.credentials) {
        Ok(account) => account,
        Err(error) => return check("invalid", error.message),
    };
    let email = account.client_email.clone();
    let extra = json!({ "client_email": email });
    let row = fr_db::notifications::NotificationAppRow {
        id: app.id.clone(),
        project_id: app.project_id.clone(),
        app_type: app.app_type.clone(),
        bundle_id: Some(bundle_id.to_owned()),
        credentials: app.credentials.clone(),
        secrets: None,
        secret_hints: app.secret_hints.clone(),
        notification_forward_url: None,
        last_notification_at: None,
    };
    let reader = match crate::google_client::PlayReader::for_app(state, &row).await {
        Ok(reader) => reader,
        Err(error) => {
            return match error.kind {
                fr_stores::google::api::GoogleErrorKind::Transient => check_with(
                    "unreachable",
                    "Google could not be reached. Try again in a minute.",
                    extra,
                ),
                _ => check_with(
                    "invalid",
                    "This is not a service account key file. Download a JSON key for the service \
                     account in Google Cloud and upload it here.",
                    extra,
                ),
            };
        }
    };
    match reader
        .api()
        .get_subscription_v2(reader.auth(), "fullrevenue-credentials-check")
        .await
    {
        Ok(_) => check_with(
            "valid",
            "Google accepted the service account and it can read this app's purchases.",
            extra,
        ),
        Err(error) => match error.kind {
            fr_stores::google::api::GoogleErrorKind::InvalidToken => check_with(
                "valid",
                "Google accepted the service account and it can read this app's purchases.",
                extra,
            ),
            fr_stores::google::api::GoogleErrorKind::Transient => check_with(
                "unreachable",
                "Google could not be reached. Try again in a minute.",
                extra,
            ),
            _ => {
                let message = if error.message.contains("applicationNotFound")
                    || error.message.contains("No Play app")
                {
                    format!(
                        "Google Play has no app with the package name {bundle_id}. Check the package name."
                    )
                } else if error.status == 403 {
                    "The service account works but cannot see this app yet. In Play Console, \
                     invite it under Users and permissions with the financial data and order \
                     management permissions. New permissions can take up to 36 hours to apply."
                        .to_owned()
                } else {
                    format!("Google rejected the service account: {}", error.message)
                };
                check_with("invalid", message, extra)
            }
        },
    }
}

async fn check_stripe_credentials(state: &AppState, app: &AppCatalogRow) -> Check {
    use fr_stores::stripe::{
        StripeAuth, StripeMethod, StripeRequest, classify_error, is_connected, is_test_key,
        stripe_key_of,
    };
    let Some(key) = stripe_key_of(&app.credentials) else {
        if is_connected(&app.credentials)
            && app.credentials.get("stripe_connected") == Some(&Value::Bool(true))
        {
            return check(
                "invalid",
                "This app is connected with Stripe Connect, but this server has no Stripe Connect \
                 platform key for the connection's mode.",
            );
        }
        return check(
            "invalid",
            "No Stripe API key yet. Connect with Stripe, or create a restricted key in the Stripe \
             Dashboard → Developers → API keys.",
        );
    };
    if key.starts_with("pk_") {
        return check(
            "invalid",
            "This is a publishable key (pk_…). Use a restricted key (rk_…) or a secret key (sk_…).",
        );
    }
    let mode = if is_test_key(&key) { "test" } else { "live" };
    let extra = json!({ "mode": mode });
    let Some(gateway) = state.stripe_gateway() else {
        return check_with(
            "unreachable",
            "Stripe could not be reached. Try again in a minute.",
            extra,
        );
    };
    let account = app
        .credentials
        .get("stripe_account_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let checks: [StripeRequest; 2] = [
        fr_stores::stripe::get_request(
            StripeAuth {
                secret_key: &key,
                account_id: account.as_deref(),
            },
            "/v1/subscriptions",
            &[("limit", &["1"][..]), ("status", &["all"][..])],
        ),
        fr_stores::stripe::get_request(
            StripeAuth {
                secret_key: &key,
                account_id: account.as_deref(),
            },
            "/v1/checkout/sessions",
            &[("limit", &["1"][..])],
        ),
    ];
    for prepared in checks {
        let request = StripeRequest {
            method: StripeMethod::Get,
            url: prepared.url,
            secret_key: key.clone(),
            account: account.clone(),
            idempotency_key: None,
            api_version: None,
            body: None,
        };
        let response = match gateway.send(request).await {
            Ok(response) => response,
            Err(_) => {
                return check_with(
                    "unreachable",
                    "Stripe could not be reached. Try again in a minute.",
                    extra,
                );
            }
        };
        if !(200..300).contains(&response.status) {
            let error = classify_error(
                response.status,
                &response.json_value().unwrap_or(Value::Null),
            );
            let connected = is_connected(&app.credentials);
            let message = if connected {
                format!(
                    "Stripe refused access to the connected account. Connect with Stripe again. \
                     Stripe said: {}",
                    error.message
                )
            } else if error.kind == fr_stores::stripe::StripeErrorKind::Credentials
                && error.status == 403
            {
                format!(
                    "The key works but cannot read everything FullRevenue needs. Give the \\
                     restricted key read access to Subscriptions, Invoices, Checkout Sessions, \
                     Charges, Customers, Products and Prices. Stripe said: {}",
                    error.message
                )
            } else if error.kind == fr_stores::stripe::StripeErrorKind::Credentials {
                "Stripe rejected the key. Copy it again from the Stripe Dashboard → Developers → \
                 API keys."
                    .to_owned()
            } else if error.kind == fr_stores::stripe::StripeErrorKind::Transient {
                return check_with(
                    "unreachable",
                    "Stripe could not be reached. Try again in a minute.",
                    extra,
                );
            } else {
                format!("Stripe refused the check: {}", error.message)
            };
            return check_with("invalid", message, extra);
        }
    }
    check_with(
        "valid",
        if is_connected(&app.credentials) {
            format!("The connected Stripe account answered in {mode} mode.")
        } else {
            format!("Stripe accepted the {mode} mode key.")
        },
        extra,
    )
}

// ---- verify_app_store_connect_key -------------------------------------------------------------

#[allow(dead_code)] // kept for the validation checklist and the bundled sample apps
const KEY_ID: &str = r"^[A-Z0-9]{10}$";
#[allow(dead_code)] // kept for the validation checklist and the bundled sample apps
const ISSUER_ID: &str = r"^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$";
const ASC_HOST: &str = "https://api.appstoreconnect.apple.com";
const ROLE: &str = "App Manager or Admin";

async fn verify_connect_key(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match verify_connect_key_answer(&state, &project_id, &app_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn verify_connect_key_answer(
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
    let row = find_app(&client, project_id, app_id).await?;
    if row.app_type != "app_store" && row.app_type != "mac_app_store" {
        return Err(V2Error::param(
            "Only App Store and Mac App Store apps have an App Store Connect API key.",
            "app_id",
        ));
    }
    let parsed = read_json(body)?;
    let Some(input) = parsed.as_object() else {
        return Err(issue("", "Expected object, received null"));
    };
    let bundle_id = required_str(Some(input), "bundle_id", "bundle_id")?.to_owned();
    let key = required_str(
        Some(input),
        "app_store_connect_api_key",
        "app_store_connect_api_key",
    )?;
    if utf16_len(key) > VERIFY_STR {
        return Err(issue(
            "app_store_connect_api_key",
            format!("String must contain at most {VERIFY_STR} character(s)"),
        ));
    }
    let key_id = required_str(
        Some(input),
        "app_store_connect_api_key_id",
        "app_store_connect_api_key_id",
    )?;
    let issuer = required_str(
        Some(input),
        "app_store_connect_api_key_issuer",
        "app_store_connect_api_key_issuer",
    )?;

    let mut opened = row.clone();
    let mut unopenable = None;
    match crate::store_secrets::with_store_secrets(state, row.clone()) {
        Ok(app) => opened = app,
        Err(error) => unopenable = Some(error.to_string()),
    }
    if unopenable.is_some() && key.trim().is_empty() {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "store_error",
            "The saved App Store Connect API key could not be opened. Enter it again.",
        )
        .with_param("app_store_connect_api_key"));
    }
    let mut credentials = opened.credentials.as_object().cloned().unwrap_or_default();
    for (name, value) in [
        ("app_store_connect_api_key", key),
        ("app_store_connect_api_key_id", key_id),
        ("app_store_connect_api_key_issuer", issuer),
    ] {
        if !value.trim().is_empty() {
            credentials.insert(name.to_owned(), json!(value));
        }
    }
    let result = check_connect_key(state, &bundle_id, &Value::Object(credentials)).await;
    let mut out = json!({
        "object": "credentials_check",
        "app_id": row.id,
        "store": row.app_type,
        "key": "app_store_connect_api_key",
        "status": result.status,
        "valid": result.status == "valid",
        "message": result.message,
        "checked_at": request_now(state).timestamp_millis(),
    });
    if let Value::Object(extra) = result.extra {
        for (name, value) in extra {
            out[name] = value;
        }
    }
    Ok(out)
}

fn valid_key_id(value: &str) -> bool {
    value.len() == 10
        && value
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

fn valid_issuer(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        match index {
            8 | 13 | 18 | 23 => {
                if *byte != b'-' {
                    return false;
                }
            }
            _ => {
                if !byte.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    true
}

/// `connectCredentials`: the three fields, all non-empty after trimming.
fn connect_credentials(credentials: &Value) -> Option<(String, String, String)> {
    let string = |name: &str| {
        credentials
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned()
    };
    let key = string("app_store_connect_api_key").replace("\\n", "\n");
    let key_id = string("app_store_connect_api_key_id");
    let issuer = string("app_store_connect_api_key_issuer");
    if key.is_empty() || key_id.is_empty() || issuer.is_empty() {
        return None;
    }
    Some((key, key_id, issuer))
}

fn connect_jwt(
    private_key: &str,
    key_id: &str,
    issuer: &str,
    now: DateTime<Utc>,
) -> Result<String, ()> {
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use fr_stores::apple::Es256Signer;
    let issued_at = now.timestamp();
    let header = serde_json::to_vec(&json!({"alg": "ES256", "kid": key_id, "typ": "JWT"}))
        .map_err(|_| ())?;
    let claims = serde_json::to_vec(&json!({
        "iss": issuer,
        "iat": issued_at,
        "exp": issued_at + 19 * 60,
        "aud": "appstoreconnect-v1",
    }))
    .map_err(|_| ())?;
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header),
        URL_SAFE_NO_PAD.encode(claims)
    );
    let signature = fr_stores::apple::P256Signer
        .sign_es256(private_key, signing_input.as_bytes())
        .map_err(|_| ())?;
    Ok(format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(signature)
    ))
}

/// One App Store Connect call: the JSON body, or the refusal mapped like `ConnectError`.
enum ConnectFailure {
    /// Our key, the token or the p8.
    Credentials { message: String, status: u16 },
    /// Apple is down or rate limiting.
    Unavailable(String),
    /// Any other 4xx: the request was refused.
    Invalid { message: String },
}

async fn connect_send(state: &AppState, token: &str, url: &str) -> Result<Value, ConnectFailure> {
    let Some(gateway) = state.apple_gateway() else {
        return Err(ConnectFailure::Unavailable(
            "App Store Connect could not be reached. Try again later.".to_owned(),
        ));
    };
    let response = gateway
        .send(fr_stores::apple::AppleRequest {
            method: fr_stores::apple::AppleMethod::Get,
            url: url.to_owned(),
            bearer_token: token.to_owned(),
            body: None,
        })
        .await
        .map_err(|_| {
            ConnectFailure::Unavailable(
                "App Store Connect could not be reached. Try again later.".to_owned(),
            )
        })?;
    let body: Value = if response.body.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(&response.body).unwrap_or_else(|_| json!({}))
    };
    if (200..300).contains(&response.status) {
        return Ok(body);
    }
    let first = &body["errors"][0];
    let title = first
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let detail = first.get("detail").and_then(Value::as_str).unwrap_or("");
    let message = if !title.is_empty() && !detail.is_empty() {
        let separator = if title.ends_with('.') || title.ends_with('!') || title.ends_with('?') {
            " "
        } else {
            ": "
        };
        format!("{title}{separator}{detail}")
    } else if !title.is_empty() {
        title.to_owned()
    } else if !detail.is_empty() {
        detail.to_owned()
    } else {
        format!("App Store Connect answered {}", response.status)
    };
    if response.status == 401 || response.status == 403 {
        return Err(ConnectFailure::Credentials {
            message: format!(
                "App Store Connect refused the API key ({message}). It needs the App Manager role."
            ),
            status: response.status,
        });
    }
    if response.status == 429 || response.status >= 500 {
        return Err(ConnectFailure::Unavailable(format!(
            "App Store Connect is not responding ({message}). Try again later."
        )));
    }
    Err(ConnectFailure::Invalid { message })
}

/// `checkConnectKey`: formats first, then `GET /v1/apps` filtered by bundle ID and one page of the
/// app's subscription groups and in-app purchases.
async fn check_connect_key(state: &AppState, bundle_id: &str, credentials: &Value) -> Check {
    let Some((key, key_id, issuer)) = connect_credentials(credentials) else {
        let c = credentials;
        let mut missing = Vec::new();
        for (name, field) in [
            ("the .p8 file", "app_store_connect_api_key"),
            ("the key ID", "app_store_connect_api_key_id"),
            ("the issuer ID", "app_store_connect_api_key_issuer"),
        ] {
            let set = c
                .get(field)
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty());
            if !set {
                missing.push(name);
            }
        }
        let list = match missing.split_last() {
            Some((last, [])) => (*last).to_owned(),
            Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
            None => String::new(),
        };
        return check(
            "invalid",
            format!("The App Store Connect API key is incomplete: add {list}."),
        );
    };
    let extra = json!({ "key_id": key_id });
    if !valid_key_id(&key_id) {
        return check_with(
            "invalid",
            format!(
                "The key ID \"{key_id}\" is not an App Store Connect key ID: those are 10 capital \
                 letters and digits, such as 2X9R4HXF34. It is in the file name AuthKey_<key ID>.p8 \
                 and in the Key ID column under Users and Access → Integrations → App Store Connect API."
            ),
            extra,
        );
    }
    if !valid_issuer(&issuer) {
        return check_with(
            "invalid",
            format!(
                "The issuer ID \"{issuer}\" is not an App Store Connect issuer ID: that is a UUID \
                 such as 69a6de70-79a7-47e3-e053-5b8c7c11a4d1, shown above the keys list under \
                 Users and Access → Integrations → App Store Connect API."
            ),
            extra,
        );
    }
    if bundle_id.is_empty() {
        return check_with(
            "invalid",
            "The app has no bundle ID. Add it in App details above, then check the key again.",
            extra,
        );
    }
    let Ok(token) = connect_jwt(&key, &key_id, &issuer, request_now(state)) else {
        return check_with(
            "invalid",
            format!(
                "The App Store Connect API key is not a valid .p8 private key. Upload the \
                 AuthKey_{key_id}.p8 file App Store Connect gave you, unchanged."
            ),
            extra,
        );
    };

    let mut step = "apps";
    let apps_url = format!(
        "{ASC_HOST}/v1/apps?filter%5BbundleId%5D={}&fields%5Bapps%5D=bundleId,name",
        crate::v2::encode_uri_component(bundle_id)
    );
    let found = match connect_send(state, &token, &apps_url).await {
        Ok(body) => body["data"].as_array().and_then(|apps| {
            apps.iter()
                .find(|app| app["attributes"]["bundleId"].as_str() == Some(bundle_id))
                .cloned()
        }),
        Err(error) => return connect_failure(error, &key_id, &extra, step, credentials),
    };
    let Some(found) = found else {
        // The key works (Apple answered 200), so the app is in another team or the bundle ID differs.
        let any = match connect_send(
            state,
            &token,
            &format!("{ASC_HOST}/v1/apps?limit=1&fields%5Bapps%5D=bundleId"),
        )
        .await
        {
            Ok(body) => body,
            Err(error) => return connect_failure(error, &key_id, &extra, step, credentials),
        };
        let total = any["meta"]["paging"]["total"].as_i64().unwrap_or_else(|| {
            any["data"]
                .as_array()
                .map(|list| list.len() as i64)
                .unwrap_or(0)
        });
        let message = if total > 0 {
            format!(
                "Apple accepted key {key_id}, but its team has no app with bundle ID {bundle_id} \
                 (the team has {total} app{}). The key belongs to another team, or the bundle ID in \
                 App details is wrong. Create the key in the App Store Connect team that owns this app.",
                if total == 1 { "" } else { "s" }
            )
        } else {
            format!(
                "Apple accepted key {key_id}, but its team has no apps, so it cannot see bundle ID \
                 {bundle_id}. Create the key in the App Store Connect team that owns this app."
            )
        };
        return check_with("invalid", message, extra);
    };
    step = "products";
    let app_id = crate::v2::encode_uri_component(found["id"].as_str().unwrap_or_default());
    let groups = match connect_send(
        state,
        &token,
        &format!(
            "{ASC_HOST}/v1/apps/{app_id}/subscriptionGroups?limit=1&fields%5BsubscriptionGroups%5D=referenceName"
        ),
    )
    .await
    {
        Ok(body) => body,
        Err(error) => return connect_failure(error, &key_id, &extra, step, credentials),
    };
    let iaps = match connect_send(
        state,
        &token,
        &format!(
            "{ASC_HOST}/v1/apps/{app_id}/inAppPurchasesV2?limit=1&fields%5BinAppPurchases%5D=productId"
        ),
    )
    .await
    {
        Ok(body) => body,
        Err(error) => return connect_failure(error, &key_id, &extra, step, credentials),
    };
    let name = found["attributes"]["name"]
        .as_str()
        .unwrap_or(bundle_id)
        .to_owned();
    let total = |body: &Value| body["meta"]["paging"]["total"].as_i64().unwrap_or(0);
    let groups_total = total(&groups);
    let iaps_total = total(&iaps);
    let mut out = extra;
    out["app_store_app_id"] = found["id"].clone();
    out["app_name"] = json!(name);
    out["subscription_groups"] = json!(groups_total);
    out["in_app_purchases"] = json!(iaps_total);
    check_with(
        "valid",
        format!(
            "Key {key_id} works: it sees {name} (Apple ID {}) and can read its {groups_total} \
             subscription group{} and {iaps_total} in-app purchase{}. Creating products and \
             changing prices needs the {ROLE} role, which Apple checks only when FullRevenue writes.",
            found["id"].as_str().unwrap_or_default(),
            if groups_total == 1 { "" } else { "s" },
            if iaps_total == 1 { "" } else { "s" },
        ),
        out,
    )
}

fn connect_failure(
    failure: ConnectFailure,
    key_id: &str,
    extra: &Value,
    step: &str,
    credentials: &Value,
) -> Check {
    match failure {
        ConnectFailure::Unavailable(message) => check_with("unreachable", message, extra.clone()),
        ConnectFailure::Credentials { message, status } => {
            if status == 0 {
                return check_with(
                    "invalid",
                    format!(
                        "{message} Upload the AuthKey_{key_id}.p8 file App Store Connect gave you, \
                         unchanged."
                    ),
                    extra.clone(),
                );
            }
            if status == 401 {
                let iap_key_id = credentials
                    .get("subscription_key_id")
                    .and_then(Value::as_str)
                    .map(str::trim);
                if iap_key_id == Some(key_id) {
                    return check_with(
                        "invalid",
                        format!(
                            "Key {key_id} is this app's In-App Purchase key, and App Store Connect \
                             does not accept In-App Purchase keys. Create a team key with the {ROLE} \
                             role under Users and Access → Integrations → App Store Connect API."
                        ),
                        extra.clone(),
                    );
                }
                return check_with(
                    "invalid",
                    format!(
                        "Apple did not accept the key (401). The key ID, issuer ID and .p8 file must \
                         belong to one team key: check that the key ID matches the file name \
                         AuthKey_{key_id}.p8, that the issuer ID is the one shown above the team keys \
                         list (not an individual key), and that the key is not revoked. An In-App \
                         Purchase key (SubscriptionKey_….p8) does not work here."
                    ),
                    extra.clone(),
                );
            }
            if status == 403 {
                let message = if step == "apps" {
                    format!(
                        "Apple accepted key {key_id} but refused to list apps (403). Give the key \
                         the {ROLE} role under Users and Access → Integrations → App Store Connect API."
                    )
                } else {
                    format!(
                        "Key {key_id} sees the app but cannot read its subscriptions and in-app \
                         purchases (403). Give the key the {ROLE} role under Users and Access → \
                         Integrations → App Store Connect API."
                    )
                };
                return check_with("invalid", message, extra.clone());
            }
            check_with(
                "invalid",
                format!("App Store Connect refused the check: {message}"),
                extra.clone(),
            )
        }
        ConnectFailure::Invalid { message } => check_with(
            "invalid",
            format!("App Store Connect refused the check: {message}"),
            extra.clone(),
        ),
    }
}

// ---- apply_notification_settings --------------------------------------------------------------

async fn apply_notification_settings(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match apply_notification_settings_answer(&state, &project_id, &app_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// `applyNotificationSettings`: creates or updates the app's notification destination in the
/// developer's Paddle account, saves its id in the credentials and seals its secret key.
///
/// A second call updates the same destination; one Paddle no longer knows (404) is created again.
async fn apply_notification_settings_answer(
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
        "project_configuration:apps:read_write",
    )
    .await?;
    let row = find_app(&client, project_id, app_id).await?;
    if row.app_type != "paddle" {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            "Only Paddle apps can apply notification settings through the store's API.",
        )
        .with_param("app_id"));
    }
    let opened = crate::store_secrets::with_store_secrets(state, row.clone()).map_err(|_| {
        V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "store_error",
            "The Paddle API key could not be opened. Enter it again in the app's settings.",
        )
    })?;
    if !paddle_configured(&row) {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "store_error",
            "Save the Paddle API key first.",
        )
        .with_param("paddle_api_key"));
    }
    let Some(gateway) = state.paddle_gateway() else {
        return Err(V2Error {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            kind: "store_error",
            message: "Paddle could not be reached: this server has no Paddle transport.".to_owned(),
            param: None,
            retryable: true,
        });
    };
    let reader = crate::paddle_client::PaddleReader::for_app(&opened, gateway)
        .map_err(|error| store_error_from_paddle(error, "The Paddle API key is not usable."))?;
    let destination = format!(
        "{}/v1/notifications/paddle/{}",
        crate::setup::api_origin(state, headers, uri),
        row.id
    );
    let body = json!({
        "description": js_slice(&format!("FullRevenue {}", row.name), 100),
        "type": "url",
        "destination": destination,
        "subscribed_events": crate::app_subresources::PADDLE_EVENTS,
        "api_version": 1,
        "include_sensitive_fields": false,
        "traffic_source": "all",
    });
    let existing = opened
        .credentials
        .get("paddle_notification_setting_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let setting = match &existing {
        Some(id) => {
            // A PATCH keeps the saved destination: `type` is immutable, so it is omitted.
            let mut patch = body.as_object().cloned().unwrap_or_default();
            patch.remove("type");
            patch.insert("active".to_owned(), Value::Bool(true));
            let patch = Value::Object(patch);
            match reader.write_notification_setting(&patch, Some(id)).await {
                Ok(setting) => setting,
                // The saved destination was deleted in Paddle: make a new one.
                Err(crate::paddle_client::PaddleFailure::Api(error))
                    if error.kind == fr_stores::paddle::PaddleErrorKind::NotFound =>
                {
                    reader
                        .write_notification_setting(&body, None)
                        .await
                        .map_err(paddle_destination_error)?
                }
                Err(error) => return Err(paddle_destination_error(error)),
            }
        }
        None => reader
            .write_notification_setting(&body, None)
            .await
            .map_err(paddle_destination_error)?,
    };

    // The id goes back into the stored credentials (not the opened copy, which holds the plain
    // key), and the destination's secret key is sealed with the app.
    let mut credentials = row.credentials.as_object().cloned().unwrap_or_default();
    credentials.insert(
        "paddle_notification_setting_id".to_owned(),
        Value::String(setting.id.clone()),
    );
    let mut update: BTreeMap<String, fr_secrets::SecretUpdate> = BTreeMap::new();
    if let Some(secret) = setting.secret() {
        update.insert(
            "paddle_webhook_secret".to_owned(),
            fr_secrets::SecretUpdate::Set(secret.to_owned()),
        );
    }
    let secret_saved = !update.is_empty();
    let sealed = crate::store_secrets::seal_store_secrets(
        "paddle",
        &Value::Object(credentials),
        row.secrets.as_deref(),
        &row.secret_hints,
        &update,
        state
            .store_secret_key()
            .map_err(V2Error::internal)?
            .as_ref(),
    )?;
    client
        .execute(
            "update apps set credentials = $2, secrets = $3, secret_hints = $4 where id = $1",
            &[
                &row.id,
                &sealed.credentials,
                &sealed.secrets,
                &sealed.secret_hints,
            ],
        )
        .await?;

    Ok(json!({
        "object": "notification_settings",
        "app_id": row.id,
        "store": "paddle",
        "notification_setting_id": setting.id,
        "destination": destination,
        "subscribed_events": crate::app_subresources::PADDLE_EVENTS,
        "secret_saved": secret_saved,
    }))
}

/// Paddle's answer to a notification-destination write, in the dashboard's words (`V2Error`s).
fn paddle_destination_error(error: crate::paddle_client::PaddleFailure) -> V2Error {
    use crate::paddle_client::PaddleFailure;
    use fr_stores::paddle::PaddleErrorKind;
    let (message, retryable) = match error {
        PaddleFailure::Api(error) => match error.kind {
            PaddleErrorKind::Credentials => (
                format!(
                    "Paddle refused ({}): {}. The API key needs write access to Notification settings.",
                    error.code_or_status(),
                    error.message
                ),
                false,
            ),
            PaddleErrorKind::Transient => (
                format!("Paddle could not be reached: {}", error.message),
                true,
            ),
            _ => (
                format!("Paddle refused the destination: {}", error.message),
                false,
            ),
        },
        PaddleFailure::NoKey(message) => (message, false),
        PaddleFailure::Sealed => (
            "The Paddle API key could not be opened. Enter it again in the app's settings."
                .to_owned(),
            false,
        ),
    };
    V2Error {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        kind: "store_error",
        message,
        param: None,
        retryable,
    }
}

/// A reader failure before the write (a key that cannot be used): a 422 `store_error`.
fn store_error_from_paddle(error: crate::paddle_client::PaddleFailure, fallback: &str) -> V2Error {
    use crate::paddle_client::PaddleFailure;
    let message = match error {
        PaddleFailure::NoKey(message) => message,
        PaddleFailure::Sealed => {
            "The Paddle API key could not be opened. Enter it again in the app's settings."
                .to_owned()
        }
        PaddleFailure::Api(error) => format!("Paddle refused ({fallback}): {}", error.message),
    };
    V2Error {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        kind: "store_error",
        message,
        param: None,
        retryable: false,
    }
}

/// `String.prototype.slice(0, max)`: UTF-16 code units, as JavaScript counts them.
fn js_slice(value: &str, max: usize) -> String {
    let mut out = String::with_capacity(value.len());
    let mut units = 0usize;
    for ch in value.chars() {
        let width = ch.len_utf16();
        if units + width > max {
            break;
        }
        units += width;
        out.push(ch);
    }
    out
}

/// A random version-4 UUID (`crypto.randomUUID()`), the mass extension's request identifier.
fn uuid_v4() -> String {
    use rand::RngCore;
    let mut bytes = [0_u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

// ---- Mass extensions -------------------------------------------------------------------------

/// `paddleKeyConfigured` (`shapes.ts`): a key in the credentials, or one hinted as sealed.
fn paddle_configured(app: &AppCatalogRow) -> bool {
    app.credentials
        .get("paddle_api_key")
        .and_then(Value::as_str)
        .is_some_and(|key| !key.trim().is_empty())
        || app.secret_hints.get("paddle_api_key").is_some()
}

const REASONS: [(&str, i64); 4] = [
    ("undeclared", 0),
    ("customer_satisfaction", 1),
    ("other", 2),
    ("service_issue_or_outage", 3),
];

/// `appleApp`: an App Store app whose in-app purchase key opens, with an Apple gateway.
async fn apple_app(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    app_id: &str,
) -> Result<AppCatalogRow, V2Error> {
    let app = find_app(client, project_id, app_id).await?;
    if app.app_type != "app_store" && app.app_type != "mac_app_store" {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "unprocessable_entity_error",
            "Mass extensions are only supported for App Store apps.",
        )
        .with_param("app_id"));
    }
    let opened = crate::store_secrets::with_store_secrets(state, app.clone()).map_err(|error| {
        V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "store_error",
            error.to_string(),
        )
    })?;
    let credentials =
        fr_stores::apple::apple_credentials(&opened.credentials, opened.bundle_id.as_deref())
            .map_err(|error| {
                V2Error::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "store_error",
                    error.to_string(),
                )
            })?;
    if credentials.is_none() || state.apple_gateway().is_none() {
        return Err(V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "store_error",
            "Mass extensions need the app's in-app purchase key. Add it in the app's settings.",
        ));
    }
    Ok(opened)
}

/// One mass-extension call, over the deployment's Apple seam.
async fn apple_mass_extend(
    state: &AppState,
    app: &AppCatalogRow,
    environment: &str,
    request: Option<&fr_stores::apple::MassExtendRequest>,
    product_id: &str,
    request_identifier: &str,
) -> Result<Option<Value>, V2Error> {
    let credentials =
        fr_stores::apple::apple_credentials(&app.credentials, app.bundle_id.as_deref())
            .map_err(|error| {
                V2Error::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "store_error",
                    error.to_string(),
                )
            })?
            .expect("checked by apple_app");
    let now = request_now(state);
    let token = fr_stores::apple::app_store_jwt(&credentials, now, &fr_stores::apple::P256Signer)
        .map_err(|_| {
        V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "store_error",
            "The App Store rejected the request: The private key is not a valid .p8 file. \
                 Upload the file App Store Connect gave you, unchanged.",
        )
    })?;
    let env = if environment == "sandbox" {
        fr_stores::apple::AppleEnv::Sandbox
    } else {
        fr_stores::apple::AppleEnv::Production
    };
    let (method, url, body) = match request {
        Some(request) => (
            fr_stores::apple::AppleMethod::Post,
            fr_stores::apple::api::mass_extend_url(env),
            Some(serde_json::to_string(request).unwrap_or_default()),
        ),
        None => (
            fr_stores::apple::AppleMethod::Get,
            fr_stores::apple::api::mass_extend_status_url(env, product_id, request_identifier),
            None,
        ),
    };
    let Some(gateway) = state.apple_gateway() else {
        return Err(V2Error {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            kind: "store_error",
            message: "The App Store could not be reached (no App Store transport is configured). \
                      Try again later."
                .to_owned(),
            param: None,
            retryable: true,
        });
    };
    let response = gateway
        .send(fr_stores::apple::AppleRequest {
            method,
            url,
            bearer_token: token,
            body,
        })
        .await
        .map_err(|_| V2Error {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            kind: "store_error",
            message: "The App Store could not be reached. Try again later.".to_owned(),
            param: None,
            retryable: true,
        })?;
    match response.status {
        404 => Ok(None),
        401 => Err(V2Error {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            kind: "store_error",
            message: "The App Store rejected the in-app purchase key (key_id, issuer_id or \
                      private_key is wrong)."
                .to_owned(),
            param: None,
            retryable: true,
        }),
        status if (200..300).contains(&status) => {
            if response.body.trim().is_empty() {
                Ok(Some(json!({})))
            } else {
                serde_json::from_str(&response.body)
                    .map(Some)
                    .map_err(|_| V2Error {
                        status: StatusCode::UNPROCESSABLE_ENTITY,
                        kind: "store_error",
                        message: "The App Store returned an unreadable response. Try again later."
                            .to_owned(),
                        param: None,
                        retryable: true,
                    })
            }
        }
        status if status >= 500 => Err(V2Error {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            kind: "store_error",
            message: format!("The App Store answered HTTP {status}. Try again later."),
            param: None,
            retryable: true,
        }),
        _ => {
            let parsed: Value = serde_json::from_str(&response.body).unwrap_or_else(|_| json!({}));
            let message = parsed
                .get("errorMessage")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("App Store Server API answered {}", response.status));
            Err(V2Error::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "store_error",
                format!("The App Store rejected the request: {message}"),
            ))
        }
    }
}

async fn mass_extend(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match mass_extend_answer(&state, &project_id, &app_id, &headers, &body).await {
        Ok((status, body)) => (status, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn mass_extend_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<(StatusCode, Value), V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "customer_information:subscriptions:read_write",
    )
    .await?;
    let app = apple_app(state, &client, project_id, app_id).await?;
    let parsed = read_json(body)?;
    let input = parsed
        .as_object()
        .ok_or_else(|| issue("", "Expected object, received null"))?;
    let product_id = required_str(Some(input), "product_id", "product_id")?;
    if utf16_len(product_id) > 200 || product_id.is_empty() {
        return Err(issue(
            "product_id",
            "String must contain at most 200 character(s)",
        ));
    }
    let days = match input.get("extend_by_days") {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(other) => {
            return Err(issue(
                "extend_by_days",
                format!("Expected number, received {}", zod_type(other)),
            ));
        }
        None => return Err(issue("extend_by_days", "Required")),
    };
    if days.fract() != 0.0 || !(1.0..=90.0).contains(&days) {
        return Err(issue(
            "extend_by_days",
            "Number must be less than or equal to 90",
        ));
    }
    let reason = required_str(Some(input), "extend_reason_code", "extend_reason_code")?;
    let Some((reason, reason_code)) = REASONS.iter().find(|(name, _)| *name == reason) else {
        return Err(issue(
            "extend_reason_code",
            "Invalid enum value. Expected 'undeclared' | 'customer_satisfaction' | 'other' | \
             'service_issue_or_outage'",
        ));
    };
    let mut countries: Option<Vec<String>> = None;
    if let Some(value) = input.get("storefront_country_codes") {
        let Some(list) = value.as_array() else {
            return Err(issue(
                "storefront_country_codes",
                format!("Expected array, received {}", zod_type(value)),
            ));
        };
        if list.len() > 200 {
            return Err(issue(
                "storefront_country_codes",
                "Array must contain at most 200 element(s)",
            ));
        }
        let mut codes = Vec::new();
        for (index, item) in list.iter().enumerate() {
            let Some(code) = item.as_str() else {
                return Err(issue(
                    format!("storefront_country_codes.{index}"),
                    format!("Expected string, received {}", zod_type(item)),
                ));
            };
            if code.len() != 3 || !code.chars().all(|c| c.is_ascii_uppercase()) {
                return Err(issue(
                    format!("storefront_country_codes.{index}"),
                    "must be ISO 3166-1 alpha-3 codes such as USA",
                ));
            }
            codes.push(code.to_owned());
        }
        if !codes.is_empty() {
            countries = Some(codes);
        }
    }
    let environment = match input.get("environment") {
        None | Some(Value::Null) => "production",
        Some(Value::String(value)) if value == "production" => "production",
        Some(Value::String(value)) if value == "sandbox" => "sandbox",
        Some(other) => {
            return Err(issue(
                "environment",
                format!(
                    "Invalid enum value. Expected 'production' | 'sandbox', received {}",
                    match other {
                        Value::String(text) => format!("'{text}'"),
                        other => zod_type(other).to_owned(),
                    }
                ),
            ));
        }
    };
    let request_identifier = uuid_v4();
    let request = fr_stores::apple::MassExtendRequest {
        extend_by_days: days as i64,
        extend_reason_code: *reason_code,
        request_identifier: request_identifier.clone(),
        product_id: product_id.to_owned(),
        storefront_country_codes: countries.clone(),
    };
    apple_mass_extend(
        state,
        &app,
        environment,
        Some(&request),
        product_id,
        &request_identifier,
    )
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        json!({
            "object": "subscription_mass_extension",
            "id": request_identifier,
            "app_id": app.id,
            "product_id": product_id,
            "environment": environment,
            "extend_by_days": days as i64,
            "extend_reason_code": reason,
            "storefront_country_codes": countries,
            "complete": false,
            "completed_at": null,
            "succeeded_count": null,
            "failed_count": null,
            "requested_at": request_now(state).timestamp_millis(),
        }),
    ))
}

async fn mass_extend_status(
    State(state): State<AppState>,
    Path((project_id, app_id, request_id)): Path<(String, String, String)>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match mass_extend_status_answer(&state, &project_id, &app_id, &request_id, &headers, &query)
        .await
    {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn mass_extend_status_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    request_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "customer_information:subscriptions:read",
    )
    .await?;
    let app = apple_app(state, &client, project_id, app_id).await?;
    let Some(product_id) = first(query, "product_id") else {
        return Err(V2Error::param("product_id is required.", "product_id"));
    };
    let environment = if first(query, "environment") == Some("sandbox") {
        "sandbox"
    } else {
        "production"
    };
    let Some(status) =
        apple_mass_extend(state, &app, environment, None, product_id, request_id).await?
    else {
        return Err(v2::not_found("Mass extension"));
    };
    let field = |name: &str| -> Value { status.get(name).cloned().unwrap_or(Value::Null) };
    Ok(json!({
        "object": "subscription_mass_extension",
        "id": request_id,
        "app_id": app.id,
        "product_id": product_id,
        "environment": environment,
        "complete": field("complete") == json!(true),
        "completed_at": field("completeDate"),
        "succeeded_count": field("succeededCount"),
        "failed_count": field("failedCount"),
    }))
}

// ---- sample_app -------------------------------------------------------------------------------

async fn sample_app(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match sample_app_answer(&state, &project_id, &app_id, &headers, &uri, &query).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn sample_app_answer(
    state: &AppState,
    project_id: &str,
    app_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    query: &[(String, String)],
) -> Result<Response, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:apps:read",
    )
    .await?;
    let app = find_app(&client, project_id, app_id).await?;
    let offered = crate::sample_apps::sample_platforms_for(&app.app_type);
    let found = first(query, "platform")
        .unwrap_or_else(|| offered.first().map(|platform| platform.key()).unwrap_or(""));
    let platform = crate::sample_apps::SamplePlatform::parse(found);
    let platform = match platform {
        Some(platform) if offered.contains(&platform) => platform,
        _ => {
            return Err(V2Error::param(
                if offered.is_empty() {
                    format!("There is no sample app for {} apps.", app.app_type)
                } else {
                    format!(
                        "platform must be one of {} for {} apps.",
                        offered
                            .iter()
                            .map(|platform| platform.key())
                            .collect::<Vec<_>>()
                            .join(", "),
                        app.app_type
                    )
                },
                "platform",
            ));
        }
    };
    // `ent?.key ?? null`: the project's first entitlement, in creation order.
    let entitlement = fr_db::catalog_v2::entitlements(&client, project_id)
        .await?
        .into_iter()
        .next()
        .map(|entitlement| entitlement.lookup_key);
    let origin = crate::exports::api_origin(state, headers, uri);
    let download = crate::sample_apps::build(&crate::sample_apps::SampleInput {
        platform,
        app_type: &app.app_type,
        app_name: &app.name,
        public_key: &app.public_key,
        server_url: &origin,
        entitlement: entitlement.as_deref(),
        now: state.now(),
    })
    .map_err(V2Error::internal)?;
    let mut response = (StatusCode::OK, download.data).into_response();
    let response_headers = response.headers_mut();
    response_headers.insert(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/zip"),
    );
    response_headers.insert(
        axum::http::header::CONTENT_DISPOSITION,
        axum::http::HeaderValue::from_str(&format!(
            "attachment; filename=\"{}\"",
            download.filename
        ))
        .map_err(V2Error::internal)?,
    );
    response_headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response_headers.insert(
        axum::http::HeaderName::from_static("x-fullrevenue-examples-commit"),
        axum::http::HeaderValue::from_str(&download.commit).map_err(V2Error::internal)?,
    );
    Ok(response)
}

// ---- store_kit_config -------------------------------------------------------------------------

const ISO_TO_STOREKIT: [(&str, &str); 7] = [
    ("P1W", "P1W"),
    ("P1M", "P1M"),
    ("P2M", "P2M"),
    ("P3M", "P3M"),
    ("P6M", "P6M"),
    ("P1Y", "P1Y"),
    ("P1D", "P1D"),
];

fn storekit_period(duration: Option<&str>) -> &'static str {
    match duration {
        Some(duration) => ISO_TO_STOREKIT
            .iter()
            .find(|(iso, _)| *iso == duration)
            .map(|(_, storekit)| *storekit)
            .unwrap_or("P1M"),
        None => "P1M",
    }
}

fn storekit_price(product: &ProductCatalogRow) -> String {
    match product.test_store_price_micros {
        Some(micros) => format!("{:.2}", micros as f64 / 1_000_000.0),
        None => "0.99".to_owned(),
    }
}

fn storekit_name(product: &ProductCatalogRow) -> String {
    product
        .display_name
        .clone()
        .unwrap_or_else(|| product.store_identifier.clone())
}

fn storekit_localizations(product: &ProductCatalogRow) -> Value {
    let text = storekit_name(product);
    json!([{ "description": text, "displayName": text, "locale": "en_US" }])
}

async fn store_kit_config(
    State(state): State<AppState>,
    Path((project_id, app_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match store_kit_config_answer(&state, &project_id, &app_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn store_kit_config_answer(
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
        "project_configuration:apps:read",
    )
    .await?;
    let app = find_app(&client, project_id, app_id).await?;
    if app.app_type != "app_store" && app.app_type != "mac_app_store" {
        return Err(V2Error::param(
            "A StoreKit configuration file is only available for App Store apps.",
            "app_id",
        ));
    }
    let mut products = fr_db::catalog_v2::products(&client, project_id, Some(app_id)).await?;
    products.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.store_identifier.cmp(&b.store_identifier))
    });
    let new_identifier = |prefix: &str, len: usize| -> String {
        crate::apps::random_bytes()
            .map(|bytes| fr_core::ids::new_id(prefix, len, &bytes).to_uppercase())
            .unwrap_or_else(|_| "AAAAAAAA".to_owned())
    };
    let subscriptions: Vec<&ProductCatalogRow> = products
        .iter()
        .filter(|product| product.product_type == "subscription" && product.state == "active")
        .collect();
    let group_id = new_identifier("", 8);
    let contents = json!({
        "identifier": new_identifier("", 8),
        "nonRenewingSubscriptions": [],
        "settings": {},
        "products": products
            .iter()
            .filter(|product| product.product_type != "subscription" && product.state == "active")
            .map(|product| json!({
                "displayPrice": storekit_price(product),
                "familyShareable": false,
                "internalID": new_identifier("", 8),
                "localizations": storekit_localizations(product),
                "productID": product.store_identifier,
                "referenceName": storekit_name(product),
                "type": if product.product_type == "consumable" { "Consumable" } else { "NonConsumable" },
            }))
            .collect::<Vec<_>>(),
        "subscriptionGroups": if subscriptions.is_empty() { Vec::new() } else {
            vec![json!({
                "id": group_id,
                "localizations": [],
                "name": app.name,
                "subscriptions": subscriptions
                    .iter()
                    .enumerate()
                    .map(|(index, product)| json!({
                        "adHocOffers": [],
                        "codeOffers": [],
                        "displayPrice": storekit_price(product),
                        "familyShareable": false,
                        "groupNumber": index + 1,
                        "internalID": new_identifier("", 8),
                        "introductoryOffer": null,
                        "localizations": storekit_localizations(product),
                        "productID": product.store_identifier,
                        "recurringSubscriptionPeriod": storekit_period(product.duration.as_deref()),
                        "referenceName": storekit_name(product),
                        "subscriptionGroupID": group_id,
                        "type": "RecurringSubscription",
                    }))
                    .collect::<Vec<_>>(),
            })]
        },
        "version": { "major": 4, "minor": 0 },
    });
    Ok(json!({ "object": "store_kit_config_file", "contents": contents }))
}

#[cfg(test)]
#[path = "apps_setup_tests.rs"]
mod tests;
