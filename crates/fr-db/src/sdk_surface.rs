//! Queries behind the remaining SDK v1 surface: subscriber attributes, in-app currency
//! balances, support tickets, the `rcbilling` product list and the public asset/page lookups.
//!
//! Sources: `apps/server/src/repo/customers.ts` (`setAttributes`), `services/virtual-currencies.ts`
//! (`balancesOf`, `adjust`), `services/support.ts` (`createTicket`) and the read-only lookups of
//! `routes/assets.ts`, `routes/verified.ts` and `routes/share.ts`.
//!
//! `setAttributes` keeps the TypeScript's one-upsert-per-key rule: the newest `updated_at_ms`
//! wins, and `attribution_once` keeps a stored attribution value (the SDK's "once attribution is
//! set it cannot change") unless it is empty or identical.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::models::QueryError;

use crate::db::DbError;
use crate::db::Executor;
use crate::db::Statement;
use crate::db::Value as DbValue;
/// `ATTRIBUTION_KEYS` from `packages/core/src/attribution.ts`: write-once through the SDK.
pub const ATTRIBUTION_ATTRIBUTE_KEYS: [&str; 14] = [
    "$mediaSource",
    "$campaign",
    "$adGroup",
    "$ad",
    "$keyword",
    "$creative",
    "$appleAdsCampaignId",
    "$appleAdsAdGroupId",
    "$appleAdsKeywordId",
    "$appleAdsAdId",
    "$appleAdsOrgId",
    "$appleAdsCountryOrRegion",
    "$claimType",
    "$conversionType",
];

pub fn is_attribution_key(key: &str) -> bool {
    ATTRIBUTION_ATTRIBUTE_KEYS.contains(&key)
}

/// One attribute to write: the key, the stored value (`None` deletes it) and its timestamp.
pub type AttributeWrite = (String, Option<String>, i64);

/// `setAttributes`: upsert each key, newest timestamp wins.
pub async fn set_attributes(
    client: &Client,
    customer_id: &str,
    attributes: &[AttributeWrite],
    attribution_once: bool,
) -> Result<(), QueryError> {
    for (key, value, updated_at_ms) in attributes {
        // Write-once attribution: a stored value is kept unless it is empty or the same.
        let once = attribution_once && is_attribution_key(key);
        let sql = if once {
            "insert into customer_attributes (customer_id, key, value, updated_at_ms) \
             values ($1, $2, $3, $4) \
             on conflict (customer_id, key) do update \
             set value = excluded.value, updated_at_ms = excluded.updated_at_ms \
             where customer_attributes.updated_at_ms <= excluded.updated_at_ms \
               and (customer_attributes.value is null \
                    or customer_attributes.value = excluded.value)"
        } else {
            "insert into customer_attributes (customer_id, key, value, updated_at_ms) \
             values ($1, $2, $3, $4) \
             on conflict (customer_id, key) do update \
             set value = excluded.value, updated_at_ms = excluded.updated_at_ms \
             where customer_attributes.updated_at_ms <= excluded.updated_at_ms"
        };
        client
            .execute(sql, &[&customer_id, key, value, updated_at_ms])
            .await?;
    }
    Ok(())
}

/// One balance of [`currency_balances`], with the currency's catalog row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrencyBalanceRow {
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    pub balance: i64,
}

/// `balancesOf`: every active currency (plus any archived one the customer still holds), oldest
/// currency first, then by code, empty balances included or not.
pub async fn currency_balances(
    client: &Client,
    project_id: &str,
    customer_id: &str,
    include_empty: bool,
) -> Result<Vec<CurrencyBalanceRow>, QueryError> {
    let rows = client
        .query(
            "select c.code, c.name, c.description, coalesce(b.balance, 0)::bigint as balance \
             from virtual_currencies c \
             left join virtual_currency_balances b \
               on b.code = c.code and b.customer_id = $2 \
             where c.project_id = $1 \
               and (c.state = 'active' or coalesce(b.balance, 0) <> 0) \
             order by c.created_at asc, c.code asc",
            &[&project_id, &customer_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| CurrencyBalanceRow {
            code: row.get("code"),
            name: row.get("name"),
            description: row.get("description"),
            balance: row.get("balance"),
        })
        .filter(|balance| include_empty || balance.balance != 0)
        .collect())
}

/// Why a spend could not be applied (`apply` in `routes/sdk.ts`).
#[derive(Debug, thiserror::Error)]
pub enum SpendError {
    #[error(transparent)]
    Query(#[from] QueryError),
    #[error(transparent)]
    Database(#[from] DbError),
    #[error("no in-app currency with code {0}")]
    NoCurrency(String),
    #[error("balance {balance} is below the spend")]
    Insufficient { code: String, balance: i64 },
}

/// The ledger row one currency's spend writes: `amount` is negative, and the row exists only when the
/// stored balance can cover the spend. `on conflict do nothing` keeps a retry with the same
/// `Idempotency-Key` from writing a second row (the unique index is
/// `(project_id, customer_id, code, source_key)`), which is how the spend stays idempotent.
const SPEND_LEDGER_SQL: &str = "insert into virtual_currency_transactions \
     (id, project_id, customer_id, code, amount, source, source_key, reference, created_at) \
     select $1, $2, $3, $4, -$5, 'sdk', $6, $7, $8 \
     where exists (select 1 from virtual_currency_balances \
                   where customer_id = $3 and code = $4 and balance >= $5) \
     on conflict do nothing";

/// The decrement of one currency, only after the ledger row this call minted (`$1`) exists: an insert
/// skipped by `on conflict` (a retry) or by the balance check never costs the customer currency. The
/// guard below catches the balance going below zero under a concurrent spend, and the batch rolls
/// everything back, so the `balance >= $2` test the TypeScript had inside its transaction is still
/// enforced — without a row lock SQLite does not have.
const SPEND_DECREMENT_SQL: &str = "update virtual_currency_balances set balance = balance - $2 \
     where customer_id = $3 and code = $4 \
       and exists (select 1 from virtual_currency_transactions where id = $1)";

/// The spend's all-or-nothing guard, one row per currency, written only when that currency's spend
/// did not land: neither the ledger row this call minted (`$5`) nor an earlier one for the same
/// `source_key` (`$6`) exists, or the balance went negative. The row it would write has a `NULL`
/// primary key, which is a constraint violation on SQLite and D1 alike; the `batch` then rolls
/// every currency back. SQLite has no `RAISE`, so a plain statement that fails is the portable way to
/// abort a batch on a condition, and it also covers a spend the balance could not cover when the
/// batch started.
const SPEND_GUARD_SQL: &str = "insert into virtual_currency_transactions \
     (id, project_id, customer_id, code, amount, source, created_at) \
     select null, $1, $2, $3, 0, 'sdk', $4 \
     where not exists (select 1 from virtual_currency_transactions t \
                       where t.id = $5 \
                          or ($6 is not null and t.project_id = $1 and t.customer_id = $2 \
                              and t.code = $3 and t.source_key = $6)) \
        or exists (select 1 from virtual_currency_balances b \
                   where b.customer_id = $2 and b.code = $3 and b.balance < 0)";

/// A nullable text parameter.
fn spend_text(value: Option<&str>) -> DbValue {
    value.map_or(DbValue::Null, |value| DbValue::Text(value.to_owned()))
}

fn spend_owned_text(value: &str) -> DbValue {
    DbValue::Text(value.to_owned())
}

/// The SDK's spend: all currencies or none, never below zero, once per `Idempotency-Key`.
///
/// One [`Executor::batch`] is the atomic unit: D1 rejects an interactive transaction, and the guard
/// statement aborts the batch (rolling every currency back) when a spend cannot be covered.
pub async fn spend_currencies(
    client: &mut Client,
    project_id: &str,
    customer_id: &str,
    amounts: &[(String, i64)],
    source_key: Option<&str>,
    reference: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), SpendError> {
    let have = currency_balances(client, project_id, customer_id, true).await?;
    for (code, _) in amounts {
        if !have.iter().any(|balance| &balance.code == code) {
            return Err(SpendError::NoCurrency(code.clone()));
        }
    }
    let balances: std::collections::BTreeMap<&str, i64> = have
        .iter()
        .map(|balance| (balance.code.as_str(), balance.balance))
        .collect();
    let mut statements = Vec::with_capacity(amounts.len() * 3);
    for (code, amount) in amounts {
        // Ledger ids are made before the batch is built, so a retry can recognise its own rows.
        let id = crate::purchases::new_id(client, "vct_", 16).await?;
        statements.push(Statement::new(
            SPEND_LEDGER_SQL,
            vec![
                spend_owned_text(&id),
                spend_owned_text(project_id),
                spend_owned_text(customer_id),
                spend_owned_text(code),
                DbValue::Int(*amount),
                spend_text(source_key),
                spend_text(reference),
                DbValue::Timestamp(now),
            ],
        ));
        statements.push(Statement::new(
            SPEND_DECREMENT_SQL,
            vec![
                spend_owned_text(&id),
                DbValue::Int(*amount),
                spend_owned_text(customer_id),
                spend_owned_text(code),
            ],
        ));
        statements.push(Statement::new(
            SPEND_GUARD_SQL,
            vec![
                spend_owned_text(project_id),
                spend_owned_text(customer_id),
                spend_owned_text(code),
                DbValue::Timestamp(now),
                spend_owned_text(&id),
                spend_text(source_key),
            ],
        ));
    }
    match client.batch(&statements).await {
        Ok(_) => Ok(()),
        // The batch rolled back: report the currency the stored balance cannot cover, as the
        // TypeScript did when its guarded update matched no row.
        Err(error) => match amounts.iter().find(|(code, amount)| {
            balances
                .get(code.as_str())
                .is_some_and(|balance| balance < amount)
        }) {
            Some((code, _)) => Err(SpendError::Insufficient {
                code: code.clone(),
                balance: balances.get(code.as_str()).copied().unwrap_or(0),
            }),
            None => Err(SpendError::Database(error)),
        },
    }
}

/// The country the customer was last seen in (`findCustomer(...).lastSeenCountry`), by app user id.
pub async fn customer_country(
    client: &Client,
    project_id: &str,
    app_user_id: &str,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select c.last_seen_country from customer_aliases a \
             inner join customers c on c.id = a.customer_id \
             where a.project_id = $1 and a.app_user_id = $2 limit 1",
            &[&project_id, &app_user_id],
        )
        .await?;
    Ok(row.and_then(|row| row.get("last_seen_country")))
}

/// The app's name, for the `rcbilling` branding answer.
pub async fn app_name(client: &Client, app_id: &str) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt("select name from apps where id = $1 limit 1", &[&app_id])
        .await?;
    Ok(row.map(|row| row.get("name")))
}

/// One product the `rcbilling` products route lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BillingProductRow {
    pub id: String,
    pub store_identifier: String,
    pub product_type: String,
    pub duration: Option<String>,
    pub display_name: Option<String>,
    pub test_store_price_micros: Option<i64>,
    pub test_store_price_currency: Option<String>,
}

/// The app's products, oldest first, with the display name the SDK shows.
pub async fn billing_products(
    client: &Client,
    app_id: &str,
) -> Result<Vec<BillingProductRow>, QueryError> {
    let rows = client
        .query(
            "select id, store_identifier, type, duration, display_name, \
                    test_store_price_micros, test_store_price_currency \
             from products where app_id = $1 order by created_at, id",
            &[&app_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| BillingProductRow {
            id: row.get("id"),
            store_identifier: row.get("store_identifier"),
            product_type: row.get("type"),
            duration: row.get("duration"),
            display_name: row.get("display_name"),
            test_store_price_micros: row.get("test_store_price_micros"),
            test_store_price_currency: row.get("test_store_price_currency"),
        })
        .collect())
}

/// `createTicket`'s insert: the Customer Center ticket, before any email is attempted.
#[allow(clippy::too_many_arguments)]
pub async fn insert_support_ticket(
    client: &Client,
    id: &str,
    project_id: &str,
    app_id: Option<&str>,
    customer_id: Option<&str>,
    app_user_id: &str,
    customer_email: &str,
    description: &str,
    emailed_to: Option<&str>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into support_tickets (id, project_id, app_id, customer_id, app_user_id, \
             customer_email, description, emailed_to, created_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            &[
                &id,
                &project_id,
                &app_id,
                &customer_id,
                &app_user_id,
                &customer_email,
                &description,
                &emailed_to,
                &now,
            ],
        )
        .await?;
    Ok(())
}

/// A `verified_pages` row, as the public page reads it.
#[derive(Debug, Clone)]
pub struct VerifiedPageRow {
    pub project_id: String,
    pub slug: String,
    pub display_name: String,
    pub chart_type: String,
    pub metrics: Value,
    pub show_icon: bool,
    pub icon_asset_id: Option<String>,
    pub show_store_links: bool,
    pub app_store_url: Option<String>,
    pub play_store_url: Option<String>,
    pub status: String,
    pub updated_at: DateTime<Utc>,
}

/// `load` in `routes/verified.ts`: a slug, lowercased, published or not.
pub async fn verified_page(
    client: &Client,
    slug: &str,
) -> Result<Option<VerifiedPageRow>, QueryError> {
    let row = client
        .query_opt(
            "select project_id, slug, display_name, chart_type, metrics, show_icon, \
             icon_asset_id, show_store_links, app_store_url, play_store_url, status, updated_at \
             from verified_pages where slug = $1 limit 1",
            &[&slug.to_lowercase()],
        )
        .await?;
    Ok(row.map(|row| VerifiedPageRow {
        project_id: row.get("project_id"),
        slug: row.get("slug"),
        display_name: row.get("display_name"),
        chart_type: row.get("chart_type"),
        metrics: row
            .get::<_, Option<Value>>("metrics")
            .unwrap_or(Value::Null),
        show_icon: row.get("show_icon"),
        icon_asset_id: row.get("icon_asset_id"),
        show_store_links: row.get("show_store_links"),
        app_store_url: row.get("app_store_url"),
        play_store_url: row.get("play_store_url"),
        status: row.get("status"),
        updated_at: row.get("updated_at"),
    }))
}

/// One uploaded asset (`media_assets`), for `GET /assets/{project_id}/{object}`.
#[derive(Debug, Clone)]
pub struct MediaAssetRow {
    pub id: String,
    pub content_type: String,
    pub data_base64: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
}

pub async fn media_asset_by_object(
    client: &Client,
    project_id: &str,
    object_name: &str,
) -> Result<Option<MediaAssetRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, content_type, data_base64, width, height from media_assets \
             where project_id = $1 and object_name = $2 limit 1",
            &[&project_id, &object_name],
        )
        .await?;
    Ok(row.map(|row| MediaAssetRow {
        id: row.get("id"),
        content_type: row.get("content_type"),
        data_base64: row.get("data_base64"),
        width: row.get("width"),
        height: row.get("height"),
    }))
}

/// The project's image asset a verified page shows as its icon.
pub async fn image_asset(
    client: &Client,
    project_id: &str,
    asset_id: &str,
) -> Result<Option<MediaAssetRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, content_type, data_base64, width, height from media_assets \
             where project_id = $1 and id = $2 and kind = 'image' limit 1",
            &[&project_id, &asset_id],
        )
        .await?;
    Ok(row.map(|row| MediaAssetRow {
        id: row.get("id"),
        content_type: row.get("content_type"),
        data_base64: row.get("data_base64"),
        width: row.get("width"),
        height: row.get("height"),
    }))
}

/// `db.insert(configBlobs).values({ ref, data }).onConflictDoNothing()`: the blob the SDK can
/// download instead of taking it inline.
pub async fn save_config_blob(
    client: &Client,
    reference: &str,
    data: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into config_blobs (ref, data) values ($1, $2) on conflict do nothing",
            &[&reference, &data],
        )
        .await?;
    Ok(())
}

/// A remote-config blob by its content ref (`GET /blobs/{ref}`).
pub async fn config_blob(client: &Client, reference: &str) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select data from config_blobs where ref = $1 limit 1",
            &[&reference],
        )
        .await?;
    Ok(row.map(|row| row.get("data")))
}

/// A chart share by the SHA-256 of its token.
#[derive(Debug, Clone)]
pub struct ChartShareRow {
    pub id: String,
    pub snapshot: Value,
    pub image: Option<String>,
    pub revoked_at: Option<DateTime<Utc>>,
}

pub async fn chart_share_by_hash(
    client: &Client,
    token_hash: &str,
) -> Result<Option<ChartShareRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, snapshot, image, revoked_at from chart_shares \
             where token_hash = $1 limit 1",
            &[&token_hash],
        )
        .await?;
    Ok(row.map(|row| ChartShareRow {
        id: row.get("id"),
        snapshot: row.get("snapshot"),
        image: row.get("image"),
        revoked_at: row.get("revoked_at"),
    }))
}

/// Saves the PNG drawn for a chart link (`cards drawn before the PNG was kept`).
pub async fn save_chart_share_image(
    client: &Client,
    id: &str,
    image: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update chart_shares set image = $2 where id = $1",
            &[&id, &image],
        )
        .await?;
    Ok(())
}

/// A first-sale share card by id (the token is the id): its id and the card data.
pub async fn first_sale_card(
    client: &Client,
    id: &str,
) -> Result<Option<(String, Value)>, QueryError> {
    let row = client
        .query_opt(
            "select id, data from ai_share_cards \
             where id = $1 and kind = 'first_sale' limit 1",
            &[&id],
        )
        .await?;
    Ok(row.map(|row| (row.get("id"), row.get("data"))))
}
