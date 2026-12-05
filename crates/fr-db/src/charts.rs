//! The rows chart computations read, loaded from one project and one environment, ported from
//! `apps/server/src/services/charts/load.ts` (`loadChartInput`).
//!
//! Everything — the ledger with its store commission and tax share, subscriptions, one-time
//! purchases, customers and their attribution, products, lifecycle events, SDK events, activity
//! days and Apple refund-request outcomes — mirrors the TypeScript. `asOf` (daily rollups) reads
//! only the rows recorded by then, where the table says when.
//!
//! Known gap against the TypeScript: `ensureEcbRange` refreshes the ECB table before converting a
//! non-USD chart; this loader uses what `fx_rates` holds or the bundled rates (the hourly FX
//! refresh, `fr_api::fx`, keeps the latest days current).

use std::collections::{HashMap, HashSet};

use base64::Engine;
use chrono::{DateTime, Utc};
use fr_core::commission::{CommissionSettings, CommissionTx, commission_rates_with, periods_from};
use fr_core::tax::{TaxedRow, tax_share};
use serde_json::Value;

use fr_charts::model::{
    ActivityDay, ChartCustomer, ChartInput, ChartLifecycle, ChartProduct, ChartRefundEvent,
    ChartSdkEvent, ChartSubState, ChartTx, LifecycleType, RefundEventKind, TxKind, identity_fx,
};
use fr_charts::time::day_start;

use crate::client::Client;
use crate::models::QueryError;

use crate::db::Executor;
use crate::db::Row;
/// The optional, possibly large row sets a chart reads.
#[derive(Debug, Clone, Default)]
pub struct ChartSources {
    /// SDK event types the chart reads.
    pub sdk_types: Vec<String>,
    /// Customer activity days in `[from, to)` (YYYY-MM-DD), for Active Customers only.
    pub activity: Option<(String, String)>,
    /// Apple refund requests and outcomes, for Refund Request Outcomes only.
    pub refund_requests: bool,
    /// Custom attribute keys a filter or segment uses; none are loaded otherwise.
    pub attribute_keys: Vec<String>,
}

/// The ad SDK events every ad chart reads.
pub const AD_TYPES: [&str; 5] = [
    "rc_ads_ad_displayed",
    "rc_ads_ad_opened",
    "rc_ads_ad_loaded",
    "rc_ads_ad_failed_to_load",
    "rc_ads_ad_revenue",
];

/// `chartSources(name, range)` (`services/charts/load.ts`): what one chart reads beyond the
/// ledger. `range` is the `[start, end)` the chart covers, its first period included.
pub fn chart_sources(name: &str, range: Option<(i64, i64)>) -> ChartSources {
    let sdk_types = if name == "revenue" || name == "ad_revenue" {
        vec!["rc_ads_ad_revenue".to_owned()]
    } else if name.starts_with("ad_") {
        AD_TYPES.iter().map(|x| (*x).to_owned()).collect()
    } else if name.starts_with("paywall_") {
        vec![
            "paywall_impression".to_owned(),
            "paywall_purchase_initiated".to_owned(),
        ]
    } else if name == "customer_center_survey_responses" {
        vec!["customer_center_survey_option_chosen".to_owned()]
    } else {
        Vec::new()
    };
    let activity = if name == "customers_active" {
        Some(match range {
            Some((from, to)) => (iso_day_ms(from), iso_day_ms(to + 86_400_000 - 1)),
            None => ("0000-00-00".to_owned(), "9999-99-99".to_owned()),
        })
    } else {
        None
    };
    ChartSources {
        sdk_types,
        activity,
        refund_requests: name == "refund_request",
        attribute_keys: Vec::new(),
    }
}

fn iso_day_ms(at: i64) -> String {
    DateTime::from_timestamp_millis(at)
        .unwrap_or_else(|| DateTime::from_timestamp_millis(0).expect("epoch"))
        .date_naive()
        .format("%Y-%m-%d")
        .to_string()
}

/// What one chart loads: one project, one environment, at a clock.
#[derive(Debug, Clone)]
pub struct ChartLoadOptions {
    pub project_id: String,
    pub sandbox: bool,
    pub now: DateTime<Utc>,
    /// The display currency (`currency` on the chart endpoint, USD by default).
    pub currency: String,
    /// Daily rollups: only the rows recorded by this time.
    pub as_of: Option<DateTime<Utc>>,
    pub sources: ChartSources,
}

fn kind_of(value: &str) -> Option<TxKind> {
    Some(match value {
        "trial" => TxKind::Trial,
        "purchase" => TxKind::Purchase,
        "renewal" => TxKind::Renewal,
        "one_time" => TxKind::OneTime,
        "refund" => TxKind::Refund,
        "refund_reversal" => TxKind::RefundReversal,
        _ => return None,
    })
}

fn js_number(value: &str) -> Option<f64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Some(0.0);
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(digits) = trimmed.strip_prefix(prefix) {
            return i64::from_str_radix(digits, radix).ok().map(|n| n as f64);
        }
    }
    fr_core::js::parse_js_number(trimmed)
}

fn ms(date: DateTime<Utc>) -> i64 {
    date.timestamp_millis()
}

fn iso_day(date: DateTime<Utc>) -> String {
    date.date_naive().format("%Y-%m-%d").to_string()
}

/// `loadChartInput(db, { projectId, sandbox, now, currency: "USD", sources })`.
pub async fn load(client: &Client, options: &ChartLoadOptions) -> Result<ChartInput, QueryError> {
    load_inner(client, options, None).await
}

/// A batch of customers (daily rollups build a large project batch by batch,
/// revenuedot/revenuedot#146): ids in `(after, up_to]` by the database's ordering (`None` is
/// unbounded), with the Google Play tier crossings of the whole environment
/// ([`play_tier_crossings_of`]). Rows without a customer (SDK events of no known user, lifecycle
/// events of none) go with the first batch.
#[derive(Debug, Clone, Default)]
pub struct CustomerBatch {
    pub after: Option<String>,
    pub up_to: Option<String>,
    pub play_tier: fr_core::commission::PlayTierCrossings,
}

impl CustomerBatch {
    /// `inRange`: the SQL condition on `column` (ids are quoted literals, quotes doubled).
    fn condition(&self, column: &str) -> String {
        let quote = |id: &str| format!("'{}'", id.replace('\'', "''"));
        let mut within = Vec::new();
        if let Some(after) = &self.after {
            within.push(format!("{column} > {}", quote(after)));
        }
        if let Some(up_to) = &self.up_to {
            within.push(format!("{column} <= {}", quote(up_to)));
        }
        let within = if within.is_empty() {
            "1 = 1".to_owned()
        } else {
            within.join(" and ")
        };
        if self.after.is_none() {
            format!(" and ({column} is null or ({within}))")
        } else {
            format!(" and ({within})")
        }
    }
}

/// `loadChartInput` for one batch of customers: only the ledger, lifecycle and SDK events (a batch
/// refuses activity, refund requests and attribute keys, like the TypeScript).
pub async fn load_batch(
    client: &Client,
    options: &ChartLoadOptions,
    batch: &CustomerBatch,
) -> Result<ChartInput, QueryError> {
    if options.sources.activity.is_some()
        || options.sources.refund_requests
        || !options.sources.attribute_keys.is_empty()
    {
        return Err(crate::db::DbError::unsupported(
            "loadChartInput: a customer range reads only the ledger, lifecycle and SDK events",
        )
        .into());
    }
    load_inner(client, options, Some(batch)).await
}

/// `playTierCrossingsOf`: per app and year, the Google Play transaction that takes the
/// environment's sales to $1M, in SQL (ordered as `commissionRates` reads them: time, then id).
pub async fn play_tier_crossings_of(
    client: &Client,
    project_id: &str,
    sandbox: bool,
    as_of: Option<DateTime<Utc>>,
) -> Result<fr_core::commission::PlayTierCrossings, QueryError> {
    let rows = client
        .query(
            "select app, purchased_at, id from ( \
               select app, yr, purchased_at, id, row_number() over \
                 (partition by app, yr order by purchased_at, id) as rn from ( \
                 select app, yr, purchased_at, id, sum(revenue_usd) over \
                   (partition by app, yr order by purchased_at, id rows unbounded preceding) as ytd \
                 from ( \
                   select coalesce(app_id, '') as app, substr(purchased_at, 1, 4) as yr, \
                     purchased_at, id, revenue_usd from transactions \
                   where project_id = $1 and is_sandbox = $2 and store = 'play_store' \
                     and kind in ('purchase', 'renewal', 'one_time') and revenue_usd > 0 \
                     and ($3 is null or created_at <= $3)) t) w \
               where ytd >= 1000000) c where rn = 1",
            &[&project_id, &sandbox, &as_of],
        )
        .await?;
    let mut out = fr_core::commission::PlayTierCrossings::new();
    for row in rows {
        let app: String = row.get("app");
        let at = ms(row.get("purchased_at"));
        let app = (!app.is_empty()).then_some(app);
        out.insert(
            fr_core::commission::play_tier_key(app.as_deref(), at),
            (at, row.get("id")),
        );
    }
    Ok(out)
}

/// `batchEnd`: the last customer id of the batch after `after` (by the database's ordering, as the
/// batch's range compares), or `None` when fewer than `size` remain.
pub async fn batch_end(
    client: &Client,
    project_id: &str,
    after: Option<&str>,
    size: i64,
) -> Result<Option<String>, QueryError> {
    let row = client
        .query_opt(
            "select id from customers where project_id = $1 and ($2 is null or id > $2) \
             order by id limit 1 offset $3",
            &[&project_id, &after, &(size.max(1) - 1)],
        )
        .await?;
    Ok(row.map(|row| row.get("id")))
}

async fn load_inner(
    client: &Client,
    options: &ChartLoadOptions,
    batch: Option<&CustomerBatch>,
) -> Result<ChartInput, QueryError> {
    let range = |column: &str| batch.map(|b| b.condition(column)).unwrap_or_default();
    let project_id = options.project_id.as_str();
    let sandbox = options.sandbox;
    let environment = if sandbox { "sandbox" } else { "production" };

    let tx_rows = if let Some(as_of) = options.as_of {
        client
            .query(
                &format!(
                    "select id, customer_id, app_id, store, store_transaction_id, \
                     product_identifier, kind, purchased_at, expires_at, revenue_usd, \
                     country_code, offer_type, tax_amount, price_amount from transactions \
                     where project_id = $1 and is_sandbox = $2 and created_at <= $3{}",
                    range("customer_id")
                ),
                &[&project_id, &sandbox, &as_of],
            )
            .await?
    } else {
        client
            .query(
                &format!(
                    "select id, customer_id, app_id, store, store_transaction_id, \
                     product_identifier, kind, purchased_at, expires_at, revenue_usd, \
                     country_code, offer_type, tax_amount, price_amount from transactions \
                     where project_id = $1 and is_sandbox = $2{}",
                    range("customer_id")
                ),
                &[&project_id, &sandbox],
            )
            .await?
    };
    let app_rows = client
        .query(
            "select id, type, credentials from apps where project_id = $1",
            &[&project_id],
        )
        .await?;
    let sub_rows = client
        .query(
            &format!(
                "select customer_id, store, app_id, product_identifier, expires_date, \
                 unsubscribe_detected_at, billing_issues_detected_at, grace_period_expires_date, \
                 ownership_type, presented_offering_id, cancel_survey_reason \
                 from subscriptions where project_id = $1 and is_sandbox = $2{}",
                range("customer_id")
            ),
            &[&project_id, &sandbox],
        )
        .await?;
    let non_sub_rows = client
        .query(
            &format!(
                "select store, store_transaction_id, presented_offering_id from non_subscriptions \
                 where project_id = $1 and is_sandbox = $2{}",
                range("customer_id")
            ),
            &[&project_id, &sandbox],
        )
        .await?;
    let customer_rows = client
        .query(
            &format!(
                "select c.id, c.first_seen, c.last_seen, c.last_seen_country, \
                 c.last_seen_platform, c.last_seen_app_version, a.media_source, a.campaign, \
                 a.ad_group, a.keyword, a.ad, a.creative \
                 from customers c left join customer_attribution a \
                 on a.customer_id = c.id and a.project_id = $1 where c.project_id = $1{}",
                range("c.id")
            ),
            &[&project_id],
        )
        .await?;
    let product_rows = client
        .query(
            "select app_id, store_identifier, type, duration from products where project_id = $1",
            &[&project_id],
        )
        .await?;
    let lifecycle_types = vec![
        "CANCELLATION".to_owned(),
        "UNCANCELLATION".to_owned(),
        "BILLING_ISSUE".to_owned(),
    ];
    let lifecycle_sql = format!(
        "select customer_id, type, event_timestamp_ms, \
         payload->'event'->>'store' as store, payload->'event'->>'product_id' as product_id, \
         payload->'event'->>'cancel_reason' as cancel_reason \
         from events where project_id = $1 and environment = $2 and type = any($3::text[]){}",
        range("customer_id")
    );
    let lifecycle_sql = lifecycle_sql.as_str();
    let lifecycle_rows = if let Some(as_of) = options.as_of {
        client
            .query(
                &format!("{lifecycle_sql} and created_at <= $4"),
                &[&project_id, &environment, &lifecycle_types, &as_of],
            )
            .await?
    } else {
        client
            .query(
                lifecycle_sql,
                &[&project_id, &environment, &lifecycle_types],
            )
            .await?
    };

    let mut sdk_rows = Vec::new();
    if !options.sources.sdk_types.is_empty() {
        let sdk_sql = "select coalesce(x.customer_id, a.customer_id) as customer_id, x.app_id, \
             x.type, x.occurred_at, coalesce(x.payload->>'paywall_id', \
             x.payload->'presented_offering_context'->>'paywall_id', \
             x.payload->>'offering_id') as paywall_id, \
             x.payload->>'survey_option_id' as survey_option_id, \
             x.payload->>'revenue_micros' as revenue_micros, \
             x.payload->>'currency' as currency \
             from sdk_events x left join customer_aliases a \
             on a.project_id = x.project_id and a.app_user_id = x.app_user_id \
             where x.project_id = $1 and x.is_sandbox = $2 and x.type = any($3::text[])";
        let sdk_sql = format!(
            "{sdk_sql}{}",
            range("coalesce(x.customer_id, a.customer_id)")
        );
        let sdk_sql = sdk_sql.as_str();
        sdk_rows = if let Some(as_of) = options.as_of {
            client
                .query(
                    &format!("{sdk_sql} and x.received_at <= $4"),
                    &[&project_id, &sandbox, &options.sources.sdk_types, &as_of],
                )
                .await?
        } else {
            client
                .query(
                    sdk_sql,
                    &[&project_id, &sandbox, &options.sources.sdk_types],
                )
                .await?
        };
    }

    let mut refund_rows = Vec::new();
    if options.sources.refund_requests {
        refund_rows = client
            .query(
                "select type, body, store, app_id, received_at from store_notifications \
                 where project_id = $1 and environment = $2 and type = any($3::text[]) \
                 and error is null",
                &[
                    &project_id,
                    &environment,
                    &vec![
                        "CONSUMPTION_REQUEST".to_owned(),
                        "REFUND".to_owned(),
                        "REFUND_DECLINED".to_owned(),
                        "REFUND_REVERSED".to_owned(),
                    ],
                ],
            )
            .await?;
    }

    let activity_rows = match &options.sources.activity {
        Some((from, to)) => {
            client
                .query(
                    "select customer_id, day from customer_activity \
                     where project_id = $1 and day >= $2 and day < $3",
                    &[&project_id, from, to],
                )
                .await?
        }
        None => Vec::new(),
    };

    let mut attributes: HashMap<String, HashMap<String, Option<String>>> = HashMap::new();
    if !options.sources.attribute_keys.is_empty() {
        let rows = client
            .query(
                "select a.customer_id, a.key, a.value from customer_attributes a \
                 inner join customers c on c.id = a.customer_id \
                 where c.project_id = $1 and a.key = any($2::text[])",
                &[&project_id, &options.sources.attribute_keys],
            )
            .await?;
        for row in rows {
            attributes
                .entry(row.get::<_, String>("customer_id"))
                .or_default()
                .insert(row.get("key"), row.get("value"));
        }
    }

    let fx = crate::fx::lookup(client).await?;
    let currency = options.currency.to_uppercase();
    let to_display: fr_charts::model::Fx = if currency == "USD" {
        identity_fx()
    } else {
        let rates = fx.clone();
        let code = currency.clone();
        std::sync::Arc::new(move |at: i64| rates.per_usd(&code, at).unwrap_or(1.0))
    };

    // `programsOfApps`: an app's Small Business Program (App Store) or Accelerator (Amazon) dates.
    let mut commission_settings = CommissionSettings::default();
    for row in &app_rows {
        let app_id: String = row.get("id");
        let app_type: String = row.get("type");
        let credentials: Value = row.get("credentials");
        let key = match app_type.as_str() {
            "app_store" | "mac_app_store" => "small_business_program",
            "amazon" => "small_business_accelerator",
            _ => continue,
        };
        let raw = credentials.get(key).unwrap_or(&Value::Null);
        if let Value::Object(enrolled) = raw
            && enrolled.get("enrolled") == Some(&Value::Bool(false))
        {
            continue;
        }
        let periods = match raw {
            Value::Object(enrolled) => match enrolled.get("periods") {
                Some(periods @ Value::Array(_)) => periods_from(periods),
                _ => Vec::new(),
            },
            other => periods_from(other),
        };
        if !periods.is_empty() {
            commission_settings.programs.insert(app_id, periods);
        }
    }

    let mut sub_offering: HashMap<String, Option<String>> = HashMap::new();
    let mut sub_states = Vec::new();
    for row in &sub_rows {
        let customer_id: String = row.get("customer_id");
        let store: String = row.get("store");
        let product_id: String = row.get("product_identifier");
        sub_offering.insert(
            format!("{customer_id}|{store}|{product_id}"),
            row.get("presented_offering_id"),
        );
        sub_states.push(ChartSubState {
            customer_id,
            store,
            app_id: row.get("app_id"),
            product_id,
            expires_at: row.get::<_, Option<DateTime<Utc>>>("expires_date").map(ms),
            auto_renew: row
                .get::<_, Option<DateTime<Utc>>>("unsubscribe_detected_at")
                .is_none(),
            billing_issue: row
                .get::<_, Option<DateTime<Utc>>>("billing_issues_detected_at")
                .is_some(),
            grace_until: row
                .get::<_, Option<DateTime<Utc>>>("grace_period_expires_date")
                .map(ms),
            family_shared: row.get::<_, String>("ownership_type") == "FAMILY_SHARED",
            offering: row.get("presented_offering_id"),
            cancel_survey_reason: row.get("cancel_survey_reason"),
            unsubscribe_at: row
                .get::<_, Option<DateTime<Utc>>>("unsubscribe_detected_at")
                .map(ms),
        });
    }
    let mut one_offering: HashMap<String, Option<String>> = HashMap::new();
    for row in &non_sub_rows {
        one_offering.insert(
            format!(
                "{}|{}",
                row.get::<_, String>("store"),
                row.get::<_, String>("store_transaction_id")
            ),
            row.get("presented_offering_id"),
        );
    }

    let mut customers = Vec::new();
    let mut customer_seen: Vec<(String, DateTime<Utc>, DateTime<Utc>)> = Vec::new();
    for row in &customer_rows {
        let id: String = row.get("id");
        let first_seen = row.get::<_, DateTime<Utc>>("first_seen");
        let last_seen = row.get::<_, DateTime<Utc>>("last_seen");
        customer_seen.push((id.clone(), first_seen, last_seen));
        let mut attribution = HashMap::new();
        attribution.insert("media_source".to_owned(), row.get("media_source"));
        attribution.insert("campaign".to_owned(), row.get("campaign"));
        attribution.insert("ad_group".to_owned(), row.get("ad_group"));
        attribution.insert("keyword".to_owned(), row.get("keyword"));
        attribution.insert("ad".to_owned(), row.get("ad"));
        attribution.insert("creative".to_owned(), row.get("creative"));
        let attributes = (!options.sources.attribute_keys.is_empty())
            .then(|| attributes.get(&id).cloned().unwrap_or_default());
        customers.push(ChartCustomer {
            id,
            first_seen: ms(first_seen),
            country: row.get("last_seen_country"),
            platform: row.get("last_seen_platform"),
            app_version: row.get("last_seen_app_version"),
            attribution: Some(attribution),
            attributes,
        });
    }

    // `commissionRates` sees every ledger row of the environment, so Google Play's yearly tier is
    // computed over all of them, not only the rows this chart reads.
    let first_seen_of: HashMap<String, i64> = customer_seen
        .iter()
        .map(|(id, first_seen, _)| (id.clone(), ms(*first_seen)))
        .collect();
    let commission_txs: Vec<CommissionTx> = tx_rows
        .iter()
        .filter_map(|row| {
            let kind: String = row.get("kind");
            kind_of(&kind)?;
            let customer_id: String = row.get("customer_id");
            Some(CommissionTx {
                id: row.get("id"),
                store: row.get("store"),
                app_id: row.get("app_id"),
                at: ms(row.get("purchased_at")),
                usd: row.get("revenue_usd"),
                kind,
                country: row.get("country_code"),
                first_seen: first_seen_of.get(&customer_id).copied(),
            })
        })
        .collect();
    let commission = commission_rates_with(
        &commission_txs,
        &commission_settings,
        batch.map(|b| &b.play_tier),
    );

    let mut txs = Vec::new();
    for row in &tx_rows {
        let Some(kind) = kind_of(&row.get::<_, String>("kind")) else {
            continue;
        };
        let id: String = row.get("id");
        let customer_id: String = row.get("customer_id");
        let store: String = row.get("store");
        let store_transaction_id: String = row.get("store_transaction_id");
        let product_id: String = row.get("product_identifier");
        let one_key = format!("{store}|{store_transaction_id}");
        let sub_key = format!("{customer_id}|{store}|{product_id}");
        let offering = if kind == TxKind::OneTime || one_offering.contains_key(&one_key) {
            one_offering.get(&one_key).cloned().flatten()
        } else {
            sub_offering.get(&sub_key).cloned().flatten()
        };
        let country: Option<String> = row.get("country_code");
        let tax = tax_share(&TaxedRow {
            store: store.clone(),
            country: country.clone(),
            tax_amount: row.get("tax_amount"),
            price_amount: row.get("price_amount"),
        });
        txs.push(ChartTx {
            id: id.clone(),
            customer_id,
            app_id: row.get("app_id"),
            store,
            store_transaction_id,
            product_id,
            kind,
            at: ms(row.get("purchased_at")),
            expires_at: row.get::<_, Option<DateTime<Utc>>>("expires_at").map(ms),
            usd: row.get("revenue_usd"),
            country,
            offering,
            commission: commission.get(&id).copied(),
            offer_type: row.get("offer_type"),
            tax: Some(tax),
        });
    }

    let products = product_rows
        .iter()
        .map(|row| ChartProduct {
            app_id: row.get("app_id"),
            store_identifier: row.get("store_identifier"),
            kind: row.get("type"),
            duration: row.get("duration"),
        })
        .collect();

    let mut lifecycle = Vec::new();
    for row in &lifecycle_rows {
        let kind: String = row.get("type");
        let Some(customer_id) = row.get::<_, Option<String>>("customer_id") else {
            continue;
        };
        if kind == "CANCELLATION"
            && row.get::<_, Option<String>>("cancel_reason").as_deref() == Some("CUSTOMER_SUPPORT")
        {
            continue;
        }
        let kind = match kind.as_str() {
            "CANCELLATION" => LifecycleType::Cancellation,
            "UNCANCELLATION" => LifecycleType::Uncancellation,
            "BILLING_ISSUE" => LifecycleType::BillingIssue,
            _ => continue,
        };
        lifecycle.push(ChartLifecycle {
            customer_id,
            store: row
                .get::<_, Option<String>>("store")
                .map(|store| store.to_lowercase())
                .unwrap_or_default(),
            product_id: row
                .get::<_, Option<String>>("product_id")
                .unwrap_or_default(),
            kind,
            at: row.get("event_timestamp_ms"),
        });
    }

    let mut sdk_events = Vec::new();
    for row in &sdk_rows {
        let kind: String = row.get("type");
        let at = ms(row.get("occurred_at"));
        // SQLite returns `numeric` as an integer/real (the TypeScript's Postgres returns text):
        // `js_number` takes either shape.
        let revenue_micros = row
            .try_get::<_, Option<crate::db::Value>>("revenue_micros")
            .ok()
            .flatten()
            .and_then(|value| match value {
                crate::db::Value::Text(text) => Some(text),
                crate::db::Value::Int(number) => Some(number.to_string()),
                crate::db::Value::Real(number) => Some(number.to_string()),
                crate::db::Value::Json(json) => Some(json.to_string()),
                _ => None,
            });
        let revenue_usd = if kind == "rc_ads_ad_revenue" {
            revenue_micros.as_deref().and_then(js_number).map(|micros| {
                let currency = row
                    .get::<_, Option<String>>("currency")
                    .unwrap_or_else(|| "USD".to_owned());
                fx.to_usd(micros / 1e6, &currency, at).unwrap_or(0.0)
            })
        } else {
            None
        };
        sdk_events.push(ChartSdkEvent {
            customer_id: row.get("customer_id"),
            app_id: row.get("app_id"),
            kind,
            at,
            paywall_id: row.get("paywall_id"),
            survey_option_id: row.get("survey_option_id"),
            revenue_usd,
        });
    }

    let mut activity = Vec::new();
    if let Some((from, to)) = &options.sources.activity {
        let mut known: HashSet<String> = HashSet::new();
        for row in &activity_rows {
            let customer_id: String = row.get("customer_id");
            let day: String = row.get("day");
            known.insert(format!("{customer_id}|{day}"));
            activity.push(ActivityDay {
                customer_id,
                day: day_start_text(&day),
            });
        }
        for (id, first_seen, last_seen) in &customer_seen {
            for at in [*first_seen, *last_seen] {
                let day = iso_day(at);
                if day.as_str() >= from.as_str()
                    && day.as_str() < to.as_str()
                    && !known.contains(&format!("{id}|{day}"))
                {
                    known.insert(format!("{id}|{day}"));
                    activity.push(ActivityDay {
                        customer_id: id.clone(),
                        day: day_start(ms(at)),
                    });
                }
            }
        }
    }

    let mut refund_events = Vec::new();
    if options.sources.refund_requests {
        let by_tx: HashMap<String, &Row> = tx_rows
            .iter()
            .filter(|row| {
                let kind: String = row.get("kind");
                kind != "refund" && kind != "refund_reversal"
            })
            .map(|row| {
                (
                    format!(
                        "{}|{}",
                        row.get::<_, String>("store"),
                        row.get::<_, String>("store_transaction_id")
                    ),
                    row,
                )
            })
            .collect();
        for row in &refund_rows {
            let Some(kind) = row
                .get::<_, Option<String>>("type")
                .as_deref()
                .and_then(|kind| {
                    Some(match kind {
                        "CONSUMPTION_REQUEST" => RefundEventKind::Request,
                        "REFUND" => RefundEventKind::Granted,
                        "REFUND_DECLINED" => RefundEventKind::Declined,
                        "REFUND_REVERSED" => RefundEventKind::Reversed,
                        _ => return None,
                    })
                })
            else {
                continue;
            };
            let body: String = row.get("body");
            let Ok(body) = serde_json::from_str::<Value>(&body) else {
                continue;
            };
            let Some(payload) = jws_payload(body.get("signedPayload")) else {
                continue;
            };
            let Some(info) = jws_payload(payload.pointer("/data/signedTransactionInfo")) else {
                continue;
            };
            let Some(transaction_id) = info.get("transactionId").and_then(Value::as_str) else {
                continue;
            };
            let store: String = row.get("store");
            let tx = by_tx.get(&format!("{store}|{transaction_id}"));
            refund_events.push(ChartRefundEvent {
                transaction_id: transaction_id.to_owned(),
                kind,
                at: ms(row.get("received_at")),
                app_id: row.get("app_id"),
                store,
                customer_id: tx.map(|tx| tx.get("customer_id")),
                usd: tx.map(|tx| tx.get("revenue_usd")),
                purchased_at: tx.map(|tx| ms(tx.get("purchased_at"))),
            });
        }
    }

    Ok(ChartInput {
        now: ms(options.now),
        txs,
        customers,
        products,
        sub_states,
        lifecycle,
        sdk_events,
        refund_events,
        activity,
        fx: to_display,
        period_filters: Vec::new(),
    })
}

/// The JSON inside a JWS (no signature check: the notification was verified when it arrived).
fn jws_payload(jws: Option<&Value>) -> Option<Value> {
    let jws = jws?.as_str()?;
    let part = jws.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(part.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// One key of the chart filter and segment menus, with its most common values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomAttributeOption {
    pub key: String,
    pub values: Vec<String>,
}

/// `customAttributeOptions(db, projectId)`: the project's non-reserved custom attribute keys, most
/// used first, each with its most common values (200 at most; `keys`: 50).
pub async fn custom_attribute_options(
    client: &Client,
    project_id: &str,
) -> Result<Vec<CustomAttributeOption>, QueryError> {
    let rows = client
        .query(
            "select a.key, a.value, count(*)::int as n from customer_attributes a \
             inner join customers c on c.id = a.customer_id \
             where c.project_id = $1 and substr(a.key, 1, 1) <> '$' \
             group by a.key, a.value",
            &[&project_id],
        )
        .await?;
    #[derive(Default)]
    struct Counts {
        total: i64,
        values: Vec<(String, i64)>,
    }
    let mut by_key: HashMap<String, Counts> = HashMap::new();
    for row in rows {
        let key: String = row.get("key");
        let value: Option<String> = row.get("value");
        let n: i32 = row.get("n");
        let entry = by_key.entry(key).or_default();
        entry.total += i64::from(n);
        entry.values.push((value.unwrap_or_default(), i64::from(n)));
    }
    let mut keys: Vec<(String, Counts)> = by_key.into_iter().collect();
    keys.sort_by(|a, b| b.1.total.cmp(&a.1.total).then_with(|| a.0.cmp(&b.0)));
    Ok(keys
        .into_iter()
        .take(50)
        .map(|(key, counts)| {
            let mut values = counts.values;
            values.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            CustomAttributeOption {
                key,
                values: values
                    .into_iter()
                    .take(200)
                    .map(|(value, _)| value)
                    .collect(),
            }
        })
        .collect())
}

/// The freshness window a served rollup generation is trusted for (`STALE_MS`).
pub const STALE_MS: i64 = 20 * 60_000;

/// What [`chart_from_rollups`] answers: the chart as computed at the build's `computedAt`.
#[derive(Debug, Clone, PartialEq)]
pub struct RollupAnswer {
    pub output: fr_charts::ChartOutput,
    pub computed_at: i64,
}

/// `chartFromRollups`: a chart answered from the daily rollups, or `None` when it must be computed
/// live (a non-USD chart, a filter, a segment, a chart without rollups, or a stale generation).
///
/// Records that the project's charts are being looked at, which keeps its rollups built.
#[allow(clippy::too_many_arguments)]
pub async fn chart_from_rollups(
    client: &Client,
    project_id: &str,
    sandbox: bool,
    def: &fr_charts::ChartDef,
    req: &fr_charts::ChartRequest,
    now: DateTime<Utc>,
    currency: &str,
    filtered: bool,
    segmented: bool,
) -> Result<Option<RollupAnswer>, QueryError> {
    if currency != "USD" || filtered || segmented || !fr_charts::is_rollup_chart(&def.name) {
        return Ok(None);
    }
    let now_ms = now.timestamp_millis();
    let state = client
        .query(
            "select viewed_at, switched_at from chart_rollup_state \
             where project_id = $1 and is_sandbox = $2 limit 1",
            &[&project_id, &sandbox],
        )
        .await?;
    match state.first() {
        None => {
            client
                .execute(
                    "insert into chart_rollup_state (project_id, is_sandbox, viewed_at, updated_at) \
                     values ($1, $2, $3, $4) on conflict do nothing",
                    &[
                        &project_id,
                        &sandbox,
                        &now,
                        &DateTime::from_timestamp_millis(0).expect("epoch"),
                    ],
                )
                .await?;
        }
        Some(row) => {
            let viewed_at: Option<DateTime<Utc>> = row.get("viewed_at");
            let switched_at: Option<DateTime<Utc>> = row.get("switched_at");
            let due = viewed_at.is_none()
                || switched_at.is_some_and(|switched| viewed_at.is_some_and(|v| v <= switched))
                || now_ms - viewed_at.map(|v| v.timestamp_millis()).unwrap_or(i64::MIN) > 3_600_000;
            if due {
                client
                    .execute(
                        "update chart_rollup_state set viewed_at = $3 \
                         where project_id = $1 and is_sandbox = $2",
                        &[&project_id, &sandbox, &now],
                    )
                    .await?;
            }
        }
    }
    let buckets = fr_charts::time::buckets(
        req.range_start,
        req.range_end,
        req.resolution,
        1000,
        req.week_start
            .unwrap_or(fr_charts::time::DEFAULT_WEEK_START),
    );
    let Some(first) = buckets.first() else {
        return Ok(None);
    };
    let rows = client
        .query(
            "select s.generation, s.version, s.computed_at, s.switched_at, r.day_ms, r.data \
             from chart_rollup_state s \
             left join chart_rollups r on r.project_id = s.project_id \
               and r.is_sandbox = s.is_sandbox and r.generation = s.generation \
               and r.day_ms >= $3 and r.day_ms < $4 \
             where s.project_id = $1 and s.is_sandbox = $2",
            &[
                &project_id,
                &sandbox,
                &day_start(first.start),
                &req.range_end,
            ],
        )
        .await?;
    let Some(head) = rows.first() else {
        return Ok(None);
    };
    let generation: Option<i32> = head.get("generation");
    let version: Option<String> = head.get("version");
    let computed_at: Option<DateTime<Utc>> = head.get("computed_at");
    let switched_at: Option<DateTime<Utc>> = head.get("switched_at");
    let Some(computed_at) = computed_at else {
        return Ok(None);
    };
    let Some(switched_at) = switched_at else {
        return Ok(None);
    };
    if generation.is_none()
        || version.as_deref() != Some(fr_charts::ROLLUP_VERSION)
        || day_start(computed_at.timestamp_millis()) != day_start(now_ms)
        || now_ms - switched_at.timestamp_millis() > STALE_MS
    {
        return Ok(None);
    }
    let mut days: std::collections::BTreeMap<i64, fr_charts::RollupDay> =
        std::collections::BTreeMap::new();
    for row in &rows {
        let Some(day_ms) = row.get::<_, Option<i64>>("day_ms") else {
            continue;
        };
        let Some(data) = row.get::<_, Option<Value>>("data") else {
            continue;
        };
        let mut day = fr_charts::RollupDay::new();
        if let Value::Object(values) = data {
            for (key, value) in values {
                let values: Vec<Option<f64>> = value
                    .as_array()
                    .map(|items| items.iter().map(|item| item.as_f64()).collect::<Vec<_>>())
                    .unwrap_or_default();
                day.insert(key, values);
            }
        }
        days.insert(day_ms, day);
    }
    let Some(output) =
        fr_charts::chart_from_rollup(def, req, computed_at.timestamp_millis(), &days)
    else {
        return Ok(None);
    };
    Ok(Some(RollupAnswer {
        output,
        computed_at: computed_at.timestamp_millis(),
    }))
}

fn day_start_text(day: &str) -> i64 {
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|date| date.and_utc().timestamp_millis())
        .unwrap_or(0)
}
