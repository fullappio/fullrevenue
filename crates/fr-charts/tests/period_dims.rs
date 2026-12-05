//! Port of `packages/core/test/charts-period-dims.test.ts`.

mod support;

use std::collections::{BTreeMap, HashMap};

use fr_charts::{
    ChartFilter, ChartInput, ChartRequest, ChartTx, RunOptions, TxKind, chart_def,
    custom_attribute_dim, dim_values, offer_type_of, run_chart, supports_dim,
};
use serde_json::json;
use support::{now, t, tx};

fn months(
    customer: &str,
    from: &str,
    count: usize,
    usd: f64,
    first: serde_json::Value,
) -> Vec<ChartTx> {
    let mut out = Vec::new();
    let mut d = t(from);
    for i in 0..count {
        let e = fr_charts::add_months(d, 1);
        out.push(tx(
            customer,
            "monthly",
            if i == 0 { "purchase" } else { "renewal" },
            &fr_charts::iso_ms(d),
            Some(&fr_charts::iso_ms(e)),
            usd,
            if i == 0 { first.clone() } else { json!({}) },
        ));
        d = e;
    }
    out
}

/// A: monthly $10 from Jan 1, six paid periods (cycles 1, 2, 3, 4, 5+, 5+), active now.
/// B: free trial Mar 1–8, converts Mar 8 (cycle 1), renews Apr 8 (cycle 2), lapses May 8.
/// I: introductory $1 month Feb 1 (cycle 1), $10 Mar 1 (cycle 2), lapses Apr 1.
/// P: promotional offer $5 month Apr 1, active until May 1.
/// H: one-time purchase $30 May 5 (no renewal cycle).
fn ledger() -> Vec<ChartTx> {
    let mut out = months("A", "2026-01-01", 6, 10.0, json!({}));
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
        json!({ "storeTransactionId": "B2" }),
    ));
    out.push(tx(
        "B",
        "monthly",
        "refund",
        "2026-04-20",
        None,
        -10.0,
        json!({ "storeTransactionId": "B2" }),
    ));
    out.extend(months(
        "I",
        "2026-02-01",
        2,
        10.0,
        json!({ "offerType": "introductory", "usd": 1.0 }),
    ));
    out.push(tx(
        "P",
        "monthly",
        "purchase",
        "2026-04-01",
        Some("2026-05-01"),
        5.0,
        json!({ "offerType": "promotional" }),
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

const ATTRS: [(&str, &str); 4] = [("A", "web"), ("B", "ios"), ("I", "web"), ("H", "ios")];

fn p_input(txs: Vec<ChartTx>) -> ChartInput {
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
    let customers: Vec<serde_json::Value> = order
        .iter()
        .map(|id| {
            let source = ATTRS
                .iter()
                .find(|(c, _)| *c == id.as_str())
                .map(|(_, v)| *v);
            let attrs = match source {
                Some(s) => json!({ "source": s }),
                None => json!({}),
            };
            json!({
                "id": id, "firstSeen": first[id], "country": "US", "platform": "iOS",
                "appVersion": "1.0", "attributes": attrs,
            })
        })
        .collect();
    serde_json::from_value(json!({
        "now": now(),
        "txs": txs,
        "customers": customers,
        "products": [
            { "appId": "ios", "storeIdentifier": "monthly", "type": "subscription", "duration": "P1M" },
            { "appId": "ios", "storeIdentifier": "coins", "type": "consumable", "duration": null },
        ],
        "subStates": [], "lifecycle": [], "sdkEvents": [], "refundEvents": [], "activity": [],
    }))
    .expect("a valid input")
}

fn input() -> ChartInput {
    p_input(ledger())
}

fn req() -> ChartRequest {
    ChartRequest {
        resolution: fr_charts::Resolution::Month,
        range_start: t("2026-01-01"),
        range_end: t("2026-07-01"),
        expand: false,
        selectors: HashMap::new(),
        week_start: None,
    }
}

fn values_of(
    name: &str,
    filters: Vec<ChartFilter>,
    i: usize,
    inp: ChartInput,
) -> BTreeMap<String, f64> {
    let opts = RunOptions {
        filters,
        ..RunOptions::default()
    };
    let out = run_chart(chart_def(name).expect("chart"), inp, &req(), &opts).output;
    let series = out.series().expect("a series");
    series
        .points
        .iter()
        .map(|p| {
            (
                fr_charts::iso_day(p.start)[..7].to_owned(),
                p.values[i].expect("a value"),
            )
        })
        .collect()
}

fn values(name: &str, filters: Vec<ChartFilter>, i: usize) -> BTreeMap<String, f64> {
    values_of(name, filters, i, input())
}

fn cycle(v: &[&str]) -> Vec<ChartFilter> {
    vec![ChartFilter::include(
        "subscription_renewal_cycle_group",
        v.iter().map(|s| (*s).to_owned()).collect(),
    )]
}

fn offer(v: &[&str]) -> Vec<ChartFilter> {
    vec![ChartFilter::include(
        "offer_type",
        v.iter().map(|s| (*s).to_owned()).collect(),
    )]
}

fn m(pairs: &[(&str, f64)]) -> BTreeMap<String, f64> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
}

#[test]
fn offers_the_dimensions_per_chart_like_revenuecat() {
    let has = |chart: &str, d: &str| supports_dim(chart_def(chart).unwrap(), d);
    assert!(has("revenue", "subscription_renewal_cycle_group") && has("revenue", "offer_type"));
    assert!(has("arr", "subscription_renewal_cycle_group"));
    assert!(!(has("arr", "offer_type") || has("mrr", "offer_type")));
    assert!(
        has("mrr", "subscription_renewal_cycle_group")
            && has("actives", "offer_type")
            && has("trials_new", "offer_type")
    );
    assert!(
        !(has("mrr_movement", "subscription_renewal_cycle_group")
            || has("actives_movement", "offer_type"))
    );
    assert!(!has("customers_new", "subscription_renewal_cycle_group"));
    assert!(
        has("revenue", &custom_attribute_dim("source"))
            && has("customers_new", &custom_attribute_dim("source"))
    );
    assert!(!has("revenue", "custom_attribute:"));
    assert!(!has("revenue", "custom_attribute:$email"));
}

#[test]
fn maps_ledger_offer_types() {
    assert_eq!(offer_type_of(TxKind::Trial, None), "free_trial");
    assert_eq!(
        offer_type_of(TxKind::Purchase, Some("unspecified")),
        "promotional"
    );
    assert_eq!(offer_type_of(TxKind::Renewal, Some("win_back")), "win_back");
    assert_eq!(offer_type_of(TxKind::Renewal, None), "no_offer");
}

#[test]
fn splits_revenue_by_the_cycle_of_each_paid_period_refunds_by_the_refunded_period() {
    assert_eq!(
        values("revenue", cycle(&["cycle_1"]), 0),
        m(&[
            ("2026-01", 10.0),
            ("2026-02", 1.0),
            ("2026-03", 10.0),
            ("2026-04", 5.0),
            ("2026-05", 0.0),
            ("2026-06", 0.0),
        ])
    );
    // B's cycle 2 ($10 Apr 8) was refunded Apr 20: the refund lands in cycle 2 too.
    assert_eq!(
        values("revenue", cycle(&["cycle_2"]), 0),
        m(&[
            ("2026-01", 0.0),
            ("2026-02", 10.0),
            ("2026-03", 10.0),
            ("2026-04", 0.0),
            ("2026-05", 0.0),
            ("2026-06", 0.0),
        ])
    );
    assert_eq!(
        values("revenue", cycle(&["cycle_5_plus"]), 0),
        m(&[
            ("2026-01", 0.0),
            ("2026-02", 0.0),
            ("2026-03", 0.0),
            ("2026-04", 0.0),
            ("2026-05", 10.0),
            ("2026-06", 10.0),
        ])
    );
    assert_eq!(
        values("revenue", cycle(&[""]), 0).get("2026-05"),
        Some(&30.0)
    );
    let intro = values("revenue", offer(&["introductory"]), 0);
    assert_eq!(intro.get("2026-02"), Some(&1.0));
    assert_eq!(intro.get("2026-03"), Some(&0.0));
}

#[test]
fn segments_add_up_to_the_total() {
    for dim in ["subscription_renewal_cycle_group", "offer_type"] {
        let opts = RunOptions {
            segment: Some(dim.to_owned()),
            ..RunOptions::default()
        };
        let r = run_chart(chart_def("revenue").unwrap(), input(), &req(), &opts);
        let total: Vec<f64> = r
            .output
            .series()
            .unwrap()
            .points
            .iter()
            .map(|p| p.values[0].unwrap_or(0.0))
            .collect();
        let segs = r.segments.unwrap();
        let sum: Vec<f64> = (0..total.len())
            .map(|k| {
                segs.iter()
                    .map(|s| s.output.series().unwrap().points[k].values[0].unwrap_or(0.0))
                    .sum()
            })
            .collect();
        let rounded: Vec<f64> = sum.iter().map(|v| (v * 100.0).round() / 100.0).collect();
        assert_eq!(rounded, total, "{dim}");
        assert!(!segs.iter().any(|s| s.is_other));
    }
    let mut cycles = dim_values(&input(), "subscription_renewal_cycle_group");
    cycles.sort();
    assert_eq!(
        cycles,
        [
            "",
            "cycle_1",
            "cycle_2",
            "cycle_3",
            "cycle_4",
            "cycle_5_plus",
            "trial"
        ]
    );
    let mut offers = dim_values(&input(), "offer_type");
    offers.sort();
    assert_eq!(
        offers,
        ["free_trial", "introductory", "no_offer", "promotional"]
    );

    // Ad revenue has no period: a project without one-time purchases still gets its
    // "Non-subscription" segment.
    let mut ads = p_input(
        ledger()
            .into_iter()
            .filter(|t| t.kind != TxKind::OneTime)
            .collect(),
    );
    ads.sdk_events = serde_json::from_value(json!([
        { "customerId": "A", "appId": "ios", "type": "rc_ads_ad_revenue", "at": t("2026-05-02"), "revenueUsd": 2.0 }
    ]))
    .unwrap();
    let opts = RunOptions {
        segment: Some("subscription_renewal_cycle_group".into()),
        ..RunOptions::default()
    };
    let r = run_chart(chart_def("revenue").unwrap(), ads, &req(), &opts);
    let may = |o: &fr_charts::ChartOutput| {
        o.series()
            .map(|s| s.points[4].values[0].unwrap_or(0.0))
            .unwrap_or(0.0)
    };
    assert!(r.segments.as_ref().unwrap().iter().any(|s| s.id.is_empty()));
    let sum: f64 = r
        .segments
        .as_ref()
        .unwrap()
        .iter()
        .map(|s| may(&s.output))
        .sum();
    assert!((sum - may(&r.output)).abs() < 1e-9);
}

#[test]
fn counts_snapshots_by_the_period_that_gives_access() {
    // End of March: A in cycle 3, B in cycle 1 (converted Mar 8), I in cycle 2.
    assert_eq!(
        values("mrr", cycle(&["cycle_1"]), 0).get("2026-03"),
        Some(&10.0)
    );
    assert_eq!(
        values("actives", cycle(&["cycle_2", "cycle_3"]), 0).get("2026-03"),
        Some(&2.0)
    );
    let intro = values("actives", offer(&["introductory"]), 0);
    assert_eq!(intro.get("2026-02"), Some(&1.0));
    assert_eq!(intro.get("2026-03"), Some(&0.0));
    let promo = values("actives", offer(&["promotional"]), 0);
    assert_eq!(promo.get("2026-04"), Some(&1.0));
    assert_eq!(promo.get("2026-05"), Some(&0.0));
    assert_eq!(
        values("arr", cycle(&["cycle_4"]), 0).get("2026-04"),
        Some(&120.0)
    );
    assert_eq!(
        values("trials_new", offer(&["free_trial"]), 0).get("2026-03"),
        Some(&1.0)
    );
    assert_eq!(
        values("trials_new", offer(&["no_offer"]), 0).get("2026-03"),
        Some(&0.0)
    );
    assert_eq!(
        values("trials", cycle(&["trial"]), 0).get("2026-03"),
        Some(&0.0)
    );
}

#[test]
fn counts_new_paid_subscriptions_by_their_first_period_and_churn_by_their_last() {
    let intro = values("actives_new", offer(&["introductory"]), 0);
    assert_eq!(intro.get("2026-02"), Some(&1.0));
    assert_eq!(intro.get("2026-03"), Some(&0.0));
    assert_eq!(intro.get("2026-04"), Some(&0.0));
    assert_eq!(
        values("actives_new", offer(&["promotional"]), 0).get("2026-04"),
        Some(&1.0)
    );
    // I lapses Apr 1 at the end of cycle 2 (no offer); B's refunded cycle 2 is cut short Apr 20.
    assert_eq!(
        values("churn", cycle(&["cycle_2"]), 2).get("2026-04"),
        Some(&2.0)
    );
}

#[test]
fn filters_and_segments_by_a_custom_attribute() {
    let dim = custom_attribute_dim("source");
    let web = values(
        "revenue",
        vec![ChartFilter::include(dim.clone(), vec!["web".into()])],
        0,
    );
    assert_eq!(web.get("2026-02"), Some(&11.0));
    assert_eq!(web.get("2026-05"), Some(&10.0));
    let none = values(
        "revenue",
        vec![ChartFilter::include(dim.clone(), vec![String::new()])],
        0,
    );
    assert_eq!(none.get("2026-04"), Some(&5.0));
    assert_eq!(none.get("2026-05"), Some(&0.0));
    let opts = RunOptions {
        segment: Some(dim.clone()),
        ..RunOptions::default()
    };
    let r = run_chart(chart_def("customers_new").unwrap(), input(), &req(), &opts);
    let mut ids: Vec<String> = r.segments.unwrap().iter().map(|s| s.id.clone()).collect();
    ids.sort();
    assert_eq!(ids, ["", "ios", "web"]);
    assert_eq!(dim_values(&input(), &dim), ["ios", "web", ""]);
}

#[test]
fn lists_the_same_customers_on_the_customers_tab() {
    let opts = RunOptions {
        filters: cycle(&["cycle_1"]),
        ..RunOptions::default()
    };
    let c = fr_charts::chart_contributors(chart_def("mrr").unwrap(), input(), &req(), &opts);
    let mut ids: Vec<&str> = c.rows.iter().map(|r| r.customer_id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["A", "B", "I", "P"]);
    assert_eq!(c.rows.iter().map(|r| r.value).sum::<f64>(), 0.0); // nobody is in cycle 1 at the end of June
}
