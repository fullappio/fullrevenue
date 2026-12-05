//! The hosted checkout, its redemption link and the discount rules (port of
//! `apps/server/src/services/web/{checkout,catalog,discounts}.ts`'s database half).
//!
//! Rows are read with every column the TypeScript reads; the decisions (what to charge, which code
//! applies, what to email) stay in `fr-api`.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::catalog_v2::{PackageCatalogRow, ProductCatalogRow};
use crate::client::Client;
use crate::models::QueryError;
use crate::stripe::{WEB_CHECKOUT_COLUMNS, WebCheckoutRow, web_checkout_from_row};
use crate::web::{WebProductFullRow, WebProductJoinRow};

use crate::db::Executor;
use crate::db::Row;
/// One package with the web product it sells in one Stripe app (`webPackages`).
#[derive(Debug, Clone, PartialEq)]
pub struct WebPackageJoinRow {
    pub package: PackageCatalogRow,
    pub product: ProductCatalogRow,
    pub web: WebProductFullRow,
}

/// A `web_checkouts` insert: every column the TypeScript writes when it starts a checkout.
#[derive(Debug, Clone)]
pub struct NewWebCheckout<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub app_id: &'a str,
    pub source_type: &'a str,
    pub source_id: Option<&'a str>,
    pub offering_id: &'a str,
    pub package_id: &'a str,
    pub product_id: &'a str,
    pub app_user_id: &'a str,
    pub anonymous: bool,
    pub email: Option<&'a str>,
    pub discount_id: Option<&'a str>,
    pub discount_code: Option<&'a str>,
    pub funnel_session_id: Option<&'a str>,
    pub attributes: &'a Value,
    pub created_at: DateTime<Utc>,
}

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

/// `webPackages`: the packages of an offering that hold a web product of this app, in package order.
/// Where the TypeScript takes the first joined row per package, this orders the join deterministically
/// and keeps the first.
pub async fn web_packages(
    client: &Client,
    project_id: &str,
    app_id: &str,
    offering_id: &str,
) -> Result<Vec<WebPackageJoinRow>, QueryError> {
    let rows = client
        .query(
            "select pk.id as package__id, pk.offering_id as package__offering_id, \
                    pk.lookup_key as package__lookup_key, pk.display_name as package__display_name, \
                    pk.position as package__position, pk.created_at as package__created_at, \
                    p.id as product__id, p.project_id as product__project_id, \
                    p.app_id as product__app_id, p.store_identifier as product__store_identifier, \
                    p.type as product__type, p.display_name as product__display_name, \
                    p.duration as product__duration, \
                    p.test_store_price_micros as product__test_store_price_micros, \
                    p.test_store_price_currency as product__test_store_price_currency, \
                    p.state as product__state, p.created_at as product__created_at, \
                    w.product_id, w.project_id, w.app_id, w.stripe_product_id, w.stripe_price_id, \
                    w.amount_minor, w.currency, w.interval, w.interval_count, w.trial_days, \
                    w.created_at \
             from packages pk \
             join package_products pp on pp.package_id = pk.id \
             join products p on p.id = pp.product_id and p.app_id = $2 and p.project_id = $1 \
             join web_products w on w.product_id = p.id \
             where pk.offering_id = $3 \
             order by pk.position, pk.created_at, pk.id, p.created_at, p.id",
            &[&project_id, &app_id, &offering_id],
        )
        .await?;
    let mut out: Vec<WebPackageJoinRow> = Vec::new();
    for row in &rows {
        let package_id: String = row.get("package__id");
        if out.iter().any(|entry| entry.package.id == package_id) {
            continue;
        }
        out.push(WebPackageJoinRow {
            package: PackageCatalogRow {
                id: package_id,
                offering_id: row.get("package__offering_id"),
                lookup_key: row.get("package__lookup_key"),
                display_name: row.get("package__display_name"),
                position: row.get("package__position"),
                created_at: row.get("package__created_at"),
            },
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
        });
    }
    Ok(out)
}

/// `offeringByKey`: an offering by lookup key or id, else the project's current one.
pub async fn offering_by_key(
    client: &Client,
    project_id: &str,
    key: Option<&str>,
) -> Result<Option<crate::catalog_v2::OfferingCatalogRow>, QueryError> {
    let offerings = crate::catalog_v2::offerings(client, project_id).await?;
    Ok(match key.filter(|key| !key.is_empty()) {
        Some(key) => offerings
            .into_iter()
            .find(|offering| offering.lookup_key == key || offering.id == key),
        None => offerings
            .iter()
            .find(|offering| offering.is_current)
            .cloned()
            .or_else(|| offerings.into_iter().next()),
    })
}

/// The `web_products` join row of one product.
pub async fn web_product_of(
    client: &Client,
    project_id: &str,
    product_id: &str,
) -> Result<Option<WebProductJoinRow>, QueryError> {
    let rows = crate::web::web_products(client, project_id, None).await?;
    Ok(rows.into_iter().find(|row| row.product.id == product_id))
}

/// Inserts one checkout. A repeated request never collides on the id (`wco_` + random), so no
/// conflict rule is needed.
pub async fn insert_web_checkout(
    client: &Client,
    checkout: &NewWebCheckout<'_>,
) -> Result<WebCheckoutRow, QueryError> {
    insert_in(client, checkout).await
}

async fn insert_in(
    client: &Client,
    checkout: &NewWebCheckout<'_>,
) -> Result<WebCheckoutRow, QueryError> {
    let row = client
        .query_one(
            &format!(
                "insert into web_checkouts (id, project_id, app_id, source_type, source_id, \
                 offering_id, package_id, product_id, app_user_id, anonymous, email, discount_id, \
                 discount_code, funnel_session_id, attributes, created_at, status) \
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, \
                 'created') returning {WEB_CHECKOUT_COLUMNS}"
            ),
            &[
                &checkout.id,
                &checkout.project_id,
                &checkout.app_id,
                &checkout.source_type,
                &checkout.source_id,
                &checkout.offering_id,
                &checkout.package_id,
                &checkout.product_id,
                &checkout.app_user_id,
                &checkout.anonymous,
                &checkout.email,
                &checkout.discount_id,
                &checkout.discount_code,
                &checkout.funnel_session_id,
                &checkout.attributes,
                &checkout.created_at,
            ],
        )
        .await?;
    Ok(web_checkout_from_row(&row))
}

/// `pendingUses`: checkouts with the discount that may still be paid, each holding one use.
pub async fn pending_uses(
    client: &Client,
    discount_id: &str,
    held_since: DateTime<Utc>,
) -> Result<i64, QueryError> {
    pending_in(client, discount_id, held_since).await
}

async fn pending_in(
    client: &Client,
    discount_id: &str,
    held_since: DateTime<Utc>,
) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*)::bigint as n from web_checkouts \
             where discount_id = $1 and status = 'created' and created_at > $2",
            &[&discount_id, &held_since],
        )
        .await?;
    Ok(row.get("n"))
}

/// A checkout with a capped discount holds one use: the redemption count, the held checkouts and the
/// insert are **one statement**, so checkouts started at the same moment cannot all take the last
/// use (no interactive transaction, no `for update`; D1 only accepts `batch` or a single statement).
pub async fn insert_web_checkout_capped(
    client: &mut Client,
    checkout: &NewWebCheckout<'_>,
    discount_id: &str,
    max_redemptions: i64,
    held_since: DateTime<Utc>,
) -> Result<Option<WebCheckoutRow>, QueryError> {
    let inserted = client
        .query_opt(
            &format!(
                // `$17` is the held-since cut-off, `$18` the cap and `$19` the discount under the cap.
                "insert into web_checkouts (id, project_id, app_id, source_type, source_id, \
                 offering_id, package_id, product_id, app_user_id, anonymous, email, discount_id, \
                 discount_code, funnel_session_id, attributes, created_at, status) \
                 select $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, \
                 'created' \
                 where coalesce((select times_redeemed from discounts where id = $19), 0) \
                   + (select count(*) from web_checkouts where discount_id = $19 \
                      and status = 'created' and created_at > $17) < $18 \
                 returning {WEB_CHECKOUT_COLUMNS}"
            ),
            &[
                &checkout.id,
                &checkout.project_id,
                &checkout.app_id,
                &checkout.source_type,
                &checkout.source_id,
                &checkout.offering_id,
                &checkout.package_id,
                &checkout.product_id,
                &checkout.app_user_id,
                &checkout.anonymous,
                &checkout.email,
                &checkout.discount_id,
                &checkout.discount_code,
                &checkout.funnel_session_id,
                &checkout.attributes,
                &checkout.created_at,
                &held_since,
                &max_redemptions,
                &discount_id,
            ],
        )
        .await?;
    Ok(inserted.as_ref().map(web_checkout_from_row))
}

/// `status = 'failed'` after Stripe refused or could not be reached.
pub async fn fail_web_checkout(client: &Client, id: &str) -> Result<(), QueryError> {
    client
        .execute(
            "update web_checkouts set status = 'failed' where id = $1",
            &[&id],
        )
        .await?;
    Ok(())
}

/// Saves the Stripe session id and its livemode.
pub async fn attach_web_checkout_session(
    client: &Client,
    id: &str,
    session_id: &str,
    is_sandbox: bool,
) -> Result<Option<WebCheckoutRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update web_checkouts set stripe_session_id = $2, is_sandbox = $3 where id = $1 \
                 returning {WEB_CHECKOUT_COLUMNS}"
            ),
            &[&id, &session_id, &is_sandbox],
        )
        .await?;
    Ok(row.as_ref().map(web_checkout_from_row))
}

/// The row of one project whose current or replaced token hash is this one.
pub async fn web_checkout_by_token_hash(
    client: &Client,
    project_id: &str,
    hash: &str,
) -> Result<Option<WebCheckoutRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "select {WEB_CHECKOUT_COLUMNS} from web_checkouts \
                 where project_id = $1 and redemption_token_hash = $2 limit 1"
            ),
            &[&project_id, &hash],
        )
        .await?;
    Ok(row.as_ref().map(web_checkout_from_row))
}

/// The "one of the replaced hashes" test.
///
/// The TypeScript's Postgres uses JSONB containment (`previous_token_hashes @> $n::jsonb`); SQLite
/// stores the array as JSON text and has no `@>`, so the membership test walks it with `json_each`.
/// The parameter is the one-element array of the hash, as in the TypeScript.
fn previous_token_contains(number: u8) -> String {
    format!(
        "exists (select 1 from json_each(previous_token_hashes) as token \
             where token.value = (select value from json_each(${number}) limit 1))"
    )
}

/// A link a newer token replaced: still known, so it answers "expired", never "invalid".
pub async fn web_checkout_by_previous_token_hash(
    client: &Client,
    project_id: &str,
    hash: &str,
) -> Result<Option<WebCheckoutRow>, QueryError> {
    let sql = format!(
        "select {WEB_CHECKOUT_COLUMNS} from web_checkouts \
         where project_id = $1 and {} limit 1",
        previous_token_contains(2)
    );
    let row = client
        .query_opt(
            &sql,
            &[
                &project_id,
                &Value::Array(vec![Value::String(hash.to_owned())]),
            ],
        )
        .await?;
    Ok(row.as_ref().map(web_checkout_from_row))
}

/// One token by hash, without a project scope (`GET /pay/r/{token}`).
pub async fn web_checkout_by_any_token_hash(
    client: &Client,
    hash: &str,
) -> Result<Option<WebCheckoutRow>, QueryError> {
    let sql = format!(
        "select {WEB_CHECKOUT_COLUMNS} from web_checkouts \
         where redemption_token_hash = $1 or {} limit 1",
        previous_token_contains(2)
    );
    let row = client
        .query_opt(
            &sql,
            &[&hash, &Value::Array(vec![Value::String(hash.to_owned())])],
        )
        .await?;
    Ok(row.as_ref().map(web_checkout_from_row))
}

/// Writes the next generation of the redemption token, only over the generation the caller read.
/// `None` means another call wrote first.
#[allow(clippy::too_many_arguments)]
pub async fn issue_redemption_token(
    client: &Client,
    id: &str,
    expected_generation: i32,
    seed: &str,
    generation: i32,
    token_hash: &str,
    expires_at: DateTime<Utc>,
    previous_hashes: &Value,
) -> Result<Option<WebCheckoutRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update web_checkouts set redemption_seed = $3, redemption_generation = $4, \
                 redemption_token_hash = $5, redemption_expires_at = $6, previous_token_hashes = $7 \
                 where id = $1 and redemption_generation = $2 returning {WEB_CHECKOUT_COLUMNS}"
            ),
            &[
                &id,
                &expected_generation,
                &seed,
                &generation,
                &token_hash,
                &expires_at,
                previous_hashes,
            ],
        )
        .await?;
    Ok(row.as_ref().map(web_checkout_from_row))
}

/// `redemption_sent_at = now`, after the mailer accepted the message.
pub async fn mark_redemption_sent(
    client: &Client,
    id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update web_checkouts set redemption_sent_at = $2 where id = $1",
            &[&id, &now],
        )
        .await?;
    Ok(())
}

/// Claims the purchase before anything moves: of two redeems at once, exactly one wins.
pub async fn claim_redemption(
    client: &Client,
    id: &str,
    app_user_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<WebCheckoutRow>, QueryError> {
    let row = client
        .query_opt(
            &format!(
                "update web_checkouts set redeemed_at = $2, redeemed_app_user_id = $3 \
                 where id = $1 and redeemed_at is null returning {WEB_CHECKOUT_COLUMNS}"
            ),
            &[&id, &now, &app_user_id],
        )
        .await?;
    Ok(row.as_ref().map(web_checkout_from_row))
}

/// Frees a claim whose move failed, so the buyer can try again.
pub async fn clear_redemption_claim(
    client: &Client,
    id: &str,
    app_user_id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update web_checkouts set redeemed_at = null, redeemed_app_user_id = null, \
             redeemed_customer_id = null \
             where id = $1 and redeemed_app_user_id = $2 and redeemed_customer_id is null",
            &[&id, &app_user_id],
        )
        .await?;
    Ok(())
}

/// The customer the purchase went to.
pub async fn set_redeemed_customer(
    client: &Client,
    id: &str,
    customer_id: &str,
) -> Result<(), QueryError> {
    client
        .execute(
            "update web_checkouts set redeemed_customer_id = $2 where id = $1",
            &[&id, &customer_id],
        )
        .await?;
    Ok(())
}

/// One discount code by its upper-cased key.
pub async fn discount_code_by_key(
    client: &Client,
    project_id: &str,
    code_key: &str,
) -> Result<Option<crate::web::DiscountCodeRow>, QueryError> {
    crate::web::discount_code(client, project_id, code_key).await
}

/// One discount of a project by id.
pub async fn discount_by_id(
    client: &Client,
    project_id: &str,
    id: &str,
) -> Result<Option<crate::web::DiscountRow>, QueryError> {
    crate::web::discount(client, project_id, id).await
}

/// How many subscriptions and non-subscriptions the customer has (`never_purchased`).
pub async fn customer_purchase_counts(
    client: &Client,
    customer_id: &str,
) -> Result<(i64, i64), QueryError> {
    let row = client
        .query_one(
            "select (select count(*) from subscriptions where customer_id = $1) as subs, \
                    (select count(*) from non_subscriptions where customer_id = $1) as nonsubs",
            &[&customer_id],
        )
        .await?;
    Ok((row.get("subs"), row.get("nonsubs")))
}

/// The product identifiers of the customer's subscriptions (`never_subscribed`, `no_active_...`).
pub async fn customer_subscription_products(
    client: &Client,
    customer_id: &str,
) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select product_identifier from subscriptions where customer_id = $1",
            &[&customer_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| row.get("product_identifier"))
        .collect())
}
