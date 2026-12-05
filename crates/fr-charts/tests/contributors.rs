//! Port of `packages/core/test/chart-contributors.test.ts`.

mod support;

use std::collections::HashMap;

use fr_charts::catalog::{Shape, charts};
use fr_charts::{
    ChartDef, ChartInput, ChartOutput, ChartRequest, ChartTx, RunOptions, Sum, chart_contributors,
    chart_def, contributors_measure, has_contributors, iso_ms, run_chart,
};
use serde_json::json;
use support::{DAY, now, t, tx};

fn monthly(
    customer: &str,
    from: &str,
    periods: usize,
    usd: f64,
    product: &str,
    extra: serde_json::Value,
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
            extra.clone(),
        ));
        d = e;
    }
    out
}

/// The ledger of `charts.test.ts` plus a Google Play cancellation, SDK events, activity days and
/// Apple refund requests.
fn input() -> ChartInput {
    let mut txs = monthly("A", "2026-01-01", 6, 10.0, "monthly", json!({}));
    txs.push(tx(
        "B",
        "monthly",
        "trial",
        "2026-03-01",
        Some("2026-03-08"),
        0.0,
        json!({}),
    ));
    txs.push(tx(
        "B",
        "monthly",
        "renewal",
        "2026-03-08",
        Some("2026-04-08"),
        10.0,
        json!({}),
    ));
    txs.push(tx(
        "B",
        "monthly",
        "renewal",
        "2026-04-08",
        Some("2026-05-08"),
        10.0,
        json!({}),
    ));
    txs.push(tx(
        "C",
        "monthly",
        "trial",
        "2026-04-01",
        Some("2026-04-08"),
        0.0,
        json!({}),
    ));
    txs.push(tx(
        "D",
        "annual",
        "purchase",
        "2026-02-15",
        Some("2027-02-15"),
        120.0,
        json!({ "storeTransactionId": "D1" }),
    ));
    txs.push(tx(
        "D",
        "annual",
        "refund",
        "2026-02-20",
        None,
        -120.0,
        json!({ "storeTransactionId": "D1" }),
    ));
    for i in 0..5 {
        txs.push(tx(
            "E",
            "weekly",
            if i > 0 { "renewal" } else { "purchase" },
            &iso_ms(t("2026-06-01") + i * 7 * DAY),
            Some(&iso_ms(t("2026-06-01") + (i + 1) * 7 * DAY)),
            5.0,
            json!({ "country": "DE" }),
        ));
    }
    txs.extend(monthly("F", "2026-01-10", 2, 10.0, "monthly", json!({})));
    txs.extend(monthly("F", "2026-04-20", 1, 10.0, "monthly", json!({})));
    txs.push(tx(
        "G",
        "monthly",
        "purchase",
        "2026-03-01",
        Some("2026-04-01"),
        10.0,
        json!({}),
    ));
    txs.push(tx(
        "G",
        "annual",
        "purchase",
        "2026-03-15",
        Some("2027-03-15"),
        240.0,
        json!({}),
    ));
    txs.push(tx(
        "H",
        "coins",
        "one_time",
        "2026-05-05",
        None,
        30.0,
        json!({}),
    ));
    txs.extend(monthly(
        "P",
        "2026-05-02",
        2,
        8.0,
        "pro",
        json!({ "store": "play_store", "appId": "android", "country": "GB" }),
    ));
    txs.push(tx(
        "Q",
        "monthly",
        "trial",
        "2026-06-20",
        Some("2026-06-27"),
        0.0,
        json!({}),
    ));
    txs.push(tx(
        "Q",
        "monthly",
        "renewal",
        "2026-06-27",
        Some("2026-07-27"),
        10.0,
        json!({}),
    ));

    let mut first: HashMap<String, i64> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for x in &txs {
        match first.get(&x.customer_id) {
            Some(&at) => {
                if x.at < at {
                    first.insert(x.customer_id.clone(), x.at);
                }
            }
            None => {
                order.push(x.customer_id.clone());
                first.insert(x.customer_id.clone(), x.at);
            }
        }
    }
    first.insert("X".to_owned(), t("2026-05-10")); // no purchase
    order.push("X".to_owned());
    let customers: Vec<serde_json::Value> = order
        .iter()
        .map(|id| {
            json!({
                "id": id,
                "firstSeen": first[id],
                "country": if id == "E" { "DE" } else if id == "P" { "GB" } else { "US" },
                "platform": if id == "P" { "Android" } else { "iOS" },
                "appVersion": "1.0",
            })
        })
        .collect();
    let sdk_events = json!([
        { "customerId": "A", "appId": "ios", "type": "rc_ads_ad_displayed", "at": t("2026-05-15T10:00:00Z") },
        { "customerId": "A", "appId": "ios", "type": "rc_ads_ad_displayed", "at": t("2026-05-15T10:01:00Z") },
        { "customerId": "H", "appId": "ios", "type": "rc_ads_ad_displayed", "at": t("2026-05-16T10:00:00Z") },
        { "customerId": "A", "appId": "ios", "type": "rc_ads_ad_opened", "at": t("2026-05-15T10:02:00Z") },
        { "customerId": "A", "appId": "ios", "type": "rc_ads_ad_loaded", "at": t("2026-05-15T10:00:00Z") },
        { "customerId": "H", "appId": "ios", "type": "rc_ads_ad_failed_to_load", "at": t("2026-05-16T10:00:00Z") },
        { "customerId": "A", "appId": "ios", "type": "rc_ads_ad_revenue", "at": t("2026-05-15T10:00:00Z"), "revenueUsd": 0.02 },
        { "customerId": "H", "appId": "ios", "type": "rc_ads_ad_revenue", "at": t("2026-05-16T10:00:00Z"), "revenueUsd": 0.05 },
        { "customerId": "B", "appId": "ios", "type": "paywall_impression", "at": t("2026-03-01T08:00:00Z"), "paywallId": "pw" },
        { "customerId": "X", "appId": "ios", "type": "paywall_impression", "at": t("2026-05-10T09:00:00Z"), "paywallId": "pw" },
        { "customerId": "X", "appId": "ios", "type": "paywall_purchase_initiated", "at": t("2026-05-10T09:01:00Z"), "paywallId": "pw" },
        { "customerId": "Q", "appId": "ios", "type": "paywall_impression", "at": t("2026-06-20T09:00:00Z"), "paywallId": "pw2" },
        { "customerId": "C", "appId": "ios", "type": "customer_center_survey_option_chosen", "at": t("2026-04-03T09:00:00Z"), "surveyOptionId": "too_expensive" },
        { "customerId": "A", "appId": "ios", "type": "customer_center_survey_option_chosen", "at": t("2026-06-03T09:00:00Z"), "surveyOptionId": "other" },
    ]);
    serde_json::from_value(json!({
        "now": now(),
        "txs": txs,
        "customers": customers,
        "products": [
            { "appId": "ios", "storeIdentifier": "monthly", "type": "subscription", "duration": "P1M" },
            { "appId": "ios", "storeIdentifier": "annual", "type": "subscription", "duration": "P1Y" },
            { "appId": "ios", "storeIdentifier": "weekly", "type": "subscription", "duration": "P1W" },
            { "appId": "ios", "storeIdentifier": "coins", "type": "consumable", "duration": null },
            { "appId": "android", "storeIdentifier": "pro:monthly", "type": "subscription", "duration": "P1M" },
        ],
        "subStates": [
            { "customerId": "P", "store": "play_store", "appId": "android", "productId": "pro",
              "expiresAt": t("2026-07-02"), "autoRenew": false, "billingIssue": false,
              "graceUntil": null, "familyShared": false, "offering": null,
              "cancelSurveyReason": "CANCEL_SURVEY_REASON_COST_RELATED", "unsubscribeAt": t("2026-06-10") },
            { "customerId": "A", "store": "app_store", "appId": "ios", "productId": "monthly",
              "expiresAt": t("2026-07-01"), "autoRenew": true, "billingIssue": false,
              "graceUntil": null, "familyShared": false, "offering": null,
              "cancelSurveyReason": null, "unsubscribeAt": null },
        ],
        "lifecycle": [
            { "customerId": "P", "store": "play_store", "productId": "pro", "type": "CANCELLATION", "at": t("2026-06-10") },
            { "customerId": "C", "store": "app_store", "productId": "monthly", "type": "CANCELLATION", "at": t("2026-04-03") },
        ],
        "sdkEvents": sdk_events,
        "refundEvents": [
            { "transactionId": "D1", "kind": "request", "at": t("2026-02-18"), "appId": "ios",
              "store": "app_store", "customerId": "D", "usd": 120.0, "purchasedAt": t("2026-02-15") },
        ],
        "activity": [
            { "customerId": "A", "day": t("2026-05-15") },
            { "customerId": "A", "day": t("2026-06-15") },
            { "customerId": "X", "day": t("2026-05-10") },
            { "customerId": "H", "day": t("2026-05-16") },
        ],
    }))
    .expect("a valid contributors input")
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

fn sum_of_first(o: &ChartOutput) -> f64 {
    o.series()
        .map(|s| s.points.iter().map(|p| p.values[0].unwrap_or(0.0)).sum())
        .unwrap_or(f64::NAN)
}

/// What the listed values must add up to, read from the chart's own output.
fn expected(def: &ChartDef, out: &ChartOutput, input: &ChartInput) -> f64 {
    let (measure, sum, _) = contributors_measure(def, &HashMap::new());
    if let ChartOutput::Cohort(c) = out {
        return c
            .rows
            .iter()
            .map(|r| r.cells.first().and_then(|c| c.value).unwrap_or(0.0))
            .sum();
    }
    if def.name == "subscription_status" {
        let s = out.series().unwrap();
        let last = s.points.last().unwrap();
        return last.values.iter().map(|v| v.unwrap_or(0.0)).sum();
    }
    if def.name == "ad_monetized_customers" {
        let mut daily = req();
        daily.resolution = fr_charts::Resolution::Day;
        return sum_of_first(&run_chart(def, input.clone(), &daily, &RunOptions::default()).output);
    }
    if def.name == "ad_arpdau" {
        let def = chart_def("ad_revenue").unwrap();
        return expected(
            def,
            &run_chart(def, input.clone(), &req(), &RunOptions::default()).output,
            input,
        );
    }
    let measure = measure.expect("a measure");
    let s = out.series().unwrap();
    let j = s
        .measures
        .iter()
        .position(|m| m.id == measure.id)
        .unwrap_or_else(|| panic!("{}: the chart has the measure {}", def.name, measure.id));
    let vals: Vec<f64> = s
        .points
        .iter()
        .map(|p| p.values.get(j).copied().flatten().unwrap_or(0.0))
        .collect();
    if sum == Sum::Last {
        *vals.last().unwrap()
    } else {
        vals.iter().sum()
    }
}

fn total(rows: &[fr_charts::Contributor]) -> f64 {
    rows.iter().map(|r| r.value).sum()
}

#[test]
fn every_chart_lists_its_customers_and_the_values_add_up_to_the_chart() {
    let inp = input();
    let mut non_empty = 0;
    for def in charts() {
        assert!(has_contributors(&def.name), "{}", def.name);
        let r = if def.shape == Shape::CohortTable {
            let mut r = req();
            r.range_start = t("2026-01-01");
            r.range_end = t("2026-07-01");
            r
        } else {
            req()
        };
        let c = chart_contributors(def, inp.clone(), &r, &RunOptions::default());
        if def.name == "app_store_save_outcomes" {
            assert!(c.rows.is_empty());
            assert!(c.measure.is_none());
            continue;
        }
        assert!(c.measure.is_some(), "{}", def.name);
        if !c.rows.is_empty() {
            non_empty += 1;
        }
        let out = run_chart(def, inp.clone(), &r, &RunOptions::default()).output;
        let want = expected(def, &out, &inp);
        assert!(
            (total(&c.rows) + c.unattributed - want).abs() < 1e-6,
            "{}: {} + {} != {}",
            def.name,
            total(&c.rows),
            c.unattributed,
            want
        );
        // Most recent first, each customer once.
        let ats: Vec<i64> = c.rows.iter().map(|r| r.at).collect();
        let mut sorted = ats.clone();
        sorted.sort_by(|a, b| b.cmp(a));
        assert_eq!(ats, sorted, "{}", def.name);
        let ids: std::collections::HashSet<&str> =
            c.rows.iter().map(|r| r.customer_id.as_str()).collect();
        assert_eq!(ids.len(), c.rows.len(), "{}", def.name);
    }
    assert!(non_empty >= charts().len() - 2);
}

#[test]
fn revenue_purchases_renewals_and_one_time_purchases_minus_refunds_per_customer() {
    let mut r = req();
    r.range_start = t("2026-02-01");
    r.range_end = t("2026-03-01");
    let c = chart_contributors(
        chart_def("revenue").unwrap(),
        input(),
        &r,
        &RunOptions::default(),
    );
    let by: HashMap<&str, f64> = c
        .rows
        .iter()
        .map(|r| (r.customer_id.as_str(), r.value))
        .collect();
    assert_eq!(by, HashMap::from([("A", 10.0), ("D", 0.0), ("F", 10.0)]));
    let d = c.rows.iter().find(|r| r.customer_id == "D").unwrap();
    assert_eq!(d.store.as_deref(), Some("app_store"));
    assert_eq!(d.product_id.as_deref(), Some("annual"));
    assert_eq!(d.at, t("2026-02-20"));
    let mut r = r.clone();
    r.selectors.insert("revenue_type".into(), "proceeds".into());
    let p = chart_contributors(
        chart_def("revenue").unwrap(),
        input(),
        &r,
        &RunOptions::default(),
    );
    assert_eq!(p.measure.unwrap().display_name, "Proceeds");
    let a = p.rows.iter().find(|r| r.customer_id == "A").unwrap();
    assert!((a.value - 7.0).abs() < 1e-6);
    assert_eq!(c.date_label, "Latest purchase");
}

#[test]
fn mrr_everyone_active_at_a_period_end_in_the_range_valued_at_the_last_one() {
    let mut r = req();
    r.range_start = t("2026-04-01");
    r.range_end = t("2026-07-01");
    let c = chart_contributors(
        chart_def("mrr").unwrap(),
        input(),
        &r,
        &RunOptions::default(),
    );
    let by: HashMap<&str, f64> = c
        .rows
        .iter()
        .map(|r| (r.customer_id.as_str(), r.value))
        .collect();
    // B lapsed May 8 and F on May 20: in the range, 0 at the end of June. G's annual is $20 a month.
    for (id, value) in [
        ("A", 10.0),
        ("B", 0.0),
        ("E", 20.0),
        ("F", 0.0),
        ("G", 20.0),
        ("P", 8.0),
        ("Q", 10.0),
    ] {
        assert_eq!(by.get(id), Some(&value), "{id}");
    }
    assert_eq!(c.sum, Sum::Last);
    let g = c.rows.iter().find(|r| r.customer_id == "G").unwrap();
    assert_eq!(g.product_id.as_deref(), Some("annual"));
    assert_eq!(g.at, t("2026-03-15"));
}

#[test]
fn new_customers_and_initial_conversion_by_cohort_date() {
    let mut r = req();
    r.range_start = t("2026-05-01");
    r.range_end = t("2026-07-01");
    let nc = chart_contributors(
        chart_def("customers_new").unwrap(),
        input(),
        &r,
        &RunOptions::default(),
    );
    let mut ids: Vec<&str> = nc.rows.iter().map(|r| r.customer_id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["E", "H", "P", "Q", "X"]);
    assert_eq!(nc.date_label, "First seen");
    let mut r = r.clone();
    r.selectors
        .insert("conversion_timeframe".into(), "0_days".into());
    let ic = chart_contributors(
        chart_def("initial_conversion").unwrap(),
        input(),
        &r,
        &RunOptions::default(),
    );
    let by: HashMap<&str, f64> = ic
        .rows
        .iter()
        .map(|r| (r.customer_id.as_str(), r.value))
        .collect();
    assert_eq!(
        by,
        HashMap::from([("E", 1.0), ("H", 1.0), ("P", 1.0), ("Q", 1.0), ("X", 0.0)])
    );
}

#[test]
fn filters_by_product_and_segments_like_the_chart() {
    let def = chart_def("revenue").unwrap();
    let opts = RunOptions {
        filters: vec![fr_charts::ChartFilter::include(
            "product",
            vec!["weekly".into()],
        )],
        ..RunOptions::default()
    };
    let f = chart_contributors(def, input(), &req(), &opts);
    let by: HashMap<&str, f64> = f
        .rows
        .iter()
        .map(|r| (r.customer_id.as_str(), (r.value * 100.0).round() / 100.0))
        .collect();
    // As on the chart, a product filter leaves ad revenue out (it has no product; it is its own
    // "Ad revenue" value).
    assert_eq!(by, HashMap::from([("E", 25.0)]));
    let opts = RunOptions {
        filters: vec![fr_charts::ChartFilter::include(
            "product",
            vec![fr_charts::AD_REVENUE_VALUE.into()],
        )],
        ..RunOptions::default()
    };
    let ads = chart_contributors(def, input(), &req(), &opts);
    let by: HashMap<&str, f64> = ads
        .rows
        .iter()
        .map(|r| (r.customer_id.as_str(), (r.value * 100.0).round() / 100.0))
        .collect();
    assert_eq!(by, HashMap::from([("A", 0.02), ("H", 0.05)]));

    let opts = RunOptions {
        segment: Some("country".into()),
        limit: Some(1),
        ..RunOptions::default()
    };
    let seg = chart_contributors(def, input(), &req(), &opts);
    let run = run_chart(def, input(), &req(), &opts);
    for s in run.segments.unwrap() {
        let mine: Vec<&fr_charts::Contributor> = seg
            .rows
            .iter()
            .filter(|r| {
                if s.is_other {
                    r.segment_other
                } else {
                    r.segment.as_deref() == Some(s.id.as_str()) && !r.segment_other
                }
            })
            .collect();
        let mine_total: f64 = mine.iter().map(|r| r.value).sum();
        let want = expected(def, &s.output, &input());
        assert!((mine_total - want).abs() < 1e-6, "{}", s.id);
    }
    assert!(
        seg.rows
            .iter()
            .any(|r| r.segment_other && r.segment.as_deref() == Some("Other"))
    );
}

#[test]
fn ad_revenue_from_an_app_user_id_with_no_customer_is_unattributed_not_dropped() {
    let mut inp = input();
    inp.sdk_events.push(
        serde_json::from_value(json!({
            "customerId": null, "appId": "ios", "type": "rc_ads_ad_revenue",
            "at": t("2026-05-20T10:00:00Z"), "revenueUsd": 0.5,
        }))
        .unwrap(),
    );
    let def = chart_def("revenue").unwrap();
    let c = chart_contributors(def, inp.clone(), &req(), &RunOptions::default());
    assert!((c.unattributed - 0.5).abs() < 1e-6);
    let want = expected(
        def,
        &run_chart(def, inp.clone(), &req(), &RunOptions::default()).output,
        &inp,
    );
    assert!((total(&c.rows) + c.unattributed - want).abs() < 1e-6);
    // Segmented by a purchase dimension, ad events pass every segment: the amount is still the
    // Total's, counted once.
    let opts = RunOptions {
        segment: Some("product".into()),
        ..RunOptions::default()
    };
    let by_product = chart_contributors(def, inp, &req(), &opts);
    let segments: std::collections::HashSet<&str> = by_product
        .rows
        .iter()
        .filter_map(|r| r.segment.as_deref())
        .collect();
    assert!(segments.len() > 1);
    assert!((by_product.unattributed - 0.5).abs() < 1e-6);
}

#[test]
fn ad_monetized_customers_lists_each_customers_days_with_ad_revenue_once_per_day() {
    let mut inp = input();
    for event in [
        json!({ "customerId": "A", "appId": "ios", "type": "rc_ads_ad_revenue", "at": t("2026-05-15T18:00:00Z"), "revenueUsd": 0.01 }),
        json!({ "customerId": "A", "appId": "ios", "type": "rc_ads_ad_revenue", "at": t("2026-05-17T09:00:00Z"), "revenueUsd": 0.01 }),
        json!({ "customerId": null, "appId": "ios", "type": "rc_ads_ad_revenue", "at": t("2026-05-17T09:00:00Z"), "revenueUsd": 0.5 }),
    ] {
        inp.sdk_events.push(serde_json::from_value(event).unwrap());
    }
    let def = chart_def("ad_monetized_customers").unwrap();
    let c = chart_contributors(def, inp.clone(), &req(), &RunOptions::default());
    let measure = c.measure.clone().unwrap();
    assert_eq!(measure.id, "monetized_days");
    assert_eq!(measure.unit, fr_charts::Unit::Count);
    let by: HashMap<&str, f64> = c
        .rows
        .iter()
        .map(|r| (r.customer_id.as_str(), r.value))
        .collect();
    assert_eq!(by, HashMap::from([("A", 2.0), ("H", 1.0)]));
    assert_eq!(
        c.rows.iter().find(|r| r.customer_id == "A").unwrap().at,
        t("2026-05-17T09:00:00Z")
    );
    assert_eq!(c.unattributed, 0.0);
    let mut daily = req();
    daily.resolution = fr_charts::Resolution::Day;
    let want = sum_of_first(&run_chart(def, inp, &daily, &RunOptions::default()).output);
    assert!((total(&c.rows) - want).abs() < 1e-6);
}

#[test]
fn subscription_status_follows_its_measure_selector_cohort_explorer_lists_the_cohort() {
    let mut r = req();
    r.selectors.insert("status_measure".into(), "mrr".into());
    let st = chart_contributors(
        chart_def("subscription_status").unwrap(),
        input(),
        &r,
        &RunOptions::default(),
    );
    let measure = st.measure.unwrap();
    assert_eq!(measure.id, "mrr");
    assert_eq!(measure.unit, fr_charts::Unit::Dollar);
    let mut r = req();
    r.selectors
        .insert("cohorting_date".into(), "new_paying_customers".into());
    let ex = chart_contributors(
        chart_def("cohort_explorer").unwrap(),
        input(),
        &r,
        &RunOptions::default(),
    );
    assert_eq!(ex.measure.unwrap().display_name, "New Paying Customers");
    assert!(!ex.rows.iter().any(|r| r.customer_id == "X"));
    assert_eq!(ex.date_label, "First payment");
}
