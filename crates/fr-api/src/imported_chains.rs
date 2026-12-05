//! `adoptImportedChain` (`apps/server/src/services/imported-chains.ts`): store traffic attaches to
//! subscription chains a migration import keyed with incomplete store ids.
//!
//! An import can only key a chain with what the export had:
//! - Google: the order id, until the purchase token is found (`needs_token_refresh:<order>`);
//! - Apple without the in-app purchase key: the first transaction RevenueCat knew, which is not
//!   Apple's `original_transaction_id` when RevenueCat split the chain after a lapse. Those rows keep
//!   `original_transaction_id` null.
//!
//! When the store later proves the real key (a receipt post or a notification), the imported row
//! takes that key, so the purchase updates it: no second row, no false INITIAL_PURCHASE, no double
//! revenue. Idempotent; a no-op once keys are real. `owner_id` (the customer the purchase belongs
//! to, when known) also matches an unconfirmed Apple row of that customer for the same product that
//! started after the chain did: the later half of a chain the source split.
//!
//! On D1 each fold step is its own statement (no interactive transaction), in the TypeScript's
//! order; a step that fails leaves the next adoption to finish the fold.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use fr_db::models::QueryError;
use fr_db::{Executor, Param, Row};

/// `NEEDS_TOKEN`: the placeholder key of an imported Google subscription without a token.
pub(crate) const NEEDS_TOKEN: &str = "needs_token_refresh:";

/// `ChainIds`: what the store adapters know about a chain when it arrives.
#[derive(Debug, Default, Clone)]
pub(crate) struct ChainIds<'a> {
    pub store: &'a str,
    pub store_key: &'a str,
    pub store_transaction_id: Option<&'a str>,
    pub original_transaction_id: Option<&'a str>,
    /// Apple: other transaction ids of the chain the store proved. Google: other order ids.
    pub chain_transaction_ids: Vec<String>,
    pub product_identifier: Option<&'a str>,
    pub purchase_date: Option<DateTime<Utc>>,
    pub original_purchase_date: Option<DateTime<Utc>>,
    /// Google: the token this one replaced and the order ids Google reports for it.
    pub replaces_store_key: Option<&'a str>,
    pub replaced_order_ids: Vec<String>,
}

/// The `subscriptions` columns the fold reads.
#[derive(Debug, Clone)]
struct ChainRow {
    id: String,
    customer_id: String,
    purchase_date: DateTime<Utc>,
    original_purchase_date: DateTime<Utc>,
}

const COLUMNS: &str = "id, customer_id, purchase_date, original_purchase_date";

fn chain_row(row: &Row) -> ChainRow {
    ChainRow {
        id: row.get("id"),
        customer_id: row.get("customer_id"),
        purchase_date: row.get("purchase_date"),
        original_purchase_date: row.get("original_purchase_date"),
    }
}

/// `uniq`: the non-empty values, first occurrence first.
fn uniq<'a>(values: impl IntoIterator<Item = Option<&'a str>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values.into_iter().flatten() {
        if !value.is_empty() && !out.iter().any(|seen| seen == value) {
            out.push(value.to_owned());
        }
    }
    out
}

fn is_apple(store: &str) -> bool {
    store == "app_store" || store == "mac_app_store"
}

/// `$first, $first+1, …` for `count` values.
fn placeholders(first: usize, count: usize) -> String {
    (first..first + count)
        .map(|index| format!("${index}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `adoptImportedChain(db, projectId, p, ownerId)`.
pub(crate) async fn adopt_imported_chain(
    client: &fr_db::Client,
    project_id: &str,
    chain: &ChainIds<'_>,
    owner_id: Option<&str>,
) -> Result<(), QueryError> {
    if chain.store == "play_store" {
        let mut ids = vec![chain.store_transaction_id, chain.original_transaction_id];
        ids.extend(
            chain
                .chain_transaction_ids
                .iter()
                .map(|id| Some(id.as_str())),
        );
        adopt_google(client, project_id, chain.store_key, &uniq(ids)).await?;
        if let Some(replaced) = chain.replaces_store_key
            && !chain.replaced_order_ids.is_empty()
        {
            let ids = uniq(chain.replaced_order_ids.iter().map(|id| Some(id.as_str())));
            adopt_google(client, project_id, replaced, &ids).await?;
        }
    } else if is_apple(chain.store) {
        adopt_apple(client, project_id, chain, owner_id).await?;
    }
    Ok(())
}

async fn row_by_key(
    client: &fr_db::Client,
    project_id: &str,
    store: &str,
    key: &str,
) -> Result<Option<ChainRow>, QueryError> {
    Ok(client
        .query_opt(
            &format!(
                "select {COLUMNS} from subscriptions \
                 where project_id = $1 and store = $2 and store_key = $3 limit 1"
            ),
            &[&project_id, &store, &key],
        )
        .await?
        .as_ref()
        .map(chain_row))
}

/// `fold`: imported rows fold into the chain's real key. The newest becomes the chain (when it has
/// no row yet), the rest go; the chain keeps the earliest original purchase date.
async fn fold(
    client: &fr_db::Client,
    project_id: &str,
    store: &str,
    key: &str,
    candidates: Vec<ChainRow>,
    original_transaction_id: Option<&str>,
) -> Result<(), QueryError> {
    if candidates.is_empty() {
        return Ok(());
    }
    let mut target = row_by_key(client, project_id, store, key).await?;
    let mut sorted = candidates;
    // Newest period first (a stable sort, like `Array.prototype.sort`).
    sorted.sort_by_key(|row| std::cmp::Reverse(row.purchase_date));
    let earliest = sorted
        .iter()
        .map(|row| row.original_purchase_date)
        .chain(target.as_ref().map(|row| row.original_purchase_date))
        .min()
        .expect("at least one candidate");
    let take_key = async |row: &ChainRow| -> Result<(), QueryError> {
        match original_transaction_id {
            Some(original) => client
                .execute(
                    "update subscriptions set store_key = $2, original_purchase_date = $3, \
                     original_transaction_id = $4 where id = $1",
                    &[&row.id, &key, &earliest, &original],
                )
                .await
                .map(|_| ())
                .map_err(QueryError::from),
            None => client
                .execute(
                    "update subscriptions set store_key = $2, original_purchase_date = $3 \
                     where id = $1",
                    &[&row.id, &key, &earliest],
                )
                .await
                .map(|_| ())
                .map_err(QueryError::from),
        }
    };
    let delete = async |id: &str| -> Result<(), QueryError> {
        client
            .execute("delete from subscriptions where id = $1", &[&id])
            .await
            .map(|_| ())
            .map_err(QueryError::from)
    };
    for candidate in sorted {
        let Some(current) = target.clone() else {
            take_key(&candidate).await?;
            target = Some(candidate);
            continue;
        };
        // The row with the newer period carries the chain's state; the store's update that
        // follows overwrites it anyway.
        if candidate.purchase_date > current.purchase_date
            && candidate.customer_id == current.customer_id
        {
            delete(&current.id).await?;
            take_key(&candidate).await?;
            target = Some(candidate);
        } else {
            delete(&candidate.id).await?;
            client
                .execute(
                    "update subscriptions set original_purchase_date = $2 where id = $1",
                    &[&current.id, &earliest],
                )
                .await?;
        }
    }
    Ok(())
}

/// `adoptGoogle`: a `needs_token_refresh:` row whose order id (or its base) is one of the token's.
async fn adopt_google(
    client: &fr_db::Client,
    project_id: &str,
    token: &str,
    order_ids: &[String],
) -> Result<(), QueryError> {
    if order_ids.is_empty() || token.starts_with(NEEDS_TOKEN) {
        return Ok(());
    }
    if row_by_key(client, project_id, "play_store", token)
        .await?
        .is_some()
    {
        return Ok(());
    }
    let bases = uniq(
        order_ids
            .iter()
            .map(|id| Some(fr_stores::google::map::base_order_id(id))),
    );
    let keys: Vec<String> = bases
        .iter()
        .map(|base| format!("{NEEDS_TOKEN}{base}"))
        .collect();
    let like = format!("{NEEDS_TOKEN}%");
    let mut params: Vec<&dyn Param> = vec![&project_id, &like];
    let keys_at = params.len() + 1;
    params.extend(keys.iter().map(|key| key as &dyn Param));
    let orders_at = params.len() + 1;
    params.extend(order_ids.iter().map(|id| id as &dyn Param));
    let bases_at = params.len() + 1;
    params.extend(bases.iter().map(|base| base as &dyn Param));
    let sql = format!(
        "select {COLUMNS} from subscriptions where project_id = $1 and store = 'play_store' \
         and store_key like $2 and (store_key in ({}) or store_transaction_id in ({}) \
         or original_transaction_id in ({}))",
        placeholders(keys_at, keys.len()),
        placeholders(orders_at, order_ids.len()),
        placeholders(bases_at, bases.len()),
    );
    let candidates = client
        .query(&sql, &params)
        .await?
        .iter()
        .map(chain_row)
        .collect();
    fold(client, project_id, "play_store", token, candidates, None).await
}

/// `adoptApple`: unconfirmed rows (no `original_transaction_id`) of another key that the chain's
/// transaction ids, its imported transaction history or the split-chain rule name.
async fn adopt_apple(
    client: &fr_db::Client,
    project_id: &str,
    chain: &ChainIds<'_>,
    owner_id: Option<&str>,
) -> Result<(), QueryError> {
    let mut ids = vec![chain.store_transaction_id, chain.original_transaction_id];
    ids.extend(
        chain
            .chain_transaction_ids
            .iter()
            .map(|id| Some(id.as_str())),
    );
    let ids: Vec<String> = uniq(ids)
        .into_iter()
        .filter(|id| id != chain.store_key)
        .collect();
    let unconfirmed = "project_id = $1 and store = $2 and store_key <> $3 \
                       and original_transaction_id is null";
    let mut matches: BTreeMap<String, ChainRow> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut keep = |rows: Vec<ChainRow>| {
        for row in rows {
            if !matches.contains_key(&row.id) {
                order.push(row.id.clone());
                matches.insert(row.id.clone(), row);
            }
        }
    };
    if !ids.is_empty() {
        let mut params: Vec<&dyn Param> = vec![&project_id, &chain.store, &chain.store_key];
        let ids_at = params.len() + 1;
        params.extend(ids.iter().map(|id| id as &dyn Param));
        let list = placeholders(ids_at, ids.len());
        let sql = format!(
            "select {COLUMNS} from subscriptions where {unconfirmed} \
             and (store_key in ({list}) or store_transaction_id in ({list}))"
        );
        keep(
            client
                .query(&sql, &params)
                .await?
                .iter()
                .map(chain_row)
                .collect(),
        );
        // Imported transaction history: a chain whose earlier transactions were imported under
        // another key.
        let mut params: Vec<&dyn Param> = vec![&project_id, &chain.store];
        params.extend(ids.iter().map(|id| id as &dyn Param));
        let sql = format!(
            "select distinct customer_id, product_identifier from transactions \
             where project_id = $1 and store = $2 and store_transaction_id in ({})",
            placeholders(3, ids.len())
        );
        let owners: Vec<(String, String)> = client
            .query(&sql, &params)
            .await?
            .iter()
            .map(|row| (row.get("customer_id"), row.get("product_identifier")))
            .collect();
        for (customer_id, product) in owners {
            keep(
                client
                    .query(
                        &format!(
                            "select {COLUMNS} from subscriptions where {unconfirmed} \
                             and customer_id = $4 and product_identifier = $5"
                        ),
                        &[
                            &project_id,
                            &chain.store,
                            &chain.store_key,
                            &customer_id,
                            &product,
                        ],
                    )
                    .await?
                    .iter()
                    .map(chain_row)
                    .collect(),
            );
        }
    }
    if let (Some(owner), Some(product), Some(original), Some(purchased)) = (
        owner_id,
        chain.product_identifier,
        chain.original_purchase_date,
        chain.purchase_date,
    ) {
        // The later half of a split chain: same customer and product, started after Apple's
        // original purchase, not newer than this period.
        let rows: Vec<ChainRow> = client
            .query(
                &format!(
                    "select {COLUMNS} from subscriptions where {unconfirmed} \
                     and customer_id = $4 and product_identifier = $5"
                ),
                &[
                    &project_id,
                    &chain.store,
                    &chain.store_key,
                    &owner,
                    &product,
                ],
            )
            .await?
            .iter()
            .map(chain_row)
            .filter(|row| row.original_purchase_date >= original && row.purchase_date <= purchased)
            .collect();
        keep(rows);
    }
    let candidates: Vec<ChainRow> = order
        .iter()
        .filter_map(|id| matches.get(id).cloned())
        .collect();
    let original = chain.original_transaction_id.unwrap_or(chain.store_key);
    fold(
        client,
        project_id,
        chain.store,
        chain.store_key,
        candidates,
        Some(original),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniq_keeps_the_first_of_each_non_empty_value() {
        assert_eq!(
            uniq([Some("a"), None, Some(""), Some("b"), Some("a")]),
            ["a", "b"]
        );
        assert_eq!(placeholders(3, 2), "$3, $4");
    }
}
