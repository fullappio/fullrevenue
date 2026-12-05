//! Port of `packages/core/test/chart-rollups.test.ts`: daily rollups must answer exactly as the
//! live computation does.

mod support;

use std::collections::BTreeMap;

use chrono::{Datelike, NaiveDate};
use fr_charts::catalog::charts;
use fr_charts::{
    ChartInput, ChartOutput, ChartRequest, ROLLUP_VERSION, Resolution, RollupDay, RunOptions,
    TxKind, add_rollup_days, chart_def, chart_from_rollup, compute_rollup_days, finish_rollup_days,
    first_data_day, is_empty_day, is_rollup_chart, rollup_charts_list, run_chart,
};
use serde_json::json;
use support::{DAY, t, tx};

/// The rollup test's clock: Sunday 2026-09-20, 15:30 UTC.
fn rnow() -> i64 {
    t("2026-09-20T15:30:00Z")
}

// ── The seeded ledger of the TypeScript test ───────────────────────────────────────────────────

struct Rng {
    seed: f64,
}

impl Rng {
    fn next(&mut self) -> f64 {
        self.seed = (self.seed * 1_103_515_245.0 + 12_345.0) % 2_147_483_648.0;
        self.seed / 2_147_483_648.0
    }
    fn int(&mut self, n: usize) -> usize {
        (self.next() * n as f64).floor() as usize
    }
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[self.int(xs.len())]
    }
    fn chance(&mut self, p: f64) -> bool {
        self.next() < p
    }
}

/// `new Date(t)` with `setUTCMonth(getUTCMonth() + m)`: JavaScript overflows the day of month
/// (Jan 31 + 1 month = Mar 3), unlike the chart engine's clamped `add_months`.
fn js_add_months(t: i64, m: i64) -> i64 {
    let dt = chrono::DateTime::from_timestamp_millis(t).expect("a date");
    let total = i64::from(dt.month0()) + m;
    let year = i64::from(dt.year()) + total.div_euclid(12);
    let month = (total.rem_euclid(12) + 1) as u32;
    let first = NaiveDate::from_ymd_opt(year as i32, month, 1).expect("a date");
    let date = first + chrono::Days::new(u64::from(dt.day() - 1));
    date.and_time(dt.time()).and_utc().timestamp_millis()
}

#[allow(clippy::too_many_arguments)]
fn seeded_tx(
    rng: &mut Rng,
    c: &str,
    product: &str,
    kind: &str,
    at: i64,
    exp: Option<i64>,
    usd: f64,
    store: &str,
) -> fr_charts::ChartTx {
    let country = rng.pick(&["US", "DE", "GB"]);
    let exp_s = exp.map(fr_charts::iso_ms);
    tx(
        c,
        product,
        kind,
        &fr_charts::iso_ms(at),
        exp_s.as_deref(),
        usd,
        json!({
            "store": store,
            "storeTransactionId": format!("{c}-{product}-{at}-{kind}"),
            "country": country,
        }),
    )
}

fn seeded(n: usize) -> ChartInput {
    let mut rng = Rng { seed: 7.0 };
    let mut txs: Vec<fr_charts::ChartTx> = Vec::new();
    let mut lifecycle: Vec<serde_json::Value> = Vec::new();
    let mut sub_states: Vec<serde_json::Value> = Vec::new();
    let mut sdk_events: Vec<serde_json::Value> = Vec::new();
    let mut customers: Vec<serde_json::Value> = Vec::new();
    for i in 0..n {
        let c = format!("c{i}");
        let start =
            t("2025-06-01") + rng.int(470) as i64 * DAY + (rng.next() * DAY as f64).floor() as i64;
        customers.push(json!({
            "id": c,
            "firstSeen": start - rng.int(3) as i64 * DAY,
            "country": "US", "platform": "iOS", "appVersion": "1.0",
        }));
        let store = rng.pick(&["app_store", "play_store", "stripe"]);
        let kind = rng.next();
        if kind < 0.12 {
            txs.push(seeded_tx(
                &mut rng, &c, "coins", "one_time", start, None, 4.99, store,
            ));
            continue;
        }
        let product = if kind < 0.6 {
            "monthly"
        } else if kind < 0.85 {
            "annual"
        } else {
            "weekly"
        };
        let len = |t: i64, k: i64| match product {
            "monthly" => js_add_months(t, k),
            "annual" => js_add_months(t, 12 * k),
            _ => t + 7 * k * DAY,
        };
        let price = match product {
            "monthly" => 9.99,
            "annual" => 59.99,
            _ => 2.99,
        };
        let mut at = start;
        if rng.chance(0.4) {
            txs.push(seeded_tx(
                &mut rng,
                &c,
                product,
                "trial",
                at,
                Some(at + 7 * DAY),
                0.0,
                store,
            ));
            at += 7 * DAY;
            if rng.chance(0.35) {
                continue;
            }
        }
        let periods = 1 + rng.int(14);
        for k in 0..periods {
            if at >= rnow() {
                break;
            }
            let end = len(at, 1);
            let row = seeded_tx(
                &mut rng,
                &c,
                product,
                if k == 0 { "purchase" } else { "renewal" },
                at,
                Some(end),
                price,
                store,
            );
            if rng.chance(0.04) {
                let mut refund = row.clone();
                refund.id = format!("r{}", refund.id);
                refund.kind = TxKind::Refund;
                refund.at = at + 2 * DAY;
                refund.expires_at = None;
                refund.usd = -price;
                txs.push(refund);
            }
            txs.push(row);
            if rng.chance(0.05) {
                lifecycle.push(json!({ "customerId": c, "store": store, "productId": product, "type": "BILLING_ISSUE", "at": end - DAY }));
            }
            at = end + if rng.chance(0.05) { 3 * DAY } else { 0 };
        }
        // Some upgrade from monthly to annual mid-period.
        if product == "monthly" && rng.chance(0.15) && at < rnow() {
            let upgrade_at = at - 10 * DAY;
            txs.push(seeded_tx(
                &mut rng,
                &c,
                "annual",
                "purchase",
                upgrade_at,
                Some(js_add_months(upgrade_at, 12)),
                59.99,
                store,
            ));
        }
        if rng.chance(0.5) {
            lifecycle.push(json!({ "customerId": c, "store": store, "productId": product, "type": "CANCELLATION", "at": at - 5 * DAY }));
        }
        sub_states.push(json!({
            "customerId": c, "store": store, "appId": "ios", "productId": product,
            "expiresAt": at, "autoRenew": rng.chance(0.6), "billingIssue": rng.chance(0.1),
            "graceUntil": null, "familyShared": false, "offering": null,
            "cancelSurveyReason": null, "unsubscribeAt": null,
        }));
        if rng.chance(0.3) {
            for _ in 0..6 {
                let when = start + rng.int(200) as i64 * DAY;
                sdk_events.push(json!({
                    "customerId": c, "appId": "ios", "type": "rc_ads_ad_revenue", "at": when,
                    "revenueUsd": (rng.next() * 100.0).round() / 1000.0,
                }));
                let kind = rng.pick(&[
                    "rc_ads_ad_displayed",
                    "rc_ads_ad_opened",
                    "rc_ads_ad_loaded",
                    "rc_ads_ad_failed_to_load",
                ]);
                sdk_events.push(json!({
                    "customerId": c, "appId": "ios", "type": kind, "at": when + 1000,
                }));
            }
        }
    }
    let txs: Vec<serde_json::Value> = txs
        .into_iter()
        .filter(|x| x.at <= rnow())
        .map(|x| serde_json::to_value(x).expect("a tx"))
        .collect();
    serde_json::from_value(json!({
        "now": rnow(),
        "txs": txs,
        "customers": customers,
        "lifecycle": lifecycle,
        "subStates": sub_states,
        "sdkEvents": sdk_events,
        "refundEvents": [],
        "activity": [],
        "products": [
            { "appId": "ios", "storeIdentifier": "monthly", "type": "subscription", "duration": "P1M" },
            { "appId": "ios", "storeIdentifier": "annual", "type": "subscription", "duration": "P1Y" },
            { "appId": "ios", "storeIdentifier": "weekly", "type": "subscription", "duration": "P1W" },
            { "appId": "ios", "storeIdentifier": "coins", "type": "consumable", "duration": null },
        ],
    }))
    .expect("a valid seeded input")
}

fn requests() -> Vec<(&'static str, ChartRequest)> {
    let add =
        |label: &'static str, resolution: Resolution, from: &str, to: &str, extra: ChartRequest| {
            (
                label,
                ChartRequest {
                    resolution,
                    range_start: t(from),
                    range_end: t(to) + DAY,
                    ..extra
                },
            )
        };
    let base = || ChartRequest {
        resolution: Resolution::Day,
        range_start: 0,
        range_end: 0,
        expand: false,
        selectors: std::collections::HashMap::new(),
        week_start: None,
    };
    vec![
        add(
            "30 days",
            Resolution::Day,
            "2026-08-22",
            "2026-09-20",
            base(),
        ),
        add(
            "12 months",
            Resolution::Month,
            "2025-10-01",
            "2026-09-20",
            base(),
        ),
        (
            "weeks from Sunday",
            ChartRequest {
                week_start: Some(0),
                ..add("w", Resolution::Week, "2026-03-04", "2026-09-20", base()).1
            },
        ),
        (
            "weeks, expanded",
            ChartRequest {
                expand: true,
                ..add("w", Resolution::Week, "2026-03-04", "2026-09-20", base()).1
            },
        ),
        add(
            "quarters to a past day",
            Resolution::Quarter,
            "2025-06-15",
            "2026-02-10",
            base(),
        ),
        add(
            "years",
            Resolution::Year,
            "2024-01-01",
            "2026-09-20",
            base(),
        ),
        add(
            "months before any data",
            Resolution::Month,
            "2024-06-01",
            "2025-08-31",
            base(),
        ),
    ]
}

fn close(a: &ChartOutput, b: &ChartOutput, what: &str) {
    let (a, b) = (a.series().expect(what), b.series().expect(what));
    let ma: Vec<(&str, &str)> = a
        .measures
        .iter()
        .map(|m| (m.id.as_str(), m.display_name.as_str()))
        .collect();
    let mb: Vec<(&str, &str)> = b
        .measures
        .iter()
        .map(|m| (m.id.as_str(), m.display_name.as_str()))
        .collect();
    assert_eq!(ma, mb, "{what}");
    assert_eq!(a.points.len(), b.points.len(), "{what}");
    for (p, q) in a.points.iter().zip(&b.points) {
        assert_eq!(q.start, p.start, "{what}");
        assert_eq!(q.incomplete, p.incomplete, "{what}");
        for (k, (v, w)) in p.values.iter().zip(&q.values).enumerate() {
            match (v, w) {
                (None, None) => {}
                (Some(v), Some(w)) => {
                    assert!(
                        (v - w).abs() < 1e-6,
                        "{what} {} #{k}: {v} != {w}",
                        fr_charts::iso_day(p.start)
                    );
                }
                _ => panic!(
                    "{what} {} #{k}: {v:?} != {w:?}",
                    fr_charts::iso_day(p.start)
                ),
            }
        }
    }
}

fn seeded_rollup() -> (ChartInput, BTreeMap<i64, RollupDay>) {
    let input = seeded(160);
    let first = first_data_day(&input).expect("data");
    let days = compute_rollup_days(&input, first, fr_charts::day_start(rnow()) + DAY);
    (input, days)
}

#[test]
fn has_data() {
    let (input, _) = seeded_rollup();
    let reqs = requests();
    for name in [
        "revenue",
        "mrr",
        "churn",
        "ad_rpm",
        "ad_monetized_customers",
        "subscription_status",
    ] {
        let o = run_chart(
            chart_def(name).unwrap(),
            input.clone(),
            &reqs[1].1,
            &RunOptions::default(),
        )
        .output;
        assert!(
            o.series()
                .unwrap()
                .points
                .iter()
                .any(|p| p.values[0].unwrap_or(0.0) != 0.0),
            "{name}"
        );
    }
    assert!(input.txs.len() > 500);
}

#[test]
fn covers_the_flow_snapshot_and_rate_charts_and_leaves_the_cohort_charts_live() {
    assert_eq!(rollup_charts_list().len(), 24);
    for c in [
        "trial_conversion_rate",
        "cohort_explorer",
        "customers_active",
        "refund_request",
        "initial_conversion",
    ] {
        assert!(!is_rollup_chart(c), "{c}");
    }
}

#[test]
fn answers_every_rollup_chart_exactly_as_the_live_computation() {
    let (input, days) = seeded_rollup();
    let reqs = requests();
    for name in rollup_charts_list() {
        let def = chart_def(name).unwrap();
        let variants: Vec<std::collections::HashMap<String, String>> = if def.selectors.is_empty() {
            vec![std::collections::HashMap::new()]
        } else {
            def.selectors[0]
                .options
                .iter()
                .map(|o| {
                    std::collections::HashMap::from([(def.selectors[0].id.clone(), o.id.clone())])
                })
                .collect()
        };
        for sel in variants {
            for (label, r) in &reqs {
                let req = ChartRequest {
                    selectors: sel.clone(),
                    ..r.clone()
                };
                let live = run_chart(def, input.clone(), &req, &RunOptions::default()).output;
                let rolled = chart_from_rollup(def, &req, rnow(), &days);
                assert!(rolled.is_some(), "{name} {label}");
                close(&live, &rolled.unwrap(), &format!("{name} {sel:?} {label}"));
            }
        }
    }
}

#[test]
fn refuses_periods_that_start_after_now_and_charts_it_does_not_keep() {
    let (_, days) = seeded_rollup();
    let future = ChartRequest {
        resolution: Resolution::Month,
        range_start: t("2026-08-01"),
        range_end: t("2026-12-01"),
        expand: false,
        selectors: std::collections::HashMap::new(),
        week_start: None,
    };
    assert!(chart_from_rollup(chart_def("churn").unwrap(), &future, rnow(), &days).is_none());
    let reqs = requests();
    for def in charts().iter().filter(|d| !is_rollup_chart(&d.name)) {
        assert!(chart_from_rollup(def, &reqs[0].1, rnow(), &days).is_none());
    }
}

#[test]
fn stores_nothing_for_empty_days_which_read_as_zero_and_only_new_customers_before_the_first_purchase()
 {
    let (input, days) = seeded_rollup();
    let sparse: BTreeMap<i64, RollupDay> = days
        .iter()
        .filter(|(_, v)| !is_empty_day(v))
        .map(|(k, v)| (*k, v.clone()))
        .collect();
    assert!(sparse.len() < days.len());
    let reqs = requests();
    for name in rollup_charts_list() {
        let def = chart_def(name).unwrap();
        for (label, r) in &reqs {
            let live = run_chart(def, input.clone(), r, &RunOptions::default()).output;
            let rolled = chart_from_rollup(def, r, rnow(), &sparse).unwrap();
            close(&live, &rolled, &format!("{name} {label} sparse"));
        }
    }
    // A customer first seen in 1970 (a bad import) adds days that hold New Customers only.
    let mut odd = input.clone();
    odd.customers.push(
        serde_json::from_value(json!({
            "id": "old", "firstSeen": 0, "country": null, "platform": null, "appVersion": null,
        }))
        .unwrap(),
    );
    let early = compute_rollup_days(&odd, 0, t("1970-01-03"));
    assert_eq!(
        early.values().next().unwrap(),
        &BTreeMap::from([("customers_new".to_owned(), vec![Some(1.0)])])
    );
    assert_eq!(early.values().filter(|v| !is_empty_day(v)).count(), 1);
    assert!(
        ROLLUP_VERSION
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()),
        "Run the chart fingerprint"
    );
}

#[test]
fn a_slice_of_days_equals_the_same_days_of_a_full_rebuild() {
    let (input, days) = seeded_rollup();
    let slice = compute_rollup_days(&input, t("2026-01-01"), t("2026-03-01"));
    for (d, v) in slice {
        assert_eq!(Some(&v), days.get(&d));
    }
}

/// revenuedot/revenuedot#146: the days of customers computed batch by batch (ids in
/// `(after, up_to]`, SDK events of no customer with the first batch), added up and finished, are
/// the days of all of them, whatever the batch size.
#[test]
fn days_built_in_customer_batches_add_up_to_the_days_of_all_customers() {
    let (input, days) = seeded_rollup();
    let end = fr_charts::day_start(rnow()) + DAY;
    let mut ids: Vec<String> = input.customers.iter().map(|c| c.id.clone()).collect();
    ids.sort();
    for size in [1usize, 7, 60] {
        let mut acc: BTreeMap<i64, RollupDay> = BTreeMap::new();
        let mut after: Option<&String> = None;
        for chunk in ids.chunks(size) {
            let up_to = chunk.last().expect("a chunk");
            let first_batch = after.is_none();
            let within = |id: &String| after.is_none_or(|a| id > a) && id <= up_to;
            let mut part = input.clone();
            part.customers.retain(|c| within(&c.id));
            part.txs.retain(|x| within(&x.customer_id));
            part.sub_states.retain(|s| within(&s.customer_id));
            part.lifecycle.retain(|e| within(&e.customer_id));
            part.sdk_events.retain(|e| match &e.customer_id {
                Some(id) => within(id),
                None => first_batch,
            });
            if let Some(from) = first_data_day(&part)
                && from < end
            {
                add_rollup_days(&mut acc, compute_rollup_days(&part, from, end));
            }
            after = Some(up_to);
        }
        finish_rollup_days(&mut acc);
        let full: BTreeMap<i64, RollupDay> = days
            .iter()
            .filter(|(_, d)| !is_empty_day(d))
            .map(|(k, v)| (*k, v.clone()))
            .collect();
        assert_eq!(
            acc.keys().collect::<Vec<_>>(),
            full.keys().collect::<Vec<_>>(),
            "batch size {size}: the same days"
        );
        for (day, want) in &full {
            let got = &acc[day];
            for (key, values) in want {
                if values.iter().all(|v| v.is_none() || *v == Some(0.0)) && !got.contains_key(key) {
                    continue;
                }
                let have = got
                    .get(key)
                    .unwrap_or_else(|| panic!("size {size} {key} missing"));
                for (i, w) in values.iter().enumerate() {
                    let h = have.get(i).copied().flatten();
                    let same = match (*w, h) {
                        (None, None) => true,
                        (Some(w), Some(h)) => (w - h).abs() <= 1e-6 * w.abs().max(1.0),
                        (Some(x), None) | (None, Some(x)) => x == 0.0,
                    };
                    assert!(
                        same,
                        "size {size} {} {key}[{i}]: {w:?} != {h:?}",
                        fr_charts::iso_day(*day)
                    );
                }
            }
        }
    }
}
