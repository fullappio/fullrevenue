//! The Ads API (FullRevenue extension, `prd/ads/PRD.md`): the overview, reward rules, the rewards
//! ledger and its test grant, the AdMob connection (read side, OAuth flow, ad-unit sync and the
//! server-side verification callback), the SDK's reward poll and the Apple Search Ads report and
//! name sync.
//!
//! Sources, ported literally:
//! - `apps/server/src/routes/v2/ads.ts` (routes, bodies, shapes);
//! - `apps/server/src/routes/ads-public.ts` (the SSV and OAuth callback routes);
//! - `apps/server/src/services/ads/overview.ts` (`loadAdsOverview` and its SQL);
//! - `apps/server/src/services/ads/rewards.ts` (`recordReward`, `pollReward`, `verificationShape`);
//! - `apps/server/src/services/ads/admob.ts` (`admobShape`, `startAdMobConnect`,
//!   `finishAdMobConnect`, `syncAdMob`, `disconnectAdMob`);
//! - `apps/server/src/services/ads/admob-ssv.ts` (the verifier-key cache and `verifyAdMobCallback`);
//! - `apps/server/src/services/ads/apple-ads.ts` (`appleAdsReport`, `syncAppleAdsNames`, the ES256
//!   client secret);
//! - `apps/server/src/services/virtual-currencies.ts` (`adjust`);
//! - `packages/core/src/ads/index.ts` (the aggregation, reward shapes, callback parsing and the DER
//!   to P-1363 signature conversion).
//!
//! Every Google and Apple call rides the deployment's [`crate::webhook_delivery::HttpTransport`]
//! (`with_ads_transport`); tests inject a fake Google or Apple, so no test reaches the network.
//!
//! Gaps versus the TypeScript, recorded in the block report: the ECB refresh (this port reads
//! `fx_rates` and the bundled table, it never fetches); the nightly AdMob refresh from the tick
//! (`refreshDueAdMob`); webhook and integration fan-out for the reward's
//! `VIRTUAL_CURRENCY_TRANSACTION` event (`recordRawEvent` keeps the event row only). An
//! entitlement reward goes through the purchase pipeline (`crate::receipts::apply_promotional`).

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Duration, NaiveDate, SecondsFormat, Utc};
use fr_db::ads as ads_db;
use fr_db::js::number as jsnum;
use fr_secrets::{SecretKey, SecretUpdate, merge_secrets, unseal};
use p256::ecdsa::signature::{Signer as _, Verifier as _};
use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
use p256::pkcs8::{DecodePrivateKey, DecodePublicKey};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::AppState;
use crate::v2::{
    V2Error, authorize, database, first, form_encode, list_of, not_found, page_limit, read_json,
    request_now, zod_issue,
};
use crate::webhook_delivery::{HttpError, HttpRequest, HttpResponse};

/// The ranges the dashboard offers, in `RANGES` order.
const RANGES: [&str; 4] = ["7d", "28d", "90d", "12m"];

/// `AD_TYPES` (`packages/core/src/ads/index.ts`).
const AD_REVENUE: &str = "rc_ads_ad_revenue";
const AD_DISPLAYED: &str = "rc_ads_ad_displayed";
const AD_OPENED: &str = "rc_ads_ad_opened";
const AD_LOADED: &str = "rc_ads_ad_loaded";
const AD_FAILED: &str = "rc_ads_ad_failed_to_load";

const AD_DIMENSIONS: [&str; 5] = ["network", "format", "placement", "ad_unit", "mediator"];

const FAILURE_MESSAGES: [(&str, &str); 4] = [
    (
        "user_mismatch",
        "The ad network's user id is not this customer.",
    ),
    (
        "missing_user",
        "The ad network's callback has no user id. Pass the app user id to the network's \
         server-side verification options.",
    ),
    (
        "grant_failed",
        "The reward rule names an in-app currency or entitlement that no longer exists.",
    ),
    (
        "unknown_ad_unit",
        "The callback's ad unit is not one of this project's. Connect AdMob, or name the ad unit \
         on a reward rule.",
    ),
];

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v2/projects/{project_id}/ads/overview", get(overview))
        .route(
            "/v2/projects/{project_id}/ads/reward_rules",
            get(rules_list).post(rules_create),
        )
        .route(
            "/v2/projects/{project_id}/ads/reward_rules/actions/reorder",
            post(rules_reorder),
        )
        .route(
            "/v2/projects/{project_id}/ads/reward_rules/{rule_id}",
            post(rule_update).delete(rule_delete),
        )
        .route(
            "/v2/projects/{project_id}/ads/reward_verifications",
            get(verifications_list),
        )
        .route(
            "/v2/projects/{project_id}/ads/reward_verifications/test",
            post(reward_test),
        )
        .route(
            "/v2/projects/{project_id}/ads/admob",
            get(admob_get).delete(admob_delete),
        )
        .route(
            "/v2/projects/{project_id}/ads/admob/connect",
            post(admob_connect),
        )
        .route(
            "/v2/projects/{project_id}/ads/admob/finish",
            post(admob_finish),
        )
        .route(
            "/v2/projects/{project_id}/ads/admob/refresh",
            post(admob_refresh),
        )
        .route(
            "/v2/projects/{project_id}/ads/apple_search_ads/report",
            get(apple_report),
        )
        .route(
            "/v2/projects/{project_id}/ads/apple_search_ads/sync",
            post(apple_sync),
        )
        // Public, no API key: mounted before the SDK routes in `app.ts`. AdMob calls the SSV URL
        // itself; Google's OAuth redirect lands on the API host, which has no dashboard session.
        .route("/v1/ads/admob/ssv", get(admob_ssv))
        .route("/v1/ads/admob/oauth/callback", get(admob_oauth_callback))
}

// ---- Pure aggregation (`packages/core/src/ads/index.ts`) -------------------------------------

/// One day of a period: `periodDays`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PeriodDays {
    pub days: Vec<String>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub previous_start: DateTime<Utc>,
}

pub(crate) fn period_days(range: &str, now: DateTime<Utc>) -> PeriodDays {
    let n: i64 = match range {
        "7d" => 7,
        "28d" => 28,
        "90d" => 90,
        _ => 365,
    };
    let today = now.date_naive();
    let tomorrow: NaiveDate = today
        .checked_add_days(chrono::Days::new(1))
        .unwrap_or(today);
    let end = tomorrow
        .and_hms_opt(0, 0, 0)
        .map(|date| date.and_utc())
        .unwrap_or(now);
    let start = end - Duration::days(n);
    let days = (0..n)
        .map(|index| {
            (start + Duration::days(index))
                .format("%Y-%m-%d")
                .to_string()
        })
        .collect();
    PeriodDays {
        days,
        start,
        end,
        previous_start: start - Duration::days(n),
    }
}

/// `r2`.
fn r2(n: f64) -> f64 {
    round_to(n, 100.0)
}

/// `r4`.
fn r4(n: f64) -> f64 {
    round_to(n, 10_000.0)
}

fn round_to(n: f64, scale: f64) -> f64 {
    let rounded = fr_core::js::js_round(n * scale) / scale;
    if rounded == 0.0 { 0.0 } else { rounded }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Cell {
    revenue: f64,
    displayed: f64,
    revenue_events: f64,
    clicks: f64,
    loaded: f64,
    failed: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AdTotals {
    pub ad_revenue: f64,
    pub impressions: f64,
    pub ecpm: Option<f64>,
    pub clicks: f64,
    pub ctr: Option<f64>,
    pub loaded: f64,
    pub failed_to_load: f64,
    pub fill_rate: Option<f64>,
    pub revenue_events: f64,
}

impl AdTotals {
    fn json(self) -> Value {
        json!({
            "ad_revenue": jsnum(self.ad_revenue),
            "impressions": jsnum(self.impressions),
            "ecpm": self.ecpm.map(jsnum).unwrap_or(Value::Null),
            "clicks": jsnum(self.clicks),
            "ctr": self.ctr.map(jsnum).unwrap_or(Value::Null),
            "loaded": jsnum(self.loaded),
            "failed_to_load": jsnum(self.failed_to_load),
            "fill_rate": self.fill_rate.map(jsnum).unwrap_or(Value::Null),
            "revenue_events": jsnum(self.revenue_events),
        })
    }
}

/// `impressionsOf`: displayed events, or one per revenue event when the network sent only
/// impression-level revenue.
fn impressions_of(cell: Cell) -> f64 {
    if cell.displayed > 0.0 {
        cell.displayed
    } else {
        cell.revenue_events
    }
}

fn add(cell: &mut Cell, group: &ads_db::AdEventGroupRow, usd: f64) {
    match group.kind.as_str() {
        AD_REVENUE => {
            cell.revenue += usd;
            cell.revenue_events += group.count as f64;
        }
        AD_DISPLAYED => cell.displayed += group.count as f64,
        AD_OPENED => cell.clicks += group.count as f64,
        AD_LOADED => cell.loaded += group.count as f64,
        AD_FAILED => cell.failed += group.count as f64,
        _ => {}
    }
}

/// `groupUsd`: the USD value of a revenue group, or `None` when its currency cannot be converted.
/// Unknown currency means USD (the SDKs always send one).
pub(crate) fn group_usd(group: &ads_db::AdEventGroupRow, fx: &fr_db::fx::Fx) -> Option<f64> {
    if group.kind != AD_REVENUE || group.micros == 0.0 {
        return Some(0.0);
    }
    let at = day_ms(&group.day);
    fx.to_usd(
        group.micros / 1e6,
        &group.currency.clone().unwrap_or_else(|| "USD".to_owned()),
        at,
    )
}

/// `Date.parse(`${d}T00:00:00Z`)` for a YYYY-MM-DD day.
fn day_ms(day: &str) -> i64 {
    NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|date| date.and_utc().timestamp_millis())
        .unwrap_or(0)
}

fn js_opt(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("null")
}

fn cell_key(group: &ads_db::AdEventGroupRow) -> String {
    format!(
        "{}\u{0}{}\u{0}{}\u{0}{}\u{0}{}\u{0}{}",
        group.day,
        js_opt(&group.network),
        js_opt(&group.format),
        js_opt(&group.placement),
        js_opt(&group.ad_unit_id),
        js_opt(&group.mediator)
    )
}

struct Cells {
    /// `[...map.values()]`: insertion order.
    entries: Vec<(ads_db::AdEventGroupRow, Cell)>,
    unconverted: Vec<(String, f64)>,
}

fn cells(groups: &[ads_db::AdEventGroupRow], fx: &fr_db::fx::Fx) -> Cells {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut entries: Vec<(ads_db::AdEventGroupRow, Cell)> = Vec::new();
    let mut unconverted: Vec<(String, f64)> = Vec::new();
    for group in groups {
        let usd = group_usd(group, fx);
        if usd.is_none() {
            let currency = group
                .currency
                .clone()
                .unwrap_or_else(|| "?".to_owned())
                .to_uppercase();
            match unconverted.iter_mut().find(|(code, _)| *code == currency) {
                Some((_, total)) => *total += group.micros,
                None => unconverted.push((currency, group.micros)),
            }
        }
        let key = cell_key(group);
        let position = match index.get(&key) {
            Some(&position) => position,
            None => {
                index.insert(key, entries.len());
                entries.push((group.clone(), Cell::default()));
                entries.len() - 1
            }
        };
        add(&mut entries[position].1, group, usd.unwrap_or(0.0));
    }
    Cells {
        entries,
        unconverted,
    }
}

fn totals_of(list: &[Cell]) -> AdTotals {
    let mut revenue = 0.0;
    let mut impressions = 0.0;
    let mut clicks = 0.0;
    let mut loaded = 0.0;
    let mut failed = 0.0;
    let mut revenue_events = 0.0;
    for cell in list {
        revenue += cell.revenue;
        impressions += impressions_of(*cell);
        clicks += cell.clicks;
        loaded += cell.loaded;
        failed += cell.failed;
        revenue_events += cell.revenue_events;
    }
    AdTotals {
        ad_revenue: r2(revenue),
        impressions,
        ecpm: (impressions > 0.0).then(|| r2((revenue / impressions) * 1000.0)),
        clicks,
        ctr: (impressions > 0.0).then(|| r4(clicks / impressions)),
        loaded,
        failed_to_load: failed,
        fill_rate: (loaded + failed > 0.0).then(|| r4(loaded / (loaded + failed))),
        revenue_events,
    }
}

/// `adTotals`: the previous period's totals alone.
pub(crate) fn ad_totals(groups: &[ads_db::AdEventGroupRow], fx: &fr_db::fx::Fx) -> AdTotals {
    let list: Vec<Cell> = cells(groups, fx)
        .entries
        .into_iter()
        .map(|(_, cell)| cell)
        .collect();
    totals_of(&list)
}

fn dim_value<'a>(group: &'a ads_db::AdEventGroupRow, dimension: &str) -> &'a str {
    match dimension {
        "network" => group.network.as_deref(),
        "format" => group.format.as_deref(),
        "placement" => group.placement.as_deref(),
        "ad_unit" => group.ad_unit_id.as_deref(),
        _ => group.mediator.as_deref(),
    }
    .unwrap_or("")
}

fn breakdown(
    entries: &[(ads_db::AdEventGroupRow, Cell)],
    dimension: &str,
    totals: AdTotals,
) -> Vec<Value> {
    let mut order: Vec<String> = Vec::new();
    let mut by: HashMap<String, Vec<Cell>> = HashMap::new();
    for (group, cell) in entries {
        let key = dim_value(group, dimension).to_owned();
        match by.get_mut(&key) {
            Some(list) => list.push(*cell),
            None => {
                order.push(key.clone());
                by.insert(key, vec![*cell]);
            }
        }
    }
    let mut rows: Vec<(String, AdTotals)> = order
        .into_iter()
        .map(|key| {
            let totals = totals_of(&by[&key]);
            (key, totals)
        })
        .collect();
    rows.sort_by(|a, b| {
        b.1.ad_revenue
            .partial_cmp(&a.1.ad_revenue)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                b.1.impressions
                    .partial_cmp(&a.1.impressions)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.0.cmp(&b.0))
    });
    rows.into_iter()
        .map(|(key, row_totals)| {
            json!({
                "key": key,
                "ad_revenue": jsnum(row_totals.ad_revenue),
                "impressions": jsnum(row_totals.impressions),
                "ecpm": row_totals.ecpm.map(jsnum).unwrap_or(Value::Null),
                "clicks": jsnum(row_totals.clicks),
                "share": jsnum(if totals.ad_revenue != 0.0 {
                    r4(row_totals.ad_revenue / totals.ad_revenue)
                } else {
                    0.0
                }),
            })
        })
        .collect()
}

/// `adsOverview`: totals, the daily series, the five breakdowns and the unconverted currencies.
pub(crate) fn ads_overview(
    groups: &[ads_db::AdEventGroupRow],
    days: &[String],
    fx: &fr_db::fx::Fx,
    subscription_revenue_by_day: &[(String, f64)],
    ad_customers: i64,
) -> Value {
    let Cells {
        entries,
        unconverted,
    } = cells(groups, fx);
    let list: Vec<Cell> = entries.iter().map(|(_, cell)| *cell).collect();
    let totals = totals_of(&list);
    let subscription: f64 = r2(subscription_revenue_by_day
        .iter()
        .map(|(_, value)| *value)
        .sum());
    let series: Vec<Value> = days
        .iter()
        .map(|day| {
            let day_cells: Vec<Cell> = entries
                .iter()
                .filter(|(group, _)| &group.day == day)
                .map(|(_, cell)| *cell)
                .collect();
            let totals = totals_of(&day_cells);
            let subscription = subscription_revenue_by_day
                .iter()
                .find(|(row_day, _)| row_day == day)
                .map(|(_, value)| r2(*value))
                .unwrap_or(0.0);
            json!({
                "date": day,
                "ad_revenue": jsnum(totals.ad_revenue),
                "impressions": jsnum(totals.impressions),
                "ecpm": totals.ecpm.map(jsnum).unwrap_or(Value::Null),
                "clicks": jsnum(totals.clicks),
                "subscription_revenue": jsnum(subscription),
            })
        })
        .collect();
    let total_revenue = r2(totals.ad_revenue + subscription);
    let mut by: Map<String, Value> = Map::new();
    for dimension in AD_DIMENSIONS {
        by.insert(
            dimension.to_owned(),
            Value::Array(breakdown(&entries, dimension, totals)),
        );
    }
    json!({
        "totals": {
            "ad_revenue": jsnum(totals.ad_revenue),
            "impressions": jsnum(totals.impressions),
            "ecpm": totals.ecpm.map(jsnum).unwrap_or(Value::Null),
            "clicks": jsnum(totals.clicks),
            "ctr": totals.ctr.map(jsnum).unwrap_or(Value::Null),
            "loaded": jsnum(totals.loaded),
            "failed_to_load": jsnum(totals.failed_to_load),
            "fill_rate": totals.fill_rate.map(jsnum).unwrap_or(Value::Null),
            "revenue_events": jsnum(totals.revenue_events),
            "ad_customers": ad_customers,
            "subscription_revenue": jsnum(subscription),
            "total_revenue": jsnum(total_revenue),
            "ad_share": if total_revenue > 0.0 {
                jsnum(r4(totals.ad_revenue / total_revenue))
            } else {
                Value::Null
            },
        },
        "series": series,
        "breakdowns": Value::Object(by),
        "unconverted": unconverted.into_iter().map(|(currency, micros)| json!({
            "currency": currency,
            "amount": jsnum(micros / 1e6),
        })).collect::<Vec<_>>(),
    })
}

// ---- Handlers -------------------------------------------------------------------------------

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
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "charts_metrics:overview:read",
    )
    .await?;
    let range = first(query, "range").unwrap_or("28d");
    if !RANGES.contains(&range) {
        return Err(V2Error::param(
            format!("range must be one of {}.", RANGES.join(", ")),
            "range",
        ));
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
    let app_id = first(query, "app_id").filter(|value| !value.is_empty());
    let period = period_days(range, now);
    let current = ads_db::event_groups(
        &client,
        project_id,
        sandbox,
        app_id,
        period.start,
        period.end,
    )
    .await?;
    let previous = ads_db::event_groups(
        &client,
        project_id,
        sandbox,
        app_id,
        period.previous_start,
        period.start,
    )
    .await?;
    let subscription_rows = ads_db::subscription_revenue_by_day(
        &client,
        project_id,
        sandbox,
        app_id,
        period.previous_start,
        period.end,
    )
    .await?;
    let ad_customers = ads_db::ad_customer_count(
        &client,
        project_id,
        sandbox,
        app_id,
        period.start,
        period.end,
    )
    .await?;
    let has_ad_events = ads_db::has_any_ad_event(&client, project_id).await?;
    let units = ads_db::ad_units(&client, project_id).await?;
    let fx = fr_db::fx::lookup(&client).await?;
    drop(client);

    let first_day = period.days.first().cloned().unwrap_or_default();
    let mut sub_by_day: Vec<(String, f64)> = Vec::new();
    let mut sub_previous = 0.0;
    for (day, usd) in subscription_rows {
        if day >= first_day {
            sub_by_day.push((day, usd));
        } else {
            sub_previous += usd;
        }
    }
    let ov = ads_overview(&current, &period.days, &fx, &sub_by_day, ad_customers);
    let previous_totals = ad_totals(&previous, &fx);
    let mut names: HashMap<String, ads_db::AdUnitRow> = HashMap::new();
    for unit in &units {
        names.insert(unit.ad_unit_id.clone(), unit.clone());
    }
    let ad_unit_rows: Vec<Value> = ov["breakdowns"]["ad_unit"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|mut row| {
            let key = row["key"].as_str().unwrap_or_default().to_owned();
            let unit = names.get(&key);
            row["name"] = unit
                .map(|unit| json!(unit.display_name))
                .unwrap_or(Value::Null);
            row["unit_format"] = unit
                .and_then(|unit| unit.format.clone())
                .map(Value::String)
                .unwrap_or(Value::Null);
            row
        })
        .collect();
    let mut previous_json = previous_totals.json();
    previous_json["subscription_revenue"] = jsnum(r2(sub_previous));

    Ok(json!({
        "object": "ads_overview",
        "currency": "USD",
        "range": range,
        "environment": if sandbox { "sandbox" } else { "production" },
        "app_id": app_id,
        "start_date": period.start.format("%Y-%m-%d").to_string(),
        "end_date": period.days.last().cloned().unwrap_or_default(),
        "has_ad_events": has_ad_events,
        "totals": ov["totals"].clone(),
        "previous": previous_json,
        "series": ov["series"].clone(),
        "by_network": ov["breakdowns"]["network"].clone(),
        "by_format": ov["breakdowns"]["format"].clone(),
        "by_placement": ov["breakdowns"]["placement"].clone(),
        "by_ad_unit": ad_unit_rows,
        "by_mediator": ov["breakdowns"]["mediator"].clone(),
        "unconverted": ov["unconverted"].clone(),
        "ad_units_loaded": units.len(),
    }))
}

// ---- AdMob ----------------------------------------------------------------------------------

async fn admob_get(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match admob_view_answer(&state, &project_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn admob_view_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read",
    )
    .await?;
    let view = admob_view(&client, state, project_id, headers, uri).await?;
    drop(client);
    Ok(view)
}

async fn admob_view(
    client: &fr_db::Client,
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let row = ads_db::integration(client, project_id, "admob").await?;
    let units = ads_db::admob_ad_units(client, project_id).await?;
    let settings = row
        .as_ref()
        .map(|row| row.settings.clone())
        .unwrap_or_else(|| json!({}));
    let hints = row
        .as_ref()
        .map(|row| row.secret_hints.clone())
        .unwrap_or_else(|| json!({}));
    let connected = hints
        .get("refresh_token")
        .and_then(Value::as_str)
        .is_some_and(|token| !token.is_empty());
    let client_id = settings
        .get("client_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    let oauth_client = row
        .as_ref()
        .and_then(|row| admob_oauth_client(state, row))
        .map(|kind| Value::String(kind.to_owned()))
        .unwrap_or(Value::Null);
    let client_secret = match hints.get("client_secret").and_then(Value::as_str) {
        Some(hint) if !hint.is_empty() => json!({"configured": true, "hint": hint}),
        _ => json!({"configured": false, "hint": null}),
    };
    let origin = state
        .api_url()
        .map(str::to_owned)
        .unwrap_or_else(|| crate::offerings::request_origin(headers, uri));
    Ok(json!({
        "object": "admob_connection",
        "connected": connected,
        "oauth_client": oauth_client,
        "client_id": client_id.map(str::to_owned),
        "client_secret": client_secret,
        "connected_at": field_or_null(&settings, "connected_at"),
        "accounts": field_or_null(&settings, "accounts").as_array().cloned().map(Value::Array).unwrap_or_else(|| json!([])),
        "last_sync_at": field_or_null(&settings, "last_sync_at"),
        "last_sync_error": field_or_null(&settings, "last_sync_error"),
        "ad_units": units.iter().map(|unit| json!({
            "ad_unit_id": unit.ad_unit_id,
            "name": unit.display_name,
            "format": unit.format,
            "account_id": unit.account_id,
            "app_id": unit.network_app_id,
            "updated_at": unit.updated_at.timestamp_millis(),
        })).collect::<Vec<_>>(),
        "redirect_uri": format!("{origin}/v1/ads/admob/oauth/callback"),
        "ssv_callback_url": format!("{origin}/v1/ads/admob/ssv"),
    }))
}

fn field_or_null(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or(Value::Null)
}

async fn admob_delete(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match admob_delete_answer(&state, &project_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn admob_delete_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    ads_db::disconnect_admob(&client, project_id).await?;
    let view = admob_view(&client, state, project_id, headers, uri).await?;
    drop(client);
    Ok(view)
}

// ---- AdMob: OAuth, ad-unit sync --------------------------------------------------------------

/// The boxed future the ads transport returns. Always `Send`: axum handlers must be `Send`, and a
/// Worker's transport wraps its `worker::Fetch` future in `worker::send::SendFuture` exactly like
/// the single sign-on and archive adapters do.
pub type AdsFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<HttpResponse, HttpError>> + Send + 'a>,
>;

/// The outbound seam of the AdMob OAuth and ad-unit calls and the Apple Search Ads calls. The
/// Worker and self-host adapters implement it over their existing `HttpTransport` (wrapping the
/// future in `SendFuture` on Workers); tests inject a fake Google or Apple.
pub trait AdsTransport: Send + Sync {
    fn send<'a>(&'a self, request: HttpRequest) -> AdsFuture<'a>;
}

/// `ADMOB_SCOPE` (`services/ads/admob.ts`).
const ADMOB_SCOPE: &str = "https://www.googleapis.com/auth/admob.readonly";
const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const ADMOB_API: &str = "https://admob.googleapis.com/v1";
/// Google's published AdMob SSV verifier keys (`ADMOB_KEYS_URL`).
const ADMOB_KEYS_URL: &str = "https://www.gstatic.com/admob/reward/verifier-keys.json";
/// Ten minutes to finish the Google sign-in.
const STATE_TTL_MS: i64 = 10 * 60_000;
/// Verifier keys are kept for 24 hours; an unknown key id refetches at most once a minute.
const KEYS_TTL_MS: i64 = 24 * 60 * 60_000;
const KEYS_REFETCH_MS: i64 = 60_000;
/// `MAX_UNITS`: the most ad units one sync loads.
const MAX_UNITS: usize = 5000;

/// `MAX_REWARD_AMOUNT`: the most one reward grants (the ledger's amounts are 32-bit).
pub(crate) const MAX_REWARD_AMOUNT: i64 = 1_000_000_000;

/// Why an AdMob call failed; the routes map it to the TypeScript's statuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdMobErrorCode {
    NotConfigured,
    State,
    NotConnected,
    Google,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AdMobError {
    message: String,
    code: AdMobErrorCode,
}

impl AdMobError {
    fn new(message: impl Into<String>, code: AdMobErrorCode) -> Self {
        Self {
            message: message.into(),
            code,
        }
    }

    fn internal(error: impl std::fmt::Display) -> Self {
        Self::new(format!("{error}"), AdMobErrorCode::Internal)
    }
}

/// One `integrations` row and the project's client, as `client()` resolves it.
fn unsealed(row: &ads_db::IntegrationState, key: Option<&SecretKey>) -> BTreeMap<String, String> {
    // `unseal(...).catch(() => ({}))`: a stored value this server cannot open reads as empty here.
    unseal(row.secrets.as_deref(), key).unwrap_or_default()
}

/// `client()`: the project's own OAuth client when it set one, else the server-wide one.
fn admob_client(
    state: &AppState,
    row: &ads_db::IntegrationState,
) -> Result<(String, String), AdMobError> {
    let key = state.store_secret_key().ok().flatten();
    let own = unsealed(row, key.as_ref());
    let own_id = row
        .settings
        .get("client_id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    let server = state.google_oauth();
    let id = own_id
        .map(str::to_owned)
        .or_else(|| server.map(|(id, _)| id.to_owned()));
    let secret = own_id
        .and_then(|_| own.get("client_secret").cloned())
        .or_else(|| server.map(|(_, secret)| secret.to_owned()));
    match (id, secret) {
        (Some(id), Some(secret)) if !secret.is_empty() => Ok((id, secret)),
        _ => Err(AdMobError::new(
            "Connecting AdMob needs a Google OAuth client. Set FULLREVENUE_GOOGLE_OAUTH_CLIENT_ID \
             and FULLREVENUE_GOOGLE_OAUTH_CLIENT_SECRET on the server, or enter your own client ID \
             and secret.",
            AdMobErrorCode::NotConfigured,
        )),
    }
}

/// `admobConfigured`: `"project"`, `"server"` or `null`.
pub(crate) fn admob_oauth_client(
    state: &AppState,
    row: &ads_db::IntegrationRow,
) -> Option<&'static str> {
    if row
        .settings
        .get("client_id")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.is_empty())
    {
        Some("project")
    } else if state.google_oauth().is_some() {
        Some("server")
    } else {
        None
    }
}

fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `crypto.randomUUID().replace(/-/g, "")` for `bytes` bytes of entropy, as hex.
fn random_hex(bytes: usize) -> Result<String, AdMobError> {
    let mut raw = vec![0u8; bytes];
    getrandom::getrandom(&mut raw)
        .map_err(|error| AdMobError::internal(format!("no randomness: {error}")))?;
    Ok(raw.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// One outbound request through the deployment's transport.
async fn ads_send(
    state: &AppState,
    method: &str,
    url: &str,
    headers: Vec<(String, String)>,
    body: &str,
) -> Result<HttpResponse, String> {
    let transport = state
        .ads_http_transport()
        .ok_or_else(|| "this deployment has no outbound HTTP transport".to_owned())?;
    transport
        .send(HttpRequest {
            method: method.to_owned(),
            url: url.to_owned(),
            headers,
            body: body.to_owned(),
        })
        .await
        .map_err(|error| error.message)
}

fn json_or_null(body: &str) -> Option<Value> {
    serde_json::from_str(body).ok()
}

/// `googleJson`: one Google call, its JSON body, and the TypeScript's error text on a non-2xx.
async fn google_json(
    state: &AppState,
    method: &str,
    url: &str,
    headers: Vec<(String, String)>,
    body: &str,
) -> Result<Option<Value>, AdMobError> {
    let response = ads_send(state, method, url, headers, body)
        .await
        .map_err(|message| {
            AdMobError::new(
                format!("Google could not be reached: {message}"),
                AdMobErrorCode::Google,
            )
        })?;
    let parsed = json_or_null(&response.body);
    if !(200..300).contains(&response.status) {
        let detail = parsed
            .as_ref()
            .and_then(|value| {
                value
                    .get("error_description")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| {
                        value
                            .get("error")
                            .and_then(|error| error.get("message"))
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
            })
            .filter(|detail| !detail.is_empty());
        let message = match detail {
            Some(detail) => format!("Google answered HTTP {}: {detail}.", response.status),
            None => format!("Google answered HTTP {}.", response.status),
        };
        return Err(AdMobError::new(message, AdMobErrorCode::Google));
    }
    Ok(parsed)
}

fn google_form(fields: &[(&str, &str)]) -> (Vec<(String, String)>, String) {
    (
        vec![(
            "content-type".to_owned(),
            "application/x-www-form-urlencoded".to_owned(),
        )],
        fields
            .iter()
            .map(|(key, value)| format!("{}={}", form_pair(key), form_pair(value)))
            .collect::<Vec<_>>()
            .join("&"),
    )
}

/// `URLSearchParams` component encoding (`+` for a space, everything outside the unreserved set
/// escaped), exactly like `v2::form_encode`'s components.
fn form_pair(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b' ' => out.push('+'),
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(*byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// `startAdMobConnect`: saves the project's own client (when given), stores the hashes of a fresh
/// state and browser nonce with their expiry, and answers Google's authorization URL and the nonce.
async fn start_admob_connect(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    redirect_uri: &str,
    client_id: Option<Option<String>>,
    client_secret: Option<String>,
    now: DateTime<Utc>,
) -> Result<(String, String), AdMobError> {
    let mut row = ads_db::integration_state(client, project_id, "admob")
        .await
        .map_err(AdMobError::internal)?;
    if row.is_none() {
        let id = fr_core::ids::new_id(
            "intg_",
            14,
            &crate::apps::random_bytes().map_err(|error| AdMobError::internal(error.message))?,
        );
        ads_db::insert_integration(
            client,
            &id,
            project_id,
            "admob",
            "Google AdMob",
            &json!({}),
            now,
        )
        .await
        .map_err(AdMobError::internal)?;
        row = ads_db::integration_state(client, project_id, "admob")
            .await
            .map_err(AdMobError::internal)?;
    }
    let row = row.ok_or_else(|| AdMobError::internal("the AdMob row vanished"))?;
    let mut settings = row
        .settings
        .as_object()
        .cloned()
        .unwrap_or_else(serde_json::Map::new);
    let mut secrets = row.secrets.clone();
    let mut hints = row.secret_hints.clone();
    if let Some(next_client_id) = client_id {
        let key = state.store_secret_key().map_err(AdMobError::internal)?;
        let mut update: BTreeMap<String, SecretUpdate> = BTreeMap::new();
        match next_client_id.as_deref().filter(|value| !value.is_empty()) {
            Some(_) => {
                if let Some(secret) = client_secret.filter(|value| !value.is_empty()) {
                    update.insert("client_secret".to_owned(), SecretUpdate::Set(secret));
                }
            }
            None => {
                update.insert("client_secret".to_owned(), SecretUpdate::Clear);
            }
        }
        let merged = merge_secrets(row.secrets.as_deref(), &update, key.as_ref())
            .map_err(AdMobError::internal)?;
        secrets = merged.sealed;
        hints = json!(merged.hints);
        settings.insert(
            "client_id".to_owned(),
            next_client_id
                .filter(|value| !value.is_empty())
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
    }
    let effective = ads_db::IntegrationState {
        id: row.id.clone(),
        settings: Value::Object(settings.clone()),
        secrets,
        secret_hints: hints,
    };
    // The project's client is saved before Google is called, like the TypeScript's update.
    ads_db::save_integration_secrets(
        client,
        &row.id,
        &effective.settings,
        effective.secrets.as_deref(),
        &effective.secret_hints,
        now,
    )
    .await
    .map_err(AdMobError::internal)?;
    let (client_id_value, _) = admob_client(state, &effective)?;
    let state_token = format!("{project_id}.{}", random_hex(16)?);
    let nonce = format!("{}{}", random_hex(16)?, random_hex(16)?);
    settings.insert(
        "pending".to_owned(),
        json!({
            "state": sha256_hex(&state_token),
            "nonce": sha256_hex(&nonce),
            "until": now.timestamp_millis() + STATE_TTL_MS,
            "redirect_uri": redirect_uri,
        }),
    );
    ads_db::save_integration_settings(client, &row.id, &Value::Object(settings), now)
        .await
        .map_err(AdMobError::internal)?;
    let url = format!(
        "{GOOGLE_AUTH_URL}?{}",
        form_encode(&[
            ("client_id".to_owned(), client_id_value),
            ("redirect_uri".to_owned(), redirect_uri.to_owned()),
            ("response_type".to_owned(), "code".to_owned()),
            ("scope".to_owned(), ADMOB_SCOPE.to_owned()),
            ("access_type".to_owned(), "offline".to_owned()),
            ("prompt".to_owned(), "consent".to_owned()),
            ("include_granted_scopes".to_owned(), "true".to_owned()),
            ("state".to_owned(), state_token),
        ])
    );
    Ok((url, nonce))
}

/// `finishAdMobConnect`: the state must be this project's pending one and the nonce the one the
/// browser got; both are single use, whatever happens next.
async fn finish_admob_connect(
    state: &AppState,
    client: &mut fr_db::Client,
    project_id: &str,
    state_token: &str,
    code: &str,
    nonce: &str,
    now: DateTime<Utc>,
) -> Result<(), AdMobError> {
    let invalid = || {
        AdMobError::new(
            "This AdMob sign-in link is not valid. Start again from the AdMob page.",
            AdMobErrorCode::State,
        )
    };
    if state_token.split('.').next() != Some(project_id) {
        return Err(invalid());
    }
    let row = ads_db::integration_state(client, project_id, "admob")
        .await
        .map_err(AdMobError::internal)?
        .ok_or_else(invalid)?;
    let pending = row.settings.get("pending");
    let state_hash = sha256_hex(state_token);
    if pending
        .and_then(|pending| pending.get("state"))
        .and_then(Value::as_str)
        != Some(state_hash.as_str())
    {
        return Err(invalid());
    }
    // Consumed atomically: of two requests with the same state, one gets on.
    if !ads_db::consume_integration_pending(client, &row.id, &state_hash, now)
        .await
        .map_err(AdMobError::internal)?
    {
        return Err(invalid());
    }
    let pending = pending.expect("checked above");
    let mut rest = row
        .settings
        .as_object()
        .cloned()
        .unwrap_or_else(serde_json::Map::new);
    rest.remove("pending");
    if pending.get("nonce").and_then(Value::as_str) != Some(sha256_hex(nonce).as_str())
        || nonce.is_empty()
    {
        return Err(AdMobError::new(
            "This AdMob sign-in was started in another browser. Start again from the AdMob page.",
            AdMobErrorCode::State,
        ));
    }
    let until = pending.get("until").and_then(Value::as_i64).unwrap_or(0);
    if until < now.timestamp_millis() {
        return Err(AdMobError::new(
            "The AdMob sign-in took longer than 10 minutes. Start again from the AdMob page.",
            AdMobErrorCode::State,
        ));
    }
    let redirect_uri = pending
        .get("redirect_uri")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let (client_id_value, client_secret_value) = admob_client(state, &row)?;
    let (headers, body) = google_form(&[
        ("code", code),
        ("client_id", client_id_value.as_str()),
        ("client_secret", client_secret_value.as_str()),
        ("redirect_uri", redirect_uri.as_str()),
        ("grant_type", "authorization_code"),
    ]);
    let token = google_json(state, "POST", GOOGLE_TOKEN_URL, headers, &body).await?;
    let refresh_token = token
        .as_ref()
        .and_then(|token| token.get("refresh_token"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            AdMobError::new(
                "Google returned no refresh token. Remove FullRevenue's access in your Google \
                 account and connect again.",
                AdMobErrorCode::Google,
            )
        })?;
    let key = state.store_secret_key().map_err(AdMobError::internal)?;
    let mut update: BTreeMap<String, SecretUpdate> = BTreeMap::new();
    update.insert(
        "refresh_token".to_owned(),
        SecretUpdate::Set(refresh_token.to_owned()),
    );
    let merged = merge_secrets(row.secrets.as_deref(), &update, key.as_ref())
        .map_err(AdMobError::internal)?;
    rest.insert("connected_at".to_owned(), json!(now.timestamp_millis()));
    ads_db::save_integration_secrets(
        client,
        &row.id,
        &Value::Object(rest),
        merged.sealed.as_deref(),
        &json!(merged.hints),
        now,
    )
    .await
    .map_err(AdMobError::internal)?;
    // Loading ad units right away is best effort, like the TypeScript's `.catch(...)`.
    let _ = sync_admob(state, client, project_id, now).await;
    Ok(())
}

/// `accessToken`: the OAuth refresh grant.
async fn admob_access_token(
    state: &AppState,
    row: &ads_db::IntegrationState,
) -> Result<String, AdMobError> {
    let key = state.store_secret_key().ok().flatten();
    let secrets = unsealed(row, key.as_ref());
    let refresh_token = secrets
        .get("refresh_token")
        .filter(|value| !value.is_empty())
        .cloned()
        .ok_or_else(|| AdMobError::new("AdMob is not connected.", AdMobErrorCode::NotConnected))?;
    let (client_id_value, client_secret_value) = admob_client(state, row)?;
    let (headers, body) = google_form(&[
        ("refresh_token", refresh_token.as_str()),
        ("client_id", client_id_value.as_str()),
        ("client_secret", client_secret_value.as_str()),
        ("grant_type", "refresh_token"),
    ]);
    let token = google_json(state, "POST", GOOGLE_TOKEN_URL, headers, &body).await?;
    token
        .as_ref()
        .and_then(|token| token.get("access_token"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| AdMobError::new("Google returned no access token.", AdMobErrorCode::Google))
}

/// `syncAdMob`: loads every ad unit of the connected account(s), replacing the loaded list.
/// Returns how many units were loaded.
async fn sync_admob(
    state: &AppState,
    client: &mut fr_db::Client,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<usize, AdMobError> {
    let row = ads_db::integration_state(client, project_id, "admob")
        .await
        .map_err(AdMobError::internal)?
        .ok_or_else(|| AdMobError::new("AdMob is not connected.", AdMobErrorCode::NotConnected))?;
    let mut settings = row
        .settings
        .as_object()
        .cloned()
        .unwrap_or_else(serde_json::Map::new);
    let outcome = sync_admob_inner(state, &row).await;
    match outcome {
        Ok((accounts, units)) => {
            ads_db::replace_admob_ad_units(client, project_id, &units, now)
                .await
                .map_err(AdMobError::internal)?;
            settings.insert("accounts".to_owned(), Value::Array(accounts));
            settings.insert("last_sync_at".to_owned(), json!(now.timestamp_millis()));
            settings.insert("last_sync_error".to_owned(), Value::Null);
            settings.insert("ad_unit_count".to_owned(), json!(units.len()));
            let settings = Value::Object(settings);
            ads_db::save_integration_sync(client, &row.id, &settings, None, now)
                .await
                .map_err(AdMobError::internal)?;
            Ok(units.len())
        }
        Err(error) => {
            let message: String = error.message.chars().take(500).collect();
            settings.insert("last_sync_at".to_owned(), json!(now.timestamp_millis()));
            settings.insert("last_sync_error".to_owned(), json!(message));
            let settings = Value::Object(settings);
            ads_db::save_integration_sync(client, &row.id, &settings, Some(&message), now)
                .await
                .map_err(AdMobError::internal)?;
            Err(error)
        }
    }
}

/// Connections refreshed per tick (`refreshDueAdMob`'s `limit = 5`).
pub(crate) const ADMOB_PER_RUN: i64 = 5;
const ADMOB_SYNC_EVERY_MS: i64 = 24 * 60 * 60_000;

/// `refreshDueAdMob`: the daily ad-unit refresh of every AdMob connection whose last load is over a
/// day old. A failure is recorded on the connection by [`sync_admob`] and logged; the run moves on.
pub(crate) async fn refresh_due_admob(
    state: &AppState,
    client: &mut fr_db::Client,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<usize, fr_db::models::QueryError> {
    let due =
        ads_db::admob_due_projects(client, now.timestamp_millis() - ADMOB_SYNC_EVERY_MS, limit)
            .await?;
    let mut refreshed = 0;
    for project_id in due {
        match sync_admob(state, client, &project_id, now).await {
            Ok(_) => refreshed += 1,
            Err(error) => eprintln!("AdMob refresh for {project_id} failed: {}", error.message),
        }
    }
    Ok(refreshed)
}

/// The Google half of `syncAdMob`: the accounts and every ad unit, no database.
async fn sync_admob_inner(
    state: &AppState,
    row: &ads_db::IntegrationState,
) -> Result<(Vec<Value>, Vec<ads_db::AdUnitWrite>), AdMobError> {
    let token = admob_access_token(state, row).await?;
    let auth = vec![
        ("authorization".to_owned(), format!("Bearer {token}")),
        ("accept".to_owned(), "application/json".to_owned()),
    ];
    let accounts = google_json(
        state,
        "GET",
        &format!("{ADMOB_API}/accounts"),
        auth.clone(),
        "",
    )
    .await?;
    let list: Vec<Value> = accounts
        .as_ref()
        .and_then(|accounts| accounts.get("account"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut units: Vec<ads_db::AdUnitWrite> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for account in &list {
        let name = account
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(publisher) = name.strip_prefix("accounts/pub-") else {
            continue;
        };
        if publisher.is_empty() || !publisher.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let account_id = account
            .get("publisherId")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| Some(publisher.to_owned()));
        let mut page_token = String::new();
        loop {
            let url = if page_token.is_empty() {
                format!("{ADMOB_API}/{name}/adUnits?pageSize=1000")
            } else {
                format!(
                    "{ADMOB_API}/{name}/adUnits?pageSize=1000&pageToken={}",
                    crate::v2::encode_uri_component(&page_token)
                )
            };
            let page = google_json(state, "GET", &url, auth.clone(), "").await?;
            for unit in page
                .as_ref()
                .and_then(|page| page.get("adUnits"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let Some(ad_unit_id) = unit
                    .get("adUnitId")
                    .and_then(Value::as_str)
                    .filter(|value| !value.is_empty())
                else {
                    continue;
                };
                if seen.len() >= MAX_UNITS {
                    continue;
                }
                if !seen.insert(ad_unit_id.to_owned()) {
                    continue;
                }
                let display_name = unit
                    .get("displayName")
                    .and_then(Value::as_str)
                    .unwrap_or(ad_unit_id);
                units.push(ads_db::AdUnitWrite {
                    ad_unit_id: ad_unit_id.to_owned(),
                    display_name: display_name.to_owned(),
                    format: unit
                        .get("adFormat")
                        .and_then(Value::as_str)
                        .map(str::to_lowercase),
                    account_id: account_id.clone(),
                    network_app_id: unit.get("appId").and_then(Value::as_str).map(str::to_owned),
                });
            }
            page_token = page
                .as_ref()
                .and_then(|page| page.get("nextPageToken"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            if page_token.is_empty() || seen.len() >= MAX_UNITS {
                break;
            }
        }
    }
    let accounts = list
        .iter()
        .map(|account| {
            let name = account
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            json!({
                "id": account.get("publisherId").and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| name.get(9..).unwrap_or_default().to_owned()),
                "currency": account.get("currencyCode").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    Ok((accounts, units))
}

// ---- AdMob OAuth handlers -------------------------------------------------------------------

fn admob_failure(error: AdMobError) -> V2Error {
    match error.code {
        AdMobErrorCode::Internal => V2Error::internal(error.message),
        AdMobErrorCode::NotConfigured => V2Error::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_request",
            error.message,
        ),
        AdMobErrorCode::State => {
            V2Error::new(StatusCode::BAD_REQUEST, "invalid_request", error.message)
        }
        AdMobErrorCode::NotConnected => {
            V2Error::new(StatusCode::NOT_FOUND, "resource_missing", error.message)
        }
        AdMobErrorCode::Google => {
            V2Error::new(StatusCode::BAD_GATEWAY, "invalid_request", error.message)
        }
    }
}

async fn admob_connect(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match admob_connect_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn admob_connect_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let now = request_now(state);
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let parsed = parse_connect_body(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    if let Some(client_id) = parsed
        .client_id
        .as_ref()
        .and_then(|value| value.as_deref())
        .filter(|value| !value.is_empty())
        && !is_google_oauth_client_id(client_id)
    {
        return Err(V2Error::param(
            "client_id: a Google OAuth client ID ends in .apps.googleusercontent.com.",
            "client_id",
        ));
    }
    let existing = ads_db::integration(&client, project_id, "admob").await?;
    let has_secret = existing
        .as_ref()
        .and_then(|row| row.secret_hints.get("client_secret"))
        .and_then(Value::as_str)
        .is_some_and(|hint| !hint.is_empty());
    if parsed
        .client_id
        .as_ref()
        .and_then(|value| value.as_deref())
        .is_some_and(|value| !value.is_empty())
        && parsed.client_secret.is_none()
        && !has_secret
    {
        return Err(V2Error::param(
            "client_secret: enter the OAuth client's secret.",
            "client_secret",
        ));
    }
    let origin = state
        .api_url()
        .map(str::to_owned)
        .unwrap_or_else(|| crate::offerings::request_origin(headers, uri));
    let redirect_uri = format!("{origin}/v1/ads/admob/oauth/callback");
    let (url, nonce) = start_admob_connect(
        state,
        &client,
        project_id,
        &redirect_uri,
        parsed.client_id,
        parsed.client_secret,
        now,
    )
    .await
    .map_err(admob_failure)?;
    drop(client);
    Ok(json!({ "object": "admob_authorization", "url": url, "nonce": nonce }))
}

/// `^[\w.-]+\.apps\.googleusercontent\.com$` (`\w` is ASCII here, like the TypeScript's).
fn is_google_oauth_client_id(value: &str) -> bool {
    let Some(prefix) = value.strip_suffix(".apps.googleusercontent.com") else {
        return false;
    };
    !prefix.is_empty()
        && prefix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
}

struct ConnectBody {
    client_id: Option<Option<String>>,
    client_secret: Option<String>,
}

fn parse_connect_body(value: &Value) -> Result<ConnectBody, fr_db::zod::Issue> {
    use fr_db::zod::{Issue, expected, unknown_keys, utf16_len};
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let client_id = match object.get("client_id") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(text)) => {
            let text = text.trim().to_owned();
            if utf16_len(&text) > 300 {
                return Err(Issue::dirty(
                    "client_id",
                    "String must contain at most 300 character(s)",
                ));
            }
            Some(Some(text))
        }
        Some(other) => return Err(expected(other, "string", "client_id")),
    };
    let client_secret = match object.get("client_secret") {
        None => None,
        Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let text = text.trim().to_owned();
            if utf16_len(&text) > 500 {
                return Err(Issue::dirty(
                    "client_secret",
                    "String must contain at most 500 character(s)",
                ));
            }
            Some(text)
        }
        Some(other) => return Err(expected(other, "string", "client_secret")),
    };
    if let Some(issue) = unknown_keys(object, &["client_id", "client_secret"], "") {
        return Err(issue);
    }
    Ok(ConnectBody {
        client_id,
        client_secret,
    })
}

async fn admob_finish(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match admob_finish_answer(&state, &project_id, &headers, &uri, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn admob_finish_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &[u8],
) -> Result<Value, V2Error> {
    let now = request_now(state);
    let mut client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let parsed = parse_finish_body(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    finish_admob_connect(
        state,
        &mut client,
        project_id,
        &parsed.state,
        &parsed.code,
        &parsed.nonce,
        now,
    )
    .await
    .map_err(admob_failure)?;
    let view = admob_view(&client, state, project_id, headers, uri).await?;
    drop(client);
    Ok(view)
}

struct FinishBody {
    code: String,
    state: String,
    nonce: String,
}

fn parse_finish_body(value: &Value) -> Result<FinishBody, fr_db::zod::Issue> {
    use fr_db::zod::{Issue, expected, unknown_keys, utf16_len};
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let required = |key: &str, min: usize, max: usize| -> Result<String, Issue> {
        let Some(Value::String(text)) = object.get(key) else {
            return match object.get(key) {
                None => Err(Issue::new(key, "Required")),
                Some(other) => Err(expected(other, "string", key)),
            };
        };
        if utf16_len(text) < min {
            return Err(Issue::dirty(
                key,
                format!("String must contain at least {min} character(s)"),
            ));
        }
        if utf16_len(text) > max {
            return Err(Issue::dirty(
                key,
                format!("String must contain at most {max} character(s)"),
            ));
        }
        Ok(text.clone())
    };
    let code = required("code", 1, 2000)?;
    let state = required("state", 1, 300)?;
    // `nonce: z.string().max(200)`: required, may be empty.
    let nonce = match object.get("nonce") {
        None => return Err(Issue::new("nonce", "Required")),
        Some(Value::String(text)) if utf16_len(text) <= 200 => text.clone(),
        Some(Value::String(_)) => {
            return Err(Issue::dirty(
                "nonce",
                "String must contain at most 200 character(s)",
            ));
        }
        Some(other) => return Err(expected(other, "string", "nonce")),
    };
    if let Some(issue) = unknown_keys(object, &["code", "state", "nonce"], "") {
        return Err(issue);
    }
    Ok(FinishBody { code, state, nonce })
}

async fn admob_refresh(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match admob_refresh_answer(&state, &project_id, &headers, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn admob_refresh_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<Value, V2Error> {
    let now = request_now(state);
    let mut client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    sync_admob(state, &mut client, project_id, now)
        .await
        .map_err(admob_failure)?;
    let view = admob_view(&client, state, project_id, headers, uri).await?;
    drop(client);
    Ok(view)
}

// ---- AdMob server-side verification ---------------------------------------------------------

/// Google's verifier keys, as the isolate keeps them (`admob-ssv.ts`'s module cache).
#[derive(Debug, Default)]
pub(crate) struct AdMobKeyCache {
    /// Key id → the SPKI DER bytes of a P-256 public key.
    keys: BTreeMap<String, Vec<u8>>,
    fetched_at_ms: i64,
    last_attempt_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AdMobCallback {
    /// The bytes Google signed: the raw query before `&signature=`.
    message: String,
    signature: String,
    key_id: String,
    params: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RewardCustomData {
    api_key: String,
    client_transaction_id: String,
    impression_id: Option<String>,
}

/// `parseAdMobCallback`: `signature` and `key_id` are the last two parameters; everything before
/// `&signature=` is what Google signed. A repeated parameter, or anything after `key_id`, is not a
/// callback Google sent.
fn parse_admob_callback(raw_query: &str) -> Option<AdMobCallback> {
    use std::sync::OnceLock;
    static TAIL: OnceLock<regex::Regex> = OnceLock::new();
    let tail = TAIL.get_or_init(|| {
        regex::Regex::new(r"^signature=([A-Za-z0-9_=+/%\-]{1,600})&key_id=(\d{1,20})$")
            .expect("valid regex")
    });
    let query = raw_query.strip_prefix('?').unwrap_or(raw_query);
    let at = query.find("&signature=")?;
    let captured = tail.captures(&query[at + 1..])?;
    let encoded = captured.get(1)?.as_str();
    let decoded = percent_decode(encoded)?;
    let key_id = captured.get(2)?.as_str().to_owned();
    let message = query[..at].to_owned();
    let mut params = BTreeMap::new();
    for (key, value) in url::form_urlencoded::parse(message.as_bytes()) {
        if params.contains_key(key.as_ref()) {
            return None;
        }
        params.insert(key.into_owned(), value.into_owned());
    }
    Some(AdMobCallback {
        message,
        signature: decoded,
        key_id,
        params,
    })
}

/// `decodeURIComponent`: `%XX` runs as UTF-8; a malformed escape is not a signature.
fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = value.get(index + 1..index + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `parseRewardCustomData`: the SDK's `custom_data` token.
fn parse_reward_custom_data(raw: Option<&str>) -> Option<RewardCustomData> {
    let raw = raw.filter(|value| !value.is_empty())?;
    let value: Value = serde_json::from_str(raw).ok()?;
    let object = value.as_object()?;
    let api_key = object.get("api_key")?.as_str()?;
    let client_transaction_id = object.get("client_transaction_id")?.as_str()?;
    if api_key.is_empty() || client_transaction_id.is_empty() {
        return None;
    }
    if crate::v2::utf16_len(client_transaction_id) > 128 || crate::v2::utf16_len(api_key) > 200 {
        return None;
    }
    Some(RewardCustomData {
        api_key: api_key.to_owned(),
        client_transaction_id: client_transaction_id.to_owned(),
        impression_id: object
            .get("impression_id")
            .and_then(Value::as_str)
            .map(|value| value.chars().take(200).collect()),
    })
}

/// `base64UrlDecode`.
fn base64_url_decode(value: &str) -> Option<Vec<u8>> {
    let mut text = value.replace('-', "+").replace('_', "/");
    while !text.len().is_multiple_of(4) {
        text.push('=');
    }
    BASE64.decode(text).ok()
}

/// `derToP1363`: a DER ECDSA signature as the 64-byte r‖s P-256 verifies.
fn der_to_p1363(der: &[u8], size: usize) -> Option<Vec<u8>> {
    fn byte(der: &[u8], index: &mut usize) -> Option<u8> {
        let value = der.get(*index).copied()?;
        *index += 1;
        Some(value)
    }
    fn len(der: &[u8], index: &mut usize) -> Option<usize> {
        let first = byte(der, index)?;
        if first < 0x80 {
            return Some(usize::from(first));
        }
        let count = usize::from(first & 0x7f);
        if !(1..=2).contains(&count) {
            return None;
        }
        let mut value = 0usize;
        for _ in 0..count {
            value = (value << 8) | usize::from(byte(der, index)?);
        }
        Some(value)
    }
    let mut index = 0usize;
    if byte(der, &mut index)? != 0x30 {
        return None;
    }
    let sequence = len(der, &mut index)?;
    if index + sequence != der.len() {
        return None;
    }
    let mut out = vec![0u8; size * 2];
    for part in 0..2 {
        if byte(der, &mut index)? != 0x02 {
            return None;
        }
        let length = len(der, &mut index)?;
        if length == 0 || index + length > der.len() {
            return None;
        }
        let mut value = &der[index..index + length];
        index += length;
        while value.len() > size && value.first() == Some(&0) {
            value = &value[1..];
        }
        if value.len() > size {
            return None;
        }
        let at = part * size + (size - value.len());
        out[at..at + value.len()].copy_from_slice(value);
    }
    (index == der.len()).then_some(out)
}

/// `KeysUnavailable`: Google's verifier keys could not be loaded, so the callback answers 5xx and
/// Google retries it instead of the reward being lost.
struct KeysUnavailable(String);

/// `loadKeys`: fetch and import Google's verifier keys.
async fn load_admob_keys(
    state: &AppState,
    cache: &mut AdMobKeyCache,
    now_ms: i64,
) -> Result<(), KeysUnavailable> {
    cache.last_attempt_ms = now_ms;
    let response = ads_send(
        state,
        "GET",
        ADMOB_KEYS_URL,
        vec![("accept".to_owned(), "application/json".to_owned())],
        "",
    )
    .await
    .map_err(|message| {
        KeysUnavailable(format!(
            "Google's verifier keys could not be loaded: {message}"
        ))
    })?;
    if !(200..300).contains(&response.status) {
        return Err(KeysUnavailable(format!(
            "Google's verifier keys answered HTTP {}.",
            response.status
        )));
    }
    let parsed = json_or_null(&response.body);
    let entries = parsed
        .as_ref()
        .and_then(|value| value.get("keys"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut keys: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for entry in entries.iter().take(50) {
        let Some(key_id) = entry.get("keyId").filter(|value| !value.is_null()) else {
            continue;
        };
        let der = entry
            .get("base64")
            .and_then(Value::as_str)
            .and_then(|value| BASE64.decode(value.replace(char::is_whitespace, "")).ok())
            .or_else(|| {
                entry
                    .get("pem")
                    .and_then(Value::as_str)
                    .and_then(strip_pem)
                    .and_then(|body| BASE64.decode(body).ok())
            });
        let Some(der) = der else {
            continue;
        };
        if VerifyingKey::from_public_key_der(&der).is_ok() {
            keys.insert(value_key_id(key_id), der);
        }
    }
    if keys.is_empty() {
        return Err(KeysUnavailable(
            "Google's verifier keys response had no usable keys.".to_owned(),
        ));
    }
    cache.keys = keys;
    cache.fetched_at_ms = now_ms;
    cache.last_attempt_ms = now_ms;
    Ok(())
}

fn value_key_id(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

/// The base64 body of a PEM document (`base64` of `replace(/-----[^-]+-----/g, "")`).
fn strip_pem(pem: &str) -> Option<String> {
    let stripped: String = pem
        .split("-----")
        .enumerate()
        .filter(|(index, _)| index % 2 == 0)
        .map(|(_, part)| part)
        .collect();
    Some(stripped.chars().filter(|c| !c.is_whitespace()).collect())
}

/// Whether a fetch may run now: one attempt a minute, so junk callbacks during an outage do not each
/// call Google.
fn admob_keys_may_fetch(cache: &AdMobKeyCache, now_ms: i64) -> bool {
    now_ms - cache.last_attempt_ms > KEYS_REFETCH_MS || cache.last_attempt_ms == 0
}

/// `verifyAdMobCallback`: `Ok(())`, `Err(Some("bad_signature" | "unknown_key"))` or a
/// [`KeysUnavailable`].
async fn verify_admob_callback(
    state: &AppState,
    cache: &mut AdMobKeyCache,
    callback: &AdMobCallback,
    now_ms: i64,
) -> Result<Result<(), &'static str>, KeysUnavailable> {
    if cache.keys.is_empty() {
        if !admob_keys_may_fetch(cache, now_ms) {
            return Err(KeysUnavailable(
                "Google's verifier keys are not loaded yet.".to_owned(),
            ));
        }
        load_admob_keys(state, cache, now_ms).await?;
    } else if now_ms - cache.fetched_at_ms > KEYS_TTL_MS && admob_keys_may_fetch(cache, now_ms) {
        // Stale keys still verify while Google's endpoint is down.
        let _ = load_admob_keys(state, cache, now_ms).await;
    }
    let mut key = cache.keys.get(&callback.key_id).cloned();
    if key.is_none() && admob_keys_may_fetch(cache, now_ms) {
        load_admob_keys(state, cache, now_ms).await?;
        key = cache.keys.get(&callback.key_id).cloned();
    }
    let Some(der) = key else {
        return Ok(Err("unknown_key"));
    };
    let Ok(verifying) = VerifyingKey::from_public_key_der(&der) else {
        return Ok(Err("unknown_key"));
    };
    let Some(signature) = base64_url_decode(&callback.signature)
        .as_deref()
        .and_then(|bytes| der_to_p1363(bytes, 32))
    else {
        return Ok(Err("bad_signature"));
    };
    let Ok(signature) = Signature::from_slice(&signature) else {
        return Ok(Err("bad_signature"));
    };
    Ok(verifying
        .verify(callback.message.as_bytes(), &signature)
        .map_err(|_| "bad_signature"))
}

fn take_admob_keys(state: &AppState) -> AdMobKeyCache {
    let mut guard = match state.admob_keys().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    std::mem::take(&mut *guard)
}

fn restore_admob_keys(state: &AppState, cache: AdMobKeyCache) {
    let mut guard = match state.admob_keys().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    *guard = cache;
}

/// `GET /v1/ads/admob/ssv`: AdMob's signed callback. No key: Google signs it, and the SDK token in
/// `custom_data` names the app. Answers 503 on a key outage so Google retries.
async fn admob_ssv(State(state): State<AppState>, uri: Uri) -> Response {
    let raw = uri.query().unwrap_or_default();
    // AdMob's "Verify URL" button calls with no parameters and expects 200.
    if raw.is_empty() {
        return Json(json!({ "ok": true })).into_response();
    }
    let Some(callback) = parse_admob_callback(raw) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                json!({ "error": "Expected AdMob's signed callback (signature and key_id last)." }),
            ),
        )
            .into_response();
    };
    let now = request_now(&state);
    let mut cache = take_admob_keys(&state);
    let verdict =
        verify_admob_callback(&state, &mut cache, &callback, now.timestamp_millis()).await;
    restore_admob_keys(&state, cache);
    let verdict = match verdict {
        Ok(verdict) => verdict,
        Err(KeysUnavailable(_message)) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "Google's verifier keys are unavailable; retry later." })),
            )
                .into_response();
        }
    };
    if let Err(reason) = verdict {
        let message = if reason == "unknown_key" {
            "Unknown key_id."
        } else {
            "The signature is not valid."
        };
        return (StatusCode::FORBIDDEN, Json(json!({ "error": message }))).into_response();
    }
    match record_admob_callback(&state, &callback, now).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

/// The recorded half of the SSV route: the SDK token, the app and the reward.
async fn record_admob_callback(
    state: &AppState,
    callback: &AdMobCallback,
    now: DateTime<Utc>,
) -> Result<Value, V2Error> {
    let params = &callback.params;
    let Some(custom) = parse_reward_custom_data(params.get("custom_data").map(String::as_str))
    else {
        return Ok(json!({ "ok": true, "recorded": false, "reason": "invalid_custom_data" }));
    };
    let mut client = database(state).await?;
    let Some(app) = fr_db::models::app_by_public_key(&client, &custom.api_key).await? else {
        drop(client);
        return Ok(json!({ "ok": true, "recorded": false, "reason": "unknown_api_key" }));
    };
    let timestamp = params
        .get("timestamp")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .map(|value| value as i64);
    let amount = params
        .get("reward_amount")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite())
        .map(|value| value.trunc() as i64);
    let trimmed = |value: Option<&String>, limit: usize| {
        value
            .map(|value| value.chars().take(limit).collect::<String>())
            .filter(|value| !value.is_empty())
    };
    let network_transaction_id = params
        .get("transaction_id")
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(200).collect::<String>())
        .unwrap_or_else(|| {
            custom
                .client_transaction_id
                .chars()
                .take(200)
                .collect::<String>()
        });
    let occurred_at = match timestamp {
        Some(ts) if ts > 1_420_070_400_000 && ts < now.timestamp_millis() + 86_400_000 => {
            DateTime::from_timestamp_millis(ts).unwrap_or(now)
        }
        _ => now,
    };
    let callback = RewardCallback {
        project_id: app.project_id.clone(),
        app_id: Some(app.id.clone()),
        app_user_id: params.get("user_id").cloned().unwrap_or_default(),
        client_transaction_id: custom.client_transaction_id,
        network: "admob".to_owned(),
        network_transaction_id,
        ad_unit_id: trimmed(params.get("ad_unit"), 200),
        impression_id: custom.impression_id,
        reward_item: trimmed(params.get("reward_item"), 200),
        reward_amount: amount.map(|value| value.clamp(0, MAX_REWARD_AMOUNT)),
        occurred_at,
        is_sandbox: app.app_type == "test_store",
        now,
    };
    record_reward(&mut client, &callback).await?;
    drop(client);
    Ok(json!({ "ok": true, "recorded": true }))
}

/// `GET /v1/ads/admob/oauth/callback`: Google's redirect lands on the API host, which has no
/// dashboard session, so the code goes on to the AdMob page in the URL fragment (never sent to a
/// server or a Referer); the page finishes with the nonce only the browser that started holds.
async fn admob_oauth_callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    let base = state
        .api_url()
        .map(str::to_owned)
        .unwrap_or_else(|| crate::offerings::request_origin(&headers, &uri));
    let read = |name: &str| first(&query, name).map(str::to_owned);
    let state_token = read("state").unwrap_or_default();
    let project_id = state_token.split('.').next().unwrap_or_default();
    let valid_project = !project_id.is_empty()
        && crate::v2::utf16_len(project_id) <= 100
        && project_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let page = valid_project.then(|| format!("{base}/projects/{project_id}/integrations/admob"));
    let error = read("error");
    let code = read("code").filter(|value| !value.is_empty());
    if page.is_none() || error.is_some() || code.is_none() {
        let message = match (page.is_some(), error.as_deref()) {
            (false, _) => "This AdMob sign-in link is not valid. Start again from the AdMob page.",
            (_, Some("access_denied")) => "Google sign-in was cancelled.",
            _ => "Google did not return an authorization code.",
        };
        let target = page.unwrap_or_else(|| format!("{base}/"));
        return redirect(&format!(
            "{target}?admob_error={}",
            crate::v2::encode_uri_component(message)
        ));
    }
    let (page, code) = (page.unwrap_or_default(), code.unwrap_or_default());
    let fragment = crate::v2::form_encode(&[
        ("admob_code".to_owned(), code),
        ("admob_state".to_owned(), state_token),
    ]);
    let mut response = redirect(&format!("{page}#{fragment}"));
    response.headers_mut().insert(
        axum::http::header::REFERRER_POLICY,
        axum::http::HeaderValue::from_static("no-referrer"),
    );
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

fn redirect(location: &str) -> Response {
    match axum::http::HeaderValue::from_str(location) {
        Ok(value) => {
            let mut response = StatusCode::FOUND.into_response();
            response
                .headers_mut()
                .insert(axum::http::header::LOCATION, value);
            response
        }
        Err(_) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_redirect" })),
        )
            .into_response(),
    }
}

// ---- Rewards --------------------------------------------------------------------------------

/// `rewardAnswer`: the SDK's poll body. Pending draws nothing else; failed carries the reason; a
/// verified reward carries the first reward and the rest in `more_rewards`.
pub(crate) fn reward_answer(row: Option<&ads_db::VerificationRow>) -> Value {
    let Some(row) = row else {
        return json!({ "status": "pending" });
    };
    // A claim in flight reads as no verification yet (`pollReward` passes null for `granting`).
    if row.status == "granting" {
        return json!({ "status": "pending" });
    }
    if row.status == "failed" {
        let reason = row.failure_reason.as_deref().unwrap_or_default();
        let message = FAILURE_MESSAGES
            .iter()
            .find(|(code, _)| *code == reason)
            .map(|(_, message)| *message)
            .unwrap_or("The reward could not be verified.");
        return json!({
            "status": "failed",
            "failure_reason": if reason.is_empty() { "verification_failed" } else { reason },
            "message": message,
        });
    }
    let rewards = row.rewards.as_array().cloned().unwrap_or_default();
    let mut iter = rewards.into_iter();
    let first = iter.next().unwrap_or(Value::Null);
    json!({
        "status": "verified",
        "reward": first,
        "more_rewards": iter.collect::<Vec<_>>(),
    })
}

/// `pollReward`: pending until a verification is recorded, then its outcome. A verification that
/// belongs to another customer answers failed (`user_mismatch`) and says nothing else.
pub(crate) async fn poll_reward(
    client: &fr_db::Client,
    project_id: &str,
    app_user_id: &str,
    client_transaction_id: &str,
) -> Result<Value, fr_db::models::QueryError> {
    let Some(row) =
        ads_db::verification_by_client_tx(client, project_id, client_transaction_id).await?
    else {
        return Ok(reward_answer(None));
    };
    if row.status == "granting" {
        return Ok(reward_answer(None));
    }
    let owner = match row.customer_id.as_deref() {
        Some(customer_id) => {
            fr_db::models::find_customer(client, project_id, app_user_id)
                .await?
                .map(|customer| customer.id)
                .as_deref()
                == Some(customer_id)
        }
        None => row.app_user_id == app_user_id || row.app_user_id.is_empty(),
    };
    if !owner {
        return Ok(json!({
            "status": "failed",
            "failure_reason": "user_mismatch",
            "message": "The ad network's user id is not this customer.",
        }));
    }
    Ok(reward_answer(Some(&row)))
}

/// `crypto.randomUUID().toUpperCase()` from 32 bytes of entropy.
fn uuid_upper(bytes: &[u8; 32]) -> String {
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
    .to_uppercase()
}

/// One reward callback, ready to record (`RewardCallback` in `services/ads/rewards.ts`).
struct RewardCallback {
    project_id: String,
    app_id: Option<String>,
    app_user_id: String,
    client_transaction_id: String,
    network: String,
    network_transaction_id: String,
    ad_unit_id: Option<String>,
    impression_id: Option<String>,
    reward_item: Option<String>,
    reward_amount: Option<i64>,
    occurred_at: DateTime<Utc>,
    is_sandbox: bool,
    now: DateTime<Utc>,
}

/// `recordReward`: records a reward once per network transaction and grants it. Returns the ledger
/// row and whether this call created it.
async fn record_reward(
    client: &mut fr_db::Client,
    callback: &RewardCallback,
) -> Result<(ads_db::VerificationRow, bool), V2Error> {
    let by_network = ads_db::verification_by_network_tx(
        client,
        &callback.network,
        &callback.network_transaction_id,
    )
    .await?;
    if let Some(row) = &by_network
        && row.status != "granting"
    {
        return Ok((row.clone(), false));
    }
    if by_network.is_none()
        && let Some(row) = ads_db::verification_by_client_tx(
            client,
            &callback.project_id,
            &callback.client_transaction_id,
        )
        .await?
    {
        // A client transaction id is used for one reward: a second callback naming it (another
        // network transaction) is ignored.
        return Ok((row, false));
    }
    // Google signs every publisher's callbacks with the same keys, and the SDK key in `custom_data`
    // ships in the app, so a signature alone does not prove the ad was this project's: an AdMob
    // callback must name one of the project's ad units.
    if by_network.is_none() && callback.network == "admob" {
        let known = ads_db::known_ad_unit_ids(client, &callback.project_id).await?;
        let matches = callback
            .ad_unit_id
            .as_deref()
            .is_some_and(|unit| known.iter().any(|id| ad_unit_matches(Some(id), Some(unit))));
        if !matches {
            let row = claim_verification(client, callback, None, "failed", Some("unknown_ad_unit"))
                .await?;
            return Ok((row, true));
        }
    }
    let app_user_id: String = callback.app_user_id.trim().chars().take(256).collect();
    if app_user_id.is_empty() {
        let row =
            claim_verification(client, callback, None, "failed", Some("missing_user")).await?;
        return Ok((row, true));
    }
    let customer =
        match fr_db::models::find_customer(client, &callback.project_id, &app_user_id).await? {
            Some(customer) => customer,
            None => {
                fr_db::models::get_or_create_customer(
                    client,
                    &callback.project_id,
                    &app_user_id,
                    callback.now,
                )
                .await?
                .0
            }
        };
    let row = match &by_network {
        Some(row) => row.clone(),
        None => claim_verification(client, callback, Some(&customer.id), "granting", None).await?,
    };
    if row.status != "granting" {
        return Ok((row, false));
    }
    let rules = ads_db::reward_rules(client, &callback.project_id).await?;
    let matched = match_reward_rule(
        &rules,
        callback.app_id.as_deref(),
        callback.ad_unit_id.as_deref(),
        callback.reward_item.as_deref(),
        callback.reward_amount,
    );
    let mut rewards: Vec<Value> = Vec::new();
    let mut failure: Option<&'static str> = None;
    if let Some(rule) = matched {
        match grant_reward(client, rule, &row, &customer, &app_user_id, callback).await {
            Ok(granted) => rewards = granted,
            Err(_) => failure = Some("grant_failed"),
        }
    }
    let finished = ads_db::finish_verification(
        client,
        &row.id,
        if failure.is_some() {
            "failed"
        } else {
            "verified"
        },
        failure,
        matched.map(|rule| rule.id.as_str()),
        &Value::Array(rewards),
        Some(&customer.id),
    )
    .await?;
    Ok((finished.unwrap_or(row), by_network.is_none()))
}

/// `claim`: inserts the ledger row; an insert lost to another request reads that request's row.
async fn claim_verification(
    client: &fr_db::Client,
    callback: &RewardCallback,
    customer_id: Option<&str>,
    status: &str,
    failure: Option<&str>,
) -> Result<ads_db::VerificationRow, V2Error> {
    let claim = ads_db::VerificationClaim {
        id: fr_core::ids::new_id("adrw_", 16, &crate::apps::random_bytes()?),
        project_id: callback.project_id.clone(),
        app_id: callback.app_id.clone(),
        customer_id: customer_id.map(str::to_owned),
        app_user_id: callback.app_user_id.trim().chars().take(256).collect(),
        client_transaction_id: callback.client_transaction_id.clone(),
        network: callback.network.clone(),
        network_transaction_id: callback.network_transaction_id.clone(),
        ad_unit_id: callback.ad_unit_id.clone(),
        impression_id: callback.impression_id.clone(),
        reward_item: callback.reward_item.clone(),
        reward_amount: callback.reward_amount.map(|value| value as i32),
        status: status.to_owned(),
        failure_reason: failure.map(str::to_owned),
        is_sandbox: callback.is_sandbox,
        occurred_at: callback.occurred_at,
        created_at: callback.now,
    };
    if let Some(row) = ads_db::claim_verification(client, &claim).await? {
        return Ok(row);
    }
    // Another request claimed it a moment ago.
    if let Some(row) = ads_db::verification_by_network_tx(
        client,
        &callback.network,
        &callback.network_transaction_id,
    )
    .await?
    {
        return Ok(row);
    }
    ads_db::verification_by_client_tx(
        client,
        &callback.project_id,
        &callback.client_transaction_id,
    )
    .await?
    .ok_or_else(|| V2Error::internal("the claimed verification vanished"))
}

/// The grant failed: the rule names a currency or entitlement that no longer exists.
struct GrantError;

/// `grant`: in-app currency (idempotent on the verification) or a promotional entitlement chain.
async fn grant_reward(
    client: &mut fr_db::Client,
    rule: &ads_db::RewardRuleRow,
    row: &ads_db::VerificationRow,
    customer: &fr_db::models::CustomerRow,
    app_user_id: &str,
    callback: &RewardCallback,
) -> Result<Vec<Value>, GrantError> {
    if rule.kind == "virtual_currency" {
        let code = rule.currency_code.clone().unwrap_or_default();
        let currency = ads_db::virtual_currency(client, &callback.project_id, &code)
            .await
            .map_err(|_| GrantError)?;
        let Some(currency) = currency.filter(|currency| currency.state == "active") else {
            return Err(GrantError);
        };
        let amount = rule_currency_amount(rule, callback.reward_amount);
        if amount <= 0 {
            return Ok(Vec::new());
        }
        let reference = format!("{}:{}", callback.network, callback.network_transaction_id);
        let reference: String = reference.chars().take(200).collect();
        let ledger = ads_db::adjust_currency(
            client,
            &fr_core::ids::new_id(
                "vct_",
                16,
                &crate::apps::random_bytes().map_err(|_| GrantError)?,
            ),
            &callback.project_id,
            &customer.id,
            &code,
            amount,
            "ad_reward",
            Some(&row.id),
            Some(&reference),
            callback.now,
        )
        .await
        .map_err(|_| GrantError)?;
        if let Some(ledger_id) = ledger {
            record_currency_event(
                client,
                callback,
                customer,
                app_user_id,
                &currency,
                amount,
                &ledger_id,
            )
            .await
            .map_err(|_| GrantError)?;
        }
        return Ok(vec![json!({
            "type": "virtual_currency",
            "code": code,
            "amount": amount,
        })]);
    }
    if rule.kind == "entitlement" {
        let key = rule.entitlement_id.clone().unwrap_or_default();
        let entitlement = ads_db::entitlement_key(client, &callback.project_id, &key)
            .await
            .map_err(|_| GrantError)?;
        let Some(entitlement) = entitlement else {
            return Err(GrantError);
        };
        let minutes = rule
            .duration_minutes
            .map(i64::from)
            .unwrap_or(60)
            .clamp(1, 525_600);
        let store_key = format!("adr_{}", row.id);
        let existing = ads_db::promotional_subscription(client, &callback.project_id, &store_key)
            .await
            .map_err(|_| GrantError)?;
        let (_start, end) = match existing {
            Some((start, end)) => (
                start,
                end.unwrap_or_else(|| start + Duration::minutes(minutes)),
            ),
            None => {
                let start = callback.now;
                let end = start + Duration::minutes(minutes);
                // `applyPurchases` with the promotional chain keyed by the verification: the row,
                // INITIAL_PURCHASE and its ledger row, then the entitlement on the row.
                crate::receipts::apply_promotional(
                    client,
                    customer.clone(),
                    &crate::receipts::PromotionalChain {
                        project_id: &callback.project_id,
                        app_user_id,
                        store_key: &store_key,
                        store_transaction_id: &store_key,
                        product_identifier: &format!("rc_promo_{entitlement}_ad_reward"),
                        is_sandbox: callback.is_sandbox,
                        purchase_date: start,
                        original_purchase_date: start,
                        expires_date: Some(end),
                        entitlement: &entitlement,
                        now: callback.now,
                    },
                )
                .await
                .map_err(|_| GrantError)?;
                (start, end)
            }
        };
        return Ok(vec![json!({
            "type": "entitlement",
            "identifier": entitlement,
            "expires_at": end.to_rfc3339_opts(SecondsFormat::Secs, true),
        })]);
    }
    Err(GrantError)
}

/// `recordRawEvent` for the currency grant: the event row the dashboard and webhooks read.
async fn record_currency_event(
    client: &fr_db::Client,
    callback: &RewardCallback,
    customer: &fr_db::models::CustomerRow,
    app_user_id: &str,
    currency: &ads_db::CurrencyRow,
    amount: i64,
    ledger_id: &str,
) -> Result<(), V2Error> {
    let attributes = fr_db::models::attributes_for(client, &customer.id).await?;
    let aliases = fr_db::models::aliases_of(client, &customer.id).await?;
    let mut subscriber_attributes = Map::new();
    for attribute in attributes {
        subscriber_attributes.insert(
            attribute.key,
            json!({"value": attribute.value, "updated_at_ms": attribute.updated_at_ms}),
        );
    }
    let id = fr_db::purchases::new_event_id(client).await?;
    let fields = json!({
        "adjustments": [{
            "amount": amount,
            "currency": {
                "code": currency.code,
                "description": currency.description,
                "name": currency.name,
            },
        }],
        "product_display_name": null,
        "product_id": null,
        "purchase_environment": if callback.is_sandbox { "SANDBOX" } else { "PRODUCTION" },
        // FullRevenue extension: RevenueCat documents no source value for rewarded ads.
        "source": "ad_reward",
        "store": null,
        "transaction_id": callback.network_transaction_id,
        "virtual_currency_transaction_id": format!("vatx{}", ledger_id.chars().skip(4).collect::<String>()),
    });
    let mut event = serde_json::Map::new();
    if let Value::Object(fields) = fields {
        for (key, value) in fields {
            event.insert(key, value);
        }
    }
    event.insert("aliases".to_owned(), json!(aliases));
    event.insert("app_id".to_owned(), json!(callback.app_id));
    event.insert("app_user_id".to_owned(), json!(app_user_id));
    event.insert(
        "event_timestamp_ms".to_owned(),
        json!(callback.now.timestamp_millis()),
    );
    event.insert(
        "subscriber_attributes".to_owned(),
        Value::Object(subscriber_attributes),
    );
    event.insert("type".to_owned(), json!("VIRTUAL_CURRENCY_TRANSACTION"));
    event.insert("id".to_owned(), json!(id));
    let created_at = fr_db::purchases::event_created_at(client, &customer.id, callback.now).await?;
    let environment = if callback.is_sandbox {
        "sandbox"
    } else {
        "production"
    };
    fr_db::purchases::insert_event(
        client,
        &fr_db::purchases::EventValues {
            id: id.clone(),
            project_id: callback.project_id.clone(),
            customer_id: customer.id.clone(),
            event_type: "VIRTUAL_CURRENCY_TRANSACTION".to_owned(),
            environment: environment.to_owned(),
            app_id: callback.app_id.clone(),
            payload: json!({ "api_version": "1.0", "event": Value::Object(event.clone()) }),
            event_timestamp_ms: callback.now.timestamp_millis(),
            created_at,
        },
    )
    .await?;
    crate::event_queue::queue_deliveries(
        client,
        &crate::event_queue::RecordedEvent {
            project_id: &callback.project_id,
            event_id: &id,
            event_type: "VIRTUAL_CURRENCY_TRANSACTION",
            environment,
            app_id: callback.app_id.as_deref(),
            now: callback.now,
            event: &event,
        },
    )
    .await?;
    Ok(())
}

/// `adUnitMatches`: AdMob's callback says `1234567890` where the SDK and the API say
/// `ca-app-pub-…/1234567890`; either form matches.
fn ad_unit_matches(left: Option<&str>, right: Option<&str>) -> bool {
    let left = left.map(str::trim).unwrap_or_default();
    let right = right.map(str::trim).unwrap_or_default();
    !left.is_empty()
        && !right.is_empty()
        && (left == right
            || left.ends_with(&format!("/{right}"))
            || right.ends_with(&format!("/{left}")))
}

/// `matchRewardRule`: the first enabled rule (by position) whose app, ad unit and reward item match;
/// an empty rule field matches anything.
fn match_reward_rule<'a>(
    rules: &'a [ads_db::RewardRuleRow],
    app_id: Option<&str>,
    ad_unit_id: Option<&str>,
    reward_item: Option<&str>,
    _reward_amount: Option<i64>,
) -> Option<&'a ads_db::RewardRuleRow> {
    let mut sorted: Vec<&ads_db::RewardRuleRow> = rules.iter().collect();
    sorted.sort_by_key(|rule| rule.position);
    sorted.into_iter().find(|rule| {
        rule.enabled
            && rule
                .app_id
                .as_deref()
                .filter(|value| !value.is_empty())
                .is_none_or(|value| Some(value) == app_id)
            && rule
                .ad_unit_id
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .is_none_or(|value| ad_unit_matches(Some(value), ad_unit_id))
            && rule
                .reward_item
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .is_none_or(|value| {
                    value.trim().to_lowercase()
                        == reward_item.unwrap_or_default().trim().to_lowercase()
                })
    })
}

/// `ruleCurrencyAmount`: the rule's fixed amount, or the network's amount times its multiplier
/// (rounded, at least 1), capped at [`MAX_REWARD_AMOUNT`].
fn rule_currency_amount(rule: &ads_db::RewardRuleRow, network_amount: Option<i64>) -> i64 {
    let amount = match rule.multiplier {
        Some(multiplier) => {
            let network = network_amount.unwrap_or(0).max(0) as f64;
            (network * multiplier)
                .round()
                .max(1.0)
                .min(MAX_REWARD_AMOUNT as f64) as i64
        }
        None => rule.amount.unwrap_or(0).max(0) as i64,
    };
    amount.clamp(0, MAX_REWARD_AMOUNT)
}

// ---- Reward rules ---------------------------------------------------------------------------

async fn rules_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match rules_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn rules_list_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read",
    )
    .await?;
    let rows = ads_db::reward_rules(&client, project_id).await?;
    drop(client);
    Ok(list_of(
        uri,
        query,
        rows.iter().map(rule_json).collect(),
        None,
    ))
}

async fn rules_create(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match rules_create_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn rules_create_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let parsed = ads_db::parse_rule_create(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    let mut write = write_from_body(&parsed, None);
    exclusive(&mut write);
    check_rule(&client, project_id, &write).await?;
    let positions = ads_db::rule_positions(&client, project_id).await?;
    if positions.len() >= 200 {
        return Err(V2Error::new(
            StatusCode::BAD_REQUEST,
            "parameter_error",
            "A project can have at most 200 reward rules.",
        ));
    }
    let position = positions
        .iter()
        .copied()
        .max()
        .map(|position| position + 1)
        .unwrap_or(0);
    write.position = position;
    let now = request_now(state);
    let id = fr_core::ids::new_id("adrr_", 14, &crate::apps::random_bytes()?);
    let row = ads_db::insert_rule(&client, project_id, &id, position, now, &write).await?;
    drop(client);
    Ok(rule_json(&row))
}

async fn rule_update(
    State(state): State<AppState>,
    Path((project_id, rule_id)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match rule_update_answer(&state, &project_id, &rule_id, &headers, &body).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn rule_update_answer(
    state: &AppState,
    project_id: &str,
    rule_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let current = ads_db::find_rule(&client, project_id, rule_id)
        .await?
        .ok_or_else(|| not_found("Reward rule"))?;
    let parsed = ads_db::parse_rule_update(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    let mut write = write_from_body(&parsed, Some(&current));
    exclusive(&mut write);
    check_rule(&client, project_id, &write).await?;
    let now = request_now(state);
    let row = ads_db::update_rule(&client, project_id, rule_id, &write, now)
        .await?
        .ok_or_else(|| not_found("Reward rule"))?;
    drop(client);
    Ok(rule_json(&row))
}

fn write_from_body(
    body: &ads_db::RuleBody,
    current: Option<&ads_db::RewardRuleRow>,
) -> ads_db::RewardRuleWrite {
    let base = current.cloned().unwrap_or(ads_db::RewardRuleRow {
        id: String::new(),
        project_id: String::new(),
        name: String::new(),
        enabled: true,
        position: 0,
        app_id: None,
        ad_unit_id: None,
        reward_item: None,
        kind: "virtual_currency".to_owned(),
        currency_code: None,
        amount: None,
        multiplier: None,
        entitlement_id: None,
        duration_minutes: None,
        created_at: request_time_zero(),
        updated_at: None,
    });
    ads_db::RewardRuleWrite {
        name: body.name.clone().unwrap_or(base.name),
        enabled: body.enabled.unwrap_or(base.enabled),
        position: base.position,
        app_id: match &body.app_id {
            Some(value) => value.clone(),
            None => base.app_id,
        },
        ad_unit_id: match &body.ad_unit_id {
            Some(value) => value.clone().filter(|text| !text.is_empty()),
            None => base.ad_unit_id,
        },
        reward_item: match &body.reward_item {
            Some(value) => value.clone().filter(|text| !text.is_empty()),
            None => base.reward_item,
        },
        kind: body.kind.clone().unwrap_or(base.kind),
        currency_code: match &body.currency_code {
            Some(value) => value.clone().filter(|text| !text.is_empty()),
            None => base.currency_code,
        },
        amount: match &body.amount {
            Some(value) => *value,
            None => base.amount,
        },
        multiplier: match &body.multiplier {
            Some(value) => *value,
            None => base.multiplier,
        },
        entitlement_id: match &body.entitlement_id {
            Some(value) => value.clone().filter(|text| !text.is_empty()),
            None => base.entitlement_id,
        },
        duration_minutes: match &body.duration_minutes {
            Some(value) => *value,
            None => base.duration_minutes,
        },
    }
}

fn request_time_zero() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(0).expect("epoch")
}

/// A rule grants one thing: switching kind clears the other kind's fields.
fn exclusive(write: &mut ads_db::RewardRuleWrite) {
    if write.kind == "virtual_currency" {
        write.entitlement_id = None;
        write.duration_minutes = None;
    } else {
        write.currency_code = None;
        write.amount = None;
        write.multiplier = None;
    }
}

async fn check_rule(
    client: &fr_db::Client,
    project_id: &str,
    rule: &ads_db::RewardRuleWrite,
) -> Result<(), V2Error> {
    if let Some(app_id) = rule.app_id.as_deref().filter(|value| !value.is_empty())
        && !ads_db::app_in_project(client, project_id, app_id).await?
    {
        return Err(V2Error::param(
            "app_id: no such app in this project.",
            "app_id",
        ));
    }
    if rule.kind == "virtual_currency" {
        let Some(code) = rule
            .currency_code
            .as_deref()
            .filter(|value| !value.is_empty())
        else {
            return Err(V2Error::param(
                "currency_code: choose the in-app currency to grant.",
                "currency_code",
            ));
        };
        if !ads_db::currency_in_project(client, project_id, code).await? {
            return Err(V2Error::param(
                format!("currency_code: no in-app currency {code} in this project."),
                "currency_code",
            ));
        }
        if rule.amount.is_none() && rule.multiplier.is_none() {
            return Err(V2Error::param(
                "amount: set a fixed amount, or a multiplier of the network's reward amount.",
                "amount",
            ));
        }
    } else {
        let Some(key) = rule
            .entitlement_id
            .as_deref()
            .filter(|value| !value.is_empty())
        else {
            return Err(V2Error::param(
                "entitlement_id: choose the entitlement to grant.",
                "entitlement_id",
            ));
        };
        if !ads_db::entitlement_in_project(client, project_id, key).await? {
            return Err(V2Error::param(
                format!("entitlement_id: no entitlement {key} in this project."),
                "entitlement_id",
            ));
        }
        if rule.duration_minutes.is_none() {
            return Err(V2Error::param(
                "duration_minutes: how long the entitlement lasts, in minutes.",
                "duration_minutes",
            ));
        }
    }
    Ok(())
}

async fn rules_reorder(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    match rules_reorder_answer(&state, &project_id, &headers, &body, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn rules_reorder_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let rule_ids = ads_db::parse_reorder(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    let rows = ads_db::reward_rules(&client, project_id).await?;
    let ids: HashSet<String> = rows.iter().map(|row| row.id.clone()).collect();
    let unique: HashSet<&String> = rule_ids.iter().collect();
    if rule_ids.len() != rows.len()
        || unique.len() != rows.len()
        || rule_ids.iter().any(|id| !ids.contains(id))
    {
        return Err(V2Error::param(
            "rule_ids: list every rule of the project exactly once.",
            "rule_ids",
        ));
    }
    let now = request_now(state);
    let out = ads_db::reorder_rules(&client, project_id, &rule_ids, now).await?;
    drop(client);
    Ok(json!({
        "object": "list",
        "items": out.iter().map(rule_json).collect::<Vec<_>>(),
        "next_page": Value::Null,
        "url": uri.path(),
    }))
}

async fn rule_delete(
    State(state): State<AppState>,
    Path((project_id, rule_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    match rule_delete_answer(&state, &project_id, &rule_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn rule_delete_answer(
    state: &AppState,
    project_id: &str,
    rule_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let deleted = ads_db::delete_rule(&client, project_id, rule_id)
        .await?
        .ok_or_else(|| not_found("Reward rule"))?;
    let now = request_now(state);
    drop(client);
    Ok(json!({
        "object": "ad_reward_rule",
        "id": deleted,
        "deleted_at": now.timestamp_millis(),
    }))
}

/// `ruleShape`: every column the API exposes, dates as epoch milliseconds.
fn rule_json(rule: &ads_db::RewardRuleRow) -> Value {
    json!({
        "object": "ad_reward_rule",
        "id": rule.id,
        "name": rule.name,
        "enabled": rule.enabled,
        "position": rule.position,
        "app_id": rule.app_id,
        "ad_unit_id": rule.ad_unit_id,
        "reward_item": rule.reward_item,
        "kind": rule.kind,
        "currency_code": rule.currency_code,
        "amount": rule.amount,
        "multiplier": rule.multiplier.map(jsnum).unwrap_or(Value::Null),
        "entitlement_id": rule.entitlement_id,
        "duration_minutes": rule.duration_minutes,
        "created_at": rule.created_at.timestamp_millis(),
        "updated_at": rule.updated_at.map(|date| date.timestamp_millis()),
    })
}

// ---- Reward verifications -------------------------------------------------------------------

async fn verifications_list(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
    uri: Uri,
) -> Response {
    match verifications_list_answer(&state, &project_id, &headers, &query, &uri).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn verifications_list_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
    uri: &Uri,
) -> Result<Value, V2Error> {
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read",
    )
    .await?;
    let status = first(query, "status");
    if let Some(status) = status
        && !["verified", "failed", "pending"].contains(&status)
    {
        return Err(V2Error::param(
            "status must be verified, failed or pending.",
            "status",
        ));
    }
    let user = first(query, "app_user_id").filter(|value| !value.is_empty());
    let limit = page_limit(query);
    let starting_after = first(query, "starting_after").filter(|value| !value.is_empty());
    let mut cursor = None;
    if let Some(id) = starting_after {
        let row = ads_db::find_verification(&client, project_id, id)
            .await?
            .ok_or_else(|| {
                V2Error::param(
                    "starting_after does not match an object in this list.",
                    "starting_after",
                )
            })?;
        cursor = Some((row.created_at, row.id));
    }
    let mapped_status = status.map(|status| {
        if status == "pending" {
            "granting"
        } else {
            status
        }
    });
    let rows =
        ads_db::verification_page(&client, project_id, mapped_status, user, cursor, limit).await?;
    let more = rows.len() > limit;
    let page: Vec<Value> = rows.iter().take(limit).map(verification_json).collect();
    let next = if more {
        page.last()
            .and_then(|row| row["id"].as_str())
            .map(str::to_owned)
    } else {
        None
    };
    drop(client);
    Ok(list_of(uri, query, page, next))
}

/// `verificationShape`.
fn verification_json(row: &ads_db::VerificationRow) -> Value {
    let status = if row.status == "granting" {
        "pending"
    } else {
        row.status.as_str()
    };
    let failure_message = row
        .failure_reason
        .as_deref()
        .and_then(|reason| {
            FAILURE_MESSAGES
                .iter()
                .find(|(code, _)| *code == reason)
                .map(|(_, message)| Value::String((*message).to_owned()))
        })
        .unwrap_or(Value::Null);
    json!({
        "object": "ad_reward_verification",
        "id": row.id,
        "app_id": row.app_id,
        "app_user_id": row.app_user_id,
        "client_transaction_id": row.client_transaction_id,
        "network": row.network,
        "network_transaction_id": row.network_transaction_id,
        "ad_unit_id": row.ad_unit_id,
        "impression_id": row.impression_id,
        "reward_item": row.reward_item,
        "reward_amount": row.reward_amount,
        "status": status,
        "failure_reason": row.failure_reason,
        "failure_message": failure_message,
        "rule_id": row.rule_id,
        "rewards": row.rewards,
        "is_sandbox": row.is_sandbox,
        "occurred_at": row.occurred_at.timestamp_millis(),
        "created_at": row.created_at.timestamp_millis(),
    })
}

// ---- Apple Search Ads -----------------------------------------------------------------------

async fn apple_report(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    match apple_report_answer(&state, &project_id, &headers, &query).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn apple_report_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    query: &[(String, String)],
) -> Result<Value, V2Error> {
    let now = request_now(state);
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "charts_metrics:overview:read",
    )
    .await?;
    let range = first(query, "range").unwrap_or("90d");
    if !RANGES.contains(&range) {
        return Err(V2Error::param(
            format!("range must be one of {}.", RANGES.join(", ")),
            "range",
        ));
    }
    let period = period_days(range, now);
    let connection = ads_db::integration(&client, project_id, "apple_search_ads").await?;
    let settings = connection
        .map(|row| row.settings)
        .unwrap_or_else(|| json!({}));
    let names_value = settings
        .get("names")
        .and_then(|names| names.get("campaigns"));
    let names = names_value
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let names_loaded = match names_value {
        Some(Value::Object(names)) => names.len(),
        Some(Value::Array(names)) => names.len(),
        _ => 0,
    };
    let rows = ads_db::apple_ads_report(&client, project_id, period.start, period.end).await?;
    drop(client);
    let mut campaigns: Vec<Value> = rows
        .iter()
        .map(|row| {
            let revenue = r2(row.revenue);
            json!({
                "campaign_id": row.campaign_id,
                "name": names.get(&row.campaign_id).and_then(Value::as_str).map(|name| Value::String(name.to_owned())),
                "customers": row.customers,
                "paying_customers": row.paying_customers,
                "revenue": jsnum(revenue),
                "revenue_per_customer": if row.customers > 0 {
                    jsnum(r2(row.revenue / row.customers as f64))
                } else {
                    jsnum(0.0)
                },
            })
        })
        .collect();
    campaigns.sort_by(|a, b| {
        let revenue = |value: &Value| value["revenue"].as_f64().unwrap_or(0.0);
        let customers = |value: &Value| value["customers"].as_i64().unwrap_or(0);
        revenue(b)
            .partial_cmp(&revenue(a))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| customers(b).cmp(&customers(a)))
    });
    Ok(json!({
        "object": "apple_search_ads_report",
        "range": range,
        "start_date": period.start.format("%Y-%m-%d").to_string(),
        "currency": "USD",
        "campaigns": campaigns,
        "names_loaded": names_loaded,
        "last_sync_at": field_or_null(&settings, "last_sync_at"),
        "last_sync_error": field_or_null(&settings, "last_sync_error"),
    }))
}

// ---- Reward test grant ----------------------------------------------------------------------

async fn reward_test(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match reward_test_answer(&state, &project_id, &headers, &body).await {
        Ok(body) => (StatusCode::CREATED, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn reward_test_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Value, V2Error> {
    let now = request_now(state);
    let mut client = database(state).await?;
    // The route takes both scopes, like `scope(a, b)` in the TypeScript.
    crate::v2::authorize_scopes(
        &client,
        state,
        headers,
        project_id,
        &[
            "project_configuration:integrations:read_write",
            "customer_information:purchases:read_write",
        ],
    )
    .await?;
    let parsed = parse_test_body(&read_json(body)?)
        .map_err(|issue| zod_issue(&issue.path, issue.message))?;
    if let Some(app_id) = parsed.app_id.as_deref().filter(|value| !value.is_empty())
        && !ads_db::app_in_project(&client, project_id, app_id).await?
    {
        return Err(V2Error::param(
            "app_id: no such app in this project.",
            "app_id",
        ));
    }
    let client_transaction_id = parsed
        .client_transaction_id
        .clone()
        .unwrap_or_else(|| uuid_upper(&crate::apps::random_bytes().unwrap_or([0u8; 32])));
    let callback = RewardCallback {
        project_id: project_id.to_owned(),
        app_id: parsed.app_id.clone().filter(|value| !value.is_empty()),
        app_user_id: parsed.app_user_id.clone(),
        client_transaction_id: client_transaction_id.clone(),
        network: "test".to_owned(),
        network_transaction_id: format!("test_{project_id}_{client_transaction_id}"),
        ad_unit_id: parsed.ad_unit_id.clone(),
        impression_id: None,
        reward_item: parsed.reward_item.clone(),
        reward_amount: parsed.reward_amount,
        occurred_at: now,
        is_sandbox: true,
        now,
    };
    let (row, _) = record_reward(&mut client, &callback).await?;
    drop(client);
    Ok(verification_json(&row))
}

struct TestBody {
    app_user_id: String,
    app_id: Option<String>,
    ad_unit_id: Option<String>,
    reward_item: Option<String>,
    reward_amount: Option<i64>,
    client_transaction_id: Option<String>,
}

/// `TestIn`: `{ app_user_id, app_id?, ad_unit_id?, reward_item?, reward_amount?,
/// client_transaction_id? }`, strict.
fn parse_test_body(value: &Value) -> Result<TestBody, fr_db::zod::Issue> {
    use fr_db::zod::{Issue, expected, unknown_keys, utf16_len};
    let Value::Object(object) = value else {
        return Err(expected(value, "object", ""));
    };
    let app_user_id = match object.get("app_user_id") {
        None => return Err(Issue::new("app_user_id", "Required")),
        Some(Value::String(text)) => {
            let text = text.trim().to_owned();
            if utf16_len(&text) < 1 {
                return Err(Issue::dirty(
                    "app_user_id",
                    "String must contain at least 1 character(s)",
                ));
            }
            if utf16_len(&text) > 256 {
                return Err(Issue::dirty(
                    "app_user_id",
                    "String must contain at most 256 character(s)",
                ));
            }
            text
        }
        Some(other) => return Err(expected(other, "string", "app_user_id")),
    };
    let app_id = match object.get("app_id") {
        None => None,
        Some(Value::Null) => None,
        Some(Value::String(text)) => {
            if utf16_len(text) < 1 {
                return Err(Issue::dirty(
                    "app_id",
                    "String must contain at least 1 character(s)",
                ));
            }
            Some(text.clone())
        }
        Some(other) => return Err(expected(other, "string", "app_id")),
    };
    let text_field = |key: &str, max: usize| -> Result<Option<String>, Issue> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) => {
                let text = text.trim().to_owned();
                if utf16_len(&text) > max {
                    return Err(Issue::dirty(
                        key,
                        format!("String must contain at most {max} character(s)"),
                    ));
                }
                Ok(Some(text))
            }
            Some(other) => Err(expected(other, "string", key)),
        }
    };
    let ad_unit_id = text_field("ad_unit_id", 200)?;
    let reward_item = text_field("reward_item", 200)?;
    let reward_amount = match object.get("reward_amount") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let Some(number) = value.as_f64() else {
                return Err(expected(value, "number", "reward_amount"));
            };
            if number.fract() != 0.0 {
                return Err(Issue::new(
                    "reward_amount",
                    "Expected integer, received float",
                ));
            }
            if number < 0.0 {
                return Err(Issue::dirty(
                    "reward_amount",
                    "Number must be greater than or equal to 0",
                ));
            }
            if number > MAX_REWARD_AMOUNT as f64 {
                return Err(Issue::dirty(
                    "reward_amount",
                    format!("Number must be less than or equal to {MAX_REWARD_AMOUNT}"),
                ));
            }
            Some(number as i64)
        }
    };
    let client_transaction_id = match object.get("client_transaction_id") {
        None => None,
        Some(Value::String(text)) => {
            let text = text.trim().to_owned();
            if utf16_len(&text) < 1 {
                return Err(Issue::dirty(
                    "client_transaction_id",
                    "String must contain at least 1 character(s)",
                ));
            }
            if utf16_len(&text) > 128 {
                return Err(Issue::dirty(
                    "client_transaction_id",
                    "String must contain at most 128 character(s)",
                ));
            }
            Some(text)
        }
        Some(other) => return Err(expected(other, "string", "client_transaction_id")),
    };
    if let Some(issue) = unknown_keys(
        object,
        &[
            "app_user_id",
            "app_id",
            "ad_unit_id",
            "reward_item",
            "reward_amount",
            "client_transaction_id",
        ],
        "",
    ) {
        return Err(issue);
    }
    Ok(TestBody {
        app_user_id,
        app_id,
        ad_unit_id,
        reward_item,
        reward_amount,
        client_transaction_id,
    })
}

// ---- Apple Search Ads: the name sync --------------------------------------------------------

const APPLE_TOKEN_URL: &str = "https://appleid.apple.com/auth/oauth2/token";
const APPLE_ADS_API: &str = "https://api.searchads.apple.com/api/v5";
const MAX_CAMPAIGNS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
struct AppleAdsError(String);

/// `appleJson`: one Apple call and the TypeScript's error text on a non-2xx.
async fn apple_json(
    state: &AppState,
    method: &str,
    url: &str,
    headers: Vec<(String, String)>,
    body: &str,
) -> Result<Option<Value>, AppleAdsError> {
    let response = ads_send(state, method, url, headers, body)
        .await
        .map_err(|message| AppleAdsError(format!("Apple could not be reached: {message}")))?;
    let parsed = json_or_null(&response.body);
    if !(200..300).contains(&response.status) {
        let detail = parsed
            .as_ref()
            .and_then(|value| {
                value
                    .get("error_description")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| {
                        value
                            .get("error")
                            .and_then(|error| error.get("errors"))
                            .and_then(Value::as_array)
                            .and_then(|errors| errors.first())
                            .and_then(|error| error.get("message"))
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
            })
            .filter(|detail| !detail.is_empty());
        let message = match detail {
            Some(detail) => format!("Apple answered HTTP {}: {detail}.", response.status),
            None => format!("Apple answered HTTP {}.", response.status),
        };
        return Err(AppleAdsError(message));
    }
    Ok(parsed)
}

fn base64_url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// `pemToPkcs8`: a SEC1 "BEGIN EC PRIVATE KEY" key is wrapped as PrivateKeyInfo; anything else is
/// already PKCS #8. Both forms import through `p256`'s PEM/DEK readers.
fn apple_signing_key(pem: &str) -> Result<SigningKey, AppleAdsError> {
    let trimmed = pem.trim();
    if trimmed.contains("BEGIN EC PRIVATE KEY") {
        p256::SecretKey::from_sec1_pem(trimmed)
            .map(|key| SigningKey::from(&key))
            .map_err(|_| AppleAdsError(APPLE_KEY_ERROR.to_owned()))
    } else {
        SigningKey::from_pkcs8_pem(trimmed).map_err(|_| AppleAdsError(APPLE_KEY_ERROR.to_owned()))
    }
}

const APPLE_KEY_ERROR: &str = "The private key could not be read. Paste the P-256 key you generated for the API user (private-key.pem).";

/// `appleAdsClientSecret`: the ES256 client secret Apple's token endpoint takes for an Apple Search
/// Ads API user.
fn apple_ads_client_secret(
    client_id: &str,
    team_id: &str,
    key_id: &str,
    private_key_pem: &str,
    now_ms: i64,
) -> Result<String, AppleAdsError> {
    let key = apple_signing_key(private_key_pem)?;
    let iat = now_ms.div_euclid(1000);
    let header = json!({ "alg": "ES256", "kid": key_id });
    let claims = json!({
        "sub": client_id,
        "aud": "https://appleid.apple.com",
        "iat": iat,
        "exp": iat + 3600,
        "iss": team_id,
    });
    let input = format!(
        "{}.{}",
        base64_url(serde_json::to_string(&header).expect("json").as_bytes()),
        base64_url(serde_json::to_string(&claims).expect("json").as_bytes()),
    );
    let signature: Signature = key.sign(input.as_bytes());
    Ok(format!("{input}.{}", base64_url(&signature.to_bytes())))
}

async fn apple_sync(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    match apple_sync_answer(&state, &project_id, &headers).await {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn apple_sync_answer(
    state: &AppState,
    project_id: &str,
    headers: &HeaderMap,
) -> Result<Value, V2Error> {
    let now = request_now(state);
    let client = database(state).await?;
    authorize(
        &client,
        state,
        headers,
        project_id,
        "project_configuration:integrations:read_write",
    )
    .await?;
    let campaigns = sync_apple_ads_names(state, &client, project_id, now)
        .await
        .map_err(|error| {
            V2Error::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_request", error.0)
        })?;
    drop(client);
    Ok(json!({ "object": "apple_search_ads_sync", "campaigns": campaigns }))
}

/// `syncAppleAdsNames`: loads campaign and ad group names into the connection. Returns how many
/// campaigns were named.
async fn sync_apple_ads_names(
    state: &AppState,
    client: &fr_db::Client,
    project_id: &str,
    now: DateTime<Utc>,
) -> Result<usize, AppleAdsError> {
    let row = ads_db::integration_state(client, project_id, "apple_search_ads")
        .await
        .map_err(|error| AppleAdsError(error.to_string()))?
        .ok_or_else(|| {
            AppleAdsError("Apple Search Ads is not set up for this project.".to_owned())
        })?;
    let settings = row.settings.as_object().cloned().unwrap_or_default();
    let field = |key: &str| {
        settings
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let key = state.store_secret_key().ok().flatten();
    let secrets = unsealed(&row, key.as_ref());
    let (Some(org_id), Some(client_id), Some(team_id), Some(key_id)) = (
        field("org_id"),
        field("client_id"),
        field("team_id"),
        field("key_id"),
    ) else {
        return Err(AppleAdsError("Enter the organization ID, client ID, team ID, key ID and private key of an Apple Search Ads API user to load campaign names.".to_owned()));
    };
    let Some(private_key) = secrets.get("private_key").filter(|value| !value.is_empty()) else {
        return Err(AppleAdsError("Enter the organization ID, client ID, team ID, key ID and private key of an Apple Search Ads API user to load campaign names.".to_owned()));
    };
    let outcome = sync_apple_ads_inner(
        &org_id,
        &client_id,
        &team_id,
        &key_id,
        private_key,
        state,
        now,
    )
    .await;
    let mut updated = settings.clone();
    match outcome {
        Ok((campaigns, ad_groups)) => {
            updated.insert(
                "names".to_owned(),
                json!({
                    "campaigns": &campaigns,
                    "ad_groups": &ad_groups,
                }),
            );
            updated.insert("last_sync_at".to_owned(), json!(now.timestamp_millis()));
            updated.insert("last_sync_error".to_owned(), Value::Null);
            let settings = Value::Object(updated);
            ads_db::save_integration_sync(client, &row.id, &settings, None, now)
                .await
                .map_err(|error| AppleAdsError(error.to_string()))?;
            // Customers attributed to these campaigns now carry the names (customer_attribution).
            let campaign_pairs: Vec<(String, String)> = campaigns.into_iter().collect();
            let ad_group_pairs: Vec<(String, String)> = ad_groups.into_iter().collect();
            ads_db::resync_attribution_names(
                client,
                project_id,
                &campaign_pairs,
                &ad_group_pairs,
                now,
            )
            .await
            .map_err(|error| AppleAdsError(error.to_string()))?;
            Ok(campaign_pairs.len())
        }
        Err(error) => {
            let message: String = error.0.chars().take(500).collect();
            updated.insert("last_sync_at".to_owned(), json!(now.timestamp_millis()));
            updated.insert("last_sync_error".to_owned(), json!(message));
            ads_db::save_integration_sync(
                client,
                &row.id,
                &Value::Object(updated),
                Some(&message),
                now,
            )
            .await
            .map_err(|error| AppleAdsError(error.to_string()))?;
            Err(error)
        }
    }
}

/// The Apple half of `syncAppleAdsNames`: the token, the campaigns and each campaign's ad groups.
async fn sync_apple_ads_inner(
    org_id: &str,
    client_id: &str,
    team_id: &str,
    key_id: &str,
    private_key: &str,
    state: &AppState,
    now: DateTime<Utc>,
) -> Result<(BTreeMap<String, String>, BTreeMap<String, String>), AppleAdsError> {
    let client_secret = apple_ads_client_secret(
        client_id,
        team_id,
        key_id,
        private_key,
        now.timestamp_millis(),
    )?;
    let query = crate::v2::form_encode(&[
        ("grant_type".to_owned(), "client_credentials".to_owned()),
        ("client_id".to_owned(), client_id.to_owned()),
        ("client_secret".to_owned(), client_secret),
        ("scope".to_owned(), "searchadsorg".to_owned()),
    ]);
    let token = apple_json(
        state,
        "POST",
        &format!("{APPLE_TOKEN_URL}?{query}"),
        vec![(
            "content-type".to_owned(),
            "application/x-www-form-urlencoded".to_owned(),
        )],
        "",
    )
    .await?;
    let access_token = token
        .as_ref()
        .and_then(|token| token.get("access_token"))
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AppleAdsError("Apple returned no access token.".to_owned()))?;
    let headers = vec![
        ("authorization".to_owned(), format!("Bearer {access_token}")),
        ("x-ap-context".to_owned(), format!("orgId={org_id}")),
        ("accept".to_owned(), "application/json".to_owned()),
    ];
    let mut campaigns = BTreeMap::new();
    let mut ad_groups = BTreeMap::new();
    let list = apple_json(
        state,
        "GET",
        &format!("{APPLE_ADS_API}/campaigns?limit=1000&offset=0"),
        headers.clone(),
        "",
    )
    .await?;
    for campaign in list
        .as_ref()
        .and_then(|list| list.get("data"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .take(MAX_CAMPAIGNS)
    {
        let Some(id) = campaign.get("id") else {
            continue;
        };
        let Some(name) = campaign.get("name").and_then(Value::as_str) else {
            continue;
        };
        let id_text = match id {
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            _ => continue,
        };
        campaigns.insert(id_text.clone(), name.to_owned());
        let groups = apple_json(
            state,
            "GET",
            &format!("{APPLE_ADS_API}/campaigns/{id_text}/adgroups?limit=1000&offset=0"),
            headers.clone(),
            "",
        )
        .await?;
        for group in groups
            .as_ref()
            .and_then(|groups| groups.get("data"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let (Some(id), Some(name)) =
                (group.get("id"), group.get("name").and_then(Value::as_str))
            else {
                continue;
            };
            let id_text = match id {
                Value::String(text) => text.clone(),
                Value::Number(number) => number.to_string(),
                _ => continue,
            };
            ad_groups.insert(id_text, name.to_owned());
        }
    }
    Ok((campaigns, ad_groups))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(day: &str, kind: &str, count: i64, micros: f64) -> ads_db::AdEventGroupRow {
        ads_db::AdEventGroupRow {
            day: day.to_owned(),
            kind: kind.to_owned(),
            currency: Some("USD".to_owned()),
            network: Some("admob".to_owned()),
            format: Some("rewarded".to_owned()),
            placement: None,
            ad_unit_id: Some("unit".to_owned()),
            mediator: None,
            count,
            micros,
        }
    }

    #[test]
    fn periods_end_today_and_start_n_days_back() {
        let now = DateTime::parse_from_rfc3339("2026-09-01T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let period = period_days("7d", now);
        assert_eq!(period.days.len(), 7);
        assert_eq!(period.days[0], "2026-08-26");
        assert_eq!(period.days[6], "2026-09-01");
        assert_eq!(period.end.format("%Y-%m-%d").to_string(), "2026-09-02");
        assert_eq!(
            period.previous_start.format("%Y-%m-%d").to_string(),
            "2026-08-19"
        );
        assert_eq!(period_days("12m", now).days.len(), 365);
    }

    #[test]
    fn totals_use_displayed_impressions_else_revenue_events() {
        let fx = fr_db::fx::Fx::default();
        let groups = vec![
            group("2026-09-01", AD_REVENUE, 2, 5_000_000.0),
            group("2026-09-01", AD_DISPLAYED, 3, 0.0),
            group("2026-09-01", AD_OPENED, 1, 0.0),
            group("2026-09-01", AD_LOADED, 4, 0.0),
            group("2026-09-01", AD_FAILED, 2, 0.0),
        ];
        let totals = ad_totals(&groups, &fx);
        assert_eq!(totals.ad_revenue, 5.0);
        assert_eq!(totals.impressions, 3.0);
        assert_eq!(totals.ecpm, Some(1666.67));
        assert_eq!(totals.clicks, 1.0);
        assert_eq!(totals.ctr, Some(0.3333));
        assert_eq!(totals.fill_rate, Some(0.6667));
        assert_eq!(totals.revenue_events, 2.0);
        // Without a displayed event, revenue events are impressions.
        let totals = ad_totals(&groups[..1], &fx);
        assert_eq!(totals.impressions, 2.0);
        assert_eq!(totals.ecpm, Some(2500.0));
    }

    #[test]
    fn overview_series_and_breakdowns_follow_the_typescript() {
        let fx = fr_db::fx::Fx::default();
        let groups = vec![
            group("2026-09-01", AD_REVENUE, 2, 5_000_000.0),
            group("2026-09-01", AD_DISPLAYED, 3, 0.0),
            ads_db::AdEventGroupRow {
                network: Some("applovin".to_owned()),
                format: Some("banner".to_owned()),
                ..group("2026-08-31", AD_REVENUE, 1, 1_000_000.0)
            },
            ads_db::AdEventGroupRow {
                network: Some("applovin".to_owned()),
                format: Some("banner".to_owned()),
                ..group("2026-08-31", AD_DISPLAYED, 1, 0.0)
            },
        ];
        let days = vec!["2026-08-31".to_owned(), "2026-09-01".to_owned()];
        let ov = ads_overview(&groups, &days, &fx, &[("2026-09-01".to_owned(), 4.0)], 2);
        assert_eq!(ov["totals"]["ad_revenue"], json!(6));
        assert_eq!(ov["totals"]["subscription_revenue"], json!(4));
        assert_eq!(ov["totals"]["total_revenue"], json!(10));
        assert_eq!(ov["totals"]["ad_share"], json!(0.6));
        assert_eq!(ov["totals"]["ad_customers"], json!(2));
        let series = ov["series"].as_array().unwrap();
        assert_eq!(series.len(), 2);
        assert_eq!(series[0]["date"], json!("2026-08-31"));
        assert_eq!(series[0]["ad_revenue"], json!(1));
        assert_eq!(series[0]["impressions"], json!(1));
        assert_eq!(series[1]["subscription_revenue"], json!(4));
        // Breakdowns are sorted by revenue, then impressions, then key.
        let network = ov["breakdowns"]["network"].as_array().unwrap();
        assert_eq!(network[0]["key"], json!("admob"));
        assert_eq!(network[0]["share"], json!(0.8333));
        assert_eq!(network[1]["key"], json!("applovin"));
        assert_eq!(network[1]["share"], json!(0.1667));
    }

    #[test]
    fn unknown_currencies_are_listed_unconverted() {
        let fx = fr_db::fx::Fx::default();
        let mut group = group("2026-09-01", AD_REVENUE, 1, 2_500_000.0);
        group.currency = Some("ZZZ".to_owned());
        let ov = ads_overview(&[group], &["2026-09-01".to_owned()], &fx, &[], 0);
        assert_eq!(ov["totals"]["ad_revenue"], json!(0));
        assert_eq!(
            ov["unconverted"],
            json!([{"currency": "ZZZ", "amount": 2.5}])
        );
    }

    // ---- The SSV callback and the reward helpers (`packages/core/src/ads/index.ts`) ---------

    /// A DER ECDSA signature from the 64-byte r‖s, padding a high bit like an ASN.1 INTEGER.
    fn der(r: &[u8], s: &[u8]) -> Vec<u8> {
        fn integer(bytes: &[u8]) -> Vec<u8> {
            let mut body = bytes.to_vec();
            while body.len() > 1 && body[0] == 0 {
                body.remove(0);
            }
            if body[0] & 0x80 != 0 {
                body.insert(0, 0);
            }
            let mut out = vec![0x02, body.len() as u8];
            out.extend(body);
            out
        }
        let mut body = integer(r);
        body.extend(integer(s));
        let mut out = vec![0x30, body.len() as u8];
        out.extend(body);
        out
    }

    #[test]
    fn a_callback_keeps_the_signed_message_and_refuses_appended_parameters() {
        let query = "ad_unit=ca-app-pub-1%2F1&custom_data=%7B%22a%22%3A1%7D&user_id=alice&signature=abcd_-EF&key_id=42";
        let callback = parse_admob_callback(query).expect("valid");
        assert_eq!(
            callback.message,
            "ad_unit=ca-app-pub-1%2F1&custom_data=%7B%22a%22%3A1%7D&user_id=alice"
        );
        assert_eq!(callback.signature, "abcd_-EF");
        assert_eq!(callback.key_id, "42");
        assert_eq!(
            callback.params.get("custom_data").map(String::as_str),
            Some(r#"{"a":1}"#)
        );
        assert_eq!(
            callback.params.get("ad_unit").map(String::as_str),
            Some("ca-app-pub-1/1")
        );
        // Nothing may follow key_id, a repeated parameter is not Google's, and no tail is no callback.
        assert!(parse_admob_callback(&format!("{query}&user_id=mallory")).is_none());
        assert!(parse_admob_callback("user_id=a&user_id=b&signature=abcd&key_id=42").is_none());
        assert!(parse_admob_callback("user_id=alice").is_none());
        assert!(parse_admob_callback("user_id=a&signature=ab%ZZ&key_id=42").is_none());
        // A query that starts with `?` and a percent-encoded signature.
        let callback = parse_admob_callback("?user_id=a&signature=a%2Bb&key_id=7").expect("valid");
        assert_eq!(callback.signature, "a+b");
    }

    #[test]
    fn the_der_signature_becomes_p1363() {
        let r = [0xFFu8; 32];
        let s = [0x01u8; 32];
        let encoded = der(&r, &s);
        let out = der_to_p1363(&encoded, 32).expect("valid");
        assert_eq!(&out[..32], &r);
        assert_eq!(&out[32..], &s);
        // A short integer is right-padded into its 32 bytes (s = 1).
        let short = der(&[0x00u8; 32], &[1]);
        let out = der_to_p1363(&short, 32).expect("valid");
        assert_eq!(&out[..32], &[0u8; 32]);
        assert_eq!(out[63], 1);
        assert!(der_to_p1363(&[0x31, 0x00], 32).is_none());
        assert!(der_to_p1363(&[0x30, 0x00, 0x00], 32).is_none());
        assert!(der_to_p1363(&encoded[..encoded.len() - 1], 32).is_none());
    }

    #[test]
    fn custom_data_must_be_the_sdks_token() {
        assert_eq!(
            parse_reward_custom_data(Some(
                r#"{"api_key":"appl_1","client_transaction_id":"ctx","impression_id":"imp"}"#
            )),
            Some(RewardCustomData {
                api_key: "appl_1".to_owned(),
                client_transaction_id: "ctx".to_owned(),
                impression_id: Some("imp".to_owned()),
            })
        );
        assert!(parse_reward_custom_data(None).is_none());
        assert!(parse_reward_custom_data(Some("not json")).is_none());
        assert!(
            parse_reward_custom_data(Some(r#"{"api_key":"","client_transaction_id":"ctx"}"#))
                .is_none()
        );
        assert!(parse_reward_custom_data(Some(r#"{"api_key":"a"}"#)).is_none());
    }

    #[test]
    fn an_ad_unit_matches_with_or_without_its_publisher_prefix() {
        assert!(ad_unit_matches(Some("ca-app-pub-1/2"), Some("2")));
        assert!(ad_unit_matches(Some("2"), Some("ca-app-pub-1/2")));
        assert!(ad_unit_matches(Some(" 2 "), Some("2")));
        assert!(!ad_unit_matches(Some("3"), Some("2")));
        assert!(!ad_unit_matches(Some(""), Some("2")));
        assert!(!ad_unit_matches(None, Some("2")));
    }

    fn rule(position: i32, kind: &str) -> ads_db::RewardRuleRow {
        ads_db::RewardRuleRow {
            id: format!("rule_{position}"),
            project_id: "proj".to_owned(),
            name: format!("Rule {position}"),
            enabled: true,
            position,
            app_id: None,
            ad_unit_id: None,
            reward_item: None,
            kind: kind.to_owned(),
            currency_code: Some("gems".to_owned()),
            amount: Some(5),
            multiplier: None,
            entitlement_id: None,
            duration_minutes: None,
            created_at: DateTime::from_timestamp_millis(0).unwrap(),
            updated_at: None,
        }
    }

    #[test]
    fn the_first_matching_rule_by_position_grants() {
        let mut later = rule(2, "virtual_currency");
        later.ad_unit_id = Some("ca-app-pub-1/2".to_owned());
        let mut first = rule(1, "virtual_currency");
        first.reward_item = Some("Coins".to_owned());
        let rules = vec![later, first];
        // The reward item matches case-insensitively, and the rule without a unit matches any.
        let matched =
            match_reward_rule(&rules, None, Some("9"), Some("coins"), None).expect("matched");
        assert_eq!(matched.id, "rule_1");
        // No rule for this reward item: the rule that names one does not match another item.
        assert!(match_reward_rule(&rules, None, Some("9"), Some("gems"), None).is_none());
        // Disabled rules never match.
        let mut disabled = rule(0, "virtual_currency");
        disabled.enabled = false;
        assert!(match_reward_rule(&[disabled], None, None, None, None).is_none());
    }

    #[test]
    fn the_currency_amount_is_the_fixed_amount_or_the_multiplier() {
        let mut rule = rule(0, "virtual_currency");
        assert_eq!(rule_currency_amount(&rule, Some(50)), 5);
        rule.multiplier = Some(2.0);
        assert_eq!(rule_currency_amount(&rule, Some(50)), 100);
        assert_eq!(rule_currency_amount(&rule, None), 1);
        rule.multiplier = Some(1.4);
        assert_eq!(rule_currency_amount(&rule, Some(5)), 7);
        rule.multiplier = Some(1.0);
        assert_eq!(
            rule_currency_amount(&rule, Some(MAX_REWARD_AMOUNT)),
            MAX_REWARD_AMOUNT
        );
        rule.multiplier = None;
        rule.amount = Some(-3);
        assert_eq!(rule_currency_amount(&rule, None), 0);
    }

    fn verification(
        status: &str,
        rewards: Value,
        failure: Option<&str>,
    ) -> ads_db::VerificationRow {
        ads_db::VerificationRow {
            id: "adrw_1".to_owned(),
            app_id: None,
            customer_id: Some("cus_1".to_owned()),
            app_user_id: "alice".to_owned(),
            client_transaction_id: "ctx".to_owned(),
            network: "admob".to_owned(),
            network_transaction_id: "txn".to_owned(),
            ad_unit_id: None,
            impression_id: None,
            reward_item: None,
            reward_amount: None,
            status: status.to_owned(),
            failure_reason: failure.map(str::to_owned),
            rule_id: None,
            rewards,
            is_sandbox: false,
            occurred_at: DateTime::from_timestamp_millis(0).unwrap(),
            created_at: DateTime::from_timestamp_millis(0).unwrap(),
        }
    }

    #[test]
    fn the_sdk_poll_body_carries_the_rewards_or_the_reason() {
        assert_eq!(reward_answer(None), json!({ "status": "pending" }));
        let row = verification("granting", json!([]), None);
        assert_eq!(reward_answer(Some(&row)), json!({ "status": "pending" }));
        let row = verification(
            "verified",
            json!([
                { "type": "virtual_currency", "code": "gems", "amount": 5 },
                { "type": "virtual_currency", "code": "coins", "amount": 1 },
            ]),
            None,
        );
        assert_eq!(
            reward_answer(Some(&row)),
            json!({
                "status": "verified",
                "reward": { "type": "virtual_currency", "code": "gems", "amount": 5 },
                "more_rewards": [{ "type": "virtual_currency", "code": "coins", "amount": 1 }],
            })
        );
        let row = verification("failed", json!([]), Some("unknown_ad_unit"));
        assert_eq!(
            reward_answer(Some(&row)),
            json!({
                "status": "failed",
                "failure_reason": "unknown_ad_unit",
                "message": "The callback's ad unit is not one of this project's. Connect AdMob, or name the ad unit on a reward rule.",
            })
        );
        let row = verification("failed", json!([]), None);
        assert_eq!(
            reward_answer(Some(&row))["failure_reason"],
            json!("verification_failed")
        );
    }

    #[test]
    fn an_oauth_client_id_is_googles_host_pattern() {
        assert!(is_google_oauth_client_id(
            "123-abc.apps.googleusercontent.com"
        ));
        assert!(is_google_oauth_client_id(
            "a.b_c-d.apps.googleusercontent.com"
        ));
        assert!(!is_google_oauth_client_id(
            "abc.apps.googleusercontent.com.evil"
        ));
        assert!(!is_google_oauth_client_id(".apps.googleusercontent.com"));
        assert!(!is_google_oauth_client_id(
            "abc/def.apps.googleusercontent.com"
        ));
        assert!(!is_google_oauth_client_id("abc"));
    }

    #[test]
    fn a_test_reward_uuid_is_uppercase_and_shaped_like_crypto_randomuuid() {
        let uuid = uuid_upper(&[0xabu8; 32]);
        assert_eq!(uuid.len(), 36);
        assert_eq!(&uuid[8..9], "-");
        assert_eq!(uuid, uuid.to_uppercase());
        assert!(uuid.starts_with("ABABABAB-"));
    }

    #[test]
    fn the_rule_shape_carries_every_column() {
        let rule = ads_db::RewardRuleRow {
            id: "adrr_1".to_owned(),
            project_id: "proj".to_owned(),
            name: "Gems".to_owned(),
            enabled: true,
            position: 2,
            app_id: None,
            ad_unit_id: Some("ca-app-pub-1/2".to_owned()),
            reward_item: None,
            kind: "virtual_currency".to_owned(),
            currency_code: Some("gems".to_owned()),
            amount: Some(10),
            multiplier: None,
            entitlement_id: None,
            duration_minutes: None,
            created_at: DateTime::from_timestamp_millis(1_788_000_000_000).unwrap(),
            updated_at: None,
        };
        assert_eq!(
            rule_json(&rule),
            json!({
                "object": "ad_reward_rule", "id": "adrr_1", "name": "Gems", "enabled": true,
                "position": 2, "app_id": null, "ad_unit_id": "ca-app-pub-1/2",
                "reward_item": null, "kind": "virtual_currency", "currency_code": "gems",
                "amount": 10, "multiplier": null, "entitlement_id": null,
                "duration_minutes": null, "created_at": 1_788_000_000_000i64,
                "updated_at": null,
            })
        );
    }
}
