//! SQL behind the Overview cards and the session-cookie check of the first v2 routes.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/metrics.ts` (`overviewValues`: subscriptions, products, the
//!   28-day revenue rows and every customer of the project);
//! - `apps/server/src/services/metric-history.ts` (`metricHistory` and `ledger`: the transaction
//!   window the daily snapshots are rebuilt from, plus the same customer list);
//! - `apps/server/src/services/sessions.ts` (`sessionUser`) and
//!   `apps/server/src/routes/v2/project-access.ts` (`userProjectPrincipal`), which read the session
//!   and the membership of the dashboard cookie.
//!
//! Rows are the database shape, not the computations: the arithmetic and the JSON live in
//! `fr-api::metrics`, so the MRR table can be the chart engine's (`fr_charts::time::mrr_factor`),
//! exactly like the TypeScript route imports `mrrFactor` from `packages/core/src/charts/time.ts`.
//!
//! Every function takes a [`Client`]. The caller owns the connection: one per request, opened and
//! dropped by the handler, exactly like the TypeScript `deps.db` is one Hyperdrive connection per
//! request.

use crate::db::Row;
use chrono::{DateTime, Utc};

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One row of `products`, as the MRR normalisation reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductRow {
    pub app_id: String,
    pub store_identifier: String,
    pub duration: Option<String>,
}

/// One row of `subscriptions`, as `overviewValues` reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionMetricRow {
    pub app_id: Option<String>,
    pub store: String,
    pub product_identifier: String,
    pub product_plan_identifier: Option<String>,
    pub purchase_date: DateTime<Utc>,
    pub expires_date: Option<DateTime<Utc>>,
    pub grace_period_expires_date: Option<DateTime<Utc>>,
    pub refunded_at: Option<DateTime<Utc>>,
    pub period_type: String,
    pub price_amount: Option<f64>,
    pub price_currency: Option<String>,
    pub price_usd: Option<f64>,
}

/// One row of `customers`, as the new/active customer cards read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerSeenRow {
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
}

/// One row of `transactions`, as the daily snapshots read it.
#[derive(Debug, Clone, PartialEq)]
pub struct LedgerRow {
    pub customer_id: String,
    pub app_id: Option<String>,
    pub store: String,
    pub store_transaction_id: String,
    pub product_identifier: String,
    pub kind: String,
    pub purchased_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub revenue_usd: f64,
}

/// The project's catalog durations (`select * from products where project_id = $1`).
pub async fn products(client: &Client, project_id: &str) -> Result<Vec<ProductRow>, QueryError> {
    let rows = client
        .query(
            "select app_id, store_identifier, duration from products where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| ProductRow {
            app_id: row.get("app_id"),
            store_identifier: row.get("store_identifier"),
            duration: row.get("duration"),
        })
        .collect())
}

/// The project's subscriptions in one environment (`is_sandbox = $2`).
pub async fn subscriptions(
    client: &Client,
    project_id: &str,
    is_sandbox: bool,
) -> Result<Vec<SubscriptionMetricRow>, QueryError> {
    let rows = client
        .query(
            "select app_id, store, product_identifier, product_plan_identifier, purchase_date, \
             expires_date, grace_period_expires_date, refunded_at, period_type, price_amount, \
             price_currency, price_usd from subscriptions \
             where project_id = $1 and is_sandbox = $2",
            &[&project_id, &is_sandbox],
        )
        .await?;
    Ok(rows.into_iter().map(|row| subscription_row(&row)).collect())
}

fn subscription_row(row: &Row) -> SubscriptionMetricRow {
    SubscriptionMetricRow {
        app_id: row.get("app_id"),
        store: row.get("store"),
        product_identifier: row.get("product_identifier"),
        product_plan_identifier: row.get("product_plan_identifier"),
        purchase_date: row.get("purchase_date"),
        expires_date: row.get("expires_date"),
        grace_period_expires_date: row.get("grace_period_expires_date"),
        refunded_at: row.get("refunded_at"),
        period_type: row.get("period_type"),
        price_amount: row.get("price_amount"),
        price_currency: row.get("price_currency"),
        price_usd: row.get("price_usd"),
    }
}

/// `revenue_usd` of the transactions of one environment bought in `[since, now]`, in table order.
///
/// The TypeScript selects the rows and sums them in JavaScript (`txns.reduce`), so the sum order is
/// the table's; the caller seeds them here rather than using `sum()`.
pub async fn revenue_rows(
    client: &Client,
    project_id: &str,
    is_sandbox: bool,
    since: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<Vec<f64>, QueryError> {
    let rows = client
        .query(
            "select revenue_usd from transactions \
             where project_id = $1 and is_sandbox = $2 and purchased_at >= $3 and purchased_at <= $4",
            &[&project_id, &is_sandbox, &since, &now],
        )
        .await?;
    Ok(rows.into_iter().map(|row| row.get("revenue_usd")).collect())
}

/// One transaction of the revenue metric: the columns `GET …/metrics/revenue` reads.
#[derive(Debug, Clone, PartialEq)]
pub struct RevenueMetricRow {
    pub id: String,
    pub store: String,
    pub usd: f64,
    pub app_id: Option<String>,
    pub at: DateTime<Utc>,
    pub kind: String,
    pub country: Option<String>,
    pub tax_amount: Option<f64>,
    pub price_amount: Option<f64>,
}

/// Production transactions of a project bought in an inclusive date range, in table order.
pub async fn revenue_metric_rows(
    client: &Client,
    project_id: &str,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<Vec<RevenueMetricRow>, QueryError> {
    let rows = client
        .query(
            "select id, store, revenue_usd, app_id, purchased_at, kind, country_code, \
             tax_amount, price_amount from transactions \
             where project_id = $1 and is_sandbox = false and purchased_at >= $2 and purchased_at <= $3",
            &[&project_id, &start, &end],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| RevenueMetricRow {
            id: row.get("id"),
            store: row.get("store"),
            usd: row.get("revenue_usd"),
            app_id: row.get("app_id"),
            at: row.get("purchased_at"),
            kind: row.get("kind"),
            country: row.get("country_code"),
            tax_amount: row.get("tax_amount"),
            price_amount: row.get("price_amount"),
        })
        .collect())
}

/// Every customer of the project, whatever their environment.
///
/// The TypeScript reads the whole table: the customer cards are not split by the sandbox toggle.
pub async fn customers_seen(
    client: &Client,
    project_id: &str,
) -> Result<Vec<CustomerSeenRow>, QueryError> {
    let rows = client
        .query(
            "select first_seen, last_seen from customers where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| CustomerSeenRow {
            first_seen: row.get("first_seen"),
            last_seen: row.get("last_seen"),
        })
        .collect())
}

/// The transactions `metricHistory`'s `ledger` rebuilds the daily snapshots from:
/// one environment, bought at or before `now`, whose period touches `from`.
///
/// The `or` is the TypeScript's `or(gte(purchasedAt, from), gte(expiresAt, from), isNull(expiresAt))`:
/// a yearly purchase from last month is still in the window because its period reaches into it.
pub async fn ledger_rows(
    client: &Client,
    project_id: &str,
    is_sandbox: bool,
    now: DateTime<Utc>,
    from: DateTime<Utc>,
) -> Result<Vec<LedgerRow>, QueryError> {
    let rows = client
        .query(
            "select customer_id, app_id, store, store_transaction_id, product_identifier, kind, \
             purchased_at, expires_at, revenue_usd from transactions \
             where project_id = $1 and is_sandbox = $2 and purchased_at <= $3 \
             and (purchased_at >= $4 or expires_at >= $4 or expires_at is null)",
            &[&project_id, &is_sandbox, &now, &from],
        )
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| LedgerRow {
            customer_id: row.get("customer_id"),
            app_id: row.get("app_id"),
            store: row.get("store"),
            store_transaction_id: row.get("store_transaction_id"),
            product_identifier: row.get("product_identifier"),
            kind: row.get("kind"),
            purchased_at: row.get("purchased_at"),
            expires_at: row.get("expires_at"),
            revenue_usd: row.get("revenue_usd"),
        })
        .collect())
}

/// `sessionUser`: the user of an unexpired dashboard session, or `None`.
pub async fn session_user_id(
    client: &Client,
    session_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select user_id from sessions where id = $1 and expires_at > $2 limit 1",
            &[&session_id, &now],
        )
        .await?;
    Ok(row.map(|row| row.get("user_id")))
}

/// The user's role in the project (`userProjectPrincipal`), or `None` when they are not a member.
pub async fn membership_role(
    client: &Client,
    user_id: &str,
    project_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select role from memberships where user_id = $1 and project_id = $2 limit 1",
            &[&user_id, &project_id],
        )
        .await?;
    Ok(row.map(|row| row.get("role")))
}
