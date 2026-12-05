//! Stored exact counts of large projects (`customer_counts`).
//!
//! Source: `apps/server/src/services/customer-counts.ts` (`exactCount` and `runCountJobs`). A count
//! row is keyed by a hash of the project, the kind and its spec; the tick walks the project in id
//! order from `cursor`, keeps the running totals in `partial` and writes only while it holds the
//! lease (`lease_until`), so two ticks never count the same pass. The counters themselves are in
//! `fr-api`'s `customer_counts` module; this module is the table.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::{Executor, Row};
use crate::models::QueryError;

/// One row of `customer_counts`.
#[derive(Debug, Clone, PartialEq)]
pub struct CountRow {
    pub key: String,
    pub project_id: String,
    pub kind: String,
    pub spec: Value,
    pub result: Option<Value>,
    pub counted_at: Option<DateTime<Utc>>,
    /// `pending` (waiting for the tick) or `idle` (counted).
    pub state: String,
    pub as_of: Option<DateTime<Utc>>,
    pub cursor: Option<String>,
    pub partial: Option<Value>,
    pub lease_until: Option<DateTime<Utc>>,
    pub requested_at: DateTime<Utc>,
    pub read_at: DateTime<Utc>,
}

const COLUMNS: &str = "key, project_id, kind, spec, result, counted_at, state, as_of, cursor, \
                       partial, lease_until, requested_at, read_at";

fn from_row(row: &Row) -> CountRow {
    CountRow {
        key: row.get("key"),
        project_id: row.get("project_id"),
        kind: row.get("kind"),
        spec: row.get("spec"),
        result: row.get("result"),
        counted_at: row.get("counted_at"),
        state: row.get("state"),
        as_of: row.get("as_of"),
        cursor: row.get("cursor"),
        partial: row.get("partial"),
        lease_until: row.get("lease_until"),
        requested_at: row.get("requested_at"),
        read_at: row.get("read_at"),
    }
}

/// The stored count of `key`, if any.
pub async fn find(client: &Client, key: &str) -> Result<Option<CountRow>, QueryError> {
    let rows = client
        .query(
            &format!("select {COLUMNS} from customer_counts where key = $1 limit 1"),
            &[&key],
        )
        .await?;
    Ok(rows.first().map(from_row))
}

/// A new pending count (`onConflictDoNothing`: two first requests ask once).
pub async fn insert_pending(
    client: &Client,
    key: &str,
    project_id: &str,
    kind: &str,
    spec: &Value,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into customer_counts (key, project_id, kind, spec, state, requested_at, read_at) \
             values ($1, $2, $3, $4, 'pending', $5, $5) on conflict (key) do nothing",
            &[&key, &project_id, &kind, spec, &now],
        )
        .await?;
    Ok(())
}

/// The count was read now; `refresh` also queues a new pass (a stale idle count).
pub async fn touch(
    client: &Client,
    key: &str,
    now: DateTime<Utc>,
    refresh: bool,
) -> Result<(), QueryError> {
    let sql = if refresh {
        "update customer_counts set read_at = $2, state = 'pending', requested_at = $2, \
           cursor = null, partial = null, as_of = null where key = $1"
    } else {
        "update customer_counts set read_at = $2 where key = $1"
    };
    client.execute(sql, &[&key, &now]).await?;
    Ok(())
}

/// Counts nobody read since `before` are removed.
pub async fn prune(client: &Client, before: DateTime<Utc>) -> Result<u64, QueryError> {
    Ok(client
        .execute("delete from customer_counts where read_at < $1", &[&before])
        .await?)
}

/// The oldest pending count that no tick holds.
pub async fn next_due(client: &Client, now: DateTime<Utc>) -> Result<Option<CountRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {COLUMNS} from customer_counts \
                 where state = 'pending' and (lease_until is null or lease_until < $1) \
                 order by requested_at asc limit 1"
            ),
            &[&now],
        )
        .await?;
    Ok(rows.first().map(from_row))
}

/// Takes the lease on a pending count; false when another tick took it first.
pub async fn lease(
    client: &Client,
    key: &str,
    now: DateTime<Utc>,
    until: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let rows = client
        .query(
            "update customer_counts set lease_until = $3 \
             where key = $1 and state = 'pending' and (lease_until is null or lease_until < $2) \
             returning key",
            &[&key, &now, &until],
        )
        .await?;
    Ok(!rows.is_empty())
}

/// Removes a count of a kind this server does not know.
pub async fn delete(client: &Client, key: &str) -> Result<(), QueryError> {
    client
        .execute("delete from customer_counts where key = $1", &[&key])
        .await?;
    Ok(())
}

/// Progress after one page, written only under this tick's lease.
pub async fn save_progress(
    client: &Client,
    key: &str,
    lease: DateTime<Utc>,
    cursor: Option<&str>,
    partial: &Value,
    as_of: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update customer_counts set cursor = $3, partial = $4, as_of = $5 \
             where key = $1 and lease_until = $2",
            &[&key, &lease, &cursor, partial, &as_of],
        )
        .await?;
    Ok(())
}

/// The finished count: the result is stored and the row goes idle.
pub async fn finish(
    client: &Client,
    key: &str,
    lease: DateTime<Utc>,
    result: &Value,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update customer_counts set result = $3, counted_at = $4, state = 'idle', \
               cursor = null, partial = null, as_of = null, lease_until = null \
             where key = $1 and lease_until = $2",
            &[&key, &lease, result, &now],
        )
        .await?;
    Ok(())
}

/// The budget ran out: the lease is given back and the next tick goes on from the cursor.
pub async fn release(client: &Client, key: &str, lease: DateTime<Utc>) -> Result<(), QueryError> {
    client
        .execute(
            "update customer_counts set lease_until = null where key = $1 and lease_until = $2",
            &[&key, &lease],
        )
        .await?;
    Ok(())
}

/// A count that failed waits until `retry_at` and goes to the back of the queue.
pub async fn fail(
    client: &Client,
    key: &str,
    lease: DateTime<Utc>,
    retry_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update customer_counts set lease_until = $3, requested_at = $4 \
             where key = $1 and lease_until = $2",
            &[&key, &lease, &retry_at, &now],
        )
        .await?;
    Ok(())
}
