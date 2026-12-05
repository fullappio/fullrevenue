//! The database side of the outbound webhook delivery worker: the due queue, the claim lease, one
//! attempt's join, the attempt record and the 30-day attempt-log retention.
//!
//! Source, ported literally: `apps/server/src/services/webhooks.ts` (`attempt`, `deliverDue`,
//! `pruneAttemptLogs`, `DELIVERY_LEASE_MS`, `ATTEMPT_LOG_MAX`, `ATTEMPT_LOG_DAYS`).
//!
//! The queue is claimed in SQL under a lease, never in memory:
//!
//! - `due_deliveries` is the job run's batch: `pending` or `sending` deliveries whose
//!   `next_attempt_at` is due, on an enabled webhook of a project that is not being moved, when no
//!   other delivery to the same webhook is being sent under a live lease. A claim whose run died
//!   (`sending` with a lapsed lease) goes first, then the oldest event.
//! - `claim_delivery` is the compare-and-set: it only moves a due delivery to `sending` while its
//!   webhook is idle, and `next_attempt_at` becomes the lease. Two job runs racing for one delivery
//!   therefore claim it once; the loser sees `false`.
//! - one delivery is sent at a time per webhook because a second claim sees the first one's live
//!   `sending` row. Different webhooks are independent.
//!
//! The rows are the database shape; `fr-api::webhook_delivery` builds the request, signs it and
//! records the outcome through [`record_attempt`].

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One delivery the job run may claim, with the webhook it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueDelivery {
    pub id: String,
    pub webhook_id: String,
}

/// Everything one attempt sends and logs, read after the claim: the delivery's attempt count and
/// log, the webhook's endpoint and credentials, and the event payload exactly as stored (JSON text,
/// compacted by the caller into `JSON.stringify`'s bytes).
#[derive(Debug, Clone, PartialEq)]
pub struct AttemptTarget {
    pub delivery_id: String,
    pub webhook_id: String,
    pub attempts: i32,
    pub attempt_log: Value,
    pub url: String,
    pub authorization_header: Option<String>,
    pub signing_secret: String,
    pub payload: String,
}

/// The columns [`record_attempt`] writes after one attempt.
#[derive(Debug, Clone)]
pub struct AttemptRecord<'a> {
    pub delivery_id: &'a str,
    pub webhook_id: &'a str,
    /// `attempts` after this one, like the TypeScript's `row.d.attempts + 1`.
    pub attempts: i32,
    pub response_status: Option<i32>,
    pub response_ms: i32,
    /// The scrubbed error, already cut to 500 characters, or `null` on HTTP 200.
    pub last_error: Option<&'a str>,
    /// The delivery's whole log after this attempt (newest last, at most `ATTEMPT_LOG_MAX`).
    pub attempt_log: &'a Value,
    /// `delivered`, `pending` (a retry is scheduled) or `failed` (no attempt left).
    pub status: &'a str,
    pub next_attempt_at: DateTime<Utc>,
    /// HTTP 200: the webhook's consecutive failure count resets instead of growing.
    pub delivered: bool,
}

/// `ATTEMPT_LOG_DAYS`: how long an attempt's details (answers, signatures) are kept after it.
pub const ATTEMPT_LOG_DAYS: i64 = 30;

/// `ATTEMPT_LOG_MAX`: attempts kept per delivery.
pub const ATTEMPT_LOG_MAX: usize = 10;

const DAY_MS: i64 = 86_400_000;
const PRUNE_BATCH: i64 = 1000;

/// `deliverDue`'s batch: every delivery that is due now and whose webhook may be sent to, oldest
/// first, with a claim whose run died ahead of newer deliveries.
///
/// The `not exists` is the TypeScript's `webhookIdle`: another delivery of the same webhook is
/// `sending` under a lease that has not lapsed. `sending` rows whose lease lapsed are due again.
pub async fn due_deliveries(
    client: &Client,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<DueDelivery>, QueryError> {
    let rows = client
        .query(
            "select d.id, d.webhook_id from webhook_deliveries d \
             join webhooks w on w.id = d.webhook_id \
             join events e on e.id = d.event_id \
             where d.status in ('pending', 'sending') \
               and d.next_attempt_at <= $1 \
               and w.enabled = true \
               and w.project_id not in (select id from projects where move_state is not null) \
               and not exists (\
                 select 1 from webhook_deliveries s \
                 where s.webhook_id = d.webhook_id and s.status = 'sending' \
                   and s.next_attempt_at > $1\
               ) \
             order by (d.status = 'sending') desc, d.next_attempt_at asc, e.created_at asc \
             limit $2",
            &[&now, &limit],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| DueDelivery {
            id: row.get("id"),
            webhook_id: row.get("webhook_id"),
        })
        .collect())
}

/// The claim: `pending`/`sending` and due, with no other delivery of the webhook being sent under a
/// live lease. `lease` becomes the row's `next_attempt_at`; when the run dies before the attempt is
/// recorded, the lease lapses and the delivery is due again.
///
/// The row update is the lock: a concurrent run's claim of the same id waits for it and then sees
/// `next_attempt_at` past `now`, so it claims nothing. Returns whether this run holds the delivery.
pub async fn claim_delivery(
    client: &Client,
    delivery_id: &str,
    now: DateTime<Utc>,
    lease: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "update webhook_deliveries as d set status = 'sending', next_attempt_at = $3 \
             where d.id = $1 and d.status in ('pending', 'sending') and d.next_attempt_at <= $2 \
               and not exists (\
                 select 1 from webhook_deliveries s \
                 where s.webhook_id = d.webhook_id and s.status = 'sending' \
                   and s.next_attempt_at > $2\
               ) \
             returning id",
            &[&delivery_id, &now, &lease],
        )
        .await?;
    Ok(row.is_some())
}

/// One claimed delivery, joined with its webhook and event, in the form `attempt` needs.
pub async fn attempt_target(
    client: &Client,
    delivery_id: &str,
) -> Result<Option<AttemptTarget>, QueryError> {
    let row = client
        .query_opt(
            "select d.id, d.webhook_id, d.attempts, d.attempt_log, \
                    w.url, w.authorization_header, w.signing_secret, \
                    e.payload::text as payload \
             from webhook_deliveries d \
             join webhooks w on w.id = d.webhook_id \
             join events e on e.id = d.event_id \
             where d.id = $1 limit 1",
            &[&delivery_id],
        )
        .await?;
    Ok(row.map(|row| AttemptTarget {
        delivery_id: row.get("id"),
        webhook_id: row.get("webhook_id"),
        attempts: row.get("attempts"),
        attempt_log: row.get("attempt_log"),
        url: row.get("url"),
        authorization_header: row.get("authorization_header"),
        signing_secret: row.get("signing_secret"),
        payload: row.get("payload"),
    }))
}

/// Writes one attempt's outcome and moves the webhook's `consecutive_failures` (the dashboard's
/// "Failing" count and the `webhook failing` alert) exactly like the TypeScript's two updates.
pub async fn record_attempt(client: &Client, record: &AttemptRecord<'_>) -> Result<(), QueryError> {
    client
        .execute(
            "update webhook_deliveries set attempts = $2, response_status = $3, response_ms = $4, \
             last_error = $5, attempt_log = $6, status = $7, next_attempt_at = $8 \
             where id = $1",
            &[
                &record.delivery_id,
                &record.attempts,
                &record.response_status,
                &record.response_ms,
                &record.last_error,
                &record.attempt_log,
                &record.status,
                &record.next_attempt_at,
            ],
        )
        .await?;
    if record.delivered {
        client
            .execute(
                "update webhooks set consecutive_failures = 0, last_error = null where id = $1",
                &[&record.webhook_id],
            )
            .await?;
    } else {
        client
            .execute(
                "update webhooks set consecutive_failures = consecutive_failures + 1, \
                 last_error = $2 where id = $1",
                &[&record.webhook_id, &record.last_error],
            )
            .await?;
    }
    Ok(())
}

/// `pruneAttemptLogs`: removes the attempt details older than [`ATTEMPT_LOG_DAYS`] from webhook and
/// integration deliveries, keeping the deliveries' status, attempt count and last answer status.
/// Works in batches until nothing is left; returns how many deliveries changed.
///
/// A row is due when its first attempt (the oldest, `attempt_log->0`) is older than the cutoff; its
/// log is then rebuilt from the attempts that are still young enough.
pub async fn prune_attempt_logs(client: &Client, now: DateTime<Utc>) -> Result<u64, QueryError> {
    let cutoff = now - chrono::Duration::days(ATTEMPT_LOG_DAYS);
    let cutoff_ms = cutoff.timestamp_millis();
    let mut changed = 0u64;
    for table in ["webhook_deliveries", "integration_deliveries"] {
        loop {
            let sql = {
                // SQLite: `json_each` numbers from 0, `json_group_array(json(value))` keeps each kept
                // attempt a JSON object instead of a quoted string, and `json_extract('$[0].at')`
                // reads the oldest attempt's timestamp, as `attempt_log -> 0 ->> 'at'` does.
                format!(
                    "update {table} set attempt_log = coalesce((\
                       select json_group_array(json(a.value)) from (\
                         select value from json_each(attempt_log) \
                         where cast(json_extract(value, '$.at') as integer) >= $1 \
                         order by key\
                       ) a\
                     ), '[]') \
                     where id in (\
                       select id from {table} \
                       where created_at < $2 and attempt_log <> '[]' \
                         and cast(json_extract(attempt_log, '$[0].at') as integer) < $1 \
                       limit $3\
                     ) \
                     returning id"
                )
            };
            let rows = client
                .query(&sql, &[&cutoff_ms, &cutoff, &PRUNE_BATCH])
                .await?;
            changed += rows.len() as u64;
            if rows.len() < PRUNE_BATCH as usize {
                break;
            }
        }
    }
    Ok(changed)
}

/// The cutoff used by [`prune_attempt_logs`], exposed for tests and adapters.
pub fn attempt_log_cutoff(now: DateTime<Utc>) -> DateTime<Utc> {
    now - chrono::Duration::days(ATTEMPT_LOG_DAYS)
}

/// The cutoff in milliseconds, for a caller that only has the number.
pub fn attempt_log_cutoff_ms(now: DateTime<Utc>) -> i64 {
    now.timestamp_millis() - ATTEMPT_LOG_DAYS * DAY_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attempt_log_age_is_thirty_days() {
        let now = DateTime::from_timestamp_millis(1_788_264_000_000).unwrap();
        assert_eq!(
            attempt_log_cutoff_ms(now),
            now.timestamp_millis() - 30 * DAY_MS
        );
        assert_eq!(
            attempt_log_cutoff(now),
            now - chrono::Duration::days(ATTEMPT_LOG_DAYS)
        );
    }
}
