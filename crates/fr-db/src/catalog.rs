//! Catalog reads for the SDK offerings document and the offline entitlement mapping.
//!
//! Source of truth: `apps/server/src/repo/catalog.ts` (`offeringsJSON`,
//! `productEntitlementMappingJSON`) and `apps/server/src/services/paywalls.ts` /
//! `brand.ts` for what `offeringsJSON` embeds. Rows are the database shape; `fr-api`'s
//! `offerings` module maps them onto the SDK JSON exactly like the TypeScript does.
//!
//! Ordering: the TypeScript queries mostly order by `created_at` (or `position`), and leave
//! ties and the package-product join unordered. Every query here adds `id` as the last
//! tiebreaker so two runs on the same data answer byte-identical documents; the differences
//! that can come out of that are reported in `fr-api/src/offerings.rs` and the block report.

use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One active offering of a project, as `offeringsJSON` lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct OfferingRow {
    pub id: String,
    pub lookup_key: String,
    pub display_name: String,
    pub is_current: bool,
    /// `jsonb`; `None` (SQL NULL) and `Some(Value::Null)` both become `null` in the SDK body.
    pub metadata: Option<Value>,
}

/// The `{id, lookup_key, current}` projection the SDK route reads for the override and the
/// current offering. All states: an archived offering can still be the customer's override.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferingKeyRow {
    pub id: String,
    pub lookup_key: String,
    pub is_current: bool,
}

/// One package of an offering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageRow {
    pub id: String,
    pub offering_id: String,
    pub lookup_key: String,
}

/// A package's active product for the requesting app (`store_identifier` is the store id the
/// SDK shows, `product:plan` for a billing plan).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageProductRow {
    pub package_id: String,
    pub store_identifier: String,
}

/// One paywall row; only `published` (and an `offering_id`) makes an offering serve components.
#[derive(Debug, Clone, PartialEq)]
pub struct PaywallRow {
    pub id: String,
    pub offering_id: Option<String>,
    pub published: Option<Value>,
}

/// An uploaded font (`media_assets.kind = 'font'`), served in `ui_config.app.fonts`.
#[derive(Debug, Clone, PartialEq)]
pub struct FontAssetRow {
    pub id: String,
    pub object_name: String,
    /// `{ name, family_name, hash }` for a font; read as JSON so a malformed row cannot fail the request.
    pub meta: Value,
}

/// An app of the project: what a secret key picks with `X-Platform` (`services/auth.ts`'s
/// `appForPlatform`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRefRow {
    pub id: String,
    pub app_type: String,
}

/// One `entitlement_products` row with the product and its app, for the offline mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductEntitlementRow {
    pub entitlement_lookup_key: String,
    pub store_identifier: String,
    pub product_type: String,
    pub app_type: String,
}

/// Active offerings of a project, oldest first (`offeringsJSON`).
pub async fn active_offerings(
    client: &Client,
    project_id: &str,
) -> Result<Vec<OfferingRow>, QueryError> {
    let rows = client
        .query(
            "select id, lookup_key, display_name, is_current, metadata from offerings \
             where project_id = $1 and state = 'active' \
             order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| OfferingRow {
            id: row.get("id"),
            lookup_key: row.get("lookup_key"),
            display_name: row.get("display_name"),
            is_current: row.get("is_current"),
            metadata: row.get("metadata"),
        })
        .collect())
}

/// Every offering of a project, archived ones included, oldest first.
pub async fn offering_keys(
    client: &Client,
    project_id: &str,
) -> Result<Vec<OfferingKeyRow>, QueryError> {
    let rows = client
        .query(
            "select id, lookup_key, is_current from offerings \
             where project_id = $1 order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| OfferingKeyRow {
            id: row.get("id"),
            lookup_key: row.get("lookup_key"),
            is_current: row.get("is_current"),
        })
        .collect())
}

/// Packages of the given offerings, in display order (`position`, then creation).
pub async fn packages_for(
    client: &Client,
    offering_ids: &[String],
) -> Result<Vec<PackageRow>, QueryError> {
    if offering_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select id, offering_id, lookup_key from packages \
             where offering_id = any($1) order by position, created_at, id",
            &[&offering_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| PackageRow {
            id: row.get("id"),
            offering_id: row.get("offering_id"),
            lookup_key: row.get("lookup_key"),
        })
        .collect())
}

/// The packages' active products for one app, in a deterministic order.
///
/// `offeringsJSON` runs the same join without an order and takes the first row per package
/// with `Array.find`; a package with several matching products for the app is ambiguous there
/// and ordered here by `products.created_at, products.id`. `app_id = None` (a secret key with
/// no `X-Platform`) matches nothing, like `x.appId === null` against a non-null column.
pub async fn package_products_for(
    client: &Client,
    package_ids: &[String],
    app_id: Option<&str>,
) -> Result<Vec<PackageProductRow>, QueryError> {
    let Some(app_id) = app_id else {
        return Ok(Vec::new());
    };
    if package_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select pp.package_id, p.store_identifier from package_products pp \
             join products p on p.id = pp.product_id \
             where pp.package_id = any($1) and p.state = 'active' and p.app_id = $2 \
             order by pp.package_id, p.created_at, p.id",
            &[&package_ids, &app_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| PackageProductRow {
            package_id: row.get("package_id"),
            store_identifier: row.get("store_identifier"),
        })
        .collect())
}

/// The project's paywalls, oldest first; `offeringsJSON` keeps those with an offering and a
/// published version (`publishedByOffering`).
pub async fn paywalls_for(
    client: &Client,
    project_id: &str,
) -> Result<Vec<PaywallRow>, QueryError> {
    let rows = client
        .query(
            "select id, offering_id, published from paywalls \
             where project_id = $1 order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| PaywallRow {
            id: row.get("id"),
            offering_id: row.get("offering_id"),
            published: row.get("published"),
        })
        .collect())
}

/// The project's uploaded fonts, oldest first (`ui_config.app.fonts`).
pub async fn font_assets(
    client: &Client,
    project_id: &str,
) -> Result<Vec<FontAssetRow>, QueryError> {
    let rows = client
        .query(
            "select id, object_name, meta from media_assets \
             where project_id = $1 and kind = 'font' order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| FontAssetRow {
            id: row.get("id"),
            object_name: row.get("object_name"),
            meta: row.get("meta"),
        })
        .collect())
}

/// `projects.brand` (`ui_config.app.colors`); `None` when the row or the column is NULL.
pub async fn project_brand(client: &Client, project_id: &str) -> Result<Option<Value>, QueryError> {
    let row = client
        .query_opt(
            "select brand from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(match row {
        Some(row) => row.get::<_, Option<Value>>("brand"),
        None => None,
    })
}

/// The offering a REST call forced on this customer (`customers.offering_override_id`).
pub async fn offering_override(
    client: &Client,
    customer_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select offering_override_id from customers where id = $1",
            &[&customer_id],
        )
        .await?;
    Ok(row.and_then(|row| row.get::<_, Option<String>>("offering_override_id")))
}

/// The project's apps, oldest first; the SDK route picks one by `X-Platform` for secret keys.
pub async fn apps_for_project(
    client: &Client,
    project_id: &str,
) -> Result<Vec<AppRefRow>, QueryError> {
    let rows = client
        .query(
            "select id, type from apps where project_id = $1 order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| AppRefRow {
            id: row.get("id"),
            app_type: row.get("type"),
        })
        .collect())
}

/// `productEntitlementMappingJSON`'s join: active entitlements, their products and each
/// product's app. `app_id` filters to one app (a public key); `None` is the whole project.
pub async fn product_entitlement_rows(
    client: &Client,
    project_id: &str,
    app_id: Option<&str>,
) -> Result<Vec<ProductEntitlementRow>, QueryError> {
    let rows = client
        .query(
            "select e.lookup_key, p.store_identifier, p.type as product_type, \
                    a.type as app_type, p.id, p.created_at \
             from entitlement_products ep \
             join entitlements e on e.id = ep.entitlement_id \
             join products p on p.id = ep.product_id \
             join apps a on a.id = p.app_id \
             where e.project_id = $1 and e.state = 'active' \
               and ($2::text is null or p.app_id = $2) \
             order by p.created_at, p.id, e.created_at, e.lookup_key",
            &[&project_id, &app_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| ProductEntitlementRow {
            entitlement_lookup_key: row.get("lookup_key"),
            store_identifier: row.get("store_identifier"),
            product_type: row.get("product_type"),
            app_type: row.get("app_type"),
        })
        .collect())
}

/// One product of an app, as receipt verification reads it (`productInfo` in
/// `apps/server/src/repo/catalog.ts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductRow {
    pub id: String,
    pub store_identifier: String,
    pub product_type: String,
    /// ISO 8601 period of a subscription (`P1W`, `P1M`, `P1Y`).
    pub duration: Option<String>,
    /// The product's default Test Store price (micros of `test_store_price_currency`).
    pub test_store_price_micros: Option<i64>,
    pub test_store_price_currency: Option<String>,
}

/// One Test Store price of a product, in one currency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductPriceRow {
    pub product_id: String,
    pub currency: String,
    pub amount_micros: i64,
}

/// Every product of an app, oldest first; archived products are included, like `productInfo`.
pub async fn products_for_app(
    client: &Client,
    app_id: &str,
) -> Result<Vec<ProductRow>, QueryError> {
    let rows = client
        .query(
            "select id, store_identifier, type, duration, test_store_price_micros, \
                    test_store_price_currency \
             from products where app_id = $1 order by created_at, id",
            &[&app_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| ProductRow {
            id: row.get("id"),
            store_identifier: row.get("store_identifier"),
            product_type: row.get("type"),
            duration: row.get("duration"),
            test_store_price_micros: row.get("test_store_price_micros"),
            test_store_price_currency: row.get("test_store_price_currency"),
        })
        .collect())
}

/// The Test Store prices (`product_prices`) of the given products, default row included.
///
/// `pricesOf` only loads the rows of products that have a default price; the caller keeps that
/// rule, so a product with per-currency rows but no default column has no price at all.
pub async fn product_prices_for(
    client: &Client,
    product_ids: &[String],
) -> Result<Vec<ProductPriceRow>, QueryError> {
    if product_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select product_id, currency, amount_micros from product_prices \
             where product_id = any($1) order by product_id, currency",
            &[&product_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| ProductPriceRow {
            product_id: row.get("product_id"),
            currency: row.get("currency"),
            amount_micros: row.get("amount_micros"),
        })
        .collect())
}
