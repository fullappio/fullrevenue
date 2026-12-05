//! Fixtures shared by the chart tests, mirroring `packages/core/test/charts.test.ts`.

#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use fr_charts::{
    ChartInput, ChartRequest, ChartTx, RunOptions, SeriesOutput, chart_def, iso_ms, run_chart,
};
use serde_json::{Value, json};

pub const DAY: i64 = 86_400_000;

pub fn t(s: &str) -> i64 {
    let full = if s.len() == 10 {
        format!("{s}T00:00:00Z")
    } else {
        s.to_owned()
    };
    fr_core::dates::parse_iso(&full)
        .unwrap_or_else(|| panic!("bad date {s}"))
        .timestamp_millis()
}

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn next_id() -> usize {
    NEXT.fetch_add(1, Ordering::SeqCst)
}

/// `tx(...)` from the TypeScript tests: an App Store row of the given kind, with overrides merged in.
pub fn tx(
    customer: &str,
    product: &str,
    kind: &str,
    at: &str,
    expires: Option<&str>,
    usd: f64,
    extra: Value,
) -> ChartTx {
    let mut v = json!({
        "id": format!("t{}", next_id()),
        "customerId": customer,
        "appId": "ios",
        "store": "app_store",
        "storeTransactionId": format!("{customer}-{at}"),
        "productId": product,
        "kind": kind,
        "at": t(at),
        "expiresAt": expires.map(t),
        "usd": usd,
        "country": "US",
    });
    if let (Some(target), Some(src)) = (v.as_object_mut(), extra.as_object()) {
        for (k, value) in src {
            target.insert(k.clone(), value.clone());
        }
    }
    serde_json::from_value(v).expect("a valid ChartTx fixture")
}

/// `monthly(...)`: monthly periods from `from`, the first a purchase and the rest renewals.
pub fn monthly(
    customer: &str,
    from: &str,
    periods: usize,
    usd: f64,
    product: &str,
) -> Vec<ChartTx> {
    let mut out = Vec::new();
    let mut d = t(from);
    for i in 0..periods {
        let e = fr_charts::add_months(d, 1);
        out.push(tx(
            customer,
            product,
            if i == 0 { "purchase" } else { "renewal" },
            &iso_ms(d),
            Some(&iso_ms(e)),
            usd,
            json!({}),
        ));
        d = e;
    }
    out
}

/// The hand-built ledger of `charts.test.ts`.
pub fn ledger() -> Vec<ChartTx> {
    let mut e = Vec::new();
    for i in 0..5 {
        e.push(tx(
            "E",
            "weekly",
            if i > 0 { "renewal" } else { "purchase" },
            &iso_ms(t("2026-06-01") + i * 7 * DAY),
            Some(&iso_ms(t("2026-06-01") + (i + 1) * 7 * DAY)),
            5.0,
            json!({ "country": "DE" }),
        ));
    }
    let mut out = monthly("A", "2026-01-01", 6, 10.0, "monthly");
    out.push(tx(
        "B",
        "monthly",
        "trial",
        "2026-03-01",
        Some("2026-03-08"),
        0.0,
        json!({}),
    ));
    out.push(tx(
        "B",
        "monthly",
        "renewal",
        "2026-03-08",
        Some("2026-04-08"),
        10.0,
        json!({}),
    ));
    out.push(tx(
        "B",
        "monthly",
        "renewal",
        "2026-04-08",
        Some("2026-05-08"),
        10.0,
        json!({}),
    ));
    out.push(tx(
        "C",
        "monthly",
        "trial",
        "2026-04-01",
        Some("2026-04-08"),
        0.0,
        json!({}),
    ));
    out.push(tx(
        "D",
        "annual",
        "purchase",
        "2026-02-15",
        Some("2027-02-15"),
        120.0,
        json!({ "storeTransactionId": "D1" }),
    ));
    out.push(tx(
        "D",
        "annual",
        "refund",
        "2026-02-20",
        None,
        -120.0,
        json!({ "storeTransactionId": "D1" }),
    ));
    out.extend(e);
    out.extend(monthly("F", "2026-01-10", 2, 10.0, "monthly"));
    out.extend(monthly("F", "2026-04-20", 1, 10.0, "monthly"));
    out.push(tx(
        "G",
        "monthly",
        "purchase",
        "2026-03-01",
        Some("2026-04-01"),
        10.0,
        json!({}),
    ));
    out.push(tx(
        "G",
        "annual",
        "purchase",
        "2026-03-15",
        Some("2027-03-15"),
        240.0,
        json!({}),
    ));
    out.push(tx(
        "H",
        "coins",
        "one_time",
        "2026-05-05",
        None,
        30.0,
        json!({}),
    ));
    out
}

pub const NOW: i64 = 1_782_820_800_000; // 2026-06-30T12:00:00Z

pub fn now() -> i64 {
    t("2026-06-30T12:00:00Z")
}

fn merge(mut base: Value, extra: Value) -> Value {
    if let (Some(target), Some(src)) = (base.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            target.insert(k.clone(), v.clone());
        }
    }
    base
}

/// The input of `charts.test.ts`: customers from their first transaction and the four products.
pub fn input(txs: Vec<ChartTx>, extra: Value) -> ChartInput {
    let mut first: HashMap<String, i64> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for tx in &txs {
        match first.get(&tx.customer_id) {
            Some(&at) => {
                if tx.at < at {
                    first.insert(tx.customer_id.clone(), tx.at);
                }
            }
            None => {
                order.push(tx.customer_id.clone());
                first.insert(tx.customer_id.clone(), tx.at);
            }
        }
    }
    let customers: Vec<Value> = order
        .iter()
        .map(|id| {
            json!({
                "id": id,
                "firstSeen": first[id],
                "country": if id == "E" { "DE" } else { "US" },
                "platform": "iOS",
                "appVersion": "1.0",
            })
        })
        .collect();
    let base = json!({
        "now": now(),
        "txs": txs,
        "customers": customers,
        "products": [
            { "appId": "ios", "storeIdentifier": "monthly", "type": "subscription", "duration": "P1M" },
            { "appId": "ios", "storeIdentifier": "annual", "type": "subscription", "duration": "P1Y" },
            { "appId": "ios", "storeIdentifier": "weekly", "type": "subscription", "duration": "P1W" },
            { "appId": "ios", "storeIdentifier": "coins", "type": "consumable", "duration": null },
        ],
        "subStates": [],
        "lifecycle": [],
        "sdkEvents": [],
        "refundEvents": [],
        "activity": [],
    });
    serde_json::from_value(merge(base, extra)).expect("a valid ChartInput fixture")
}

pub fn input_default() -> ChartInput {
    input(ledger(), json!({}))
}

pub fn req() -> ChartRequest {
    ChartRequest {
        resolution: fr_charts::Resolution::Month,
        range_start: t("2026-01-01"),
        range_end: t("2026-07-01"),
        expand: false,
        selectors: HashMap::new(),
        week_start: None,
    }
}

pub fn with(resolution: fr_charts::Resolution, range_start: &str, range_end: &str) -> ChartRequest {
    ChartRequest {
        resolution,
        range_start: t(range_start),
        range_end: t(range_end),
        ..req()
    }
}

pub fn series_with(name: &str, inp: ChartInput, r: ChartRequest) -> SeriesOutput {
    let out = run_chart(
        chart_def(name).expect("a chart"),
        inp,
        &r,
        &RunOptions::default(),
    )
    .output;
    out.series()
        .unwrap_or_else(|| panic!("{name} is not a series"))
        .clone()
}

pub fn series(name: &str) -> SeriesOutput {
    series_with(name, input_default(), req())
}

pub fn col(o: &SeriesOutput, i: usize) -> Vec<Option<f64>> {
    o.points.iter().map(|p| p.values[i]).collect()
}

pub fn at(o: &SeriesOutput, month: &str, i: usize) -> Option<f64> {
    o.points
        .iter()
        .find(|p| p.start == t(month))
        .expect("a period")
        .values[i]
}

pub fn nums(o: &SeriesOutput, i: usize) -> Vec<f64> {
    o.points.iter().map(|p| p.values[i].unwrap()).collect()
}

pub fn integers(o: &SeriesOutput, i: usize) -> Vec<i64> {
    nums(o, i).into_iter().map(|v| v as i64).collect()
}

/// Values rounded to two decimals, for comparisons the TypeScript tests write with `Math.round`.
pub fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}
