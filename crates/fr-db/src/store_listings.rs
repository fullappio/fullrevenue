//! Writes behind the store product listings and the store import (`prd/catalog/PRD.md` "Import from
//! store", "Store prices and status").
//!
//! Sources, ported literally:
//! - `apps/server/src/services/store-prices.ts` (`saveListings`, `recordFailure`);
//! - `apps/server/src/services/store-import.ts` (the product insert with its conflict fallback, the
//!   web product a flat-rate Stripe price also creates, and the entitlement attachment);
//! - `packages/db/src/schema.ts` (`store_listings`, `store_listing_syncs`, `products`, `web_products`,
//!   `entitlement_products`).
//!
//! Replacing an app's listings is one atomic `batch`: the old rows go, the fresh read lands (a
//! refresh running at the same moment wrote the same rows already, so a conflict is ignored), and
//! the app's sync row turns `ok`. A failed read records `failing` and the store's message, leaving
//! the old rows in place and the previous `item_count` untouched, exactly like the TypeScript's
//! `onConflictDoUpdate` that only sets `status`, `error` and `refreshed_at`.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::catalog_v2::ProductCatalogRow;
use crate::client::Client;
use crate::db::{Executor, Statement, Value as DbValue};
use crate::models::QueryError;

/// One `store_listings` row a fresh read writes.
#[derive(Debug, Clone, PartialEq)]
pub struct NewStoreListing<'a> {
    pub store_identifier: &'a str,
    pub listing_type: &'a str,
    pub display_name: Option<&'a str>,
    pub duration: Option<&'a str>,
    pub store_state: Option<&'a str>,
    pub group_id: Option<&'a str>,
    pub group_name: Option<&'a str>,
    pub store_ref: Option<&'a str>,
    pub base_territory: Option<&'a str>,
    pub base_currency: Option<&'a str>,
    pub base_price_micros: Option<i64>,
    pub prices: &'a Value,
    pub editable: bool,
    pub note: Option<&'a str>,
}

/// The one `store_listing_syncs` upsert a successful read writes, shared with [`replace_listings`]
/// so the batch and the standalone call cannot drift.
const SYNC_OK_SQL: &str = "insert into store_listing_syncs (app_id, project_id, status, error, \
     item_count, refreshed_at) values ($1, $2, 'ok', null, $3, $4) \
     on conflict (app_id) do update set status = 'ok', error = null, item_count = $3, \
     refreshed_at = $4";

/// A nullable text parameter.
fn text(value: Option<&str>) -> DbValue {
    value.map_or(DbValue::Null, |value| DbValue::Text(value.to_owned()))
}

/// `saveListings`: replaces what was cached for the app with a fresh read, then marks the sync `ok`.
/// Returns how many rows were written.
pub async fn replace_listings(
    client: &Client,
    app_id: &str,
    project_id: &str,
    listings: &[NewStoreListing<'_>],
    now: DateTime<Utc>,
) -> Result<usize, QueryError> {
    // The delete, the fresh read and the sync row land together or not at all (`batch` is atomic on
    // both backends; D1 refuses an interactive transaction).
    let mut statements = vec![Statement::new(
        "delete from store_listings where app_id = $1",
        vec![DbValue::Text(app_id.to_owned())],
    )];
    for listing in listings {
        statements.push(Statement::new(
            "insert into store_listings (app_id, project_id, store_identifier, type, \
             display_name, duration, store_state, group_id, group_name, store_ref, \
             base_territory, base_currency, base_price_micros, prices, editable, note, \
             refreshed_at) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, \
             $13, $14, $15, $16, $17) on conflict do nothing",
            vec![
                DbValue::Text(app_id.to_owned()),
                DbValue::Text(project_id.to_owned()),
                DbValue::Text(listing.store_identifier.to_owned()),
                DbValue::Text(listing.listing_type.to_owned()),
                text(listing.display_name),
                text(listing.duration),
                text(listing.store_state),
                text(listing.group_id),
                text(listing.group_name),
                text(listing.store_ref),
                text(listing.base_territory),
                text(listing.base_currency),
                listing
                    .base_price_micros
                    .map_or(DbValue::Null, DbValue::Int),
                DbValue::Json((*listing.prices).clone()),
                DbValue::Bool(listing.editable),
                text(listing.note),
                DbValue::Timestamp(now),
            ],
        ));
    }
    statements.push(Statement::new(
        SYNC_OK_SQL,
        vec![
            DbValue::Text(app_id.to_owned()),
            DbValue::Text(project_id.to_owned()),
            // `store_listing_syncs.item_count` is `integer`.
            DbValue::Int32(listings.len() as i32),
            DbValue::Timestamp(now),
        ],
    ));
    let counts = client.batch(&statements).await?;
    // Counts are in statement order: the delete, one insert per listing, then the sync row. A
    // listing a concurrent refresh already wrote counts 0 (`on conflict do nothing`).
    Ok(counts.iter().skip(1).take(listings.len()).sum::<u64>() as usize)
}

/// The sync row of a successful read: `ok`, no error, the item count and the time.
pub async fn record_sync_ok(
    client: &Client,
    app_id: &str,
    project_id: &str,
    item_count: i32,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(SYNC_OK_SQL, &[&app_id, &project_id, &item_count, &now])
        .await?;
    Ok(())
}

/// `recordFailure`: the sync row of a failed read. `item_count` keeps its previous value.
pub async fn record_sync_failure(
    client: &Client,
    app_id: &str,
    project_id: &str,
    error: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into store_listing_syncs (app_id, project_id, status, error, item_count, \
             refreshed_at) values ($1, $2, 'failing', $3, 0, $4) \
             on conflict (app_id) do update set status = 'failing', error = $3, refreshed_at = $4",
            &[&app_id, &project_id, &error, &now],
        )
        .await?;
    Ok(())
}

const PRODUCT_COLUMNS: &str = "id, project_id, app_id, store_identifier, type, display_name, \
    duration, test_store_price_micros, test_store_price_currency, state, created_at";

fn product_from_row(row: &Row) -> ProductCatalogRow {
    ProductCatalogRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        app_id: row.get("app_id"),
        store_identifier: row.get("store_identifier"),
        product_type: row.get("type"),
        display_name: row.get("display_name"),
        duration: row.get("duration"),
        test_store_price_micros: row.get("test_store_price_micros"),
        test_store_price_currency: row.get("test_store_price_currency"),
        state: row.get("state"),
        created_at: row.get("created_at"),
    }
}

/// The catalog product an import creates, or the one a concurrent import created a moment ago:
/// `insert … on conflict do nothing returning`, then the read of the existing row.
#[allow(clippy::too_many_arguments)]
pub async fn insert_imported_product(
    client: &Client,
    id: &str,
    project_id: &str,
    app_id: &str,
    store_identifier: &str,
    product_type: &str,
    display_name: Option<&str>,
    duration: Option<&str>,
    created_at: DateTime<Utc>,
) -> Result<Option<ProductCatalogRow>, QueryError> {
    let inserted = client
        .query_opt(
            &format!(
                "insert into products (id, project_id, app_id, store_identifier, type, \
                 display_name, duration, created_at) values ($1, $2, $3, $4, $5, $6, $7, $8) \
                 on conflict do nothing returning {PRODUCT_COLUMNS}"
            ),
            &[
                &id,
                &project_id,
                &app_id,
                &store_identifier,
                &product_type,
                &display_name,
                &duration,
                &created_at,
            ],
        )
        .await?;
    Ok(inserted.as_ref().map(product_from_row))
}

/// The product of an app with this store identifier, when one exists.
pub async fn product_of_app(
    client: &Client,
    app_id: &str,
    store_identifier: &str,
) -> Result<Option<ProductCatalogRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {PRODUCT_COLUMNS} from products where app_id = $1 and \
                 store_identifier = $2 limit 1"
            ),
            &[&app_id, &store_identifier],
        )
        .await?;
    Ok(row.as_ref().map(product_from_row))
}

/// The web product a flat-rate Stripe price also creates (`web_products`).
#[allow(clippy::too_many_arguments)]
pub async fn insert_web_product(
    client: &Client,
    product_id: &str,
    project_id: &str,
    app_id: &str,
    stripe_product_id: &str,
    stripe_price_id: &str,
    amount_minor: i64,
    currency: &str,
    interval: Option<&str>,
    interval_count: Option<i32>,
    trial_days: Option<i32>,
    created_at: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into web_products (product_id, project_id, app_id, stripe_product_id, \
             stripe_price_id, amount_minor, currency, interval, interval_count, trial_days, \
             created_at) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
             on conflict do nothing",
            &[
                &product_id,
                &project_id,
                &app_id,
                &stripe_product_id,
                &stripe_price_id,
                &amount_minor,
                &currency,
                &interval,
                &interval_count,
                &trial_days,
                &created_at,
            ],
        )
        .await?;
    Ok(())
}

/// Attaches every product to every chosen entitlement (`entitlement_products`).
pub async fn attach_entitlement_products(
    client: &Client,
    entitlement_ids: &[String],
    product_ids: &[String],
) -> Result<(), QueryError> {
    if entitlement_ids.is_empty() || product_ids.is_empty() {
        return Ok(());
    }
    // SQLite: two `json_each` rows cross joined (the `where true` keeps `on conflict` from being
    // parsed as part of the select's FROM clause).
    let sql = "insert into entitlement_products (entitlement_id, product_id) \
         select e.value, p.value from json_each($1) as e \
         cross join json_each($2) as p where true on conflict do nothing";
    client
        .execute(sql, &[&entitlement_ids, &product_ids])
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_new_listing_carries_every_column() {
        let prices = json!([]);
        let listing = NewStoreListing {
            store_identifier: "pro_monthly",
            listing_type: "subscription",
            display_name: Some("Pro Monthly"),
            duration: Some("P1M"),
            store_state: Some("APPROVED"),
            group_id: Some("grp_1"),
            group_name: Some("Pro"),
            store_ref: Some("asc_sub_1"),
            base_territory: Some("USA"),
            base_currency: Some("USD"),
            base_price_micros: Some(9_990_000),
            prices: &prices,
            editable: true,
            note: None,
        };
        assert_eq!(listing.store_identifier, "pro_monthly");
        assert!(listing.editable);
    }
}
