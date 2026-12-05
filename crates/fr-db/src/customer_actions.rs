//! The database reads and writes behind the dashboard's customer and subscription actions.
//!
//! Sources: `apps/server/src/repo/customers.ts` (`aliasesOf`), `apps/server/src/routes/v2/customers.ts`
//! (`GET …/customers/{id}/aliases`, the subscription transaction chain),
//! `apps/server/src/routes/v2/extensions.ts` (the project event log), `apps/server/src/routes/v2/customer-extras.ts`
//! (the transfer's updates) and `apps/server/src/services/virtual-currencies.ts` (`adjust`).
//!
//! Everything else those routes write goes through queries that already existed for the SDK and v1
//! surfaces: `rest_v1::{insert_promotional, promotional_chains, expire_promotional,
//! set_offering_override, delete_customer}`, `models::{get_or_create_customer, aliases_of,
//! attributes_for, upsert_attributes}` and `purchases::*`.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;
use crate::notifications::NotificationAppRow;

// ---- Aliases -----------------------------------------------------------------------------------

/// One `customer_aliases` row, as `GET …/aliases` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasRow {
    pub app_user_id: String,
    pub created_at: DateTime<Utc>,
}

/// Every alias of one customer.
pub async fn customer_aliases(
    client: &Client,
    customer_id: &str,
) -> Result<Vec<AliasRow>, QueryError> {
    let rows = client
        .query(
            "select app_user_id, created_at from customer_aliases \
             where customer_id = $1 order by app_user_id",
            &[&customer_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| AliasRow {
            app_user_id: row.get("app_user_id"),
            created_at: row.get("created_at"),
        })
        .collect())
}

// ---- Project event log -------------------------------------------------------------------------

/// Newest first over the whole project, keyset-paginated on `(event_timestamp_ms, id)`.
///
/// `limit` is `limit + 1` from the caller. `Ok(None)` when `starting_after` is not an event of this
/// project, which the TypeScript answers with a 400. The cursor is looked up under the project alone,
/// not under the environment, type or customer filters, exactly like the route.
///
/// An empty `include_types` binds `NULL` and lets every type through; an empty `exclude_types` does
/// the same for `<> all`. That is the original `cardinality(…array…) = 0 or` guard, spelled so both
/// dialects understand it (`cardinality` has no SQLite spelling).
#[allow(clippy::too_many_arguments)]
pub async fn project_events(
    client: &Client,
    project_id: &str,
    environment: Option<&str>,
    include_types: &[String],
    exclude_types: &[String],
    customer_id: Option<&str>,
    limit: i64,
    starting_after: Option<&str>,
) -> Result<Option<Vec<crate::customers::CustomerEventRow>>, QueryError> {
    let mut cursor: Option<(i64, String)> = None;
    if let Some(after) = starting_after {
        let row = client
            .query_opt(
                "select event_timestamp_ms, id from events where project_id = $1 and id = $2 limit 1",
                &[&project_id, &after],
            )
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        cursor = Some((row.get("event_timestamp_ms"), row.get("id")));
    }
    let (cursor_at, cursor_id) = match &cursor {
        Some((at, id)) => (Some(*at), Some(id.clone())),
        None => (None, None),
    };
    // An empty filter array binds `NULL`, which the `is null` arm reads as "no filter".
    let include = (!include_types.is_empty()).then(|| include_types.to_vec());
    let exclude = (!exclude_types.is_empty()).then(|| exclude_types.to_vec());
    let rows = client
        .query(
            "select id, app_id, type, payload, created_at, event_timestamp_ms from events \
             where project_id = $1 \
               and ($2::text is null or environment = $2::text) \
               and ($3::text[] is null or type = any($3::text[])) \
               and ($4::text[] is null or type <> all($4::text[])) \
               and ($5::text is null or customer_id = $5::text) \
               and ($6::bigint is null or (event_timestamp_ms, id) < ($6::bigint, $7::text)) \
             order by event_timestamp_ms desc, id desc limit $8",
            &[
                &project_id,
                &environment,
                &include,
                &exclude,
                &customer_id,
                &cursor_at,
                &cursor_id,
                &limit,
            ],
        )
        .await?;
    Ok(Some(
        rows.iter()
            .map(|row| crate::customers::CustomerEventRow {
                id: row.get("id"),
                app_id: row.get("app_id"),
                event_type: row.get("type"),
                payload: row.get("payload"),
                created_at: row.get("created_at"),
                event_timestamp_ms: row.get("event_timestamp_ms"),
            })
            .collect(),
    ))
}

// ---- Transactions of one customer --------------------------------------------------------------

/// One `transactions` row with every column the subscription and purchase shapes read.
#[derive(Debug, Clone, PartialEq)]
pub struct TransactionRow {
    pub id: String,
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
    pub tax_amount: Option<f64>,
}

/// A customer's transactions, newest first with ties by id (`chainTransactions` reads them all).
pub async fn transactions_for_customer_full(
    client: &Client,
    project_id: &str,
    customer_id: &str,
) -> Result<Vec<TransactionRow>, QueryError> {
    let rows = client
        .query(
            "select id, store, store_transaction_id, product_identifier, kind, is_sandbox, \
                    purchased_at, expires_at, revenue_usd, price_amount, price_currency, \
                    country_code, tax_amount \
             from transactions where project_id = $1 and customer_id = $2 \
             order by purchased_at desc, id desc",
            &[&project_id, &customer_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| TransactionRow {
            id: row.get("id"),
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
            tax_amount: row.get("tax_amount"),
        })
        .collect())
}

// ---- Win-back offers ---------------------------------------------------------------------------

/// One App Store chain's win-back eligibility (`GET …/win_back_offers`).
#[derive(Debug, Clone, PartialEq)]
pub struct WinBackRow {
    pub subscription_id: String,
    pub product_identifier: String,
    pub store: String,
    pub original_purchase_date: DateTime<Utc>,
    pub offer_ids: Vec<String>,
    pub updated_at: Option<DateTime<Utc>>,
}

/// The customer's App Store chains, oldest first, with the offers Apple says may be redeemed.
pub async fn win_back_offers(
    client: &Client,
    customer_id: &str,
) -> Result<Vec<WinBackRow>, QueryError> {
    let rows = client
        .query(
            "select id, product_identifier, store, original_purchase_date, \
                    eligible_win_back_offer_ids, win_back_offers_at \
             from subscriptions \
             where customer_id = $1 and store in ('app_store', 'mac_app_store') \
             order by original_purchase_date, id",
            &[&customer_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| {
            let offers: Option<Value> = row.get("eligible_win_back_offer_ids");
            WinBackRow {
                subscription_id: row.get("id"),
                product_identifier: row.get("product_identifier"),
                store: row.get("store"),
                original_purchase_date: row.get("original_purchase_date"),
                offer_ids: offers
                    .and_then(|value| serde_json::from_value(value).ok())
                    .unwrap_or_default(),
                updated_at: row.get("win_back_offers_at"),
            }
        })
        .collect())
}

// ---- Transfers ---------------------------------------------------------------------------------

/// `update subscriptions set customer_id = $target where id = any($ids)`.
pub async fn move_subscriptions(
    client: &Client,
    ids: &[String],
    target_customer_id: &str,
) -> Result<(), QueryError> {
    if ids.is_empty() {
        return Ok(());
    }
    client
        .execute(
            "update subscriptions set customer_id = $2 where id = any($1::text[])",
            &[&ids, &target_customer_id],
        )
        .await?;
    Ok(())
}

/// `update non_subscriptions set customer_id = $target where id = any($ids)`.
pub async fn move_purchases(
    client: &Client,
    ids: &[String],
    target_customer_id: &str,
) -> Result<(), QueryError> {
    if ids.is_empty() {
        return Ok(());
    }
    client
        .execute(
            "update non_subscriptions set customer_id = $2 where id = any($1::text[])",
            &[&ids, &target_customer_id],
        )
        .await?;
    Ok(())
}

/// The transaction rows of a moved subscription chain (`store` + `product_identifier`).
pub async fn move_subscription_transactions(
    client: &Client,
    source_customer_id: &str,
    target_customer_id: &str,
    store: &str,
    product_identifier: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update transactions set customer_id = $2 \
             where customer_id = $1 and store = $3 and product_identifier = $4",
            &[
                &source_customer_id,
                &target_customer_id,
                &store,
                &product_identifier,
            ],
        )
        .await?;
    Ok(())
}

/// The transaction rows of a moved one-time purchase (`store` + `store_transaction_id`).
pub async fn move_purchase_transactions(
    client: &Client,
    source_customer_id: &str,
    target_customer_id: &str,
    store: &str,
    store_transaction_id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update transactions set customer_id = $2 \
             where customer_id = $1 and store = $3 and store_transaction_id = $4",
            &[
                &source_customer_id,
                &target_customer_id,
                &store,
                &store_transaction_id,
            ],
        )
        .await?;
    Ok(())
}

// ---- In-app currency ledger --------------------------------------------------------------------

/// `adjust` (`services/virtual-currencies.ts`): one signed ledger row, then the cached balance.
///
/// Returns the ledger id, or `None` when `source_key` was already applied (the unique
/// `(project_id, code, source, source_key)` makes a replayed key a no-op; a null key never conflicts).
#[allow(clippy::too_many_arguments)]
pub async fn adjust_virtual_currency(
    client: &Client,
    project_id: &str,
    customer_id: &str,
    code: &str,
    amount: i32,
    source: &str,
    source_key: Option<&str>,
    reference: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Option<String>, QueryError> {
    let id = crate::purchases::new_id(client, "vct_", 16).await?;
    let rows = client
        .query(
            "insert into virtual_currency_transactions \
                 (id, project_id, customer_id, code, amount, source, source_key, reference, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             on conflict do nothing returning id",
            &[
                &id,
                &project_id,
                &customer_id,
                &code,
                &amount,
                &source,
                &source_key,
                &reference,
                &now,
            ],
        )
        .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    client
        .execute(
            "insert into virtual_currency_balances (customer_id, code, balance) values ($1, $2, $3) \
             on conflict (customer_id, code) do update \
             set balance = virtual_currency_balances.balance + excluded.balance",
            &[&customer_id, &code, &amount],
        )
        .await?;
    Ok(Some(id))
}

/// `update_balance` (no ledger): the cached balance only.
pub async fn bump_virtual_currency_balance(
    client: &Client,
    customer_id: &str,
    code: &str,
    amount: i32,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into virtual_currency_balances (customer_id, code, balance) values ($1, $2, $3) \
             on conflict (customer_id, code) do update \
             set balance = virtual_currency_balances.balance + excluded.balance",
            &[&customer_id, &code, &amount],
        )
        .await?;
    Ok(())
}

/// The balances of the currencies named in a batch, for the "cannot go below zero" check.
pub async fn balances_for_codes(
    client: &Client,
    customer_id: &str,
    codes: &[String],
) -> Result<Vec<(String, i32)>, QueryError> {
    if codes.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select code, balance from virtual_currency_balances \
             where customer_id = $1 and code = any($2::text[])",
            &[&customer_id, &codes],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("code"), row.get("balance")))
        .collect())
}

// ---- Apps for store operations -----------------------------------------------------------------

/// Every app of a project, with its sealed store secrets, for the restore-by-order-id lookup.
pub async fn apps_with_secrets(
    client: &Client,
    project_id: &str,
) -> Result<Vec<NotificationAppRow>, QueryError> {
    let rows = client
        .query(
            "select id, project_id, type as app_type, bundle_id, credentials, secrets, \
                    secret_hints, notification_forward_url, last_notification_at \
             from apps where project_id = $1 order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| NotificationAppRow {
            id: row.get("id"),
            project_id: row.get("project_id"),
            app_type: row.get("app_type"),
            bundle_id: row.get("bundle_id"),
            credentials: row.get("credentials"),
            secrets: row.get("secrets"),
            secret_hints: row.get("secret_hints"),
            notification_forward_url: row.get("notification_forward_url"),
            last_notification_at: row.get("last_notification_at"),
        })
        .collect())
}
// ---- Lookups by internal id --------------------------------------------------------------------

/// The customer a subscription belongs to, when the subscription is this project's.
pub async fn subscription_owner(
    client: &Client,
    project_id: &str,
    subscription_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select customer_id from subscriptions where project_id = $1 and id = $2 limit 1",
            &[&project_id, &subscription_id],
        )
        .await?;
    Ok(row.map(|row| row.get("customer_id")))
}

/// The customer a one-time purchase belongs to, when the purchase is this project's.
pub async fn purchase_owner(
    client: &Client,
    project_id: &str,
    purchase_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select customer_id from non_subscriptions where project_id = $1 and id = $2 limit 1",
            &[&project_id, &purchase_id],
        )
        .await?;
    Ok(row.map(|row| row.get("customer_id")))
}

/// One in-app currency definition, for the adjustment routes' "every currency must exist" check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrencyRow {
    pub code: String,
}

/// The project's in-app currency codes.
pub async fn virtual_currencies(
    client: &Client,
    project_id: &str,
) -> Result<Vec<CurrencyRow>, QueryError> {
    let rows = client
        .query(
            "select code from virtual_currencies where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| CurrencyRow {
            code: row.get("code"),
        })
        .collect())
}
