//! Paywall rows behind the dashboard's Paywalls pages and editor.
//!
//! Source: `apps/server/src/routes/v2/paywalls.ts` (`const rows = await db.select().from(schema.paywalls)
//! …`, `find`, the `insert`/`update`/`delete` calls, `offeringOf`, `packagesOf`, `packageFactsOf` and
//! the `paywall_versions` queries). Rows are the database shape: `fr-api`'s `paywalls` and
//! `paywalls_write` modules map them onto the v2 JSON (`shape`, `versionShape`, `versionOut`),
//! including the `draft`/`published` [`PaywallContent`] documents.
//!
//! The list loads the whole project collection and paginates in memory, exactly like the TypeScript
//! (`paginate` orders by `created_at`, then id), so no `limit`/`starting_after` reaches SQL here.
//!
//! Writes are read-modify-write like the TypeScript (it loads the row, then updates by id), so
//! [`save`] writes every content column from the caller's copy of the row: the revision guard in the
//! route is the concurrency control, not SQL.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

/// One row of `paywalls` (`PaywallContent` in `packages/db/src/schema.ts`).
#[derive(Debug, Clone, PartialEq)]
pub struct PaywallRow {
    pub id: String,
    pub project_id: String,
    pub name: Option<String>,
    pub offering_id: Option<String>,
    pub automatically_scale_font_size: bool,
    pub revision: i32,
    pub draft: Option<Value>,
    pub published: Option<Value>,
    /// The dashboard template form that produced the draft (`GET/PUT …/paywalls/:id/template`).
    pub template: Option<Value>,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

fn from_row(row: &Row) -> PaywallRow {
    PaywallRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        name: row.get("name"),
        offering_id: row.get("offering_id"),
        automatically_scale_font_size: row.get("automatically_scale_font_size"),
        revision: row.get("revision"),
        draft: row.get("draft"),
        published: row.get("published"),
        template: row.get("template"),
        published_at: row.get("published_at"),
        created_at: row.get("created_at"),
    }
}

const COLUMNS: &str = "id, project_id, name, offering_id, automatically_scale_font_size, revision, \
                       draft, published, template, published_at, created_at";

/// The project's paywalls, oldest first.
pub async fn list(client: &Client, project_id: &str) -> Result<Vec<PaywallRow>, QueryError> {
    let sql =
        format!("select {COLUMNS} from paywalls where project_id = $1 order by created_at, id");
    let rows = client.query(&sql, &[&project_id]).await?;
    Ok(rows.iter().map(from_row).collect())
}

/// One paywall of the project, or `None` when the id is missing or belongs to another project.
pub async fn find(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<PaywallRow>, QueryError> {
    let sql = format!("select {COLUMNS} from paywalls where project_id = $1 and id = $2 limit 1");
    let row = client.query_opt(&sql, &[&project_id, &id]).await?;
    Ok(row.as_ref().map(from_row))
}

/// The columns `POST /paywalls` inserts (`newContent` is built by the route).
pub struct NewPaywall<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub name: Option<&'a str>,
    pub offering_id: Option<&'a str>,
    pub automatically_scale_font_size: bool,
    pub revision: i32,
    pub draft: Option<&'a Value>,
    pub published: Option<&'a Value>,
    pub published_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

pub async fn insert(client: &Client, paywall: &NewPaywall<'_>) -> Result<PaywallRow, QueryError> {
    let sql = format!(
        "insert into paywalls (id, project_id, name, offering_id, automatically_scale_font_size, \
           revision, draft, published, published_at, created_at) \
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) returning {COLUMNS}"
    );
    let row = client
        .query_one(
            &sql,
            &[
                &paywall.id,
                &paywall.project_id,
                &paywall.name,
                &paywall.offering_id,
                &paywall.automatically_scale_font_size,
                &paywall.revision,
                &paywall.draft,
                &paywall.published,
                &paywall.published_at,
                &paywall.created_at,
            ],
        )
        .await?;
    Ok(from_row(&row))
}

/// Every column a route may change after reading the row, written together: the TypeScript's
/// `.set({ draft, revision, offeringId, name?, automaticallyScaleFontSize? })`, `publish`,
/// `unpublish`, the restore and the template save all end in one full write of the loaded row.
pub struct PaywallWrite<'a> {
    pub name: Option<&'a str>,
    pub offering_id: Option<&'a str>,
    pub automatically_scale_font_size: bool,
    pub revision: i32,
    pub draft: Option<&'a Value>,
    pub published: Option<&'a Value>,
    pub template: Option<&'a Value>,
    pub published_at: Option<DateTime<Utc>>,
}

pub async fn save(
    client: &Client,
    id: &str,
    paywall: &PaywallWrite<'_>,
) -> Result<Option<PaywallRow>, QueryError> {
    let sql = format!(
        "update paywalls set name = $2, offering_id = $3, automatically_scale_font_size = $4, \
           revision = $5, draft = $6, published = $7, template = $8, published_at = $9 \
         where id = $1 returning {COLUMNS}"
    );
    let row = client
        .query_opt(
            &sql,
            &[
                &id,
                &paywall.name,
                &paywall.offering_id,
                &paywall.automatically_scale_font_size,
                &paywall.revision,
                &paywall.draft,
                &paywall.published,
                &paywall.template,
                &paywall.published_at,
            ],
        )
        .await?;
    Ok(row.as_ref().map(from_row))
}

/// `DELETE …/paywalls/:paywall_id`: versions go with it (`paywall_versions` cascades).
pub async fn delete(client: &Client, id: &str) -> Result<bool, QueryError> {
    let deleted = client
        .execute("delete from paywalls where id = $1", &[&id])
        .await?;
    Ok(deleted > 0)
}

// ---- The offering a paywall belongs to -----------------------------------------------------

/// The offering lookup of `offeringOf`: the id and display name the route needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferingRefRow {
    pub id: String,
    pub lookup_key: String,
    pub display_name: String,
}

/// `offeringOf(projectId, ref)`: the project's offering, `None` when it does not exist here.
pub async fn offering(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<OfferingRefRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, lookup_key, display_name from offerings where project_id = $1 and id = $2 limit 1",
            &[&project_id, &id],
        )
        .await?;
    Ok(row.map(|row| OfferingRefRow {
        id: row.get("id"),
        lookup_key: row.get("lookup_key"),
        display_name: row.get("display_name"),
    }))
}

/// The paywall already attached to an offering (`paywalls_offering` is unique), if any.
pub async fn paywall_for_offering(
    client: &Client,
    offering_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select id from paywalls where offering_id = $1 limit 1",
            &[&offering_id],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

/// An offering of the project with this lookup key, if it exists (the duplicate action's check).
pub async fn offering_by_lookup_key(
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

/// The offering `POST …/actions/duplicate` creates (`isCurrent: false`, `metadata` null, `state`
/// defaults to `active`).
pub async fn insert_offering(
    client: &Client,
    id: &str,
    project_id: &str,
    lookup_key: &str,
    display_name: &str,
    created_at: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into offerings (id, project_id, lookup_key, display_name, is_current, \
               created_at) values ($1, $2, $3, $4, false, $5)",
            &[&id, &project_id, &lookup_key, &display_name, &created_at],
        )
        .await?;
    Ok(())
}

/// `packagesOf`: the offering's package lookup keys, in display order (ties by id).
pub async fn package_keys(client: &Client, offering_id: &str) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select lookup_key from packages where offering_id = $1 order by position, id",
            &[&offering_id],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("lookup_key")).collect())
}

/// `packagesOf`: the offering's packages in display order, with the display name the gallery
/// templates show.
pub async fn package_refs(
    client: &Client,
    offering_id: &str,
) -> Result<Vec<(String, String)>, QueryError> {
    let rows = client
        .query(
            "select lookup_key, display_name from packages where offering_id = $1 \
             order by position, id",
            &[&offering_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("lookup_key"), row.get("display_name")))
        .collect())
}

/// The first product of a package, as the AI designer reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct ProductFactRow {
    pub store_identifier: String,
    pub display_name: Option<String>,
    pub kind: String,
    pub duration: Option<String>,
    pub price_micros: Option<i64>,
    pub price_currency: Option<String>,
}

/// One package of `packageFactsOf`, in position order.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageFactRow {
    pub key: String,
    pub name: String,
    pub product: Option<ProductFactRow>,
}

/// `packageFactsOf(offering.id)`: the offering's packages by position, each with its first product.
pub async fn package_facts(
    client: &Client,
    offering_id: &str,
) -> Result<Vec<PackageFactRow>, QueryError> {
    let rows = client
        .query(
            "select k.id, k.lookup_key, k.display_name, \
                    (select pp.product_id from package_products pp where pp.package_id = k.id \
                     order by pp.rowid limit 1) as product_id \
             from packages k where k.offering_id = $1 order by k.position, k.id",
            &[&offering_id],
        )
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let product_id: Option<String> = row.get("product_id");
        let product = match product_id {
            None => None,
            Some(product_id) => client
                .query_opt(
                    "select store_identifier, display_name, type, duration, \
                            test_store_price_micros, test_store_price_currency \
                     from products where id = $1",
                    &[&product_id],
                )
                .await?
                .map(|p| ProductFactRow {
                    store_identifier: p.get("store_identifier"),
                    display_name: p.get("display_name"),
                    kind: p.get("type"),
                    duration: p.get("duration"),
                    price_micros: p.get("test_store_price_micros"),
                    price_currency: p.get("test_store_price_currency"),
                }),
        };
        out.push(PackageFactRow {
            key: row.get("lookup_key"),
            name: row.get("display_name"),
            product,
        });
    }
    Ok(out)
}

/// `packageFactsOf(offering.id).length`: whether the offering has any package at all.
pub async fn package_count(client: &Client, offering_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*)::bigint as n from packages where offering_id = $1",
            &[&offering_id],
        )
        .await?;
    Ok(row.get("n"))
}

// ---- Named snapshots (`paywall_versions`) ---------------------------------------------------

/// One row of `paywall_versions`.
#[derive(Debug, Clone, PartialEq)]
pub struct PaywallVersionRow {
    pub id: String,
    pub paywall_id: String,
    pub name: String,
    pub revision: i32,
    pub content: Value,
    pub created_at: DateTime<Utc>,
}

const VERSION_COLUMNS: &str = "id, paywall_id, name, revision, content, created_at";

fn version_from_row(row: &Row) -> PaywallVersionRow {
    PaywallVersionRow {
        id: row.get("id"),
        paywall_id: row.get("paywall_id"),
        name: row.get("name"),
        revision: row.get("revision"),
        content: row.get("content"),
        created_at: row.get("created_at"),
    }
}

pub async fn insert_version(
    client: &Client,
    id: &str,
    paywall_id: &str,
    name: &str,
    revision: i32,
    content: &Value,
    created_at: DateTime<Utc>,
) -> Result<PaywallVersionRow, QueryError> {
    let sql = format!(
        "insert into paywall_versions (id, paywall_id, name, revision, content, created_at) \
         values ($1, $2, $3, $4, $5, $6) returning {VERSION_COLUMNS}"
    );
    let row = client
        .query_one(
            &sql,
            &[&id, &paywall_id, &name, &revision, &content, &created_at],
        )
        .await?;
    Ok(version_from_row(&row))
}

/// The snapshots of one paywall, oldest first.
pub async fn list_versions(
    client: &Client,
    paywall_id: &str,
) -> Result<Vec<PaywallVersionRow>, QueryError> {
    let sql = format!(
        "select {VERSION_COLUMNS} from paywall_versions where paywall_id = $1 \
         order by created_at, id"
    );
    let rows = client.query(&sql, &[&paywall_id]).await?;
    Ok(rows.iter().map(version_from_row).collect())
}

/// One snapshot of the paywall, or `None` when the id is missing or belongs to another paywall.
pub async fn find_version(
    client: &Client,
    paywall_id: &str,
    id: &str,
) -> Result<Option<PaywallVersionRow>, QueryError> {
    let sql = format!(
        "select {VERSION_COLUMNS} from paywall_versions where paywall_id = $1 and id = $2 limit 1"
    );
    let row = client.query_opt(&sql, &[&paywall_id, &id]).await?;
    Ok(row.as_ref().map(version_from_row))
}
