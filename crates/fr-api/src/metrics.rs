//! `GET /v2/projects/{project_id}/metrics/overview` and `.../metrics/history`: the six Overview
//! cards and the daily sparkline / delta series behind them.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/metrics.ts` (`overviewValues`, `METRICS` and the overview route);
//! - `apps/server/src/routes/v2/extensions.ts` (the `/metrics/history` route and its parameters);
//! - `apps/server/src/services/metric-history.ts` (`metricHistory`, `ledger` and the snapshot).
//!
//! The SQL is in [`fr_db::metrics`]; this module maps rows onto the TypeScript arithmetic. The MRR
//! normalisation is the chart engine's (`fr_charts::time::mrr_factor`, ported from
//! `packages/core/src/charts/time.ts`), so the Overview MRR card equals the MRR chart exactly like
//! the TypeScript route, which imports `mrrFactor` from `@revenuedot/core`.
//!
//! Semantics worth keeping in mind (all from the TypeScript):
//! - `active_trials` / `active_subscriptions` / `mrr` are a live snapshot of `subscriptions`; a
//!   refunded, promotional, expired or sandbox (when the environment is production) row is left out,
//!   and a trial counts in `active_trials` only. `mrr` uses `price_usd`, falls back to
//!   `price_amount` when the currency is USD, then to 0; the monthly factor comes from the catalog
//!   duration, else from the length of the current period.
//! - `revenue` and the customer cards are 28-day windows; the customer cards are never split by the
//!   sandbox toggle (only subscriptions and revenue are).
//! - `history` rebuilds the trial/subscription/MRR snapshots from `transactions`, one point per UTC
//!   day, cut short by a refund of the same store transaction and given back by a refund reversal.
//!   Today's point is the live card value. `active_users` has no daily series and no previous value:
//!   only each customer's latest visit is stored.
//!
//! Quirks of the TypeScript query parsing that are reproduced on purpose: `environment` is read
//! before the handler body for the overview (`""` is invalid) but after it for history (`""` means
//! production, and the error message names the values in the other order); `days` is `Number(...)`
//! (so `1e1`, ` 7 ` and `0x10` are accepted); a repeated parameter uses its first value.

use std::collections::HashMap;

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::{DateTime, Datelike, Utc};
use fr_charts::time::{iso_day, mrr_factor};
use fr_core::entitlements::{ProductIdentity, product_keys_for};
use fr_core::js::js_round;
use fr_db::metrics::{CustomerSeenRow, LedgerRow, ProductRow, SubscriptionMetricRow};
use serde_json::{Value, json};

use crate::AppState;
use crate::v2::{V2Error, js_number, request_now};

/// One day in milliseconds, the unit every window in the TypeScript uses.
const DAY_MS: i64 = 86_400_000;

/// The six cards, in RevenueCat's order (`METRICS` in `routes/v2/metrics.ts`).
const METRICS: [(&str, &str, &str, &str, &str); 6] = [
    ("active_trials", "Active Trials", "In total", "#", "P0D"),
    (
        "active_subscriptions",
        "Active Subscriptions",
        "In total",
        "#",
        "P0D",
    ),
    ("mrr", "MRR", "Monthly Recurring Revenue", "$", "P28D"),
    ("revenue", "Revenue", "Last 28 days", "$", "P28D"),
    (
        "new_customers",
        "New Customers",
        "Last 28 days",
        "#",
        "P28D",
    ),
    (
        "active_users",
        "Active Customers",
        "Last 28 days",
        "#",
        "P28D",
    ),
];

/// `HISTORY_METRICS`, in the order the TypeScript error message lists them.
pub(crate) const HISTORY_METRICS: [&str; 6] = [
    "active_trials",
    "active_subscriptions",
    "mrr",
    "revenue",
    "new_customers",
    "active_users",
];

/// The routes this module owns (merged by [`crate::router_with_state`]).
pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/metrics/overview", get(overview))
        .route("/v2/projects/{project_id}/metrics/history", get(history))
        .route("/v2/projects/{project_id}/metrics/revenue", get(revenue))
}

// ---- The two handlers -----------------------------------------------------------------------

async fn overview(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match overview_answer(&state, &project_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn overview_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let now = request_now(state);
    let database_url = state
        .database_url()
        .ok_or_else(|| V2Error::internal("no database URL configured"))?;
    let client = fr_db::connect(database_url).await?;
    // Auth and the project check run before the query parameters, like the Hono middleware.
    let principal = crate::v2::principal(&client, state, headers, project_id, now).await?;
    crate::v2::require_scope(&principal, "charts_metrics:overview:read")?;

    let currency = first(query, "currency").unwrap_or("USD");
    // We only hold USD values (no FX table yet), so other currencies are refused rather than mislabelled.
    if currency != "USD" {
        return Err(V2Error::param("Only USD is supported for now.", "currency"));
    }
    let environment = first(query, "environment").unwrap_or("production");
    let sandbox = match environment {
        "production" => false,
        "sandbox" => true,
        _ => {
            return Err(V2Error::param(
                "environment must be production or sandbox.",
                "environment",
            ));
        }
    };

    let values = load_overview(&client, project_id, now, sandbox).await?;
    drop(client);

    Ok(json!({
        "object": "overview_metrics",
        "currency": "USD",
        "metrics": METRICS.iter().map(|(id, name, description, unit, period)| json!({
            "object": "overview_metric",
            "id": id,
            "name": name,
            "description": description,
            "unit": unit,
            "period": period,
            "value": values.get(id),
            "last_updated_at": now.timestamp_millis(),
            "last_updated_at_iso8601": fr_core::dates::format_iso_ms(now),
        })).collect::<Vec<_>>(),
    }))
}

async fn revenue(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match revenue_answer(&state, &project_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// `GET …/metrics/revenue`: revenue over an inclusive date range, from the same transaction ledger
/// as the overview (production only, USD).
async fn revenue_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let now = request_now(state);
    let client = crate::v2::database(state).await?;
    let principal = crate::v2::principal(&client, state, headers, project_id, now).await?;
    crate::v2::require_scope(&principal, "charts_metrics:overview:read")?;

    let date = |name: &str| -> Result<String, V2Error> {
        let Some(value) = first(query, name) else {
            return Err(V2Error::param(
                format!("{name} is required (a date such as 2026-01-31)."),
                name,
            ));
        };
        let valid = value.len() == 10
            && value.as_bytes()[4] == b'-'
            && value.as_bytes()[7] == b'-'
            && value
                .bytes()
                .enumerate()
                .all(|(index, byte)| matches!(index, 4 | 7) || byte.is_ascii_digit());
        if !valid {
            return Err(V2Error::param(
                format!("{name} must be a date such as 2026-01-31."),
                name,
            ));
        }
        let mut parts = value.split('-');
        let year: i32 = parts.next().unwrap_or_default().parse().unwrap_or_default();
        let month: u32 = parts.next().unwrap_or_default().parse().unwrap_or_default();
        let day: u32 = parts.next().unwrap_or_default().parse().unwrap_or_default();
        if chrono::NaiveDate::from_ymd_opt(year, month, day).is_none() {
            return Err(V2Error::param(
                format!("{name} must be a date such as 2026-01-31."),
                name,
            ));
        }
        Ok(value.to_owned())
    };
    let start = date("start_date")?;
    let end = date("end_date")?;
    if end < start {
        return Err(V2Error::param(
            "end_date must not be before start_date.",
            "end_date",
        ));
    }
    let currency = first(query, "currency").unwrap_or("USD");
    if currency != "USD" {
        return Err(V2Error::param("Only USD is supported for now.", "currency"));
    }
    let revenue_type = first(query, "revenue_type").unwrap_or("revenue");
    if !["revenue", "revenue_net_of_taxes", "proceeds"].contains(&revenue_type) {
        return Err(V2Error::param(
            "revenue_type must be revenue, revenue_net_of_taxes or proceeds.",
            "revenue_type",
        ));
    }
    let start_at = format!("{start}T00:00:00Z")
        .parse::<DateTime<Utc>>()
        .map_err(|_| {
            V2Error::param(
                "start_date must be a date such as 2026-01-31.",
                "start_date",
            )
        })?;
    let end_at = format!("{end}T23:59:59.999Z")
        .parse::<DateTime<Utc>>()
        .map_err(|_| V2Error::param("end_date must be a date such as 2026-01-31.", "end_date"))?;
    let rows = fr_db::metrics::revenue_metric_rows(&client, project_id, start_at, end_at).await?;
    let commission = if revenue_type == "proceeds" {
        Some(crate::customers::CommissionModel::load(&client, project_id).await?)
    } else {
        None
    };
    let mut total = 0.0;
    for row in &rows {
        let tax = if revenue_type == "revenue" {
            0.0
        } else {
            fr_core::tax::tax_share(&fr_core::tax::TaxedRow {
                store: row.store.clone(),
                country: row.country.clone(),
                tax_amount: row.tax_amount,
                price_amount: row.price_amount,
            })
        };
        let rate = commission
            .as_ref()
            .map(|commission| {
                commission.rate(&crate::customers::RateInput {
                    store: &row.store,
                    app_id: row.app_id.as_deref(),
                    at: row.at.timestamp_millis(),
                    kind: &row.kind,
                    country: row.country.as_deref(),
                    first_seen: None,
                    is_sandbox: false,
                    id: Some(&row.id),
                })
            })
            .unwrap_or(0.0);
        total += row.usd * fr_core::tax::revenue_factor(Some(revenue_type), tax, rate);
    }
    Ok(json!({
        "object": "revenue_metric",
        "start_date": start,
        "end_date": end,
        "currency": "USD",
        "value": round2(total),
        "revenue_type": revenue_type,
    }))
}

async fn history(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match history_answer(&state, &project_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn history_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let now = request_now(state);
    let database_url = state
        .database_url()
        .ok_or_else(|| V2Error::internal("no database URL configured"))?;
    let client = fr_db::connect(database_url).await?;
    let principal = crate::v2::principal(&client, state, headers, project_id, now).await?;
    crate::v2::require_scope(&principal, "charts_metrics:overview:read")?;

    let metric = first(query, "metric")
        .and_then(HistoryMetric::parse)
        .ok_or_else(metric_error)?;
    let days = match first(query, "days") {
        // `days === undefined ? 28 : Number(days)`.
        None => 28,
        Some(raw) => js_number(raw)
            .filter(|n| n.is_finite() && n.fract() == 0.0 && *n >= 1.0 && *n <= 366.0)
            .map(|n| n as i64)
            .ok_or_else(|| V2Error::param("days must be a whole number from 1 to 366.", "days"))?,
    };
    let sandbox = match first(query, "environment") {
        None | Some("") | Some("production") => false,
        Some("sandbox") => true,
        Some(_) => {
            return Err(V2Error::param(
                "environment must be sandbox or production.",
                "environment",
            ));
        }
    };

    let history = metric_history(&client, project_id, now, metric, days, sandbox).await?;
    drop(client);

    Ok(json!({
        "object": "metric_history",
        "id": metric.as_str(),
        "currency": "USD",
        "days": days,
        "environment": if sandbox { "sandbox" } else { "production" },
        "resolution": "day",
        "value": number(history.value),
        "previous_value": history.previous_value.map(number),
        "values": history.values.map(|points| points.into_iter().map(|point| json!({
            "date": point.date,
            "value": number(point.value),
        })).collect::<Vec<_>>()),
        "last_updated_at": now.timestamp_millis(),
    }))
}

fn metric_error() -> V2Error {
    V2Error::param(
        format!("metric must be one of {}.", HISTORY_METRICS.join(", ")),
        "metric",
    )
}

// ---- Parameter helpers ----------------------------------------------------------------------

/// The first value of a query parameter (`c.req.query(name)` in Hono reads the first too).
fn first<'a>(query: &'a [(String, String)], name: &str) -> Option<&'a str> {
    query
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

/// A JSON number the way `JSON.stringify` writes it: an integral value has no `.0`.
fn number(value: f64) -> serde_json::Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// `Math.round(n * 100) / 100`, including `Math.round`'s ties-toward-+∞ rule.
fn round2(n: f64) -> f64 {
    let rounded = js_round(n * 100.0) / 100.0;
    // `-0` is `0` in JSON; serde would write "-0.0".
    if rounded == 0.0 { 0.0 } else { rounded }
}

// ---- Overview -------------------------------------------------------------------------------

/// The six values of one overview call.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OverviewValues {
    active_trials: i64,
    active_subscriptions: i64,
    mrr: f64,
    revenue: f64,
    new_customers: i64,
    active_users: i64,
}

impl OverviewValues {
    pub(crate) fn metric(&self, id: &str) -> Option<f64> {
        Some(match id {
            "active_trials" => self.active_trials as f64,
            "active_subscriptions" => self.active_subscriptions as f64,
            "mrr" => self.mrr,
            "revenue" => self.revenue,
            "new_customers" => self.new_customers as f64,
            "active_users" => self.active_users as f64,
            _ => return None,
        })
    }

    fn get(&self, id: &str) -> Value {
        self.metric(id)
            .map(number)
            .unwrap_or_else(|| panic!("not an overview metric: {id}"))
    }
}

/// `overviewValues`: four reads, then the arithmetic in the table's order.
pub(crate) async fn load_overview(
    client: &fr_db::Client,
    project_id: &str,
    now: DateTime<Utc>,
    sandbox: bool,
) -> Result<OverviewValues, V2Error> {
    let subscriptions = fr_db::metrics::subscriptions(client, project_id, sandbox).await?;
    let products = fr_db::metrics::products(client, project_id).await?;
    let since = now - chrono::Duration::milliseconds(28 * DAY_MS);
    let revenue = fr_db::metrics::revenue_rows(client, project_id, sandbox, since, now).await?;
    let customers = fr_db::metrics::customers_seen(client, project_id).await?;
    Ok(compute_overview(
        &subscriptions,
        &products,
        &revenue,
        &customers,
        now,
    ))
}

/// The pure part of `overviewValues`, over rows already filtered by environment.
fn compute_overview(
    subscriptions: &[SubscriptionMetricRow],
    products: &[ProductRow],
    revenue_rows: &[f64],
    customers: &[CustomerSeenRow],
    now: DateTime<Utc>,
) -> OverviewValues {
    let since = now - chrono::Duration::milliseconds(28 * DAY_MS);
    let mut active_trials = 0;
    let mut active_subscriptions = 0;
    let mut mrr = 0.0;
    for subscription in subscriptions {
        // A refunded subscription and a promotional grant never count (the refund already ends
        // access below; the grant is not a sale).
        if subscription.refunded_at.is_some() || subscription.store == "promotional" {
            continue;
        }
        if let Some(end) = subscription_access_ends_at(subscription)
            && end <= now
        {
            continue;
        }
        if subscription.period_type == "trial" {
            active_trials += 1;
            continue;
        }
        active_subscriptions += 1;
        let usd = subscription
            .price_usd
            .or_else(|| {
                (subscription.price_currency.as_deref() == Some("USD"))
                    .then_some(subscription.price_amount)
                    .flatten()
            })
            .unwrap_or(0.0);
        let factor = monthly_factor(
            subscription_product_duration(subscription, products),
            subscription.expires_date,
            subscription.purchase_date,
        );
        mrr += usd * factor;
    }
    OverviewValues {
        active_trials,
        active_subscriptions,
        mrr: round2(mrr),
        revenue: round2(revenue_rows.iter().sum()),
        new_customers: customers
            .iter()
            .filter(|row| row.first_seen >= since && row.first_seen <= now)
            .count() as i64,
        active_users: customers
            .iter()
            .filter(|row| row.last_seen >= since && row.last_seen <= now)
            .count() as i64,
    }
}

/// `accessEndsAt` (`packages/core/src/entitlements.ts`) over a row: a refund ends access at the
/// refund time, a grace period extends it to its end, otherwise the store expiry. `None` never ends.
fn subscription_access_ends_at(subscription: &SubscriptionMetricRow) -> Option<DateTime<Utc>> {
    if let Some(refunded_at) = subscription.refunded_at {
        return Some(refunded_at);
    }
    let expires = subscription.expires_date?;
    match subscription.grace_period_expires_date {
        Some(grace) if grace > expires => Some(grace),
        _ => Some(expires),
    }
}

/// The product duration the catalog gives this subscription, most specific key first.
fn subscription_product_duration<'a>(
    subscription: &SubscriptionMetricRow,
    products: &'a [ProductRow],
) -> Option<&'a str> {
    product_duration(
        &ProductIdentity {
            store: &subscription.store,
            product_identifier: &subscription.product_identifier,
            product_plan_identifier: subscription.product_plan_identifier.as_deref(),
        },
        subscription.app_id.as_deref(),
        products,
    )
}

/// `for (const k of productKeysFor(s))`: a product of the same app wins, then any product of the
/// project with that store identifier; a product without a duration is skipped.
fn product_duration<'a>(
    identity: &ProductIdentity<'_>,
    app_id: Option<&str>,
    products: &'a [ProductRow],
) -> Option<&'a str> {
    for key in product_keys_for(identity) {
        let same_app = products.iter().find(|product| {
            product.store_identifier == key && Some(product.app_id.as_str()) == app_id
        });
        // A key with no product moves on to the next key (the TypeScript's `find` returns
        // undefined and the loop continues), it does not give up on the whole lookup.
        let Some(product) = same_app.or_else(|| {
            products
                .iter()
                .find(|product| product.store_identifier == key)
        }) else {
            continue;
        };
        match product.duration.as_deref() {
            Some(duration) if !duration.is_empty() => return Some(duration),
            _ => {}
        }
    }
    None
}

/// `monthlyFactor(duration) ?? (expiresDate ? 30 * DAY / max(DAY, expires - purchased) : 0)`.
fn monthly_factor(
    duration: Option<&str>,
    expires: Option<DateTime<Utc>>,
    purchased: DateTime<Utc>,
) -> f64 {
    if let Some(factor) = mrr_factor(duration) {
        return factor;
    }
    match expires {
        Some(expires) => {
            let length = (expires - purchased).num_milliseconds().max(DAY_MS);
            30.0 * DAY_MS as f64 / length as f64
        }
        None => 0.0,
    }
}

// ---- History --------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HistoryMetric {
    ActiveTrials,
    ActiveSubscriptions,
    Mrr,
    Revenue,
    NewCustomers,
    ActiveUsers,
}

impl HistoryMetric {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "active_trials" => Self::ActiveTrials,
            "active_subscriptions" => Self::ActiveSubscriptions,
            "mrr" => Self::Mrr,
            "revenue" => Self::Revenue,
            "new_customers" => Self::NewCustomers,
            "active_users" => Self::ActiveUsers,
            _ => return None,
        })
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ActiveTrials => "active_trials",
            Self::ActiveSubscriptions => "active_subscriptions",
            Self::Mrr => "mrr",
            Self::Revenue => "revenue",
            Self::NewCustomers => "new_customers",
            Self::ActiveUsers => "active_users",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HistoryPoint {
    pub(crate) date: String,
    pub(crate) value: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MetricHistory {
    pub(crate) value: f64,
    pub(crate) previous_value: Option<f64>,
    pub(crate) values: Option<Vec<HistoryPoint>>,
}

/// `metricHistory`: one read of the customers or of the ledger, and (for the live cards) the
/// overview reads too, exactly like the TypeScript.
pub(crate) async fn metric_history(
    client: &fr_db::Client,
    project_id: &str,
    now: DateTime<Utc>,
    metric: HistoryMetric,
    days: i64,
    sandbox: bool,
) -> Result<MetricHistory, V2Error> {
    if matches!(
        metric,
        HistoryMetric::NewCustomers | HistoryMetric::ActiveUsers
    ) {
        let customers = fr_db::metrics::customers_seen(client, project_id).await?;
        return Ok(customer_history(&customers, now, metric, days));
    }

    let (since, prev_since, starts) = history_days(now, days);
    // `ledger` is read from `min(prevSince, starts[0])`; a row whose period still reaches into the
    // window stays (its `expires_at`, or none).
    let from = prev_since.min(starts[0]);
    let from = DateTime::from_timestamp_millis(from).unwrap_or(now);
    let rows = fr_db::metrics::ledger_rows(client, project_id, sandbox, now, from).await?;
    let ledger = Ledger::new(&rows);

    if metric == HistoryMetric::Revenue {
        let t = now.timestamp_millis();
        let in_range = |a: i64, b: i64| {
            round2(
                rows.iter()
                    .filter(|row| {
                        let at = row.purchased_at.timestamp_millis();
                        at >= a && at < b
                    })
                    .map(|row| row.revenue_usd)
                    .sum(),
            )
        };
        return Ok(MetricHistory {
            value: in_range(since, t + 1),
            previous_value: Some(in_range(prev_since, since)),
            values: Some(
                starts
                    .iter()
                    .map(|&start| HistoryPoint {
                        date: iso_day(start),
                        value: in_range(start, (start + DAY_MS).min(t + 1)),
                    })
                    .collect(),
            ),
        });
    }

    // The live point and `value` come from the subscriptions table, not the ledger.
    let products = fr_db::metrics::products(client, project_id).await?;
    let live = load_overview(client, project_id, now, sandbox).await?;
    let live_value = live.metric(metric.as_str()).unwrap_or(0.0);
    let last = starts.len() - 1;
    let values = starts
        .iter()
        .enumerate()
        .map(|(index, &start)| HistoryPoint {
            date: iso_day(start),
            value: if index == last {
                live_value
            } else {
                pick(&ledger.snapshot(&products, start + DAY_MS - 1), metric)
            },
        })
        .collect();
    Ok(MetricHistory {
        value: live_value,
        previous_value: Some(pick(&ledger.snapshot(&products, since), metric)),
        values: Some(values),
    })
}

/// The customer cards: sums per day for new customers, nothing for active customers (only the
/// latest visit is stored).
fn customer_history(
    customers: &[CustomerSeenRow],
    now: DateTime<Utc>,
    metric: HistoryMetric,
    days: i64,
) -> MetricHistory {
    let (since, prev_since, starts) = history_days(now, days);
    let t = now.timestamp_millis();
    let in_window = |x: i64| x >= since && x <= t;
    if metric == HistoryMetric::ActiveUsers {
        return MetricHistory {
            value: customers
                .iter()
                .filter(|row| in_window(row.last_seen.timestamp_millis()))
                .count() as f64,
            previous_value: None,
            values: None,
        };
    }
    let first: Vec<i64> = customers
        .iter()
        .map(|row| row.first_seen.timestamp_millis())
        .collect();
    MetricHistory {
        value: first.iter().filter(|&&x| in_window(x)).count() as f64,
        previous_value: Some(
            first
                .iter()
                .filter(|&&x| x >= prev_since && x < since)
                .count() as f64,
        ),
        values: Some(
            starts
                .iter()
                .map(|&start| HistoryPoint {
                    date: iso_day(start),
                    value: first
                        .iter()
                        .filter(|&&x| x >= start && x < start + DAY_MS && x <= t)
                        .count() as f64,
                })
                .collect(),
        ),
    }
}

/// `since`, `prevSince` and the `days` UTC midnights ending today.
fn history_days(now: DateTime<Utc>, days: i64) -> (i64, i64, Vec<i64>) {
    let t = now.timestamp_millis();
    let since = t - days * DAY_MS;
    let prev_since = t - 2 * days * DAY_MS;
    let today = now.date_naive();
    let today_start = today
        .and_hms_opt(0, 0, 0)
        .map(|midnight| midnight.and_utc().timestamp_millis())
        .unwrap_or(t);
    let starts = (0..days)
        .map(|i| today_start - (days - 1 - i) * DAY_MS)
        .collect();
    (since, prev_since, starts)
}

/// The trial / subscription / MRR snapshots rebuilt from the transaction ledger.
struct Ledger<'a> {
    rows: &'a [LedgerRow],
    /// `(store, store_transaction_id)` → the refund's purchase time, reversals applied.
    refund_at: HashMap<(String, String), i64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Snapshot {
    trials: i64,
    subs: i64,
    mrr: f64,
}

impl<'a> Ledger<'a> {
    fn new(rows: &'a [LedgerRow]) -> Self {
        let mut refund_at = HashMap::new();
        for row in rows {
            if row.kind == "refund" {
                refund_at.insert(
                    (row.store.clone(), row.store_transaction_id.clone()),
                    row.purchased_at.timestamp_millis(),
                );
            }
        }
        // A reversed refund gives the period back (the refund row stays, the reversal cancels it).
        for row in rows {
            if row.kind == "refund_reversal" {
                refund_at.remove(&(row.store.clone(), row.store_transaction_id.clone()));
            }
        }
        Self { rows, refund_at }
    }

    /// Trials, subscriptions and MRR at `at` (epoch milliseconds): one period per customer, store
    /// and app, the newest purchase winning when two overlap (an upgrade).
    fn snapshot(&self, products: &[ProductRow], at: i64) -> Snapshot {
        let mut current: HashMap<String, &LedgerRow> = HashMap::new();
        // The TypeScript keeps a `Map`: iteration is insertion order, and replacing a value
        // (`set` on an existing key) keeps the key where it first went in. The order decides how
        // the MRR contributions are summed, so it decides the rounding of the last cent.
        let mut order: Vec<String> = Vec::new();
        for row in self.rows {
            if !matches!(row.kind.as_str(), "trial" | "purchase" | "renewal")
                || row.store == "promotional"
            {
                continue;
            }
            let start = row.purchased_at.timestamp_millis();
            let end = row
                .expires_at
                .map(|expires| expires.timestamp_millis())
                .unwrap_or(i64::MAX)
                .min(
                    self.refund_at
                        .get(&(row.store.clone(), row.store_transaction_id.clone()))
                        .copied()
                        .unwrap_or(i64::MAX),
                );
            if start > at || end <= at {
                continue;
            }
            let key = format!(
                "{}:{}:{}",
                row.customer_id,
                row.store,
                row.app_id.as_deref().unwrap_or("")
            );
            match current.get(&key) {
                Some(existing) if existing.purchased_at >= row.purchased_at => {}
                Some(_) => {
                    current.insert(key, row);
                }
                None => {
                    order.push(key.clone());
                    current.insert(key, row);
                }
            }
        }
        let mut snapshot = Snapshot {
            trials: 0,
            subs: 0,
            mrr: 0.0,
        };
        for key in &order {
            let row = current[key];
            if row.kind == "trial" {
                snapshot.trials += 1;
                continue;
            }
            snapshot.subs += 1;
            let factor = monthly_factor(
                ledger_product_duration(
                    row.product_identifier.as_str(),
                    row.app_id.as_deref(),
                    products,
                ),
                row.expires_at,
                row.purchased_at,
            );
            snapshot.mrr += row.revenue_usd * factor;
        }
        snapshot
    }
}

/// The catalog duration the ledger's factor reads: `products.find(p => p.storeIdentifier ===
/// x.productIdentifier && p.appId === x.appId) ?? products.find(p => p.storeIdentifier === …)`.
///
/// Unlike [`product_duration`] (which follows `productKeysFor` for the overview's subscriptions),
/// `metric-history.ts`'s `ledger` ignores `product_plan_identifier` and the App Store `:upFront`
/// variant: a transaction whose product is only in the catalog under a plan key falls back to the
/// length of its own period.
fn ledger_product_duration<'a>(
    product_identifier: &str,
    app_id: Option<&str>,
    products: &'a [ProductRow],
) -> Option<&'a str> {
    let same_app = products.iter().find(|product| {
        product.store_identifier == product_identifier && Some(product.app_id.as_str()) == app_id
    });
    let product = same_app.or_else(|| {
        products
            .iter()
            .find(|product| product.store_identifier == product_identifier)
    })?;
    product
        .duration
        .as_deref()
        .filter(|duration| !duration.is_empty())
}

/// `pick`: the snapshot's value for one live metric, MRR rounded like the cards.
fn pick(snapshot: &Snapshot, metric: HistoryMetric) -> f64 {
    match metric {
        HistoryMetric::ActiveTrials => snapshot.trials as f64,
        HistoryMetric::ActiveSubscriptions => snapshot.subs as f64,
        HistoryMetric::Mrr => round2(snapshot.mrr),
        _ => unreachable!("not a snapshot metric: {metric:?}"),
    }
}

/// `monthlyHistories` (`services/metric-history.ts`): one point per UTC calendar month, oldest
/// first, the last being the month so far. Verified Metrics' Line charts read this.
pub(crate) async fn monthly_histories(
    client: &fr_db::Client,
    project_id: &str,
    now: DateTime<Utc>,
    metrics: &[HistoryMetric],
    months: i64,
    sandbox: bool,
) -> Result<serde_json::Map<String, serde_json::Value>, V2Error> {
    let t = now.timestamp_millis();
    let first = now
        .date_naive()
        .with_day(1)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|midnight| midnight.and_utc().timestamp_millis())
        .unwrap_or(t);
    let mut starts = Vec::with_capacity(months as usize);
    for index in 0..months {
        // Walk back by whole months from the first of this month.
        let months_back = months - 1 - index;
        let year = now.year();
        let month = now.month() as i64 - months_back;
        let (year, month) = (
            year + (month - 1).div_euclid(12) as i32,
            (month - 1).rem_euclid(12) + 1,
        );
        let start = chrono::NaiveDate::from_ymd_opt(year, month as u32, 1)
            .and_then(|date| date.and_hms_opt(0, 0, 0))
            .map(|midnight| midnight.and_utc().timestamp_millis())
            .unwrap_or(first);
        starts.push(start);
    }
    let ends: Vec<i64> = starts
        .iter()
        .enumerate()
        .map(|(index, _)| {
            if index == starts.len() - 1 {
                t + 1
            } else {
                starts[index + 1]
            }
        })
        .collect();
    let label = |ms: i64| {
        DateTime::from_timestamp_millis(ms)
            .map(|at| at.format("%Y-%m").to_string())
            .unwrap_or_default()
    };
    let mut out = serde_json::Map::new();
    let wanted: std::collections::BTreeSet<&str> =
        metrics.iter().map(|metric| metric.as_str()).collect();
    if wanted.contains("active_users") {
        out.insert("active_users".to_owned(), Value::Null);
    }
    if wanted.contains("new_customers") {
        let from = DateTime::from_timestamp_millis(starts[0]).unwrap_or(now);
        let customers = fr_db::metrics::customers_seen(client, project_id).await?;
        let first: Vec<i64> = customers
            .iter()
            .filter(|row| row.first_seen >= from && row.first_seen <= now)
            .map(|row| row.first_seen.timestamp_millis())
            .collect();
        out.insert(
            "new_customers".to_owned(),
            Value::Array(
                starts
                    .iter()
                    .enumerate()
                    .map(|(index, &start)| {
                        let end = ends[index];
                        json!({
                            "date": label(start),
                            "value": first.iter().filter(|&&x| x >= start && x < end).count() as i64,
                        })
                    })
                    .collect(),
            ),
        );
    }
    let ledger_metrics: Vec<HistoryMetric> = metrics
        .iter()
        .copied()
        .filter(|metric| {
            matches!(
                metric,
                HistoryMetric::Revenue
                    | HistoryMetric::Mrr
                    | HistoryMetric::ActiveSubscriptions
                    | HistoryMetric::ActiveTrials
            )
        })
        .collect();
    if ledger_metrics.is_empty() {
        return Ok(out);
    }
    let from = DateTime::from_timestamp_millis(starts[0]).unwrap_or(now);
    let rows = fr_db::metrics::ledger_rows(client, project_id, sandbox, now, from).await?;
    let ledger = Ledger::new(&rows);
    if wanted.contains("revenue") {
        out.insert(
            "revenue".to_owned(),
            Value::Array(
                starts
                    .iter()
                    .enumerate()
                    .map(|(index, &start)| {
                        let end = ends[index];
                        let total: f64 = rows
                            .iter()
                            .filter(|row| {
                                let at = row.purchased_at.timestamp_millis();
                                at >= start && at < end
                            })
                            .map(|row| row.revenue_usd)
                            .sum();
                        json!({ "date": label(start), "value": round2(total) })
                    })
                    .collect(),
            ),
        );
    }
    let needs_snapshot = ledger_metrics
        .iter()
        .any(|metric| *metric != HistoryMetric::Revenue);
    let products = if needs_snapshot {
        fr_db::metrics::products(client, project_id).await?
    } else {
        Vec::new()
    };
    let snaps: Vec<Option<Snapshot>> = if needs_snapshot {
        starts
            .iter()
            .enumerate()
            .map(|(index, _)| {
                if index == starts.len() - 1 {
                    None
                } else {
                    Some(ledger.snapshot(&products, ends[index] - 1))
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    let live = if needs_snapshot {
        Some(load_overview(client, project_id, now, sandbox).await?)
    } else {
        None
    };
    for metric in [
        HistoryMetric::Mrr,
        HistoryMetric::ActiveSubscriptions,
        HistoryMetric::ActiveTrials,
    ] {
        if !wanted.contains(metric.as_str()) {
            continue;
        }
        out.insert(
            metric.as_str().to_owned(),
            Value::Array(
                starts
                    .iter()
                    .enumerate()
                    .map(|(index, &start)| {
                        let value = match snaps[index] {
                            Some(snapshot) => pick(&snapshot, metric),
                            None => live
                                .as_ref()
                                .map(|live| live.metric(metric.as_str()).unwrap_or(0.0))
                                .unwrap_or(0.0),
                        };
                        json!({ "date": label(start), "value": value })
                    })
                    .collect(),
            ),
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn base_subscription() -> SubscriptionMetricRow {
        SubscriptionMetricRow {
            app_id: Some("app_ios".to_owned()),
            store: "app_store".to_owned(),
            product_identifier: "pro_monthly".to_owned(),
            product_plan_identifier: None,
            purchase_date: at("2026-08-27T12:00:00Z"),
            expires_date: Some(at("2026-09-26T12:00:00Z")),
            grace_period_expires_date: None,
            refunded_at: None,
            period_type: "normal".to_owned(),
            price_amount: Some(9.99),
            price_currency: Some("USD".to_owned()),
            price_usd: Some(9.99),
        }
    }

    fn product(app_id: &str, store_identifier: &str, duration: Option<&str>) -> ProductRow {
        ProductRow {
            app_id: app_id.to_owned(),
            store_identifier: store_identifier.to_owned(),
            duration: duration.map(str::to_owned),
        }
    }

    fn customer(first_seen: &str, last_seen: &str) -> CustomerSeenRow {
        CustomerSeenRow {
            first_seen: at(first_seen),
            last_seen: at(last_seen),
        }
    }

    #[test]
    fn mrr_uses_the_chart_engine_table_and_the_period_fallback() {
        let now = at("2026-09-01T12:00:00Z");
        let products = vec![
            product("app_ios", "pro_annual", Some("P1Y")),
            product("app_ios", "pro_weekly", Some("P1W")),
            product("app_test", "pro_monthly", Some("P1M")),
        ];
        let mut annual = base_subscription();
        annual.product_identifier = "pro_annual".to_owned();
        annual.price_usd = Some(59.99);
        annual.price_amount = Some(59.99);
        annual.expires_date = Some(at("2027-06-28T12:00:00Z"));

        let mut weekly = base_subscription();
        weekly.product_identifier = "pro_weekly".to_owned();
        weekly.price_usd = Some(2.99);
        weekly.price_amount = Some(2.99);

        // No catalog duration: 30 days over the length of the current period.
        let mut unknown = base_subscription();
        unknown.product_identifier = "legacy_monthly".to_owned();

        // price_usd null: a USD price_amount counts, any other currency does not.
        let mut usd_amount = base_subscription();
        usd_amount.price_usd = None;
        usd_amount.price_amount = Some(7.5);
        let mut eur_amount = base_subscription();
        eur_amount.price_usd = None;
        eur_amount.price_currency = Some("EUR".to_owned());

        let values = compute_overview(
            &[annual, weekly, unknown, usd_amount, eur_amount],
            &products,
            &[],
            &[],
            now,
        );
        let expected = round2(59.99 / 12.0 + 2.99 * 4.0 + 9.99 + 7.5);
        assert_eq!(values.active_subscriptions, 5);
        assert_eq!(values.mrr, expected);
    }

    #[test]
    fn duration_tries_every_product_key() {
        let now = at("2026-09-01T12:00:00Z");
        // The catalog only has the `:upFront` key of an App Store product: `productKeysFor` must
        // move on from the missing bare key to it (a `?` on the first key would stop the lookup).
        let products = vec![product("app_ios", "legacy_plan:upFront", Some("P1Y"))];
        let mut upfront = base_subscription();
        upfront.product_identifier = "legacy_plan".to_owned();
        upfront.price_usd = Some(120.0);
        upfront.price_amount = Some(120.0);
        upfront.expires_date = Some(at("2027-08-27T12:00:00Z"));
        // A Google plan key: `product:plan` first, then the bare identifier.
        let products_plan = vec![product("app_play", "pro:monthly", Some("P3M"))];
        let mut planned = base_subscription();
        planned.app_id = Some("app_play".to_owned());
        planned.store = "play_store".to_owned();
        planned.product_identifier = "pro".to_owned();
        planned.product_plan_identifier = Some("monthly".to_owned());
        planned.price_usd = Some(9.0);
        planned.price_amount = Some(9.0);

        let values = compute_overview(&[upfront], &products, &[], &[], now);
        assert_eq!(values.mrr, 10.0);
        let values = compute_overview(&[planned], &products_plan, &[], &[], now);
        assert_eq!(values.mrr, 3.0);
    }

    #[test]
    fn access_ends_at_matches_the_core() {
        let mut expired = base_subscription();
        expired.expires_date = Some(at("2026-08-31T12:00:00Z"));
        let mut grace = base_subscription();
        grace.expires_date = Some(at("2026-08-31T12:00:00Z"));
        grace.grace_period_expires_date = Some(at("2026-09-16T12:00:00Z"));
        let mut refunded = base_subscription();
        refunded.refunded_at = Some(at("2026-08-20T10:00:00Z"));
        let mut lifetime = base_subscription();
        lifetime.expires_date = None;

        for row in [expired, grace, refunded, lifetime] {
            let mut subscription = fr_core::types::Subscription::new(
                row.product_identifier.clone(),
                fr_core::types::Store::AppStore,
                row.purchase_date,
                row.purchase_date,
                row.expires_date,
                fr_core::types::PeriodType::Normal,
            );
            subscription.grace_period_expires_date = row.grace_period_expires_date;
            subscription.refunded_at = row.refunded_at;
            assert_eq!(
                subscription_access_ends_at(&row),
                fr_core::entitlements::access_ends_at(&subscription)
            );
        }
    }

    #[test]
    fn history_days_are_utc_midnights_ending_today() {
        let now = at("2026-09-01T12:34:56.789Z");
        let (since, prev_since, starts) = history_days(now, 7);
        assert_eq!(since, now.timestamp_millis() - 7 * DAY_MS);
        assert_eq!(prev_since, now.timestamp_millis() - 14 * DAY_MS);
        assert_eq!(starts.len(), 7);
        assert_eq!(iso_day(starts[0]), "2026-08-26");
        assert_eq!(iso_day(starts[6]), "2026-09-01");
        assert_eq!(starts[6] % DAY_MS, 0);
    }

    #[test]
    fn customer_history_counts_the_previous_window_and_days() {
        let now = at("2026-09-01T12:00:00Z");
        let customers = vec![
            customer("2026-05-24T12:00:00Z", "2026-08-31T12:00:00Z"),
            customer("2026-08-22T12:00:00Z", "2026-08-30T12:00:00Z"),
            customer("2026-08-29T12:00:00Z", "2026-09-01T11:00:00Z"),
            customer("2026-05-24T12:00:00Z", "2026-07-23T12:00:00Z"),
        ];
        let new = customer_history(&customers, now, HistoryMetric::NewCustomers, 7);
        assert_eq!(new.value, 1.0);
        assert_eq!(new.previous_value, Some(1.0));
        let points = new.values.unwrap();
        assert_eq!(points.len(), 7);
        assert_eq!(points[0].date, "2026-08-26");
        assert_eq!(points[3].date, "2026-08-29");
        assert_eq!(points[3].value, 1.0);
        assert_eq!(points[6].date, "2026-09-01");
        assert_eq!(points[6].value, 0.0);
        let active = customer_history(&customers, now, HistoryMetric::ActiveUsers, 7);
        assert_eq!(active.value, 3.0);
        assert_eq!(active.previous_value, None);
        assert_eq!(active.values, None);
    }

    #[test]
    fn snapshots_cut_periods_at_refunds_and_give_them_back_on_reversal() {
        let row = |customer: &str,
                   id: &str,
                   kind: &str,
                   purchased: &str,
                   expires: Option<&str>,
                   usd: f64| LedgerRow {
            customer_id: customer.to_owned(),
            app_id: Some("app_ios".to_owned()),
            store: "app_store".to_owned(),
            store_transaction_id: id.to_owned(),
            product_identifier: "pro_monthly".to_owned(),
            kind: kind.to_owned(),
            purchased_at: at(purchased),
            expires_at: expires.map(at),
            revenue_usd: usd,
        };
        let rows = vec![
            row(
                "cus_1",
                "t1",
                "purchase",
                "2026-08-26T12:00:00Z",
                Some("2026-09-25T12:00:00Z"),
                12.0,
            ),
            row("cus_1", "t1", "refund", "2026-08-28T12:00:00Z", None, -12.0),
            row(
                "cus_1",
                "t1",
                "refund_reversal",
                "2026-08-30T12:00:00Z",
                None,
                12.0,
            ),
            row(
                "cus_2",
                "t3",
                "trial",
                "2026-08-26T12:00:00Z",
                Some("2026-09-02T12:00:00Z"),
                0.0,
            ),
        ];
        let products = vec![product("app_ios", "pro_monthly", Some("P1M"))];
        let refunded_only: Vec<LedgerRow> = rows[..2].to_vec();
        let ledger = Ledger::new(&refunded_only);
        let at_time = |value: &str| ledger.snapshot(&products, at(value).timestamp_millis());
        // Before the refund: one paid period.
        assert_eq!(at_time("2026-08-27T12:00:00Z").subs, 1);
        assert_eq!(at_time("2026-08-27T12:00:00Z").mrr, 12.0);
        // The refund ends the period at its own time.
        assert_eq!(at_time("2026-08-28T12:00:00Z").subs, 0);
        assert_eq!(at_time("2026-08-29T12:00:00Z").subs, 0);

        // A reversal of the same store transaction cancels the refund for every instant: the
        // TypeScript deletes the refund from its map whatever the reversal's own time.
        let ledger = Ledger::new(&rows);
        let at_time = |value: &str| ledger.snapshot(&products, at(value).timestamp_millis());
        assert_eq!(at_time("2026-08-27T12:00:00Z").subs, 1);
        assert_eq!(at_time("2026-08-29T12:00:00Z").subs, 1);
        assert_eq!(at_time("2026-08-31T12:00:00Z").subs, 1);
        assert_eq!(at_time("2026-08-31T12:00:00Z").mrr, 12.0);
        // The trial is not a paid subscription.
        assert_eq!(at_time("2026-08-31T12:00:00Z").trials, 1);
    }

    #[test]
    fn ledger_product_duration_ignores_plan_variants() {
        let products = vec![
            product("app_ios", "pro_monthly:upFront", Some("P1Y")),
            product("app_test", "pro_monthly", Some("P1M")),
        ];
        // The ledger's plain lookup is app-specific first, then identifier-only: it never follows
        // `productKeysFor`, so the `:upFront` variant is invisible and the Test Store product wins.
        assert_eq!(
            ledger_product_duration("pro_monthly", Some("app_ios"), &products),
            Some("P1M")
        );
        assert_eq!(
            ledger_product_duration("pro_monthly", Some("app_missing"), &products),
            Some("P1M")
        );
        assert_eq!(
            ledger_product_duration("pro_monthly:upFront", Some("app_ios"), &products),
            Some("P1Y")
        );
        assert_eq!(
            ledger_product_duration("unknown", Some("app_ios"), &products),
            None
        );
    }

    #[test]
    fn snapshots_sum_in_map_insertion_order() {
        // With these IEEE 754 values the forward order sums to 1 and the reverse order to 0, while
        // the rounded cents differ (1 vs 0). The TypeScript sums in its Map's insertion order.
        let row = |customer: &str, usd: f64| LedgerRow {
            customer_id: customer.to_owned(),
            app_id: Some("app_ios".to_owned()),
            store: "app_store".to_owned(),
            store_transaction_id: format!("tx_{customer}"),
            product_identifier: "pro_monthly".to_owned(),
            kind: "purchase".to_owned(),
            purchased_at: at("2026-08-26T12:00:00Z"),
            expires_at: Some(at("2026-09-26T12:00:00Z")),
            revenue_usd: usd,
        };
        let products = vec![product("app_ios", "pro_monthly", Some("P1M"))];
        let forward = vec![
            row("c1", 1e16),
            row("c2", 1.0),
            row("c3", -1e16),
            row("c4", 1.0),
        ];
        let mut backward = forward.clone();
        backward.reverse();
        let at_time = at("2026-08-27T12:00:00Z").timestamp_millis();
        assert_eq!(Ledger::new(&forward).snapshot(&products, at_time).mrr, 1.0);
        assert_eq!(Ledger::new(&backward).snapshot(&products, at_time).mrr, 0.0);
    }

    #[test]
    fn query_pairs_keep_order_and_duplicates() {
        use axum::extract::Query;
        let uri =
            "/v2/projects/p/metrics/history?metric=mrr&days=7&environment=sandbox&metric=revenue"
                .parse()
                .unwrap();
        let Query(pairs) = Query::<Vec<(String, String)>>::try_from_uri(&uri).unwrap();
        assert_eq!(
            pairs,
            vec![
                ("metric".to_owned(), "mrr".to_owned()),
                ("days".to_owned(), "7".to_owned()),
                ("environment".to_owned(), "sandbox".to_owned()),
                ("metric".to_owned(), "revenue".to_owned()),
            ]
        );
        // Percent-decoding and `+` as a space, like URLSearchParams.
        let uri = "/x?environment=%73andbox&q=a+b".parse().unwrap();
        let Query(pairs) = Query::<Vec<(String, String)>>::try_from_uri(&uri).unwrap();
        assert_eq!(
            pairs,
            vec![
                ("environment".to_owned(), "sandbox".to_owned()),
                ("q".to_owned(), "a b".to_owned()),
            ]
        );
    }

    #[test]
    fn query_parameters_follow_number_and_first_value() {
        assert_eq!(js_number(""), Some(0.0));
        assert_eq!(js_number(" 7 "), Some(7.0));
        assert_eq!(js_number("1e1"), Some(10.0));
        assert_eq!(js_number("0x10"), Some(16.0));
        assert_eq!(js_number("-0x10"), None);
        assert_eq!(js_number("7abc"), None);
        assert_eq!(js_number("Infinity"), None);
        let query = vec![
            ("currency".to_owned(), "EUR".to_owned()),
            ("currency".to_owned(), "USD".to_owned()),
        ];
        assert_eq!(first(&query, "currency"), Some("EUR"));
    }

    #[test]
    fn round2_rounds_ties_like_javascript() {
        assert_eq!(round2(1.005), 1.0);
        assert_eq!(round2(9.99 + 59.99 / 12.0 + 2.99 * 4.0), 26.95);
        assert_eq!(
            round2(9.99 + 59.99 / 12.0 + 2.99 * 4.0 + 4.99 + 9.99 + 7.5),
            49.43
        );
        assert_eq!(round2(-0.001), 0.0);
    }
}
