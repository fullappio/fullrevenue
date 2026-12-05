//! The reads behind `GET /v2/projects/{project_id}/setup_health` (FullRevenue extension).
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/extensions.ts` (the apps, the webhooks and their deliveries of the
//!   last 24 hours, each endpoint's last attempted delivery, and the SDK versions);
//! - `apps/server/src/routes/v2/notification-health.ts` (`notificationHealth`: newest real
//!   notification, newest failed one, rejected requests of the last 24 hours);
//! - `apps/server/src/services/sdk-versions.ts` (`sdkVersionsOf`: the `sdk_versions` rows and the
//!   30-day customer counts per build).
//!
//! The route validates nothing but the project; every list is small, so each query is a plain
//! `select` like the TypeScript's, and the JSON is built in `fr-api`'s `setup` module.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One row of `apps`, as `storeCredentialsConfigured` and the notification health read it.
#[derive(Debug, Clone, PartialEq)]
pub struct SetupAppRow {
    pub id: String,
    pub name: String,
    pub app_type: String,
    pub credentials: Value,
    pub secret_hints: Value,
    pub last_notification_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// One row of `store_notifications`, only the columns `notificationHealth` selects.
#[derive(Debug, Clone, PartialEq)]
pub struct NotificationRow {
    pub received_at: DateTime<Utc>,
    pub error: Option<String>,
    pub notification_type: Option<String>,
}

/// One row of `webhooks`, only what the setup health panel names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupWebhookRow {
    pub id: String,
    pub name: String,
    pub url: String,
}

/// One row of `webhook_deliveries`.
#[derive(Debug, Clone, PartialEq)]
pub struct SetupDeliveryRow {
    pub webhook_id: String,
    pub status: String,
    pub attempts: i32,
    pub next_attempt_at: DateTime<Utc>,
    pub response_status: Option<i32>,
    pub last_error: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// One row of `sdk_versions`, with the counts grouped from `customers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkVersionRow {
    pub app_id: String,
    pub platform: String,
    pub platform_flavor: String,
    pub platform_flavor_version: String,
    pub sdk_version: String,
    pub last_platform_version: Option<String>,
    pub last_app_version: Option<String>,
    pub last_app_build: Option<String>,
    pub last_bundle_id: Option<String>,
    pub last_app_user_id: Option<String>,
    pub first_seen_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
}

/// One `customers` group: the build a customer was last seen with, and how many customers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdkCustomerCount {
    pub platform: Option<String>,
    pub platform_flavor: Option<String>,
    pub sdk_version: Option<String>,
    pub customers: i64,
}

/// The project's apps, oldest first (the TypeScript sorts by `created_at`).
pub async fn apps(client: &Client, project_id: &str) -> Result<Vec<SetupAppRow>, QueryError> {
    let rows = client
        .query(
            "select id, name, type, credentials, secret_hints, last_notification_at, created_at \
             from apps where project_id = $1 order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| SetupAppRow {
            id: row.get("id"),
            name: row.get("name"),
            app_type: row.get("type"),
            credentials: row
                .get::<_, Option<Value>>("credentials")
                .unwrap_or_default(),
            secret_hints: row
                .get::<_, Option<Value>>("secret_hints")
                .unwrap_or_default(),
            last_notification_at: row.get("last_notification_at"),
            created_at: row.get("created_at"),
        })
        .collect())
}

fn notification_from_row(row: &Row) -> NotificationRow {
    NotificationRow {
        received_at: row.get("received_at"),
        error: row.get("error"),
        notification_type: row.get("type"),
    }
}

/// The newest notification that is not a rejected request (`rejected = false`).
pub async fn latest_notification(
    client: &Client,
    app_id: &str,
) -> Result<Option<NotificationRow>, QueryError> {
    let row = client
        .query_opt(
            "select created_at as received_at, error, type from store_notifications \
             where app_id = $1 and rejected = false order by created_at desc, id desc limit 1",
            &[&app_id],
        )
        .await?;
    Ok(row.as_ref().map(notification_from_row))
}

/// The newest notification that carried an error.
pub async fn latest_failed_notification(
    client: &Client,
    app_id: &str,
) -> Result<Option<NotificationRow>, QueryError> {
    let row = client
        .query_opt(
            "select created_at as received_at, error, type from store_notifications \
             where app_id = $1 and rejected = false and error is not null \
             order by created_at desc, id desc limit 1",
            &[&app_id],
        )
        .await?;
    Ok(row.as_ref().map(notification_from_row))
}

/// How many requests failed authentication since `since` (they never change an app's status).
pub async fn rejected_count_since(
    client: &Client,
    app_id: &str,
    since: DateTime<Utc>,
) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*) as n from store_notifications \
             where app_id = $1 and rejected = true and created_at >= $2",
            &[&app_id, &since],
        )
        .await?;
    Ok(row.get("n"))
}

/// The newest rejected request, when there is one.
pub async fn latest_rejected(
    client: &Client,
    app_id: &str,
) -> Result<Option<(DateTime<Utc>, Option<String>)>, QueryError> {
    let row = client
        .query_opt(
            "select created_at as received_at, error from store_notifications \
             where app_id = $1 and rejected = true order by created_at desc, id desc limit 1",
            &[&app_id],
        )
        .await?;
    Ok(row.map(|row| (row.get("received_at"), row.get("error"))))
}

/// The project's webhooks, oldest first.
pub async fn webhooks(
    client: &Client,
    project_id: &str,
) -> Result<Vec<SetupWebhookRow>, QueryError> {
    let rows = client
        .query(
            "select id, name, url from webhooks where project_id = $1 order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| SetupWebhookRow {
            id: row.get("id"),
            name: row.get("name"),
            url: row.get("url"),
        })
        .collect())
}

fn delivery_from_row(row: &Row) -> SetupDeliveryRow {
    SetupDeliveryRow {
        webhook_id: row.get("webhook_id"),
        status: row.get("status"),
        attempts: row.get("attempts"),
        next_attempt_at: row.get("next_attempt_at"),
        response_status: row.get("response_status"),
        last_error: row.get("last_error"),
        created_at: row.get("created_at"),
    }
}

/// The deliveries of these webhooks created since `since` (the panel's 24-hour window).
pub async fn deliveries_since(
    client: &Client,
    webhook_ids: &[String],
    since: DateTime<Utc>,
) -> Result<Vec<SetupDeliveryRow>, QueryError> {
    if webhook_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select webhook_id, status, attempts, next_attempt_at, response_status, last_error, \
                    created_at \
             from webhook_deliveries where webhook_id = any($1) and created_at >= $2 \
             order by created_at, id",
            &[&webhook_ids, &since],
        )
        .await?;
    Ok(rows.iter().map(delivery_from_row).collect())
}

/// One endpoint's last attempted delivery: `order by next_attempt_at desc, created_at desc`.
pub async fn last_attempted_delivery(
    client: &Client,
    webhook_id: &str,
) -> Result<Option<SetupDeliveryRow>, QueryError> {
    let row = client
        .query_opt(
            "select webhook_id, status, attempts, next_attempt_at, response_status, last_error, \
                    created_at \
             from webhook_deliveries where webhook_id = $1 and attempts > 0 \
             order by next_attempt_at desc, created_at desc limit 1",
            &[&webhook_id],
        )
        .await?;
    Ok(row.as_ref().map(delivery_from_row))
}

/// The 200 newest SDK builds of the project (`sdkVersionsOf`), newest first.
pub async fn sdk_versions(
    client: &Client,
    project_id: &str,
) -> Result<Vec<SdkVersionRow>, QueryError> {
    let rows = client
        .query(
            "select app_id, platform, platform_flavor, platform_flavor_version, sdk_version, \
                    last_platform_version, last_app_version, last_app_build, last_bundle_id, \
                    last_app_user_id, first_seen_at, last_seen_at \
             from sdk_versions where project_id = $1 \
             order by last_seen_at desc, app_id, platform, platform_flavor, \
                      platform_flavor_version, sdk_version limit 200",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| SdkVersionRow {
            app_id: row.get("app_id"),
            platform: row.get("platform"),
            platform_flavor: row.get("platform_flavor"),
            platform_flavor_version: row.get("platform_flavor_version"),
            sdk_version: row.get("sdk_version"),
            last_platform_version: row.get("last_platform_version"),
            last_app_version: row.get("last_app_version"),
            last_app_build: row.get("last_app_build"),
            last_bundle_id: row.get("last_bundle_id"),
            last_app_user_id: row.get("last_app_user_id"),
            first_seen_at: row.get("first_seen_at"),
            last_seen_at: row.get("last_seen_at"),
        })
        .collect())
}

/// Customers last seen with each build since `since`, grouped (the `customers_30d` column).
pub async fn sdk_customer_counts(
    client: &Client,
    project_id: &str,
    since: DateTime<Utc>,
) -> Result<Vec<SdkCustomerCount>, QueryError> {
    let rows = client
        .query(
            "select last_seen_platform as platform, last_seen_sdk_flavor as platform_flavor, \
                    last_seen_sdk_version as sdk_version, count(*) as n \
             from customers where project_id = $1 and last_seen >= $2 \
             group by last_seen_platform, last_seen_sdk_flavor, last_seen_sdk_version",
            &[&project_id, &since],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| SdkCustomerCount {
            platform: row.get("platform"),
            platform_flavor: row.get("platform_flavor"),
            sdk_version: row.get("sdk_version"),
            customers: row.get("n"),
        })
        .collect())
}

/// The app's `notification_forward_url` (`GET …/apps/{id}/store_settings`).
pub async fn notification_forward_url(
    client: &Client,
    project_id: &str,
    app_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select notification_forward_url from apps where project_id = $1 and id = $2 limit 1",
            &[&project_id, &app_id],
        )
        .await?;
    Ok(row.and_then(|row| row.get("notification_forward_url")))
}

/// The newest forwarded store notification: `last_forward` in the app settings page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardRow {
    /// `store_notifications.forward_status` is the HTTP status of the forward (integer).
    pub status: Option<i32>,
    pub received_at: DateTime<Utc>,
}

/// `last_forward`: the newest notification whose forward was attempted.
pub async fn latest_forward(
    client: &Client,
    app_id: &str,
) -> Result<Option<ForwardRow>, QueryError> {
    let row = client
        .query_opt(
            "select forward_status, created_at as received_at from store_notifications \
             where app_id = $1 and forward_status is not null \
             order by created_at desc, id desc limit 1",
            &[&app_id],
        )
        .await?;
    Ok(row.map(|row| ForwardRow {
        status: row.get("forward_status"),
        received_at: row.get("received_at"),
    }))
}
