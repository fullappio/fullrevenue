//! Exchange rates, ported from `apps/server/src/services/fx.ts`: `fxLookup` (charts, ads),
//! `ratesOn` / `usdValue` (purchases) and the `fx_rates` cache writes.
//!
//! Two cached sources in `fx_rates`: the ECB's daily reference rates (`ecb`, units per EUR) and the
//! fawazahmed0 currency API (`usd`, units per USD). [`Fx`] uses the last day before a date that has
//! rows, and the bundled tables for a source with no rows at all; [`usd_value`] is `usdValue`
//! without network (the cached day within four days, else the nearest of the cached day before,
//! the cached day after and the bundled table). No network here: `fr_api::fx` fetches the sources
//! (the hourly refresh job) and saves through [`save`]; `ensureEcbRange` (a chart's on-demand range
//! fill) is not ported.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::client::Client;
use crate::db::Executor;
use crate::models::QueryError;

pub const BUNDLED_ECB_DATE: &str = "2026-09-30";
pub const BUNDLED_ECB: &[(&str, f64)] = &[
    ("AUD", 1.6297),
    ("BRL", 5.9077),
    ("CAD", 1.6105),
    ("CHF", 0.9478),
    ("CNY", 7.613),
    ("CZK", 24.44),
    ("DKK", 7.4755),
    ("EUR", 1.0),
    ("GBP", 0.85463),
    ("HKD", 8.9095),
    ("HUF", 366.2),
    ("IDR", 20315.34),
    ("ILS", 3.4901),
    ("INR", 108.8205),
    ("ISK", 137.0),
    ("JPY", 178.27),
    ("KRW", 1539.06),
    ("MXN", 20.5816),
    ("MYR", 4.6306),
    ("NOK", 10.9015),
    ("NZD", 2.0115),
    ("PHP", 71.204),
    ("PLN", 4.369),
    ("RON", 5.2788),
    ("SEK", 11.331),
    ("SGD", 1.4503),
    ("THB", 38.113),
    ("TRY", 55.6596),
    ("USD", 1.1355),
    ("ZAR", 18.6123),
];

pub const BUNDLED_USD_DATE: &str = "2026-09-30";
pub const BUNDLED_USD: &[(&str, f64)] = &[
    ("AED", 3.6725),
    ("AFN", 64.2786),
    ("ALL", 81.2509),
    ("AMD", 363.55),
    ("ANG", 1.803),
    ("AOA", 918.614),
    ("ARS", 1524.91),
    ("AUD", 1.4342),
    ("AWG", 1.79),
    ("AZN", 1.7),
    ("BAM", 1.72589),
    ("BBD", 2.0),
    ("BDT", 123.101),
    ("BGN", 1.72589),
    ("BHD", 0.376),
    ("BIF", 2998.13),
    ("BMD", 1.0),
    ("BND", 1.2781),
    ("BOB", 12.0197),
    ("BRL", 5.20395),
    ("BSD", 1.0),
    ("BTN", 95.9654),
    ("BWP", 13.6608),
    ("BYN", 3.02102),
    ("BZD", 2.0135),
    ("CAD", 1.41979),
    ("CDF", 2311.5),
    ("CHF", 0.83462),
    ("CLP", 972.885),
    ("CNH", 6.70655),
    ("CNY", 6.70523),
    ("COP", 3333.73),
    ("CRC", 456.336),
    ("CUC", 0.99993),
    ("CUP", 24.0196),
    ("CVE", 97.306),
    ("CZK", 21.5625),
    ("DJF", 178.063),
    ("DKK", 6.59638),
    ("DOP", 59.4873),
    ("DZD", 133.856),
    ("EGP", 52.0995),
    ("ERN", 15.0),
    ("ETB", 162.629),
    ("EUR", 0.882434),
    ("FJD", 2.24425),
    ("FKP", 0.755986),
    ("GBP", 0.755986),
    ("GEL", 2.59812),
    ("GGP", 0.755986),
    ("GHS", 11.6752),
    ("GIP", 0.755986),
    ("GMD", 74.2069),
    ("GNF", 8798.08),
    ("GTQ", 7.63785),
    ("GYD", 209.418),
    ("HKD", 7.84619),
    ("HNL", 26.8504),
    ("HRK", 6.6487),
    ("HTG", 130.942),
    ("HUF", 323.555),
    ("IDR", 17868.5),
    ("ILS", 3.0686),
    ("IMP", 0.755986),
    ("INR", 95.9654),
    ("IQD", 1310.43),
    ("IRR", 1693670.0),
    ("ISK", 120.717),
    ("JEP", 0.755986),
    ("JMD", 158.271),
    ("JOD", 0.709),
    ("JPY", 157.137),
    ("KES", 129.735),
    ("KGS", 87.456),
    ("KHR", 4055.49),
    ("KMF", 434.129),
    ("KPW", 899.937),
    ("KRW", 1355.17),
    ("KWD", 0.308689),
    ("KYD", 0.830472),
    ("KZT", 439.742),
    ("LAK", 22493.8),
    ("LBP", 89568.3),
    ("LKR", 330.832),
    ("LRD", 171.398),
    ("LSL", 16.3932),
    ("LYD", 6.39973),
    ("MAD", 9.68575),
    ("MDL", 17.748),
    ("MGA", 4408.18),
    ("MKD", 54.3018),
    ("MMK", 2099.7),
    ("MNT", 3598.84),
    ("MOP", 8.08157),
    ("MRU", 40.149),
    ("MUR", 47.7922),
    ("MVR", 15.4596),
    ("MWK", 1735.89),
    ("MXN", 18.0726),
    ("MYR", 4.08084),
    ("MZN", 63.8723),
    ("NAD", 16.3932),
    ("NGN", 1328.18),
    ("NIO", 36.7853),
    ("NOK", 9.60601),
    ("NPR", 153.617),
    ("NZD", 1.77286),
    ("OMR", 0.384726),
    ("PAB", 1.0),
    ("PEN", 3.44248),
    ("PGK", 4.52392),
    ("PHP", 62.6112),
    ("PKR", 277.027),
    ("PLN", 3.85534),
    ("PYG", 5879.6),
    ("QAR", 3.64),
    ("RON", 4.65724),
    ("RSD", 103.677),
    ("RUB", 83.7408),
    ("RWF", 1474.93),
    ("SAR", 3.75),
    ("SBD", 8.04589),
    ("SCR", 14.5792),
    ("SDG", 600.122),
    ("SEK", 9.99752),
    ("SGD", 1.2781),
    ("SHP", 0.755986),
    ("SLL", 24636.7),
    ("SOS", 571.228),
    ("SRD", 37.715),
    ("SSP", 5712.59),
    ("STD", 21757.0),
    ("STN", 21.757),
    ("SVC", 8.75),
    ("SYP", 13001.1),
    ("SZL", 16.3932),
    ("THB", 33.5767),
    ("TJS", 9.21427),
    ("TMT", 3.50839),
    ("TND", 2.97294),
    ("TOP", 2.40819),
    ("TRY", 49.0104),
    ("TTD", 6.78637),
    ("TWD", 31.8884),
    ("TZS", 2641.97),
    ("UAH", 44.804),
    ("UGX", 3919.62),
    ("USD", 1.0),
    ("UYU", 40.1268),
    ("UZS", 11832.1),
    ("VEF", 85827200.0),
    ("VES", 858.272),
    ("VND", 25934.4),
    ("VUV", 119.783),
    ("WST", 2.76001),
    ("XAF", 578.839),
    ("XCD", 2.70644),
    ("XOF", 578.839),
    ("XPF", 105.302),
    ("YER", 236.387),
    ("ZAR", 16.3932),
    ("ZMW", 19.6109),
    ("ZWL", 67097.3),
];

/// One cached day of rates (`fx_rates`).
#[derive(Debug, Clone, PartialEq)]
pub struct RateDay {
    pub date: String,
    pub rates: HashMap<String, f64>,
}

fn bundled_day(date: &str, table: &[(&str, f64)]) -> RateDay {
    RateDay {
        date: date.to_owned(),
        rates: table
            .iter()
            .map(|(code, value)| ((*code).to_owned(), *value))
            .collect(),
    }
}

/// Every cached rate in one lookup, like `fxLookup(db)`: `to_usd(amount, currency, at)` and
/// `per_usd(currency, at)` at the last day on or before `at` that has rates (ECB first, the `usd`
/// source for currencies the ECB does not publish), else the first cached day, else the bundled
/// table.
#[derive(Debug, Clone, PartialEq)]
pub struct Fx {
    ecb: Vec<RateDay>,
    usd: Vec<RateDay>,
}

impl Default for Fx {
    fn default() -> Self {
        Self {
            ecb: vec![bundled_day(BUNDLED_ECB_DATE, BUNDLED_ECB)],
            usd: vec![bundled_day(BUNDLED_USD_DATE, BUNDLED_USD)],
        }
    }
}

impl Fx {
    /// `fxLookup`'s tables: rows in date order per source, the bundled table when a source is empty.
    pub fn from_rows(rows: Vec<(String, String, HashMap<String, f64>)>) -> Self {
        let mut ecb = Vec::new();
        let mut usd = Vec::new();
        for (source, date, rates) in rows {
            let day = RateDay { date, rates };
            match source.as_str() {
                "ecb" => ecb.push(day),
                "usd" => usd.push(day),
                _ => {}
            }
        }
        if ecb.is_empty() {
            ecb.push(bundled_day(BUNDLED_ECB_DATE, BUNDLED_ECB));
        }
        if usd.is_empty() {
            usd.push(bundled_day(BUNDLED_USD_DATE, BUNDLED_USD));
        }
        ecb.sort_by(|a, b| a.date.cmp(&b.date));
        usd.sort_by(|a, b| a.date.cmp(&b.date));
        Self { ecb, usd }
    }

    fn on<'a>(table: &'a [RateDay], day: &str) -> &'a RateDay {
        let mut best: Option<usize> = None;
        for (index, row) in table.iter().enumerate() {
            if row.date.as_str() <= day {
                best = Some(index);
            } else {
                break;
            }
        }
        &table[best.unwrap_or(0)]
    }

    /// Units of `currency` per 1 USD on a date, or `None` if unknown.
    pub fn per_usd(&self, currency: &str, at_ms: i64) -> Option<f64> {
        let currency = currency.to_uppercase();
        if currency == "USD" {
            return Some(1.0);
        }
        let day = iso_day_ms(at_ms);
        let ecb = &Self::on(&self.ecb, &day).rates;
        if let (Some(rate), Some(usd)) = (ecb.get(&currency), ecb.get("USD")) {
            return Some(rate / usd);
        }
        Self::on(&self.usd, &day).rates.get(&currency).copied()
    }

    /// The USD value of an amount at a date, or `None` when the currency has no rate.
    pub fn to_usd(&self, amount: f64, currency: &str, at_ms: i64) -> Option<f64> {
        self.per_usd(currency, at_ms).map(|rate| amount / rate)
    }

    /// USD value rounded to 4 decimals, like `usdValue` (`Math.round(n * 10_000) / 10_000`).
    pub fn usd_value(&self, amount: f64, currency: &str, at_ms: i64) -> Option<f64> {
        self.to_usd(amount, currency, at_ms)
            .map(|value| fr_core::js::js_round(value * 10_000.0) / 10_000.0)
    }
}

fn iso_day_ms(at_ms: i64) -> String {
    let date = DateTime::<Utc>::from_timestamp_millis(at_ms)
        .unwrap_or_else(|| DateTime::<Utc>::from_timestamp_millis(0).expect("epoch"))
        .date_naive();
    date.format("%Y-%m-%d").to_string()
}

/// `fxLookup(db)`: every `fx_rates` row, in date order.
pub async fn lookup(client: &Client) -> Result<Fx, QueryError> {
    let rows = client
        .query(
            "select source, date, rates from fx_rates order by date asc",
            &[],
        )
        .await?;
    Ok(Fx::from_rows(
        rows.into_iter()
            .map(|row| {
                let rates: HashMap<String, f64> = match row.get::<_, Value>("rates") {
                    Value::Object(entries) => entries
                        .into_iter()
                        .filter_map(|(key, value)| value.as_f64().map(|value| (key, value)))
                        .collect(),
                    _ => HashMap::new(),
                };
                (
                    row.get::<_, String>("source"),
                    row.get::<_, String>("date"),
                    rates,
                )
            })
            .collect(),
    ))
}

// ---- `usdValue` and the rate cache -------------------------------------------------------------
//
// `services/fx.ts`' write side: `ratesOn` per source and date (the cache within four days, else the
// nearest of the cached day before, the cached day after and the bundled table), `usdValue` on top
// of it, and the `fx_rates` upsert the refresh job (`fr_api::fx`) writes with. The network half
// (`FETCHERS`, the parsers' callers) lives in `fr-api`, which owns the HTTP seams.

/// A rate source: `ecb` (units per EUR) or `usd` (the currency API, units per USD).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Ecb,
    Usd,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Ecb => "ecb",
            Source::Usd => "usd",
        }
    }

    /// `BUNDLED[source]`.
    pub fn bundled(self) -> RateDay {
        match self {
            Source::Ecb => bundled_day(BUNDLED_ECB_DATE, BUNDLED_ECB),
            Source::Usd => bundled_day(BUNDLED_USD_DATE, BUNDLED_USD),
        }
    }
}

/// The ECB skips weekends and TARGET holidays; the longest gap (Easter) is 4 days.
pub const MAX_GAP_DAYS: i64 = 4;
/// The currency API's history starts on this day; earlier purchases use it.
pub const USD_SOURCE_FIRST_DAY: &str = "2024-03-02";

/// `day(d)`: the UTC calendar day, `YYYY-MM-DD`.
pub fn iso_day(at: DateTime<Utc>) -> String {
    at.date_naive().format("%Y-%m-%d").to_string()
}

/// `addDays(date, n)`.
pub fn add_days(date: &str, days: i64) -> String {
    match chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d") {
        Ok(day) => (day + chrono::Duration::days(days))
            .format("%Y-%m-%d")
            .to_string(),
        Err(_) => date.to_owned(),
    }
}

/// `gapDays(from, to)`: whole days from `from` to `to` (negative when `to` is earlier).
pub fn gap_days(from: &str, to: &str) -> i64 {
    let parse = |date: &str| chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok();
    match (parse(from), parse(to)) {
        (Some(from), Some(to)) => (to - from).num_days(),
        _ => i64::MAX / 4,
    }
}

fn rates_of(value: Value) -> HashMap<String, f64> {
    match value {
        Value::Object(entries) => entries
            .into_iter()
            .filter_map(|(key, value)| value.as_f64().map(|value| (key, value)))
            .collect(),
        _ => HashMap::new(),
    }
}

/// `cachedOnOrBefore(db, source, date)`.
pub async fn cached_on_or_before(
    client: &Client,
    source: Source,
    date: &str,
) -> Result<Option<RateDay>, QueryError> {
    let row = client
        .query_opt(
            "select date, rates from fx_rates where source = $1 and date <= $2 \
             order by date desc limit 1",
            &[&source.as_str(), &date],
        )
        .await?;
    Ok(row.map(|row| RateDay {
        date: row.get("date"),
        rates: rates_of(row.get("rates")),
    }))
}

/// `cachedAfter(db, source, date)`: the first cached day on or after `date`.
pub async fn cached_after(
    client: &Client,
    source: Source,
    date: &str,
) -> Result<Option<RateDay>, QueryError> {
    let row = client
        .query_opt(
            "select date, rates from fx_rates where source = $1 and date >= $2 \
             order by date asc limit 1",
            &[&source.as_str(), &date],
        )
        .await?;
    Ok(row.map(|row| RateDay {
        date: row.get("date"),
        rates: rates_of(row.get("rates")),
    }))
}

/// `save(db, source, days)`: upsert on `(source, date)`, refreshing `rates` and `fetched_at`.
pub async fn save(
    client: &Client,
    source: Source,
    days: &[RateDay],
    now: DateTime<Utc>,
) -> Result<(), QueryError> {
    for day in days {
        let rates: serde_json::Map<String, Value> = day
            .rates
            .iter()
            .map(|(code, rate)| (code.clone(), serde_json::json!(rate)))
            .collect();
        let rates = Value::Object(rates);
        client
            .execute(
                "insert into fx_rates (source, date, rates, fetched_at) values ($1, $2, $3, $4) \
                 on conflict (source, date) do update set rates = excluded.rates, \
                 fetched_at = excluded.fetched_at",
                &[&source.as_str(), &day.date, &rates, &now],
            )
            .await?;
    }
    Ok(())
}

/// The day `ratesOn` asks for: today for a future date (a clock ahead of the sources), and the
/// currency API's first day for anything before it.
pub fn wanted_day(source: Source, at: DateTime<Utc>, today: DateTime<Utc>) -> String {
    let mut date = iso_day(if at > today { today } else { at });
    if source == Source::Usd && date.as_str() < USD_SOURCE_FIRST_DAY {
        date = USD_SOURCE_FIRST_DAY.to_owned();
    }
    date
}

/// `ratesOn(db, at, null, source)`: the cached day on or before the date when it is at most four
/// days old, else the nearest of that day, the first cached day after it and the bundled table.
/// No network: the refresh job (`fr_api::fx`) keeps `fx_rates` current.
pub async fn rates_on(
    client: &Client,
    at: DateTime<Utc>,
    today: DateTime<Utc>,
    source: Source,
) -> Result<RateDay, QueryError> {
    let date = wanted_day(source, at, today);
    let hit = cached_on_or_before(client, source, &date).await?;
    if let Some(hit) = &hit
        && gap_days(&hit.date, &date) <= MAX_GAP_DAYS
    {
        return Ok(hit.clone());
    }
    let mut candidates: Vec<RateDay> = Vec::new();
    candidates.extend(hit);
    candidates.extend(cached_after(client, source, &date).await?);
    candidates.push(source.bundled());
    // A stable sort, like `Array.prototype.sort`: on a tie the earlier candidate wins.
    candidates.sort_by_key(|day| gap_days(&day.date, &date).abs());
    Ok(candidates.remove(0))
}

/// `usdValue(db, price, at, null)`: the USD value of a price at `at` (the purchase date), rounded
/// to 4 decimals. USD passes through unrounded and 0 is 0; ECB rates first, the `usd` source for
/// currencies the ECB does not publish; `None` for a code neither knows.
pub async fn usd_value(
    client: &Client,
    amount: f64,
    currency: &str,
    at: DateTime<Utc>,
    today: DateTime<Utc>,
) -> Result<Option<f64>, QueryError> {
    let currency = currency.to_uppercase();
    if currency == "USD" {
        return Ok(Some(amount));
    }
    if amount == 0.0 {
        return Ok(Some(0.0));
    }
    let round = |value: f64| fr_core::js::js_round(value * 10_000.0) / 10_000.0;
    let ecb = rates_on(client, at, today, Source::Ecb).await?;
    if let (Some(rate), Some(usd)) = (ecb.rates.get(&currency), ecb.rates.get("USD"))
        && *rate != 0.0
        && *usd != 0.0
    {
        return Ok(Some(round(amount / rate * usd)));
    }
    let usd = rates_on(client, at, today, Source::Usd).await?;
    if let Some(rate) = usd.rates.get(&currency).filter(|rate| **rate != 0.0) {
        return Ok(Some(round(amount / rate)));
    }
    Ok(None)
}

/// `parseEcbCsv`: the ECB data API's `csvdata` (detail=dataonly) as rates per day (units per EUR,
/// `EUR` 1), in the order the days first appear; days without a USD rate are dropped.
pub fn parse_ecb_csv(csv: &str) -> Vec<RateDay> {
    let mut lines = csv.trim().lines().map(|line| line.trim_end_matches('\r'));
    let head: Vec<&str> = lines.next().unwrap_or_default().split(',').collect();
    let index = |name: &str| head.iter().position(|column| *column == name);
    let (Some(currency_at), Some(time_at), Some(value_at)) =
        (index("CURRENCY"), index("TIME_PERIOD"), index("OBS_VALUE"))
    else {
        return Vec::new();
    };
    let mut days: Vec<RateDay> = Vec::new();
    for line in lines {
        let fields: Vec<&str> = line.split(',').collect();
        let currency = fields.get(currency_at).copied().unwrap_or_default();
        let date = fields.get(time_at).copied().unwrap_or_default();
        let value = fields
            .get(value_at)
            .and_then(|value| fr_core::js::parse_js_number(value));
        let Some(value) = value.filter(|value| *value > 0.0) else {
            continue;
        };
        if currency.is_empty() || !is_iso_day(date) {
            continue;
        }
        match days.iter_mut().find(|day| day.date == date) {
            Some(day) => {
                day.rates.insert(currency.to_owned(), value);
            }
            None => days.push(RateDay {
                date: date.to_owned(),
                rates: HashMap::from([("EUR".to_owned(), 1.0), (currency.to_owned(), value)]),
            }),
        }
    }
    days.retain(|day| day.rates.get("USD").is_some_and(|rate| *rate != 0.0));
    days
}

/// `parseUsdJson`: a currency API `currencies/usd.json` file as ISO codes per 1 USD (`USD` 1).
pub fn parse_usd_json(body: &Value) -> Option<RateDay> {
    let date = body.get("date")?.as_str()?;
    if !is_iso_day(date) {
        return None;
    }
    let Value::Object(usd) = body.get("usd")? else {
        return None;
    };
    let mut rates = HashMap::from([("USD".to_owned(), 1.0)]);
    for (code, value) in usd {
        if code.len() == 3
            && code.bytes().all(|byte| byte.is_ascii_lowercase())
            && let Some(value) = value.as_f64().filter(|value| *value > 0.0)
        {
            rates.insert(code.to_uppercase(), value);
        }
    }
    (rates.len() > 1).then(|| RateDay {
        date: date.to_owned(),
        rates,
    })
}

/// `/^\d{4}-\d{2}-\d{2}$/`.
fn is_iso_day(date: &str) -> bool {
    let bytes = date.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(date: &str, rates: &[(&str, f64)]) -> RateDay {
        RateDay {
            date: date.to_owned(),
            rates: rates
                .iter()
                .map(|(code, value)| ((*code).to_owned(), *value))
                .collect(),
        }
    }

    #[test]
    fn bundled_rates_convert_like_the_typescript() {
        let fx = Fx::default();
        assert_eq!(fx.to_usd(10.0, "USD", 0), Some(10.0));
        // ECB: units per EUR; EUR per USD is EUR/USD.
        let usd = 10.0 / (1.0 / 1.1355);
        assert!((fx.to_usd(10.0, "EUR", 0).unwrap() - usd).abs() < 1e-9);
        // A currency the ECB does not publish uses the usd source.
        let aed = 10.0 / 3.6725;
        assert!((fx.to_usd(10.0, "AED", 0).unwrap() - aed).abs() < 1e-9);
        assert_eq!(fx.per_usd("ZZZ", 0), None);
        assert_eq!(fx.to_usd(3.0, "zzz", 0), None);
    }

    #[test]
    fn cached_rows_win_over_the_bundled_table_and_the_nearest_day_is_used() {
        let fx = Fx::from_rows(vec![
            (
                "ecb".to_owned(),
                "2026-08-01".to_owned(),
                HashMap::from([("EUR".to_owned(), 1.0), ("USD".to_owned(), 1.25)]),
            ),
            (
                "ecb".to_owned(),
                "2026-08-03".to_owned(),
                HashMap::from([("EUR".to_owned(), 1.0), ("USD".to_owned(), 1.1)]),
            ),
        ]);
        // Before the first row: the first cached day (the TypeScript's `t[best >= 0 ? best : 0]`).
        assert_eq!(fx.per_usd("EUR", 0), Some(1.0 / 1.25));
        // A weekend uses the last day before it.
        let at = DateTime::parse_from_rfc3339("2026-08-02T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        assert_eq!(fx.per_usd("EUR", at), Some(1.0 / 1.25));
        let at = DateTime::parse_from_rfc3339("2026-08-04T12:00:00Z")
            .unwrap()
            .timestamp_millis();
        assert!((fx.per_usd("EUR", at).unwrap() - 1.0 / 1.1).abs() < 1e-12);
    }

    #[test]
    fn a_missing_source_uses_the_bundled_table_even_when_the_other_has_rows() {
        let fx = Fx::from_rows(vec![(
            "ecb".to_owned(),
            "2026-08-01".to_owned(),
            HashMap::from([("EUR".to_owned(), 1.0), ("USD".to_owned(), 2.0)]),
        )]);
        assert_eq!(fx.per_usd("EUR", 0), Some(0.5));
        // The usd source is still the bundled table.
        assert_eq!(fx.per_usd("AED", 0), Some(3.6725));
        assert_eq!(day("x", &[("A", 1.0)]).date, "x");
    }
}
