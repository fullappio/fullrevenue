//! Reads behind the v2 customer pages: the customer list and search, one customer with its
//! subscriptions, purchases and events, the dashboard summary, in-app currency balances,
//! attribution, and the Customers lists (built-in lists, search, sort, keyset pages, summary cards).
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/customers.ts` (list/search, detail, subscriptions, purchases, events);
//! - `apps/server/src/routes/v2/virtual-currencies.ts` and `services/virtual-currencies.ts`
//!   (`balancesOf`);
//! - `apps/server/src/repo/attribution.ts` (`attributionShape` reads this row);
//! - `apps/server/src/services/customer-scan.ts` (`filterSql`, `sortSql`, `orderedPage`,
//!   `idPage`, `displayIdSql`, `leadSql`, `rowsByIds`), `services/customer-lists.ts` (`listPage`,
//!   `matchingRows`, `rowOf`, `summaryOf`, `exportPages`), `services/customer-context.ts`
//!   (`loadCustomerData`, `buildContext`, `contextsFor`, `subActive`, `projectCatalog`) and
//!   `services/customer-counts.ts` (`countAll`, the inline branch of `exactCount`);
//! - `apps/server/src/repo/access.ts` (`accessOf`, `projectAccess`, `accessFor`).
//!
//! The row shapes are the database shape; `fr-api` maps them onto the TypeScript serializers.
//! Every function takes a [`Client`], so one client serves the whole request (on Workers it is the
//! D1 binding).
//!
//! Two things are deliberately not here, and are recorded as gaps in the block report: the
//! background count job for projects over 5,000 customers (`services/customer-counts.ts`'s
//! `runCountJobs`; this server always counts in the request) and the TypeScript `Date.parse` forms
//! the audience conditions' `toMs` does not read (in [`crate::audiences`]).
//!
//! The audience context ([`ScanContext`]) and the rules that read it ([`crate::audiences`], from
//! `services/targeting.ts`) live here so a list with conditions scans the project in bounded pages
//! of 1,000 customers, exactly like `services/customer-scan.ts` and `services/customer-lists.ts`.
//! [`sdk_context`] builds the same context for one SDK request (the targeting rules' input), with
//! the request's headers ([`ContextHeaders`]) winning over the stored customer where the TypeScript
//! `buildContext` lets them.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::db::Row;
use chrono::{DateTime, Utc};
use fr_core::entitlements::{compute_entitlements, is_active};
use fr_core::types::{Access, AttributeValue, CustomerState};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::{
    NON_SUBSCRIPTION_COLUMNS, NonSubscriptionRow, QueryError, SUBSCRIPTION_COLUMNS,
    SubscriptionRow, non_subscription_from_row, subscription_from_row,
};

/// `$RCAnonymousID:`: the prefix the SDKs give an app user id before logIn.
const ANON: &str = "$RCAnonymousID:";

/// `Math.round(n * 100) / 100`, with JavaScript's rounding (half up, not half away from zero).
fn round2(n: f64) -> f64 {
    let x = n * 100.0;
    if !x.is_finite() {
        return x;
    }
    let floor = x.floor();
    let rounded = if x - floor >= 0.5 { floor + 1.0 } else { floor };
    rounded / 100.0
}

// ---- Customer rows --------------------------------------------------------------------------

/// One `customers` row with the members the customer shapes read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerFullRow {
    pub id: String,
    pub project_id: String,
    pub original_app_user_id: String,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub last_seen_app_version: Option<String>,
    pub last_seen_country: Option<String>,
    pub last_seen_platform: Option<String>,
    /// SDK headers of the last request: read by the audience conditions (`sdkVersion`, …).
    pub last_seen_sdk_version: Option<String>,
    pub last_seen_sdk_flavor: Option<String>,
    pub last_seen_platform_version: Option<String>,
    pub offering_override_id: Option<String>,
}

const CUSTOMER_FULL_COLUMNS: &str = "c.id, c.project_id, c.original_app_user_id, c.first_seen, \
                                      c.last_seen, c.last_seen_app_version, c.last_seen_country, \
                                      c.last_seen_platform, c.last_seen_sdk_version, \
                                      c.last_seen_sdk_flavor, c.last_seen_platform_version, \
                                      c.offering_override_id";

fn customer_full_from_row(row: &Row) -> CustomerFullRow {
    CustomerFullRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        original_app_user_id: row.get("original_app_user_id"),
        first_seen: row.get("first_seen"),
        last_seen: row.get("last_seen"),
        last_seen_app_version: row.get("last_seen_app_version"),
        last_seen_country: row.get("last_seen_country"),
        last_seen_platform: row.get("last_seen_platform"),
        last_seen_sdk_version: row.get("last_seen_sdk_version"),
        last_seen_sdk_flavor: row.get("last_seen_sdk_flavor"),
        last_seen_platform_version: row.get("last_seen_platform_version"),
        offering_override_id: row.get("offering_override_id"),
    }
}

/// `findCustomer` (`apps/server/src/repo/customers.ts`): the customer an app user id names, through
/// `customer_aliases` only (the original id is written there when the customer is created).
pub async fn find_customer(
    client: &Client,
    project_id: &str,
    app_user_id: &str,
) -> Result<Option<CustomerFullRow>, QueryError> {
    let sql = format!(
        "select {CUSTOMER_FULL_COLUMNS} from customer_aliases a \
         join customers c on c.id = a.customer_id \
         where a.project_id = $1 and a.app_user_id = $2 limit 1"
    );
    let row = client.query_opt(&sql, &[&project_id, &app_user_id]).await?;
    Ok(row.as_ref().map(customer_full_from_row))
}

/// The customer with this internal id (`orderedPage` hydrates the page by id).
pub async fn customer_by_id(
    client: &Client,
    project_id: &str,
    customer_id: &str,
) -> Result<Option<CustomerFullRow>, QueryError> {
    let sql = format!(
        "select {CUSTOMER_FULL_COLUMNS} from customers c where c.project_id = $1 and c.id = $2 limit 1"
    );
    let row = client.query_opt(&sql, &[&project_id, &customer_id]).await?;
    Ok(row.as_ref().map(customer_full_from_row))
}

/// The customers with these ids, in the order given (the list page's order).
pub async fn customers_by_ids(
    client: &Client,
    ids: &[String],
) -> Result<Vec<CustomerFullRow>, QueryError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!("select {CUSTOMER_FULL_COLUMNS} from customers c where c.id = any($1)");
    let rows = client.query(&sql, &[&ids]).await?;
    let by_id: HashMap<String, CustomerFullRow> = rows
        .iter()
        .map(|row| {
            let customer = customer_full_from_row(row);
            (customer.id.clone(), customer)
        })
        .collect();
    Ok(ids.iter().filter_map(|id| by_id.get(id).cloned()).collect())
}

/// `GET /v2/projects/{id}/customers`: newest first, keyset-paginated on `(first_seen, id)`, with
/// RevenueCat's exact search (an app user id, a `$email` attribute, a store transaction / purchase
/// id, or a subscription's store key).
///
/// `limit` is `limit + 1` from the caller: one extra row says whether another page follows.
pub async fn list_customers(
    client: &Client,
    project_id: &str,
    search: Option<&str>,
    after: Option<&CustomerFullRow>,
    limit: i64,
) -> Result<Vec<CustomerFullRow>, QueryError> {
    let search_ids = match search {
        Some(term) => {
            let ids = search_customer_ids(client, project_id, term).await?;
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            Some(ids)
        }
        None => None,
    };
    // The TypeScript compares `(first_seen, id)` on the internal customer id, not the app user id.
    let (after_seen, after_id) = match after {
        Some(customer) => (Some(customer.first_seen), Some(customer.id.clone())),
        None => (None, None),
    };
    let sql = format!(
        "select {CUSTOMER_FULL_COLUMNS} from customers c \
         where c.project_id = $1 \
           and ($2::text is null or c.id = any($3)) \
           and ($4::timestamptz is null or (c.first_seen, c.id) < ($4::timestamptz, $5::text)) \
         order by c.first_seen desc, c.id desc limit $6"
    );
    let rows = client
        .query(
            &sql,
            &[
                &project_id,
                &search,
                &search_ids,
                &after_seen,
                &after_id,
                &limit,
            ],
        )
        .await?;
    Ok(rows.iter().map(customer_full_from_row).collect())
}

/// The customer ids RevenueCat's exact search matches: one app user id, one `$email` value
/// (case-insensitive), or one store transaction / purchase id. A `union` gives the `Set` dedupe.
async fn search_customer_ids(
    client: &Client,
    project_id: &str,
    search: &str,
) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select customer_id from customer_aliases \
             where project_id = $1 and app_user_id = $2 \
             union \
             select a.customer_id from customer_attributes a \
               join customers c on c.id = a.customer_id \
               where c.project_id = $1 and a.key = '$email' and lower(a.value) = lower($2) \
             union \
             select customer_id from subscriptions \
               where project_id = $1 and (store_transaction_id = $2 or original_transaction_id = $2 \
                                          or store_key = $2) \
             union \
             select customer_id from non_subscriptions \
               where project_id = $1 and store_transaction_id = $2",
            &[&project_id, &search],
        )
        .await?;
    Ok(rows.iter().map(|row| row.get("customer_id")).collect())
}

// ---- One customer's purchases and events ----------------------------------------------------

/// A customer's subscription chains, optionally one environment only. Order unspecified by the
/// TypeScript; callers sort (`subscriptions` paginates on `(original_purchase_date, id)`).
pub async fn subscriptions_for_customer(
    client: &Client,
    project_id: &str,
    customer_id: &str,
    environment: Option<bool>,
) -> Result<Vec<SubscriptionRow>, QueryError> {
    let sql = format!(
        "select {SUBSCRIPTION_COLUMNS} from subscriptions \
         where project_id = $1 and customer_id = $2 \
           and ($3::boolean is null or is_sandbox = $3::boolean) \
         order by original_purchase_date, id"
    );
    let rows = client
        .query(&sql, &[&project_id, &customer_id, &environment])
        .await?;
    Ok(rows.iter().map(subscription_from_row).collect())
}

/// A customer's one-time purchases, optionally one environment only.
pub async fn non_subscriptions_for_customer(
    client: &Client,
    project_id: &str,
    customer_id: &str,
    environment: Option<bool>,
) -> Result<Vec<NonSubscriptionRow>, QueryError> {
    let sql = format!(
        "select {NON_SUBSCRIPTION_COLUMNS} from non_subscriptions \
         where project_id = $1 and customer_id = $2 \
           and ($3::boolean is null or is_sandbox = $3::boolean) \
         order by purchase_date, id"
    );
    let rows = client
        .query(&sql, &[&project_id, &customer_id, &environment])
        .await?;
    Ok(rows.iter().map(non_subscription_from_row).collect())
}

/// `GET /v2/projects/:project_id/subscriptions`: the project's subscriptions whose store
/// identifier is the transaction id, the store key or the original transaction id (`or(...)`), each
/// with its customer (the TypeScript joins `customers` on `customer_id`).
pub async fn project_subscriptions(
    client: &Client,
    project_id: &str,
    store_identifier: &str,
) -> Result<Vec<(SubscriptionRow, CustomerFullRow)>, QueryError> {
    let sql = format!(
        "select {SUBSCRIPTION_COLUMNS} from subscriptions \
         where project_id = $1 \
           and (store_transaction_id = $2 or store_key = $2 or original_transaction_id = $2)"
    );
    let rows = client
        .query(&sql, &[&project_id, &store_identifier])
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows.iter().map(subscription_from_row) {
        if let Some(customer) = customer_by_id(client, project_id, &row.customer_id).await? {
            out.push((row, customer));
        }
    }
    Ok(out)
}

/// `GET /v2/projects/:project_id/purchases`: the project's one-time purchases with this store
/// transaction id, each with its customer.
pub async fn project_purchases(
    client: &Client,
    project_id: &str,
    store_identifier: &str,
) -> Result<Vec<(NonSubscriptionRow, CustomerFullRow)>, QueryError> {
    let sql = format!(
        "select {NON_SUBSCRIPTION_COLUMNS} from non_subscriptions \
         where project_id = $1 and store_transaction_id = $2"
    );
    let rows = client
        .query(&sql, &[&project_id, &store_identifier])
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows.iter().map(non_subscription_from_row) {
        if let Some(customer) = customer_by_id(client, project_id, &row.customer_id).await? {
            out.push((row, customer));
        }
    }
    Ok(out)
}

/// One row of `events`, as `GET .../customers/{id}/events` serializes it.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomerEventRow {
    pub id: String,
    pub app_id: Option<String>,
    pub event_type: String,
    pub payload: Value,
    pub created_at: DateTime<Utc>,
    pub event_timestamp_ms: i64,
}

/// The event-list filters the route parses (`eventTypeFilter`): an environment, the types named by
/// `type` (then nothing is excluded), or the types to leave out (the paywall events by default).
pub struct EventFilter<'a> {
    pub environment: Option<&'a str>,
    /// `type` values; when non-empty only these are returned (`inArray`).
    pub include_types: &'a [String],
    /// Types left out when `include_types` is empty (`notInArray`).
    pub exclude_types: &'a [String],
}

/// Newest first, keyset-paginated on `(event_timestamp_ms, id)` over the customer's events.
///
/// `limit` is `limit + 1` from the caller. `Ok(None)` when `starting_after` is not an event of this
/// customer, which the TypeScript answers with a 400 (`starting_after` is looked up under the
/// customer alone, not under the environment or type filters, exactly like the route).
///
/// The `cardinality(…array…) = 0 or` guards of the original are now a `NULL` parameter: an empty
/// `include_types` binds `NULL` and the `is null` arm lets every type through, exactly like an empty
/// `= any` array in the original; an empty `exclude_types` does the same for `<> all`. `cardinality`
/// has no SQLite spelling.
pub async fn customer_events(
    client: &Client,
    project_id: &str,
    customer_id: &str,
    filter: &EventFilter<'_>,
    limit: i64,
    starting_after: Option<&str>,
) -> Result<Option<Vec<CustomerEventRow>>, QueryError> {
    let mut cursor: Option<(i64, String)> = None;
    if let Some(after) = starting_after {
        let row = client
            .query_opt(
                "select event_timestamp_ms, id from events \
                 where project_id = $1 and customer_id = $2 and id = $3 limit 1",
                &[&project_id, &customer_id, &after],
            )
            .await?;
        let Some(row) = row else {
            return Ok(None);
        };
        cursor = Some((row.get("event_timestamp_ms"), row.get("id")));
    }
    let (cursor_at, cursor_id) = match &cursor {
        Some((at, id)) => (Some(*at), Some(id.clone())),
        None => (None, None),
    };
    // An empty filter array binds `NULL`, which the `is null` arm reads as "no filter" (the
    // original `cardinality(…) = 0 or` guard, spelled so both dialects understand it).
    let include = (!filter.include_types.is_empty()).then(|| filter.include_types.to_vec());
    let exclude = (!filter.exclude_types.is_empty()).then(|| filter.exclude_types.to_vec());
    let rows = client
        .query(
            "select id, app_id, type, payload, created_at, event_timestamp_ms from events \
             where project_id = $1 and customer_id = $2 \
               and ($3::text is null or environment = $3::text) \
               and ($4::text[] is null or type = any($4::text[])) \
               and ($5::text[] is null or type <> all($5::text[])) \
               and ($6::bigint is null or (event_timestamp_ms, id) < ($6::bigint, $7::text)) \
             order by event_timestamp_ms desc, id desc limit $8",
            &[
                &project_id,
                &customer_id,
                &filter.environment,
                &include,
                &exclude,
                &cursor_at,
                &cursor_id,
                &limit,
            ],
        )
        .await?;
    Ok(Some(
        rows.iter()
            .map(|row| CustomerEventRow {
                id: row.get("id"),
                app_id: row.get("app_id"),
                event_type: row.get("type"),
                payload: row.get("payload"),
                created_at: row.get("created_at"),
                event_timestamp_ms: row.get("event_timestamp_ms"),
            })
            .collect(),
    ))
}

// ---- One customer's ledger, catalog and attribution -----------------------------------------

/// One `transactions` row of a customer (`revenue` on a subscription, the summary's revenue).
#[derive(Debug, Clone, PartialEq)]
pub struct CustomerTransactionRow {
    pub id: String,
    pub store: String,
    pub product_identifier: String,
    pub kind: String,
    pub is_sandbox: bool,
    pub purchased_at: DateTime<Utc>,
    pub revenue_usd: f64,
    pub country_code: Option<String>,
}

/// A customer's transactions, oldest first with ties by id (a deterministic sum order).
pub async fn transactions_for_customer(
    client: &Client,
    customer_id: &str,
) -> Result<Vec<CustomerTransactionRow>, QueryError> {
    let rows = client
        .query(
            "select id, store, product_identifier, kind, is_sandbox, purchased_at, revenue_usd, \
                    country_code from transactions where customer_id = $1 \
             order by purchased_at, id",
            &[&customer_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| CustomerTransactionRow {
            id: row.get("id"),
            store: row.get("store"),
            product_identifier: row.get("product_identifier"),
            kind: row.get("kind"),
            is_sandbox: row.get("is_sandbox"),
            purchased_at: row.get("purchased_at"),
            revenue_usd: row.get("revenue_usd"),
            country_code: row.get("country_code"),
        })
        .collect())
}

/// The project's catalog products by store identifier (`customer-summary.ts`'s product matcher),
/// oldest first so an ambiguous identifier resolves deterministically.
pub async fn products_by_store_identifiers(
    client: &Client,
    project_id: &str,
    store_identifiers: &[String],
) -> Result<Vec<crate::catalog_v2::ProductCatalogRow>, QueryError> {
    if store_identifiers.is_empty() {
        return Ok(Vec::new());
    }
    let rows = client
        .query(
            "select id, project_id, app_id, store_identifier, type, display_name, duration, \
                    test_store_price_micros, test_store_price_currency, state, created_at \
             from products where project_id = $1 and store_identifier = any($2) \
             order by created_at, id",
            &[&project_id, &store_identifiers],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| crate::catalog_v2::ProductCatalogRow {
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
        })
        .collect())
}

/// One `customer_attribution` row (`attributionShape`).
#[derive(Debug, Clone, PartialEq)]
pub struct CustomerAttributionRow {
    pub media_source: Option<String>,
    pub campaign: Option<String>,
    pub campaign_id: Option<String>,
    pub ad_group: Option<String>,
    pub ad_group_id: Option<String>,
    pub ad: Option<String>,
    pub ad_id: Option<String>,
    pub keyword: Option<String>,
    pub keyword_id: Option<String>,
    pub creative: Option<String>,
    pub claim_type: Option<String>,
    pub conversion_type: Option<String>,
    pub attribution_country: Option<String>,
    pub partner_ids: Value,
    pub updated_at: DateTime<Utc>,
}

/// The customer's first-class attribution row, if any.
pub async fn customer_attribution(
    client: &Client,
    customer_id: &str,
) -> Result<Option<CustomerAttributionRow>, QueryError> {
    let row = client
        .query_opt(
            "select media_source, campaign, campaign_id, ad_group, ad_group_id, ad, ad_id, \
                    keyword, keyword_id, creative, claim_type, conversion_type, \
                    attribution_country, partner_ids, updated_at \
             from customer_attribution where customer_id = $1 limit 1",
            &[&customer_id],
        )
        .await?;
    Ok(row.as_ref().map(|row| CustomerAttributionRow {
        media_source: row.get("media_source"),
        campaign: row.get("campaign"),
        campaign_id: row.get("campaign_id"),
        ad_group: row.get("ad_group"),
        ad_group_id: row.get("ad_group_id"),
        ad: row.get("ad"),
        ad_id: row.get("ad_id"),
        keyword: row.get("keyword"),
        keyword_id: row.get("keyword_id"),
        creative: row.get("creative"),
        claim_type: row.get("claim_type"),
        conversion_type: row.get("conversion_type"),
        attribution_country: row.get("attribution_country"),
        partner_ids: row.get("partner_ids"),
        updated_at: row.get("updated_at"),
    }))
}

/// One balance of `balancesOf`: a currency definition and the customer's balance in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceRow {
    pub code: String,
    pub name: String,
    pub description: Option<String>,
    pub balance: i32,
}

/// `balancesOf`: every active currency (or one with a non-zero balance), oldest first, and only
/// non-zero balances unless `include_empty`.
pub async fn virtual_currency_balances(
    client: &Client,
    project_id: &str,
    customer_id: &str,
    include_empty: bool,
) -> Result<Vec<BalanceRow>, QueryError> {
    let currencies = client
        .query(
            "select code, name, description, state, created_at from virtual_currencies \
             where project_id = $1 order by created_at, code",
            &[&project_id],
        )
        .await?;
    let balances = client
        .query(
            "select code, balance from virtual_currency_balances where customer_id = $1",
            &[&customer_id],
        )
        .await?;
    let have: BTreeMap<String, i32> = balances
        .iter()
        .map(|row| (row.get("code"), row.get("balance")))
        .collect();
    Ok(currencies
        .iter()
        .filter_map(|row| {
            let code: String = row.get("code");
            let state: String = row.get("state");
            let balance = have.get(&code).copied().unwrap_or(0);
            if state != "active" && balance == 0 {
                return None;
            }
            if !include_empty && balance == 0 {
                return None;
            }
            Some(BalanceRow {
                code,
                name: row.get("name"),
                description: row.get("description"),
                balance,
            })
        })
        .collect())
}

/// The experiment the customer is in (or was in last), as `experimentEnrollment` picks it: the most
/// recent enrollment of an experiment that is not stopped, else the most recent one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExperimentEnrollmentRow {
    pub id: String,
    pub name: String,
    pub variant: String,
}

/// `experimentEnrollment`. Ties on `enrolled_at` break on the experiment id, where the TypeScript's
/// stable sort keeps the database order (recorded in the block report).
pub async fn experiment_enrollment(
    client: &Client,
    customer_id: &str,
) -> Result<Option<ExperimentEnrollmentRow>, QueryError> {
    let rows = client
        .query(
            "select e.id, e.name, e.status, en.variant from experiment_enrollments en \
             join experiments e on e.id = en.experiment_id \
             where en.customer_id = $1 order by en.enrolled_at desc, e.id",
            &[&customer_id],
        )
        .await?;
    let pick = rows
        .iter()
        .find(|row| row.get::<_, String>("status") != "stopped")
        .or_else(|| rows.first());
    Ok(pick.map(|row| ExperimentEnrollmentRow {
        id: row.get("id"),
        name: row.get("name"),
        variant: row.get("variant"),
    }))
}

// ---- Access rules ---------------------------------------------------------------------------

/// `projectAccess`: the project's sandbox-testing rule and the blocked / allowlisted app user ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectAccess {
    pub mode: String,
    pub testers: BTreeSet<String>,
    pub blocked: BTreeSet<String>,
}

/// `projectAccess`: one read of the project and its block list.
pub async fn project_access(
    client: &Client,
    project_id: &str,
) -> Result<ProjectAccess, QueryError> {
    let project = client
        .query_opt(
            "select sandbox_testing_access, sandbox_testers from projects where id = $1 limit 1",
            &[&project_id],
        )
        .await?;
    let blocked = client
        .query(
            "select app_user_id from blocked_customers where project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(ProjectAccess {
        mode: project
            .as_ref()
            .map(|row| row.get("sandbox_testing_access"))
            .unwrap_or_else(|| "anybody".to_owned()),
        testers: project
            .as_ref()
            .map(|row| {
                row.get::<_, Vec<String>>("sandbox_testers")
                    .into_iter()
                    .collect()
            })
            .unwrap_or_default(),
        blocked: blocked
            .iter()
            .map(|row| row.get::<_, String>("app_user_id"))
            .collect(),
    })
}

/// `accessOf` (`repo/access.ts`): one query for one customer, `(blocked, sandbox)`. Blocked when
/// any of its app user ids is on the project's block list; sandbox purchases count for "anybody",
/// for an allowlisted app user id under "allowlist", and never under "nobody". `None` when the
/// project does not exist (the TypeScript's `{}`: full access).
pub async fn access_of(
    client: &Client,
    project_id: &str,
    customer_id: &str,
) -> Result<Option<(bool, bool)>, QueryError> {
    let row = client
        .query_opt(
            "select p.sandbox_testing_access as mode, \
               exists (select 1 from blocked_customers b join customer_aliases a \
                         on a.project_id = b.project_id and a.app_user_id = b.app_user_id \
                       where a.customer_id = $1) as blocked, \
               exists (select 1 from customer_aliases a \
                       where a.customer_id = $1 \
                         and a.app_user_id in (select value from json_each(p.sandbox_testers))) \
                 as tester \
             from projects p where p.id = $2 limit 1",
            &[&customer_id, &project_id],
        )
        .await?;
    Ok(row.map(|row| {
        let mode: String = row.get("mode");
        let tester: bool = row.get("tester");
        let sandbox = mode == "anybody" || (mode == "allowlist" && tester);
        (row.get("blocked"), sandbox)
    }))
}

impl ProjectAccess {
    /// `accessFor`: blocked when any app user id is blocked; sandbox allowed for "anybody", or for an
    /// allowlisted app user id under "allowlist".
    pub fn access_for(&self, app_user_ids: &[String]) -> (bool, bool) {
        let blocked = app_user_ids.iter().any(|id| self.blocked.contains(id));
        let tester = app_user_ids.iter().any(|id| self.testers.contains(id));
        let sandbox = self.mode == "anybody" || (self.mode == "allowlist" && tester);
        (blocked, sandbox)
    }
}

// ---- Commission inputs ---------------------------------------------------------------------

/// One app's commission-relevant settings (`services/commission.ts`'s `programsOfApps`).
#[derive(Debug, Clone, PartialEq)]
pub struct AppCommissionRow {
    pub id: String,
    pub app_type: String,
    pub credentials: Value,
}

/// `commissionSettingsOf`: every app of the project, credentials included (program dates live there).
pub async fn apps_for_commission(
    client: &Client,
    project_id: &str,
) -> Result<Vec<AppCommissionRow>, QueryError> {
    let rows = client
        .query(
            "select id, type, credentials from apps where project_id = $1 order by created_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| AppCommissionRow {
            id: row.get("id"),
            app_type: row.get("type"),
            credentials: row.get("credentials"),
        })
        .collect())
}

/// One Google Play transaction, for the $1M-a-year tier (`commissionModel`'s running totals).
#[derive(Debug, Clone, PartialEq)]
pub struct PlayTransactionRow {
    pub id: String,
    pub app_id: Option<String>,
    pub purchased_at: DateTime<Utc>,
    pub revenue_usd: f64,
    pub kind: String,
    pub is_sandbox: bool,
}

/// Every Google Play transaction of the project, in purchase order.
pub async fn play_transactions(
    client: &Client,
    project_id: &str,
) -> Result<Vec<PlayTransactionRow>, QueryError> {
    let rows = client
        .query(
            "select id, app_id, purchased_at, revenue_usd, kind, is_sandbox from transactions \
             where project_id = $1 and store = 'play_store' order by purchased_at, id",
            &[&project_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| PlayTransactionRow {
            id: row.get("id"),
            app_id: row.get("app_id"),
            purchased_at: row.get("purchased_at"),
            revenue_usd: row.get("revenue_usd"),
            kind: row.get("kind"),
            is_sandbox: row.get("is_sandbox"),
        })
        .collect())
}

// ---- Customers lists -----------------------------------------------------------------------

/// The five built-in lists of the Customers rail (`BUILT_IN_LISTS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltInList {
    All,
    Active,
    Sandbox,
    NonSubscription,
    Expired,
}

impl BuiltInList {
    /// The list names the API accepts (`BUILT_IN_LISTS`), in the TypeScript's order.
    pub const ALL: [BuiltInList; 5] = [
        BuiltInList::All,
        BuiltInList::Active,
        BuiltInList::Sandbox,
        BuiltInList::NonSubscription,
        BuiltInList::Expired,
    ];

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "all" => Some(BuiltInList::All),
            "active" => Some(BuiltInList::Active),
            "sandbox" => Some(BuiltInList::Sandbox),
            "non_subscription" => Some(BuiltInList::NonSubscription),
            "expired" => Some(BuiltInList::Expired),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            BuiltInList::All => "all",
            BuiltInList::Active => "active",
            BuiltInList::Sandbox => "sandbox",
            BuiltInList::NonSubscription => "non_subscription",
            BuiltInList::Expired => "expired",
        }
    }
}

/// The sortable columns (`SORT_KEYS`), in the order the error message lists them.
pub const SORT_KEYS: [&str; 6] = [
    "id",
    "subscription_status",
    "auto_renewal_status",
    "first_seen_at",
    "last_seen_at",
    "spent_in_usd",
];

/// The list query the route parsed and validated (`customer-lists.ts`'s `parse`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListQuery {
    pub list: BuiltInList,
    pub search: Option<String>,
    pub sort: Option<String>,
    /// `asc` or `desc`; only `asc` with a sort changes the order (the default order is newest first).
    pub direction: String,
}

/// One page of a list, the next `starting_after` (an internal customer id) and the summary cards.
#[derive(Debug, Clone, PartialEq)]
pub struct ListPage {
    /// `starting_after` is not a customer in this list: the route answers 400.
    pub bad_cursor: bool,
    pub rows: Vec<CustomerListRow>,
    pub next: Option<String>,
    pub summary: ListSummary,
}

/// One `customer_list_row`.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomerListRow {
    pub id: String,
    pub customer_uuid: String,
    pub email: Option<String>,
    pub subscription_status: String,
    pub auto_renewal_status: Option<String>,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub spent_in_usd: f64,
    pub latest_purchase: Option<LatestPurchase>,
    pub country: Option<String>,
    pub platform: Option<String>,
}

/// `latest_purchase` of a list row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestPurchase {
    pub product_id: String,
    pub store: String,
    pub purchased_at: i64,
    pub environment: String,
}

/// The four summary cards (`customer_list_summary` without its `object`).
#[derive(Debug, Clone, PartialEq)]
pub struct ListSummary {
    pub customers: i64,
    pub trialing_subscribers: i64,
    pub paid_subscribers: i64,
    pub total_revenue_in_usd: f64,
}

/// `PAGE_SIZE`: the SQL page size of a scan.
const PAGE_SIZE: i64 = 1_000;
/// `LIST_SCAN_PAGES`: a list request reads at most this many pages.
const LIST_SCAN_PAGES: usize = 20;
/// `EXPORT_MAX_ROWS` and `EXPORT_SCAN_PAGES`.
const EXPORT_MAX_ROWS: i64 = 100_000;
const EXPORT_SCAN_PAGES: usize = 200;
/// `SAMPLE_PAGES`: a preview's sample reads at most this many pages (10,000 customers).
const SAMPLE_PAGES: usize = 10;

/// `activeSql` with `$2` as the request time.
fn active_sql(alias: &str) -> String {
    format!(
        "({alias}.refunded_at IS NULL AND ({alias}.expires_date IS NULL OR {alias}.expires_date > $2 \
         OR ({alias}.grace_period_expires_date IS NOT NULL AND \
         {alias}.grace_period_expires_date > $2)))"
    )
}

/// `filterSql`: the WHERE clause of a built-in list and its search, `customers` as `c`. `$1` is the
/// project, `$2` the request time and `$3` the [`search_pattern`] (or null).
fn filter_sql(list: BuiltInList) -> String {
    let prod_sub = "s.customer_id = c.id AND s.store <> 'promotional' AND NOT s.is_sandbox";
    // `$2` is the request time. The guard keeps it bound in every query built on this clause, even
    // when no list condition or sort reads the clock (`ordered_page` with the default order does
    // not), so every query binds the same parameters, as in the TypeScript.
    let mut parts = vec![
        "c.project_id = $1".to_owned(),
        "$2::timestamptz IS NOT NULL".to_owned(),
    ];
    match list {
        BuiltInList::All => {}
        BuiltInList::Active => parts.push(format!(
            "EXISTS (SELECT 1 FROM subscriptions s WHERE {prod_sub} AND {})",
            active_sql("s")
        )),
        BuiltInList::Expired => parts.push(format!(
            "EXISTS (SELECT 1 FROM subscriptions s WHERE {prod_sub}) AND \
             NOT EXISTS (SELECT 1 FROM subscriptions s WHERE {prod_sub} AND {})",
            active_sql("s")
        )),
        BuiltInList::Sandbox => parts.push(
            "(EXISTS (SELECT 1 FROM subscriptions s WHERE s.customer_id = c.id \
              AND s.store <> 'promotional' AND s.is_sandbox) \
              OR EXISTS (SELECT 1 FROM non_subscriptions o WHERE o.customer_id = c.id \
              AND o.is_sandbox))"
                .to_owned(),
        ),
        BuiltInList::NonSubscription => parts.push(
            "EXISTS (SELECT 1 FROM non_subscriptions o WHERE o.customer_id = c.id \
             AND NOT o.is_sandbox)"
                .to_owned(),
        ),
    }
    // `strpos(lower(column), $3) > 0` has no spelling SQLite also has, so the search is a `like`
    // over the lowercased value; [`search_pattern`] escapes `\`, `%` and `_`, so the term still
    // matches literally. SQLite's `like` is ASCII case-insensitive, which is why both sides are
    // lowered first, exactly as `strpos` was fed `lower(...)`.
    parts.push(
        "($3::text IS NULL OR \
         EXISTS (SELECT 1 FROM customer_aliases a WHERE a.customer_id = c.id \
         AND lower(a.app_user_id) LIKE '%' || $3 || '%' ESCAPE '\\') OR \
         EXISTS (SELECT 1 FROM customer_attributes x WHERE x.customer_id = c.id \
         AND x.key = '$email' AND lower(x.value) LIKE '%' || $3 || '%' ESCAPE '\\'))"
            .to_owned(),
    );
    parts.join(" AND ")
}

/// The lowercased, trimmed search term as a `like` pattern body: `\`, `%` and `_` are escaped so a
/// search for `a_b` or `50%` matches those characters instead of acting as wildcards. The SQL then
/// wraps it in `'%' || $3 || '%' ESCAPE '\'`.
fn search_pattern(search: &str) -> String {
    let mut out = String::with_capacity(search.len());
    for ch in search.trim().to_lowercase().chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// `displayIdSql`: the original app user id unless anonymous, else the smallest other non-anonymous
/// alias; `$RCAnonymousID:` is inline here, exactly the prefix `customer-scan.ts` interpolates.
///
/// `left(x, 15)` became `substr(x, 1, 15)`, which both dialects have. The `COLLATE "C"` of the
/// original `min()` is gone: SQLite's only text collation here is `BINARY`, byte order, which is
/// what `C` means.
fn display_id_sql() -> String {
    format!(
        "(CASE WHEN substr(c.original_app_user_id, 1, 15) <> '{ANON}' THEN c.original_app_user_id \
         ELSE coalesce((SELECT min(a.app_user_id) FROM customer_aliases a \
         WHERE a.customer_id = c.id AND substr(a.app_user_id, 1, 15) <> '{ANON}'), \
         c.original_app_user_id) END)"
    )
}

/// `leadSql`: the active subscription (sandbox too) that expires last, ties by id.
fn lead_sql(expr: &str) -> String {
    format!(
        "(SELECT {expr} FROM subscriptions s WHERE s.customer_id = c.id \
         AND s.store <> 'promotional' AND {} \
         ORDER BY s.expires_date DESC NULLS FIRST, s.id DESC LIMIT 1)",
        active_sql("s")
    )
}

/// `sortSql`: the sort value `k` and `nk`, which puts rows without a value last in both directions.
fn sort_sql(sort: Option<&str>) -> (String, String) {
    let plain = |k: &str| ("0".to_owned(), k.to_owned());
    match sort {
        None | Some("last_seen_at") => plain("c.last_seen"),
        Some("first_seen_at") => plain("c.first_seen"),
        Some("spent_in_usd") => plain(
            "round(cast(coalesce((SELECT sum(t.revenue_usd) FROM transactions t \
             WHERE t.customer_id = c.id AND NOT t.is_sandbox), 0) as numeric), 2)",
        ),
        Some("id") => (
            format!("(substr({0}, 1, 15) = '{ANON}')::int", display_id_sql()),
            format!("lower({})", display_id_sql()),
        ),
        Some("subscription_status") => plain(&format!(
            "coalesce({}, CASE WHEN EXISTS (SELECT 1 FROM subscriptions s \
             WHERE s.customer_id = c.id AND s.store <> 'promotional') THEN 4 ELSE 5 END)",
            lead_sql(
                "CASE WHEN s.grace_period_expires_date > $2 AND \
                 (s.expires_date IS NULL OR s.expires_date <= $2) THEN 2 \
                 WHEN s.billing_issues_detected_at IS NOT NULL THEN 3 \
                 WHEN s.period_type = 'trial' THEN 1 ELSE 0 END"
            )
        )),
        Some("auto_renewal_status") => {
            let k = lead_sql("CASE WHEN s.unsubscribe_detected_at IS NOT NULL THEN 1 ELSE 0 END");
            (format!("({k} IS NULL)::int"), k)
        }
        Some(_) => plain("c.last_seen"),
    }
}

/// `orderedPage`: up to `limit` customers in list order after customer `after` (an internal id);
/// `Ok(None)` when `after` is not in the filtered list.
async fn ordered_page(
    client: &Client,
    project_id: &str,
    now: DateTime<Utc>,
    query: &ListQuery,
    after: Option<&str>,
    limit: i64,
) -> Result<Option<Vec<CustomerFullRow>>, QueryError> {
    let search = query.search.as_ref().map(|search| search_pattern(search));
    let (nk, k) = sort_sql(query.sort.as_deref());
    let asc = query.direction == "asc" && query.sort.is_some();
    let direction = if asc { "ASC" } else { "DESC" };
    let base = format!(
        "WITH base AS NOT MATERIALIZED (SELECT c.id, c.last_seen AS ls, {nk} AS nk, {k} AS k \
         FROM customers c WHERE {})",
        filter_sql(query.list)
    );
    let ids: Vec<String> = match after {
        Some(after) => {
            let found = client
                .query(
                    &format!("{base} SELECT id FROM base WHERE id = $4"),
                    &[&project_id, &now, &search, &after],
                )
                .await?;
            if found.is_empty() {
                return Ok(None);
            }
            let operator = if asc { ">" } else { "<" };
            // The default order compares as a row, so the (project_id, last_seen, id) index jumps to
            // the cursor; a sort compares its value first, then last seen and id.
            let after_clause = if query.sort.is_none() {
                "(b.ls, b.id) < (cur.ls, cur.id)".to_owned()
            } else {
                format!(
                    "b.nk > cur.nk OR (b.nk = cur.nk AND (b.k {operator} cur.k OR \
                     (b.k IS NOT DISTINCT FROM cur.k AND (b.ls < cur.ls OR \
                     (b.ls = cur.ls AND b.id < cur.id)))))"
                )
            };
            let rows = client
                .query(
                    &format!(
                        "{base} SELECT b.id FROM base b, \
                         (SELECT nk, k, ls, id FROM base WHERE id = $4) cur \
                         WHERE {after_clause} \
                         ORDER BY b.nk, b.k {direction}, b.ls DESC, b.id DESC LIMIT $5"
                    ),
                    &[&project_id, &now, &search, &after, &limit],
                )
                .await?;
            rows.iter().map(|row| row.get("id")).collect()
        }
        None => {
            let rows = client
                .query(
                    &format!(
                        "{base} SELECT b.id FROM base b \
                         ORDER BY b.nk, b.k {direction}, b.ls DESC, b.id DESC LIMIT $4"
                    ),
                    &[&project_id, &now, &search, &limit],
                )
                .await?;
            rows.iter().map(|row| row.get("id")).collect()
        }
    };
    Ok(Some(customers_by_ids(client, &ids).await?))
}

/// A subscription gives access at `now` (`subActive`): not refunded, and not expired (a grace
/// period counts).
pub fn sub_active(now: DateTime<Utc>, row: &SubscriptionRow) -> bool {
    row.refunded_at.is_none()
        && (row.expires_date.is_none_or(|expires| expires > now)
            || row
                .grace_period_expires_date
                .is_some_and(|grace| grace > now))
}

/// One transaction, reduced to what the conditions read (`TxLite` in
/// `services/customer-context.ts`).
#[derive(Debug, Clone, PartialEq)]
struct TxLite {
    usd: f64,
    kind: String,
    sandbox: bool,
    at: i64,
    product: String,
}

/// The `customer_attribution` columns the six attribution fields read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct AttributionLite {
    media_source: Option<String>,
    campaign: Option<String>,
    ad_group: Option<String>,
    ad: Option<String>,
    keyword: Option<String>,
    creative: Option<String>,
}

/// One customer's data, loaded in bulk for a page (`CustomerData` in `customer-context.ts`).
#[derive(Debug, Clone, Default)]
struct CustomerData {
    aliases: Vec<String>,
    attributes: BTreeMap<String, Option<String>>,
    subs: Vec<SubscriptionRow>,
    ones: Vec<NonSubscriptionRow>,
    transactions: Vec<TxLite>,
    attribution: Option<AttributionLite>,
}

/// Everything an audience condition can ask about one customer (`CustomerContext` in
/// `services/targeting.ts`). `storefront`, `locale`, `sdkFlavor` and `platformVersion` are only
/// filled from an SDK request's headers, so a stored customer's are null, exactly like
/// `buildContext` without headers.
#[derive(Debug, Clone)]
pub struct ScanContext {
    pub(crate) app_user_ids: Vec<String>,
    pub(crate) original_app_user_id: Option<String>,
    pub(crate) country: Option<String>,
    pub(crate) platform: Option<String>,
    pub(crate) app_version: Option<String>,
    pub(crate) sdk_version: Option<String>,
    pub(crate) sdk_flavor: Option<String>,
    pub(crate) platform_version: Option<String>,
    pub(crate) storefront: Option<String>,
    pub(crate) locale: Option<String>,
    pub(crate) first_seen_at: Option<i64>,
    pub(crate) last_seen_at: Option<i64>,
    pub(crate) attributes: BTreeMap<String, Option<String>>,
    pub(crate) active_entitlements: Vec<String>,
    pub(crate) status: &'static str,
    pub(crate) total_spent: f64,
    pub(crate) total_renewals: i64,
    pub(crate) latest_product: Option<String>,
    pub(crate) latest_store: Option<String>,
    pub(crate) any_active_store: Vec<String>,
    pub(crate) is_currently_trialing: bool,
    pub(crate) has_made_sandbox_purchase: bool,
    pub(crate) has_made_non_subscription_purchase: bool,
    pub(crate) first_purchase_at: Option<i64>,
    pub(crate) most_recent_purchase_at: Option<i64>,
    pub(crate) latest_expiration_at: Option<i64>,
    pub(crate) all_purchased_product_ids: Vec<String>,
    pub(crate) last_renewal_at: Option<i64>,
    pub(crate) attribution: BTreeMap<&'static str, Option<String>>,
}

/// A customer with the data and the context a page of a scan builds (`LoadedContext`).
struct CustomerView {
    customer: CustomerFullRow,
    data: CustomerData,
    context: ScanContext,
}

/// The project's entitlement map and access lists, read once per scan.
struct ScanCatalog {
    map: BTreeMap<String, Vec<String>>,
    access: ProjectAccess,
}

async fn scan_catalog(client: &Client, project_id: &str) -> Result<ScanCatalog, QueryError> {
    let map = crate::models::entitlement_map(client, project_id).await?;
    let access = project_access(client, project_id).await?;
    Ok(ScanCatalog { map, access })
}

/// Aliases, attributes, subscriptions, purchases, transactions and the attribution row of these
/// customers, keyed by customer id (one query per table, like `loadCustomerData`).
async fn load_customer_data(
    client: &Client,
    customers: &[CustomerFullRow],
) -> Result<HashMap<String, CustomerData>, QueryError> {
    let mut data: HashMap<String, CustomerData> = customers
        .iter()
        .map(|customer| (customer.id.clone(), CustomerData::default()))
        .collect();
    if customers.is_empty() {
        return Ok(data);
    }
    let ids: Vec<String> = customers
        .iter()
        .map(|customer| customer.id.clone())
        .collect();
    let aliases = client
        .query(
            "select customer_id, app_user_id from customer_aliases where customer_id = any($1) \
             order by app_user_id",
            &[&ids],
        )
        .await?;
    for row in &aliases {
        if let Some(customer) = data.get_mut(&row.get::<_, String>("customer_id")) {
            customer.aliases.push(row.get("app_user_id"));
        }
    }
    let attributes = client
        .query(
            "select customer_id, key, value from customer_attributes \
             where customer_id = any($1) order by key",
            &[&ids],
        )
        .await?;
    for row in &attributes {
        if let Some(customer) = data.get_mut(&row.get::<_, String>("customer_id")) {
            customer.attributes.insert(row.get("key"), row.get("value"));
        }
    }
    let subs = client
        .query(
            &format!(
                "select {SUBSCRIPTION_COLUMNS} from subscriptions where customer_id = any($1) \
                 order by purchase_date, id"
            ),
            &[&ids],
        )
        .await?;
    for row in &subs {
        let subscription = subscription_from_row(row);
        if let Some(customer) = data.get_mut(&subscription.customer_id) {
            customer.subs.push(subscription);
        }
    }
    let ones = client
        .query(
            &format!(
                "select {NON_SUBSCRIPTION_COLUMNS} from non_subscriptions \
                 where customer_id = any($1) order by purchase_date, id"
            ),
            &[&ids],
        )
        .await?;
    for row in &ones {
        let purchase = non_subscription_from_row(row);
        if let Some(customer) = data.get_mut(&purchase.customer_id) {
            customer.ones.push(purchase);
        }
    }
    let transactions = client
        .query(
            "select customer_id, revenue_usd, kind, is_sandbox, purchased_at, \
               product_identifier from transactions \
             where customer_id = any($1) order by purchased_at, id",
            &[&ids],
        )
        .await?;
    for row in &transactions {
        if let Some(customer) = data.get_mut(&row.get::<_, String>("customer_id")) {
            customer.transactions.push(TxLite {
                usd: row.get("revenue_usd"),
                kind: row.get("kind"),
                sandbox: row.get("is_sandbox"),
                at: row
                    .get::<_, DateTime<Utc>>("purchased_at")
                    .timestamp_millis(),
                product: row.get("product_identifier"),
            });
        }
    }
    let rows = client
        .query(
            "select customer_id, media_source, campaign, ad_group, ad, keyword, creative \
             from customer_attribution where customer_id = any($1)",
            &[&ids],
        )
        .await?;
    for row in &rows {
        if let Some(customer) = data.get_mut(&row.get::<_, String>("customer_id")) {
            customer.attribution = Some(AttributionLite {
                media_source: row.get("media_source"),
                campaign: row.get("campaign"),
                ad_group: row.get("ad_group"),
                ad: row.get("ad"),
                keyword: row.get("keyword"),
                creative: row.get("creative"),
            });
        }
    }
    Ok(data)
}

/// The non-sandbox revenue of one customer, `Math.round(sum * 100) / 100` (`ctx.totalSpent`).
fn total_spent(data: &CustomerData) -> f64 {
    // `fold(0.0, …)`, not `sum()`: Rust's `Sum for f64` starts at -0.0, and a JSON `-0.0` would
    // differ from the TypeScript's `0`.
    round2(
        data.transactions
            .iter()
            .filter(|transaction| !transaction.sandbox)
            .fold(0.0, |sum, transaction| sum + transaction.usd),
    )
}

/// The SDK request's targeting headers (`h` in `contextFor`, `services/targeting.ts`). A header
/// that is present but empty is `Some("")`, exactly like Hono's `c.req.header(name)`; a missing one
/// is `None` and never overrides a stored value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextHeaders {
    /// `alpha2(x-storefront)`: the iOS SDK sends an App Store storefront (alpha-3).
    pub country: Option<String>,
    /// `x-platform`, lower-cased.
    pub platform: Option<String>,
    pub app_version: Option<String>,
    pub sdk_version: Option<String>,
    pub sdk_flavor: Option<String>,
    pub platform_version: Option<String>,
    pub storefront: Option<String>,
    /// The first of `x-preferred-locales`, trimmed.
    pub locale: Option<String>,
}

/// `contextFor(db, null, headers, now, [])`: the headers alone over `emptyContext()`.
pub fn header_context(headers: &ContextHeaders) -> ScanContext {
    ScanContext {
        app_user_ids: Vec::new(),
        original_app_user_id: None,
        country: headers.country.clone(),
        platform: headers.platform.clone(),
        app_version: headers.app_version.clone(),
        sdk_version: headers.sdk_version.clone(),
        sdk_flavor: headers.sdk_flavor.clone(),
        platform_version: headers.platform_version.clone(),
        storefront: headers.storefront.clone(),
        locale: headers.locale.clone(),
        first_seen_at: None,
        last_seen_at: None,
        attributes: BTreeMap::new(),
        active_entitlements: Vec::new(),
        status: "never",
        total_spent: 0.0,
        total_renewals: 0,
        latest_product: None,
        latest_store: None,
        any_active_store: Vec::new(),
        is_currently_trialing: false,
        has_made_sandbox_purchase: false,
        has_made_non_subscription_purchase: false,
        first_purchase_at: None,
        most_recent_purchase_at: None,
        latest_expiration_at: None,
        all_purchased_product_ids: Vec::new(),
        last_renewal_at: None,
        attribution: BTreeMap::new(),
    }
}

/// `contextFor(db, customer, headers, now, activeEntitlements)` for one SDK request: the stored
/// customer's data with the request's headers winning where they are present. `None` is the
/// header-only context (`GET /v1/offerings` without a subscriber).
pub async fn sdk_context(
    client: &Client,
    project_id: &str,
    customer: Option<&CustomerFullRow>,
    headers: &ContextHeaders,
    now: DateTime<Utc>,
) -> Result<ScanContext, QueryError> {
    let Some(customer) = customer else {
        return Ok(header_context(headers));
    };
    let catalog = scan_catalog(client, project_id).await?;
    let mut data = load_customer_data(client, std::slice::from_ref(customer)).await?;
    let customer_data = data.remove(&customer.id).unwrap_or_default();
    build_context(customer, &customer_data, now, &catalog, headers)
}

/// `contextsFor`: the context of every customer, in the order given, from one bulk load (the
/// experiment estimate counts matching customers without an SDK request, so no headers apply).
pub async fn contexts_for(
    client: &Client,
    project_id: &str,
    customers: &[CustomerFullRow],
    now: DateTime<Utc>,
) -> Result<Vec<ScanContext>, QueryError> {
    if customers.is_empty() {
        return Ok(Vec::new());
    }
    let catalog = scan_catalog(client, project_id).await?;
    let data = load_customer_data(client, customers).await?;
    customers
        .iter()
        .map(|customer| {
            let customer_data = data.get(&customer.id).cloned().unwrap_or_default();
            build_context(
                customer,
                &customer_data,
                now,
                &catalog,
                &ContextHeaders::default(),
            )
        })
        .collect()
}

/// One purchase line of a customer, as Refund Control reads it (`CustomerData.tx`).
#[derive(Debug, Clone, PartialEq)]
pub struct RefundTx {
    pub usd: f64,
    pub kind: String,
    pub sandbox: bool,
    pub product: String,
}

/// What Refund Control knows of one customer (`decide`'s `CustomerData` and its context): the
/// policy context, the aliases, the attributes, the purchase lines and the subscriptions.
#[derive(Debug, Clone)]
pub struct RefundCustomer {
    pub context: ScanContext,
    pub aliases: Vec<String>,
    pub attributes: BTreeMap<String, Option<String>>,
    pub transactions: Vec<RefundTx>,
    pub subscriptions: Vec<SubscriptionRow>,
}

/// `contextsFor(db, projectId, [customer], now)[0]` with its data, for Refund Control.
pub async fn refund_customer(
    client: &Client,
    project_id: &str,
    customer: &CustomerFullRow,
    now: DateTime<Utc>,
) -> Result<RefundCustomer, QueryError> {
    let catalog = scan_catalog(client, project_id).await?;
    let mut data = load_customer_data(client, std::slice::from_ref(customer)).await?;
    let data = data.remove(&customer.id).unwrap_or_default();
    let context = build_context(customer, &data, now, &catalog, &ContextHeaders::default())?;
    Ok(RefundCustomer {
        context,
        aliases: data.aliases,
        attributes: data.attributes,
        transactions: data
            .transactions
            .into_iter()
            .map(|tx| RefundTx {
                usd: tx.usd,
                kind: tx.kind,
                sandbox: tx.sandbox,
                product: tx.product,
            })
            .collect(),
        subscriptions: data.subs,
    })
}

/// The column an estimate's seven-day window reads (`firstSeen` or `lastSeen`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeenColumn {
    First,
    Last,
}

impl SeenColumn {
    fn sql(self) -> &'static str {
        match self {
            SeenColumn::First => "first_seen",
            SeenColumn::Last => "last_seen",
        }
    }
}

/// `select * from customers where project_id = $1 and {column} >= $2 order by {column} desc, id desc
/// limit $3`: the customers an experiment estimate counts.
pub async fn recent_customers(
    client: &Client,
    project_id: &str,
    column: SeenColumn,
    since: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<CustomerFullRow>, QueryError> {
    let order = column.sql();
    let sql = format!(
        "select {CUSTOMER_FULL_COLUMNS} from customers c \
         where c.project_id = $1 and c.{order} >= $2 \
         order by c.{order} desc, c.id desc limit $3"
    );
    let rows = client.query(&sql, &[&project_id, &since, &limit]).await?;
    Ok(rows.iter().map(customer_full_from_row).collect())
}

/// `count(*)` of the same window, used when the estimate is approximated from its first 5,000 rows.
pub async fn count_recent_customers(
    client: &Client,
    project_id: &str,
    column: SeenColumn,
    since: DateTime<Utc>,
) -> Result<i64, QueryError> {
    let order = column.sql();
    let row = client
        .query_one(
            &format!(
                "select count(*)::int as n from customers \
                 where project_id = $1 and {order} >= $2"
            ),
            &[&project_id, &since],
        )
        .await?;
    Ok(i64::from(row.get::<_, i32>("n")))
}

/// `contextsFor`: the customer's context from loaded data, its active entitlements included.
fn build_context(
    customer: &CustomerFullRow,
    data: &CustomerData,
    now: DateTime<Utc>,
    catalog: &ScanCatalog,
    headers: &ContextHeaders,
) -> Result<ScanContext, QueryError> {
    let real: Vec<&SubscriptionRow> = data
        .subs
        .iter()
        .filter(|subscription| subscription.store != "promotional")
        .collect();
    let active: Vec<&SubscriptionRow> = real
        .iter()
        .copied()
        .filter(|subscription| sub_active(now, subscription))
        .collect();
    let is_currently_trialing = active
        .iter()
        .any(|subscription| subscription.period_type == "trial");
    let status = if !active.is_empty() {
        if is_currently_trialing {
            "trialing"
        } else {
            "active"
        }
    } else if !real.is_empty() || !data.ones.is_empty() {
        "expired"
    } else {
        "never"
    };
    let mut any_active_store: Vec<String> = Vec::new();
    for subscription in &active {
        if !any_active_store.contains(&subscription.store) {
            any_active_store.push(subscription.store.clone());
        }
    }
    let total_renewals = data
        .transactions
        .iter()
        .filter(|transaction| transaction.kind == "renewal")
        .count();
    let last_renewal_at = data
        .transactions
        .iter()
        .filter(|transaction| transaction.kind == "renewal")
        .map(|transaction| transaction.at)
        .max();
    // (purchased at, first purchase at, product, store, sandbox), subscriptions then purchases.
    let mut purchases: Vec<(i64, i64, String, String, bool)> = real
        .iter()
        .map(|subscription| {
            (
                subscription.purchase_date.timestamp_millis(),
                subscription.original_purchase_date.timestamp_millis(),
                subscription.product_identifier.clone(),
                subscription.store.clone(),
                subscription.is_sandbox,
            )
        })
        .chain(data.ones.iter().map(|purchase| {
            (
                purchase.purchase_date.timestamp_millis(),
                purchase.purchase_date.timestamp_millis(),
                purchase.product_identifier.clone(),
                purchase.store.clone(),
                purchase.is_sandbox,
            )
        }))
        .collect();
    // A stable sort, so equal purchase times keep the subscription-then-purchase order.
    purchases.sort_by_key(|purchase| std::cmp::Reverse(purchase.0));
    let mut all_purchased_product_ids: Vec<String> = Vec::new();
    for purchase in &purchases {
        if !all_purchased_product_ids.contains(&purchase.2) {
            all_purchased_product_ids.push(purchase.2.clone());
        }
    }
    let latest_expiration_at = real
        .iter()
        .filter_map(|subscription| subscription.expires_date)
        .map(|date| date.timestamp_millis())
        .max();
    let attributes: BTreeMap<String, AttributeValue> = data
        .attributes
        .iter()
        .map(|(key, value)| {
            (
                key.clone(),
                AttributeValue {
                    value: value.clone(),
                    updated_at_ms: 0,
                },
            )
        })
        .collect();
    let (blocked, sandbox) = catalog.access.access_for(&data.aliases);
    let state = CustomerState {
        original_app_user_id: customer.original_app_user_id.clone(),
        first_seen: customer.first_seen,
        last_seen: customer.last_seen,
        original_application_version: None,
        original_purchase_date: None,
        management_url: None,
        subscriptions: data
            .subs
            .iter()
            .map(crate::models::subscription_to_domain)
            .collect::<Result<Vec<_>, _>>()?,
        non_subscriptions: data
            .ones
            .iter()
            .map(crate::models::non_subscription_to_domain)
            .collect::<Result<Vec<_>, _>>()?,
        attributes,
        access: Some(Access {
            blocked: Some(blocked),
            sandbox: Some(sandbox),
        }),
    };
    let active_entitlements = compute_entitlements(&state, &catalog.map)
        .into_iter()
        .filter(|entitlement| is_active(entitlement, now))
        .map(|entitlement| entitlement.identifier)
        .collect();
    let row = data.attribution.clone().unwrap_or_default();
    let mut attribution: BTreeMap<&'static str, Option<String>> = BTreeMap::new();
    attribution.insert("mediaSource", row.media_source);
    attribution.insert("campaign", row.campaign);
    attribution.insert("adGroup", row.ad_group);
    attribution.insert("ad", row.ad);
    attribution.insert("keyword", row.keyword);
    attribution.insert("creative", row.creative);
    Ok(ScanContext {
        app_user_ids: data.aliases.clone(),
        original_app_user_id: Some(customer.original_app_user_id.clone()),
        // `ctx.country = cu.lastSeenCountry ?? ctx.country`: the stored country wins, even over an
        // SDK storefront.
        country: customer
            .last_seen_country
            .clone()
            .or_else(|| headers.country.clone()),
        // `ctx.platform ??= cu.lastSeenPlatform?.toLowerCase() ?? null`.
        platform: headers.platform.clone().or_else(|| {
            customer
                .last_seen_platform
                .as_ref()
                .map(|platform| platform.to_lowercase())
        }),
        app_version: headers
            .app_version
            .clone()
            .or_else(|| customer.last_seen_app_version.clone()),
        sdk_version: headers
            .sdk_version
            .clone()
            .or_else(|| customer.last_seen_sdk_version.clone()),
        // `buildContext` never reads the stored flavor or platform version: only an SDK request's
        // headers fill them, so a dashboard scan leaves them null.
        sdk_flavor: headers.sdk_flavor.clone(),
        platform_version: headers.platform_version.clone(),
        storefront: headers.storefront.clone(),
        locale: headers.locale.clone(),
        first_seen_at: Some(customer.first_seen.timestamp_millis()),
        last_seen_at: Some(customer.last_seen.timestamp_millis()),
        attributes: data.attributes.clone(),
        active_entitlements,
        status,
        total_spent: total_spent(data),
        total_renewals: i64::try_from(total_renewals).unwrap_or(i64::MAX),
        latest_product: purchases.first().map(|purchase| purchase.2.clone()),
        latest_store: purchases.first().map(|purchase| purchase.3.clone()),
        any_active_store,
        is_currently_trialing,
        has_made_sandbox_purchase: purchases.iter().any(|purchase| purchase.4),
        has_made_non_subscription_purchase: !data.ones.is_empty(),
        first_purchase_at: purchases.iter().map(|purchase| purchase.1).min(),
        most_recent_purchase_at: purchases.first().map(|purchase| purchase.0),
        latest_expiration_at,
        all_purchased_product_ids,
        last_renewal_at,
        attribution,
    })
}

/// The contexts of one page of customers, in the page's order.
async fn customer_views(
    client: &Client,
    customers: &[CustomerFullRow],
    now: DateTime<Utc>,
    catalog: &ScanCatalog,
) -> Result<Vec<CustomerView>, QueryError> {
    let mut data = load_customer_data(client, customers).await?;
    let mut out = Vec::with_capacity(customers.len());
    for customer in customers {
        let customer_data = data.remove(&customer.id).unwrap_or_default();
        let context = build_context(
            customer,
            &customer_data,
            now,
            catalog,
            &ContextHeaders::default(),
        )?;
        out.push(CustomerView {
            customer: customer.clone(),
            data: customer_data,
            context,
        });
    }
    Ok(out)
}

/// `displayId`: the original app user id unless anonymous, else the smallest other non-anonymous
/// alias, else the original.
fn display_id(original: &str, aliases: &[String]) -> String {
    if !original.starts_with(ANON) {
        return original.to_owned();
    }
    aliases
        .iter()
        .filter(|alias| !alias.starts_with(ANON))
        .min()
        .cloned()
        .unwrap_or_else(|| original.to_owned())
}

/// The customer's `$email` attribute, the list row's email.
fn email_of(data: &CustomerData) -> Option<String> {
    data.attributes.get("$email").cloned().flatten()
}

/// `rowOf`: one list row from the customer's data.
fn list_row(
    customer: &CustomerFullRow,
    data: &CustomerData,
    spent_in_usd: f64,
    now: DateTime<Utc>,
) -> CustomerListRow {
    let real: Vec<&SubscriptionRow> = data
        .subs
        .iter()
        .filter(|subscription| subscription.store != "promotional")
        .collect();
    // The active subscription that expires last (none: never), then the highest id.
    let mut active: Vec<&SubscriptionRow> = real
        .iter()
        .copied()
        .filter(|subscription| sub_active(now, subscription))
        .collect();
    active.sort_by(|a, b| {
        let a_end = a
            .expires_date
            .map(|date| date.timestamp_millis())
            .unwrap_or(i64::MAX);
        let b_end = b
            .expires_date
            .map(|date| date.timestamp_millis())
            .unwrap_or(i64::MAX);
        b_end.cmp(&a_end).then_with(|| b.id.cmp(&a.id))
    });
    let lead = active.first().copied();
    let mut status = if real.is_empty() { "none" } else { "expired" };
    if let Some(lead) = lead {
        let in_grace = lead
            .grace_period_expires_date
            .is_some_and(|grace| grace > now)
            && lead.expires_date.is_none_or(|expires| expires <= now);
        status = if in_grace {
            "grace_period"
        } else if lead.billing_issues_detected_at.is_some() {
            "billing_issue"
        } else if lead.period_type == "trial" {
            "trialing"
        } else {
            "active"
        };
    }
    let mut purchases: Vec<LatestPurchase> = real
        .iter()
        .map(|subscription| LatestPurchase {
            product_id: subscription.product_identifier.clone(),
            store: subscription.store.clone(),
            purchased_at: subscription.purchase_date.timestamp_millis(),
            environment: if subscription.is_sandbox {
                "sandbox"
            } else {
                "production"
            }
            .to_owned(),
        })
        .chain(data.ones.iter().map(|purchase| {
            LatestPurchase {
                product_id: purchase.product_identifier.clone(),
                store: purchase.store.clone(),
                purchased_at: purchase.purchase_date.timestamp_millis(),
                environment: if purchase.is_sandbox {
                    "sandbox"
                } else {
                    "production"
                }
                .to_owned(),
            }
        }))
        .collect();
    // A stable sort: equal purchase times keep the subscription-then-purchase order.
    purchases.sort_by_key(|purchase| std::cmp::Reverse(purchase.purchased_at));
    CustomerListRow {
        id: display_id(&customer.original_app_user_id, &data.aliases),
        customer_uuid: customer.id.clone(),
        email: email_of(data),
        subscription_status: status.to_owned(),
        auto_renewal_status: lead.map(|lead| {
            if lead.unsubscribe_detected_at.is_some() {
                "off"
            } else {
                "on"
            }
            .to_owned()
        }),
        first_seen_at: customer.first_seen.timestamp_millis(),
        last_seen_at: customer.last_seen.timestamp_millis(),
        spent_in_usd,
        latest_purchase: purchases.into_iter().next(),
        country: customer
            .last_seen_country
            .as_ref()
            .map(|country| country.to_uppercase()),
        platform: customer.last_seen_platform.clone(),
    }
}

/// `summaryOf`, the SQL branch (built-in lists and search): the four cards, exact.
///
/// The cards count production subscriptions only, like charts; sandbox testers are in the Sandbox
/// list. A customer with no transaction row contributes 0, not null. `bool_or` is spelled
/// `max(case … then 1 else 0 end) = 1` so the same statement runs on SQLite, and the revenue sum
/// keeps its `numeric` rounding before the `float8` the decoder reads.
pub async fn list_summary(
    client: &Client,
    project_id: &str,
    query: &ListQuery,
    now: DateTime<Utc>,
) -> Result<ListSummary, QueryError> {
    let search = query.search.as_ref().map(|search| search_pattern(search));
    let active = active_sql("s");
    let sql = format!(
        "SELECT count(*)::int AS customers, \
                (count(*) FILTER (WHERE ps.trialing))::int AS trialing, \
                (count(*) FILTER (WHERE ps.paid))::int AS paid, \
                cast(coalesce(sum(round(cast(coalesce(tx.usd, 0) as numeric), 2)), 0) as float8) \
                  AS revenue \
         FROM customers c \
         LEFT JOIN (SELECT s.customer_id, \
                      (max(case when {active} and s.period_type = 'trial' then 1 else 0 end) = 1) \
                        AS trialing, \
                      (max(case when {active} and s.period_type <> 'trial' then 1 else 0 end) = 1) \
                        AS paid \
                    FROM subscriptions s \
                    WHERE s.project_id = $1 AND s.store <> 'promotional' AND NOT s.is_sandbox \
                    GROUP BY s.customer_id) ps ON ps.customer_id = c.id \
         LEFT JOIN (SELECT t.customer_id, sum(t.revenue_usd) AS usd FROM transactions t \
                    WHERE t.project_id = $1 AND NOT t.is_sandbox \
                    GROUP BY t.customer_id) tx ON tx.customer_id = c.id \
         WHERE {}",
        filter_sql(query.list)
    );
    let row = client
        .query_one(&sql, &[&project_id, &now, &search])
        .await?;
    Ok(ListSummary {
        customers: i64::from(row.get::<_, i32>("customers")),
        trialing_subscribers: i64::from(row.get::<_, i32>("trialing")),
        paid_subscribers: i64::from(row.get::<_, i32>("paid")),
        total_revenue_in_usd: round2(row.get::<_, f64>("revenue")),
    })
}

/// `summaryOf`, the audience branch (`services/customer-counts.ts`'s `customer_list` counter):
/// every customer of the list is read in id order and counted in the request.
///
/// A project over the inline limit is counted by the tick instead (`fr-api`'s `customer_counts`),
/// and the route then asks [`list_page_with`] for no summary.
async fn summary_with(
    client: &Client,
    project_id: &str,
    query: &ListQuery,
    now: DateTime<Utc>,
    matches: &(dyn Fn(&ScanContext) -> bool + Sync),
    catalog: &ScanCatalog,
) -> Result<ListSummary, QueryError> {
    let mut customers = 0i64;
    let mut trialing = 0i64;
    let mut paid = 0i64;
    let mut revenue = 0.0;
    let mut after: Option<String> = None;
    loop {
        let page = id_page(client, project_id, now, query, after.as_deref(), PAGE_SIZE).await?;
        if page.is_empty() {
            break;
        }
        let views = customer_views(client, &page, now, catalog).await?;
        for view in &views {
            if !matches(&view.context) {
                continue;
            }
            customers += 1;
            let production: Vec<&SubscriptionRow> = view
                .data
                .subs
                .iter()
                .filter(|subscription| {
                    subscription.store != "promotional" && !subscription.is_sandbox
                })
                .collect();
            if production.iter().any(|subscription| {
                sub_active(now, subscription) && subscription.period_type == "trial"
            }) {
                trialing += 1;
            }
            if production.iter().any(|subscription| {
                sub_active(now, subscription) && subscription.period_type != "trial"
            }) {
                paid += 1;
            }
            revenue += view.context.total_spent;
        }
        after = page.last().map(|customer| customer.id.clone());
        if i64::try_from(page.len()).unwrap_or(0) < PAGE_SIZE {
            break;
        }
    }
    Ok(ListSummary {
        customers,
        trialing_subscribers: trialing,
        paid_subscribers: paid,
        total_revenue_in_usd: round2(revenue),
    })
}

/// Customers in customer id order after `after`, `limit` at most (`idPage` in
/// `services/customer-scan.ts`): the order a whole project is counted in.
async fn id_page(
    client: &Client,
    project_id: &str,
    now: DateTime<Utc>,
    query: &ListQuery,
    after: Option<&str>,
    limit: i64,
) -> Result<Vec<CustomerFullRow>, QueryError> {
    let search = query.search.as_ref().map(|search| search_pattern(search));
    let sql = format!(
        "select {CUSTOMER_FULL_COLUMNS} from customers c where {} \
           and ($4::text is null or c.id > $4) order by c.id limit $5",
        filter_sql(query.list)
    );
    let rows = client
        .query(&sql, &[&project_id, &now, &search, &after, &limit])
        .await?;
    Ok(rows.iter().map(customer_full_from_row).collect())
}

/// `starting_after` is not a customer in the list: the route answers 400.
fn bad_cursor() -> ListPage {
    ListPage {
        bad_cursor: true,
        rows: Vec::new(),
        next: None,
        summary: ListSummary {
            customers: 0,
            trialing_subscribers: 0,
            paid_subscribers: 0,
            total_revenue_in_usd: 0.0,
        },
    }
}

/// One page of a list and its summary (`listPage`).
///
/// Without audience conditions SQL picks the rows; with them (`matches`), pages of [`PAGE_SIZE`]
/// customers are read until enough match or [`LIST_SCAN_PAGES`] pages were read. A sparse list may
/// answer fewer rows with a `next` cursor, because every customer up to it was checked.
pub async fn list_page(
    client: &Client,
    project_id: &str,
    query: &ListQuery,
    now: DateTime<Utc>,
    limit: i64,
    starting_after: Option<&str>,
    matches: Option<&(dyn Fn(&ScanContext) -> bool + Sync)>,
) -> Result<ListPage, QueryError> {
    list_page_with(
        client,
        project_id,
        query,
        now,
        limit,
        starting_after,
        matches,
        true,
    )
    .await
}

/// [`list_page`], with `summarize: false` for an audience list whose cards come from a stored
/// background count: the cards are then zero and the caller replaces them.
#[allow(clippy::too_many_arguments)]
pub async fn list_page_with(
    client: &Client,
    project_id: &str,
    query: &ListQuery,
    now: DateTime<Utc>,
    limit: i64,
    starting_after: Option<&str>,
    matches: Option<&(dyn Fn(&ScanContext) -> bool + Sync)>,
    summarize: bool,
) -> Result<ListPage, QueryError> {
    let Some(matches) = matches else {
        return list_page_sql(client, project_id, query, now, limit, starting_after).await;
    };
    let catalog = scan_catalog(client, project_id).await?;
    let mut rows: Vec<CustomerListRow> = Vec::new();
    let mut last: Option<String> = None;
    let mut end = false;
    let mut cursor = starting_after.map(str::to_owned);
    let target = limit + 1;
    for page_number in 0..LIST_SCAN_PAGES {
        if i64::try_from(rows.len()).unwrap_or(i64::MAX) >= target {
            break;
        }
        let Some(page) =
            ordered_page(client, project_id, now, query, cursor.as_deref(), PAGE_SIZE).await?
        else {
            // A customer deleted mid-scan is skipped; a first cursor not in the list is a 400.
            if page_number == 0 {
                return Ok(bad_cursor());
            }
            break;
        };
        if page.is_empty() {
            end = true;
            break;
        }
        let views = customer_views(client, &page, now, &catalog).await?;
        for view in &views {
            if matches(&view.context) {
                rows.push(list_row(
                    &view.customer,
                    &view.data,
                    view.context.total_spent,
                    now,
                ));
            }
        }
        last = page.last().map(|customer| customer.id.clone());
        end = i64::try_from(page.len()).unwrap_or(0) < PAGE_SIZE;
        cursor = last.clone();
        if end {
            break;
        }
    }
    let page: Vec<CustomerListRow> = rows
        .iter()
        .take(usize::try_from(limit).unwrap_or(0))
        .cloned()
        .collect();
    let next = if i64::try_from(rows.len()).unwrap_or(0) > limit {
        page.last().map(|row| row.customer_uuid.clone())
    } else if !end {
        last
    } else {
        None
    };
    let summary = if summarize {
        summary_with(client, project_id, query, now, matches, &catalog).await?
    } else {
        ListSummary {
            customers: 0,
            trialing_subscribers: 0,
            paid_subscribers: 0,
            total_revenue_in_usd: 0.0,
        }
    };
    Ok(ListPage {
        bad_cursor: false,
        rows: page,
        next,
        summary,
    })
}

/// The SQL branch of [`list_page`]: built-in lists and search without audience conditions.
async fn list_page_sql(
    client: &Client,
    project_id: &str,
    query: &ListQuery,
    now: DateTime<Utc>,
    limit: i64,
    starting_after: Option<&str>,
) -> Result<ListPage, QueryError> {
    let mut rows: Vec<CustomerListRow> = Vec::new();
    let mut last: Option<String> = None;
    let mut end = false;
    let mut cursor = starting_after.map(str::to_owned);
    let target = limit + 1;
    for _ in 0..LIST_SCAN_PAGES {
        if i64::try_from(rows.len()).unwrap_or(i64::MAX) >= target {
            break;
        }
        let left = target - i64::try_from(rows.len()).unwrap_or(target);
        let size = left.min(PAGE_SIZE);
        let Some(page) =
            ordered_page(client, project_id, now, query, cursor.as_deref(), size).await?
        else {
            return Ok(bad_cursor());
        };
        if page.is_empty() {
            end = true;
            break;
        }
        let data = load_customer_data(client, &page).await?;
        for customer in &page {
            let customer_data = data.get(&customer.id).cloned().unwrap_or_default();
            let spent = total_spent(&customer_data);
            rows.push(list_row(customer, &customer_data, spent, now));
        }
        last = page.last().map(|customer| customer.id.clone());
        end = i64::try_from(page.len()).unwrap_or(0) < size;
        cursor = last.clone();
        if end {
            break;
        }
    }
    let page: Vec<CustomerListRow> = rows
        .iter()
        .take(usize::try_from(limit).unwrap_or(0))
        .cloned()
        .collect();
    let next = if i64::try_from(rows.len()).unwrap_or(0) > limit {
        page.last().map(|row| row.customer_uuid.clone())
    } else if !end {
        last
    } else {
        None
    };
    Ok(ListPage {
        bad_cursor: false,
        rows: page,
        next,
        summary: list_summary(client, project_id, query, now).await?,
    })
}

/// `exportPages`: the whole list in list order, at most [`EXPORT_MAX_ROWS`] rows and
/// [`EXPORT_SCAN_PAGES`] pages (the CSV export).
pub async fn export_rows(
    client: &Client,
    project_id: &str,
    query: &ListQuery,
    now: DateTime<Utc>,
    matches: Option<&(dyn Fn(&ScanContext) -> bool + Sync)>,
) -> Result<Vec<CustomerListRow>, QueryError> {
    let catalog = match matches {
        Some(_) => Some(scan_catalog(client, project_id).await?),
        None => None,
    };
    let mut rows: Vec<CustomerListRow> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..EXPORT_SCAN_PAGES {
        let left = EXPORT_MAX_ROWS - i64::try_from(rows.len()).unwrap_or(EXPORT_MAX_ROWS);
        if left <= 0 {
            break;
        }
        // With audience conditions every page is a full read page; otherwise the page is only as
        // large as what is still needed.
        let size = if matches.is_some() {
            PAGE_SIZE
        } else {
            left.min(PAGE_SIZE)
        };
        let Some(page) =
            ordered_page(client, project_id, now, query, cursor.as_deref(), size).await?
        else {
            break;
        };
        if page.is_empty() {
            break;
        }
        if let Some(catalog) = &catalog {
            let views = customer_views(client, &page, now, catalog).await?;
            for view in &views {
                if matches.is_none_or(|matches| matches(&view.context)) {
                    rows.push(list_row(
                        &view.customer,
                        &view.data,
                        view.context.total_spent,
                        now,
                    ));
                }
            }
        } else {
            let data = load_customer_data(client, &page).await?;
            for customer in &page {
                let customer_data = data.get(&customer.id).cloned().unwrap_or_default();
                let spent = total_spent(&customer_data);
                rows.push(list_row(customer, &customer_data, spent, now));
            }
        }
        let done = i64::try_from(page.len()).unwrap_or(0) < size;
        cursor = page.last().map(|customer| customer.id.clone());
        if done {
            break;
        }
    }
    rows.truncate(usize::try_from(EXPORT_MAX_ROWS).unwrap_or(usize::MAX));
    Ok(rows)
}

/// The audience preview's exact counts over the whole project (`customer-counts.ts`'s `audience`
/// counter), counted in the request.
#[derive(Debug, Clone, PartialEq)]
pub struct AudienceCounts {
    pub total_customers: i64,
    pub active_subscriptions: i64,
    pub active_trials: i64,
    pub total_revenue: f64,
}

pub async fn count_audience(
    client: &Client,
    project_id: &str,
    now: DateTime<Utc>,
    matches: &(dyn Fn(&ScanContext) -> bool + Sync),
) -> Result<AudienceCounts, QueryError> {
    let catalog = scan_catalog(client, project_id).await?;
    let query = ListQuery {
        list: BuiltInList::All,
        search: None,
        sort: None,
        direction: "asc".to_owned(),
    };
    let mut counts = AudienceCounts {
        total_customers: 0,
        active_subscriptions: 0,
        active_trials: 0,
        total_revenue: 0.0,
    };
    let mut after: Option<String> = None;
    loop {
        let page = id_page(client, project_id, now, &query, after.as_deref(), PAGE_SIZE).await?;
        if page.is_empty() {
            break;
        }
        let views = customer_views(client, &page, now, &catalog).await?;
        for view in &views {
            if !matches(&view.context) {
                continue;
            }
            counts.total_customers += 1;
            if view.context.status == "active" {
                counts.active_subscriptions += 1;
            }
            if view.context.status == "trialing" {
                counts.active_trials += 1;
            }
            counts.total_revenue += view.context.total_spent;
        }
        after = page.last().map(|customer| customer.id.clone());
        if i64::try_from(page.len()).unwrap_or(0) < PAGE_SIZE {
            break;
        }
    }
    counts.total_revenue = round2(counts.total_revenue);
    Ok(counts)
}

/// One `audience_member` of the preview (`firstMatches`' first ten).
#[derive(Debug, Clone, PartialEq)]
pub struct AudienceMember {
    pub app_user_id: String,
    pub app_uuid: String,
    pub email: Option<String>,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub status: String,
    pub total_spent: f64,
    pub latest_product: Option<String>,
}

/// The first `n` customers, most recently seen first, that match (`firstMatches`): a sample reads
/// at most [`SAMPLE_PAGES`] pages so a rare audience never walks a large project in a request.
pub async fn sample_audience(
    client: &Client,
    project_id: &str,
    now: DateTime<Utc>,
    matches: &(dyn Fn(&ScanContext) -> bool + Sync),
    n: usize,
) -> Result<Vec<AudienceMember>, QueryError> {
    let catalog = scan_catalog(client, project_id).await?;
    let query = ListQuery {
        list: BuiltInList::All,
        search: None,
        sort: None,
        direction: "asc".to_owned(),
    };
    let mut out: Vec<AudienceMember> = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..SAMPLE_PAGES {
        if out.len() >= n {
            break;
        }
        let Some(page) = ordered_page(
            client,
            project_id,
            now,
            &query,
            cursor.as_deref(),
            PAGE_SIZE,
        )
        .await?
        else {
            break;
        };
        if page.is_empty() {
            break;
        }
        let views = customer_views(client, &page, now, &catalog).await?;
        for view in &views {
            if out.len() >= n {
                break;
            }
            if matches(&view.context) {
                out.push(AudienceMember {
                    app_user_id: view.customer.original_app_user_id.clone(),
                    app_uuid: view.customer.id.clone(),
                    email: email_of(&view.data),
                    first_seen_at: view.customer.first_seen.timestamp_millis(),
                    last_seen_at: view.customer.last_seen.timestamp_millis(),
                    status: view.context.status.to_owned(),
                    total_spent: view.context.total_spent,
                    latest_product: view.context.latest_product.clone(),
                });
            }
        }
        if i64::try_from(page.len()).unwrap_or(0) < PAGE_SIZE {
            break;
        }
        cursor = page.last().map(|customer| customer.id.clone());
    }
    Ok(out)
}
/// One scanned customer with the members the lifecycle routes read (support summaries and win-back
/// candidates). The context is the same one the Customers list and the audience conditions use.
#[derive(Debug, Clone)]
pub struct ScanCustomer {
    pub customer: CustomerFullRow,
    pub aliases: Vec<String>,
    pub attributes: BTreeMap<String, Option<String>>,
    pub subscriptions: Vec<crate::models::SubscriptionRow>,
    pub non_subscriptions: Vec<crate::models::NonSubscriptionRow>,
    pub context: ScanContext,
}

impl ScanContext {
    /// The customer's subscription status (`active`, `trialing`, `expired`, …).
    pub fn status(&self) -> &'static str {
        self.status
    }

    /// The entitlement identifiers this customer holds right now, sorted.
    pub fn active_entitlements(&self) -> &[String] {
        &self.active_entitlements
    }

    /// Everything the customer spent, in USD.
    pub fn total_spent(&self) -> f64 {
        self.total_spent
    }
}

impl ScanCustomer {
    /// `data.attributes.$email`.
    pub fn email(&self) -> Option<&str> {
        self.attributes
            .get("$email")
            .and_then(|value| value.as_deref())
            .map(str::trim)
            .filter(|email| !email.is_empty())
    }

    /// `data.aliases.find((x) => !x.startsWith("$RCAnonymousID:")) ?? originalAppUserId`.
    pub fn display_app_user_id(&self) -> String {
        self.aliases
            .iter()
            .find(|alias| !alias.starts_with(ANON))
            .cloned()
            .unwrap_or_else(|| self.customer.original_app_user_id.clone())
    }
}

/// One customer's scan row (a support summary or one preview lookup).
pub async fn scan_one(
    client: &Client,
    project_id: &str,
    customer: &CustomerFullRow,
    now: DateTime<Utc>,
) -> Result<ScanCustomer, QueryError> {
    let catalog = scan_catalog(client, project_id).await?;
    let mut views = customer_views(client, std::slice::from_ref(customer), now, &catalog).await?;
    let view = views.remove(0);
    Ok(ScanCustomer {
        customer: view.customer,
        aliases: view.data.aliases,
        attributes: view.data.attributes,
        subscriptions: view.data.subs,
        non_subscriptions: view.data.ones,
        context: view.context,
    })
}

/// One page of every customer of a project, in id order, with the data a win-back candidate or a
/// support summary reads.
pub async fn scan_page(
    client: &Client,
    project_id: &str,
    now: DateTime<Utc>,
    after: Option<&str>,
    limit: i64,
) -> Result<Vec<ScanCustomer>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {CUSTOMER_FULL_COLUMNS} from customers c \
                 where c.project_id = $1 and ($2::text is null or c.id > $2) \
                 order by c.id limit $3"
            ),
            &[&project_id, &after, &limit],
        )
        .await?;
    let page: Vec<CustomerFullRow> = rows.iter().map(customer_full_from_row).collect();
    if page.is_empty() {
        return Ok(Vec::new());
    }
    let catalog = scan_catalog(client, project_id).await?;
    let views = customer_views(client, &page, now, &catalog).await?;
    Ok(views
        .into_iter()
        .map(|view| ScanCustomer {
            customer: view.customer,
            aliases: view.data.aliases,
            attributes: view.data.attributes,
            subscriptions: view.data.subs,
            non_subscriptions: view.data.ones,
            context: view.context,
        })
        .collect())
}

/// One page of a list's customers in id order after `after` (the built-in list and search are
/// applied in SQL, like `contextPages` with a list filter), with their scan data: the page a stored
/// `customer_list` count reads in the tick.
pub async fn scan_list_page(
    client: &Client,
    project_id: &str,
    now: DateTime<Utc>,
    query: &ListQuery,
    after: Option<&str>,
    limit: i64,
) -> Result<Vec<ScanCustomer>, QueryError> {
    let page = id_page(client, project_id, now, query, after, limit).await?;
    if page.is_empty() {
        return Ok(Vec::new());
    }
    let catalog = scan_catalog(client, project_id).await?;
    let views = customer_views(client, &page, now, &catalog).await?;
    Ok(views
        .into_iter()
        .map(|view| ScanCustomer {
            customer: view.customer,
            aliases: view.data.aliases,
            attributes: view.data.attributes,
            subscriptions: view.data.subs,
            non_subscriptions: view.data.ones,
            context: view.context,
        })
        .collect())
}

/// `customerCount` in `services/customer-scan.ts`: every customer of the project.
pub async fn customer_count(client: &Client, project_id: &str) -> Result<i64, QueryError> {
    let row = client
        .query_one(
            "select count(*) as n from customers c where c.project_id = $1",
            &[&project_id],
        )
        .await?;
    Ok(row.get::<_, i64>("n"))
}

/// `setAttributes`'s one-key upsert (`POST …/customers`): newest timestamp wins, and the value is
/// already normalised (`""` became `NULL`).
pub async fn upsert_customer_attribute(
    client: &Client,
    customer_id: &str,
    key: &str,
    value: Option<&str>,
    updated_at_ms: i64,
) -> Result<(), QueryError> {
    client
        .execute(
            "insert into customer_attributes (customer_id, key, value, updated_at_ms) \
             values ($1, $2, $3, $4) \
             on conflict (customer_id, key) do update \
               set value = excluded.value, updated_at_ms = excluded.updated_at_ms \
             where customer_attributes.updated_at_ms <= excluded.updated_at_ms",
            &[&customer_id, &key, &value, &updated_at_ms],
        )
        .await?;
    Ok(())
}

/// `APPLE_SEARCH_ADS` in `packages/core/src/attribution.ts`.
const APPLE_SEARCH_ADS: &str = "Apple Search Ads";

/// The reserved attribute keys that rebuild a customer's attribution row (`ATTRIBUTION_SOURCE_KEYS`
/// in `packages/core/src/attribution.ts`).
pub const ATTRIBUTION_KEYS: [&str; 14] = [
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

/// The attribution partners' device ids, as stored in `partner_ids`.
const PARTNER_ID_KEYS: [(&str, &str); 7] = [
    ("$appsflyerId", "appsflyer_id"),
    ("$adjustId", "adjust_id"),
    ("$branchId", "branch_id"),
    ("$kochavaDeviceId", "kochava_device_id"),
    ("$singularDeviceId", "singular_device_id"),
    ("$tenjinId", "tenjin_id"),
    ("$airbridgeDeviceId", "airbridge_device_id"),
];

/// `isAttributionKey`.
pub fn is_attribution_key(key: &str) -> bool {
    ATTRIBUTION_KEYS.contains(&key) || PARTNER_ID_KEYS.iter().any(|(name, _)| *name == key)
}

/// `clean` in `attributionFromAttributes`: trimmed, at most 200 UTF-16 units, empty is null.
fn clean_attribution(value: Option<&String>) -> Option<String> {
    let text = value?.trim();
    if text.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut units = 0usize;
    for ch in text.chars() {
        let width = ch.len_utf16();
        if units + width > 200 {
            break;
        }
        out.push(ch);
        units += width;
    }
    Some(out)
}

/// `attributionFromAttributes`: the row a customer's reserved attributes describe, or null.
fn attribution_row(
    attributes: &BTreeMap<String, Option<String>>,
    campaigns: &BTreeMap<String, String>,
    ad_groups: &BTreeMap<String, String>,
) -> Option<Vec<Option<String>>> {
    let a = |key: &str| clean_attribution(attributes.get(key).and_then(Option::as_ref));
    let campaign_id = a("$appleAdsCampaignId");
    let ad_group_id = a("$appleAdsAdGroupId");
    let keyword_id = a("$appleAdsKeywordId");
    let ad_id = a("$appleAdsAdId");
    let apple =
        campaign_id.is_some() || ad_group_id.is_some() || keyword_id.is_some() || ad_id.is_some();
    let named = |id: &Option<String>, names: &BTreeMap<String, String>| {
        id.as_ref()
            .and_then(|id| names.get(id).cloned())
            .and_then(|name| clean_attribution(Some(&name)))
    };
    let pick = |set: Option<String>, id: Option<String>, names: &BTreeMap<String, String>| {
        let name = named(&id, names);
        if let Some(name) = name
            && (set.is_none() || set == id)
        {
            return Some(name);
        }
        set.or(id)
    };
    let media_source = a("$mediaSource").or_else(|| apple.then(|| APPLE_SEARCH_ADS.to_owned()));
    let campaign = pick(a("$campaign"), campaign_id.clone(), campaigns);
    let ad_group = pick(a("$adGroup"), ad_group_id.clone(), ad_groups);
    let ad = a("$ad").or_else(|| ad_id.clone());
    let keyword = a("$keyword").or_else(|| keyword_id.clone());
    let row = vec![
        media_source,
        campaign,
        campaign_id,
        ad_group,
        ad_group_id,
        ad,
        ad_id,
        keyword,
        keyword_id,
        a("$creative"),
        a("$claimType"),
        a("$conversionType"),
        a("$appleAdsCountryOrRegion").map(|country| country.to_uppercase()),
    ];
    let mut partners: Vec<(String, String)> = Vec::new();
    for (key, field) in PARTNER_ID_KEYS {
        if let Some(value) = a(key) {
            partners.push((field.to_owned(), value));
        }
    }
    if row.iter().all(Option::is_none) && partners.is_empty() {
        return None;
    }
    Some(row)
}

/// `syncCustomerAttribution` for a customer whose project is read from its row (a missing
/// customer is left alone).
pub async fn sync_attribution_of(
    client: &Client,
    customer_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    let Some(row) = client
        .query_opt(
            "select project_id from customers where id = $1",
            &[&customer_id],
        )
        .await?
    else {
        return Ok(());
    };
    let project_id: String = row.get("project_id");
    sync_customer_attribution(client, &project_id, customer_id, now).await
}

/// `setAttributes`' tail: the `customer_attribution` row is rebuilt when an attribution key was
/// written.
pub async fn sync_attribution_after_write<'a>(
    client: &Client,
    customer_id: &str,
    keys: impl IntoIterator<Item = &'a str>,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    if keys.into_iter().any(is_attribution_key) {
        sync_attribution_of(client, customer_id, now).await?;
    }
    Ok(())
}

/// `syncCustomerAttribution` (`apps/server/src/repo/attribution.ts`): rebuilds the customer's
/// `customer_attribution` row from the reserved attributes, deleting it when nothing is left. The
/// Apple Search Ads names come from the project's connection, when it has loaded any.
pub async fn sync_customer_attribution(
    client: &Client,
    project_id: &str,
    customer_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    let mut keys: Vec<String> = ATTRIBUTION_KEYS
        .iter()
        .map(|key| (*key).to_owned())
        .chain(PARTNER_ID_KEYS.iter().map(|(key, _)| (*key).to_owned()))
        .collect();
    keys.sort();
    let rows = client
        .query(
            "select key, value from customer_attributes \
             where customer_id = $1 and key = any($2::text[])",
            &[&customer_id, &keys],
        )
        .await?;
    let attributes: BTreeMap<String, Option<String>> = rows
        .iter()
        .map(|row| {
            (
                row.get::<_, String>("key"),
                row.get::<_, Option<String>>("value"),
            )
        })
        .collect();
    let names = client
        .query_opt(
            "select settings from integrations where project_id = $1 and kind = 'apple_search_ads' \
             order by created_at limit 1",
            &[&project_id],
        )
        .await?;
    let settings = names
        .as_ref()
        .and_then(|row| row.get::<_, Option<Value>>("settings"))
        .unwrap_or(Value::Null);
    let names = settings.get("names").cloned().unwrap_or(Value::Null);
    let map_of = |field: &str| -> BTreeMap<String, String> {
        names
            .get(field)
            .and_then(Value::as_object)
            .map(|object| {
                object
                    .iter()
                    .filter_map(|(key, value)| {
                        value.as_str().map(|value| (key.clone(), value.to_owned()))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let row = attribution_row(&attributes, &map_of("campaigns"), &map_of("ad_groups"));
    let Some(values) = row else {
        client
            .execute(
                "delete from customer_attribution where customer_id = $1",
                &[&customer_id],
            )
            .await?;
        return Ok(());
    };
    let partner_ids: Value = {
        let mut object = serde_json::Map::new();
        for (key, field) in PARTNER_ID_KEYS {
            if let Some(value) = clean_attribution(attributes.get(key).and_then(Option::as_ref)) {
                object.insert(field.to_owned(), Value::String(value));
            }
        }
        Value::Object(object)
    };
    client
        .execute(
            "insert into customer_attribution (customer_id, project_id, media_source, campaign, \
               campaign_id, ad_group, ad_group_id, ad, ad_id, keyword, keyword_id, creative, \
               claim_type, conversion_type, attribution_country, partner_ids, updated_at) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
               $16::jsonb, $17) \
             on conflict (customer_id) do update set project_id = excluded.project_id, \
               media_source = excluded.media_source, campaign = excluded.campaign, \
               campaign_id = excluded.campaign_id, ad_group = excluded.ad_group, \
               ad_group_id = excluded.ad_group_id, ad = excluded.ad, ad_id = excluded.ad_id, \
               keyword = excluded.keyword, keyword_id = excluded.keyword_id, \
               creative = excluded.creative, claim_type = excluded.claim_type, \
               conversion_type = excluded.conversion_type, \
               attribution_country = excluded.attribution_country, \
               partner_ids = excluded.partner_ids, updated_at = excluded.updated_at",
            &[
                &customer_id,
                &project_id,
                &values[0],
                &values[1],
                &values[2],
                &values[3],
                &values[4],
                &values[5],
                &values[6],
                &values[7],
                &values[8],
                &values[9],
                &values[10],
                &values[11],
                &values[12],
                &partner_ids,
                &now,
            ],
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_list_names_round_trip() {
        for list in BuiltInList::ALL {
            assert_eq!(BuiltInList::parse(list.as_str()), Some(list));
        }
        assert_eq!(BuiltInList::parse("audience_1"), None);
        assert_eq!(BuiltInList::parse(""), None);
    }

    #[test]
    fn filter_sql_matches_the_typescript_conditions() {
        let all = filter_sql(BuiltInList::All);
        assert!(all.starts_with("c.project_id = $1"));
        assert!(all.contains("$3::text IS NULL"));
        assert!(!all.contains("subscriptions s WHERE s.customer_id = c.id AND s.store"));
        let active = filter_sql(BuiltInList::Active);
        assert!(active.contains("s.refunded_at IS NULL AND (s.expires_date IS NULL"));
        let expired = filter_sql(BuiltInList::Expired);
        assert!(expired.contains("EXISTS (SELECT 1 FROM subscriptions s"));
        assert!(expired.contains("NOT EXISTS (SELECT 1 FROM subscriptions s"));
        let sandbox = filter_sql(BuiltInList::Sandbox);
        assert!(sandbox.contains("s.is_sandbox"));
        assert!(sandbox.contains("non_subscriptions o"));
        let non_subscription = filter_sql(BuiltInList::NonSubscription);
        assert!(non_subscription.contains("NOT o.is_sandbox"));
    }

    #[test]
    fn display_id_prefers_the_original_then_the_smallest_alias() {
        assert_eq!(display_id("user_1", &[]), "user_1");
        assert_eq!(
            display_id(
                "$RCAnonymousID:000",
                &[
                    "zed".to_owned(),
                    "abc".to_owned(),
                    "$RCAnonymousID:111".to_owned()
                ]
            ),
            "abc"
        );
        assert_eq!(
            display_id("$RCAnonymousID:000", &["$RCAnonymousID:111".to_owned()]),
            "$RCAnonymousID:000"
        );
    }

    #[test]
    fn round_two_matches_javascript_half_up() {
        // The binary value decides, exactly like `Math.round(1.015 * 100) / 100` in JavaScript.
        assert_eq!(round2(1.005), 1.0);
        assert_eq!(round2(1.015), 1.01);
        assert_eq!(round2(2.675), 2.68);
        assert_eq!(round2(-1.005), -1.0);
        assert_eq!(round2(-1.015), -1.01);
        assert_eq!(round2(1.125), 1.13);
        assert_eq!(round2(0.0), 0.0);
    }

    #[test]
    fn sort_sql_covers_every_key() {
        for key in [
            None,
            Some("last_seen_at"),
            Some("first_seen_at"),
            Some("spent_in_usd"),
            Some("id"),
            Some("subscription_status"),
            Some("auto_renewal_status"),
        ] {
            let (nk, k) = sort_sql(key);
            assert!(!k.is_empty(), "{key:?}");
            assert!(!nk.is_empty(), "{key:?}");
        }
        assert_eq!(sort_sql(None).1, "c.last_seen");
        assert!(sort_sql(Some("auto_renewal_status")).0.contains("IS NULL"));
    }
}
