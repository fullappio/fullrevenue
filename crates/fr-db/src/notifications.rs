//! Rows of `store_notifications` and the app bookkeeping store notifications write.
//!
//! Sources: `apps/server/src/stores/apple/notifications.ts` (the insert, the classification update,
//! the error and processed timestamps, `apps.last_notification_at`) and
//! `apps/server/src/stores/rejected.ts` (a rejected request is a row with `rejected = true`, an
//! error prefixed `rejected:` and a processed time).
//!
//! The TypeScript gives every delivery a random `ntf_…` id, so Apple's retries add rows. Here the id
//! of a notification that names its `notificationUUID` is derived from `(app, uuid)`: the primary
//! key then keeps one row per Apple notification, a replay of a processed one is acknowledged
//! without applying it again, and a replay of a failed one is processed again (Apple only stops
//! retrying after a 2xx). A payload without a UUID keeps the TypeScript's random id.
//!
//! No migration is involved: `store_notifications.id` is already a text primary key.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One notification request to record, before its type is known.
#[derive(Debug, Clone, Copy)]
pub struct NewNotification<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub store: &'a str,
    pub body: &'a str,
    pub received_at: DateTime<Utc>,
}

/// What [`record`] found under the notification's id.
///
/// The TypeScript forwards a store notification (`apps.notification_forward_url`) only when its
/// insert added a row (`inserted.length`), so a new row and a retried one are told apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    /// The insert added a new row: process the notification, and forward it when the app forwards.
    Inserted,
    /// A row already existed but was not processed (a failed attempt, reset in place by [`record`]
    /// and [`crate::stripe::record_stripe`]), or it went away between the insert and the read:
    /// process the notification again, but do not forward it a second time.
    Retried,
    /// The same notification was already processed successfully: acknowledge it without applying it
    /// a second time.
    AlreadyProcessed,
}

/// Records the raw request, or says a successful attempt already handled this notification.
///
/// `on conflict do nothing` makes Apple's retries contend on the primary key instead of adding a
/// row. A row left failed (`error` set, no `processed_at`) is reset in place and processed again;
/// its `forward_status` is kept (the TypeScript never clears it).
pub async fn record(client: &Client, n: &NewNotification<'_>) -> Result<Recorded, QueryError> {
    let inserted = client
        .query(
            "insert into store_notifications (id, project_id, app_id, store, body, created_at) \
             values ($1, $2, $3, $4, $5, $6) \
             on conflict (id) do nothing returning id",
            &[
                &n.id,
                &n.project_id,
                &n.app_id,
                &n.store,
                &n.body,
                &n.received_at,
            ],
        )
        .await?;
    if !inserted.is_empty() {
        return Ok(Recorded::Inserted);
    }
    let Some(row) = client
        .query_opt(
            "select processed_at, error from store_notifications where id = $1",
            &[&n.id],
        )
        .await?
    else {
        // The row went away between the insert and the read (the tick prunes old rows): process the
        // notification anyway. Its classification and processed time then update no row, which is
        // the same trade the TypeScript makes when a row disappears under a request.
        return Ok(Recorded::Retried);
    };
    let processed: Option<DateTime<Utc>> = row.get("processed_at");
    let error: Option<String> = row.get("error");
    if processed.is_some() && error.is_none() {
        return Ok(Recorded::AlreadyProcessed);
    }
    client
        .execute(
            "update store_notifications set body = $2, created_at = $3, type = null, \
             subtype = null, environment = null, processed_at = null, error = null, \
             rejected = false where id = $1",
            &[&n.id, &n.body, &n.received_at],
        )
        .await?;
    Ok(Recorded::Retried)
}

/// [`record`] with the Google Play duplicate rule: Pub/Sub redelivers a message id, and a delivery
/// that already reached `processed_at` is answered `duplicate` even when it recorded an error (an
/// invalid purchase token under push authentication is a final answer, not a retry).
///
/// The TypeScript inserts `type`/`subtype` with the row and leaves an unprocessed row as it was on a
/// redelivery; this records the raw body first and lets the caller classify it. A row already
/// processed with an error is therefore not reset.
pub async fn record_google(
    client: &Client,
    n: &NewNotification<'_>,
) -> Result<Recorded, QueryError> {
    let inserted = client
        .query(
            "insert into store_notifications (id, project_id, app_id, store, body, created_at) \
             values ($1, $2, $3, $4, $5, $6) \
             on conflict (id) do nothing returning id",
            &[
                &n.id,
                &n.project_id,
                &n.app_id,
                &n.store,
                &n.body,
                &n.received_at,
            ],
        )
        .await?;
    if !inserted.is_empty() {
        return Ok(Recorded::Inserted);
    }
    let Some(row) = client
        .query_opt(
            "select processed_at from store_notifications where id = $1",
            &[&n.id],
        )
        .await?
    else {
        // The tick pruned the row between the insert and this read: process it anyway.
        return Ok(Recorded::Retried);
    };
    let processed: Option<DateTime<Utc>> = row.get("processed_at");
    Ok(if processed.is_some() {
        Recorded::AlreadyProcessed
    } else {
        Recorded::Retried
    })
}

/// The Google notification's finishing update: `finish({ processedAt, error: null, environment })`.
pub async fn finish(
    client: &Client,
    id: &str,
    processed_at: DateTime<Utc>,
    environment: Option<&str>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update store_notifications set processed_at = $2, error = null, environment = $3 \
             where id = $1",
            &[&id, &processed_at, &environment],
        )
        .await?;
    Ok(())
}

/// `demoteToRejected`: turns a stored row into a rejected request under a fresh rejected id.
pub async fn demote_rejected(
    client: &Client,
    id: &str,
    rejected_id: &str,
    error: &str,
    at: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update store_notifications set id = $2, rejected = true, error = $3, \
             processed_at = $4 where id = $1",
            &[&id, &rejected_id, &error, &at],
        )
        .await?;
    Ok(())
}

/// Removes a notification row (a rejected request over its rate limit is simply dropped).
pub async fn delete(client: &Client, id: &str) -> Result<(), QueryError> {
    client
        .execute("delete from store_notifications where id = $1", &[&id])
        .await?;
    Ok(())
}

/// One rejected request (`logRejected` in `stores/rejected.ts`).
#[derive(Debug, Clone, Copy)]
pub struct RejectedNotification<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub store: &'a str,
    /// The event type the body claimed, for a request that parsed far enough (`logRejected`'s `type`).
    pub notification_type: Option<&'a str>,
    /// The object the body claimed (`data.object.id`).
    pub subtype: Option<&'a str>,
    /// Already truncated to the TypeScript's 64 000 UTF-16 units.
    pub body: &'a str,
    pub received_at: DateTime<Utc>,
    /// The stored error, prefixed `rejected: `.
    pub error: &'a str,
}

/// Keeps a request that failed authentication, so the app's settings can show it.
pub async fn insert_rejected(
    client: &Client,
    r: &RejectedNotification<'_>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into store_notifications (id, project_id, app_id, store, type, subtype, body, \
             processed_at, error, rejected, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, true, $8)",
            &[
                &r.id,
                &r.project_id,
                &r.app_id,
                &r.store,
                &r.notification_type,
                &r.subtype,
                &r.body,
                &r.received_at,
                &r.error,
            ],
        )
        .await?;
    Ok(())
}

/// Stores `type`, `subtype` and the lower-cased environment once the payload is verified.
pub async fn classify(
    client: &Client,
    id: &str,
    notification_type: &str,
    subtype: Option<&str>,
    environment: Option<&str>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update store_notifications set type = $2, subtype = $3, environment = $4 \
             where id = $1",
            &[&id, &notification_type, &subtype, &environment],
        )
        .await?;
    Ok(())
}

/// Stops a row at `processed_at` (the TypeScript's `processedAt` update).
pub async fn mark_processed(
    client: &Client,
    id: &str,
    processed_at: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update store_notifications set processed_at = $2 where id = $1",
            &[&id, &processed_at],
        )
        .await?;
    Ok(())
}

/// Records the answer of a forwarded notification: the HTTP status the forward URL answered, or 0
/// for no answer (a network error, a timeout, or a URL the outbound guard refused).
pub async fn set_forward_status(client: &Client, id: &str, status: i32) -> Result<(), QueryError> {
    client
        .execute(
            "update store_notifications set forward_status = $2 where id = $1",
            &[&id, &status],
        )
        .await?;
    Ok(())
}

/// Records why a verified notification could not be applied (a 400 or a 500).
pub async fn set_error(client: &Client, id: &str, error: &str) -> Result<(), QueryError> {
    client
        .execute(
            "update store_notifications set error = $2 where id = $1",
            &[&id, &error],
        )
        .await?;
    Ok(())
}

/// `apps.last_notification_at = now` when a notification concerned a purchase we know.
pub async fn touch_app_last_notification(
    client: &Client,
    app_id: &str,
    at: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update apps set last_notification_at = $2 where id = $1",
            &[&app_id, &at],
        )
        .await?;
    Ok(())
}

/// The store settings a notification route reads from `apps`: the identifiers that are not secret
/// (`apps.credentials`) and the sealed map (`apps.secrets`), opened in memory by `fr-api` before a
/// store call needs a key.
#[derive(Debug, Clone, PartialEq)]
pub struct NotificationAppRow {
    pub id: String,
    pub project_id: String,
    /// `app_store` or `mac_app_store`; the caller refuses anything else.
    pub app_type: String,
    pub bundle_id: Option<String>,
    /// `apps.credentials` (jsonb): never holds a sealed secret.
    pub credentials: Value,
    /// `apps.secrets`: `v1:<key id>:…` or `plain:…`. Never leaves the server.
    pub secrets: Option<String>,
    /// `apps.secret_hints` (jsonb): which secrets are sealed in `apps.secrets`.
    pub secret_hints: Value,
    pub notification_forward_url: Option<String>,
    pub last_notification_at: Option<DateTime<Utc>>,
}

/// One app by id, for `POST /v1/notifications/apple/{app_id}` and the Stripe endpoint.
pub async fn notification_app(
    client: &Client,
    app_id: &str,
) -> Result<Option<NotificationAppRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, type, bundle_id, credentials, secrets, secret_hints, \
             notification_forward_url, last_notification_at from apps where id = $1 limit 1",
            &[&app_id],
        )
        .await?;
    Ok(row.map(|row| NotificationAppRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        app_type: row.get("type"),
        bundle_id: row.get("bundle_id"),
        credentials: row
            .get::<_, Option<Value>>("credentials")
            .unwrap_or_else(|| Value::Object(Default::default())),
        secrets: row.get("secrets"),
        secret_hints: row
            .get::<_, Option<Value>>("secret_hints")
            .unwrap_or_else(|| Value::Object(Default::default())),
        notification_forward_url: row.get("notification_forward_url"),
        last_notification_at: row.get("last_notification_at"),
    }))
}

// ---- Paddle ------------------------------------------------------------------------------------

/// One verified Paddle event to record (`stores/paddle/notifications.ts`): the TypeScript inserts
/// `type`, `subtype` and `environment` with the row, so the app's notification status shows them
/// even while the event is being applied.
#[derive(Debug, Clone, Copy)]
pub struct NewPaddleNotification<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub store: &'a str,
    /// `event.event_type`.
    pub event_type: &'a str,
    /// `event.data.id`.
    pub subtype: Option<&'a str>,
    /// `sandbox` or `production`.
    pub environment: &'a str,
    pub body: &'a str,
    pub received_at: DateTime<Utc>,
}

/// Records one Paddle event, or says a processed delivery already handled its id.
///
/// The TypeScript inserts `on conflict do nothing` and then reads `processed_at`: a redelivery of a
/// processed event (with or without an error) is answered `duplicate`; a failed one is processed
/// again in place, without rewriting its body.
pub async fn record_paddle(
    client: &Client,
    n: &NewPaddleNotification<'_>,
) -> Result<Recorded, QueryError> {
    let inserted = client
        .query(
            "insert into store_notifications (id, project_id, app_id, store, type, subtype, \
             environment, body, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             on conflict (id) do nothing returning id",
            &[
                &n.id,
                &n.project_id,
                &n.app_id,
                &n.store,
                &n.event_type,
                &n.subtype,
                &n.environment,
                &n.body,
                &n.received_at,
            ],
        )
        .await?;
    if !inserted.is_empty() {
        return Ok(Recorded::Inserted);
    }
    let Some(row) = client
        .query_opt(
            "select processed_at from store_notifications where id = $1",
            &[&n.id],
        )
        .await?
    else {
        // The tick pruned the row between the insert and this read: process it anyway.
        return Ok(Recorded::Retried);
    };
    let processed: Option<DateTime<Utc>> = row.get("processed_at");
    Ok(if processed.is_some() {
        Recorded::AlreadyProcessed
    } else {
        Recorded::Retried
    })
}

/// The Paddle finishing update: `finish({ processedAt, error: null })`.
pub async fn finish_paddle(
    client: &Client,
    id: &str,
    processed_at: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update store_notifications set processed_at = $2, error = null where id = $1",
            &[&id, &processed_at],
        )
        .await?;
    Ok(())
}

/// A body that carries a valid Paddle signature but is not an event: `paddle_{app}_invalid_{uuid}`.
#[derive(Debug, Clone, Copy)]
pub struct InvalidPaddleNotification<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub store: &'a str,
    /// Already truncated to the TypeScript's 64 000 UTF-16 units.
    pub body: &'a str,
    pub error: &'a str,
    pub received_at: DateTime<Utc>,
}

/// Keeps a signed body that is not a Paddle event, so the app's endpoint shows it failing.
pub async fn insert_invalid_paddle(
    client: &Client,
    n: &InvalidPaddleNotification<'_>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into store_notifications (id, project_id, app_id, store, body, error, \
             created_at) values ($1, $2, $3, $4, $5, $6, $7)",
            &[
                &n.id,
                &n.project_id,
                &n.app_id,
                &n.store,
                &n.body,
                &n.error,
                &n.received_at,
            ],
        )
        .await?;
    Ok(())
}
