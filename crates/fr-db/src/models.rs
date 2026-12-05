//! Typed rows and queries for the SDK slice (customer info and identity).
//!
//! The columns mirror `packages/db/src/schema.ts` exactly: `timestamptz` becomes
//! [`chrono::DateTime<Utc>`], `double precision` becomes `f64` and `jsonb` becomes
//! [`serde_json::Value`] (or a typed value parsed from it). Rows are the database shape, not the domain
//! shape: the adapter in `fr-api` maps them onto `fr-core` types, exactly like
//! `apps/server/src/repo/customers.ts`'s `subRowToDomain` and `nonSubRowToDomain`.
//!
//! Everything here takes a [`Client`] so the caller owns the client (one per request; on Workers it
//! is the D1 binding). The writing queries are [`get_or_create_customer`] (the first
//! request of an app user id), [`insert_alias`] and [`merge_customers`] (logIn/alias identity
//! changes) and [`touch_customer`] (the request's last-seen bookkeeping), exactly like the
//! TypeScript `getOrCreateCustomer`, `identify`, `mergeCustomers` and `touch`.

use std::collections::BTreeMap;

use crate::db::Row;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::client::Client;

use crate::db::{Executor, Statement, Value as DbValue};
/// A query failure: the socket, or a column whose value the typed row cannot represent.
#[derive(Debug, thiserror::Error)]
pub enum QueryError {
    /// The neutral database error: what the ported statements answer on both backends.
    #[error("database: {0}")]
    Database(#[from] crate::db::DbError),
    #[error("{table}.{column} is not the expected JSON value: {source}")]
    Json {
        table: &'static str,
        column: &'static str,
        #[source]
        source: serde_json::Error,
    },
    /// A stored value the core's types cannot represent, like the TypeScript's
    /// `unrepresentable` error: the request answers 500.
    #[error("{table}.{column} holds a value this server cannot represent: {value:?}")]
    Unrepresentable {
        table: &'static str,
        column: &'static str,
        value: String,
    },
    /// A stored base64 column (an `archive_blobs` payload) that does not decode.
    #[error("{table}.{column} is not valid base64: {message}")]
    Base64 {
        table: &'static str,
        column: &'static str,
        message: String,
    },
    /// An archive bucket (R2, S3 or the disk) refused a call. The message never includes a
    /// credential, only the status and the key.
    #[error("archive store: {message}")]
    Store { message: String },
}

impl From<Unrepresentable> for QueryError {
    fn from(error: Unrepresentable) -> Self {
        QueryError::Unrepresentable {
            table: error.table,
            column: error.column,
            value: error.value,
        }
    }
}

/// A unique violation (SQLSTATE 23505 in the neutral error), the `isUniqueViolation` guard of the
/// TypeScript.
pub fn is_unique_violation(error: &QueryError) -> bool {
    match error {
        QueryError::Database(error) => error.is_unique_violation(),
        _ => false,
    }
}

/// Lowercase hex SHA-256, the form `api_keys.hash` stores (`services/auth.ts`'s `sha256Hex`).
pub fn sha256_hex(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(value.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// One row of `apps` (`publicKey` is what the SDK sends as its API key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRow {
    pub id: String,
    pub project_id: String,
    pub public_key: String,
    pub app_type: String,
    pub name: String,
}

/// One row of `api_keys`: a secret key is stored only as its hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeyRow {
    pub id: String,
    pub project_id: String,
    pub hash: String,
    pub permissions: Vec<String>,
}

/// One row of `customers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerRow {
    pub id: String,
    pub project_id: String,
    pub original_app_user_id: String,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    pub original_application_version: Option<String>,
    pub original_purchase_date: Option<DateTime<Utc>>,
}

/// One row of `customer_attributes`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerAttributeRow {
    pub key: String,
    pub value: Option<String>,
    pub updated_at_ms: i64,
}

/// One row of `subscriptions`, as `loadState` and the purchase pipeline read it.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionRow {
    pub id: String,
    pub customer_id: String,
    pub app_id: Option<String>,
    pub store_key: String,
    pub product_identifier: String,
    pub product_plan_identifier: Option<String>,
    pub store: String,
    pub is_sandbox: bool,
    pub purchase_date: DateTime<Utc>,
    pub original_purchase_date: DateTime<Utc>,
    pub expires_date: Option<DateTime<Utc>>,
    pub period_type: String,
    pub ownership_type: String,
    pub unsubscribe_detected_at: Option<DateTime<Utc>>,
    pub billing_issues_detected_at: Option<DateTime<Utc>>,
    pub grace_period_expires_date: Option<DateTime<Utc>>,
    pub refunded_at: Option<DateTime<Utc>>,
    pub auto_resume_date: Option<DateTime<Utc>>,
    pub store_transaction_id: Option<String>,
    pub original_transaction_id: Option<String>,
    pub price_amount: Option<f64>,
    pub price_currency: Option<String>,
    pub price_usd: Option<f64>,
    pub country_code: Option<String>,
    pub entitlement_identifier: Option<String>,
    pub auto_renew_product_id: Option<String>,
    pub cancel_reason: Option<String>,
    pub price_increase_status: Option<String>,
    pub cancel_survey_reason: Option<String>,
    pub presented_offering_id: Option<String>,
    pub expired_event_at: Option<DateTime<Utc>>,
    pub offer_type: Option<String>,
    pub offer_id: Option<String>,
}

/// One row of `non_subscriptions`.
#[derive(Debug, Clone, PartialEq)]
pub struct NonSubscriptionRow {
    pub id: String,
    pub customer_id: String,
    pub app_id: Option<String>,
    pub product_identifier: String,
    pub store: String,
    pub is_sandbox: bool,
    pub purchase_date: DateTime<Utc>,
    pub store_transaction_id: String,
    pub is_consumable: bool,
    pub refunded_at: Option<DateTime<Utc>>,
    pub price_amount: Option<f64>,
    pub price_currency: Option<String>,
    pub price_usd: Option<f64>,
    pub country_code: Option<String>,
    pub presented_offering_id: Option<String>,
}

/// The app whose `public_key` the SDK sent.
pub async fn app_by_public_key(
    client: &Client,
    public_key: &str,
) -> Result<Option<AppRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, public_key, type, name from apps where public_key = $1 limit 1",
            &[&public_key],
        )
        .await?;
    Ok(row.map(|row| AppRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        public_key: row.get("public_key"),
        app_type: row.get("type"),
        name: row.get("name"),
    }))
}

/// One `subscriber_tokens` row with the app it was issued for (`resolveKey`'s join).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriberTokenRow {
    /// The token's own project (`row.t.projectId`), which the TypeScript answers with.
    pub project_id: String,
    pub app_user_id: String,
    pub expires_at: DateTime<Utc>,
    pub app: AppRow,
}

/// The subscriber token (`frat_…` or an Auth access JWT) with this SHA-256 hash, joined to its app.
/// A token whose app is gone is unknown, like the TypeScript's inner join.
pub async fn subscriber_token_by_hash(
    client: &Client,
    hash: &str,
) -> Result<Option<SubscriberTokenRow>, QueryError> {
    let row = client
        .query_opt(
            "select t.project_id as token_project_id, t.app_user_id, t.expires_at, a.id, \
             a.project_id, a.public_key, a.type, a.name \
             from subscriber_tokens t join apps a on a.id = t.app_id \
             where t.hash = $1 limit 1",
            &[&hash],
        )
        .await?;
    Ok(row.map(|row| SubscriberTokenRow {
        project_id: row.get("token_project_id"),
        app_user_id: row.get("app_user_id"),
        expires_at: row.get("expires_at"),
        app: AppRow {
            id: row.get("id"),
            project_id: row.get("project_id"),
            public_key: row.get("public_key"),
            app_type: row.get("type"),
            name: row.get("name"),
        },
    }))
}

/// The secret key with this SHA-256 hash.
pub async fn api_key_by_hash(client: &Client, hash: &str) -> Result<Option<ApiKeyRow>, QueryError> {
    let row = client
        .query_opt(
            "select id, project_id, hash, permissions from api_keys where hash = $1 limit 1",
            &[&hash],
        )
        .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let permissions: Value = row.get("permissions");
    let permissions =
        serde_json::from_value::<Vec<String>>(permissions).map_err(|source| QueryError::Json {
            table: "api_keys",
            column: "permissions",
            source,
        })?;
    Ok(Some(ApiKeyRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        hash: row.get("hash"),
        permissions,
    }))
}

const CUSTOMER_COLUMNS: &str = "id, project_id, original_app_user_id, first_seen, last_seen, \
                                original_application_version, original_purchase_date";
const CUSTOMER_COLUMNS_QUALIFIED: &str = "c.id, c.project_id, c.original_app_user_id, c.first_seen, \
                                          c.last_seen, c.original_application_version, \
                                          c.original_purchase_date";

fn customer_from_row(row: &Row) -> CustomerRow {
    CustomerRow {
        id: row.get("id"),
        project_id: row.get("project_id"),
        original_app_user_id: row.get("original_app_user_id"),
        first_seen: row.get("first_seen"),
        last_seen: row.get("last_seen"),
        original_application_version: row.get("original_application_version"),
        original_purchase_date: row.get("original_purchase_date"),
    }
}

/// The customer an app user id names, through its alias or its original id.
///
/// The TypeScript `findCustomer` only looks at `customer_aliases` (the original id is an alias too);
/// imports can leave a `customers` row without one, so this also accepts the original id. An alias
/// match wins when both exist, and the order is deterministic.
pub async fn customer_for_app_user_id(
    client: &Client,
    project_id: &str,
    app_user_id: &str,
) -> Result<Option<CustomerRow>, QueryError> {
    let sql = format!(
        "select {CUSTOMER_COLUMNS} from customers c \
         where project_id = $1 and ( \
             original_app_user_id = $2 or exists ( \
                 select 1 from customer_aliases a \
                 where a.project_id = $1 and a.app_user_id = $2 and a.customer_id = c.id \
             ) \
         ) \
         order by (original_app_user_id = $2) asc, first_seen asc, id asc \
         limit 1"
    );
    let row = client.query_opt(&sql, &[&project_id, &app_user_id]).await?;
    Ok(row.as_ref().map(customer_from_row))
}

/// `findCustomer` in `apps/server/src/repo/customers.ts`: the customer an app user id points at.
///
/// Only `customer_aliases` is read (the original id is written as an alias when a customer is created),
/// exactly like the TypeScript query. Use [`customer_for_app_user_id`] when import rows without an alias
/// must also be found.
pub async fn find_customer(
    client: &Client,
    project_id: &str,
    app_user_id: &str,
) -> Result<Option<CustomerRow>, QueryError> {
    let sql = format!(
        "select {CUSTOMER_COLUMNS_QUALIFIED} from customer_aliases a \
         join customers c on c.id = a.customer_id \
         where a.project_id = $1 and a.app_user_id = $2 limit 1"
    );
    let row = client.query_opt(&sql, &[&project_id, &app_user_id]).await?;
    Ok(row.as_ref().map(customer_from_row))
}

/// The customer with this id (`customers` reloaded after a purchase pipeline run).
pub async fn customer_by_id(
    client: &Client,
    customer_id: &str,
) -> Result<Option<CustomerRow>, QueryError> {
    let sql = format!("select {CUSTOMER_COLUMNS} from customers where id = $1 limit 1");
    let row = client.query_opt(&sql, &[&customer_id]).await?;
    Ok(row.as_ref().map(customer_from_row))
}

/// `aliasesOf` in `apps/server/src/repo/customers.ts`: every app user id that points at a customer.
pub async fn aliases_of(client: &Client, customer_id: &str) -> Result<Vec<String>, QueryError> {
    let rows = client
        .query(
            "select app_user_id from customer_aliases where customer_id = $1 \
             order by app_user_id",
            &[&customer_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| row.get::<_, String>("app_user_id"))
        .collect())
}

/// Adds an app user id to a customer, reporting whether this call added it.
///
/// `identify` in `apps/server/src/repo/customers.ts` uses the insert's `returning` to tell a
/// concurrent logIn that added the alias first (`false`) from the call that owns the alias (`true`);
/// only the owner records the SUBSCRIBER_ALIAS event.
pub async fn insert_alias(
    client: &Client,
    project_id: &str,
    app_user_id: &str,
    customer_id: &str,
    now: DateTime<Utc>,
) -> Result<bool, QueryError> {
    let rows = client
        .query(
            "insert into customer_aliases (project_id, app_user_id, customer_id, created_at) \
             values ($1, $2, $3, $4) on conflict do nothing returning app_user_id",
            &[&project_id, &app_user_id, &customer_id, &now],
        )
        .await?;
    Ok(!rows.is_empty())
}

/// The clamp at zero: Postgres's `greatest`, SQLite's two-argument scalar `max`.
///
/// SQLite has no `greatest`, and its `max` is only the scalar function with two arguments (one
/// argument is the aggregate), so a statement that clamps a balance is written once per backend.
const CLAMP: &str = "max";

/// The per-code balance delta of a merge, shared by the two statements that sum the balances: the
/// source's balance minus the amount of every `(code, source_key)` grant the surviving customer
/// already holds, so the same grant (the same store transaction, the same Idempotency-Key) is
/// counted once.
///
/// `dup` is the duplicated grants. `delta` is one row per code that must move: every code the source
/// has a balance for, plus a code that only has duplicated ledger rows (the TypeScript arithmetic
/// subtracts the duplicate from a zero balance, which clamps to zero, so the survivor gets a zero
/// row rather than nothing).
const MERGE_CURRENCY_DELTA: &str = "with dup as ( \
     select t.code as code, sum(t.amount) as amount \
     from virtual_currency_transactions t \
     where t.customer_id = $1 and t.source_key is not null \
       and exists (select 1 from virtual_currency_transactions s \
                   where s.customer_id = $2 and s.code = t.code and s.source_key = t.source_key) \
     group by t.code \
 ), delta as ( \
     select b.code as code, b.balance - coalesce(dup.amount, 0) as delta \
     from virtual_currency_balances b left join dup on dup.code = b.code \
     where b.customer_id = $1 \
     union all \
     select dup.code as code, -dup.amount as delta from dup \
     where dup.code not in (select code from virtual_currency_balances where customer_id = $1) \
 ) ";

/// Moves everything from `from_id` into `into_id` and deletes `from_id`, like `mergeCustomers`.
///
/// One [`Executor::batch`]: D1 rejects `BEGIN`/`COMMIT`, and a merge that stops halfway would leave
/// currency added to `into_id` that a retry adds again. Every table `mergeInto` names is moved; the
/// one side effect that is not a move, `syncCustomerAttribution` (the derived
/// `customer_attribution` row), runs after the batch when the source brought attribution
/// attributes the survivor lacked.
///
/// The order inside the batch is load-bearing:
/// 1. the currency balances are summed while the duplicated grants still exist (the delta subtracts
///    them), existing rows first, then the codes the survivor lacks;
/// 2. the duplicated grants are dropped and the rest of the ledger moves, then the source's balance
///    rows go;
/// 3. the plain `customer_id` tables move, the win-back and experiment collisions are resolved, the
///    activity days are unioned and the attributes the survivor lacks are copied;
/// 4. the source customer is deleted, which cascades what is left.
pub async fn merge_customers(
    client: &Client,
    from_id: &str,
    into_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    if from_id == into_id {
        return Ok(());
    }
    // `fromAttrs.some((a) => isAttributionKey(a.key) && !have.has(a.key))`, read before the move.
    let brings_attribution = client
        .query(
            "select key from customer_attributes where customer_id = $1 and key not in \
             (select key from customer_attributes where customer_id = $2)",
            &[&from_id, &into_id],
        )
        .await?
        .iter()
        .any(|row| crate::customers::is_attribution_key(&row.get::<_, String>("key")));
    let from = || DbValue::Text(from_id.to_owned());
    let into = || DbValue::Text(into_id.to_owned());
    let pair = || [from(), into()];
    let mut statements: Vec<Statement> = Vec::new();

    // `mergeCurrency`: add the source's balance minus its duplicate grants to the survivor's row.
    statements.push(Statement::new(
        format!(
            "{MERGE_CURRENCY_DELTA} update virtual_currency_balances \
             set balance = {CLAMP}(0, balance + delta.delta) \
             from delta \
             where virtual_currency_balances.customer_id = $2 \
               and virtual_currency_balances.code = delta.code"
        ),
        pair(),
    ));
    statements.push(Statement::new(
        format!(
            "{MERGE_CURRENCY_DELTA} insert into virtual_currency_balances \
             (customer_id, code, balance) \
             select $2, delta.code, {CLAMP}(0, delta.delta) from delta \
             where not exists ( \
                 select 1 from virtual_currency_balances b \
                 where b.customer_id = $2 and b.code = delta.code \
             )"
        ),
        pair(),
    ));
    // A grant the survivor already holds stays once: the source's copy is dropped before the move.
    statements.push(Statement::new(
        "delete from virtual_currency_transactions as v \
         where v.customer_id = $1 and v.source_key is not null \
           and exists ( \
               select 1 from virtual_currency_transactions s \
               where s.customer_id = $2 and s.code = v.code and s.source_key = v.source_key \
           )",
        pair(),
    ));
    statements.push(Statement::new(
        "update virtual_currency_transactions set customer_id = $2 where customer_id = $1",
        pair(),
    ));
    statements.push(Statement::new(
        "delete from virtual_currency_balances where customer_id = $1",
        [from()],
    ));

    // Tables whose `customer_id` is a plain reference.
    for table in [
        "support_tickets",
        "refund_requests",
        "recovery_cases",
        "ad_reward_verifications",
        "customer_aliases",
        "subscriptions",
        "non_subscriptions",
        "transactions",
        "events",
        "sdk_events",
    ] {
        statements.push(Statement::new(
            format!("update {table} set customer_id = $2 where customer_id = $1"),
            pair(),
        ));
    }

    // A win-back email is sent once per campaign: where both customers got the same campaign, the
    // surviving customer's row stays and the other is detached (`on delete set null` would do it
    // through the final delete; this way the outcome does not depend on cascade order).
    statements.push(Statement::new(
        "update winback_sends set customer_id = null where customer_id = $1 \
         and campaign_id in (select campaign_id from winback_sends where customer_id = $2)",
        pair(),
    ));
    statements.push(Statement::new(
        "update winback_sends set customer_id = $2 where customer_id = $1",
        pair(),
    ));
    // An experiment keeps one variant per customer: the surviving customer's enrollment wins and
    // the source's is dropped (`on delete cascade` would remove it with the customer).
    statements.push(Statement::new(
        "delete from experiment_enrollments where customer_id = $1 \
         and experiment_id in \
             (select experiment_id from experiment_enrollments where customer_id = $2)",
        pair(),
    ));
    statements.push(Statement::new(
        "update experiment_enrollments set customer_id = $2 where customer_id = $1",
        pair(),
    ));
    // Active-customer days are a set: insert the missing ones, then drop the moved customer's rows
    // with the final delete (the primary key is (customer_id, day)).
    statements.push(Statement::new(
        "insert into customer_activity (project_id, customer_id, day) \
         select project_id, $2, day from customer_activity where customer_id = $1 \
         on conflict do nothing",
        pair(),
    ));
    // Attributes the surviving customer lacks are copied; its own values stay (the subquery is the
    // survivor's pre-merge keys, so no read is needed before the batch).
    statements.push(Statement::new(
        "insert into customer_attributes (customer_id, key, value, updated_at_ms) \
         select $2, key, value, updated_at_ms from customer_attributes \
         where customer_id = $1 \
           and key not in (select key from customer_attributes where customer_id = $2) \
         on conflict do nothing",
        pair(),
    ));
    // Everything left (attributes, attribution row, activity rows) cascades.
    statements.push(Statement::new(
        "delete from customers where id = $1",
        [from()],
    ));

    client.batch(&statements).await?;
    if brings_attribution {
        crate::customers::sync_attribution_of(client, into_id, now).await?;
    }
    Ok(())
}

/// Attributes, key order, as `loadState` reads them.
pub async fn attributes_for(
    client: &Client,
    customer_id: &str,
) -> Result<Vec<CustomerAttributeRow>, QueryError> {
    let rows = client
        .query(
            "select key, value, updated_at_ms from customer_attributes \
             where customer_id = $1 order by key",
            &[&customer_id],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|row| CustomerAttributeRow {
            key: row.get("key"),
            value: row.get("value"),
            updated_at_ms: row.get("updated_at_ms"),
        })
        .collect())
}

/// One `subscriptions` row from a query that selected every column of [`SUBSCRIPTION_COLUMNS`].
pub(crate) fn subscription_from_row(row: &Row) -> SubscriptionRow {
    SubscriptionRow {
        id: row.get("id"),
        customer_id: row.get("customer_id"),
        app_id: row.get("app_id"),
        store_key: row.get("store_key"),
        product_identifier: row.get("product_identifier"),
        product_plan_identifier: row.get("product_plan_identifier"),
        store: row.get("store"),
        is_sandbox: row.get("is_sandbox"),
        purchase_date: row.get("purchase_date"),
        original_purchase_date: row.get("original_purchase_date"),
        expires_date: row.get("expires_date"),
        period_type: row.get("period_type"),
        ownership_type: row.get("ownership_type"),
        unsubscribe_detected_at: row.get("unsubscribe_detected_at"),
        billing_issues_detected_at: row.get("billing_issues_detected_at"),
        grace_period_expires_date: row.get("grace_period_expires_date"),
        refunded_at: row.get("refunded_at"),
        auto_resume_date: row.get("auto_resume_date"),
        store_transaction_id: row.get("store_transaction_id"),
        original_transaction_id: row.get("original_transaction_id"),
        price_amount: row.get("price_amount"),
        price_currency: row.get("price_currency"),
        price_usd: row.get("price_usd"),
        country_code: row.get("country_code"),
        entitlement_identifier: row.get("entitlement_identifier"),
        auto_renew_product_id: row.get("auto_renew_product_id"),
        cancel_reason: row.get("cancel_reason"),
        price_increase_status: row.get("price_increase_status"),
        cancel_survey_reason: row.get("cancel_survey_reason"),
        presented_offering_id: row.get("presented_offering_id"),
        expired_event_at: row.get("expired_event_at"),
        offer_type: row.get("offer_type"),
        offer_id: row.get("offer_id"),
    }
}

/// The columns [`subscription_from_row`] reads.
pub(crate) const SUBSCRIPTION_COLUMNS: &str = "id, customer_id, app_id, store_key, product_identifier, product_plan_identifier, \
     store, is_sandbox, purchase_date, original_purchase_date, expires_date, period_type, \
     ownership_type, unsubscribe_detected_at, billing_issues_detected_at, \
     grace_period_expires_date, refunded_at, auto_resume_date, \
     store_transaction_id, original_transaction_id, price_amount, price_currency, \
     price_usd, country_code, entitlement_identifier, auto_renew_product_id, \
     cancel_reason, price_increase_status, cancel_survey_reason, \
     presented_offering_id, expired_event_at, offer_type, offer_id";

/// Every subscription chain of a customer, oldest first.
pub async fn subscriptions_for(
    client: &Client,
    customer_id: &str,
) -> Result<Vec<SubscriptionRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {SUBSCRIPTION_COLUMNS} from subscriptions where customer_id = $1 \
                 order by purchase_date, id"
            ),
            &[&customer_id],
        )
        .await?;
    Ok(rows.iter().map(subscription_from_row).collect())
}

/// One `non_subscriptions` row from a query that selected every column of
/// [`NON_SUBSCRIPTION_COLUMNS`].
pub(crate) fn non_subscription_from_row(row: &Row) -> NonSubscriptionRow {
    NonSubscriptionRow {
        id: row.get("id"),
        customer_id: row.get("customer_id"),
        app_id: row.get("app_id"),
        product_identifier: row.get("product_identifier"),
        store: row.get("store"),
        is_sandbox: row.get("is_sandbox"),
        purchase_date: row.get("purchase_date"),
        store_transaction_id: row.get("store_transaction_id"),
        is_consumable: row.get("is_consumable"),
        refunded_at: row.get("refunded_at"),
        price_amount: row.get("price_amount"),
        price_currency: row.get("price_currency"),
        price_usd: row.get("price_usd"),
        country_code: row.get("country_code"),
        presented_offering_id: row.get("presented_offering_id"),
    }
}

/// The columns [`non_subscription_from_row`] reads.
pub(crate) const NON_SUBSCRIPTION_COLUMNS: &str = "id, customer_id, app_id, product_identifier, store, is_sandbox, purchase_date, \
     store_transaction_id, is_consumable, refunded_at, price_amount, price_currency, \
     price_usd, country_code, presented_offering_id";

/// Every one-time purchase of a customer, oldest first (the SDK reads the last array item as latest).
pub async fn non_subscriptions_for(
    client: &Client,
    customer_id: &str,
) -> Result<Vec<NonSubscriptionRow>, QueryError> {
    let rows = client
        .query(
            &format!(
                "select {NON_SUBSCRIPTION_COLUMNS} from non_subscriptions where customer_id = $1 \
                 order by purchase_date, id"
            ),
            &[&customer_id],
        )
        .await?;
    Ok(rows.iter().map(non_subscription_from_row).collect())
}

/// Entitlement lookup key -> store identifiers that unlock it, the inverse of `entitlementMap`
/// (`apps/server/src/repo/catalog.ts`): active entitlements of the project, all apps.
pub async fn entitlement_map(
    client: &Client,
    project_id: &str,
) -> Result<BTreeMap<String, Vec<String>>, QueryError> {
    let rows = client
        .query(
            "select e.lookup_key, p.store_identifier \
             from entitlements e \
             left join entitlement_products ep on ep.entitlement_id = e.id \
             left join products p on p.id = ep.product_id \
             where e.project_id = $1 and e.state = 'active' \
             order by e.lookup_key, p.store_identifier",
            &[&project_id],
        )
        .await?;
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in rows {
        let key: String = row.get("lookup_key");
        let products = map.entry(key).or_default();
        if let Some(store_identifier) = row.get::<_, Option<String>>("store_identifier") {
            products.push(store_identifier);
        }
    }
    Ok(map)
}

/// The customer for an app user id, created (with its alias) when this is the first request.
///
/// Mirrors `getOrCreateCustomer`: the row is inserted first, the alias conflicts on a concurrent
/// first request, and the loser deletes the customer it made so it is not counted twice. The id
/// format keeps the TypeScript `cus_` prefix and sixteen hex characters; the suffix comes from the
/// database's own random source (`randomblob()` on SQLite and D1), so no adapter needs one.
pub async fn get_or_create_customer(
    client: &Client,
    project_id: &str,
    app_user_id: &str,
    now: DateTime<Utc>,
) -> Result<(CustomerRow, bool), QueryError> {
    if let Some(customer) = customer_for_app_user_id(client, project_id, app_user_id).await? {
        return Ok((customer, false));
    }

    let suffix = "substr(lower(hex(randomblob(16))), 1, 16)";
    let sql = format!(
        "insert into customers (id, project_id, original_app_user_id, first_seen, last_seen) \
         values ('cus_' || {suffix}, $1, $2, $3, $3) \
         returning {CUSTOMER_COLUMNS}"
    );
    let row = client
        .query_one(&sql, &[&project_id, &app_user_id, &now])
        .await?;
    let inserted = customer_from_row(&row);

    client
        .execute(
            "insert into customer_aliases (project_id, app_user_id, customer_id, created_at) \
             values ($1, $2, $3, $4) on conflict do nothing",
            &[&project_id, &app_user_id, &inserted.id, &now],
        )
        .await?;

    match customer_for_app_user_id(client, project_id, app_user_id).await? {
        Some(customer) if customer.id == inserted.id => Ok((customer, true)),
        Some(customer) => {
            // A concurrent first request added the alias first: its customer is the real one.
            client
                .execute("delete from customers where id = $1", &[&inserted.id])
                .await?;
            Ok((customer, false))
        }
        None => Ok((inserted, true)),
    }
}

/// `touch()` in `apps/server/src/repo/customers.ts`: advance `last_seen` and record the day in
/// `customer_activity` (repeats are no-ops). The SDK request succeeds even if the bookkeeping fails,
/// like the TypeScript, which catches activity errors.
pub async fn touch_customer(
    client: &Client,
    customer_id: &str,
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    client
        .execute(
            "update customers set last_seen = $1 where id = $2",
            &[&now, &customer_id],
        )
        .await?;
    let day = now.date_naive();
    let _ = client
        .execute(
            "insert into customer_activity (project_id, customer_id, day) \
             select project_id, id, $1::date from customers where id = $2 on conflict do nothing",
            &[&day, &customer_id],
        )
        .await;
    Ok(())
}

// ---- The core's domain types ----------------------------------------------------------------

/// A stored value the core's types cannot represent: `unrepresentable` in the TypeScript mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unrepresentable {
    pub table: &'static str,
    pub column: &'static str,
    pub value: String,
}

/// `price` in `apps/server/src/repo/customers.ts`: an amount and a non-empty currency, else none.
fn price(amount: Option<f64>, currency: Option<&str>) -> Option<fr_core::types::Price> {
    match (amount, currency) {
        (Some(amount), Some(currency)) if !currency.is_empty() => Some(fr_core::types::Price {
            amount,
            currency: currency.to_owned(),
            tax: None,
        }),
        _ => None,
    }
}

/// `subRowToDomain`: an SDK `Subscription` from a row, for the entitlement computation.
pub fn subscription_to_domain(
    row: &SubscriptionRow,
) -> Result<fr_core::types::Subscription, Unrepresentable> {
    use std::str::FromStr;

    let field = |table: &'static str, column: &'static str, value: &str| Unrepresentable {
        table,
        column,
        value: value.to_owned(),
    };
    let store = fr_core::types::Store::from_str(&row.store)
        .map_err(|_| field("subscriptions", "store", &row.store))?;
    let period_type = fr_core::types::PeriodType::from_str(&row.period_type)
        .map_err(|_| field("subscriptions", "period_type", &row.period_type))?;
    let ownership_type = fr_core::types::OwnershipType::from_str(&row.ownership_type)
        .map_err(|_| field("subscriptions", "ownership_type", &row.ownership_type))?;
    Ok(fr_core::types::Subscription {
        product_identifier: row.product_identifier.clone(),
        product_plan_identifier: row.product_plan_identifier.clone(),
        store,
        is_sandbox: row.is_sandbox,
        purchase_date: row.purchase_date,
        original_purchase_date: row.original_purchase_date,
        expires_date: row.expires_date,
        period_type,
        ownership_type: Some(ownership_type),
        unsubscribe_detected_at: row.unsubscribe_detected_at,
        billing_issues_detected_at: row.billing_issues_detected_at,
        grace_period_expires_date: row.grace_period_expires_date,
        refunded_at: row.refunded_at,
        auto_resume_date: row.auto_resume_date,
        store_transaction_id: row.store_transaction_id.clone(),
        original_transaction_id: row.original_transaction_id.clone(),
        price: price(row.price_amount, row.price_currency.as_deref()),
        display_name: None,
        management_url: None,
        entitlement_identifier: row.entitlement_identifier.clone(),
        auto_renew_product_id: row.auto_renew_product_id.clone(),
        cancel_reason: row
            .cancel_reason
            .as_deref()
            .and_then(|value| value.parse().ok()),
        price_increase_status: row
            .price_increase_status
            .as_deref()
            .and_then(|value| value.parse().ok()),
    })
}

/// `nonSubRowToDomain`: the row's one-time purchase, for the entitlement computation.
pub fn non_subscription_to_domain(
    row: &NonSubscriptionRow,
) -> Result<fr_core::types::NonSubscription, Unrepresentable> {
    use std::str::FromStr;

    let store = fr_core::types::Store::from_str(&row.store).map_err(|_| Unrepresentable {
        table: "non_subscriptions",
        column: "store",
        value: row.store.clone(),
    })?;
    Ok(fr_core::types::NonSubscription {
        id: row.id.clone(),
        product_identifier: row.product_identifier.clone(),
        store,
        is_sandbox: row.is_sandbox,
        purchase_date: row.purchase_date,
        // The row has no original date; the core falls back to `purchase_date`.
        original_purchase_date: None,
        store_transaction_id: row.store_transaction_id.clone(),
        price: price(row.price_amount, row.price_currency.as_deref()),
        display_name: None,
        is_consumable: Some(row.is_consumable),
        refunded_at: row.refunded_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_hex_matches_the_reference_vectors() {
        assert_eq!(
            sha256_hex(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // A secret key is hashed exactly as minted (`sk_` prefix included).
        assert_eq!(sha256_hex("sk_test").len(), 64);
    }
}
