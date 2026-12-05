//! Chart periods, ported from `packages/core/src/charts/time.ts`.
//!
//! Everything is UTC: days start at 00:00, weeks on Monday unless the viewer chose another first
//! day (`week_start`, 0 = Sunday … 6 = Saturday; the dashboard's Account settings → Date and
//! region), months, quarters and years on their first day. A bucket is the half-open interval
//! `[start, end)` in epoch milliseconds.

use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const HOUR: i64 = 3_600_000;
pub const DAY: i64 = 86_400_000;

/// `Resolution`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Resolution {
    Day,
    Week,
    Month,
    Quarter,
    Year,
}

impl Resolution {
    /// The order of `RESOLUTIONS`.
    pub const ALL: &'static [Resolution] = &[
        Resolution::Day,
        Resolution::Week,
        Resolution::Month,
        Resolution::Quarter,
        Resolution::Year,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Resolution::Day => "day",
            Resolution::Week => "week",
            Resolution::Month => "month",
            Resolution::Quarter => "quarter",
            Resolution::Year => "year",
        }
    }
}

impl std::fmt::Display for Resolution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Resolution {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Resolution {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

impl std::str::FromStr for Resolution {
    type Err = UnknownResolution;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "day" => Ok(Resolution::Day),
            "week" => Ok(Resolution::Week),
            "month" => Ok(Resolution::Month),
            "quarter" => Ok(Resolution::Quarter),
            "year" => Ok(Resolution::Year),
            _ => Err(UnknownResolution(s.to_owned())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownResolution(pub String);

impl std::fmt::Display for UnknownResolution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown resolution: {}", self.0)
    }
}

impl std::error::Error for UnknownResolution {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Bucket {
    pub start: i64,
    pub end: i64,
}

impl Bucket {
    pub const fn new(start: i64, end: i64) -> Self {
        Self { start, end }
    }
}

/// `DAY` in epoch milliseconds.
pub const fn day_start(t: i64) -> i64 {
    // `Math.floor(t / DAY) * DAY` for the integer epoch milliseconds the engine receives.
    t.div_euclid(DAY) * DAY
}

/// Monday, the first day of a week unless the viewer picked another.
pub const DEFAULT_WEEK_START: i64 = 1;

fn dt(t: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_millis(t)
}

/// `Date.UTC(y, m, 0).getUTCDate()` for the month `m` (0-based) after `year`, i.e. the last day of
/// that month.
fn last_day_of_month(year: i32, month: u32) -> u32 {
    let (y, m) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(y, m, 1)
        .and_then(|d| d.pred_opt())
        .map(|d| d.day())
        .unwrap_or(28)
}

/// Adds calendar months; the day of month is clamped (Jan 31 + 1 month = Feb 28 or 29), the time of
/// day kept. `addMonths` in `time.ts`.
pub fn add_months(t: i64, n: i64) -> i64 {
    let Some(d) = dt(t) else {
        // An invalid `Date` stays invalid; the engine never builds one from valid input.
        return t;
    };
    let year = i64::from(d.year());
    let month0 = i64::from(d.month0()) + n;
    let year = year + month0.div_euclid(12);
    let month = (month0.rem_euclid(12) + 1) as u32;
    let day = d.day().min(last_day_of_month(year as i32, month));
    let Some(date) = NaiveDate::from_ymd_opt(year as i32, month, day) else {
        return t;
    };
    let time = d.time();
    Utc.from_utc_datetime(&date.and_time(time))
        .timestamp_millis()
}

/// The start of the period that contains `t`. Weeks start on `week_start` (0 = Sunday …
/// 6 = Saturday).
pub fn floor_to(t: i64, res: Resolution, week_start: i64) -> i64 {
    let Some(d) = dt(t) else {
        return t;
    };
    match res {
        Resolution::Day => day_start(t),
        Resolution::Week => {
            let dow = i64::from(d.weekday().num_days_from_sunday());
            day_start(t) - ((dow - week_start + 7).rem_euclid(7)) * DAY
        }
        Resolution::Month => {
            let Some(date) = NaiveDate::from_ymd_opt(d.year(), d.month(), 1) else {
                return t;
            };
            Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
                .timestamp_millis()
        }
        Resolution::Quarter => {
            let month = d.month0() - (d.month0() % 3);
            let Some(date) = NaiveDate::from_ymd_opt(d.year(), month + 1, 1) else {
                return t;
            };
            Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
                .timestamp_millis()
        }
        Resolution::Year => {
            let Some(date) = NaiveDate::from_ymd_opt(d.year(), 1, 1) else {
                return t;
            };
            Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
                .timestamp_millis()
        }
    }
}

/// The start of the period `n` periods after the one starting at `start` (which must be a period
/// start).
pub fn add_periods(start: i64, res: Resolution, n: i64) -> i64 {
    match res {
        Resolution::Day => start + n * DAY,
        Resolution::Week => start + n * 7 * DAY,
        Resolution::Month => add_months(start, n),
        Resolution::Quarter => add_months(start, 3 * n),
        Resolution::Year => add_months(start, 12 * n),
    }
}

/// Every period that overlaps `[from, to)`.
///
/// `max` is `usize::MAX` for JavaScript's `Infinity`; the TypeScript loop pushes a bucket and only
/// then breaks, so the result can hold one bucket past `max`.
pub fn buckets(from: i64, to: i64, res: Resolution, max: usize, week_start: i64) -> Vec<Bucket> {
    let mut out = Vec::new();
    let mut s = floor_to(from, res, week_start);
    while s < to {
        out.push(Bucket::new(s, add_periods(s, res, 1)));
        if out.len() > max {
            break;
        }
        s = add_periods(s, res, 1);
    }
    out
}

/// `buckets(from, to, res, Infinity, DEFAULT_WEEK_START)`.
pub fn buckets_default(from: i64, to: i64, res: Resolution) -> Vec<Bucket> {
    buckets(from, to, res, usize::MAX, DEFAULT_WEEK_START)
}

/// The `P…Y…M…W…D` parts of an ISO 8601 duration, or `None` when the string is not that shape.
/// Mirrors `/^P(?:(\d+)Y)?(?:(\d+)M)?(?:(\d+)W)?(?:(\d+)D)?$/`.
pub(crate) fn iso_duration_parts(iso: &str) -> Option<[f64; 4]> {
    let rest = iso.strip_prefix('P')?;
    let bytes = rest.as_bytes();
    let mut out = [0.0_f64; 4];
    let mut next_unit = 0_usize;
    let mut pos = 0_usize;
    while pos < bytes.len() {
        let start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos == start || pos >= bytes.len() {
            return None;
        }
        let value: f64 = rest[start..pos].parse().ok()?;
        let unit = match bytes[pos] {
            b'Y' => 0,
            b'M' => 1,
            b'W' => 2,
            b'D' => 3,
            _ => return None,
        };
        if unit < next_unit {
            return None;
        }
        out[unit] = value;
        next_unit = unit + 1;
        pos += 1;
    }
    Some(out)
}

/// Normalises a price to one month, the way RevenueCat's MRR does: 1 day ×30, 3 days ×10, 1 week ×4,
/// 2 weeks ×2, 4 weeks ×1, 1 month ×1, 2 months ×½, 3 months ×⅓, 6 months ×⅙, 1 year ×1/12. In
/// general ×30/days, ×4/weeks, ×1/months. `None` for a missing or unparseable ISO 8601 duration.
pub fn mrr_factor(iso: Option<&str>) -> Option<f64> {
    let iso = iso?;
    let [y, mo, w, d] = iso_duration_parts(iso)?;
    // Express the duration in the unit RevenueCat's table would: months if it has any, else weeks,
    // else days.
    if y != 0.0 || mo != 0.0 {
        let months = y * 12.0 + mo + w * 7.0 / 30.0 + d / 30.0;
        return (months > 0.0).then(|| 1.0 / months);
    }
    if w != 0.0 {
        let weeks = w + d / 7.0;
        return Some(4.0 / weeks);
    }
    (d > 0.0).then(|| 30.0 / d)
}

/// `new Date(t).toISOString().slice(0, 10)`.
pub fn iso_day(t: i64) -> String {
    dt(t)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// `new Date(t).toISOString()` (three fractional digits, `Z`).
pub fn iso_ms(t: i64) -> String {
    dt(t).map(fr_core::dates::format_iso_ms).unwrap_or_default()
}
