//! Write rows behind the API v2 catalog write routes: products, offerings, entitlements,
//! packages and their products, entitlements' products, Test Store prices, in-app currencies, the
//! project's web domain and the ownership transfer.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/products.ts`, `offerings.ts` and `entitlements.ts` (their create,
//!   update and delete inserts/updates/deletes);
//! - `apps/server/src/routes/v2/offerings.ts` (the archive/unarchive/duplicate writes, the package
//!   writes, `packageProducts` and the detach delete);
//! - `apps/server/src/routes/v2/entitlements.ts` (`projectProducts`, the attach insert with
//!   `onConflictDoNothing` and the detach delete);
//! - `apps/server/src/routes/v2/products.ts` and `apps/server/src/services/test-store-prices.ts`
//!   (`pricesOf`, `setDefaultPrice`, `addPrices`, `updatePrice`, `removePrice`, all under the
//!   product row's lock);
//! - `apps/server/src/routes/v2/virtual-currencies.ts` (the definition writes and the cascade on
//!   delete);
//! - `apps/server/src/routes/v2/web.ts` (`slugTaken`, the domain update) and
//!   `apps/server/src/services/web/domains.ts`;
//! - `apps/server/src/routes/v2/setup.ts` (`transfer_ownership`'s project update).
//!
//! `setDefaultPrice`, `addPrices`, `updatePrice` and `removePrice` write every row of one price
//! change in a single `batch`, the atomic unit both backends have (`services/test-store-prices.ts`
//! used a transaction that locked the product), so two writers can never leave the default price
//! pointing at a deleted row or an old amount.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::catalog_v2::{OfferingCatalogRow, PackageCatalogRow, ProductCatalogRow};
use crate::client::Client;
use crate::db::{Statement, Value as DbValue};
use crate::models::QueryError;
use crate::settings::ProjectRow;

use crate::db::Executor;
// ---- Offerings ------------------------------------------------------------------------------

fn offering_from_row(row: &Row) -> OfferingCatalogRow {
    OfferingCatalogRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        lookup_key: row.get("lookup_key"),
        display_name: row.get("display_name"),
        is_current: row.get("is_current"),
        metadata: row.get("metadata"),
        state: row.get("state"),
        created_at: row.get("created_at"),
    }
}

const OFFERING_COLUMNS: &str = "id, project_id, lookup_key, display_name, is_current, metadata, \
     state, created_at";

/// Whether the project has any offering at all (`select … .limit(1)` before a create).
pub async fn offering_count(client: &Client, project_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*)::bigint as n from offerings where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(row.get("n"))
}

/// The offering `POST …/actions/duplicate` inserts.
pub struct NewOffering<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub lookup_key: &'a str,
    pub display_name: &'a str,
    pub metadata: Option<&'a Value>,
    pub is_current: bool,
    pub created_at: DateTime<Utc>,
}

pub async fn insert_offering(
    client: &Client,
    offering: &NewOffering<'_>,
) -> Result<OfferingCatalogRow, QueryError> {
    let row = client
        .query_one(
            &format!(
                "insert into offerings (id, project_id, lookup_key, display_name, is_current, \
                   metadata, created_at) values ($1, $2, $3, $4, $5, $6::jsonb, $7) \
                 returning {OFFERING_COLUMNS}"
            ),
            &[
                &offering.id,
                &offering.project_id,
                &offering.lookup_key,
                &offering.display_name,
                &offering.is_current,
                &offering.metadata,
                &offering.created_at,
            ],
        )
        .await?;
    Ok(offering_from_row(&row))
}

/// `update(offerings).set({ displayName?, isCurrent?, metadata? })`: an absent field is left alone, a
/// `metadata: null` clears the column.
pub struct OfferingFields<'a> {
    pub display_name: Option<&'a str>,
    pub is_current: Option<bool>,
    pub metadata: Option<Option<&'a Value>>,
}

pub async fn update_offering(
    client: &Client,
    project_id: &str,
    id: &str,
    fields: &OfferingFields<'_>,
) -> Result<Option<OfferingCatalogRow>, QueryError> {
    let Some(metadata) = fields.metadata else {
        let row = client
            .query_opt(
                &format!(
                    "update offerings set display_name = coalesce($3, display_name), \
                       is_current = coalesce($4, is_current) \
                     where project_id = $1 and id = $2 returning {OFFERING_COLUMNS}"
                ),
                &[&project_id, &id, &fields.display_name, &fields.is_current],
            )
            .await?;
        return Ok(row.as_ref().map(offering_from_row));
    };
    let row = client
        .query_opt(
            &format!(
                "update offerings set display_name = coalesce($3, display_name), \
                   is_current = coalesce($4, is_current), metadata = $5::jsonb \
                 where project_id = $1 and id = $2 returning {OFFERING_COLUMNS}"
            ),
            &[
                &project_id,
                &id,
                &fields.display_name,
                &fields.is_current,
                &metadata,
            ],
        )
        .await?;
    Ok(row.as_ref().map(offering_from_row))
}

/// `update(offerings).set({ isCurrent: false }).where(projectId and id != o.id)`: exactly one current
/// offering per project.
pub async fn clear_current_offerings(
    client: &Client,
    project_id: &str,
    except_id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update offerings set is_current = false where project_id = $1 and id <> $2",
            &[&project_id, &except_id],
        )
        .await?;
    Ok(())
}

pub async fn set_offering_state(
    client: &Client,
    project_id: &str,
    id: &str,
    state: &str,
) -> Result<Option<OfferingCatalogRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update offerings set state = $3 where project_id = $1 and id = $2 \
                 returning {OFFERING_COLUMNS}"
            ),
            &[&project_id, &id, &state],
        )
        .await?;
    Ok(row.as_ref().map(offering_from_row))
}

/// `update(customers).set({ offeringOverrideId: null })` after an offering is deleted.
pub async fn clear_offering_override(
    client: &Client,
    project_id: &str,
    offering_id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update customers set offering_override_id = null \
             where project_id = $1 and offering_override_id = $2",
            &[&project_id, &offering_id],
        )
        .await?;
    Ok(())
}

// ---- Packages -------------------------------------------------------------------------------

fn package_from_row(row: &Row) -> PackageCatalogRow {
    PackageCatalogRow {
        id: row.get("id"),
        offering_id: row.get("offering_id"),
        lookup_key: row.get("lookup_key"),
        display_name: row.get("display_name"),
        position: row.get("position"),
        created_at: row.get("created_at"),
    }
}

const PACKAGE_COLUMNS: &str = "id, offering_id, lookup_key, display_name, position, created_at";

/// The offering's packages in display order (`position`, then creation, then id).
pub async fn packages_of_offering(
    client: &Client,
    offering_id: &str,
) -> Result<Vec<PackageCatalogRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {PACKAGE_COLUMNS} from packages where offering_id = $1 \
                 order by position, created_at, id"
            ),
            &[&offering_id],
        )
        .await?;
    Ok(rows.iter().map(package_from_row).collect())
}

/// A package scoped through its offering: packages carry no project id, exactly like `findPackage`.
pub async fn package_in_project(
    client: &Client,
    project_id: &str,
    package_id: &str,
) -> Result<Option<PackageCatalogRow>, QueryError> {
    let row = client
        .query_opt(
            "select p.id as id, p.offering_id as offering_id, p.lookup_key as lookup_key, \
               p.display_name as display_name, p.position as position, \
               p.created_at as created_at \
             from packages p join offerings o on o.id = p.offering_id \
             where o.project_id = $1 and p.id = $2 limit 1",
            &[&project_id, &package_id],
        )
        .await?;
    Ok(row.as_ref().map(package_from_row))
}

pub struct NewPackage<'a> {
    pub id: &'a str,
    pub offering_id: &'a str,
    pub lookup_key: &'a str,
    pub display_name: &'a str,
    pub position: i32,
    pub created_at: DateTime<Utc>,
}

pub async fn insert_package(
    client: &Client,
    package: &NewPackage<'_>,
) -> Result<PackageCatalogRow, QueryError> {
    let row = client
        .query_one(
            &format!(
                "insert into packages (id, offering_id, lookup_key, display_name, position, \
                   created_at) values ($1, $2, $3, $4, $5, $6) returning {PACKAGE_COLUMNS}"
            ),
            &[
                &package.id,
                &package.offering_id,
                &package.lookup_key,
                &package.display_name,
                &package.position,
                &package.created_at,
            ],
        )
        .await?;
    Ok(package_from_row(&row))
}

pub async fn update_package(
    client: &Client,
    id: &str,
    display_name: Option<&str>,
    position: Option<i32>,
) -> Result<Option<PackageCatalogRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update packages set display_name = coalesce($2, display_name), \
                   position = coalesce($3, position) where id = $1 returning {PACKAGE_COLUMNS}"
            ),
            &[&id, &display_name, &position],
        )
        .await?;
    Ok(row.as_ref().map(package_from_row))
}

pub async fn delete_package(client: &Client, id: &str) -> Result<(), QueryError> {
    client
        .execute("delete from packages where id = $1", &[&id])
        .await?;
    Ok(())
}

/// Unknown product ids of an attach/detach call, in the order the caller sent them: the TypeScript's
/// `missing` list for the 400 message.
pub async fn missing_product_ids(
    client: &Client,
    project_id: &str,
    ids: &[String],
) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select id from products where project_id = $1 and id = any($2)",
            &[&project_id, &ids],
        )
        .await?;
    let known: Vec<String> = rows.iter().map(|row| row.get("id")).collect();
    Ok(ids
        .iter()
        .filter(|id| !known.iter().any(|known| known == *id))
        .cloned()
        .collect())
}

/// One `package_products` row (`onConflictDoUpdate` on the pair, like the attach loop).
pub async fn upsert_package_product(
    client: &Client,
    package_id: &str,
    product_id: &str,
    eligibility: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into package_products (package_id, product_id, eligibility_criteria) \
             values ($1, $2, $3) on conflict (package_id, product_id) \
             do update set eligibility_criteria = excluded.eligibility_criteria",
            &[&package_id, &product_id, &eligibility],
        )
        .await?;
    Ok(())
}

pub async fn delete_package_products(
    client: &Client,
    package_id: &str,
    product_ids: &[String],
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from package_products where package_id = $1 and product_id = any($2)",
            &[&package_id, &product_ids],
        )
        .await?;
    Ok(())
}

/// `update(products).set({ state })` for the products a package still carries (the unarchive's
/// `unarchive_referenced_entities`).
pub async fn set_products_state(
    client: &Client,
    project_id: &str,
    product_ids: &[String],
    state: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update products set state = $3 where project_id = $1 and id = any($2)",
            &[&project_id, &product_ids, &state],
        )
        .await?;
    Ok(())
}

// ---- Entitlements' products -----------------------------------------------------------------

/// The attach insert: `onConflictDoNothing` on the pair.
pub async fn attach_entitlement_products(
    client: &Client,
    entitlement_id: &str,
    product_ids: &[String],
) -> Result<(), QueryError> {
    // SQLite reads the array parameter as JSON text through `json_each` (the `where true` keeps
    // `on conflict` from being parsed as part of the select's FROM clause).
    let sql = "insert into entitlement_products (entitlement_id, product_id) \
         select $1, value from json_each($2) where true on conflict do nothing";
    client
        .execute(sql, &[&entitlement_id, &product_ids])
        .await?;
    Ok(())
}

pub async fn detach_entitlement_products(
    client: &Client,
    entitlement_id: &str,
    product_ids: &[String],
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from entitlement_products where entitlement_id = $1 and product_id = any($2)",
            &[&entitlement_id, &product_ids],
        )
        .await?;
    Ok(())
}

/// `update(entitlements).set({ state })` (`…/entitlements/:id/actions/archive|unarchive`).
pub async fn set_entitlement_state(
    client: &Client,
    project_id: &str,
    id: &str,
    state: &str,
) -> Result<Option<crate::catalog_v2::EntitlementCatalogRow>, QueryError> {
    let row = client
        .query_opt(
            "update entitlements set state = $3 where project_id = $1 and id = $2 \
             returning id, project_id, lookup_key, display_name, state, created_at",
            &[&project_id, &id, &state],
        )
        .await?;
    Ok(row.map(|row| crate::catalog_v2::EntitlementCatalogRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        lookup_key: row.get("lookup_key"),
        display_name: row.get("display_name"),
        state: row.get("state"),
        created_at: row.get("created_at"),
    }))
}

// ---- Products, offerings and entitlements: create, update, delete ---------------------------

/// Whether the app already has a product with this store identifier (`products_app_store_id`).
pub async fn product_id_for_store_identifier(
    client: &Client,
    app_id: &str,
    store_identifier: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select id from products where app_id = $1 and store_identifier = $2 limit 1",
            &[&app_id, &store_identifier],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

/// The product `POST …/products` inserts (the row `productShape` then reads).
pub struct NewProduct<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub store_identifier: &'a str,
    pub product_type: &'a str,
    pub display_name: Option<&'a str>,
    pub duration: Option<&'a str>,
    pub created_at: DateTime<Utc>,
}

pub async fn insert_product(
    client: &Client,
    product: &NewProduct<'_>,
) -> Result<ProductCatalogRow, QueryError> {
    let row = client
        .query_one(
            &format!(
                "insert into products (id, project_id, app_id, store_identifier, type, \
                   display_name, duration, created_at) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8) returning {PRODUCT_COLUMNS}"
            ),
            &[
                &product.id,
                &product.project_id,
                &product.app_id,
                &product.store_identifier,
                &product.product_type,
                &product.display_name,
                &product.duration,
                &product.created_at,
            ],
        )
        .await?;
    Ok(product_from_row(&row))
}

/// `update(products).set({ displayName?, type?, duration? })`: a `set_duration` of `Some(None)`
/// clears the column (`subscription: { duration: null }`).
pub struct ProductFields<'a> {
    pub display_name: Option<&'a str>,
    pub product_type: Option<&'a str>,
    pub set_duration: Option<Option<&'a str>>,
}

pub async fn update_product(
    client: &Client,
    project_id: &str,
    id: &str,
    fields: &ProductFields<'_>,
) -> Result<Option<ProductCatalogRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update products set display_name = coalesce($3, display_name), \
                   type = coalesce($4, type), \
                   duration = case when $5 then $6 else duration end \
                 where project_id = $1 and id = $2 returning {PRODUCT_COLUMNS}"
            ),
            &[
                &project_id,
                &id,
                &fields.display_name,
                &fields.product_type,
                &fields.set_duration.is_some(),
                &fields.set_duration.flatten(),
            ],
        )
        .await?;
    Ok(row.as_ref().map(product_from_row))
}

pub async fn delete_product(client: &Client, project_id: &str, id: &str) -> Result<(), QueryError> {
    client
        .execute(
            "delete from products where project_id = $1 and id = $2",
            &[&project_id, &id],
        )
        .await?;
    Ok(())
}

/// The entitlement `POST …/entitlements` inserts.
pub async fn insert_entitlement(
    client: &Client,
    id: &str,
    project_id: &str,
    lookup_key: &str,
    display_name: &str,
    created_at: DateTime<Utc>,
) -> Result<crate::catalog_v2::EntitlementCatalogRow, QueryError> {
    let row = client
        .query_one(
            "insert into entitlements (id, project_id, lookup_key, display_name, created_at) \
             values ($1, $2, $3, $4, $5) \
             returning id, project_id, lookup_key, display_name, state, created_at",
            &[&id, &project_id, &lookup_key, &display_name, &created_at],
        )
        .await?;
    Ok(entitlement_from_row(&row))
}

/// Whether this project already has an entitlement with the lookup key.
pub async fn entitlement_id_for_lookup(
    client: &Client,
    project_id: &str,
    lookup_key: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select id from entitlements where project_id = $1 and lookup_key = $2 limit 1",
            &[&project_id, &lookup_key],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

fn entitlement_from_row(row: &Row) -> crate::catalog_v2::EntitlementCatalogRow {
    crate::catalog_v2::EntitlementCatalogRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        lookup_key: row.get("lookup_key"),
        display_name: row.get("display_name"),
        state: row.get("state"),
        created_at: row.get("created_at"),
    }
}

pub async fn update_entitlement(
    client: &Client,
    project_id: &str,
    id: &str,
    display_name: &str,
) -> Result<Option<crate::catalog_v2::EntitlementCatalogRow>, QueryError> {
    let row = client
        .query_opt(
            "update entitlements set display_name = $3 where project_id = $1 and id = $2 \
             returning id, project_id, lookup_key, display_name, state, created_at",
            &[&project_id, &id, &display_name],
        )
        .await?;
    Ok(row.as_ref().map(entitlement_from_row))
}

pub async fn delete_entitlement(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from entitlements where project_id = $1 and id = $2",
            &[&project_id, &id],
        )
        .await?;
    Ok(())
}

/// Whether this project already has an offering with the lookup key.
pub async fn offering_id_for_lookup(
    client: &Client,
    project_id: &str,
    lookup_key: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select id from offerings where project_id = $1 and lookup_key = $2 limit 1",
            &[&project_id, &lookup_key],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

/// `delete(offerings)`: its packages, their products links and the paywall's `offering_id` cascade.
pub async fn delete_offering(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from offerings where project_id = $1 and id = $2",
            &[&project_id, &id],
        )
        .await?;
    Ok(())
}

// ---- Test Store prices ----------------------------------------------------------------------

/// One `product_prices` row (`id` is null for a default written before prices by currency existed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceRow {
    pub id: Option<String>,
    pub currency: String,
    pub amount_micros: i64,
}

/// `priceList`: the default first, then the other currencies alphabetically. Both sides compare
/// uppercase, and the shown currency keeps the row's own case (the TypeScript uppercases it).
pub fn price_list(fallback: Option<(&str, i64)>, rows: &[PriceRow]) -> Vec<PriceRow> {
    let mut out: Vec<PriceRow> = Vec::new();
    let default = fallback.map(|(currency, amount_micros)| PriceRow {
        id: None,
        currency: currency.to_uppercase(),
        amount_micros,
    });
    let mut rest: Vec<PriceRow> = rows
        .iter()
        .map(|row| PriceRow {
            id: row.id.clone(),
            currency: row.currency.to_uppercase(),
            amount_micros: row.amount_micros,
        })
        .filter(|row| default.as_ref().is_none_or(|d| d.currency != row.currency))
        .collect();
    rest.sort_by(|a, b| a.currency.cmp(&b.currency));
    if let Some(default) = default {
        // The id comes from the stored row with the same currency, like `idOf.get(x.currency)`.
        let id = rows
            .iter()
            .find(|row| row.currency.eq_ignore_ascii_case(&default.currency))
            .and_then(|row| row.id.clone());
        let amount = rows
            .iter()
            .find(|row| row.currency.eq_ignore_ascii_case(&default.currency))
            .map(|row| row.amount_micros)
            .unwrap_or(default.amount_micros);
        out.push(PriceRow {
            id,
            currency: default.currency,
            amount_micros: amount,
        });
    }
    out.extend(rest);
    out
}

/// `nextDefault`: USD when it is left, else the first currency alphabetically.
pub fn next_default(rows: &[PriceRow], removed: &str) -> Option<PriceRow> {
    let removed = removed.to_uppercase();
    let rest: Vec<&PriceRow> = rows
        .iter()
        .filter(|row| !row.currency.eq_ignore_ascii_case(&removed))
        .collect();
    rest.iter()
        .find(|row| row.currency.eq_ignore_ascii_case("USD"))
        .map(|row| (*row).clone())
        .or_else(|| rest.first().map(|row| (*row).clone()))
}

const PRICE_COLUMNS: &str = "id, currency, amount_micros";

/// The product's `product_prices` rows, unordered (the shape sorts them through [`price_list`]).
pub async fn price_rows(client: &Client, product_id: &str) -> Result<Vec<PriceRow>, QueryError> {
    let rows = client
        .query(
            &format!("select {PRICE_COLUMNS} from product_prices where product_id = $1"),
            &[&product_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| PriceRow {
            id: Some(row.get("id")),
            currency: row.get("currency"),
            amount_micros: row.get("amount_micros"),
        })
        .collect())
}

/// `defaultOf`: the product's default price from its own columns.
pub fn default_price(product: &ProductCatalogRow) -> Option<(String, i64)> {
    match (
        product.test_store_price_micros,
        product.test_store_price_currency.as_deref(),
    ) {
        (Some(micros), Some(currency)) if !currency.is_empty() => {
            Some((currency.to_owned(), micros))
        }
        _ => None,
    }
}

/// `pricesOf` for one product: the default first, then the other currencies.
pub async fn prices_of(
    client: &Client,
    product: &ProductCatalogRow,
) -> Result<Vec<PriceRow>, QueryError> {
    let rows = price_rows(client, &product.id).await?;
    Ok(price_list(
        default_price(product)
            .as_ref()
            .map(|(currency, micros)| (currency.as_str(), *micros)),
        &rows,
    ))
}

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

const PRODUCT_COLUMNS: &str = "id, project_id, app_id, store_identifier, type, display_name, \
     duration, test_store_price_micros, test_store_price_currency, state, created_at";

/// The product row the price writes work from: the caller's copy is refreshed first, so a default
/// another request wrote a moment ago is seen (the old `select … for update` also re-read it).
async fn current_product(
    client: &Client,
    product: &ProductCatalogRow,
) -> Result<ProductCatalogRow, QueryError> {
    let row = client
        .query_opt(
            &format!("select {PRODUCT_COLUMNS} from products where id = $1"),
            &[&product.id],
        )
        .await?;
    Ok(row
        .as_ref()
        .map(product_from_row)
        .unwrap_or_else(|| product.clone()))
}

/// `newId("prc", 12)`: the prefix and twelve random characters.
///
/// Postgres minted the suffix with `gen_random_uuid()` inside the price transaction; SQLite has no
/// equivalent, and the id is opaque either way.
fn new_price_id() -> String {
    fr_core::ids::new_id("prc", 12, &random_bytes())
}

/// Suffix bytes for a price id. `RandomState` seeds itself from the process and never panics (a
/// Worker has no clock to mix in); the counter makes two calls in one process differ, so an id is
/// never repeated.
fn random_bytes() -> [u8; 16] {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut bytes = [0u8; 16];
    for (index, chunk) in bytes.chunks_mut(8).enumerate() {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        let tick = COUNTER.fetch_add(1, Ordering::Relaxed);
        hasher.write_u64(tick ^ (index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        chunk.copy_from_slice(&hasher.finish().to_le_bytes()[..chunk.len()]);
    }
    bytes
}

/// One currency of a price change: `onConflictDoUpdate` on the pair, like `addPrices`.
fn upsert_price_statement(
    product_id: &str,
    project_id: &str,
    currency: &str,
    amount_micros: i64,
) -> Statement {
    Statement::new(
        "insert into product_prices (id, product_id, project_id, currency, amount_micros) \
         values ($1, $2, $3, $4, $5) on conflict (product_id, currency) \
         do update set amount_micros = excluded.amount_micros",
        vec![
            DbValue::Text(new_price_id()),
            DbValue::Text(product_id.to_owned()),
            DbValue::Text(project_id.to_owned()),
            DbValue::Text(currency.to_owned()),
            DbValue::Int(amount_micros),
        ],
    )
}

/// The default price on the product row (`setDefaultPrice`).
fn set_default_statement(product_id: &str, price: Option<(&str, i64)>) -> Statement {
    Statement::new(
        "update products set test_store_price_micros = $2, test_store_price_currency = $3 \
         where id = $1",
        vec![
            DbValue::Text(product_id.to_owned()),
            match price {
                Some((_, micros)) => DbValue::Int(micros),
                None => DbValue::Null,
            },
            match price {
                Some((currency, _)) => DbValue::Text(currency.to_owned()),
                None => DbValue::Null,
            },
        ],
    )
}

/// `setDefaultPrice`: `test_store_price` on product create and update. A null price clears every
/// price. A default from before prices by currency existed gets its row first, so changing the
/// currency keeps the old price.
pub async fn set_default_price(
    client: &Client,
    product: &ProductCatalogRow,
    price: Option<(String, i64)>,
) -> Result<ProductCatalogRow, QueryError> {
    let product = current_product(client, product).await?;
    let mut statements = Vec::new();
    match &price {
        Some((currency, amount_micros)) => {
            let old = default_price(&product);
            let rows: Vec<(String, i64)> = match old {
                Some((old_currency, old_micros))
                    if !old_currency.eq_ignore_ascii_case(currency) =>
                {
                    vec![
                        (old_currency, old_micros),
                        (currency.clone(), *amount_micros),
                    ]
                }
                _ => vec![(currency.clone(), *amount_micros)],
            };
            for (currency, amount_micros) in &rows {
                statements.push(upsert_price_statement(
                    &product.id,
                    &product.project_id,
                    currency,
                    *amount_micros,
                ));
            }
            statements.push(set_default_statement(
                &product.id,
                Some((currency, *amount_micros)),
            ));
        }
        None => {
            statements.push(Statement::new(
                "delete from product_prices where product_id = $1",
                vec![DbValue::Text(product.id.clone())],
            ));
            statements.push(set_default_statement(&product.id, None));
        }
    }
    client.batch(&statements).await?;
    current_product(client, &product).await
}

/// `addPrices`: adds the currencies (an existing currency gets the new amount). A product without a
/// price gets a default: USD when it is among them, else the first given.
pub async fn add_prices(
    client: &Client,
    product: &ProductCatalogRow,
    prices: &[(String, i64)],
) -> Result<ProductCatalogRow, QueryError> {
    let product = current_product(client, product).await?;
    let old = default_price(&product);
    let mut rows: Vec<(String, i64)> = match &old {
        Some((old_currency, old_micros))
            if !prices
                .iter()
                .any(|(currency, _)| currency.eq_ignore_ascii_case(old_currency)) =>
        {
            vec![(old_currency.clone(), *old_micros)]
        }
        _ => Vec::new(),
    };
    rows.extend(prices.iter().cloned());
    let mut statements: Vec<Statement> = rows
        .iter()
        .map(|(currency, amount_micros)| {
            upsert_price_statement(&product.id, &product.project_id, currency, *amount_micros)
        })
        .collect();
    let same = old.as_ref().and_then(|(old_currency, _)| {
        prices
            .iter()
            .find(|(currency, _)| currency.eq_ignore_ascii_case(old_currency))
    });
    let default = if let Some((currency, amount_micros)) = same {
        Some((currency.clone(), *amount_micros))
    } else if old.is_none() {
        let chosen = prices
            .iter()
            .find(|(currency, _)| currency == "USD")
            .or_else(|| prices.first())
            .expect("a create always lists one price");
        Some(chosen.clone())
    } else {
        None
    };
    if let Some((currency, amount_micros)) = &default {
        statements.push(set_default_statement(
            &product.id,
            Some((currency, *amount_micros)),
        ));
    }
    client.batch(&statements).await?;
    match default {
        Some(_) => current_product(client, &product).await,
        None => Ok(product),
    }
}

/// `updatePrice`: the new amount, or null when the product has no price in that currency.
pub async fn update_price(
    client: &Client,
    product: &ProductCatalogRow,
    currency: &str,
    amount_micros: i64,
) -> Result<Option<PriceRow>, QueryError> {
    let product = current_product(client, product).await?;
    let rows = price_rows(client, &product.id).await?;
    let all = price_list(
        default_price(&product)
            .as_ref()
            .map(|(currency, micros)| (currency.as_str(), *micros)),
        &rows,
    );
    let Some(current) = all
        .into_iter()
        .find(|row| row.currency.eq_ignore_ascii_case(currency))
    else {
        return Ok(None);
    };
    // The stored row keeps its own case; the shape's currency is uppercase.
    let stored = rows
        .iter()
        .find(|row| row.currency.eq_ignore_ascii_case(&current.currency))
        .and_then(|row| row.id.clone());
    let mut statements = Vec::new();
    let id = match stored {
        Some(stored) => {
            statements.push(Statement::new(
                "update product_prices set amount_micros = $2 where id = $1",
                vec![DbValue::Text(stored.clone()), DbValue::Int(amount_micros)],
            ));
            Some(stored)
        }
        None => {
            // A default written before prices by currency existed has no row yet; it gets one now.
            let id = new_price_id();
            statements.push(Statement::new(
                "insert into product_prices (id, product_id, project_id, currency, amount_micros) \
                 values ($1, $2, $3, $4, $5)",
                vec![
                    DbValue::Text(id.clone()),
                    DbValue::Text(product.id.clone()),
                    DbValue::Text(product.project_id.clone()),
                    DbValue::Text(current.currency.clone()),
                    DbValue::Int(amount_micros),
                ],
            ));
            Some(id)
        }
    };
    if product
        .test_store_price_currency
        .as_deref()
        .is_some_and(|stored| stored.eq_ignore_ascii_case(&current.currency))
    {
        statements.push(set_default_statement(
            &product.id,
            Some((&current.currency, amount_micros)),
        ));
    }
    client.batch(&statements).await?;
    Ok(Some(PriceRow {
        id,
        currency: current.currency,
        amount_micros,
    }))
}

/// `removePrice` (extension): removes one currency. Removing the default makes USD (else the first
/// currency) the default; removing the last price leaves the product without one.
pub async fn remove_price(
    client: &Client,
    product: &ProductCatalogRow,
    currency: &str,
) -> Result<Option<PriceRow>, QueryError> {
    let product = current_product(client, product).await?;
    let rows = price_rows(client, &product.id).await?;
    let all = price_list(
        default_price(&product)
            .as_ref()
            .map(|(currency, micros)| (currency.as_str(), *micros)),
        &rows,
    );
    let Some(gone) = all
        .iter()
        .find(|row| row.currency.eq_ignore_ascii_case(currency))
        .cloned()
    else {
        return Ok(None);
    };
    let mut statements = Vec::new();
    if let Some(stored) = rows
        .iter()
        .find(|row| row.currency.eq_ignore_ascii_case(&gone.currency))
        .and_then(|row| row.id.clone())
    {
        statements.push(Statement::new(
            "delete from product_prices where id = $1",
            vec![DbValue::Text(stored)],
        ));
    }
    if product
        .test_store_price_currency
        .as_deref()
        .is_some_and(|stored| stored.eq_ignore_ascii_case(&gone.currency))
    {
        let next = next_default(&all, &gone.currency);
        statements.push(set_default_statement(
            &product.id,
            next.as_ref()
                .map(|row| (row.currency.as_str(), row.amount_micros)),
        ));
    }
    if !statements.is_empty() {
        client.batch(&statements).await?;
    }
    Ok(Some(gone))
}

// ---- In-app currencies ----------------------------------------------------------------------

/// One row of `virtual_currencies`.
#[derive(Debug, Clone, PartialEq)]
pub struct VirtualCurrencyRow {
    pub project_id: String,
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    pub state: String,
    pub product_grants: Value,
    pub created_at: DateTime<Utc>,
}

fn virtual_currency_from_row(row: &Row) -> VirtualCurrencyRow {
    VirtualCurrencyRow {
        project_id: row.get("project_id"),
        code: row.get("code"),
        name: row.get("name"),
        description: row.get("description"),
        state: row.get("state"),
        product_grants: row.get("product_grants"),
        created_at: row.get("created_at"),
    }
}

const CURRENCY_COLUMNS: &str =
    "project_id, code, name, description, state, product_grants, created_at";

pub async fn virtual_currencies(
    client: &Client,
    project_id: &str,
) -> Result<Vec<VirtualCurrencyRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {CURRENCY_COLUMNS} from virtual_currencies where project_id = $1 \
                 order by created_at, code"
            ),
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(virtual_currency_from_row).collect())
}

pub async fn virtual_currency(
    client: &Client,
    project_id: &str,
    code: &str,
) -> Result<Option<VirtualCurrencyRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {CURRENCY_COLUMNS} from virtual_currencies \
                 where project_id = $1 and code = $2 limit 1"
            ),
            &[&project_id, &code],
        )
        .await?;
    Ok(row.as_ref().map(virtual_currency_from_row))
}

pub struct NewVirtualCurrency<'a> {
    pub project_id: &'a str,
    pub code: &'a str,
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub product_grants: &'a Value,
    pub created_at: DateTime<Utc>,
}

pub async fn insert_virtual_currency(
    client: &Client,
    currency: &NewVirtualCurrency<'_>,
) -> Result<VirtualCurrencyRow, QueryError> {
    let row = client
        .query_one(
            &format!(
                "insert into virtual_currencies (project_id, code, name, description, \
                   product_grants, created_at) values ($1, $2, $3, $4, $5, $6) \
                 returning {CURRENCY_COLUMNS}"
            ),
            &[
                &currency.project_id,
                &currency.code,
                &currency.name,
                &currency.description,
                &currency.product_grants,
                &currency.created_at,
            ],
        )
        .await?;
    Ok(virtual_currency_from_row(&row))
}

pub struct CurrencyFields<'a> {
    pub name: Option<&'a str>,
    pub description: Option<Option<&'a str>>,
    pub product_grants: Option<&'a Value>,
}

pub async fn update_virtual_currency(
    client: &Client,
    project_id: &str,
    code: &str,
    fields: &CurrencyFields<'_>,
) -> Result<Option<VirtualCurrencyRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update virtual_currencies set name = coalesce($3, name), \
                   description = case when $4 then $5 else description end, \
                   product_grants = coalesce($6, product_grants) \
                 where project_id = $1 and code = $2 returning {CURRENCY_COLUMNS}"
            ),
            &[
                &project_id,
                &code,
                &fields.name,
                &fields.description.is_some(),
                &fields.description.flatten(),
                &fields.product_grants,
            ],
        )
        .await?;
    Ok(row.as_ref().map(virtual_currency_from_row))
}

/// `update(virtualCurrencies).set({ state })` (`…/actions/archive|unarchive`).
pub async fn set_virtual_currency_state(
    client: &Client,
    project_id: &str,
    code: &str,
    state: &str,
) -> Result<Option<VirtualCurrencyRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update virtual_currencies set state = $3 where project_id = $1 and code = $2 \
                 returning {CURRENCY_COLUMNS}"
            ),
            &[&project_id, &code, &state],
        )
        .await?;
    Ok(row.as_ref().map(virtual_currency_from_row))
}

/// The delete cascade: the definition, its ledger, then every balance of the project's customers.
pub async fn delete_virtual_currency(
    client: &Client,
    project_id: &str,
    code: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from virtual_currencies where project_id = $1 and code = $2",
            &[&project_id, &code],
        )
        .await?;
    client
        .execute(
            "delete from virtual_currency_transactions where project_id = $1 and code = $2",
            &[&project_id, &code],
        )
        .await?;
    client
        .execute(
            "delete from virtual_currency_balances where code = $1 and customer_id in \
             (select id from customers where project_id = $2)",
            &[&code, &project_id],
        )
        .await?;
    Ok(())
}

// ---- Ownership transfer ---------------------------------------------------------------------

/// `update(projects).set({ ownerUserId: target.u.id })` (`transfer_ownership`).
pub async fn set_project_owner(
    client: &Client,
    project_id: &str,
    user_id: &str,
) -> Result<Option<ProjectRow>, QueryError> {
    let row = client
        .query_opt(
            "update projects set owner_user_id = $2 where id = $1 \
             returning id, name, created_at, transfer_behavior, sandbox_transfer_behavior, \
               sandbox_testing_access, sandbox_testers, owner_user_id, brand",
            &[&project_id, &user_id],
        )
        .await?;
    Ok(row.as_ref().map(|row| ProjectRow {
        id: row.get("id"),
        name: row.get("name"),
        created_at: row.get("created_at"),
        transfer_behavior: row.get("transfer_behavior"),
        sandbox_transfer_behavior: row.get("sandbox_transfer_behavior"),
        sandbox_testing_access: row.get("sandbox_testing_access"),
        sandbox_testers: row.get("sandbox_testers"),
        owner_user_id: row.get("owner_user_id"),
        brand: row.get("brand"),
    }))
}

// ---- Web domain -----------------------------------------------------------------------------

/// Whether another project already holds this web slug (`slugTaken`).
pub async fn web_slug_taken(
    client: &Client,
    slug: &str,
    project_id: &str,
) -> Result<bool, QueryError> {
    let row = client
        .query_opt(
            "select project_id from web_domains where slug = $1 and project_id <> $2 limit 1",
            &[&slug, &project_id],
        )
        .await?;
    Ok(row.is_some())
}

/// `update(webDomains).set({ slug?, customDomain?, status?, verifiedAt?, checkedAt?, error?,
/// verificationToken? })`. Changing the custom domain clears the previous check, exactly like the
/// TypeScript's `Object.assign(set, { verifiedAt: null, checkedAt: null, error: null, … })`.
pub struct DomainFields<'a> {
    pub slug: Option<&'a str>,
    pub custom_domain: Option<Option<&'a str>>,
    pub status: Option<&'a str>,
    pub verification_token: Option<&'a str>,
}

pub async fn update_web_domain(
    client: &Client,
    project_id: &str,
    fields: &DomainFields<'_>,
) -> Result<Option<crate::web::WebDomainRow>, QueryError> {
    let domain_changed = fields.custom_domain.is_some();
    let custom_domain = fields.custom_domain.flatten();
    let sql = format!(
        "update web_domains set \
               slug = coalesce($2, slug), \
               custom_domain = case when $3 then $4::text else custom_domain end, \
               status = coalesce($5, status), \
               verified_at = case when $3 then null else verified_at end, \
               checked_at = case when $3 then null else checked_at end, \
               error = case when $3 then null else error end, \
               domain_hostname_id = case when $3 then null else domain_hostname_id end, \
               domain_ssl_status = case when $3 then null else domain_ssl_status end, \
           verification_token = coalesce($6, verification_token) \
         where project_id = $1 \
         returning {}",
        crate::web::DOMAIN_COLUMNS
    );
    let row = client
        .query_opt(
            &sql,
            &[
                &project_id,
                &fields.slug,
                &domain_changed,
                &custom_domain,
                &fields.status,
                &fields.verification_token,
            ],
        )
        .await?;
    Ok(row.as_ref().map(crate::web::domain_from_row))
}

/// The Cloudflare for SaaS hostname id and certificate stage (`null` clears both). They are
/// internal columns: the dashboard document never shows them, Verify reads them back by id.
pub async fn set_web_domain_hostname(
    client: &Client,
    project_id: &str,
    hostname_id: Option<&str>,
    ssl_status: Option<&str>,
) -> Result<Option<crate::web::WebDomainRow>, QueryError> {
    let sql = format!(
        "update web_domains set domain_hostname_id = $2, domain_ssl_status = $3 \
         where project_id = $1 returning {}",
        crate::web::DOMAIN_COLUMNS
    );
    let row = client
        .query_opt(&sql, &[&project_id, &hostname_id, &ssl_status])
        .await?;
    Ok(row.as_ref().map(crate::web::domain_from_row))
}

/// A verify result: the status, the check time and the error, keeping `verifiedAt` unless the check
/// failed (`verifiedAt: ok ? d.verifiedAt ?? now : null`).
pub async fn set_web_domain_check(
    client: &Client,
    project_id: &str,
    status: &str,
    verified_at: Option<DateTime<Utc>>,
    checked_at: DateTime<Utc>,
    error: Option<&str>,
) -> Result<Option<crate::web::WebDomainRow>, QueryError> {
    let sql = format!(
        "update web_domains set status = $2, \
               verified_at = case when $3::timestamptz is not null then coalesce(verified_at, $3) \
                                  else null end, \
               checked_at = $4, error = $5, \
               domain_hostname_id = case when $2 = 'verified' then domain_hostname_id else null end, \
           domain_ssl_status = case when $2 = 'verified' then domain_ssl_status else null end \
         where project_id = $1 \
         returning {}",
        crate::web::DOMAIN_COLUMNS
    );
    let row = client
        .query_opt(
            &sql,
            &[&project_id, &status, &verified_at, &checked_at, &error],
        )
        .await?;
    Ok(row.as_ref().map(crate::web::domain_from_row))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(currency: &str, amount: i64) -> PriceRow {
        PriceRow {
            id: Some(format!("prc_{currency}")),
            currency: currency.to_owned(),
            amount_micros: amount,
        }
    }

    #[test]
    fn price_list_puts_the_default_first_then_sorts_by_currency() {
        let rows = [row("usd", 100), row("EUR", 200), row("JPY", 300)];
        let list = price_list(Some(("eur", 250)), &rows);
        assert_eq!(
            list.iter()
                .map(|row| (row.currency.as_str(), row.amount_micros))
                .collect::<Vec<_>>(),
            vec![("EUR", 200), ("JPY", 300), ("USD", 100)]
        );
        // A default that has no row yet (written before prices by currency) keeps its own amount.
        let list = price_list(Some(("gbp", 400)), &rows);
        assert_eq!(list[0].currency, "GBP");
        assert_eq!(list[0].amount_micros, 400);
        assert_eq!(list[0].id, None);
        // No default: alphabetical.
        let list = price_list(None, &rows);
        assert_eq!(
            list.iter()
                .map(|row| row.currency.as_str())
                .collect::<Vec<_>>(),
            vec!["EUR", "JPY", "USD"]
        );
    }

    #[test]
    fn next_default_prefers_usd_then_the_first_currency() {
        let rows = [row("EUR", 1), row("USD", 2), row("JPY", 3)];
        assert_eq!(
            next_default(&rows, "eur").map(|row| row.currency),
            Some("USD".to_owned())
        );
        assert_eq!(
            next_default(&rows, "usd").map(|row| row.currency),
            Some("EUR".to_owned())
        );
        assert_eq!(next_default(&[row("eur", 1)], "EUR"), None);
    }
}
// ---- Web Billing price ----------------------------------------------------------------------

/// The Stripe price a Web Billing product was created from (`web_products`), for
/// `listPrices`' second branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebPriceRow {
    pub stripe_price_id: String,
    pub amount_minor: i64,
    pub currency: String,
}

pub async fn web_price(
    client: &Client,
    project_id: &str,
    product_id: &str,
) -> Result<Option<WebPriceRow>, QueryError> {
    let row = client
        .query_opt(
            "select stripe_price_id, amount_minor, currency from web_products \
             where project_id = $1 and product_id = $2 limit 1",
            &[&project_id, &product_id],
        )
        .await?;
    Ok(row.map(|row| WebPriceRow {
        stripe_price_id: row.get("stripe_price_id"),
        amount_minor: row.get("amount_minor"),
        currency: row.get("currency"),
    }))
}
