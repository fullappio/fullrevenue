//! The network half of `apps/server/src/services/fx.ts`: fetch the ECB's daily reference rates and
//! the currency API's daily file, and cache them in `fx_rates` (`fr_db::fx::save`).
//!
//! The TypeScript fetches on demand: `usdValue(db, price, at, fetch)` asks the sources when the
//! cache has no day within four days of the purchase. Here the purchase path converts without
//! network (`fr_db::fx::usd_value`, the TypeScript's `usdValue(…, null)`: the cache within four days,
//! else the nearest of the cached day before, the cached day after and the bundled table), and this
//! job keeps the cache current: once an hour both schedulers (the Worker cron and the self-hosted
//! interval) call [`run_fx_refresh_tick`], which asks a source for today's rates unless today is
//! already cached. One ECB request returns the last 14 days ([`ECB_WINDOW_DAYS`]), so a missed run
//! is filled by the next one.
//!
//! The network is the deployments' [`ExportTransport`] seam (GET with its full body through
//! `send_bytes`); tests pass a fake. A failed or empty answer saves nothing and is retried on the
//! next run.

use chrono::{DateTime, Utc};
use serde_json::Value;

use fr_db::fx::{RateDay, Source, add_days, iso_day, parse_ecb_csv, parse_usd_json, save};
use fr_db::models::QueryError;

use crate::webhook_delivery::{DeliveryTickError, ExportTransport, HttpBytesRequest};

/// The ECB data API series of every currency against the euro.
pub const ECB_URL: &str = "https://data-api.ecb.europa.eu/service/data/EXR/D..EUR.SP00.A";

/// Days of ECB rates fetched before the date asked for (`ECB_WINDOW_DAYS`).
pub const ECB_WINDOW_DAYS: i64 = 14;

/// `usdSourceUrls(date)`: jsDelivr first, its Cloudflare Pages mirror second.
pub fn usd_source_urls(date: &str) -> [String; 2] {
    [
        format!(
            "https://cdn.jsdelivr.net/npm/@fawazahmed0/currency-api@{date}/v1/currencies/usd.json"
        ),
        format!("https://{date}.currency-api.pages.dev/v1/currencies/usd.json"),
    ]
}

/// `get(fetchFn, url, accept)`: the body of a 2xx answer, `None` for anything else.
async fn get(transport: &dyn ExportTransport, url: &str, accept: &str) -> Option<String> {
    let answer = transport
        .send_bytes(HttpBytesRequest {
            method: "GET".to_owned(),
            url: url.to_owned(),
            headers: vec![("accept".to_owned(), accept.to_owned())],
            body: Vec::new(),
        })
        .await
        .ok()?;
    (200..300)
        .contains(&answer.status)
        .then(|| String::from_utf8_lossy(&answer.body).into_owned())
}

/// `FETCHERS.ecb(fetch, date)`: the 14 days up to `date`, one request.
pub async fn fetch_ecb(transport: &dyn ExportTransport, date: &str) -> Vec<RateDay> {
    let url = format!(
        "{ECB_URL}?startPeriod={}&endPeriod={date}&format=csvdata&detail=dataonly",
        add_days(date, -ECB_WINDOW_DAYS)
    );
    match get(transport, &url, "text/csv").await {
        Some(csv) => parse_ecb_csv(&csv),
        None => Vec::new(),
    }
}

/// `FETCHERS.usd(fetch, date)`: the day's file from the first host that has it; for today, also
/// yesterday's when today's is not published yet.
pub async fn fetch_usd(transport: &dyn ExportTransport, date: &str, today: &str) -> Vec<RateDay> {
    let days = if date == today {
        vec![date.to_owned(), add_days(date, -1)]
    } else {
        vec![date.to_owned()]
    };
    for day in days {
        for url in usd_source_urls(&day) {
            let Some(body) = get(transport, &url, "application/json").await else {
                continue;
            };
            let Ok(json) = serde_json::from_str::<Value>(&body) else {
                continue;
            };
            if let Some(parsed) = parse_usd_json(&json) {
                return vec![parsed];
            }
        }
    }
    Vec::new()
}

/// What one refresh saved: the days written per source.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FxRefreshReport {
    pub ecb_days: usize,
    pub usd_days: usize,
}

/// `refresh(db, source, date, fetch)`: ask one source for `date` and cache what it answers.
/// Returns how many days were saved (0 when the source failed or had nothing).
pub async fn refresh(
    client: &fr_db::Client,
    transport: &dyn ExportTransport,
    source: Source,
    date: &str,
    now: DateTime<Utc>,
) -> Result<usize, QueryError> {
    let days = match source {
        Source::Ecb => fetch_ecb(transport, date).await,
        Source::Usd => fetch_usd(transport, date, &iso_day(now)).await,
    };
    if !days.is_empty() {
        save(client, source, &days, now).await?;
    }
    Ok(days.len())
}

/// [`refresh`] of today for both sources, skipping a source whose cache already has today.
/// Failures save nothing (the next run asks again).
pub async fn refresh_rates(
    client: &fr_db::Client,
    transport: &dyn ExportTransport,
    now: DateTime<Utc>,
) -> Result<FxRefreshReport, QueryError> {
    let today = iso_day(now);
    let mut report = FxRefreshReport::default();
    for source in [Source::Ecb, Source::Usd] {
        let latest = fr_db::fx::cached_on_or_before(client, source, &today).await?;
        if latest.is_some_and(|day| day.date == today) {
            continue;
        }
        let saved = refresh(client, transport, source, &today, now).await?;
        match source {
            Source::Ecb => report.ecb_days = saved,
            Source::Usd => report.usd_days = saved,
        }
    }
    Ok(report)
}

/// The scheduler entry: open one client for `database_url`, refresh the rates, close it.
pub async fn run_fx_refresh_tick(
    database_url: Option<&str>,
    transport: &dyn ExportTransport,
    now: DateTime<Utc>,
) -> Result<FxRefreshReport, DeliveryTickError> {
    let database_url = database_url.ok_or(DeliveryTickError::NoDatabase)?;
    let client = fr_db::connect(database_url).await?;
    let report = refresh_rates(&client, transport, now).await?;
    drop(client);
    Ok(report)
}
