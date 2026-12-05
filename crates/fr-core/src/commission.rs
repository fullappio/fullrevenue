//! Store commission per transaction, estimated the way RevenueCat's dashboard does
//! (`commission.ts`).
//!
//! - App Store / Mac App Store: 30%; 15% inside a Small Business Program membership.
//! - Google Play: subscriptions 15%; one-time purchases 15% on the first $1M of the app's sales in a
//!   calendar year, then 30% — or 25% under the 2026 fees for a customer who first installed on or
//!   after the region's start date.
//! - Amazon: 30%; 20% inside the Small Business Accelerator.
//! - Galaxy 30%, Roku 20%, Paddle 5% (estimates), everything else 0.
//!
//! Program dates are compared with the transaction's purchase time. All times are Unix epoch
//! milliseconds, like `Date.getTime()`.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate};
use serde_json::Value;

/// A program membership: entry at `start`, exit at `end` (exclusive; `None` while still enrolled).
/// Epoch milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramPeriod {
    pub start: i64,
    pub end: Option<i64>,
}

/// Per-app program periods (App Store Small Business, Amazon Small Business Accelerator).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommissionSettings {
    pub programs: BTreeMap<String, Vec<ProgramPeriod>>,
}

/// One transaction from the ledger, as `commissionRates` receives it.
#[derive(Debug, Clone, PartialEq)]
pub struct CommissionTx {
    pub id: String,
    pub store: String,
    pub app_id: Option<String>,
    pub at: i64,
    pub usd: f64,
    /// `purchase | renewal | trial | one_time | refund | refund_reversal`.
    pub kind: String,
    pub country: Option<String>,
    /// When the customer was first seen: the proxy for the install date.
    pub first_seen: Option<i64>,
}

/// The fields `commissionRate` reads; `CommissionTx` also carries `id` and `usd`, which the rate
/// of one transaction does not depend on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CommissionContext<'a> {
    pub store: &'a str,
    pub app_id: Option<&'a str>,
    pub at: i64,
    pub kind: &'a str,
    pub country: Option<&'a str>,
    pub first_seen: Option<i64>,
}

impl CommissionTx {
    /// The rate-relevant view of this transaction.
    pub fn context(&self) -> CommissionContext<'_> {
        CommissionContext {
            store: &self.store,
            app_id: self.app_id.as_deref(),
            at: self.at,
            kind: &self.kind,
            country: self.country.as_deref(),
            first_seen: self.first_seen,
        }
    }
}

/// Google Play's reduced tier: $1M of an app's sales in a calendar year.
pub const PLAY_REDUCED_TIER_USD: f64 = 1_000_000.0;

const EEA: [&str; 30] = [
    "AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR", "DE", "GR", "HU", "IE", "IT", "LV",
    "LT", "LU", "MT", "NL", "PL", "PT", "RO", "SK", "SI", "ES", "SE", "IS", "LI", "NO",
];

fn utc_ms(year: i32, month: u32, day: u32) -> i64 {
    NaiveDate::from_ymd_opt(year, month, day)
        .expect("valid UTC calendar date")
        .and_hms_opt(0, 0, 0)
        .expect("valid UTC time")
        .and_utc()
        .timestamp_millis()
}

/// When Google's 2026 fee structure takes effect for a customer's country.
pub fn play_new_fees_from(country: Option<&str>) -> i64 {
    let country = country.unwrap_or("").to_uppercase();
    if EEA.contains(&country.as_str()) || matches!(country.as_str(), "GB" | "UK" | "US") {
        return utc_ms(2026, 6, 30);
    }
    if matches!(country.as_str(), "AU" | "JP") {
        return utc_ms(2026, 9, 30);
    }
    if country == "KR" {
        return utc_ms(2026, 12, 31);
    }
    utc_ms(2027, 9, 30)
}

/// Whether `at` falls inside any program period (exit exclusive).
pub fn in_periods(at: i64, periods: Option<&[ProgramPeriod]>) -> bool {
    periods.is_some_and(|periods| {
        periods
            .iter()
            .any(|p| at >= p.start && (p.end.is_none() || Some(at) < p.end))
    })
}

fn is_one_time(kind: &str) -> bool {
    kind == "one_time"
}

/// What counts toward the $1M a year: money that came in.
fn counts_toward_tier(kind: &str) -> bool {
    matches!(kind, "purchase" | "renewal" | "one_time")
}

/// The rate for one transaction.
///
/// `play_year_to_date` is the app's Google Play sales in the transaction's calendar year before it
/// (only needed for one-time purchases; unknown counts as under $1M, the default assumption).
pub fn commission_rate(
    tx: &CommissionContext<'_>,
    settings: &CommissionSettings,
    play_year_to_date: f64,
) -> f64 {
    let periods = tx
        .app_id
        .and_then(|app_id| settings.programs.get(app_id))
        .map(Vec::as_slice);
    match tx.store {
        "app_store" | "mac_app_store" => {
            if in_periods(tx.at, periods) {
                0.15
            } else {
                0.3
            }
        }
        "amazon" => {
            if in_periods(tx.at, periods) {
                0.2
            } else {
                0.3
            }
        }
        "play_store" => {
            if !is_one_time(tx.kind) {
                return 0.15;
            }
            if play_year_to_date < PLAY_REDUCED_TIER_USD {
                return 0.15;
            }
            let from = play_new_fees_from(tx.country);
            if tx.at >= from && tx.first_seen.is_some_and(|first_seen| first_seen >= from) {
                0.25
            } else {
                0.3
            }
        }
        "galaxy" => 0.3,
        "roku" => 0.2,
        "paddle" => 0.05,
        _ => 0.0,
    }
}

/// The UTC calendar year key for the $1M tier; `NaN` mirrors `new Date(at).getUTCFullYear()` on an
/// invalid time.
fn year_key(at: i64) -> String {
    DateTime::from_timestamp_millis(at)
        .map(|date| date.format("%Y").to_string())
        .unwrap_or_else(|| "NaN".to_owned())
}

/// Rates for a set of transactions (one environment of one project), keyed by transaction id.
///
/// Google Play one-time purchases see the app's sales earlier in the same calendar year; everything
/// in `txs` counts, so pass every Google Play transaction of the environment, not only the ones being
/// reported.
pub fn commission_rates(
    txs: &[CommissionTx],
    settings: &CommissionSettings,
) -> BTreeMap<String, f64> {
    commission_rates_with(txs, settings, None)
}

/// `playTierKey`: an app's calendar year (UTC), the $1M tier's scope.
pub fn play_tier_key(app_id: Option<&str>, at: i64) -> String {
    format!("{}|{}", app_id.unwrap_or(""), year_key(at))
}

/// `PlayTierCrossings` (revenuedot/revenuedot#146): per app and calendar year
/// ([`play_tier_key`]), the Google Play transaction (time, id) whose sales take the year to $1M, in
/// the order [`commission_rates`] reads them. Every Google Play transaction after it is above the
/// tier, so a subset of an environment's transactions (rollups built in customer batches) gets the
/// rates the whole set gives them.
pub type PlayTierCrossings = BTreeMap<String, (i64, String)>;

/// `playTierCrossings`: the crossings of a whole environment's transactions (the server computes the
/// same in SQL for a batched build).
pub fn play_tier_crossings(txs: &[CommissionTx]) -> PlayTierCrossings {
    let mut out = PlayTierCrossings::new();
    let mut play: Vec<&CommissionTx> = txs.iter().filter(|t| t.store == "play_store").collect();
    play.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    let mut year_to_date: BTreeMap<String, f64> = BTreeMap::new();
    for tx in play {
        let key = play_tier_key(tx.app_id.as_deref(), tx.at);
        if out.contains_key(&key)
            || !counts_toward_tier(&tx.kind)
            || tx.usd.is_nan()
            || tx.usd <= 0.0
        {
            continue;
        }
        let sum = year_to_date.get(&key).copied().unwrap_or(0.0) + tx.usd;
        year_to_date.insert(key.clone(), sum);
        if sum >= PLAY_REDUCED_TIER_USD {
            out.insert(key, (tx.at, tx.id.clone()));
        }
    }
    out
}

/// [`commission_rates`] with the tier crossings of the whole environment ([`play_tier_crossings`]),
/// when `txs` is only part of it: a transaction after its year's crossing is above the tier.
pub fn commission_rates_with(
    txs: &[CommissionTx],
    settings: &CommissionSettings,
    crossings: Option<&PlayTierCrossings>,
) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    let mut play: Vec<&CommissionTx> = txs.iter().filter(|t| t.store == "play_store").collect();
    play.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.id.cmp(&b.id)));
    let mut year_to_date: BTreeMap<String, f64> = BTreeMap::new();
    for tx in play {
        let key = play_tier_key(tx.app_id.as_deref(), tx.at);
        if let Some(crossings) = crossings {
            let above = crossings
                .get(&key)
                .is_some_and(|(at, id)| tx.at > *at || (tx.at == *at && tx.id > *id));
            let before = if above { PLAY_REDUCED_TIER_USD } else { 0.0 };
            out.insert(
                tx.id.clone(),
                commission_rate(&tx.context(), settings, before),
            );
            continue;
        }
        let before = year_to_date.get(&key).copied().unwrap_or(0.0);
        out.insert(
            tx.id.clone(),
            commission_rate(&tx.context(), settings, before),
        );
        if counts_toward_tier(&tx.kind) && tx.usd > 0.0 {
            year_to_date.insert(key, before + tx.usd);
        }
    }
    for tx in txs {
        if !out.contains_key(&tx.id) {
            out.insert(tx.id.clone(), commission_rate(&tx.context(), settings, 0.0));
        }
    }
    out
}

/// Program periods from app settings (`YYYY-MM-DD` entry and exit dates; the exit is exclusive at the
/// start of that day). Entries without a valid `entry_date` are skipped, like `periodsFrom`.
pub fn periods_from(raw: &Value) -> Vec<ProgramPeriod> {
    let list: Vec<&Value> = match raw {
        Value::Array(items) => items.iter().collect(),
        Value::Object(_) => vec![raw],
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for entry in list {
        let Value::Object(entry) = entry else {
            continue;
        };
        let Some(Value::String(entry_date)) = entry.get("entry_date") else {
            continue;
        };
        let Some(start) = parse_period_date(entry_date) else {
            continue;
        };
        let end = match entry.get("exit_date") {
            Some(Value::String(exit_date)) if !exit_date.is_empty() => parse_period_date(exit_date),
            _ => None,
        };
        out.push(ProgramPeriod { start, end });
    }
    out
}

/// `Date.parse(`${date}T00:00:00Z`)`: the settings dates are plain days, UTC midnight.
fn parse_period_date(date: &str) -> Option<i64> {
    crate::dates::parse_iso(&format!("{date}T00:00:00Z")).map(|date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn t(value: &str) -> i64 {
        crate::dates::parse_iso(&format!("{value}T12:00:00Z"))
            .unwrap()
            .timestamp_millis()
    }

    fn date_ms(year: i32, month: u32, day: u32) -> i64 {
        utc_ms(year, month, day)
    }

    fn programs() -> CommissionSettings {
        let mut settings = CommissionSettings::default();
        settings.programs.insert(
            "app1".into(),
            periods_from(&json!([
                { "entry_date": "2025-01-01", "exit_date": "2025-07-01" },
                { "entry_date": "2026-01-01", "exit_date": null }
            ])),
        );
        settings
    }

    fn rate(store: &str, app_id: Option<&str>, at: &str, kind: &str) -> f64 {
        commission_rate(
            &CommissionContext {
                store,
                app_id,
                at: t(at),
                kind,
                country: None,
                first_seen: None,
            },
            &programs(),
            0.0,
        )
    }

    #[test]
    fn app_store_program_periods_are_entry_inclusive_exit_exclusive() {
        assert_eq!(
            rate("app_store", Some("app1"), "2024-12-31", "renewal"),
            0.3
        );
        assert_eq!(
            rate("app_store", Some("app1"), "2025-01-01", "renewal"),
            0.15
        );
        assert_eq!(
            rate("app_store", Some("app1"), "2025-06-30", "renewal"),
            0.15
        );
        assert_eq!(
            rate("app_store", Some("app1"), "2025-07-01", "renewal"),
            0.3
        );
        assert_eq!(
            rate("app_store", Some("app1"), "2026-03-01", "renewal"),
            0.15
        );
        assert_eq!(
            rate("mac_app_store", Some("app1"), "2026-03-01", "purchase"),
            0.15
        );
        assert_eq!(
            rate("app_store", Some("other"), "2026-03-01", "purchase"),
            0.3
        );
    }

    #[test]
    fn amazon_program_periods() {
        assert_eq!(rate("amazon", Some("app1"), "2026-02-01", "purchase"), 0.2);
        assert_eq!(rate("amazon", Some("app1"), "2025-09-01", "purchase"), 0.3);
    }

    #[test]
    fn google_play_subscriptions_and_one_time_tiers() {
        let sub = |ytd: f64| {
            commission_rate(
                &CommissionContext {
                    store: "play_store",
                    app_id: Some("a"),
                    at: t("2026-08-01"),
                    kind: "renewal",
                    country: None,
                    first_seen: None,
                },
                &CommissionSettings::default(),
                ytd,
            )
        };
        assert_eq!(sub(0.0), 0.15);
        assert_eq!(sub(5_000_000.0), 0.15);

        let one = |ytd: f64, country: &str, first_seen: i64, at: &str| {
            commission_rate(
                &CommissionContext {
                    store: "play_store",
                    app_id: Some("a"),
                    at: t(at),
                    kind: "one_time",
                    country: Some(country),
                    first_seen: Some(first_seen),
                },
                &CommissionSettings::default(),
                ytd,
            )
        };
        assert_eq!(one(999_999.0, "US", t("2026-01-01"), "2026-08-01"), 0.15);
        assert_eq!(one(1_000_000.0, "US", t("2026-01-01"), "2026-08-01"), 0.3);
        assert_eq!(one(1_000_000.0, "US", t("2026-07-15"), "2026-08-01"), 0.25);
        assert_eq!(one(1_000_000.0, "BR", t("2026-07-15"), "2026-08-01"), 0.3);
        assert_eq!(play_new_fees_from(Some("de")), date_ms(2026, 6, 30));
        assert_eq!(play_new_fees_from(Some("JP")), date_ms(2026, 9, 30));
        assert_eq!(play_new_fees_from(Some("KR")), date_ms(2026, 12, 31));
        assert_eq!(play_new_fees_from(None), date_ms(2027, 9, 30));
    }

    #[test]
    fn commission_rates_count_each_apps_play_sales_per_calendar_year_in_purchase_order() {
        let txs = vec![
            CommissionTx {
                id: "p1".into(),
                store: "play_store".into(),
                app_id: Some("a".into()),
                at: t("2026-02-01"),
                usd: 600_000.0,
                kind: "one_time".into(),
                country: Some("BR".into()),
                first_seen: None,
            },
            CommissionTx {
                id: "p2".into(),
                store: "play_store".into(),
                app_id: Some("a".into()),
                at: t("2026-03-01"),
                usd: 500_000.0,
                kind: "one_time".into(),
                country: Some("BR".into()),
                first_seen: None,
            },
            CommissionTx {
                id: "p3".into(),
                store: "play_store".into(),
                app_id: Some("a".into()),
                at: t("2026-04-01"),
                usd: 10.0,
                kind: "one_time".into(),
                country: Some("BR".into()),
                first_seen: None,
            },
            CommissionTx {
                id: "s1".into(),
                store: "play_store".into(),
                app_id: Some("a".into()),
                at: t("2026-05-01"),
                usd: 10.0,
                kind: "renewal".into(),
                country: None,
                first_seen: None,
            },
            CommissionTx {
                id: "r1".into(),
                store: "play_store".into(),
                app_id: Some("a".into()),
                at: t("2026-05-02"),
                usd: -600_000.0,
                kind: "refund".into(),
                country: None,
                first_seen: None,
            },
            CommissionTx {
                id: "p4".into(),
                store: "play_store".into(),
                app_id: Some("a".into()),
                at: t("2027-01-02"),
                usd: 10.0,
                kind: "one_time".into(),
                country: Some("BR".into()),
                first_seen: None,
            },
            CommissionTx {
                id: "b1".into(),
                store: "play_store".into(),
                app_id: Some("b".into()),
                at: t("2026-04-01"),
                usd: 10.0,
                kind: "one_time".into(),
                country: Some("BR".into()),
                first_seen: None,
            },
            CommissionTx {
                id: "i1".into(),
                store: "app_store".into(),
                app_id: Some("app1".into()),
                at: t("2026-04-01"),
                usd: 10.0,
                kind: "purchase".into(),
                country: None,
                first_seen: None,
            },
            CommissionTx {
                id: "x1".into(),
                store: "stripe".into(),
                app_id: None,
                at: t("2026-04-01"),
                usd: 10.0,
                kind: "purchase".into(),
                country: None,
                first_seen: None,
            },
        ];
        let rates = commission_rates(&txs, &programs());
        let expected = [
            ("p1", 0.15),
            ("p2", 0.15),
            ("p3", 0.3),
            ("s1", 0.15),
            ("r1", 0.15),
            ("p4", 0.15),
            ("b1", 0.15),
            ("i1", 0.15),
            ("x1", 0.0),
        ];
        for (id, rate) in expected {
            assert_eq!(rates.get(id), Some(&rate), "{id}");
        }
        assert_eq!(rates.len(), expected.len());

        // revenuedot/revenuedot#146: a subset of the transactions (one at a time here) gets the
        // rates of the whole set when it is given the set's tier crossings.
        let crossings = play_tier_crossings(&txs);
        assert_eq!(crossings.len(), 1, "{crossings:?}");
        for tx in &txs {
            let alone =
                commission_rates_with(std::slice::from_ref(tx), &programs(), Some(&crossings));
            assert_eq!(alone.get(&tx.id), rates.get(&tx.id), "{}", tx.id);
        }
    }

    #[test]
    fn other_stores_use_their_flat_rates() {
        assert_eq!(
            commission_rate(
                &CommissionContext {
                    store: "galaxy",
                    app_id: None,
                    at: 0,
                    kind: "purchase",
                    country: None,
                    first_seen: None,
                },
                &CommissionSettings::default(),
                0.0
            ),
            0.3
        );
        assert_eq!(rate("roku", None, "2026-01-01", "purchase"), 0.2);
        assert_eq!(rate("paddle", None, "2026-01-01", "purchase"), 0.05);
        assert_eq!(rate("stripe", None, "2026-01-01", "purchase"), 0.0);
    }

    #[test]
    fn periods_from_reads_dates_and_skips_invalid_entries() {
        assert_eq!(
            periods_from(&json!([
                { "entry_date": "2025-01-01", "exit_date": "2025-02-01" },
                { "entry_date": "nope" },
                { "entry_date": "2026-01-01" }
            ])),
            vec![
                ProgramPeriod {
                    start: date_ms(2025, 1, 1),
                    end: Some(date_ms(2025, 2, 1)),
                },
                ProgramPeriod {
                    start: date_ms(2026, 1, 1),
                    end: None,
                },
            ]
        );
        assert_eq!(periods_from(&Value::Null), Vec::<ProgramPeriod>::new());
        assert_eq!(
            periods_from(&json!({ "entry_date": "2026-01-01", "exit_date": "bad" })),
            vec![ProgramPeriod {
                start: date_ms(2026, 1, 1),
                end: None,
            }]
        );
    }
}
