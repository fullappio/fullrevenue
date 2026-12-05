//! `apps` writes behind the dashboard's "Add an app" dialog.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/apps.ts` (`POST /v2/projects/:project_id/apps`, the insert's column
//!   list, `GET …/:app_id/public_api_keys`, `DELETE …/:app_id`);
//! - `packages/db/src/schema.ts` (`apps`).
//!
//! Secrets are sealed in `apps.secrets` by `fr-api::store_secrets` (the `services/store-secrets.ts`
//! port). This module writes the sealed text and its hints, and never a plain secret in
//! `credentials`.

use crate::client::Client;
use crate::db::Executor;
use crate::db::Param;
use crate::models::QueryError;
use chrono::{DateTime, Utc};
use serde_json::Value;

/// One new `apps` row. The id, public key and creation time are the caller's, exactly like
/// `apps.ts` building them from `newId`, `KEY_PREFIX` + random bytes and `deps.now()`.
#[derive(Debug, Clone, Copy)]
pub struct NewApp<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub name: &'a str,
    pub app_type: &'a str,
    /// `bundle_id` / `package_name`, when the store has one.
    pub bundle_id: Option<&'a str>,
    pub public_key: &'a str,
    /// The store settings that are not secret (`apps.credentials`).
    pub credentials: &'a Value,
    /// `apps.secrets`: the sealed map, or `None` when the store has no secret.
    pub secrets: Option<&'a str>,
    /// `apps.secret_hints`: one display hint per sealed field.
    pub secret_hints: &'a Value,
    pub notification_forward_url: Option<&'a str>,
    pub created_at: DateTime<Utc>,
}

/// Inserts one app with its sealed secrets and hints.
pub async fn insert(client: &Client, app: &NewApp<'_>) -> Result<(), QueryError> {
    client
        .execute(
            "insert into apps (id, project_id, name, type, bundle_id, public_key, credentials, \
             secrets, secret_hints, notification_forward_url, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            &[
                &app.id,
                &app.project_id,
                &app.name,
                &app.app_type,
                &app.bundle_id,
                &app.public_key,
                &app.credentials,
                &app.secrets,
                &app.secret_hints,
                &app.notification_forward_url,
                &app.created_at,
            ],
        )
        .await?;
    Ok(())
}

/// Deletes one app of the project; `true` when a row went away. Products, listings and other
/// app-owned rows go with it through the foreign keys' `on delete cascade`; purchases that keep
/// their history have their `app_id` set to null, like the TypeScript's single delete.
pub async fn delete(client: &Client, project_id: &str, id: &str) -> Result<bool, QueryError> {
    let deleted = client
        .execute(
            "delete from apps where project_id = $1 and id = $2",
            &[&project_id, &id],
        )
        .await?;
    Ok(deleted > 0)
}

/// The columns `POST …/apps/{id}` may touch, all `None` meaning "leave it alone".
#[derive(Debug, Clone, Default)]
pub struct AppUpdate<'a> {
    pub name: Option<&'a str>,
    pub bundle_id: Option<&'a str>,
    /// `Some(None)` turns the forward URL off (SQL NULL).
    pub notification_forward_url: Option<Option<&'a str>>,
    /// The merged credentials, always written by the TypeScript.
    pub credentials: &'a Value,
    /// The re-sealed map and its hints, only when a secret changed (`None` keeps the columns).
    pub secrets: Option<&'a str>,
    pub secret_hints: Option<&'a Value>,
    /// `true` makes the next tick check the credentials with the store again.
    pub recheck: bool,
}

/// Applies an update; the caller re-reads the app for its answer (`returning *` is not decoded here:
/// the API's `AppCatalogRow` read is the single row shape).
pub async fn apply_update(
    client: &Client,
    project_id: &str,
    id: &str,
    update: &AppUpdate<'_>,
) -> Result<bool, QueryError> {
    // `db.update(schema.apps).set({…})`: the update route's write.
    let name = update.name;
    let bundle_id = update.bundle_id;
    let forward = update.notification_forward_url;
    let credentials = update.credentials;
    let secrets = update.secrets;
    let secret_hints = update.secret_hints;

    let mut sets: Vec<String> = Vec::new();
    let mut params: Vec<&dyn Param> = Vec::new();
    if name.is_some() {
        params.push(&name);
        sets.push(format!("name = ${}", params.len()));
    }
    if bundle_id.is_some() {
        params.push(&bundle_id);
        sets.push(format!("bundle_id = ${}", params.len()));
    }
    if let Some(forward) = forward.as_ref() {
        params.push(forward);
        sets.push(format!("notification_forward_url = ${}", params.len()));
    }
    params.push(&credentials);
    sets.push(format!("credentials = ${}", params.len()));
    if let Some(secrets) = secrets.as_ref() {
        params.push(secrets);
        sets.push(format!("secrets = ${}", params.len()));
    }
    if let Some(secret_hints) = secret_hints.as_ref() {
        params.push(secret_hints);
        sets.push(format!("secret_hints = ${}", params.len()));
    }
    if update.recheck {
        sets.push("credentials_checked_at = null".to_owned());
    }
    params.push(&project_id);
    let project = params.len();
    params.push(&id);
    let app_id = params.len();
    let updated = client
        .execute(
            &format!(
                "update apps set {} where project_id = ${project} and id = ${app_id}",
                sets.join(", ")
            ),
            &params,
        )
        .await?;
    Ok(updated > 0)
}
