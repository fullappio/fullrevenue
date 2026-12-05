//! Rows behind the OAuth 2.1 authorization server for MCP clients (`routes/oauth.ts`).
//!
//! Sources, ported literally:
//! - `packages/db/src/schema.ts` (`oauth_clients`, `oauth_codes`);
//! - `apps/server/src/routes/oauth.ts` (dynamic client registration, the one-time codes, the token
//!   exchange creating a secret key);
//! - `apps/server/src/services/auth.ts` (`createSecretKey`: 24 random bytes as hex, `sk_…`, the
//!   SHA-256 hash, the seven-character prefix, permissions, the user and OAuth client columns).
//!
//! Only the hash of a code is stored, and the exchange deletes the row it reads, so a code is
//! single use even under two concurrent requests.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One `oauth_clients` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthClientRow {
    pub id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
    pub created_at: DateTime<Utc>,
}

fn client_from_row(row: &Row) -> Result<OAuthClientRow, QueryError> {
    let uris: Value = row.get("redirect_uris");
    let redirect_uris =
        serde_json::from_value::<Vec<String>>(uris).map_err(|source| QueryError::Json {
            table: "oauth_clients",
            column: "redirect_uris",
            source,
        })?;
    Ok(OAuthClientRow {
        id: row.get("id"),
        name: row.get("name"),
        redirect_uris,
        created_at: row.get("created_at"),
    })
}

/// One client by id.
pub async fn client(client: &Client, id: &str) -> Result<Option<OAuthClientRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, name, redirect_uris, created_at from oauth_clients where id = $1 limit 1",
            &[&id],
        )
        .await?;
    row.as_ref().map(client_from_row).transpose()
}

/// Inserts a registered public client.
pub async fn insert_client(
    client: &Client,
    id: &str,
    name: &str,
    redirect_uris: &[String],
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into oauth_clients (id, name, redirect_uris, created_at) values ($1, $2, $3, $4)",
            &[&id, &name, &Value::from(redirect_uris), &now],
        )
        .await?;
    Ok(())
}

/// Updates a client from its metadata document (name and redirect URIs), refreshing `created_at`.
pub async fn update_client(
    client: &Client,
    id: &str,
    name: &str,
    redirect_uris: &[String],
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update oauth_clients set name = $2, redirect_uris = $3, created_at = $4 where id = $1",
            &[&id, &name, &Value::from(redirect_uris), &now],
        )
        .await?;
    Ok(())
}

/// One `oauth_codes` row, as the token exchange reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthCodeRow {
    pub hash: String,
    pub client_id: String,
    pub user_id: String,
    pub project_id: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub scope: String,
    pub permissions: Vec<String>,
    pub resource: Option<String>,
    pub expires_at: DateTime<Utc>,
}

/// A code to store: only its hash.
#[derive(Debug, Clone)]
pub struct NewOAuthCode<'a> {
    pub hash: &'a str,
    pub client_id: &'a str,
    pub user_id: &'a str,
    pub project_id: &'a str,
    pub redirect_uri: &'a str,
    pub code_challenge: &'a str,
    pub scope: &'a str,
    pub permissions: &'a [String],
    pub resource: Option<&'a str>,
    pub expires_at: DateTime<Utc>,
}

/// Stores one authorization code.
pub async fn insert_code(client: &Client, code: &NewOAuthCode<'_>) -> Result<(), QueryError> {
    client
        .execute(
            "insert into oauth_codes (hash, client_id, user_id, project_id, redirect_uri, \
             code_challenge, scope, permissions, resource, expires_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            &[
                &code.hash,
                &code.client_id,
                &code.user_id,
                &code.project_id,
                &code.redirect_uri,
                &code.code_challenge,
                &code.scope,
                &Value::from(code.permissions),
                &code.resource,
                &code.expires_at,
            ],
        )
        .await?;
    Ok(())
}

/// `delete … where hash = $1 and expires_at > now returning *`: the single-use exchange. The row is
/// gone whether or not the rest of the exchange checks out, exactly like the TypeScript.
pub async fn consume_code(
    client: &Client,
    hash: &str,
    now: DateTime<Utc>,
) -> Result<Option<OAuthCodeRow>, QueryError> {
    let row = client
        .query_opt(
            "delete from oauth_codes where hash = $1 and expires_at > $2 \
             returning hash, client_id, user_id, project_id, redirect_uri, code_challenge, \
             scope, permissions, resource, expires_at",
            &[&hash, &now],
        )
        .await?;
    row.map(|row| {
        let permissions: Value = row.get("permissions");
        let permissions = serde_json::from_value::<Vec<String>>(permissions).map_err(|source| {
            QueryError::Json {
                table: "oauth_codes",
                column: "permissions",
                source,
            }
        })?;
        Ok(OAuthCodeRow {
            hash: row.get("hash"),
            client_id: row.get("client_id"),
            user_id: row.get("user_id"),
            project_id: row.get("project_id"),
            redirect_uri: row.get("redirect_uri"),
            code_challenge: row.get("code_challenge"),
            scope: row.get("scope"),
            permissions,
            resource: row.get("resource"),
            expires_at: row.get("expires_at"),
        })
    })
    .transpose()
}

/// The caller's role in a project (`memberships`), or `None` when they are not a member.
pub async fn membership(
    client: &Client,
    user_id: &str,
    project_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select role from memberships where user_id = $1 and project_id = $2 limit 1",
            &[&user_id, &project_id],
        )
        .await?;
    Ok(row.map(|row| row.get("role")))
}

/// `createSecretKey`'s insert: the OAuth access token is an ordinary secret key, revoked with them.
#[allow(clippy::too_many_arguments)]
pub async fn insert_secret_key(
    client: &Client,
    id: &str,
    project_id: &str,
    name: &str,
    hash: &str,
    prefix: &str,
    permissions: &[String],
    user_id: &str,
    oauth_client_id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into api_keys (id, project_id, name, hash, prefix, permissions, \
             created_by_user_id, oauth_client_id) values ($1, $2, $3, $4, $5, $6, $7, $8)",
            &[
                &id,
                &project_id,
                &name,
                &hash,
                &prefix,
                &Value::from(permissions),
                &user_id,
                &oauth_client_id,
            ],
        )
        .await?;
    Ok(())
}
