//! Port of `packages/core/test/attribution.test.ts` (the `attributionReport` suite and the chart
//! dimensions it uses).

mod support;

use std::collections::HashMap;

use fr_charts::{
    AttributionReportOptions, ChartFilter, ChartInput, ChartRequest, RunOptions,
    attribution_report, chart_def, dim_values, run_chart,
};
use serde_json::json;
use support::{DAY, t};

const APPLE_SEARCH_ADS: &str = "Apple Search Ads";

fn june() -> i64 {
    t("2026-06-01")
}

fn fixture_now() -> i64 {
    t("2026-08-15T12:00:00Z")
}

fn report_input() -> ChartInput {
    serde_json::from_value(json!({
        "now": fixture_now(),
        "products": [{ "appId": "ios", "storeIdentifier": "monthly", "type": "subscription", "duration": "P1M" }],
        "subStates": [], "lifecycle": [], "sdkEvents": [], "refundEvents": [], "activity": [],
        "customers": [
            customer("a1", june() + 3_600_000, json!("Meta"), json!("Spring")),
            customer("a2", june() + 2 * DAY, json!("Meta"), json!("Spring")),
            customer("b1", june() + 4 * DAY, json!("Meta"), json!("Summer")),
            customer("c1", june() + 5 * DAY, json!(APPLE_SEARCH_ADS), json!("Brand")),
            customer("n1", june() + 6 * DAY, json!(null), json!(null)),
            customer("n2", june() + 7 * DAY, json!(null), json!(null)),
            customer("o1", t("2026-04-01"), json!("Meta"), json!("Spring")),
        ],
        "txs": [
            report_tx("a1", "purchase", june() + 2 * 3_600_000, 10.0, json!({})),
            report_tx("a1", "renewal", june() + 31 * DAY + 3_600_000, 10.0, json!({})),
            report_tx("a2", "trial", june() + 2 * DAY, 0.0, json!({})),
            report_tx("a2", "renewal", june() + 9 * DAY, 10.0, json!({})),
            report_tx("b1", "purchase", june() + 7 * DAY, 20.0, json!({ "storeTransactionId": "B1" })),
            report_tx("b1", "refund", june() + 9 * DAY, -20.0, json!({ "storeTransactionId": "B1" })),
            report_tx("c1", "purchase", june() + 15 * DAY, 50.0, json!({})),
            report_tx("n1", "purchase", june() + 46 * DAY, 5.0, json!({})),
            report_tx("o1", "purchase", t("2026-06-10"), 99.0, json!({})),
        ],
    }))
    .expect("a valid attribution fixture")
}

fn customer(
    id: &str,
    first_seen: i64,
    media: serde_json::Value,
    campaign: serde_json::Value,
) -> serde_json::Value {
    json!({
        "id": id, "firstSeen": first_seen, "country": "US", "platform": "iOS", "appVersion": "1.0",
        "attribution": {
            "media_source": media, "campaign": campaign, "ad_group": null,
            "keyword": null, "ad": null, "creative": null,
        },
    })
}

fn report_tx(
    customer: &str,
    kind: &str,
    at: i64,
    usd: f64,
    extra: serde_json::Value,
) -> serde_json::Value {
    let mut v = json!({
        "id": format!("t{kind}{customer}{at}"),
        "customerId": customer,
        "appId": "ios",
        "store": "app_store",
        "storeTransactionId": format!("{customer}-{at}"),
        "productId": "monthly",
        "kind": kind,
        "at": at,
        "expiresAt": if kind == "one_time" || kind == "refund" { json!(null) } else { json!(at + 30 * DAY) },
        "usd": usd,
        "country": "US",
    });
    if let (Some(target), Some(src)) = (v.as_object_mut(), extra.as_object()) {
        for (k, val) in src {
            target.insert(k.clone(), val.clone());
        }
    }
    v
}

fn range() -> AttributionReportOptions {
    AttributionReportOptions {
        from: june(),
        to: t("2026-07-01"),
        group_by: "campaign".to_owned(),
        media_source: None,
    }
}

fn by_key(
    rows: &[fr_charts::AttributionReportRow],
) -> HashMap<&str, &fr_charts::AttributionReportRow> {
    rows.iter().map(|r| (r.key.as_str(), r)).collect()
}

#[test]
fn groups_junes_new_customers_by_campaign_with_day_0_7_30_and_to_date_revenue() {
    let r = attribution_report(&report_input(), &range());
    let by = by_key(&r.rows);
    let keys: Vec<&str> = r.rows.iter().map(|x| x.key.as_str()).collect();
    assert_eq!(keys, ["Brand", "Spring", "", "Summer"]);
    let spring = by["Spring"];
    assert_eq!(spring.customers, 2);
    assert_eq!(spring.trial_starts, 1);
    assert_eq!(spring.paying_customers, 2);
    assert_eq!(spring.conversion_to_paying, Some(100.0));
    assert_eq!(spring.revenue_day_0, 10.0);
    assert_eq!(spring.revenue_day_7, 20.0);
    assert_eq!(spring.revenue_day_30, 20.0);
    assert_eq!(spring.revenue_to_date, 30.0);
    assert_eq!(spring.revenue_per_customer, Some(15.0));
    assert_eq!(spring.revenue_per_paying_customer, Some(15.0));
    // b1 bought on day 3 and was refunded on day 5: no paying customer, nothing left by day 7.
    let summer = by["Summer"];
    assert_eq!(summer.customers, 1);
    assert_eq!(summer.paying_customers, 0);
    assert_eq!(summer.conversion_to_paying, Some(0.0));
    assert_eq!(summer.revenue_day_0, 0.0);
    assert_eq!(summer.revenue_day_7, 0.0);
    assert_eq!(summer.revenue_to_date, 0.0);
    assert_eq!(summer.revenue_per_paying_customer, None);
    let brand = by["Brand"];
    assert_eq!(brand.revenue_day_7, 0.0);
    assert_eq!(brand.revenue_day_30, 50.0);
    assert_eq!(brand.revenue_to_date, 50.0);
    let none = by[""];
    assert_eq!(none.customers, 2);
    assert_eq!(none.paying_customers, 1);
    assert_eq!(none.revenue_day_30, 0.0);
    assert_eq!(none.revenue_to_date, 5.0);
    assert_eq!(r.total.customers, 6);
    assert_eq!(r.total.paying_customers, 4);
    assert_eq!(r.total.revenue_to_date, 85.0);
    assert!(!r.total.day_30_incomplete);
}

#[test]
fn filters_to_one_media_source_and_groups_by_it() {
    let mut o = range();
    o.media_source = Some("Meta".to_owned());
    let meta = attribution_report(&report_input(), &o);
    let keys: Vec<&str> = meta.rows.iter().map(|x| x.key.as_str()).collect();
    assert_eq!(keys, ["Spring", "Summer"]);
    let mut o = range();
    o.group_by = "media_source".to_owned();
    o.media_source = Some(String::new());
    let none = attribution_report(&report_input(), &o);
    assert_eq!(none.rows.len(), 1);
    assert_eq!(none.rows[0].key, "");
    assert_eq!(none.rows[0].customers, 2);
    let mut o = range();
    o.group_by = "media_source".to_owned();
    let sources = attribution_report(&report_input(), &o);
    let counts: HashMap<&str, i64> = sources
        .rows
        .iter()
        .map(|r| (r.key.as_str(), r.customers))
        .collect();
    assert_eq!(
        counts,
        HashMap::from([("Meta", 3), (APPLE_SEARCH_ADS, 1), ("", 2)])
    );
}

#[test]
fn marks_windows_that_have_not_closed() {
    let mut input = report_input();
    input.now = june() + 10 * DAY;
    let r = attribution_report(&input, &range());
    assert!(r.total.day_7_incomplete);
    assert!(r.total.day_30_incomplete);
    // Nothing after "now" counts.
    assert_eq!(by_key(&r.rows)["Brand"].revenue_to_date, 0.0);
}

#[test]
fn filters_and_segments_a_money_chart_by_campaign() {
    let req = ChartRequest {
        resolution: fr_charts::Resolution::Month,
        range_start: june(),
        range_end: t("2026-07-01"),
        expand: true,
        selectors: HashMap::new(),
        week_start: None,
    };
    let def = chart_def("revenue").unwrap();
    let all = run_chart(def, report_input(), &req, &RunOptions::default());
    assert_eq!(
        all.output.series().unwrap().points[0].values[0],
        Some(169.0)
    );
    let opts = RunOptions {
        filters: vec![ChartFilter::include("campaign", vec!["Spring".into()])],
        ..RunOptions::default()
    };
    let spring = run_chart(def, report_input(), &req, &opts);
    // June revenue: a1 10 + a2 10 + b1 20 - 20 + c1 50 + o1 99 = 169; Spring is a1, a2 and o1.
    assert_eq!(
        spring.output.series().unwrap().points[0].values[0],
        Some(119.0)
    );
    let opts = RunOptions {
        segment: Some("media_source".into()),
        ..RunOptions::default()
    };
    let seg = run_chart(def, report_input(), &req, &opts);
    let segments = seg.segments.unwrap();
    let vals: HashMap<&str, Option<f64>> = segments
        .iter()
        .map(|s| {
            (
                s.id.as_str(),
                s.output.series().unwrap().points[0].values[0],
            )
        })
        .collect();
    assert_eq!(
        vals,
        HashMap::from([
            ("Meta", Some(119.0)),
            (APPLE_SEARCH_ADS, Some(50.0)),
            ("", Some(0.0)),
        ])
    );
    // A customer dimension filters new customers; the values are the same as the chart's.
    let opts = RunOptions {
        filters: vec![ChartFilter::include("media_source", vec![String::new()])],
        ..RunOptions::default()
    };
    let none = run_chart(
        chart_def("customers_new").unwrap(),
        report_input(),
        &req,
        &opts,
    );
    assert_eq!(none.output.series().unwrap().points[0].values[0], Some(2.0));
    assert_eq!(
        dim_values(&report_input(), "media_source"),
        ["Meta", "", APPLE_SEARCH_ADS]
    );
}
