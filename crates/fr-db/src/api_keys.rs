//! `api_keys` reads and writes behind the dashboard's API keys page.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/extensions.ts` (`GET /v2/projects/:project_id/api_keys`,
//!   `POST` through `createSecretKey`, `DELETE …/:key_id`, `keyShape`);
//! - `apps/server/src/services/auth.ts` (`createSecretKey`: `<prefix>_<hex>` id, SHA-256 hash,
//!   seven-character prefix, permissions, no `created_at`, so the column default applies);
//! - `apps/server/src/routes/v2/index.ts` (`last_used_at` recorded at most once a minute per key).
//!
//! Only the hash is stored: the plaintext key is built by the caller (fr-api) and never read back,
//! exactly like `createSecretKey` returning `{ id, key }` once.

use crate::db::Row;
use chrono::{DateTime, Duration, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One `api_keys` row as `keyShape` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeyListRow {
    pub id: String,
    pub name: String,
    pub prefix: String,
    pub permissions: Vec<String>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// A key to insert. `created_at` is left to the column default, like `createSecretKey`.
#[derive(Debug, Clone, Copy)]
pub struct NewApiKey<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub name: &'a str,
    pub hash: &'a str,
    pub prefix: &'a str,
    pub permissions: &'a [String],
}

const COLUMNS: &str = "id, name, prefix, permissions, last_used_at, created_at";

fn from_row(row: &Row) -> Result<ApiKeyListRow, QueryError> {
    let permissions: Value = row.get("permissions");
    let permissions =
        serde_json::from_value::<Vec<String>>(permissions).map_err(|source| QueryError::Json {
            table: "api_keys",
            column: "permissions",
            source,
        })?;
    Ok(ApiKeyListRow {
        id: row.get("id"),
        name: row.get("name"),
        prefix: row.get("prefix"),
        permissions,
        last_used_at: row.get("last_used_at"),
        created_at: row.get("created_at"),
    })
}

/// The project's keys, oldest first (the in-memory `paginate` re-sorts anyway).
pub async fn list(client: &Client, project_id: &str) -> Result<Vec<ApiKeyListRow>, QueryError> {
    let sql =
        format!("select {COLUMNS} from api_keys where project_id = $1 order by created_at, id");
    let rows = client.query(&sql, &[&project_id]).await?;
    rows.iter().map(from_row).collect()
}

/// One key of the project, or `None` when the id is missing or belongs to another project.
pub async fn find(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<ApiKeyListRow>, QueryError> {
    let sql = format!("select {COLUMNS} from api_keys where project_id = $1 and id = $2 limit 1");
    let row = client.query_opt(&sql, &[&project_id, &id]).await?;
    row.as_ref().map(from_row).transpose()
}

/// Inserts one key (only its hash). `created_at`, `version` and `last_used_at` take their defaults.
pub async fn insert(client: &Client, key: &NewApiKey<'_>) -> Result<(), QueryError> {
    let permissions = Value::Array(key.permissions.iter().cloned().map(Value::String).collect());
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix, permissions, \
             created_by_user_id, oauth_client_id) values ($1, $2, $3, $4, $5, $6, null, null)",
            &[
                &key.id,
                &key.project_id,
                &key.name,
                &key.hash,
                &key.prefix,
                &permissions,
            ],
        )
        .await?;
    Ok(())
}

/// Deletes one key of the project; `true` when a row went away.
pub async fn delete(client: &Client, project_id: &str, id: &str) -> Result<bool, QueryError> {
    let deleted = client
        .execute(
            "delete from api_keys where project_id = $1 and id = $2",
            &[&project_id, &id],
        )
        .await?;
    Ok(deleted > 0)
}

/// `lastUsedAt` bookkeeping: records `now`, but only when it is null or more than a minute old.
pub async fn touch_last_used(
    client: &Client,
    id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update api_keys set last_used_at = $2 \
             where id = $1 and (last_used_at is null or last_used_at < $3)",
            &[&id, &now, &(now - Duration::minutes(1))],
        )
        .await?;
    Ok(())
}

/// `users.email_verified_at`, read by the Cloud rule that secret keys need a confirmed address.
pub async fn email_verified_at(
    client: &Client,
    user_id: &str,
) -> Result<Option<DateTime<Utc>>, QueryError> {
    let row = client
        .query_opt(
            "select email_verified_at from users where id = $1 limit 1",
            &[&user_id],
        )
        .await?;
    Ok(row.and_then(|row| row.get::<_, Option<DateTime<Utc>>>("email_verified_at")))
}
