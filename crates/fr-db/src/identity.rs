//! `identity_sessions` and `subscriber_tokens` rows for the Auth token routes
//! (`POST /auth/token`, `POST /auth/revoke` and their `/v1` twins).
//!
//! Sources, ported literally: `apps/server/src/services/identity/sessions.ts` (`refresh`,
//! `revoke`, `endSession`, the refresh rotation and its replay rule) and
//! `packages/db/src/schema.ts` (`identitySessions`, `subscriberTokens`).
//!
//! The access and ID tokens are signed by `fr-api`; this module stores their hash, rotates the
//! refresh token once, and ends a session together with every access token it issued.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::db::{Statement, Value as DbValue};
use crate::models::QueryError;

/// One `identity_sessions` row, as the refresh path reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentitySessionRow {
    pub id: String,
    pub project_id: String,
    pub app_id: String,
    pub app_user_id: String,
    pub provider_id: Option<String>,
    pub subject: Option<String>,
    pub method: String,
    pub refresh_hash: String,
    pub previous_refresh_hash: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

const SESSION_COLUMNS: &str = "id, project_id, app_id, app_user_id, provider_id, subject, \
     method, refresh_hash, previous_refresh_hash, expires_at, revoked_at, last_used_at, created_at";

fn session_from_row(row: &Row) -> IdentitySessionRow {
    IdentitySessionRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        app_id: row.get("app_id"),
        app_user_id: row.get("app_user_id"),
        provider_id: row.get("provider_id"),
        subject: row.get("subject"),
        method: row.get("method"),
        refresh_hash: row.get("refresh_hash"),
        previous_refresh_hash: row.get("previous_refresh_hash"),
        expires_at: row.get("expires_at"),
        revoked_at: row.get("revoked_at"),
        last_used_at: row.get("last_used_at"),
        created_at: row.get("created_at"),
    }
}

/// `signIn`'s `db.insert(schema.identitySessions)` row: a refresh token's hash and the sign-in
/// that issued it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSession<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub app_user_id: &'a str,
    pub provider_id: Option<&'a str>,
    pub subject: Option<&'a str>,
    pub method: &'a str,
    pub refresh_hash: &'a str,
    pub expires_at: DateTime<Utc>,
    pub last_used_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// `signIn`'s session insert: the refresh token is stored only as its hash.
pub async fn insert_session(client: &Client, session: &NewSession<'_>) -> Result<(), QueryError> {
    client
        .execute(
            "insert into identity_sessions (id, project_id, app_id, app_user_id, provider_id, \
             subject, method, refresh_hash, expires_at, last_used_at, created_at) values \
             ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            &[
                &session.id,
                &session.project_id,
                &session.app_id,
                &session.app_user_id,
                &session.provider_id,
                &session.subject,
                &session.method,
                &session.refresh_hash,
                &session.expires_at,
                &session.last_used_at,
                &session.created_at,
            ],
        )
        .await?;
    Ok(())
}

/// The session a refresh token's hash belongs to.
pub async fn session_by_refresh(
    client: &Client,
    refresh_hash: &str,
) -> Result<Option<IdentitySessionRow>, QueryError> {
    let sql =
        format!("select {SESSION_COLUMNS} from identity_sessions where refresh_hash = $1 limit 1");
    let row = client.query_opt(&sql, &[&refresh_hash]).await?;
    Ok(row.as_ref().map(session_from_row))
}

/// The session that rotated away from this refresh hash (a replay).
pub async fn session_by_previous_refresh(
    client: &Client,
    refresh_hash: &str,
) -> Result<Option<IdentitySessionRow>, QueryError> {
    let sql = format!(
        "select {SESSION_COLUMNS} from identity_sessions where previous_refresh_hash = $1 limit 1"
    );
    let row = client.query_opt(&sql, &[&refresh_hash]).await?;
    Ok(row.as_ref().map(session_from_row))
}

/// Rotates the refresh token once: the winner updates the row, a concurrent refresh updates none.
pub async fn rotate_refresh(
    client: &Client,
    session_id: &str,
    current_hash: &str,
    next_hash: &str,
    expires_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let updated = client
        .execute(
            "update identity_sessions set refresh_hash = $3, previous_refresh_hash = $2, \
             last_used_at = $4, expires_at = $5 where id = $1 and refresh_hash = $2 \
             and revoked_at is null",
            &[&session_id, &current_hash, &next_hash, &now, &expires_at],
        )
        .await?;
    Ok(updated > 0)
}

/// Ends a session: refresh refused from now on, and every access token it issued stops working.
///
/// One [`Executor::batch`]: a session revoked without its tokens deleted would keep answering with
/// access tokens, and D1 has no interactive transaction.
pub async fn end_session(
    client: &Client,
    session_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .batch(&[
            Statement::new(
                "update identity_sessions set revoked_at = $2 where id = $1 \
                 and revoked_at is null",
                [
                    DbValue::Text(session_id.to_owned()),
                    DbValue::Timestamp(now),
                ],
            ),
            Statement::new(
                "delete from subscriber_tokens where session_id = $1",
                [DbValue::Text(session_id.to_owned())],
            ),
        ])
        .await?;
    Ok(())
}

/// One new access token's row (`mint`'s `subscriberTokens` insert).
#[derive(Debug, Clone)]
pub struct NewSubscriberToken<'a> {
    pub hash: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub app_user_id: &'a str,
    pub session_id: &'a str,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// Stores an access token's hash.
pub async fn insert_subscriber_token(
    client: &Client,
    token: &NewSubscriberToken<'_>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into subscriber_tokens (hash, project_id, app_id, app_user_id, session_id, \
             expires_at, created_at) values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &token.hash,
                &token.project_id,
                &token.app_id,
                &token.app_user_id,
                &token.session_id,
                &token.expires_at,
                &token.created_at,
            ],
        )
        .await?;
    Ok(())
}

/// `revoke` of an access token: delete the hash for this app. True when a row went away.
pub async fn delete_subscriber_token(
    client: &Client,
    hash: &str,
    app_id: &str,
) -> Result<bool, QueryError> {
    let deleted = client
        .execute(
            "delete from subscriber_tokens where hash = $1 and app_id = $2",
            &[&hash, &app_id],
        )
        .await?;
    Ok(deleted > 0)
}

/// The project's `auth_settings` document (`{}` when null).
pub async fn auth_settings(client: &Client, project_id: &str) -> Result<Value, QueryError> {
    let row = client
        .query_opt(
            "select auth_settings from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row
        .and_then(|row| row.get::<_, Option<Value>>("auth_settings"))
        .unwrap_or_else(|| Value::Object(Default::default())))
}

/// Whether the provider the session signed in with is still enabled.
pub async fn provider_enabled(
    client: &Client,
    provider_id: &str,
) -> Result<Option<bool>, QueryError> {
    let row = client
        .query_opt(
            "select enabled from auth_providers where id = $1 limit 1",
            &[&provider_id],
        )
        .await?;
    Ok(row.map(|row| row.get("enabled")))
}

/// Sessions of the project expired more than a day ago go with their tokens (`signIn`'s cleanup).
pub async fn delete_stale_sessions(
    client: &Client,
    project_id: &str,
    before: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from identity_sessions where project_id = $1 and expires_at < $2",
            &[&project_id, &before],
        )
        .await?;
    Ok(())
}
