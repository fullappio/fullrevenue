//! Reads and writes behind the third-party integration delivery worker
//! (`apps/server/src/services/integrations/deliver.ts` and `…/queue.ts`): the due-delivery
//! selection, the claim lease, one attempt's target and its record, the fan-out from an event to
//! the project's enabled integrations, and the give-up path.
//!
//! Sources, ported literally:
//! - `apps/server/src/services/integrations/deliver.ts` (`deliverDueIntegrations`, the claim
//!   update, `attemptIntegration`'s updates, `requeueIntegrationDelivery` — the last one already
//!   lives in [`crate::integrations::requeue`]);
//! - `apps/server/src/services/integrations/queue.ts` (`queueIntegrationDeliveries`);
//! - `apps/server/src/services/archive/moving.ts` (`notMoving`);
//! - `packages/db/src/schema.ts` (`integrations`, `integration_deliveries`).
//!
//! The worker in `fr-api`'s `integration_delivery` module owns the payload builders, the HTTP
//! transport seam and the retry schedule; this module owns only SQL. Everything here is one
//! statement per call, like the TypeScript's Drizzle calls, so the two servers can alternate on the
//! same database during the cutover.
//!
//! The due selection keeps the TypeScript's fairness rule: `row_number()` per integration over
//! `(next_attempt_at, id)` and at most `per_integration` rows per integration, so one project's
//! large replay cannot starve the others.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// A due delivery the worker may claim: its id and the integration it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueDelivery {
    pub id: String,
    pub integration_id: String,
}

/// `deliverDueIntegrations`'s selection: every due delivery of an enabled integration whose project
/// is not moving, at most `per_integration` per integration, oldest first, `limit` rows.
///
/// `pending` and `sending` both count: `sending` is a lease, and a lease that ran out (the run that
/// held it died) is due again like a pending delivery. The database filter is the TypeScript's; the
/// Cloud go-live gate's `skip` predicate is not applied here (it is an adapter concern, see the
/// module report).
pub async fn due(
    client: &Client,
    now: DateTime<Utc>,
    per_integration: i64,
    limit: i64,
) -> Result<Vec<DueDelivery>, QueryError> {
    let rows = client
        .query(
            "select id, integration_id from (\
               select d.id, d.integration_id, d.next_attempt_at, \
                      row_number() over (partition by d.integration_id \
                                         order by d.next_attempt_at, d.id) as rank \
               from integration_deliveries d \
               join integrations i on i.id = d.integration_id \
               where d.status in ('pending', 'sending') \
                 and d.next_attempt_at <= $1 \
                 and i.enabled = true \
                 and i.project_id not in (select id from projects where move_state is not null)\
             ) ranked \
             where ranked.rank <= $2 \
             order by ranked.next_attempt_at, ranked.id \
             limit $3",
            &[&now, &per_integration, &limit],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| DueDelivery {
            id: row.get("id"),
            integration_id: row.get("integration_id"),
        })
        .collect())
}

/// The claim: `sending` marks the lease and one attempt is counted. `None` when another run already
/// holds it (its status is no longer due) or the row is gone.
pub async fn claim(
    client: &Client,
    delivery_id: &str,
    now: DateTime<Utc>,
    lease_until: DateTime<Utc>,
) -> Result<Option<i32>, QueryError> {
    let row = client
        .query_opt(
            "update integration_deliveries set status = 'sending', next_attempt_at = $3, \
             attempts = attempts + 1 \
             where id = $1 and status in ('pending', 'sending') and next_attempt_at <= $2 \
             returning attempts",
            &[&delivery_id, &now, &lease_until],
        )
        .await?;
    Ok(row.map(|row| row.get("attempts")))
}

/// One delivery joined with its integration and event: everything a builder needs, except the
/// device and customer details the worker reads separately.
#[derive(Debug, Clone, PartialEq)]
pub struct AttemptTarget {
    pub delivery_id: String,
    pub integration_id: String,
    pub project_id: String,
    pub kind: String,
    pub settings: Value,
    /// The sealed map ([`fr_secrets`]), never sent anywhere unsealed.
    pub secrets: Option<String>,
    pub event_names: Value,
    pub attempts: i32,
    pub attempt_log: Value,
    pub event_id: String,
    pub event_type: String,
    /// The stored webhook body: `{ api_version, event }`.
    pub payload: Value,
    pub app_id: Option<String>,
    pub customer_id: Option<String>,
}

/// `attemptIntegration`'s first read: the delivery, its integration (settings, sealed secrets,
/// event-name overrides) and its event.
pub async fn attempt_target(
    client: &Client,
    delivery_id: &str,
) -> Result<Option<AttemptTarget>, QueryError> {
    let row = client
        .query_opt(
            "select d.id as delivery_id, d.integration_id, d.attempts, d.attempt_log, \
                    i.project_id, i.kind, i.settings, i.secrets, i.event_names, \
                    e.id as event_id, e.type as event_type, e.payload, e.app_id, e.customer_id \
             from integration_deliveries d \
             join integrations i on i.id = d.integration_id \
             join events e on e.id = d.event_id \
             where d.id = $1 limit 1",
            &[&delivery_id],
        )
        .await?;
    Ok(row.map(|row| AttemptTarget {
        delivery_id: row.get("delivery_id"),
        integration_id: row.get("integration_id"),
        project_id: row.get("project_id"),
        kind: row.get("kind"),
        settings: row.get("settings"),
        secrets: row.get("secrets"),
        event_names: row.get("event_names"),
        attempts: row.get("attempts"),
        attempt_log: row.get("attempt_log"),
        event_id: row.get("event_id"),
        event_type: row.get("event_type"),
        payload: row.get("payload"),
        app_id: row.get("app_id"),
        customer_id: row.get("customer_id"),
    }))
}

/// `contextFor`'s app lookup: the bundle id or package name of the event's app.
pub async fn app_bundle_id(client: &Client, app_id: &str) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select bundle_id from apps where id = $1 limit 1",
            &[&app_id],
        )
        .await?;
    Ok(row.map(|row| row.get("bundle_id")))
}

/// `contextFor`'s customer lookup: the platform details the SDK last reported.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomerContext {
    pub app_version: Option<String>,
    pub platform: Option<String>,
    pub platform_version: Option<String>,
}

/// The customer's last-reported platform, for builders that send device details.
pub async fn customer_context(
    client: &Client,
    customer_id: &str,
) -> Result<Option<CustomerContext>, QueryError> {
    let row = client
        .query_opt(
            "select last_seen_app_version, last_seen_platform, last_seen_platform_version \
             from customers where id = $1 limit 1",
            &[&customer_id],
        )
        .await?;
    Ok(row.map(|row| CustomerContext {
        app_version: row.get("last_seen_app_version"),
        platform: row.get("last_seen_platform"),
        platform_version: row.get("last_seen_platform_version"),
    }))
}

/// One attempt to record. `delivered` is the success path (only a 2xx that the partner accepted);
/// a failure that has a retry left is `pending`, one with none is `failed`.
#[derive(Debug, Clone)]
pub struct AttemptRecord<'a> {
    pub delivery_id: &'a str,
    pub integration_id: &'a str,
    pub attempts: i32,
    pub status: &'a str,
    pub next_attempt_at: DateTime<Utc>,
    pub last_error: Option<&'a str>,
    pub response_status: Option<i32>,
    pub response_ms: i32,
    pub attempt_log: &'a Value,
    pub request: Option<&'a str>,
    pub request_body: Option<&'a str>,
    pub response_body: Option<&'a str>,
    pub sent_as: Option<&'a str>,
    pub delivered: bool,
    /// A failure no retry can fix (`retry_in` is `None`): counts one failed delivery.
    pub terminal_failure: bool,
}

/// Writes one attempt's outcome and, when this attempt still holds the delivery, the integration's
/// failure counters. A failure whose row is no longer `sending` (requeued or deleted meanwhile) is
/// not counted against the integration, like the TypeScript's `if (!mine) return`.
pub async fn record_attempt(
    client: &Client,
    record: &AttemptRecord<'_>,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    if record.delivered {
        client
            .execute(
                "update integration_deliveries set attempts = $2, status = $3, next_attempt_at = $4, \
                 last_error = $5, response_status = $6, response_ms = $7, attempt_log = $8, \
                 request = $9, request_body = $10, response_body = $11, sent_as = $12 \
                 where id = $1",
                &[
                    &record.delivery_id,
                    &record.attempts,
                    &record.status,
                    &record.next_attempt_at,
                    &record.last_error,
                    &record.response_status,
                    &record.response_ms,
                    &record.attempt_log,
                    &record.request,
                    &record.request_body,
                    &record.response_body,
                    &record.sent_as,
                ],
            )
            .await?;
        client
            .execute(
                "update integrations set consecutive_failures = 0, failed_deliveries_in_row = 0, \
                 last_error = null, last_delivered_at = $2 where id = $1",
                &[&record.integration_id, &now],
            )
            .await?;
        return Ok(true);
    }
    let rows = client
        .execute(
            "update integration_deliveries set attempts = $2, status = $3, next_attempt_at = $4, \
             last_error = $5, response_status = $6, response_ms = $7, attempt_log = $8, \
             request = $9, request_body = $10, response_body = $11, sent_as = $12 \
             where id = $1 and status = 'sending'",
            &[
                &record.delivery_id,
                &record.attempts,
                &record.status,
                &record.next_attempt_at,
                &record.last_error,
                &record.response_status,
                &record.response_ms,
                &record.attempt_log,
                &record.request,
                &record.request_body,
                &record.response_body,
                &record.sent_as,
            ],
        )
        .await?;
    if rows == 0 {
        return Ok(false);
    }
    if record.terminal_failure {
        client
            .execute(
                "update integrations set consecutive_failures = consecutive_failures + 1, \
                 failed_deliveries_in_row = failed_deliveries_in_row + 1, last_error = $2 \
                 where id = $1",
                &[&record.integration_id, &record.last_error],
            )
            .await?;
    } else {
        client
            .execute(
                "update integrations set consecutive_failures = consecutive_failures + 1, \
                 last_error = $2 where id = $1",
                &[&record.integration_id, &record.last_error],
            )
            .await?;
    }
    Ok(true)
}

/// A builder that has nothing to send: the delivery is `skipped` with the reason, and the claim does
/// not count as an attempt (`attempts` goes back by one).
pub async fn record_skip(
    client: &Client,
    delivery_id: &str,
    attempts: i32,
    reason: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update integration_deliveries set attempts = $2, status = 'skipped', last_error = $3, \
             response_ms = null, next_attempt_at = $4 where id = $1",
            &[&delivery_id, &attempts, &reason, &now],
        )
        .await?;
    Ok(())
}

/// A delivery that kept killing the run: stop after the normal number of attempts and count it
/// against the integration. Returns the integration id, or `None` when the row is gone.
pub async fn give_up(
    client: &Client,
    delivery_id: &str,
    reason: &str,
    now: DateTime<Utc>,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "update integration_deliveries set status = 'failed', next_attempt_at = $2, \
             last_error = $3 where id = $1 returning integration_id",
            &[&delivery_id, &now, &reason],
        )
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let integration_id: String = row.get("integration_id");
    client
        .execute(
            "update integrations set failed_deliveries_in_row = failed_deliveries_in_row + 1 \
             where id = $1",
            &[&integration_id],
        )
        .await?;
    Ok(Some(integration_id))
}

// ---- Fan-out (`queue.ts`) --------------------------------------------------------------------

/// One enabled integration of a project, as the fan-out's filter reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueIntegration {
    pub id: String,
    pub kind: String,
    pub environment: String,
    pub app_id: Option<String>,
    pub event_types: Option<Vec<String>>,
}

/// `queueIntegrationDeliveries`'s read: every enabled integration of the project.
pub async fn enabled_integrations(
    client: &Client,
    project_id: &str,
) -> Result<Vec<QueueIntegration>, QueryError> {
    let rows = client
        .query(
            "select id, kind, environment, app_id, event_types from integrations \
             where project_id = $1 and enabled = true order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| {
            let event_types: Option<Value> = row.get("event_types");
            let event_types = match event_types {
                None | Some(Value::Null) => None,
                Some(value) => serde_json::from_value(value).ok(),
            };
            QueueIntegration {
                id: row.get("id"),
                kind: row.get("kind"),
                environment: row.get("environment"),
                app_id: row.get("app_id"),
                event_types,
            }
        })
        .collect())
}

/// `db.insert(schema.integrationDeliveries).values({…}).onConflictDoNothing()`: the unique index on
/// `(integration_id, event_id)` makes one event queue at most once per integration.
pub async fn queue(
    client: &Client,
    id: &str,
    integration_id: &str,
    event_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into integration_deliveries (id, integration_id, event_id, next_attempt_at, \
             created_at) values ($1, $2, $3, $4, $4) on conflict do nothing",
            &[&id, &integration_id, &event_id, &now],
        )
        .await?;
    Ok(())
}
