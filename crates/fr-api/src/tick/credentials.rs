//! The tick's store credentials re-check (`recheckDueCredentials` in
//! `services/credential-health.ts`): failing apps every hour, apps never checked or not checked for
//! a day, at most [`CREDENTIALS_PER_RUN`] checks per run. The check itself is the dashboard's
//! ([`crate::v2::apps_setup::check_store_credentials`]), which asks the store one harmless question
//! through the deployment's transports.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::AppState;
use crate::v2::apps_setup::{Check, check_store_credentials, record_credential_check};

/// Checks per run (`limit = 10`).
pub(crate) const CREDENTIALS_PER_RUN: usize = 10;

/// `hasAppleKey`: a `.p8` key is saved under either name.
fn has_apple_key(credentials: &Value) -> bool {
    ["subscription_private_key", "private_key"]
        .iter()
        .any(|key| {
            credentials
                .get(*key)
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty())
        })
}

/// `rokuKeyOf`.
fn has_roku_key(credentials: &Value) -> bool {
    credentials
        .get("roku_api_key")
        .and_then(Value::as_str)
        .is_some_and(|text| !text.trim().is_empty())
}

/// Whether the app has credentials of its store to check (after its secrets are opened).
fn configured(app: &fr_db::catalog_v2::AppCatalogRow) -> bool {
    let credentials = &app.credentials;
    match app.app_type.as_str() {
        "play_store" => fr_stores::google::api::has_service_account(credentials),
        "amazon" => fr_stores::amazon::api::shared_secret_of(credentials).is_some(),
        "stripe" => fr_stores::stripe::api::stripe_key_of(credentials).is_some(),
        "paddle" => fr_stores::paddle::api::paddle_key_of(credentials).is_some(),
        "roku" => has_roku_key(credentials),
        "galaxy" => fr_stores::galaxy::api::has_service_account(credentials),
        _ => has_apple_key(credentials),
    }
}

/// `recheckDueCredentials`: returns how many apps were checked.
pub(crate) async fn recheck_due_credentials(
    state: &AppState,
    client: &fr_db::Client,
    now: DateTime<Utc>,
    limit: usize,
) -> Result<usize, String> {
    let due = fr_db::catalog_v2::apps_due_credential_check(client, now, (limit * 3) as i64)
        .await
        .map_err(|error| error.to_string())?;
    let mut checked = 0;
    for row in due {
        if checked >= limit {
            break;
        }
        let app_id = row.id.clone();
        let app = match crate::store_secrets::with_store_secrets(state, row) {
            Ok(app) => app,
            Err(error) => {
                let result = Check {
                    status: "invalid",
                    message: error.to_string(),
                    extra: Value::Null,
                };
                record_credential_check(client, &app_id, &result, now)
                    .await
                    .map_err(|error| error.message)?;
                continue;
            }
        };
        if !configured(&app) {
            fr_db::catalog_v2::clear_credentials_status(client, &app.id, now)
                .await
                .map_err(|error| error.to_string())?;
            continue;
        }
        checked += 1;
        let result = check_store_credentials(state, &app).await;
        record_credential_check(client, &app.id, &result, now)
            .await
            .map_err(|error| error.message)?;
    }
    Ok(checked)
}
