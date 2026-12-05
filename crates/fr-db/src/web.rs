//! Web billing rows: web configs, web products, purchase links, funnels, discounts and the project's
//! web address.
//!
//! Sources, ported literally: `packages/db/src/schema.ts` (`webConfigs`, `webProducts`,
//! `webDomains`, `purchaseLinks`, `funnels`, `funnelEvents`, `webCheckouts`, `discounts`,
//! `discountCodes`) and the reads in `apps/server/src/services/web/{config,catalog,domains,discounts,
//! funnels}.ts` and `apps/server/src/routes/v2/{web,discounts}.ts`.
//!
//! Rows keep the database shape (jsonb as [`Value`], `timestamptz` as [`DateTime<Utc>`]); the
//! adapters in `fr-api` build the wire documents from them. The writing queries take every column
//! the TypeScript writes, so a request that writes one member stores exactly what Drizzle would.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::catalog_v2::{AppCatalogRow, ProductCatalogRow};
use crate::client::Client;
use crate::models::QueryError;

use crate::db::Executor;
use crate::db::Row;
/// One row of `web_products`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebProductFullRow {
    pub product_id: String,
    pub project_id: String,
    pub app_id: String,
    pub stripe_product_id: String,
    pub stripe_price_id: String,
    pub amount_minor: i64,
    pub currency: String,
    pub interval: Option<String>,
    pub interval_count: Option<i32>,
    pub trial_days: Option<i32>,
    pub created_at: DateTime<Utc>,
}

/// One `web_products` row with its product (`webProductsOf`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebProductJoinRow {
    pub product: ProductCatalogRow,
    pub web: WebProductFullRow,
}

/// One row of `web_domains`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebDomainRow {
    pub project_id: String,
    pub slug: String,
    pub custom_domain: Option<String>,
    pub verification_token: String,
    pub status: String,
    pub verified_at: Option<DateTime<Utc>>,
    pub checked_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
    /// Cloudflare for SaaS: the custom hostname id, stored so Verify re-reads its certificate by id.
    pub domain_hostname_id: Option<String>,
    /// The certificate stage (`active`, `pending`, `failed`, `unknown`), read back on Verify.
    pub domain_ssl_status: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Every read and write returns these columns, in one place so a new column cannot be forgotten.
pub(crate) const DOMAIN_COLUMNS: &str = "project_id, slug, custom_domain, verification_token, status, \
     verified_at, checked_at, error, domain_hostname_id, domain_ssl_status, created_at";

/// One row of `web_configs`.
#[derive(Debug, Clone, PartialEq)]
pub struct WebConfigRow {
    pub app_id: String,
    pub project_id: String,
    pub config: Value,
    pub updated_at: DateTime<Utc>,
}

/// One row of `purchase_links`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseLinkRow {
    pub id: String,
    pub project_id: String,
    pub app_id: String,
    pub offering_id: String,
    pub name: String,
    pub slug: String,
    pub discount_id: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub disabled_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// A `purchase_links` write: every mutable column, in the shape the route computes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPurchaseLink<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub offering_id: &'a str,
    pub name: &'a str,
    pub slug: &'a str,
    pub discount_id: Option<&'a str>,
    pub expires_at: Option<DateTime<Utc>>,
    pub disabled_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// The `(source_id, status)` counts of a link's checkouts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutStat {
    pub source_id: String,
    pub status: String,
    pub n: i64,
}

/// One row of `funnels`.
#[derive(Debug, Clone, PartialEq)]
pub struct FunnelRow {
    pub id: String,
    pub project_id: String,
    pub app_id: Option<String>,
    pub name: String,
    pub slug: String,
    pub draft: Value,
    pub published: Option<Value>,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A `funnels` write.
#[derive(Debug, Clone, PartialEq)]
pub struct NewFunnel<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: Option<&'a str>,
    pub name: &'a str,
    pub slug: &'a str,
    pub draft: &'a Value,
    pub created_at: DateTime<Utc>,
}

/// The distinct-session count of one funnel event type in the last 30 days.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunnelStat {
    pub funnel_id: String,
    pub event_type: String,
    /// `count(distinct …)`, read as a 64-bit integer.
    pub n: i64,
}

/// One row of `discounts`.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscountRow {
    pub id: String,
    pub project_id: String,
    pub identifier: String,
    pub customer_facing_name: String,
    pub discount_type: String,
    pub percentage: Option<i32>,
    pub fixed_amounts: Option<Value>,
    pub duration_mode: String,
    pub time_window: Option<String>,
    pub eligibility: String,
    pub product_identifiers: Option<Value>,
    pub max_redemptions: Option<i32>,
    pub expires_at: Option<DateTime<Utc>>,
    pub disabled_at: Option<DateTime<Utc>>,
    pub times_redeemed: i32,
    pub stripe: Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// A `discounts` write: every column the create and update routes set.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscountWrite<'a> {
    pub identifier: &'a str,
    pub customer_facing_name: &'a str,
    pub discount_type: &'a str,
    pub percentage: Option<i32>,
    pub fixed_amounts: Option<&'a Value>,
    pub duration_mode: &'a str,
    pub time_window: Option<&'a str>,
    pub eligibility: &'a str,
    pub product_identifiers: Option<&'a Value>,
    pub max_redemptions: Option<i32>,
    pub expires_at: Option<DateTime<Utc>>,
    pub disabled_at: Option<DateTime<Utc>>,
    pub stripe: &'a Value,
    pub updated_at: DateTime<Utc>,
}

/// One row of `discount_codes`.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscountCodeRow {
    pub project_id: String,
    pub code_key: String,
    pub code: String,
    pub discount_id: String,
    pub times_redeemed: i32,
    pub stripe: Value,
    pub created_at: DateTime<Utc>,
}

// ---- Apps and the project address ------------------------------------------------------------

/// The project's name, for the default web slug.
pub async fn project_name(client: &Client, project_id: &str) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select name from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    Ok(row.map(|row| row.get("name")))
}

/// One `web_domains` row: the columns every read and write returns.
pub(crate) fn domain_from_row(row: &Row) -> WebDomainRow {
    WebDomainRow {
        project_id: row.get("project_id"),
        slug: row.get("slug"),
        custom_domain: row.get("custom_domain"),
        verification_token: row.get("verification_token"),
        status: row.get("status"),
        verified_at: row.get("verified_at"),
        checked_at: row.get("checked_at"),
        error: row.get("error"),
        domain_hostname_id: row.get("domain_hostname_id"),
        domain_ssl_status: row.get("domain_ssl_status"),
        created_at: row.get("created_at"),
    }
}

/// The project's web domain row, or `None` when no page was ever created.
pub async fn web_domain(
    client: &Client,
    project_id: &str,
) -> Result<Option<WebDomainRow>, QueryError> {
    let sql = format!("select {DOMAIN_COLUMNS} from web_domains where project_id = $1 limit 1");
    let row = client.query_opt(&sql, &[&project_id]).await?;
    Ok(row.as_ref().map(domain_from_row))
}

/// One `web_domains` row by its project slug (the hosted pages' address).
pub async fn web_domain_by_slug(
    client: &Client,
    slug: &str,
) -> Result<Option<WebDomainRow>, QueryError> {
    let sql = format!("select {DOMAIN_COLUMNS} from web_domains where slug = $1 limit 1");
    let row = client.query_opt(&sql, &[&slug]).await?;
    Ok(row.as_ref().map(domain_from_row))
}

/// `domainOf`'s insert: `onConflictDoNothing().returning()`, the row only when this call created it.
pub async fn insert_web_domain(
    client: &Client,
    project_id: &str,
    slug: &str,
    verification_token: &str,
    created_at: DateTime<Utc>,
) -> Result<Option<WebDomainRow>, QueryError> {
    let sql = format!(
        "insert into web_domains (project_id, slug, verification_token, status, created_at) \
         values ($1, $2, $3, 'none', $4) on conflict do nothing returning {DOMAIN_COLUMNS}"
    );
    let row = client
        .query_opt(
            &sql,
            &[&project_id, &slug, &verification_token, &created_at],
        )
        .await?;
    Ok(row.as_ref().map(domain_from_row))
}

// ---- Web config ------------------------------------------------------------------------------

/// The web config of one Stripe app (`webConfigOf`).
pub async fn web_config(client: &Client, app_id: &str) -> Result<Option<WebConfigRow>, QueryError> {
    let row = client
        .query_opt(
            "select app_id, project_id, config, updated_at from web_configs where app_id = $1 \
             limit 1",
            &[&app_id],
        )
        .await?;
    Ok(row.map(|row| WebConfigRow {
        app_id: row.get("app_id"),
        project_id: row.get("project_id"),
        config: row.get("config"),
        updated_at: row.get("updated_at"),
    }))
}

/// `saveWebConfig`'s upsert: `on conflict (app_id) do update set config, updated_at`.
pub async fn upsert_web_config(
    client: &Client,
    app_id: &str,
    project_id: &str,
    config: &Value,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into web_configs (app_id, project_id, config, created_at, updated_at) \
             values ($1, $2, $3, $4, $4) \
             on conflict (app_id) do update set config = $3, updated_at = $4",
            &[&app_id, &project_id, &config, &now],
        )
        .await?;
    Ok(())
}

// ---- Web products ----------------------------------------------------------------------------

fn product_from_row(row: &Row) -> ProductCatalogRow {
    ProductCatalogRow {
        id: row.get("product__id"),
        project_id: row.get("product__project_id"),
        app_id: row.get("product__app_id"),
        store_identifier: row.get("product__store_identifier"),
        product_type: row.get("product__type"),
        display_name: row.get("product__display_name"),
        duration: row.get("product__duration"),
        test_store_price_micros: row.get("product__test_store_price_micros"),
        test_store_price_currency: row.get("product__test_store_price_currency"),
        state: row.get("product__state"),
        created_at: row.get("product__created_at"),
    }
}

/// `webProductsOf`: the project's web products, of one app when asked, with the product row.
pub async fn web_products(
    client: &Client,
    project_id: &str,
    app_id: Option<&str>,
) -> Result<Vec<WebProductJoinRow>, QueryError> {
    let rows = client
        .query(
            "select p.id as product__id, p.project_id as product__project_id, \
                    p.app_id as product__app_id, p.store_identifier as product__store_identifier, \
                    p.type as product__type, p.display_name as product__display_name, \
                    p.duration as product__duration, \
                    p.test_store_price_micros as product__test_store_price_micros, \
                    p.test_store_price_currency as product__test_store_price_currency, \
                    p.state as product__state, p.created_at as product__created_at, \
                    w.product_id, w.project_id, w.app_id, w.stripe_product_id, w.stripe_price_id, \
                    w.amount_minor, w.currency, w.interval, w.interval_count, w.trial_days, \
                    w.created_at \
             from web_products w join products p on p.id = w.product_id \
             where w.project_id = $1 and ($2::text is null or w.app_id = $2) \
             order by w.created_at, w.product_id",
            &[&project_id, &app_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| WebProductJoinRow {
            product: product_from_row(row),
            web: WebProductFullRow {
                product_id: row.get("product_id"),
                project_id: row.get("project_id"),
                app_id: row.get("app_id"),
                stripe_product_id: row.get("stripe_product_id"),
                stripe_price_id: row.get("stripe_price_id"),
                amount_minor: row.get("amount_minor"),
                currency: row.get("currency"),
                interval: row.get("interval"),
                interval_count: row.get("interval_count"),
                trial_days: row.get("trial_days"),
                created_at: row.get("created_at"),
            },
        })
        .collect())
}

/// The distinct offering ids that hold one of these products (`offeringsWithWeb`).
pub async fn offering_ids_with_products(
    client: &Client,
    product_ids: &[String],
) -> Result<Vec<String>, QueryError> {
    if product_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select distinct pk.offering_id from package_products pp \
             join packages pk on pk.id = pp.package_id where pp.product_id = any($1)",
            &[&product_ids],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("offering_id")).collect())
}

// ---- Purchase links --------------------------------------------------------------------------

fn link_from_row(row: &Row) -> PurchaseLinkRow {
    PurchaseLinkRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        app_id: row.get("app_id"),
        offering_id: row.get("offering_id"),
        name: row.get("name"),
        slug: row.get("slug"),
        discount_id: row.get("discount_id"),
        expires_at: row.get("expires_at"),
        disabled_at: row.get("disabled_at"),
        created_at: row.get("created_at"),
    }
}

/// The project's purchase links.
pub async fn purchase_links(
    client: &Client,
    project_id: &str,
) -> Result<Vec<PurchaseLinkRow>, QueryError> {
    let rows = client
        .query(
            "select id, project_id, app_id, offering_id, name, slug, discount_id, expires_at, \
             disabled_at, created_at from purchase_links where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(link_from_row).collect())
}

/// One purchase link of the project.
pub async fn purchase_link(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<PurchaseLinkRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, app_id, offering_id, name, slug, discount_id, expires_at, \
             disabled_at, created_at from purchase_links where project_id = $1 and id = $2 limit 1",
            &[&project_id, &id],
        )
        .await?;
    Ok(row.as_ref().map(link_from_row))
}

/// A link with this slug in the project, if any.
pub async fn purchase_link_by_slug(
    client: &Client,
    project_id: &str,
    slug: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select id from purchase_links where project_id = $1 and slug = $2 limit 1",
            &[&project_id, &slug],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

/// The link a hosted page serves, by its slug.
pub async fn purchase_link_of_slug(
    client: &Client,
    project_id: &str,
    slug: &str,
) -> Result<Option<PurchaseLinkRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, app_id, offering_id, name, slug, discount_id, expires_at, \
             disabled_at, created_at from purchase_links \
             where project_id = $1 and slug = $2 limit 1",
            &[&project_id, &slug],
        )
        .await?;
    Ok(row.as_ref().map(link_from_row))
}

/// Inserts one purchase link and returns the stored row.
pub async fn insert_purchase_link(
    client: &Client,
    link: &NewPurchaseLink<'_>,
) -> Result<PurchaseLinkRow, QueryError> {
    let row = client
        .query_one(
            "insert into purchase_links (id, project_id, app_id, offering_id, name, slug, \
             discount_id, expires_at, disabled_at, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
             returning id, project_id, app_id, offering_id, name, slug, discount_id, expires_at, \
             disabled_at, created_at",
            &[
                &link.id,
                &link.project_id,
                &link.app_id,
                &link.offering_id,
                &link.name,
                &link.slug,
                &link.discount_id,
                &link.expires_at,
                &link.disabled_at,
                &link.created_at,
            ],
        )
        .await?;
    Ok(link_from_row(&row))
}

/// Replaces every mutable column of a purchase link (the PATCH route computes the merged row).
pub async fn update_purchase_link(
    client: &Client,
    id: &str,
    link: &NewPurchaseLink<'_>,
) -> Result<PurchaseLinkRow, QueryError> {
    let row = client
        .query_one(
            "update purchase_links set app_id = $2, offering_id = $3, name = $4, slug = $5, \
             discount_id = $6, expires_at = $7, disabled_at = $8 where id = $1 \
             returning id, project_id, app_id, offering_id, name, slug, discount_id, expires_at, \
             disabled_at, created_at",
            &[
                &id,
                &link.app_id,
                &link.offering_id,
                &link.name,
                &link.slug,
                &link.discount_id,
                &link.expires_at,
                &link.disabled_at,
            ],
        )
        .await?;
    Ok(link_from_row(&row))
}

/// Deletes one purchase link.
pub async fn delete_purchase_link(client: &Client, id: &str) -> Result<(), QueryError> {
    client
        .execute("delete from purchase_links where id = $1", &[&id])
        .await?;
    Ok(())
}

/// The checkout counts of these links, by status (`linkShapes`' stats query).
pub async fn checkout_stats(
    client: &Client,
    source_type: &str,
    source_ids: &[String],
) -> Result<Vec<CheckoutStat>, QueryError> {
    if source_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select source_id, status, count(*)::int as n from web_checkouts \
             where source_type = $1 and source_id = any($2) group by source_id, status",
            &[&source_type, &source_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| CheckoutStat {
            source_id: row.get("source_id"),
            status: row.get("status"),
            n: i64::from(row.get::<_, i32>("n")),
        })
        .collect())
}

// ---- Funnels ---------------------------------------------------------------------------------

fn funnel_from_row(row: &Row) -> FunnelRow {
    FunnelRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        app_id: row.get("app_id"),
        name: row.get("name"),
        slug: row.get("slug"),
        draft: row.get("draft"),
        published: row.get("published"),
        published_at: row.get("published_at"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

/// The project's funnels.
pub async fn funnels(client: &Client, project_id: &str) -> Result<Vec<FunnelRow>, QueryError> {
    let rows = client
        .query(
            "select id, project_id, app_id, name, slug, draft, published, published_at, \
             created_at, updated_at from funnels where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(funnel_from_row).collect())
}

/// One funnel of the project.
pub async fn funnel(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<FunnelRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, app_id, name, slug, draft, published, published_at, \
             created_at, updated_at from funnels where project_id = $1 and id = $2 limit 1",
            &[&project_id, &id],
        )
        .await?;
    Ok(row.as_ref().map(funnel_from_row))
}

/// A funnel with this slug in the project, if any.
pub async fn funnel_by_slug(
    client: &Client,
    project_id: &str,
    slug: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select id from funnels where project_id = $1 and slug = $2 limit 1",
            &[&project_id, &slug],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

/// The funnel a hosted page serves, by its slug.
pub async fn funnel_of_slug(
    client: &Client,
    project_id: &str,
    slug: &str,
) -> Result<Option<FunnelRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, app_id, name, slug, draft, published, published_at, \
             created_at, updated_at from funnels \
             where project_id = $1 and slug = $2 limit 1",
            &[&project_id, &slug],
        )
        .await?;
    Ok(row.as_ref().map(funnel_from_row))
}

/// One funnel by id (the public events endpoint knows only the id the page sends).
pub async fn funnel_of_id(client: &Client, id: &str) -> Result<Option<FunnelRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, app_id, name, slug, draft, published, published_at, \
             created_at, updated_at from funnels where id = $1 limit 1",
            &[&id],
        )
        .await?;
    Ok(row.as_ref().map(funnel_from_row))
}

/// Inserts one funnel and returns the stored row.
pub async fn insert_funnel(
    client: &Client,
    funnel: &NewFunnel<'_>,
) -> Result<FunnelRow, QueryError> {
    let row = client
        .query_one(
            "insert into funnels (id, project_id, app_id, name, slug, draft, published, \
             published_at, created_at, updated_at) \
             values ($1, $2, $3, $4, $5, $6, null, null, $7, $7) \
             returning id, project_id, app_id, name, slug, draft, published, published_at, \
             created_at, updated_at",
            &[
                &funnel.id,
                &funnel.project_id,
                &funnel.app_id,
                &funnel.name,
                &funnel.slug,
                &funnel.draft,
                &funnel.created_at,
            ],
        )
        .await?;
    Ok(funnel_from_row(&row))
}

/// Replaces the members the PATCH route writes; `updated_at` is always the request time.
pub async fn update_funnel(
    client: &Client,
    id: &str,
    app_id: Option<&str>,
    name: &str,
    slug: &str,
    draft: &Value,
    now: DateTime<Utc>,
) -> Result<FunnelRow, QueryError> {
    let row = client
        .query_one(
            "update funnels set app_id = $2, name = $3, slug = $4, draft = $5, updated_at = $6 \
             where id = $1 \
             returning id, project_id, app_id, name, slug, draft, published, published_at, \
             created_at, updated_at",
            &[&id, &app_id, &name, &slug, &draft, &now],
        )
        .await?;
    Ok(funnel_from_row(&row))
}

/// Deletes one funnel.
pub async fn delete_funnel(client: &Client, id: &str) -> Result<(), QueryError> {
    client
        .execute("delete from funnels where id = $1", &[&id])
        .await?;
    Ok(())
}

/// Publishes a funnel: the draft becomes the published document and the funnel's app is fixed.
pub async fn publish_funnel(
    client: &Client,
    id: &str,
    app_id: &str,
    now: DateTime<Utc>,
) -> Result<FunnelRow, QueryError> {
    let row = client
        .query_one(
            "update funnels set published = draft, published_at = $2, app_id = $3, \
             updated_at = $2 where id = $1 \
             returning id, project_id, app_id, name, slug, draft, published, published_at, \
             created_at, updated_at",
            &[&id, &now, &app_id],
        )
        .await?;
    Ok(funnel_from_row(&row))
}

/// Unpublishes a funnel; the draft stays.
pub async fn unpublish_funnel(
    client: &Client,
    id: &str,
    now: DateTime<Utc>,
) -> Result<FunnelRow, QueryError> {
    let row = client
        .query_one(
            "update funnels set published = null, published_at = null, updated_at = $2 \
             where id = $1 \
             returning id, project_id, app_id, name, slug, draft, published, published_at, \
             created_at, updated_at",
            &[&id, &now],
        )
        .await?;
    Ok(funnel_from_row(&row))
}

/// One `funnel_events` aggregate row (`funnelAnalytics`'s group by type and step).
#[derive(Debug, Clone, PartialEq)]
pub struct FunnelEventGroupRow {
    pub event_type: String,
    pub step_id: Option<String>,
    /// `count(distinct session_id)`.
    pub sessions: i64,
    /// `count(*)`.
    pub total: i64,
    pub revenue: f64,
}

/// `funnelAnalytics`'s grouped event counts since `since`.
pub async fn funnel_event_groups(
    client: &Client,
    funnel_id: &str,
    since: DateTime<Utc>,
) -> Result<Vec<FunnelEventGroupRow>, QueryError> {
    let rows = client
        .query(
            "select type, step_id, count(distinct session_id)::bigint as n, count(*)::bigint as total, \
             coalesce(sum(revenue_usd), 0) as revenue from funnel_events \
             where funnel_id = $1 and created_at >= $2 group by type, step_id",
            &[&funnel_id, &since],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| FunnelEventGroupRow {
            event_type: row.get("type"),
            step_id: row.get("step_id"),
            sessions: row.get("n"),
            total: row.get("total"),
            revenue: row.get("revenue"),
        })
        .collect())
}

/// One day of `funnelAnalytics`'s daily series.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunnelDailyRow {
    pub day: String,
    pub event_type: String,
    pub sessions: i64,
}

/// `funnelAnalytics`'s daily views and purchases since `since`.
pub async fn funnel_daily(
    client: &Client,
    funnel_id: &str,
    since: DateTime<Utc>,
) -> Result<Vec<FunnelDailyRow>, QueryError> {
    let day = "strftime('%Y-%m-%d', created_at)";
    let rows = client
        .query(
            &format!(
                "select {day} as d, type, \
                 count(distinct session_id)::bigint as n from funnel_events \
                 where funnel_id = $1 and created_at >= $2 and type in ('funnel_viewed', 'purchase') \
                 group by 1, type"
            ),
            &[&funnel_id, &since],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| FunnelDailyRow {
            day: row.get("d"),
            event_type: row.get("type"),
            sessions: row.get("n"),
        })
        .collect())
}

/// `count(distinct session_id)` of `funnel_viewed`/`purchase` events since `since`, per funnel.
pub async fn funnel_stats(
    client: &Client,
    funnel_ids: &[String],
    since: DateTime<Utc>,
) -> Result<Vec<FunnelStat>, QueryError> {
    if funnel_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select funnel_id, type, count(distinct session_id)::bigint as n from funnel_events \
             where funnel_id = any($1) and created_at >= $2 and type in ('funnel_viewed','purchase') \
             group by funnel_id, type",
            &[&funnel_ids, &since],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| FunnelStat {
            funnel_id: row.get("funnel_id"),
            event_type: row.get("type"),
            n: row.get("n"),
        })
        .collect())
}

// ---- Discounts -------------------------------------------------------------------------------

fn discount_from_row(row: &Row) -> DiscountRow {
    DiscountRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        identifier: row.get("identifier"),
        customer_facing_name: row.get("customer_facing_name"),
        discount_type: row.get("type"),
        percentage: row.get("percentage"),
        fixed_amounts: row.get("fixed_amounts"),
        duration_mode: row.get("duration_mode"),
        time_window: row.get("time_window"),
        eligibility: row.get("eligibility"),
        product_identifiers: row.get("product_identifiers"),
        max_redemptions: row.get("max_redemptions"),
        expires_at: row.get("expires_at"),
        disabled_at: row.get("disabled_at"),
        times_redeemed: row.get("times_redeemed"),
        stripe: row.get("stripe"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

/// The project's discounts.
pub async fn discounts(client: &Client, project_id: &str) -> Result<Vec<DiscountRow>, QueryError> {
    let rows = client
        .query(
            "select id, project_id, identifier, customer_facing_name, type, percentage, \
             fixed_amounts, duration_mode, time_window, eligibility, product_identifiers, \
             max_redemptions, expires_at, disabled_at, times_redeemed, stripe, created_at, \
             updated_at from discounts where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(discount_from_row).collect())
}

/// One discount of the project.
pub async fn discount(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<DiscountRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, identifier, customer_facing_name, type, percentage, \
             fixed_amounts, duration_mode, time_window, eligibility, product_identifiers, \
             max_redemptions, expires_at, disabled_at, times_redeemed, stripe, created_at, \
             updated_at from discounts where project_id = $1 and id = $2 limit 1",
            &[&project_id, &id],
        )
        .await?;
    Ok(row.as_ref().map(discount_from_row))
}

/// Inserts one discount and returns the stored row.
pub async fn insert_discount(
    client: &Client,
    id: &str,
    project_id: &str,
    write: &DiscountWrite<'_>,
    created_at: DateTime<Utc>,
) -> Result<DiscountRow, QueryError> {
    let row = client
        .query_one(
            "insert into discounts (id, project_id, identifier, customer_facing_name, type, \
             percentage, fixed_amounts, duration_mode, time_window, eligibility, \
             product_identifiers, max_redemptions, expires_at, disabled_at, times_redeemed, \
             stripe, created_at, updated_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, 0, $15, $16, \
             $16) \
             returning id, project_id, identifier, customer_facing_name, type, percentage, \
             fixed_amounts, duration_mode, time_window, eligibility, product_identifiers, \
             max_redemptions, expires_at, disabled_at, times_redeemed, stripe, created_at, \
             updated_at",
            &[
                &id,
                &project_id,
                &write.identifier,
                &write.customer_facing_name,
                &write.discount_type,
                &write.percentage,
                &write.fixed_amounts,
                &write.duration_mode,
                &write.time_window,
                &write.eligibility,
                &write.product_identifiers,
                &write.max_redemptions,
                &write.expires_at,
                &write.disabled_at,
                &write.stripe,
                &created_at,
            ],
        )
        .await?;
    Ok(discount_from_row(&row))
}

/// Replaces every mutable column of a discount (the PATCH route computes the merged row).
pub async fn update_discount(
    client: &Client,
    id: &str,
    write: &DiscountWrite<'_>,
) -> Result<DiscountRow, QueryError> {
    let row = client
        .query_one(
            "update discounts set customer_facing_name = $2, type = $3, percentage = $4, \
             fixed_amounts = $5, duration_mode = $6, time_window = $7, eligibility = $8, \
             product_identifiers = $9, max_redemptions = $10, expires_at = $11, disabled_at = $12, \
             stripe = $13, updated_at = $14 where id = $1 \
             returning id, project_id, identifier, customer_facing_name, type, percentage, \
             fixed_amounts, duration_mode, time_window, eligibility, product_identifiers, \
             max_redemptions, expires_at, disabled_at, times_redeemed, stripe, created_at, \
             updated_at",
            &[
                &id,
                &write.customer_facing_name,
                &write.discount_type,
                &write.percentage,
                &write.fixed_amounts,
                &write.duration_mode,
                &write.time_window,
                &write.eligibility,
                &write.product_identifiers,
                &write.max_redemptions,
                &write.expires_at,
                &write.disabled_at,
                &write.stripe,
                &write.updated_at,
            ],
        )
        .await?;
    Ok(discount_from_row(&row))
}

/// Deletes one discount (its codes cascade).
pub async fn delete_discount(client: &Client, id: &str) -> Result<(), QueryError> {
    client
        .execute("delete from discounts where id = $1", &[&id])
        .await?;
    Ok(())
}

fn code_from_row(row: &Row) -> DiscountCodeRow {
    DiscountCodeRow {
        project_id: row.get("project_id"),
        code_key: row.get("code_key"),
        code: row.get("code"),
        discount_id: row.get("discount_id"),
        times_redeemed: row.get("times_redeemed"),
        stripe: row.get("stripe"),
        created_at: row.get("created_at"),
    }
}

/// Every code of the project, in creation order.
pub async fn discount_codes(
    client: &Client,
    project_id: &str,
) -> Result<Vec<DiscountCodeRow>, QueryError> {
    let rows = client
        .query(
            "select project_id, code_key, code, discount_id, times_redeemed, stripe, created_at \
             from discount_codes where project_id = $1 order by created_at, code_key",
            &[&project_id],
        )
        .await?;
    Ok(rows.iter().map(code_from_row).collect())
}

/// One discount's codes, in creation order (`codesOf`).
pub async fn discount_codes_for(
    client: &Client,
    discount_id: &str,
) -> Result<Vec<DiscountCodeRow>, QueryError> {
    let rows = client
        .query(
            "select project_id, code_key, code, discount_id, times_redeemed, stripe, created_at \
             from discount_codes where discount_id = $1 order by created_at, code_key",
            &[&discount_id],
        )
        .await?;
    Ok(rows.iter().map(code_from_row).collect())
}

/// One code of the project by its upper-cased key.
pub async fn discount_code(
    client: &Client,
    project_id: &str,
    code_key: &str,
) -> Result<Option<DiscountCodeRow>, QueryError> {
    let row = client
        .query_opt(
            "select project_id, code_key, code, discount_id, times_redeemed, stripe, created_at \
             from discount_codes where project_id = $1 and code_key = $2 limit 1",
            &[&project_id, &code_key],
        )
        .await?;
    Ok(row.as_ref().map(code_from_row))
}

/// Inserts every code of one request in one statement, in the order given.
pub async fn insert_discount_codes(
    client: &Client,
    project_id: &str,
    discount_id: &str,
    codes: &[(String, String)],
    now: DateTime<Utc>,
) -> Result<Vec<DiscountCodeRow>, QueryError> {
    let keys: Vec<String> = codes.iter().map(|(key, _)| key.clone()).collect();
    let texts: Vec<String> = codes.iter().map(|(_, code)| code.clone()).collect();
    let sql = {
        // Two parallel arrays are two `json_each` rows joined on the array index (`key`).
        "insert into discount_codes (project_id, code_key, code, discount_id, times_redeemed, \
         stripe, created_at) \
         select $1, keys.value, texts.value, $2, 0, '{}', $3 \
         from json_each($4) as keys join json_each($5) as texts on texts.key = keys.key \
         returning project_id, code_key, code, discount_id, times_redeemed, stripe, created_at"
    };
    let rows = client
        .query(sql, &[&project_id, &discount_id, &now, &keys, &texts])
        .await?;
    Ok(rows.iter().map(code_from_row).collect())
}

/// Deletes one code by its upper-cased key.
pub async fn delete_discount_code(
    client: &Client,
    project_id: &str,
    code_key: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "delete from discount_codes where project_id = $1 and code_key = $2",
            &[&project_id, &code_key],
        )
        .await?;
    Ok(())
}

/// Deletes every code of one discount (a failed Stripe sync rolls a code request back).
pub async fn delete_discount_codes(
    client: &Client,
    project_id: &str,
    code_keys: &[String],
) -> Result<(), QueryError> {
    if code_keys.is_empty() {
        return Ok(());
    }
    client
        .execute(
            "delete from discount_codes where project_id = $1 and code_key = any($2)",
            &[&project_id, &code_keys],
        )
        .await?;
    Ok(())
}

/// The project's apps as the web provider shape reads them (`stripeAppsOf` filters by type).
pub async fn web_apps(client: &Client, project_id: &str) -> Result<Vec<AppCatalogRow>, QueryError> {
    crate::catalog_v2::apps(client, project_id).await
}
