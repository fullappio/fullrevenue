//! The transaction feed behind the Overview's "Recent transactions" panel.
//!
//! Source: `apps/server/src/routes/v2/extensions.ts` (`GET /v2/projects/{project_id}/transactions`):
//!
//! ```sql
//! select t.*, c.original_app_user_id
//! from transactions t join customers c on c.id = t.customer_id
//! where t.project_id = $1 [and t.is_sandbox = $2] [and t.customer_id = $3]
//!   [(t.purchased_at, t.id) < (cursor.purchased_at, cursor.id)]
//! order by t.purchased_at desc, t.id desc
//! limit $4
//! ```
//!
//! The route passes `limit + 1` and keeps the extra row only to know whether a next page exists,
//! exactly like the TypeScript. The cursor lookup is scoped to the project only (not to the
//! environment or customer filter), as in the TypeScript, so a cursor from another filter still
//! moves the page rather than answering 400.
//!
//! Two comparisons the TypeScript makes in JavaScript stay here, in SQL, so the two servers page
//! identically: the tuple `(purchased_at, id)` comparison and the text collation of `id`.

use crate::db::Row;
use chrono::{DateTime, Utc};

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One `transactions` row joined with its customer's original app user id.
#[derive(Debug, Clone, PartialEq)]
pub struct TransactionFeedRow {
    pub id: String,
    pub customer_id: String,
    /// `customers.original_app_user_id`: what the API calls the transaction's `customer_id`.
    pub app_user_id: String,
    pub app_id: Option<String>,
    pub store: String,
    pub store_transaction_id: String,
    pub product_identifier: String,
    pub kind: String,
    pub is_sandbox: bool,
    pub purchased_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revenue_usd: f64,
    pub price_amount: Option<f64>,
    pub price_currency: Option<String>,
    pub country_code: Option<String>,
}

fn from_row(row: &Row) -> TransactionFeedRow {
    TransactionFeedRow {
        id: row.get("id"),
        customer_id: row.get("customer_id"),
        app_user_id: row.get("app_user_id"),
        app_id: row.get("app_id"),
        store: row.get("store"),
        store_transaction_id: row.get("store_transaction_id"),
        product_identifier: row.get("product_identifier"),
        kind: row.get("kind"),
        is_sandbox: row.get("is_sandbox"),
        purchased_at: row.get("purchased_at"),
        expires_at: row.get("expires_at"),
        revenue_usd: row.get("revenue_usd"),
        price_amount: row.get("price_amount"),
        price_currency: row.get("price_currency"),
        country_code: row.get("country_code"),
    }
}

/// One page of the feed, newest first. `after` is the `(purchased_at, id)` of the cursor row.
pub async fn list(
    client: &Client,
    project_id: &str,
    environment: Option<bool>,
    customer_id: Option<&str>,
    after: Option<(DateTime<Utc>, String)>,
    limit: i64,
) -> Result<Vec<TransactionFeedRow>, QueryError> {
    let (after_at, after_id) = match after {
        Some((at, id)) => (Some(at), Some(id)),
        None => (None, None),
    };
    let rows = client
        .query(
            "select t.id, t.customer_id, c.original_app_user_id as app_user_id, t.app_id, \
                    t.store, t.store_transaction_id, t.product_identifier, t.kind, \
                    t.is_sandbox, t.purchased_at, t.expires_at, t.revenue_usd, t.price_amount, \
                    t.price_currency, t.country_code \
             from transactions t join customers c on c.id = t.customer_id \
             where t.project_id = $1 \
               and ($2::boolean is null or t.is_sandbox = $2) \
               and ($3::text is null or t.customer_id = $3) \
               and ($4::timestamptz is null or (t.purchased_at, t.id) < ($4::timestamptz, $5::text)) \
             order by t.purchased_at desc, t.id desc \
             limit $6",
            &[
                &project_id,
                &environment,
                &customer_id,
                &after_at,
                &after_id,
                &limit,
            ],
        )
        .await?;
    Ok(rows.iter().map(from_row).collect())
}

/// The cursor row's `(purchased_at, id)`, when it is a transaction of this project (`starting_after`
/// lookup). `None` is the TypeScript's 400 `starting_after does not match a transaction`.
pub async fn cursor(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<(DateTime<Utc>, String)>, QueryError> {
    let row = client
        .query_opt(
            "select purchased_at, id from transactions where project_id = $1 and id = $2 limit 1",
            &[&project_id, &id],
        )
        .await?;
    Ok(row.map(|row| (row.get("purchased_at"), row.get("id"))))
}
