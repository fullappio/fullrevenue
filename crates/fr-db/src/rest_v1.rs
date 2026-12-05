//! Queries behind the secret-key REST API v1 subscriber actions
//! (`apps/server/src/routes/rest-v1.ts`, `services/store-actions.ts`).
//!
//! Sources, ported literally:
//! - `repo/customers.ts` (`aliasesOf`, `findCustomer`) and `services/auth.ts`
//!   (`revokeSubscriberTokens`) for the subscriber delete;
//! - `services/store-actions.ts` (`subscriptionByProduct`, `subscriptionByTransaction`,
//!   `transactionTarget`) for the id lookups every store action starts with;
//! - `services/purchases.ts` (`applyPurchases`' promotional chain) for the grant and the revoke;
//! - `repo/catalog.ts` (`entitlementMap`) for the offering override;
//! - `services/sdk-events.ts` (`storeSdkEvents`) for the SDK event batch.
//!
//! The TypeScript's Drizzle ordering is kept where it decides an answer:
//! `orderBy(desc(expiresDate), desc(purchaseDate))` is PostgreSQL's default `desc` (NULLS FIRST), so
//! a lifetime or promotional chain sorts before a dated one.

use chrono::{DateTime, Utc};
use std::collections::HashMap;

use crate::client::Client;
use crate::db::Executor;
use crate::db::Statement;
use crate::db::Value;

use crate::models::{
    NON_SUBSCRIPTION_COLUMNS, NonSubscriptionRow, QueryError, SUBSCRIPTION_COLUMNS,
    SubscriptionRow, non_subscription_from_row, subscription_from_row,
};

/// `revokeSubscriberTokens` + `db.delete(customers)`: every subscriber token of the customer's app
/// user ids, then the customer row (its aliases, subscriptions, purchases and attributes cascade).
pub async fn delete_customer(
    client: &Client,
    project_id: &str,
    customer_id: &str,
) -> Result<(), QueryError> {
    // Both deletes land together or not at all (`batch` is atomic on every backend; D1 refuses an
    // interactive transaction).
    client
        .batch(&[
            Statement::new(
                "delete from subscriber_tokens where project_id = $1 and app_user_id in \
                 (select app_user_id from customer_aliases where customer_id = $2)",
                vec![
                    Value::Text(project_id.to_owned()),
                    Value::Text(customer_id.to_owned()),
                ],
            ),
            Statement::new(
                "delete from customers where id = $1",
                vec![Value::Text(customer_id.to_owned())],
            ),
        ])
        .await?;
    Ok(())
}

/// One promotional chain of a customer for one entitlement (`select … where store = 'promotional'`).
#[derive(Debug, Clone, PartialEq)]
pub struct PromotionalRow {
    pub store_key: String,
    pub product_identifier: String,
    pub purchase_date: DateTime<Utc>,
    pub original_purchase_date: DateTime<Utc>,
    pub expires_date: Option<DateTime<Utc>>,
    pub store_transaction_id: Option<String>,
}

/// The promotional chains of one entitlement, oldest first.
pub async fn promotional_chains(
    client: &Client,
    customer_id: &str,
    entitlement: &str,
) -> Result<Vec<PromotionalRow>, QueryError> {
    let rows = client
        .query(
            "select store_key, product_identifier, purchase_date, original_purchase_date, \
                    expires_date, store_transaction_id \
             from subscriptions \
             where customer_id = $1 and store = 'promotional' and entitlement_identifier = $2 \
             order by purchase_date, id",
            &[&customer_id, &entitlement],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| PromotionalRow {
            store_key: row.get("store_key"),
            product_identifier: row.get("product_identifier"),
            purchase_date: row.get("purchase_date"),
            original_purchase_date: row.get("original_purchase_date"),
            expires_date: row.get("expires_date"),
            store_transaction_id: row.get("store_transaction_id"),
        })
        .collect())
}

/// The customer's offering override (`customers.offering_override_id`), set or cleared.
pub async fn set_offering_override(
    client: &Client,
    customer_id: &str,
    offering_id: Option<&str>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update customers set offering_override_id = $2 where id = $1",
            &[&customer_id, &offering_id],
        )
        .await?;
    Ok(())
}

/// Inserts the promotional chain an API grant creates (`applyPurchases`' promotional subscription
/// row: `store = 'promotional'`, `period_type = 'promotional'`, the entitlement named on the row).
#[allow(clippy::too_many_arguments)]
pub async fn insert_promotional(
    client: &Client,
    id: &str,
    project_id: &str,
    customer_id: &str,
    store_key: &str,
    store_transaction_id: &str,
    product_identifier: &str,
    entitlement_identifier: &str,
    purchase_date: DateTime<Utc>,
    expires_date: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let rows = client
        .query(
            "insert into subscriptions (id, project_id, customer_id, store, store_key, \
             product_identifier, is_sandbox, purchase_date, original_purchase_date, expires_date, \
             period_type, ownership_type, store_transaction_id, entitlement_identifier, \
             updated_at) values ($1, $2, $3, 'promotional', $4, $5, false, $6, $6, $7, \
             'promotional', 'PURCHASED', $8, $9, $10) \
             on conflict (project_id, store, store_key) do nothing returning id",
            &[
                &id,
                &project_id,
                &customer_id,
                &store_key,
                &product_identifier,
                &purchase_date,
                &expires_date,
                &store_transaction_id,
                &entitlement_identifier,
                &now,
            ],
        )
        .await?;
    Ok(!rows.is_empty())
}

/// `revoke_promotionals`: the chain expires now (a lifetime promotional chain too, hence the
/// unconditional write: the TypeScript re-applies it with `expiresDate: now`).
pub async fn expire_promotional(
    client: &Client,
    project_id: &str,
    store_key: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update subscriptions set expires_date = $3, updated_at = $3 \
             where project_id = $1 and store = 'promotional' and store_key = $2",
            &[&project_id, &store_key, &now],
        )
        .await?;
    Ok(())
}

/// `subscriptionByProduct`: v1 revoke/defer name the chain by product identifier (`sub` or
/// `sub:basePlan`), the latest chain first, a Google Play chain preferred.
///
/// The TypeScript's Postgres sorts `desc` with nulls first and SQLite with nulls last, so the
/// leading `(expires_date is null) desc` states that order explicitly: a lifetime chain first.
pub async fn subscription_by_product(
    client: &Client,
    customer_id: &str,
    product_id: &str,
) -> Result<Option<SubscriptionRow>, QueryError> {
    let sql = format!(
        "select {SUBSCRIPTION_COLUMNS} from subscriptions where customer_id = $1 \
         order by (expires_date is null) desc, expires_date desc, purchase_date desc"
    );
    let rows = client.query(&sql, &[&customer_id]).await?;
    let rows: Vec<SubscriptionRow> = rows.iter().map(subscription_from_row).collect();
    let matched: Vec<&SubscriptionRow> = rows
        .iter()
        .filter(|row| {
            row.product_identifier == product_id
                || format!(
                    "{}:{}",
                    row.product_identifier,
                    row.product_plan_identifier.clone().unwrap_or_default()
                ) == product_id
        })
        .collect();
    Ok(matched
        .iter()
        .find(|row| row.store == "play_store")
        .or_else(|| matched.first())
        .map(|row| (*row).clone()))
}

/// `subscriptionByTransaction`: the current, original or renewal transaction of a chain, its store
/// key, or the base order id; else the transactions ledger names the product of an earlier renewal.
pub async fn subscription_by_transaction(
    client: &Client,
    customer_id: &str,
    id: &str,
) -> Result<Option<SubscriptionRow>, QueryError> {
    let base = base_order_id(id);
    let sql = format!(
        "select {SUBSCRIPTION_COLUMNS} from subscriptions \
         where customer_id = $1 and (store_transaction_id = $2 or original_transaction_id = $2 \
            or store_key = $2 or original_transaction_id = $3) \
         limit 1"
    );
    let row = client.query_opt(&sql, &[&customer_id, &id, &base]).await?;
    if let Some(row) = row {
        return Ok(Some(subscription_from_row(&row)));
    }
    // An earlier renewal of an App Store chain: the transactions ledger knows which product it was.
    let ledger = client
        .query_opt(
            "select store, product_identifier from transactions \
             where customer_id = $1 and store_transaction_id = $2 limit 1",
            &[&customer_id, &id],
        )
        .await?;
    let Some(ledger) = ledger else {
        return Ok(None);
    };
    let store: String = ledger.get("store");
    let product: String = ledger.get("product_identifier");
    let sql = format!(
        "select {SUBSCRIPTION_COLUMNS} from subscriptions \
         where customer_id = $1 and store = $2 and product_identifier = $3 limit 1"
    );
    let row = client
        .query_opt(&sql, &[&customer_id, &store, &product])
        .await?;
    Ok(row.as_ref().map(subscription_from_row))
}

/// `transactionTarget`: a one-time purchase by its store transaction id, else a subscription period.
pub enum TransactionTarget {
    Purchase(Box<NonSubscriptionRow>),
    Subscription(Box<SubscriptionRow>),
}

pub async fn transaction_target(
    client: &Client,
    customer_id: &str,
    id: &str,
) -> Result<Option<TransactionTarget>, QueryError> {
    let sql = format!(
        "select {NON_SUBSCRIPTION_COLUMNS} from non_subscriptions \
         where customer_id = $1 and store_transaction_id = $2 limit 1"
    );
    if let Some(row) = client.query_opt(&sql, &[&customer_id, &id]).await? {
        return Ok(Some(TransactionTarget::Purchase(Box::new(
            non_subscription_from_row(&row),
        ))));
    }
    Ok(subscription_by_transaction(client, customer_id, id)
        .await?
        .map(|row| TransactionTarget::Subscription(Box::new(row))))
}

/// `baseOrderId`: Google Play renewal order ids end in `..N`; the chain's original order does not.
pub fn base_order_id(order_id: &str) -> String {
    let mut base = order_id;
    if let Some(at) = order_id.rfind("..")
        && !order_id[at + 2..].is_empty()
        && order_id[at + 2..].bytes().all(|byte| byte.is_ascii_digit())
    {
        base = &order_id[..at];
    }
    base.to_owned()
}

// ---- SDK events --------------------------------------------------------------------------------

/// One `sdk_events` row, as `storeSdkEvents` builds it.
#[derive(Debug, Clone)]
pub struct SdkEventRow {
    pub id: String,
    pub app_user_id: Option<String>,
    pub event_type: String,
    pub is_sandbox: bool,
    pub occurred_at: DateTime<Utc>,
    pub payload: serde_json::Value,
}

/// The customer id of each app user id in the batch (`customer_aliases`).
pub async fn customer_ids_for(
    client: &Client,
    project_id: &str,
    app_user_ids: &[String],
) -> Result<HashMap<String, String>, QueryError> {
    if app_user_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = client
        .query(
            "select app_user_id, customer_id from customer_aliases \
             where project_id = $1 and app_user_id = any($2::text[])",
            &[&project_id, &app_user_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("app_user_id"), row.get("customer_id")))
        .collect())
}

/// `db.insert(sdkEvents).values(rows).onConflictDoNothing()`: one insert per event in a single
/// batch, duplicates (the same `(project, id)`) kept once. The whole batch lands together, as the
/// TypeScript's one insert did; the count is the number of rows the database actually wrote.
#[allow(clippy::too_many_arguments)]
pub async fn insert_sdk_events(
    client: &Client,
    project_id: &str,
    app_id: Option<&str>,
    rows: &[SdkEventRow],
    customer_ids: &HashMap<String, String>,
    now: DateTime<Utc>,
) -> Result<usize, QueryError> {
    if rows.is_empty() {
        return Ok(0);
    }
    let mut statements = Vec::with_capacity(rows.len());
    for row in rows {
        let customer_id = row
            .app_user_id
            .as_ref()
            .and_then(|app_user_id| customer_ids.get(app_user_id));
        statements.push(Statement::new(
            "insert into sdk_events (project_id, id, app_id, customer_id, app_user_id, type, \
             is_sandbox, occurred_at, payload, received_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) on conflict do nothing",
            vec![
                Value::Text(project_id.to_owned()),
                Value::Text(row.id.clone()),
                text(app_id),
                text(customer_id.map(String::as_str)),
                text(row.app_user_id.as_deref()),
                Value::Text(row.event_type.clone()),
                Value::Bool(row.is_sandbox),
                Value::Timestamp(row.occurred_at),
                Value::Json(row.payload.clone()),
                Value::Timestamp(now),
            ],
        ));
    }
    let counts = client.batch(&statements).await?;
    Ok(counts.iter().sum::<u64>() as usize)
}

/// A nullable text parameter.
fn text(value: Option<&str>) -> Value {
    value.map_or(Value::Null, |value| Value::Text(value.to_owned()))
}

/// The app a store action speaks for: the row's own app, else the project's app of that store type
/// (`appOf` in `services/store-actions.ts`).
pub async fn action_app(
    client: &Client,
    project_id: &str,
    app_id: Option<&str>,
    store_type: &str,
) -> Result<Option<crate::notifications::NotificationAppRow>, QueryError> {
    let row = match app_id {
        Some(app_id) => {
            client
                .query_opt(
                    "select id from apps where project_id = $1 and id = $2 limit 1",
                    &[&project_id, &app_id],
                )
                .await?
        }
        None => {
            client
                .query_opt(
                    "select id from apps where project_id = $1 and type = $2 limit 1",
                    &[&project_id, &store_type],
                )
                .await?
        }
    };
    let Some(row) = row else {
        return Ok(None);
    };
    let id: String = row.get("id");
    crate::notifications::notification_app(client, &id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_order_id_matches_the_google_map() {
        assert_eq!(base_order_id("GPA.1234-5678..1"), "GPA.1234-5678");
        assert_eq!(base_order_id("GPA.1234-5678"), "GPA.1234-5678");
        assert_eq!(base_order_id("GPA..x"), "GPA..x");
        assert_eq!(base_order_id("..5"), "");
        assert_eq!(base_order_id("a..12..3"), "a..12");
    }
}
