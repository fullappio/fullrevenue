//! `stripe_connections` rows for "Connect with Stripe" (`services/stripe-connect.ts`).
//!
//! Sources, ported literally: `packages/db/src/schema.ts` (`stripeConnections`) and
//! `apps/server/src/services/stripe-connect.ts` (`connectionOf`, `upsertConnection`, the atomic
//! pending-state consume, `dropConnection`'s row write).
//!
//! The connected account id itself is sealed in `apps.secrets` by `fr-api::store_secrets`; this
//! module only ever stores its SHA-256 hash.

use crate::db::Row;
use chrono::{DateTime, Utc};

use crate::client::Client;
use crate::models::QueryError;

use crate::db::Executor;
use crate::db::Param;
/// One `stripe_connections` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionRow {
    pub app_id: String,
    pub project_id: String,
    pub status: String,
    pub method: Option<String>,
    pub mode: String,
    pub account_hash: Option<String>,
    pub pending_state_hash: Option<String>,
    pub pending_nonce_hash: Option<String>,
    pub pending_until: Option<DateTime<Utc>>,
    pub pending_mode: Option<String>,
    pub redirect_uri: Option<String>,
    pub charges_enabled: Option<bool>,
    pub details_submitted: Option<bool>,
    pub connected_at: Option<DateTime<Utc>>,
    pub connected_by: Option<String>,
    pub disconnected_at: Option<DateTime<Utc>>,
    pub disconnect_reason: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

const COLUMNS: &str = "app_id, project_id, status, method, mode, account_hash, \
     pending_state_hash, pending_nonce_hash, pending_until, pending_mode, redirect_uri, \
     charges_enabled, details_submitted, connected_at, connected_by, disconnected_at, \
     disconnect_reason, created_at, updated_at";

fn from_row(row: &Row) -> ConnectionRow {
    ConnectionRow {
        app_id: row.get("app_id"),
        project_id: row.get("project_id"),
        status: row.get("status"),
        method: row.get("method"),
        mode: row.get("mode"),
        account_hash: row.get("account_hash"),
        pending_state_hash: row.get("pending_state_hash"),
        pending_nonce_hash: row.get("pending_nonce_hash"),
        pending_until: row.get("pending_until"),
        pending_mode: row.get("pending_mode"),
        redirect_uri: row.get("redirect_uri"),
        charges_enabled: row.get("charges_enabled"),
        details_submitted: row.get("details_submitted"),
        connected_at: row.get("connected_at"),
        connected_by: row.get("connected_by"),
        disconnected_at: row.get("disconnected_at"),
        disconnect_reason: row.get("disconnect_reason"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

/// `connectionOf`: the app's connection row, or `None`.
pub async fn connection_of(
    client: &Client,
    app_id: &str,
) -> Result<Option<ConnectionRow>, QueryError> {
    let sql = format!("select {COLUMNS} from stripe_connections where app_id = $1 limit 1");
    let row = client.query_opt(&sql, &[&app_id]).await?;
    Ok(row.as_ref().map(from_row))
}

/// What one upsert writes. Absent fields keep the row's value (`onConflictDoUpdate`'s spread).
#[derive(Debug, Clone, Default)]
pub struct ConnectionSet<'a> {
    pub status: Option<&'a str>,
    pub method: Option<&'a str>,
    pub mode: Option<&'a str>,
    pub account_hash: Option<&'a str>,
    pub pending_state_hash: Option<&'a str>,
    pub pending_nonce_hash: Option<&'a str>,
    pub pending_until: Option<DateTime<Utc>>,
    pub pending_mode: Option<&'a str>,
    pub redirect_uri: Option<&'a str>,
    /// `Some(None)` clears the column (`null`), `Some(Some(v))` sets it.
    pub charges_enabled: Option<Option<bool>>,
    pub details_submitted: Option<Option<bool>>,
    pub connected_at: Option<DateTime<Utc>>,
    pub connected_by: Option<&'a str>,
    pub disconnected_at: Option<DateTime<Utc>>,
    pub disconnect_reason: Option<&'a str>,
    /// `true` clears the pending state columns (`pendingStateHash: null` and its three siblings).
    pub clear_pending: bool,
}

/// `upsertConnection`: insert the app's row or update the fields the caller gave.
pub async fn upsert(
    client: &Client,
    app_id: &str,
    project_id: &str,
    set: &ConnectionSet<'_>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    let mut params: Vec<Box<dyn Param + '_>> =
        vec![Box::new(app_id), Box::new(project_id), Box::new(now)];
    let mut sets: Vec<String> = vec!["updated_at = $3".to_owned()];
    macro_rules! push {
        ($field:ident, $column:expr) => {
            if let Some(value) = set.$field.as_ref() {
                params.push(Box::new(value.clone()));
                sets.push(format!("{} = ${}", $column, params.len()));
            }
        };
    }
    push!(status, "status");
    push!(method, "method");
    push!(mode, "mode");
    push!(account_hash, "account_hash");
    push!(pending_state_hash, "pending_state_hash");
    push!(pending_nonce_hash, "pending_nonce_hash");
    push!(pending_until, "pending_until");
    push!(pending_mode, "pending_mode");
    push!(redirect_uri, "redirect_uri");
    push!(charges_enabled, "charges_enabled");
    push!(details_submitted, "details_submitted");
    push!(connected_at, "connected_at");
    push!(connected_by, "connected_by");
    push!(disconnected_at, "disconnected_at");
    push!(disconnect_reason, "disconnect_reason");
    if set.clear_pending {
        sets.push(
            "pending_state_hash = null, pending_nonce_hash = null, pending_until = null, \
             pending_mode = null"
                .to_owned(),
        );
    }
    // The insert's own values: status, method and mode have defaults, everything else null.
    let mut columns: Vec<&str> = vec!["app_id", "project_id", "created_at", "updated_at"];
    let mut values: Vec<String> = vec![
        "$1".to_owned(),
        "$2".to_owned(),
        "$3".to_owned(),
        "$3".to_owned(),
    ];
    for (column, value) in [
        ("status", set.status),
        ("method", set.method),
        ("mode", set.mode),
        ("account_hash", set.account_hash),
        ("pending_state_hash", set.pending_state_hash),
        ("pending_nonce_hash", set.pending_nonce_hash),
        ("pending_mode", set.pending_mode),
        ("redirect_uri", set.redirect_uri),
        ("connected_by", set.connected_by),
        ("disconnect_reason", set.disconnect_reason),
    ] {
        if let Some(value) = value {
            params.push(Box::new(value));
            columns.push(column);
            values.push(format!("${}", params.len()));
        }
    }
    for (column, value) in [
        ("pending_until", set.pending_until),
        ("connected_at", set.connected_at),
        ("disconnected_at", set.disconnected_at),
    ] {
        if value.is_some() {
            params.push(Box::new(value));
            columns.push(column);
            values.push(format!("${}", params.len()));
        }
    }
    for (column, value) in [
        ("charges_enabled", set.charges_enabled),
        ("details_submitted", set.details_submitted),
    ] {
        if value.is_some() {
            params.push(Box::new(value));
            columns.push(column);
            values.push(format!("${}", params.len()));
        }
    }
    let sql = format!(
        "insert into stripe_connections ({}) values ({}) \
         on conflict (app_id) do update set {}",
        columns.join(", "),
        values.join(", "),
        sets.join(", ")
    );
    let refs: Vec<&dyn Param> = params.iter().map(|value| &**value).collect();
    client.execute(&sql, &refs).await?;
    Ok(())
}

/// Consumes the pending state atomically: of two requests with the same state, one updates a row.
pub async fn consume_pending(
    client: &Client,
    app_id: &str,
    state_hash: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let updated = client
        .execute(
            "update stripe_connections set pending_state_hash = null, pending_nonce_hash = null, \
             pending_until = null, pending_mode = null, updated_at = $3 \
             where app_id = $1 and pending_state_hash = $2",
            &[&app_id, &state_hash, &now],
        )
        .await?;
    Ok(updated > 0)
}

/// `dropConnection`'s row write: disconnected, the hash gone, the reason and the time kept.
pub async fn drop_connection(
    client: &Client,
    app_id: &str,
    reason: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update stripe_connections set status = 'disconnected', account_hash = null, \
             disconnected_at = $2, disconnect_reason = $3, charges_enabled = null, \
             details_submitted = null, updated_at = $2 where app_id = $1",
            &[&app_id, &now, &reason],
        )
        .await?;
    Ok(())
}

/// `saveConnection`'s app write: the sealed secrets and the mode, with the credentials status reset
/// by `dropConnection` when an account is forgotten.
pub async fn save_app_secrets(
    client: &Client,
    app_id: &str,
    secrets: Option<&str>,
    secret_hints: &serde_json::Value,
    credentials: &serde_json::Value,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update apps set secrets = $2, secret_hints = $3, credentials = $4, \
             credentials_status = 'ok', credentials_error = null, credentials_checked_at = $5 \
             where id = $1",
            &[&app_id, &secrets, secret_hints, credentials, &now],
        )
        .await?;
    Ok(())
}

/// `dropConnection`'s app write: no account and no mode, the credentials status cleared.
pub async fn clear_app_connection(
    client: &Client,
    app_id: &str,
    secrets: Option<&str>,
    secret_hints: &serde_json::Value,
    credentials: &serde_json::Value,
) -> Result<(), QueryError> {
    client
        .execute(
            "update apps set secrets = $2, secret_hints = $3, credentials = $4, \
             credentials_status = null, credentials_error = null, credentials_checked_at = null \
             where id = $1",
            &[&app_id, &secrets, secret_hints, credentials],
        )
        .await?;
    Ok(())
}
