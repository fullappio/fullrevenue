//! The alert emails' reads and claims (`services/alerts.ts`): open alerts, the four failure
//! sources (store notifications, webhooks, store credentials, integrations) and the conditional
//! writes that make one run the sender of each email.

use std::collections::HashMap;

use chrono::{DateTime, Utc};

use crate::client::Client;
use crate::db::{Executor, Row};
use crate::models::QueryError;

/// One row of `alerts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertRow {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub subject_id: String,
    pub status: String,
    pub message: Option<String>,
    pub opened_at: DateTime<Utc>,
    pub last_notified_at: Option<DateTime<Utc>>,
    pub resolved_at: Option<DateTime<Utc>>,
}

const ALERT_COLUMNS: &str =
    "id, project_id, kind, subject_id, status, message, opened_at, last_notified_at, resolved_at";

fn alert_from_row(row: &Row) -> AlertRow {
    AlertRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        kind: row.get("kind"),
        subject_id: row.get("subject_id"),
        status: row.get("status"),
        message: row.get("message"),
        opened_at: row.get("opened_at"),
        last_notified_at: row.get("last_notified_at"),
        resolved_at: row.get("resolved_at"),
    }
}

pub async fn open_alerts(client: &Client) -> Result<Vec<AlertRow>, QueryError> {
    let rows = client
        .query(
            &format!("select {ALERT_COLUMNS} from alerts where status = 'open'"),
            &[],
        )
        .await?;
    Ok(rows.iter().map(alert_from_row).collect())
}

/// Every alert (open or not) about one of `subject_ids`.
pub async fn alerts_of_subjects(
    client: &Client,
    subject_ids: &[String],
) -> Result<Vec<AlertRow>, QueryError> {
    if subject_ids.is_empty() {
        return Ok(Vec::new());
    }
    let ids = serde_json::to_value(subject_ids).unwrap_or_default();
    let rows = client
        .query(
            &format!("select {ALERT_COLUMNS} from alerts where subject_id = any($1)"),
            &[&ids],
        )
        .await?;
    Ok(rows.iter().map(alert_from_row).collect())
}

/// Apps with a failed (authenticated) store notification since `since`.
pub async fn apps_with_failed_notifications(
    client: &Client,
    since: DateTime<Utc>,
) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select distinct app_id from store_notifications where error is not null \
             and rejected = false and created_at > $1",
            &[&since],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("app_id")).collect())
}

/// One app of a store with server notifications.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifiedApp {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub last_notification_at: Option<DateTime<Utc>>,
}

/// The App Store, Mac App Store and Google Play apps among `ids`.
pub async fn store_apps(client: &Client, ids: &[String]) -> Result<Vec<NotifiedApp>, QueryError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let ids = serde_json::to_value(ids).unwrap_or_default();
    let rows = client
        .query(
            "select id, project_id, name, last_notification_at from apps where id = any($1) \
             and type in ('app_store', 'mac_app_store', 'play_store')",
            &[&ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| NotifiedApp {
            id: row.get("id"),
            project_id: row.get("project_id"),
            name: row.get("name"),
            last_notification_at: row.get("last_notification_at"),
        })
        .collect())
}

/// Something failing: its project, id, name and what went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailingSubject {
    pub project_id: String,
    pub id: String,
    pub name: String,
    pub detail: Option<String>,
}

fn subject_from_row(row: &Row) -> FailingSubject {
    FailingSubject {
        project_id: row.get("project_id"),
        id: row.get("id"),
        name: row.get("name"),
        detail: row.get("detail"),
    }
}

/// Webhooks that are on and whose last `threshold` attempts failed.
pub async fn failing_webhooks(
    client: &Client,
    threshold: i64,
) -> Result<Vec<FailingSubject>, QueryError> {
    let rows = client
        .query(
            "select project_id, id, name, last_error as detail from webhooks \
             where enabled = true and consecutive_failures >= $1",
            &[&threshold],
        )
        .await?;
    Ok(rows.iter().map(subject_from_row).collect())
}

/// Apps whose credentials the store rejected.
pub async fn failing_credentials(client: &Client) -> Result<Vec<FailingSubject>, QueryError> {
    let rows = client
        .query(
            "select project_id, id, name, credentials_error as detail from apps \
             where credentials_status = 'failing'",
            &[],
        )
        .await?;
    Ok(rows.iter().map(subject_from_row).collect())
}

/// `integrationFailureRates`: delivery attempts and failed attempts per enabled integration since
/// `since`, from the deliveries' attempt logs, for integrations with a pending or failed delivery
/// in the window. Attempts before the integration's last change do not count.
pub async fn integration_failure_rates(
    client: &Client,
    since: DateTime<Utc>,
) -> Result<HashMap<String, (i64, i64)>, QueryError> {
    let since_ms = since.timestamp_millis();
    let rows = client
        .query(
            "select d.integration_id as id, count(*) as attempts, \
                    sum(case when json_extract(a.value, '$.error') is not null then 1 else 0 end) as failed \
             from integration_deliveries d \
             join integrations i on i.id = d.integration_id and i.enabled = true \
             join json_each(d.attempt_log) a \
             where d.status in ('pending', 'sending', 'delivered', 'failed', 'skipped') \
               and d.next_attempt_at >= $1 \
               and exists (select 1 from integration_deliveries h where h.integration_id = d.integration_id \
                 and h.status in ('pending', 'sending', 'failed') and h.next_attempt_at >= $1) \
               and cast(json_extract(a.value, '$.at') as integer) >= max($2, \
                 cast(strftime('%s', coalesce(i.updated_at, i.created_at)) as integer) * 1000 \
                 + cast(substr(strftime('%f', coalesce(i.updated_at, i.created_at)), 4, 3) as integer)) \
             group by d.integration_id",
            &[&since, &since_ms],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| {
            let attempts: i64 = row.get("attempts");
            let failed: Option<i64> = row.get("failed");
            (row.get("id"), (attempts, failed.unwrap_or(0)))
        })
        .collect())
}

/// `lastFailures`: when each integration last had a failed attempt.
pub async fn last_integration_failures(
    client: &Client,
    ids: &[String],
) -> Result<HashMap<String, DateTime<Utc>>, QueryError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let ids = serde_json::to_value(ids).unwrap_or_default();
    let rows = client
        .query(
            "select integration_id as id, max(next_attempt_at) as at from integration_deliveries \
             where integration_id = any($1) and status in ('pending', 'sending', 'failed') \
               and last_error is not null group by integration_id",
            &[&ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("id"), row.get("at")))
        .collect())
}

/// One integration as the alert rules read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrationRow {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub name: String,
    pub enabled: bool,
    pub failed_deliveries_in_row: i64,
    pub last_error: Option<String>,
    pub last_delivered_at: Option<DateTime<Utc>>,
}

fn integration_from_row(row: &Row) -> IntegrationRow {
    IntegrationRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        kind: row.get("kind"),
        name: row.get("name"),
        enabled: row.get("enabled"),
        failed_deliveries_in_row: row.get("failed_deliveries_in_row"),
        last_error: row.get("last_error"),
        last_delivered_at: row.get("last_delivered_at"),
    }
}

const INTEGRATION_COLUMNS: &str =
    "id, project_id, kind, name, enabled, failed_deliveries_in_row, last_error, last_delivered_at";

/// Enabled integrations with `in_row` failed deliveries in a row, or among `ids`.
pub async fn integrations_to_check(
    client: &Client,
    in_row: i64,
    ids: &[String],
) -> Result<Vec<IntegrationRow>, QueryError> {
    let ids = serde_json::to_value(ids).unwrap_or_default();
    let rows = client
        .query(
            &format!(
                "select {INTEGRATION_COLUMNS} from integrations where enabled = true \
                 and (failed_deliveries_in_row >= $1 or id = any($2))"
            ),
            &[&in_row, &ids],
        )
        .await?;
    Ok(rows.iter().map(integration_from_row).collect())
}

pub async fn integration(client: &Client, id: &str) -> Result<Option<IntegrationRow>, QueryError> {
    let row = client
        .query_opt(
            &format!("select {INTEGRATION_COLUMNS} from integrations where id = $1"),
            &[&id],
        )
        .await?;
    Ok(row.as_ref().map(integration_from_row))
}

/// The name of a webhook (`kind = webhook`) or an app (the other kinds), if it still exists.
pub async fn subject_name(
    client: &Client,
    kind: &str,
    id: &str,
) -> Result<Option<String>, QueryError> {
    let sql = if kind == "webhook" {
        "select name from webhooks where id = $1"
    } else {
        "select name from apps where id = $1"
    };
    let row = client.query_opt(sql, &[&id]).await?;
    Ok(row.map(|row| row.get("name")))
}

/// Failing again within a day of resolving: open again without an email.
pub async fn reopen_quietly(
    client: &Client,
    alert: &AlertRow,
    project_id: &str,
    message: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update alerts set status = 'open', project_id = $2, message = $3, opened_at = $4, \
             resolved_at = null where id = $1 and status <> 'open'",
            &[&alert.id, &project_id, &message, &now],
        )
        .await?;
    Ok(())
}

/// Opens a resolved alert again; true for the run whose write changed it.
pub async fn reopen(
    client: &Client,
    alert_id: &str,
    project_id: &str,
    message: Option<&str>,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let changed = client
        .execute(
            "update alerts set status = 'open', project_id = $2, message = $3, opened_at = $4, \
             last_notified_at = $4, resolved_at = null where id = $1 and status <> 'open'",
            &[&alert_id, &project_id, &message, &now],
        )
        .await?;
    Ok(changed > 0)
}

/// A new open alert; false when another run inserted it first.
pub async fn insert_alert(
    client: &Client,
    id: &str,
    project_id: &str,
    kind: &str,
    subject_id: &str,
    message: Option<&str>,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let inserted = client
        .execute(
            "insert into alerts (id, project_id, kind, subject_id, status, message, opened_at, \
             last_notified_at) values ($1, $2, $3, $4, 'open', $5, $6, $6) on conflict do nothing",
            &[&id, &project_id, &kind, &subject_id, &message, &now],
        )
        .await?;
    Ok(inserted > 0)
}

/// The reminder claim: the alert is open and its last email is at or before `due_before` (or
/// none went out). Sets `last_notified_at` to `notified_at`, and the message when one is given.
pub async fn claim_reminder(
    client: &Client,
    alert_id: &str,
    due_before: DateTime<Utc>,
    notified_at: DateTime<Utc>,
    message: Option<Option<&str>>,
) -> Result<bool, QueryError> {
    let changed = match message {
        Some(message) => {
            client
                .execute(
                    "update alerts set message = $4, last_notified_at = $3 where id = $1 \
                     and status = 'open' and (last_notified_at is null or last_notified_at <= $2)",
                    &[&alert_id, &due_before, &notified_at, &message],
                )
                .await?
        }
        None => {
            client
                .execute(
                    "update alerts set last_notified_at = $3 where id = $1 and status = 'open' \
                     and (last_notified_at is null or last_notified_at <= $2)",
                    &[&alert_id, &due_before, &notified_at],
                )
                .await?
        }
    };
    Ok(changed > 0)
}

pub async fn set_message(
    client: &Client,
    alert_id: &str,
    message: Option<&str>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update alerts set message = $2 where id = $1",
            &[&alert_id, &message],
        )
        .await?;
    Ok(())
}

/// Resolves an open alert; true for the run whose write changed it.
pub async fn resolve(
    client: &Client,
    alert_id: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let changed = client
        .execute(
            "update alerts set status = 'resolved', resolved_at = $2 where id = $1 and status = 'open'",
            &[&alert_id, &now],
        )
        .await?;
    Ok(changed > 0)
}

/// `canProbe`: the webhook is on, nothing is being sent to it, and no TEST event went to it since
/// `since`.
pub async fn webhook_can_probe(
    client: &Client,
    webhook_id: &str,
    since: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let row = client
        .query_one(
            "select \
               exists (select 1 from webhooks where id = $1 and enabled = true) as enabled, \
               exists (select 1 from webhook_deliveries where webhook_id = $1 \
                 and status in ('pending', 'sending')) as in_flight, \
               exists (select 1 from webhook_deliveries d join events e on e.id = d.event_id \
                 where d.webhook_id = $1 and e.type = 'TEST' and d.created_at > $2) as probed",
            &[&webhook_id, &since],
        )
        .await?;
    let enabled: bool = row.get("enabled");
    let in_flight: bool = row.get("in_flight");
    let probed: bool = row.get("probed");
    Ok(enabled && !in_flight && !probed)
}

/// The addresses of the project's admins who get alert emails (and, for integrations,
/// integration alert emails).
pub async fn alert_recipients(
    client: &Client,
    project_id: &str,
    integration: bool,
) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select u.email from memberships m join users u on u.id = m.user_id \
             where m.project_id = $1 and m.role = 'admin' and u.alert_emails = true \
               and ($2 = false or u.integration_alert_emails = true)",
            &[&project_id, &integration],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("email")).collect())
}

/// A project's name, if the project exists.
pub async fn project_name(client: &Client, project_id: &str) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt("select name from projects where id = $1", &[&project_id])
        .await?;
    Ok(row.map(|row| row.get("name")))
}
