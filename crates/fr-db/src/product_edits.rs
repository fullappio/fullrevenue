//! Rows behind the product editor and its CSV export (`prd/catalog/PRD.md` "Product editor").
//!
//! Sources, ported literally:
//! - `apps/server/src/services/product-editor.ts` (`listEdits`, `editRows`, `findEdit`, `createEdit`'s
//!   inserts, the commit lock, the rows' outcomes and `productCreated`);
//! - `apps/server/src/services/store-prices.ts` (`cachedListings`, the `store_listings` read);
//! - `packages/db/src/schema.ts` (`store_listings`, `store_listing_syncs`, `product_edits`,
//!   `product_edit_rows`).
//!
//! The CSV text and the JSON columns stay as they are stored; the route layer owns validation and
//! shape. Every query keeps the TypeScript's ordering: edits newest first (`created_at` then `id`),
//! rows by `idx`.

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::{Executor, Statement, Value as DbValue};
use crate::models::QueryError;

/// One `store_listings` row with its prices, as `cachedListings` reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct CachedListingRow {
    pub app_id: String,
    pub project_id: String,
    pub store_identifier: String,
    pub listing_type: String,
    pub display_name: Option<String>,
    pub duration: Option<String>,
    pub store_state: Option<String>,
    pub group_id: Option<String>,
    pub group_name: Option<String>,
    pub store_ref: Option<String>,
    pub base_territory: Option<String>,
    pub base_currency: Option<String>,
    pub base_price_micros: Option<i64>,
    pub prices: Value,
    pub editable: bool,
    pub note: Option<String>,
    pub refreshed_at: DateTime<Utc>,
}

fn cached_listing_from_row(row: &Row) -> CachedListingRow {
    CachedListingRow {
        app_id: row.get("app_id"),
        project_id: row.get("project_id"),
        store_identifier: row.get("store_identifier"),
        listing_type: row.get("type"),
        display_name: row.get("display_name"),
        duration: row.get("duration"),
        store_state: row.get("store_state"),
        group_id: row.get("group_id"),
        group_name: row.get("group_name"),
        store_ref: row.get("store_ref"),
        base_territory: row.get("base_territory"),
        base_currency: row.get("base_currency"),
        base_price_micros: row.get("base_price_micros"),
        prices: row.get("prices"),
        editable: row.get("editable"),
        note: row.get("note"),
        refreshed_at: row.get("refreshed_at"),
    }
}

const CACHED_LISTING_COLUMNS: &str = "app_id, project_id, store_identifier, type, display_name, \
    duration, store_state, group_id, group_name, store_ref, base_territory, base_currency, \
    base_price_micros, prices, editable, note, refreshed_at";

/// `cachedListings`: the cached store listings of a project (or one app), by app then identifier.
pub async fn cached_listings(
    client: &Client,
    project_id: &str,
    app_id: Option<&str>,
) -> Result<Vec<CachedListingRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {CACHED_LISTING_COLUMNS} from store_listings where project_id = $1 \
                 and ($2::text is null or app_id = $2) order by app_id, store_identifier"
            ),
            &[&project_id, &app_id],
        )
        .await?;
    Ok(rows.iter().map(cached_listing_from_row).collect())
}

/// One app of the project, with its sealed secrets (opened by the route layer only).
pub async fn app(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<crate::catalog_v2::AppCatalogRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, name, type, bundle_id, public_key, credentials, secrets, \
             secret_hints, created_at from apps where project_id = $1 and id = $2 limit 1",
            &[&project_id, &id],
        )
        .await?;
    Ok(row.map(|row| crate::catalog_v2::AppCatalogRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        name: row.get("name"),
        app_type: row.get("type"),
        bundle_id: row.get("bundle_id"),
        public_key: row.get("public_key"),
        credentials: row.get("credentials"),
        secrets: row.get("secrets"),
        secret_hints: row.get("secret_hints"),
        created_at: row.get("created_at"),
    }))
}

/// `catalogIds`: the catalog product of each app and store identifier (`app_id|store_identifier`).
pub async fn catalog_product_ids(
    client: &Client,
    project_id: &str,
    app_ids: &[String],
) -> Result<Vec<(String, String, String)>, QueryError> {
    if app_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select id, app_id, store_identifier from products \
             where project_id = $1 and app_id = any($2)",
            &[&project_id, &app_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| {
            (
                row.get("app_id"),
                row.get("store_identifier"),
                row.get("id"),
            )
        })
        .collect())
}

/// One `store_listing_syncs` row (`status`, `error`, `item_count`, `refreshed_at`).
#[derive(Debug, Clone, PartialEq)]
pub struct CachedSyncRow {
    pub app_id: String,
    pub status: String,
    pub error: Option<String>,
    pub item_count: i32,
    pub refreshed_at: DateTime<Utc>,
}

pub async fn cached_syncs(
    client: &Client,
    project_id: &str,
    app_id: Option<&str>,
) -> Result<Vec<CachedSyncRow>, QueryError> {
    let rows = client
        .query(
            "select app_id, status, error, item_count, refreshed_at from store_listing_syncs \
             where project_id = $1 and ($2::text is null or app_id = $2) order by app_id",
            &[&project_id, &app_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| CachedSyncRow {
            app_id: row.get("app_id"),
            status: row.get("status"),
            error: row.get("error"),
            item_count: row.get("item_count"),
            refreshed_at: row.get("refreshed_at"),
        })
        .collect())
}

/// One `product_edits` row.
#[derive(Debug, Clone, PartialEq)]
pub struct ProductEditRow {
    pub id: String,
    pub project_id: String,
    pub app_id: String,
    pub store: String,
    pub status: String,
    pub file_name: String,
    pub csv: String,
    pub errors: Value,
    pub warnings: Value,
    pub summary: Value,
    pub options: Value,
    pub created: Value,
    pub created_by: Option<String>,
    pub locked_until: Option<DateTime<Utc>>,
    pub committed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

const EDIT_COLUMNS: &str = "id, project_id, app_id, store, status, file_name, csv, errors, warnings, \
    summary, options, created, created_by, locked_until, committed_at, created_at, updated_at";

fn edit_from_row(row: &Row) -> ProductEditRow {
    ProductEditRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        app_id: row.get("app_id"),
        store: row.get("store"),
        status: row.get("status"),
        file_name: row.get("file_name"),
        csv: row.get("csv"),
        errors: row.get("errors"),
        warnings: row.get("warnings"),
        summary: row.get("summary"),
        options: row.get("options"),
        created: row.get("created"),
        created_by: row.get("created_by"),
        locked_until: row.get("locked_until"),
        committed_at: row.get("committed_at"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

/// `findEdit`: one edit of the project, or `None` (another project's id is a 404).
pub async fn product_edit(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<ProductEditRow>, QueryError> {
    let row = client
        .query_opt(
            &format!("select {EDIT_COLUMNS} from product_edits where project_id = $1 and id = $2"),
            &[&project_id, &id],
        )
        .await?;
    Ok(row.as_ref().map(edit_from_row))
}

/// `listEdits`: the project's (or one app's) files, newest first, at most 200, without the CSV text.
pub async fn product_edits(
    client: &Client,
    project_id: &str,
    app_id: Option<&str>,
) -> Result<Vec<ProductEditRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {EDIT_COLUMNS} from product_edits where project_id = $1 \
                 and ($2::text is null or app_id = $2) order by created_at desc, id desc limit 200"
            ),
            &[&project_id, &app_id],
        )
        .await?;
    Ok(rows.iter().map(edit_from_row).collect())
}

/// One `product_edit_rows` row.
#[derive(Debug, Clone, PartialEq)]
pub struct ProductEditLineRow {
    pub edit_id: String,
    pub idx: i32,
    pub kind: String,
    pub line: Option<i32>,
    pub store_identifier: String,
    pub territory: String,
    pub currency: String,
    pub old_micros: Option<i64>,
    pub new_micros: i64,
    pub product: Option<Value>,
    pub status: String,
    pub error: Option<String>,
    pub attempts: i32,
    pub updated_at: Option<DateTime<Utc>>,
}

const LINE_COLUMNS: &str = "edit_id, idx, kind, line, store_identifier, territory, currency, \
    old_micros, new_micros, product, status, error, attempts, updated_at";

fn line_from_row(row: &Row) -> ProductEditLineRow {
    ProductEditLineRow {
        edit_id: row.get("edit_id"),
        idx: row.get("idx"),
        kind: row.get("kind"),
        line: row.get("line"),
        store_identifier: row.get("store_identifier"),
        territory: row.get("territory"),
        currency: row.get("currency"),
        old_micros: row.get("old_micros"),
        new_micros: row.get("new_micros"),
        product: row.get("product"),
        status: row.get("status"),
        error: row.get("error"),
        attempts: row.get("attempts"),
        updated_at: row.get("updated_at"),
    }
}

/// `editRows`: every change of one file, in `idx` order.
pub async fn product_edit_rows(
    client: &Client,
    edit_id: &str,
) -> Result<Vec<ProductEditLineRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {LINE_COLUMNS} from product_edit_rows where edit_id = $1 order by idx"
            ),
            &[&edit_id],
        )
        .await?;
    Ok(rows.iter().map(line_from_row).collect())
}

/// The status counts of a set of edits (`product_edits` list's `results`).
pub async fn product_edit_status_counts(
    client: &Client,
    edit_ids: &[String],
) -> Result<Vec<(String, String, i64)>, QueryError> {
    if edit_ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select edit_id, status, count(*)::bigint as n from product_edit_rows \
             where edit_id = any($1) group by edit_id, status",
            &[&edit_ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("edit_id"), row.get("status"), row.get("n")))
        .collect())
}

/// The email of each of these users (the Files tab's `created_by_email`).
pub async fn user_emails(
    client: &Client,
    ids: &[String],
) -> Result<Vec<(String, String)>, QueryError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select id, email from users where id = any($1) order by id",
            &[&ids],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| (row.get("id"), row.get("email")))
        .collect())
}

/// One new `product_edits` row, as `createEdit` builds it.
#[derive(Debug, Clone, Copy)]
pub struct NewProductEdit<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub store: &'a str,
    pub status: &'a str,
    pub file_name: &'a str,
    pub csv: &'a str,
    pub errors: &'a Value,
    pub warnings: &'a Value,
    pub summary: &'a Value,
    pub options: &'a Value,
    pub created_by: Option<&'a str>,
    pub now: DateTime<Utc>,
}

/// One new `product_edit_rows` row.
#[derive(Debug, Clone, Copy)]
pub struct NewProductEditLine<'a> {
    pub idx: i32,
    pub kind: &'a str,
    pub line: Option<i32>,
    pub store_identifier: &'a str,
    pub territory: &'a str,
    pub currency: &'a str,
    pub old_micros: Option<i64>,
    pub new_micros: i64,
    pub product: Option<&'a Value>,
}

/// A nullable text parameter.
fn text(value: Option<&str>) -> DbValue {
    value.map_or(DbValue::Null, |value| DbValue::Text(value.to_owned()))
}

/// `createEdit`'s write: the edit and its rows land together, so a ready edit never misses rows.
///
/// One atomic `batch`: D1 has no interactive transactions, and a batch is atomic on both backends.
pub async fn insert_product_edit(
    client: &Client,
    edit: &NewProductEdit<'_>,
    lines: &[NewProductEditLine<'_>],
) -> Result<(), QueryError> {
    let mut statements = vec![Statement::new(
        "insert into product_edits (id, project_id, app_id, store, status, file_name, csv, errors, \
         warnings, summary, options, created_by, created_at, updated_at) \
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $13)",
        vec![
            DbValue::Text(edit.id.to_owned()),
            DbValue::Text(edit.project_id.to_owned()),
            DbValue::Text(edit.app_id.to_owned()),
            DbValue::Text(edit.store.to_owned()),
            DbValue::Text(edit.status.to_owned()),
            DbValue::Text(edit.file_name.to_owned()),
            DbValue::Text(edit.csv.to_owned()),
            DbValue::Json((*edit.errors).clone()),
            DbValue::Json((*edit.warnings).clone()),
            DbValue::Json((*edit.summary).clone()),
            DbValue::Json((*edit.options).clone()),
            text(edit.created_by),
            DbValue::Timestamp(edit.now),
        ],
    )];
    for line in lines {
        statements.push(Statement::new(
            "insert into product_edit_rows (edit_id, idx, kind, line, store_identifier, territory, \
             currency, old_micros, new_micros, product, status, attempts) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'pending', 0)",
            vec![
                DbValue::Text(edit.id.to_owned()),
                DbValue::Int(i64::from(line.idx)),
                DbValue::Text(line.kind.to_owned()),
                line.line
                    .map_or(DbValue::Null, |number| DbValue::Int(i64::from(number))),
                DbValue::Text(line.store_identifier.to_owned()),
                DbValue::Text(line.territory.to_owned()),
                DbValue::Text(line.currency.to_owned()),
                line.old_micros.map_or(DbValue::Null, DbValue::Int),
                DbValue::Int(line.new_micros),
                line.product
                    .map_or(DbValue::Null, |product| DbValue::Json((*product).clone())),
            ],
        ));
    }
    client.batch(&statements).await?;
    Ok(())
}

/// `POST …/product_edits/{id}`: the options change only while the edit is `ready` and unlocked.
/// `None` means another writer got there first (the route answers 409).
pub async fn update_product_edit_options(
    client: &Client,
    id: &str,
    options: &Value,
    now: DateTime<Utc>,
) -> Result<Option<ProductEditRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update product_edits set options = $2, updated_at = $3 \
                 where id = $1 and status = 'ready' \
                 and (locked_until is null or locked_until < $3) returning {EDIT_COLUMNS}"
            ),
            &[&id, &options, &now],
        )
        .await?;
    Ok(row.as_ref().map(edit_from_row))
}

/// `DELETE …/product_edits/{id}`: only a file that was not committed, and not under a commit.
pub async fn delete_product_edit(
    client: &Client,
    id: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let rows = client
        .execute(
            "delete from product_edits where id = $1 and status in ('ready', 'invalid') \
             and (locked_until is null or locked_until < $2)",
            &[&id, &now],
        )
        .await?;
    Ok(rows > 0)
}

/// `COMMITTABLE` (`product-editor.ts`).
pub const COMMITTABLE: [&str; 4] = ["ready", "committing", "partially_committed", "failed"];

/// Why the commit lock was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitLockError {
    /// Another file of the same app is committing (`param: "locked"`).
    AppLocked,
    /// This file is committing right now (`param: "locked"`).
    EditLocked,
    /// The status cannot be committed (`param: "status"`).
    NotCommittable,
}

/// Takes the per-app commit lock and marks the edit `committing`, in one guarded update: two files'
/// checks can never both pass (`commitEdit`).
///
/// The old version took an advisory lock and read the other files inside a transaction. D1 has no
/// interactive transaction, so the "another file of this app is committing" test moved into the
/// `where` clause: the update matches only when no other row of the app holds a live lock and this
/// row is still committable, and it returns the claimed row.
pub async fn lock_product_edit_commit(
    client: &Client,
    edit_id: &str,
    app_id: &str,
    lock_until: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<Result<ProductEditRow, CommitLockError>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update product_edits set locked_until = $2, status = 'committing', updated_at = $3 \
                 where id = $1 and status = any($4) \
                 and (locked_until is null or locked_until < $3) \
                 and not exists (select 1 from product_edits x where x.app_id = $5 and x.id <> $1 \
                                 and x.locked_until > $3) returning {EDIT_COLUMNS}"
            ),
            &[
                &edit_id,
                &lock_until,
                &now,
                &COMMITTABLE.to_vec(),
                &app_id,
            ],
        )
        .await?;
    match row.as_ref() {
        Some(row) => Ok(Ok(edit_from_row(row))),
        None => {
            // Why the claim failed, in the old check order: another file of this app first, then
            // this file's own lock or its status.
            let other = client
                .query_opt(
                    "select id from product_edits where app_id = $1 and id <> $2 \
                     and locked_until > $3 limit 1",
                    &[&app_id, &edit_id, &now],
                )
                .await?;
            Ok(Err(if other.is_some() {
                CommitLockError::AppLocked
            } else {
                CommitLockError::EditLocked
            }))
        }
    }
}

/// `retry`: every failed row goes back to `pending` before the store is written again.
pub async fn reset_failed_rows(
    client: &Client,
    edit_id: &str,
    now: DateTime<Utc>,
) -> Result<u64, QueryError> {
    Ok(client
        .execute(
            "update product_edit_rows set status = 'pending', error = null, updated_at = $2 \
             where edit_id = $1 and status = 'failed'",
            &[&edit_id, &now],
        )
        .await?)
}

/// One row's outcome, written after a store call (`finish`).
pub async fn set_product_edit_line_outcome(
    client: &Client,
    edit_id: &str,
    idx: i32,
    status: &str,
    error: Option<&str>,
    attempts: i32,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update product_edit_rows set status = $3, error = $4, attempts = $5, updated_at = $6 \
             where edit_id = $1 and idx = $2",
            &[&edit_id, &idx, &status, &error, &attempts, &now],
        )
        .await?;
    Ok(())
}

/// The end of a commit run: the edit's status, the products it created and its committed time.
pub async fn finish_product_edit_commit(
    client: &Client,
    id: &str,
    status: &str,
    created: &Value,
    committed_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update product_edits set status = $2, locked_until = null, created = $3, \
             committed_at = coalesce($4, committed_at), updated_at = $5 where id = $1",
            &[&id, &status, &created, &committed_at, &now],
        )
        .await?;
    Ok(())
}

/// Releases a lock without changing the edit's status (the store key could not be opened).
pub async fn release_product_edit_commit(
    client: &Client,
    id: &str,
    status: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update product_edits set status = $2, locked_until = null, updated_at = $3 where id = $1",
            &[&id, &status, &now],
        )
        .await?;
    Ok(())
}

/// `productCreated`: the store ids an edit created, so a retry never creates one twice.
pub async fn set_product_edit_created(
    client: &Client,
    id: &str,
    created: &Value,
) -> Result<(), QueryError> {
    client
        .execute(
            "update product_edits set created = $2 where id = $1",
            &[&id, &created],
        )
        .await?;
    Ok(())
}

/// Adds a product the edit created to the catalog, like an import (`productCreated`).
#[allow(clippy::too_many_arguments)]
pub async fn insert_catalog_product(
    client: &Client,
    id: &str,
    project_id: &str,
    app_id: &str,
    store_identifier: &str,
    product_type: &str,
    display_name: Option<&str>,
    duration: Option<&str>,
    created_at: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into products (id, project_id, app_id, store_identifier, type, display_name, \
             duration, created_at) values ($1, $2, $3, $4, $5, $6, $7, $8) on conflict do nothing",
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
    Ok(())
}

/// `auditActor`'s key branch: whether the key is an OAuth client (`name` starts with `OAuth: `).
pub async fn api_key_name(client: &Client, key_id: &str) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt("select name from api_keys where id = $1", &[&key_id])
        .await?;
    Ok(row.map(|row| row.get("name")))
}

/// `auditActor`'s user branch: the user of a live session (no `last_seen_at` bookkeeping; the
/// request's own authorization already did it).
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

/// `writeAudit`: one `audit_logs` row. The TypeScript logs a failure and keeps going; callers here
/// do the same (`if let Err(error) = … { eprintln!(…) }`).
pub struct NewAuditLog<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub action_type: &'a str,
    pub target_type: &'a str,
    pub target_identifier: &'a str,
    pub actor_type: &'a str,
    pub actor_identifier: &'a str,
    pub data: &'a Value,
    pub occurred_at: DateTime<Utc>,
}

pub async fn insert_audit_log(client: &Client, log: &NewAuditLog<'_>) -> Result<(), QueryError> {
    client
        .execute(
            "insert into audit_logs (id, project_id, action_type, target_type, target_identifier, \
             actor_type, actor_identifier, additional_data, occurred_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            &[
                &log.id,
                &log.project_id,
                &log.action_type,
                &log.target_type,
                &log.target_identifier,
                &log.actor_type,
                &log.actor_identifier,
                &log.data,
                &log.occurred_at,
            ],
        )
        .await?;
    Ok(())
}
