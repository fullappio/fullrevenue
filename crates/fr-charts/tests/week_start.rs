//! Port of `packages/core/test/charts-week-start.test.ts`: weekly chart buckets that start on the
//! viewer's day (Account settings → Date and region).

mod support;

use fr_charts::{
    ChartInput, ChartRequest, Resolution, RunOptions, buckets, chart_def, floor_to, run_chart,
};
use support::{t, tx};

fn day(ts: i64) -> String {
    fr_charts::iso_day(ts)
}

#[test]
fn floors_to_the_chosen_first_day_monday_stays_the_default() {
    // Wednesday 2026-09-30.
    let wed = t("2026-09-30") + 15 * 3_600_000;
    assert_eq!(day(floor_to(wed, Resolution::Week, 1)), "2026-09-28");
    assert_eq!(day(floor_to(wed, Resolution::Week, 1)), "2026-09-28");
    assert_eq!(day(floor_to(wed, Resolution::Week, 0)), "2026-09-27");
    assert_eq!(day(floor_to(wed, Resolution::Week, 6)), "2026-09-26");
    assert_eq!(day(floor_to(wed, Resolution::Week, 3)), "2026-09-30");
    assert_eq!(day(floor_to(wed, Resolution::Week, 4)), "2026-09-24");
    // Other resolutions ignore it.
    assert_eq!(day(floor_to(wed, Resolution::Month, 0)), "2026-09-01");
}

#[test]
fn buckets_start_on_that_day() {
    let sun: Vec<String> = buckets(
        t("2026-09-01"),
        t("2026-09-15"),
        Resolution::Week,
        usize::MAX,
        0,
    )
    .iter()
    .map(|b| day(b.start))
    .collect();
    assert_eq!(sun, ["2026-08-30", "2026-09-06", "2026-09-13"]);
    let mon: Vec<String> = buckets(
        t("2026-09-01"),
        t("2026-09-15"),
        Resolution::Week,
        usize::MAX,
        1,
    )
    .iter()
    .map(|b| day(b.start))
    .collect();
    assert_eq!(mon, ["2026-08-31", "2026-09-07", "2026-09-14"]);
}

fn tx_one(id: &str, at: &str, usd: f64) -> fr_charts::ChartTx {
    tx(
        id,
        "coins",
        "one_time",
        at,
        None,
        usd,
        serde_json::json!({ "storeTransactionId": id }),
    )
}

#[test]
fn a_weekly_revenue_chart_groups_purchases_by_the_chosen_week() {
    let txs = vec![
        tx_one("a", "2026-09-13", 10.0),
        tx_one("b", "2026-09-14", 20.0),
        tx_one("c", "2026-09-20", 40.0),
    ];
    let customers: Vec<serde_json::Value> = ["a", "b", "c"]
        .iter()
        .map(|id| {
            serde_json::json!({
                "id": id, "firstSeen": t("2026-09-13"), "country": "US",
                "platform": "iOS", "appVersion": "1",
            })
        })
        .collect();
    let input: ChartInput = serde_json::from_value(serde_json::json!({
        "now": t("2026-09-30"),
        "txs": txs,
        "customers": customers,
        "products": [{ "appId": "ios", "storeIdentifier": "coins", "type": "consumable", "duration": null }],
        "subStates": [], "lifecycle": [], "sdkEvents": [], "refundEvents": [], "activity": [],
    }))
    .unwrap();
    let run = |week_start: Option<i64>| {
        let r = ChartRequest {
            resolution: Resolution::Week,
            range_start: t("2026-09-13"),
            range_end: t("2026-09-27"),
            expand: true,
            selectors: Default::default(),
            week_start,
        };
        let o = run_chart(
            chart_def("revenue").unwrap(),
            input.clone(),
            &r,
            &RunOptions::default(),
        )
        .output;
        o.series()
            .unwrap()
            .points
            .iter()
            .map(|p| (day(p.start), p.values[0].unwrap()))
            .collect::<Vec<_>>()
    };
    // Sunday weeks: Sep 13 (a, b) and Sep 20 (c).
    assert_eq!(
        run(Some(0)),
        vec![
            ("2026-09-13".to_owned(), 30.0),
            ("2026-09-20".to_owned(), 40.0)
        ]
    );
    // Monday weeks: Sep 7 (a), Sep 14 (b, c), Sep 21 (nothing).
    assert_eq!(
        run(Some(1)),
        vec![
            ("2026-09-07".to_owned(), 10.0),
            ("2026-09-14".to_owned(), 60.0),
            ("2026-09-21".to_owned(), 0.0),
        ]
    );
}
