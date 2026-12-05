//! Port of `packages/core/test/charts.test.ts`.

mod support;

use fr_charts::{
    ChartLifecycle, ChartOutput, ChartRequest, ChartSubState, Resolution, RunOptions, add_months,
    api_chart_names, buckets, catalog::charts, chart_def, floor_to, has_computation, mrr_factor,
    run_chart,
};
use serde_json::json;
use support::*;

#[test]
fn floors_to_utc_days_monday_weeks_months_quarters_and_years() {
    assert_eq!(
        floor_to(t("2026-07-01T15:00:00Z"), Resolution::Week, 1),
        t("2026-06-29")
    );
    assert_eq!(
        floor_to(t("2026-08-17T00:00:00Z"), Resolution::Quarter, 1),
        t("2026-07-01")
    );
    let starts: Vec<String> = buckets(
        t("2026-01-15"),
        t("2026-03-02"),
        Resolution::Month,
        usize::MAX,
        1,
    )
    .iter()
    .map(|b| fr_charts::iso_day(b.start))
    .collect();
    assert_eq!(starts, ["2026-01-01", "2026-02-01", "2026-03-01"]);
}

#[test]
fn normalises_prices_to_a_month_with_revenuecats_table() {
    assert_eq!(mrr_factor(Some("P1D")), Some(30.0));
    assert_eq!(mrr_factor(Some("P3D")), Some(10.0));
    assert_eq!(mrr_factor(Some("P1W")), Some(4.0));
    assert_eq!(mrr_factor(Some("P2W")), Some(2.0));
    assert_eq!(mrr_factor(Some("P4W")), Some(1.0));
    assert_eq!(mrr_factor(Some("P1M")), Some(1.0));
    assert!((mrr_factor(Some("P3M")).unwrap() - 1.0 / 3.0).abs() < 1e-12);
    assert!((mrr_factor(Some("P6M")).unwrap() - 1.0 / 6.0).abs() < 1e-12);
    assert!((mrr_factor(Some("P1Y")).unwrap() - 1.0 / 12.0).abs() < 1e-12);
    assert_eq!(mrr_factor(None), None);
    assert_eq!(mrr_factor(Some("")), None);
    assert_eq!(mrr_factor(Some("PT1H")), None);
}

#[test]
fn has_every_chart_42_in_the_rail_41_api_names_all_computable() {
    let all = charts();
    assert_eq!(all.len(), 43);
    assert_eq!(all.iter().filter(|c| c.in_rail).count(), 42);
    assert_eq!(api_chart_names().len(), 41);
    for c in all {
        assert!(has_computation(&c.name), "{}", c.name);
    }
}

#[test]
fn joins_renewals_starts_a_resubscription_after_a_lapse_and_marks_trial_conversions() {
    let inp = input_default();
    let subs = fr_charts::build_subscriptions(&inp);
    let of = |c: &str| {
        let mut v: Vec<&fr_charts::Sub> = subs.iter().filter(|s| s.customer_id == c).collect();
        v.sort_by_key(|s| s.start);
        v
    };
    assert_eq!(of("A").len(), 1);
    assert_eq!(of("A")[0].end, t("2026-07-01") as f64);
    assert_eq!(
        of("F").iter().map(|s| s.origin).collect::<Vec<_>>(),
        [fr_charts::Origin::New, fr_charts::Origin::Resubscription]
    );
    let b = of("B")[0];
    assert_eq!(b.trial_start, Some(t("2026-03-01")));
    assert_eq!(b.trial_end, Some(t("2026-03-08")));
    assert_eq!(b.paid_start, Some(t("2026-03-08")));
    assert_eq!(of("C")[0].paid_start, None);
}

#[test]
fn cuts_a_refunded_period_at_the_refund_and_ends_a_replaced_product_at_the_change() {
    let inp = input_default();
    let subs = fr_charts::build_subscriptions(&inp);
    let of = |c: &str| {
        let mut v: Vec<&fr_charts::Sub> = subs.iter().filter(|s| s.customer_id == c).collect();
        v.sort_by_key(|s| s.start);
        v
    };
    assert_eq!(of("D")[0].end, t("2026-02-20") as f64);
    let g = of("G");
    assert_eq!(g[1].origin, fr_charts::Origin::ProductChange);
    assert_eq!(g[0].end, t("2026-03-15") as f64);
    assert_eq!(g[0].replaced_at, Some(t("2026-03-15")));
}

#[test]
fn keeps_a_billing_recovery_in_the_same_subscription_and_extends_the_last_period_by_grace() {
    let txs = vec![
        tx(
            "R",
            "monthly",
            "purchase",
            "2026-01-01",
            Some("2026-02-01"),
            10.0,
            json!({}),
        ),
        tx(
            "R",
            "monthly",
            "renewal",
            "2026-02-10",
            Some("2026-03-10"),
            10.0,
            json!({}),
        ),
    ];
    let issue: ChartLifecycle = serde_json::from_value(json!({
        "customerId": "R", "store": "app_store", "productId": "monthly",
        "type": "BILLING_ISSUE", "at": t("2026-02-01T01:00:00Z"),
    }))
    .unwrap();
    let with_issue =
        fr_charts::build_subscriptions(&input(txs.clone(), json!({ "lifecycle": [issue] })));
    assert_eq!(with_issue.len(), 1);
    assert_eq!(with_issue[0].gaps[0].from, t("2026-02-01") as f64);
    assert_eq!(with_issue[0].gaps[0].to, t("2026-02-10") as f64);
    assert_eq!(
        fr_charts::build_subscriptions(&input(txs, json!({}))).len(),
        2
    );

    let state: ChartSubState = serde_json::from_value(json!({
        "customerId": "Q", "store": "app_store", "appId": "ios", "productId": "monthly",
        "expiresAt": t("2026-06-29"), "autoRenew": true, "billingIssue": true,
        "graceUntil": t("2026-07-10"), "familyShared": false, "offering": null,
        "cancelSurveyReason": null, "unsubscribeAt": null,
    }))
    .unwrap();
    let grace = fr_charts::build_subscriptions(&input(
        vec![tx(
            "Q",
            "monthly",
            "purchase",
            "2026-06-01",
            Some("2026-06-29"),
            10.0,
            json!({}),
        )],
        json!({ "subStates": [state] }),
    ));
    assert_eq!(grace[0].end, t("2026-07-10") as f64);
}

#[test]
fn active_subscriptions_mrr_and_arr_at_the_end_of_each_month() {
    assert_eq!(integers(&series("actives"), 0), [2, 2, 3, 4, 2, 3]);
    // Jun (now): A 10 + G 240/12 + E 5×4.
    assert_eq!(
        nums(&series("mrr"), 0),
        [20.0, 20.0, 40.0, 50.0, 30.0, 50.0]
    );
    assert_eq!(at(&series("arr"), "2026-06-01", 0), Some(600.0));
    let incomplete: Vec<bool> = series("actives")
        .points
        .iter()
        .map(|p| p.incomplete)
        .collect();
    assert_eq!(incomplete, [false, false, false, false, false, true]);
}

#[test]
fn movements_add_up_to_the_change_in_the_stock() {
    let mv = series("actives_movement");
    let rows: Vec<Vec<f64>> = mv
        .points
        .iter()
        .map(|p| p.values.iter().map(|v| v.unwrap()).collect())
        .collect();
    assert_eq!(
        rows,
        [
            vec![2.0, 0.0, 0.0, 2.0],
            vec![1.0, 0.0, -1.0, 0.0],
            vec![2.0, 0.0, -1.0, 1.0],
            vec![0.0, 1.0, 0.0, 1.0],
            vec![0.0, 0.0, -2.0, -2.0],
            vec![1.0, 0.0, 0.0, 1.0],
        ]
    );
    let mm = series("mrr_movement");
    assert_eq!(
        mm.points[2].values,
        [20.0, 0.0, 10.0, -10.0, 0.0, 20.0].map(Some)
    );
    let m = nums(&series("mrr"), 0);
    for (i, p) in mm.points.iter().enumerate() {
        let expected = m[i] - if i > 0 { m[i - 1] } else { 0.0 };
        assert!((p.values[5].unwrap() - expected).abs() < 1e-9);
    }
}

#[test]
fn paid_subscriptions_by_how_they_started_and_churn_counts_product_change_replacements() {
    let pn = series("actives_new");
    assert_eq!(pn.points[2].values, [3.0, 1.0, 1.0, 1.0, 0.0].map(Some));
    assert_eq!(pn.points[3].values, [1.0, 0.0, 0.0, 0.0, 1.0].map(Some));
    let ch = series("churn");
    assert_eq!(ch.points[2].values, [100.0, 2.0, 2.0].map(Some));
    assert_eq!(ch.points[4].values, [50.0, 4.0, 2.0].map(Some));
}

#[test]
fn revenue_with_refunds_on_the_refund_date_proceeds_transactions_refunds_and_refund_rate() {
    let rv = series("revenue");
    let rows: Vec<Vec<f64>> = rv
        .points
        .iter()
        .map(|p| p.values.iter().map(|v| v.unwrap()).collect())
        .collect();
    assert_eq!(
        rows,
        [
            vec![20.0, 2.0],
            vec![20.0, 3.0],
            vec![270.0, 4.0],
            vec![30.0, 3.0],
            vec![40.0, 2.0],
            vec![35.0, 6.0],
        ]
    );
    let mut r = req();
    r.selectors.insert("revenue_type".into(), "proceeds".into());
    let proceeds = series_with("revenue", input_default(), r);
    assert!((at(&proceeds, "2026-03-01", 0).unwrap() - 270.0 * 0.7).abs() < 1e-9);
    assert_eq!(at(&series("refunds"), "2026-02-01", 0), Some(120.0));
    assert_eq!(
        series("refund_rate").points[1].values,
        [Some((1.0 / 3.0) * 100.0), Some(3.0), Some(1.0)]
    );
    assert_eq!(
        at(&series("non-subscription_purchases"), "2026-05-01", 0),
        Some(1.0)
    );
}

#[test]
fn trials_by_day_new_trials_and_trial_movement() {
    let daily = with(Resolution::Day, "2026-03-01", "2026-03-10");
    assert_eq!(
        integers(&series_with("trials", input_default(), daily.clone()), 0),
        [1, 1, 1, 1, 1, 1, 1, 0, 0]
    );
    assert_eq!(integers(&series("trials_new"), 0), [0, 0, 1, 1, 0, 0]);
    let tm = series("trials_movement");
    assert_eq!(tm.points[3].values, [1.0, 0.0, -1.0, 0.0].map(Some));
    let rate = series("trial_conversion_rate");
    assert_eq!(
        rate.points[2].values,
        [Some(100.0), Some(1.0), Some(1.0), Some(0.0)]
    );
    assert_eq!(
        rate.points[3].values,
        [Some(0.0), Some(1.0), Some(0.0), Some(0.0)]
    );
}

#[test]
fn filters_by_product_and_segments_by_country_with_an_other_segment_past_the_limit() {
    let def = chart_def("actives").unwrap();
    let opts = RunOptions {
        filters: vec![fr_charts::ChartFilter::include(
            "product",
            vec!["weekly".into()],
        )],
        ..RunOptions::default()
    };
    let r = run_chart(def, input_default(), &req(), &opts);
    assert_eq!(
        r.output
            .series()
            .unwrap()
            .points
            .iter()
            .map(|p| p.values[0])
            .collect::<Vec<_>>(),
        [
            Some(0.0),
            Some(0.0),
            Some(0.0),
            Some(0.0),
            Some(0.0),
            Some(1.0)
        ]
    );
    let opts = RunOptions {
        segment: Some("country".into()),
        limit: Some(1),
        ..RunOptions::default()
    };
    let seg = run_chart(def, input_default(), &req(), &opts);
    let segs = seg.segments.unwrap();
    let ids: Vec<(&str, bool)> = segs.iter().map(|s| (s.id.as_str(), s.is_other)).collect();
    assert_eq!(ids, [("US", false), ("Other", true)]);
    let last = segs[1]
        .output
        .series()
        .unwrap()
        .points
        .last()
        .unwrap()
        .values[0];
    assert_eq!(last, Some(1.0));
}

#[test]
fn subscription_retention_by_paid_start_month() {
    let out = run_chart(
        chart_def("subscription_retention").unwrap(),
        input_default(),
        &req(),
        &RunOptions::default(),
    )
    .output;
    let ChartOutput::Cohort(c) = out else {
        panic!("not a cohort");
    };
    let jan: Vec<Option<f64>> = c.rows[0].cells.iter().map(|c| c.value).collect();
    // A (6 paid periods) and F's first subscription (2): sizes, then period 0, 1, 2 …
    assert_eq!(
        jan[..5],
        [Some(2.0), Some(100.0), Some(100.0), Some(50.0), Some(50.0)]
    );
    assert_eq!(c.periods[0].unit, fr_charts::Unit::Count);
    assert_eq!(c.periods[1].display_name, "Period 0");
}

#[test]
fn computation_at_scale_reads_per_customer_and_per_period_slices() {
    // 20,000 customers with a trial (half convert), paywall impressions and purchase starts, 365
    // daily periods.
    let mut txs = Vec::new();
    let mut sdk_events = Vec::new();
    for i in 0..20_000 {
        let start = t("2026-01-01") + (i % 170) as i64 * DAY;
        txs.push(tx(
            &format!("c{i}"),
            "monthly",
            "trial",
            &fr_charts::iso_ms(start),
            Some(&fr_charts::iso_ms(start + 7 * DAY)),
            0.0,
            json!({}),
        ));
        if i % 2 == 1 {
            txs.push(tx(
                &format!("c{i}"),
                "monthly",
                "renewal",
                &fr_charts::iso_ms(start + 7 * DAY),
                Some(&fr_charts::iso_ms(start + 37 * DAY)),
                10.0,
                json!({}),
            ));
        }
        sdk_events.push(json!({
            "customerId": format!("c{i}"), "appId": "ios", "type": "paywall_impression",
            "at": start - 1000, "paywallId": "pw",
        }));
        sdk_events.push(json!({
            "customerId": format!("c{i}"), "appId": "ios", "type": "paywall_purchase_initiated",
            "at": start - 500, "paywallId": "pw",
        }));
    }
    let inp = input(txs, json!({ "sdkEvents": sdk_events }));
    let daily = with(Resolution::Day, "2026-01-01", "2027-01-01");
    for name in [
        "trial_conversion",
        "trial_cancellation",
        "paywall_conversion",
        "paywall_abandonment",
        "paywall_encounter",
        "revenue",
        "trials_movement",
        "customers_new",
    ] {
        run_chart(
            chart_def(name).unwrap(),
            inp.clone(),
            &daily,
            &RunOptions::default(),
        );
    }
    let mut cohort_req = ChartRequest { ..req() };
    cohort_req
        .selectors
        .insert("cohort_measure".into(), "retained_subscriptions".into());
    run_chart(
        chart_def("cohort_explorer").unwrap(),
        inp.clone(),
        &cohort_req,
        &RunOptions::default(),
    );
    let tc = at(
        &series_with("trial_conversion", inp.clone(), req()),
        "2026-02-01",
        2,
    );
    let tn = at(&series_with("trials_new", inp, req()), "2026-02-01", 0);
    assert_eq!(tc, Some(tn.unwrap() / 2.0));
}

#[test]
fn add_months_clamps_the_day_of_month() {
    assert_eq!(add_months(t("2026-01-31"), 1), t("2026-02-28"));
    assert_eq!(
        add_months(t("2026-01-31T10:30:00Z"), 1),
        t("2026-02-28T10:30:00Z")
    );
    assert_eq!(add_months(t("2026-12-15"), 1), t("2027-01-15"));
}
