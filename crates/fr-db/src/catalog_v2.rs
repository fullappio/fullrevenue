//! Catalog reads behind the read-only API v2 routes the dashboard's Catalog pages call.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/apps.ts` (the list and detail selects);
//! - `apps/server/src/routes/v2/products.ts` (the list, `app_id` filter and detail);
//! - `apps/server/src/routes/v2/entitlements.ts` (`entitlementProducts`);
//! - `apps/server/src/routes/v2/offerings.ts` (`paywallIds`, the package select and `packageProducts`);
//! - `apps/server/src/routes/v2/shapes.ts` (`priceContext`: `store_listings`, `store_listing_syncs`,
//!   `web_products`).
//!
//! Rows are the database shape; `fr-api`'s `catalog` module maps them onto RevenueCat's v2 JSON. The
//! route handlers load the whole project collection and paginate in memory, exactly like the
//! TypeScript (`paginate`), so no `limit`/`starting_after` reaches SQL here.
//!
//! Ordering: the TypeScript sorts by `created_at`, then by id (`paginate` with `<`/`>`, or
//! `localeCompare` for embedded products). Every query orders by `created_at, id` so the rows arrive
//! in the same order the TypeScript comparator produces for generated ids (`[0-9a-z]`); ties are
//! impossible in practice because ids are unique, but the last key keeps two runs identical.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One row of `apps`, as `appShape` reads it. `secrets` is the sealed map: it stays in memory for
/// the store clients (`fr-api::store_secrets`) and is never part of an API answer; `secret_hints` is
/// what the shape turns into the `*_configured` booleans.
#[derive(Debug, Clone, PartialEq)]
pub struct AppCatalogRow {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub app_type: String,
    pub bundle_id: Option<String>,
    pub public_key: String,
    pub credentials: Value,
    /// `apps.secrets`: `v1:<key id>:…` or `plain:…`, opened by `fr-api` only where a store call
    /// needs it.
    pub secrets: Option<String>,
    pub secret_hints: Value,
    pub created_at: DateTime<Utc>,
}

/// One row of `products`, as `productShape` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductCatalogRow {
    pub id: String,
    pub project_id: String,
    pub app_id: String,
    pub store_identifier: String,
    pub product_type: String,
    pub display_name: Option<String>,
    pub duration: Option<String>,
    pub test_store_price_micros: Option<i64>,
    pub test_store_price_currency: Option<String>,
    pub state: String,
    pub created_at: DateTime<Utc>,
}

/// One row of `entitlements`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntitlementCatalogRow {
    pub id: String,
    pub project_id: String,
    pub lookup_key: String,
    pub display_name: String,
    pub state: String,
    pub created_at: DateTime<Utc>,
}

/// One row of `offerings`.
#[derive(Debug, Clone, PartialEq)]
pub struct OfferingCatalogRow {
    pub id: String,
    pub project_id: String,
    pub lookup_key: String,
    pub display_name: String,
    pub is_current: bool,
    pub metadata: Option<Value>,
    pub state: String,
    pub created_at: DateTime<Utc>,
}

/// One row of `packages`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageCatalogRow {
    pub id: String,
    pub offering_id: String,
    pub lookup_key: String,
    pub display_name: String,
    pub position: i32,
    pub created_at: DateTime<Utc>,
}

/// One `package_products` row with its product (`packageShape`'s embedded `products`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageProductCatalogRow {
    pub package_id: String,
    pub eligibility_criteria: String,
    pub product: ProductCatalogRow,
}

/// One `entitlement_products` row with its product (`entitlementShape`'s embedded `products`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntitlementProductCatalogRow {
    pub entitlement_id: String,
    pub product: ProductCatalogRow,
}

/// The cached store listing of one product (`store_listings`), as `store_details` reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct StoreListingRow {
    pub app_id: String,
    pub store_identifier: String,
    pub display_name: Option<String>,
    pub duration: Option<String>,
    pub store_state: Option<String>,
    pub base_territory: Option<String>,
    pub base_currency: Option<String>,
    pub base_price_micros: Option<i64>,
    /// `listing.prices.length`: how many territories were read.
    pub price_count: i32,
    pub editable: bool,
    pub refreshed_at: DateTime<Utc>,
}

/// One `store_listing_syncs` row: the app's last price refresh (`store_details.refresh_status`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreListingSyncRow {
    pub app_id: String,
    pub status: String,
}

/// One `web_products` row, read for a Stripe web product's price.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebProductRow {
    pub product_id: String,
    pub amount_minor: i64,
    pub currency: String,
}

/// One paywall attached to an offering (`offerings/:id` → `paywall_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaywallIdRow {
    pub offering_id: String,
    pub id: String,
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

/// The project's apps, oldest first.
pub async fn apps(client: &Client, project_id: &str) -> Result<Vec<AppCatalogRow>, QueryError> {
    let rows = client
        .query(
            "select id, project_id, name, type, bundle_id, public_key, credentials, secrets, \
             secret_hints, created_at from apps where project_id = $1 order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| AppCatalogRow {
            id: row.get("id"),
            project_id: row.get("project_id"),
            name: row.get("name"),
            app_type: row.get("type"),
            bundle_id: row.get("bundle_id"),
            public_key: row.get("public_key"),
            credentials: row
                .get::<_, Option<Value>>("credentials")
                .unwrap_or_default(),
            secrets: row.get("secrets"),
            secret_hints: row
                .get::<_, Option<Value>>("secret_hints")
                .unwrap_or_default(),
            created_at: row.get("created_at"),
        })
        .collect())
}

/// One app of the project, or `None` when the id is missing or belongs to another project.
pub async fn app(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<AppCatalogRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, name, type, bundle_id, public_key, credentials, secrets, \
             secret_hints, created_at from apps where project_id = $1 and id = $2 limit 1",
            &[&project_id, &id],
        )
        .await?;
    Ok(row.map(|row| AppCatalogRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        name: row.get("name"),
        app_type: row.get("type"),
        bundle_id: row.get("bundle_id"),
        public_key: row.get("public_key"),
        credentials: row
            .get::<_, Option<Value>>("credentials")
            .unwrap_or_default(),
        secrets: row.get("secrets"),
        secret_hints: row
            .get::<_, Option<Value>>("secret_hints")
            .unwrap_or_default(),
        created_at: row.get("created_at"),
    }))
}

/// The project's products, optionally one app's, oldest first.
pub async fn products(
    client: &Client,
    project_id: &str,
    app_id: Option<&str>,
) -> Result<Vec<ProductCatalogRow>, QueryError> {
    let rows = client
        .query(
            "select id, project_id, app_id, store_identifier, type, display_name, duration, \
                    test_store_price_micros, test_store_price_currency, state, created_at \
             from products where project_id = $1 and ($2::text is null or app_id = $2) \
             order by created_at, id",
            &[&project_id, &app_id],
        )
        .await?;
    Ok(rows.iter().map(product_from_row).collect())
}

/// One product of the project, or `None` when the id is missing or belongs to another project.
pub async fn product(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<ProductCatalogRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, app_id, store_identifier, type, display_name, duration, \
                    test_store_price_micros, test_store_price_currency, state, created_at \
             from products where project_id = $1 and id = $2 limit 1",
            &[&project_id, &id],
        )
        .await?;
    Ok(row.as_ref().map(product_from_row))
}

/// The project's entitlements, oldest first. Archived ones are listed too: the API has no state
/// filter, exactly like the TypeScript.
pub async fn entitlements(
    client: &Client,
    project_id: &str,
) -> Result<Vec<EntitlementCatalogRow>, QueryError> {
    let rows = client
        .query(
            "select id, project_id, lookup_key, display_name, state, created_at from entitlements \
             where project_id = $1 order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| EntitlementCatalogRow {
            id: row.get("id"),
            project_id: row.get("project_id"),
            lookup_key: row.get("lookup_key"),
            display_name: row.get("display_name"),
            state: row.get("state"),
            created_at: row.get("created_at"),
        })
        .collect())
}

/// One entitlement of the project, or `None`.
pub async fn entitlement(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<EntitlementCatalogRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, lookup_key, display_name, state, created_at from entitlements \
             where project_id = $1 and id = $2 limit 1",
            &[&project_id, &id],
        )
        .await?;
    Ok(row.map(|row| EntitlementCatalogRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        lookup_key: row.get("lookup_key"),
        display_name: row.get("display_name"),
        state: row.get("state"),
        created_at: row.get("created_at"),
    }))
}

/// `entitlementProducts`: the products attached to these entitlements, oldest first. Every requested
/// id that has no product still needs an entry in the map the caller builds, so the query returns only
/// the rows and the caller fills the gaps.
pub async fn entitlement_products(
    client: &Client,
    project_id: &str,
    entitlement_ids: &[String],
) -> Result<Vec<EntitlementProductCatalogRow>, QueryError> {
    if entitlement_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select ep.entitlement_id, p.id, p.project_id, p.app_id, p.store_identifier, p.type, \
                    p.display_name, p.duration, p.test_store_price_micros, \
                    p.test_store_price_currency, p.state, p.created_at \
             from entitlement_products ep join products p on p.id = ep.product_id \
             where ep.entitlement_id = any($1) and p.project_id = $2 \
             order by p.created_at, p.id, ep.entitlement_id",
            &[&entitlement_ids, &project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| EntitlementProductCatalogRow {
            entitlement_id: row.get("entitlement_id"),
            product: product_from_row(row),
        })
        .collect())
}

/// The project's offerings, archived ones included, oldest first.
pub async fn offerings(
    client: &Client,
    project_id: &str,
) -> Result<Vec<OfferingCatalogRow>, QueryError> {
    let rows = client
        .query(
            "select id, project_id, lookup_key, display_name, is_current, metadata, state, \
             created_at from offerings where project_id = $1 order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| OfferingCatalogRow {
            id: row.get("id"),
            project_id: row.get("project_id"),
            lookup_key: row.get("lookup_key"),
            display_name: row.get("display_name"),
            is_current: row.get("is_current"),
            metadata: row.get("metadata"),
            state: row.get("state"),
            created_at: row.get("created_at"),
        })
        .collect())
}

/// One offering of the project, or `None`.
pub async fn offering(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<OfferingCatalogRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, lookup_key, display_name, is_current, metadata, state, \
             created_at from offerings where project_id = $1 and id = $2 limit 1",
            &[&project_id, &id],
        )
        .await?;
    Ok(row.map(|row| OfferingCatalogRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        lookup_key: row.get("lookup_key"),
        display_name: row.get("display_name"),
        is_current: row.get("is_current"),
        metadata: row.get("metadata"),
        state: row.get("state"),
        created_at: row.get("created_at"),
    }))
}

/// The packages of these offerings in display order (`position`, then creation).
pub async fn packages_for(
    client: &Client,
    offering_ids: &[String],
) -> Result<Vec<PackageCatalogRow>, QueryError> {
    if offering_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select id, offering_id, lookup_key, display_name, position, created_at from packages \
             where offering_id = any($1) order by position, created_at, id",
            &[&offering_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| PackageCatalogRow {
            id: row.get("id"),
            offering_id: row.get("offering_id"),
            lookup_key: row.get("lookup_key"),
            display_name: row.get("display_name"),
            position: row.get("position"),
            created_at: row.get("created_at"),
        })
        .collect())
}

/// `packageProducts`: each package's products with their eligibility criteria, oldest product first.
pub async fn package_products(
    client: &Client,
    project_id: &str,
    package_ids: &[String],
) -> Result<Vec<PackageProductCatalogRow>, QueryError> {
    if package_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select pp.package_id, pp.eligibility_criteria, p.id, p.project_id, p.app_id, \
                    p.store_identifier, p.type, p.display_name, p.duration, \
                    p.test_store_price_micros, p.test_store_price_currency, p.state, p.created_at \
             from package_products pp join products p on p.id = pp.product_id \
             where pp.package_id = any($1) and p.project_id = $2 \
             order by p.created_at, p.id, pp.package_id",
            &[&package_ids, &project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| PackageProductCatalogRow {
            package_id: row.get("package_id"),
            eligibility_criteria: row.get("eligibility_criteria"),
            product: product_from_row(row),
        })
        .collect())
}

/// `paywallIds`: the paywall attached to each of these offerings (`paywalls.offering_id` is unique).
pub async fn paywall_ids(
    client: &Client,
    project_id: &str,
    offering_ids: &[String],
) -> Result<Vec<PaywallIdRow>, QueryError> {
    if offering_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select offering_id, id from paywalls where project_id = $1 and offering_id = any($2) \
             order by created_at, id",
            &[&project_id, &offering_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| PaywallIdRow {
            offering_id: row.get("offering_id"),
            id: row.get("id"),
        })
        .collect())
}

/// `priceContext`'s store listings: the cached store products of these apps.
pub async fn store_listings(
    client: &Client,
    project_id: &str,
    app_ids: &[String],
) -> Result<Vec<StoreListingRow>, QueryError> {
    if app_ids.is_empty() {
        return Ok(Vec::new());
    }
    // `jsonb_array_length` is the jsonb spelling on Postgres; SQLite has `json_array_length` only.
    const PRICE_COUNT: &str = "json_array_length(prices)";
    let sql = format!(
        "select app_id, store_identifier, display_name, duration, store_state, \
                base_territory, base_currency, base_price_micros, \
                {PRICE_COUNT} as price_count, editable, refreshed_at \
         from store_listings where project_id = $1 and app_id = any($2) \
         order by app_id, store_identifier"
    );
    let rows = client.query(&sql, &[&project_id, &app_ids]).await?;
    Ok(rows
        .iter()
        .map(|row| StoreListingRow {
            app_id: row.get("app_id"),
            store_identifier: row.get("store_identifier"),
            display_name: row.get("display_name"),
            duration: row.get("duration"),
            store_state: row.get("store_state"),
            base_territory: row.get("base_territory"),
            base_currency: row.get("base_currency"),
            base_price_micros: row.get("base_price_micros"),
            price_count: row.get("price_count"),
            editable: row.get("editable"),
            refreshed_at: row.get("refreshed_at"),
        })
        .collect())
}

/// `priceContext`'s sync rows: each app's last price refresh.
pub async fn store_listing_syncs(
    client: &Client,
    project_id: &str,
    app_ids: &[String],
) -> Result<Vec<StoreListingSyncRow>, QueryError> {
    if app_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select app_id, status from store_listing_syncs where project_id = $1 and app_id = any($2)",
            &[&project_id, &app_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| StoreListingSyncRow {
            app_id: row.get("app_id"),
            status: row.get("status"),
        })
        .collect())
}

/// `priceContext`'s web products: the Stripe price each product was created from.
pub async fn web_products(
    client: &Client,
    project_id: &str,
    product_ids: &[String],
) -> Result<Vec<WebProductRow>, QueryError> {
    if product_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select product_id, amount_minor, currency from web_products \
             where project_id = $1 and product_id = any($2)",
            &[&project_id, &product_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| WebProductRow {
            product_id: row.get("product_id"),
            amount_minor: row.get("amount_minor"),
            currency: row.get("currency"),
        })
        .collect())
}

const APP_COLUMNS: &str = "id, project_id, name, type, bundle_id, public_key, credentials, secrets, secret_hints, created_at";

fn app_from_row(row: &Row) -> AppCatalogRow {
    AppCatalogRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        name: row.get("name"),
        app_type: row.get("type"),
        bundle_id: row.get("bundle_id"),
        public_key: row.get("public_key"),
        credentials: row
            .get::<_, Option<Value>>("credentials")
            .unwrap_or_default(),
        secrets: row.get("secrets"),
        secret_hints: row
            .get::<_, Option<Value>>("secret_hints")
            .unwrap_or_default(),
        created_at: row.get("created_at"),
    }
}

/// The store types whose credentials the tick re-checks (`STORE_TYPES` in
/// `services/credential-health.ts`).
pub const CREDENTIAL_STORE_TYPES: [&str; 8] = [
    "app_store",
    "mac_app_store",
    "play_store",
    "amazon",
    "stripe",
    "paddle",
    "roku",
    "galaxy",
];

/// `recheckDueCredentials`'s select: apps never checked, failing apps last checked an hour ago or
/// more, and every app last checked a day ago or more. `limit` rows at most.
pub async fn apps_due_credential_check(
    client: &Client,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<AppCatalogRow>, QueryError> {
    let types: Vec<String> = CREDENTIAL_STORE_TYPES
        .iter()
        .map(|t| (*t).to_owned())
        .collect();
    let hour_ago = now - chrono::Duration::hours(1);
    let day_ago = now - chrono::Duration::hours(24);
    let rows = client
        .query(
            &format!(
                "select {APP_COLUMNS} from apps where type = any($1) and ( \
                 credentials_checked_at is null \
                 or (credentials_status = 'failing' and credentials_checked_at <= $2) \
                 or credentials_checked_at <= $3) \
                 order by credentials_checked_at nulls first, id limit $4"
            ),
            &[&types, &hour_ago, &day_ago, &limit],
        )
        .await?;
    Ok(rows.iter().map(app_from_row).collect())
}

/// `scanDueVoidedPurchases`'s select: the ids of Google Play apps of projects that are not moving
/// whose last voided-purchases scan is a day old or more (or never ran), with that time.
pub async fn apps_due_voided_scan(
    client: &Client,
    now: DateTime<Utc>,
) -> Result<Vec<(String, Option<DateTime<Utc>>)>, QueryError> {
    let day_ago = now - chrono::Duration::hours(24);
    let rows = client
        .query(
            "select id, voided_purchases_checked_at from apps where type = 'play_store' \
             and project_id not in (select id from projects where move_state is not null) \
             and (voided_purchases_checked_at is null or voided_purchases_checked_at <= $1) \
             order by id",
            &[&day_ago],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("id"), row.get("voided_purchases_checked_at")))
        .collect())
}

/// Records when the voided-purchases scan of one app last ran (or, after a failure, the time that
/// makes it due again in an hour).
pub async fn set_voided_purchases_checked_at(
    client: &Client,
    app_id: &str,
    at: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update apps set voided_purchases_checked_at = $2 where id = $1",
            &[&app_id, &at],
        )
        .await?;
    Ok(())
}

/// Clears the credentials status of an app that has no credentials to check, and moves its check
/// time.
pub async fn clear_credentials_status(
    client: &Client,
    app_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update apps set credentials_status = null, credentials_error = null, \
             credentials_checked_at = $2 where id = $1",
            &[&app_id, &now],
        )
        .await?;
    Ok(())
}

/// `refreshDueStorePrices`' select: App Store apps with an App Store Connect key and Play apps with
/// a service account whose cached prices are older than `stale` (or never read), oldest first.
/// The key tests match `connectKeySet` and `hasServiceAccount`: a sealed secret counts by its hint.
pub async fn apps_due_price_refresh(
    client: &Client,
    stale: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<AppCatalogRow>, QueryError> {
    let set = |field: &str| {
        format!(
            "(json_extract(secret_hints, '$.{field}') is not null \
             or nullif(trim(json_extract(credentials, '$.{field}')), '') is not null)"
        )
    };
    let text = |field: &str| {
        format!("nullif(trim(json_extract(credentials, '$.{field}')), '') is not null")
    };
    let sql = format!(
        "select {APP_COLUMNS} from apps where type in ('app_store', 'mac_app_store', 'play_store') \
         and id not in (select app_id from store_listing_syncs where refreshed_at >= $1) \
         and ((type in ('app_store', 'mac_app_store') and {connect} and {key_id} and {issuer}) \
           or (type = 'play_store' and ({play_json} or {play_account}))) \
         order by (select refreshed_at from store_listing_syncs s where s.app_id = apps.id) nulls first, id \
         limit $2",
        connect = set("app_store_connect_api_key"),
        key_id = text("app_store_connect_api_key_id"),
        issuer = text("app_store_connect_api_key_issuer"),
        play_json = set("play_service_account_credentials_json"),
        play_account = set("service_account"),
    );
    let rows = client.query(&sql, &[&stale, &limit]).await?;
    Ok(rows.iter().map(app_from_row).collect())
}

/// `claimDue`: takes an app for the daily price refresh, moving its refresh time to now while it is
/// still stale or creating its refresh row (`never` until the read lands). `false` when an
/// overlapping tick took it first.
pub async fn claim_price_refresh(
    client: &Client,
    app_id: &str,
    project_id: &str,
    now: DateTime<Utc>,
    stale: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let moved = client
        .execute(
            "update store_listing_syncs set refreshed_at = $2 where app_id = $1 and refreshed_at < $3",
            &[&app_id, &now, &stale],
        )
        .await?;
    if moved > 0 {
        return Ok(true);
    }
    let made = client
        .execute(
            "insert into store_listing_syncs (app_id, project_id, status, error, item_count, \
             refreshed_at) values ($1, $2, 'never', null, 0, $3) on conflict (app_id) do nothing",
            &[&app_id, &project_id, &now],
        )
        .await?;
    Ok(made > 0)
}
