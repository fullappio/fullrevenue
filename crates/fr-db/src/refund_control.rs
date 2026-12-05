//! Refund Control writes (`services/refunds.ts`): the `refund_requests` rows Apple's
//! CONSUMPTION_REQUEST, REFUND and REFUND_DECLINED notifications and every store's refunds create,
//! the answer's attempts and the tick's retries. The dashboard reads are in [`crate::lifecycle`].

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::{Executor, Row};
use crate::models::QueryError;

/// One `refund_requests` row, as the answer and its retries read it.
#[derive(Debug, Clone, PartialEq)]
pub struct RefundRequest {
    pub id: String,
    pub project_id: String,
    pub app_id: Option<String>,
    pub store: String,
    pub is_sandbox: bool,
    pub transaction_id: String,
    pub consumption_status: String,
    pub consumption: Option<Value>,
    pub attempts: i32,
    pub last_error: Option<String>,
    pub deadline_at: Option<DateTime<Utc>>,
    pub next_attempt_at: Option<DateTime<Utc>>,
    pub sent_at: Option<DateTime<Utc>>,
    pub outcome: String,
}

const COLUMNS: &str = "id, project_id, app_id, store, is_sandbox, transaction_id, \
                       consumption_status, consumption, attempts, last_error, deadline_at, \
                       next_attempt_at, sent_at, outcome";

fn from_row(row: &Row) -> RefundRequest {
    RefundRequest {
        id: row.get("id"),
        project_id: row.get("project_id"),
        app_id: row.get("app_id"),
        store: row.get("store"),
        is_sandbox: row.get("is_sandbox"),
        transaction_id: row.get("transaction_id"),
        consumption_status: row.get("consumption_status"),
        consumption: row.get("consumption"),
        attempts: row.get("attempts"),
        last_error: row.get("last_error"),
        deadline_at: row.get("deadline_at"),
        next_attempt_at: row.get("next_attempt_at"),
        sent_at: row.get("sent_at"),
        outcome: row.get("outcome"),
    }
}

/// The request for one transaction of one store, if any.
pub async fn by_transaction(
    client: &Client,
    project_id: &str,
    store: &str,
    transaction_id: &str,
) -> Result<Option<RefundRequest>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {COLUMNS} from refund_requests \
                 where project_id = $1 and store = $2 and transaction_id = $3 limit 1"
            ),
            &[&project_id, &store, &transaction_id],
        )
        .await?;
    Ok(row.as_ref().map(from_row))
}

/// One request by id.
pub async fn by_id(client: &Client, id: &str) -> Result<Option<RefundRequest>, QueryError> {
    let row = client
        .query_opt(
            &format!("select {COLUMNS} from refund_requests where id = $1"),
            &[&id],
        )
        .await?;
    Ok(row.as_ref().map(from_row))
}

/// The columns a new request (or a re-decided one) sets.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestValues {
    pub project_id: String,
    pub app_id: Option<String>,
    pub customer_id: Option<String>,
    pub app_user_id: Option<String>,
    pub store: String,
    pub is_sandbox: bool,
    pub transaction_id: String,
    pub original_transaction_id: Option<String>,
    pub product_id: Option<String>,
    pub amount_usd: Option<f64>,
    pub reason: Option<String>,
    pub requested_at: DateTime<Utc>,
    pub deadline_at: Option<DateTime<Utc>>,
    pub policy_id: Option<String>,
    pub policy_name: Option<String>,
    pub preference: Option<String>,
    pub consumption_status: String,
    pub consumption: Option<Value>,
    pub last_error: Option<String>,
    pub next_attempt_at: Option<DateTime<Utc>>,
    pub outcome: String,
    pub outcome_at: Option<DateTime<Utc>>,
}

/// Inserts a request unless one exists for the transaction (`onConflictDoNothing`): `true` when
/// this call inserted it.
pub async fn insert(
    client: &Client,
    id: &str,
    values: &RequestValues,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let consumption = values.consumption.as_ref().map(Value::to_string);
    let inserted = client
        .execute(
            "insert into refund_requests (id, project_id, app_id, customer_id, app_user_id, store, \
             is_sandbox, transaction_id, original_transaction_id, product_id, amount_usd, reason, \
             requested_at, deadline_at, policy_id, policy_name, preference, consumption_status, \
             consumption, last_error, next_attempt_at, outcome, outcome_at, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, \
             $18, $19, $20, $21, $22, $23, $24) \
             on conflict (project_id, store, transaction_id) do nothing",
            &[
                &id,
                &values.project_id,
                &values.app_id,
                &values.customer_id,
                &values.app_user_id,
                &values.store,
                &values.is_sandbox,
                &values.transaction_id,
                &values.original_transaction_id,
                &values.product_id,
                &values.amount_usd,
                &values.reason,
                &values.requested_at,
                &values.deadline_at,
                &values.policy_id,
                &values.policy_name,
                &values.preference,
                &values.consumption_status,
                &consumption,
                &values.last_error,
                &values.next_attempt_at,
                &values.outcome,
                &values.outcome_at,
                &now,
            ],
        )
        .await?;
    Ok(inserted > 0)
}

/// Re-decides an existing request (a repeated CONSUMPTION_REQUEST after a failed or pending
/// answer): every decided column is replaced, the attempts and the outcome are kept.
pub async fn redecide(client: &Client, id: &str, values: &RequestValues) -> Result<(), QueryError> {
    let consumption = values.consumption.as_ref().map(Value::to_string);
    client
        .execute(
            "update refund_requests set app_id = $2, customer_id = $3, app_user_id = $4, \
             is_sandbox = $5, original_transaction_id = $6, product_id = $7, amount_usd = $8, \
             reason = $9, requested_at = $10, deadline_at = $11, policy_id = $12, \
             policy_name = $13, preference = $14, consumption_status = $15, consumption = $16, \
             last_error = $17, next_attempt_at = $18 where id = $1",
            &[
                &id,
                &values.app_id,
                &values.customer_id,
                &values.app_user_id,
                &values.is_sandbox,
                &values.original_transaction_id,
                &values.product_id,
                &values.amount_usd,
                &values.reason,
                &values.requested_at,
                &values.deadline_at,
                &values.policy_id,
                &values.policy_name,
                &values.preference,
                &values.consumption_status,
                &consumption,
                &values.last_error,
                &values.next_attempt_at,
            ],
        )
        .await?;
    Ok(())
}

/// What one answer attempt changes.
#[derive(Debug, Clone, PartialEq)]
pub struct Attempt {
    pub consumption_status: String,
    pub attempts: i32,
    pub next_attempt_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    pub sent_at: Option<DateTime<Utc>>,
}

/// Records one attempt (or the closing of the window) and returns the row.
pub async fn record_attempt(
    client: &Client,
    id: &str,
    attempt: &Attempt,
) -> Result<Option<RefundRequest>, QueryError> {
    client
        .execute(
            "update refund_requests set consumption_status = $2, attempts = $3, \
             next_attempt_at = $4, last_error = $5, sent_at = coalesce($6, sent_at) where id = $1",
            &[
                &id,
                &attempt.consumption_status,
                &attempt.attempts,
                &attempt.next_attempt_at,
                &attempt.last_error,
                &attempt.sent_at,
            ],
        )
        .await?;
    by_id(client, id).await
}

const DUE_NOW: &str = "consumption_status = 'pending' \
     and (next_attempt_at is null or next_attempt_at <= $1) \
     and project_id not in (select id from projects where move_state is not null)";

/// `retryDueConsumption`'s select: pending answers whose next attempt is due, nearest deadline
/// first, of projects that are not moving.
pub async fn due_retries(
    client: &Client,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<RefundRequest>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {COLUMNS} from refund_requests where {DUE_NOW} \
                 order by deadline_at, id limit $2"
            ),
            &[&now, &limit],
        )
        .await?;
    Ok(rows.iter().map(from_row).collect())
}

/// Claims one due retry until `until`, so an overlapping tick does not answer it twice: `false`
/// when another tick claimed it first.
pub async fn claim_retry(
    client: &Client,
    id: &str,
    now: DateTime<Utc>,
    until: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let claimed = client
        .execute(
            &format!("update refund_requests set next_attempt_at = $3 where id = $2 and {DUE_NOW}"),
            &[&now, &id, &until],
        )
        .await?;
    Ok(claimed > 0)
}

/// `noteRefund`'s lookup: the latest request of this transaction, or (given the chain) the latest
/// pending request of the chain. Returns its id and outcome.
pub async fn refund_match(
    client: &Client,
    project_id: &str,
    store: &str,
    transaction_id: &str,
    original_transaction_id: Option<&str>,
) -> Result<Option<(String, String)>, QueryError> {
    let row = match original_transaction_id {
        Some(original) => {
            client
                .query_opt(
                    "select id, outcome from refund_requests where project_id = $1 and store = $2 \
                     and (transaction_id = $3 or (original_transaction_id = $4 and outcome = 'pending')) \
                     order by requested_at desc limit 1",
                    &[&project_id, &store, &transaction_id, &original],
                )
                .await?
        }
        None => {
            client
                .query_opt(
                    "select id, outcome from refund_requests where project_id = $1 and store = $2 \
                     and transaction_id = $3 order by requested_at desc limit 1",
                    &[&project_id, &store, &transaction_id],
                )
                .await?
        }
    };
    Ok(row.map(|row| (row.get("id"), row.get("outcome"))))
}

/// Sets a request's outcome (`approved` or `declined`).
pub async fn set_outcome(
    client: &Client,
    id: &str,
    outcome: &str,
    at: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update refund_requests set outcome = $2, outcome_at = $3 where id = $1",
            &[&id, &outcome, &at],
        )
        .await?;
    Ok(())
}

/// `noteAppleRefund`: a pending request of this transaction is approved.
pub async fn approve_pending(
    client: &Client,
    project_id: &str,
    store: &str,
    transaction_id: &str,
    at: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update refund_requests set outcome = 'approved', outcome_at = $4 \
             where project_id = $1 and store = $2 and transaction_id = $3 and outcome = 'pending'",
            &[&project_id, &store, &transaction_id, &at],
        )
        .await?;
    Ok(())
}

/// The customer that owns a store transaction: the subscription chain of `original_transaction_id`
/// first, then the one-time purchase of `transaction_id`.
pub async fn owner_of_transaction(
    client: &Client,
    project_id: &str,
    store: &str,
    transaction_id: &str,
    original_transaction_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select customer_id from subscriptions where project_id = $1 and store = $2 \
             and store_key = $3 limit 1",
            &[&project_id, &store, &original_transaction_id],
        )
        .await?;
    if let Some(row) = row {
        return Ok(Some(row.get("customer_id")));
    }
    let row = client
        .query_opt(
            "select customer_id from non_subscriptions where project_id = $1 and store = $2 \
             and store_transaction_id = $3 limit 1",
            &[&project_id, &store, &transaction_id],
        )
        .await?;
    Ok(row.map(|row| row.get("customer_id")))
}

/// What one product grants in an in-app currency and the customer's balance (`customerFacts`):
/// the first currency of the project whose grants name the product.
pub async fn currency_grant(
    client: &Client,
    project_id: &str,
    product_id: &str,
    customer_id: &str,
) -> Result<Option<(String, i64, i64)>, QueryError> {
    let rows = client
        .query(
            "select code, product_grants from virtual_currencies where project_id = $1 \
             order by created_at, code",
            &[&project_id],
        )
        .await?;
    for row in &rows {
        let grants: Value = row
            .get::<_, Option<Value>>("product_grants")
            .unwrap_or_default();
        let Some(grant) = grants.as_array().into_iter().flatten().find(|grant| {
            grant
                .get("product_ids")
                .and_then(Value::as_array)
                .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(product_id)))
        }) else {
            continue;
        };
        let code: String = row.get("code");
        let amount = grant.get("amount").and_then(Value::as_i64).unwrap_or(0);
        let balance = client
            .query_opt(
                "select balance from virtual_currency_balances where customer_id = $1 and code = $2",
                &[&customer_id, &code],
            )
            .await?
            .map(|row| row.get::<_, i64>("balance"))
            .unwrap_or(0);
        return Ok(Some((code, amount, balance)));
    }
    Ok(None)
}

/// `spentOfGrant`: how much of one purchase's currency grant is spent. Spends use the oldest
/// credits first, so this grant is spent once everything credited before it is. `None` when the
/// ledger has no grant for this transaction. Returns `(spent, granted)`.
pub async fn spent_of_grant(
    client: &Client,
    project_id: &str,
    customer_id: &str,
    code: &str,
    transaction_id: &str,
) -> Result<Option<(i64, i64)>, QueryError> {
    let rows = client
        .query(
            "select amount, source, source_key from virtual_currency_transactions \
             where project_id = $1 and customer_id = $2 and code = $3 order by created_at, id",
            &[&project_id, &customer_id, &code],
        )
        .await?;
    let ledger: Vec<(i64, String, Option<String>)> = rows
        .iter()
        .map(|row| (row.get("amount"), row.get("source"), row.get("source_key")))
        .collect();
    let Some(at) = ledger.iter().position(|(amount, source, key)| {
        source == "purchase" && key.as_deref() == Some(transaction_id) && *amount > 0
    }) else {
        return Ok(None);
    };
    let of = ledger[at].0;
    let credited_before: i64 = ledger[..at]
        .iter()
        .map(|(amount, ..)| (*amount).max(0))
        .sum();
    let spent_total: i64 = ledger.iter().map(|(amount, ..)| (-*amount).max(0)).sum();
    Ok(Some(((spent_total - credited_before).max(0).min(of), of)))
}

/// A product's duration (ISO 8601), by its store identifier in one app.
pub async fn product_duration(
    client: &Client,
    project_id: &str,
    app_id: &str,
    store_identifier: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select duration from products where project_id = $1 and app_id = $2 \
             and store_identifier = $3 limit 1",
            &[&project_id, &app_id, &store_identifier],
        )
        .await?;
    Ok(row.and_then(|row| row.get("duration")))
}

/// The first of `keys` that names a product of the app (`productKeysFor` order).
pub async fn product_by_keys(
    client: &Client,
    project_id: &str,
    app_id: &str,
    keys: &[String],
) -> Result<Option<String>, QueryError> {
    let keys_param: Vec<String> = keys.to_vec();
    let rows = client
        .query(
            "select id, store_identifier from products where project_id = $1 and app_id = $2 \
             and store_identifier = any($3)",
            &[&project_id, &app_id, &keys_param],
        )
        .await?;
    Ok(keys.iter().find_map(|key| {
        rows.iter()
            .find(|row| row.get::<_, String>("store_identifier") == *key)
            .map(|row| row.get::<_, String>("id"))
    }))
}
