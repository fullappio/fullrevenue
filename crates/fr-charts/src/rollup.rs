//! Daily chart rollups, ported from `packages/core/src/charts/rollup.ts`.
//!
//! Each day's values of the charts whose numbers add up over days or are read at a day's end,
//! computed by the same chart code at day resolution and kept per project and environment, in USD.
//! A request with no filter, no segment and USD is answered from them: flows are summed over the
//! days of each period, snapshots read on the period's last day, and rates rebuilt from their parts.
//! Anything else (filters, segments, other currencies, cohort charts) is computed live.
//!
//! `ROLLUP_VERSION` is a version of the chart code: stored rollups made by other code are rebuilt.
//! The TypeScript build derives it from a hash of the files that compute chart numbers
//! (`scripts/chart-fingerprint.mjs`); the port keeps its own constant and bumps it when the
//! computation changes.

use std::collections::BTreeMap;

use crate::catalog::{ChartDef, MeasureDef, chart_def};
use crate::compute::{ChartOutput, ChartRequest, Frame, Prepared, SeriesPoint, compute_chart};
use crate::model::ChartInput;
use crate::time::{DAY, day_start};

/// One day's stored values: `chart` or `chart:selectorValue` → the measures' values.
pub type RollupDay = BTreeMap<String, Vec<Option<f64>>>;

/// The version of the chart code that produced a rollup.
pub const ROLLUP_VERSION: &str = "6f2a9c1d4e8b3570";

type Get<'a> = &'a dyn Fn(&str, &Row) -> Vec<Option<f64>>;
type Combine = Box<dyn Fn(&[Row], (i64, i64), Get<'_>) -> Vec<Option<f64>> + Send + Sync>;

#[derive(Clone)]
struct Row {
    day: i64,
    data: RollupDay,
}

enum Agg {
    Sum,
    Stock,
    Custom(Combine),
}

struct RollupChart {
    name: &'static str,
    selector: Option<&'static str>,
    agg: Agg,
}

fn rate(a: f64, b: f64) -> Option<f64> {
    if b > 0.0 { Some((a / b) * 100.0) } else { None }
}

fn sum_at(rows: &[Row], key: &str, i: usize, get: Get<'_>) -> f64 {
    rows.iter()
        .map(|r| get(key, r).get(i).copied().flatten().unwrap_or(0.0))
        .sum()
}

fn rollup_charts() -> &'static [RollupChart] {
    use std::sync::OnceLock;
    static CHARTS: OnceLock<Vec<RollupChart>> = OnceLock::new();
    CHARTS.get_or_init(|| {
        vec![
            RollupChart {
                name: "revenue",
                selector: Some("revenue_type"),
                agg: Agg::Sum,
            },
            RollupChart {
                name: "mrr",
                selector: None,
                agg: Agg::Stock,
            },
            RollupChart {
                name: "arr",
                selector: None,
                agg: Agg::Stock,
            },
            RollupChart {
                name: "mrr_movement",
                selector: None,
                agg: Agg::Sum,
            },
            RollupChart {
                name: "non-subscription_purchases",
                selector: None,
                agg: Agg::Sum,
            },
            RollupChart {
                name: "ad_revenue",
                selector: None,
                agg: Agg::Sum,
            },
            RollupChart {
                name: "ad_impressions",
                selector: None,
                agg: Agg::Sum,
            },
            RollupChart {
                name: "ad_clicks",
                selector: None,
                agg: Agg::Sum,
            },
            RollupChart {
                name: "actives",
                selector: None,
                agg: Agg::Stock,
            },
            RollupChart {
                name: "actives_movement",
                selector: None,
                agg: Agg::Sum,
            },
            RollupChart {
                name: "actives_new",
                selector: None,
                agg: Agg::Sum,
            },
            RollupChart {
                name: "subscription_status",
                selector: Some("status_measure"),
                agg: Agg::Stock,
            },
            RollupChart {
                name: "trials",
                selector: None,
                agg: Agg::Stock,
            },
            RollupChart {
                name: "trials_movement",
                selector: None,
                agg: Agg::Sum,
            },
            RollupChart {
                name: "trials_new",
                selector: None,
                agg: Agg::Sum,
            },
            RollupChart {
                name: "customers_new",
                selector: None,
                agg: Agg::Sum,
            },
            RollupChart {
                name: "refunds",
                selector: None,
                agg: Agg::Sum,
            },
            // Rates: their parts add up; the rate is computed again from the sums.
            RollupChart {
                name: "refund_rate",
                selector: None,
                agg: Agg::Custom(Box::new(|rows, _w, g| {
                    let paid = sum_at(rows, "refund_rate", 1, g);
                    let refunded = sum_at(rows, "refund_rate", 2, g);
                    vec![rate(refunded, paid), Some(paid), Some(refunded)]
                })),
            },
            RollupChart {
                name: "churn",
                selector: None,
                agg: Agg::Custom(Box::new(|rows, w, g| {
                    // Actives at the start of the period are the first day's; churned subscriptions
                    // add up.
                    let first = rows.iter().find(|r| r.day == day_start(w.0));
                    let at_start = first
                        .map(|f| g("churn", f).get(1).copied().flatten().unwrap_or(0.0))
                        .unwrap_or(0.0);
                    let churned = sum_at(rows, "churn", 2, g);
                    vec![rate(churned, at_start), Some(at_start), Some(churned)]
                })),
            },
            RollupChart {
                name: "ad_rpm",
                selector: None,
                agg: Agg::Custom(Box::new(|rows, _w, g| {
                    let rev = sum_at(rows, "ad_rpm", 1, g);
                    let imp = sum_at(rows, "ad_rpm", 2, g);
                    vec![
                        if imp > 0.0 {
                            Some((rev / imp) * 1000.0)
                        } else {
                            None
                        },
                        Some(rev),
                        Some(imp),
                    ]
                })),
            },
            RollupChart {
                name: "ad_fill_rate",
                selector: None,
                agg: Agg::Custom(Box::new(|rows, _w, g| {
                    let total = sum_at(rows, "ad_fill_rate", 1, g);
                    let loaded = sum_at(rows, "ad_fill_rate", 2, g);
                    vec![rate(loaded, total), Some(total), Some(loaded)]
                })),
            },
            RollupChart {
                name: "ad_ctr",
                selector: None,
                agg: Agg::Custom(Box::new(|rows, _w, g| {
                    let clicks = sum_at(rows, "ad_ctr", 1, g);
                    let imp = sum_at(rows, "ad_ctr", 2, g);
                    vec![rate(clicks, imp), Some(clicks), Some(imp)]
                })),
            },
            // A day's value is that day's customers with ad revenue; a period's is their sum over
            // its days ÷ the number of days.
            RollupChart {
                name: "ad_monetized_customers",
                selector: None,
                agg: Agg::Custom(Box::new(|rows, w, g| {
                    if w.1 > w.0 {
                        let days = (1.0_f64).max(((w.1 - w.0) as f64 / DAY as f64).ceil());
                        vec![Some(sum_at(rows, "ad_monetized_customers", 0, g) / days)]
                    } else {
                        vec![None]
                    }
                })),
            },
            // Ad revenue ÷ daily ad users, both summed over the period's days.
            RollupChart {
                name: "ad_arpdau",
                selector: None,
                agg: Agg::Custom(Box::new(|rows, _w, g| {
                    let rev = sum_at(rows, "ad_revenue", 0, g);
                    let dau = sum_at(rows, "ad_monetized_customers", 0, g);
                    vec![if dau > 0.0 { Some(rev / dau) } else { None }]
                })),
            },
        ]
    })
}

fn by_name(name: &str) -> Option<&'static RollupChart> {
    rollup_charts().iter().find(|c| c.name == name)
}

/// The charts kept in rollups.
pub fn rollup_charts_names() -> Vec<&'static str> {
    rollup_charts().iter().map(|c| c.name).collect()
}

pub fn is_rollup_chart(name: &str) -> bool {
    by_name(name).is_some()
}

/// `ROLLUP_CHARTS`.
pub fn rollup_charts_list() -> &'static [&'static str] {
    pub const ROLLUP_CHARTS: [&str; 24] = [
        "revenue",
        "mrr",
        "arr",
        "mrr_movement",
        "non-subscription_purchases",
        "ad_revenue",
        "ad_impressions",
        "ad_clicks",
        "actives",
        "actives_movement",
        "actives_new",
        "subscription_status",
        "trials",
        "trials_movement",
        "trials_new",
        "customers_new",
        "refunds",
        "refund_rate",
        "churn",
        "ad_rpm",
        "ad_fill_rate",
        "ad_ctr",
        "ad_monetized_customers",
        "ad_arpdau",
    ];
    &ROLLUP_CHARTS
}

fn key_of(c: &RollupChart, sel: &std::collections::HashMap<String, String>) -> String {
    match c.selector {
        Some(selector) => format!(
            "{}:{}",
            c.name,
            sel.get(selector).map(String::as_str).unwrap_or("")
        ),
        None => c.name.to_owned(),
    }
}

fn defaults(def: &ChartDef) -> std::collections::HashMap<String, String> {
    def.selectors
        .iter()
        .map(|s| (s.id.clone(), s.default.clone()))
        .collect()
}

/// The first day with purchases, lifecycle or SDK events (`activity`), and the first day any
/// customer was seen (`customers`), as UTC day starts. Before the first activity day only New
/// Customers can have a value.
pub fn first_days(input: &ChartInput) -> (Option<i64>, Option<i64>) {
    let mut a = i64::MAX;
    let mut c = i64::MAX;
    for x in &input.txs {
        a = a.min(x.at);
    }
    for e in &input.sdk_events {
        a = a.min(e.at);
    }
    for e in &input.lifecycle {
        a = a.min(e.at);
    }
    for x in &input.customers {
        c = c.min(x.first_seen);
    }
    (
        if a != i64::MAX {
            Some(day_start(a))
        } else {
            None
        },
        if c != i64::MAX {
            Some(day_start(c))
        } else {
            None
        },
    )
}

/// The first day with any data.
pub fn first_data_day(input: &ChartInput) -> Option<i64> {
    let (activity, customers) = first_days(input);
    [activity, customers].into_iter().flatten().min()
}

/// A day whose every value is 0 or empty: not stored, since a missing day reads as one.
pub fn is_empty_day(d: &RollupDay) -> bool {
    d.values()
        .all(|v| v.iter().all(|x| x.is_none() || *x == Some(0.0)))
}

/// `addRollupDays` (revenuedot/revenuedot#146): adds one group of customers' days (their
/// [`compute_rollup_days`]) into `acc`. Every stored value is a sum over customers (amounts, counts,
/// a rate's parts), so the days of disjoint groups add up to the days of all of them; a rate itself
/// is computed again from its summed parts by [`finish_rollup_days`]. Empty days are skipped.
pub fn add_rollup_days(acc: &mut BTreeMap<i64, RollupDay>, part: BTreeMap<i64, RollupDay>) {
    for (day, data) in part {
        if is_empty_day(&data) {
            continue;
        }
        let Some(into) = acc.get_mut(&day) else {
            acc.insert(day, data);
            continue;
        };
        for (key, values) in data {
            let Some(sum) = into.get_mut(&key) else {
                into.insert(key, values);
                continue;
            };
            let len = sum.len().max(values.len());
            sum.resize(len, None);
            for (i, slot) in sum.iter_mut().enumerate() {
                let y = values.get(i).copied().flatten();
                *slot = match (*slot, y) {
                    (None, None) => None,
                    (x, y) => Some(x.unwrap_or(0.0) + y.unwrap_or(0.0)),
                };
            }
        }
    }
}

/// `finishRollupDays`: each day's rate charts again from their summed parts (after
/// [`add_rollup_days`]), as one computation over every customer gives them.
pub fn finish_rollup_days(acc: &mut BTreeMap<i64, RollupDay>) {
    let get = |chart: &str, r: &Row| -> Vec<Option<f64>> {
        r.data
            .get(chart)
            .cloned()
            .unwrap_or_else(|| vec![Some(0.0); 3])
    };
    for (day, data) in acc.iter_mut() {
        let row = Row {
            day: *day,
            data: data.clone(),
        };
        for c in rollup_charts() {
            if let Agg::Custom(combine) = &c.agg
                && data.contains_key(c.name)
            {
                let values = combine(std::slice::from_ref(&row), (*day, *day + DAY), &get);
                data.insert(c.name.to_owned(), values);
            }
        }
    }
}

/// New Customers per day in `[from, to)`, from each customer's cohort date as the chart counts
/// them (days with none left out).
pub fn new_customer_days(prepared: &Prepared, from: i64, to: i64) -> BTreeMap<i64, i64> {
    let mut nc: BTreeMap<i64, i64> = BTreeMap::new();
    for (_, t) in prepared.cohort_date() {
        if *t >= from && *t < to && *t <= prepared.now() {
            *nc.entry(day_start(*t)).or_default() += 1;
        }
    }
    nc
}

/// Computes the rollup of every day in `[from, to)` (UTC day starts) from the project's rows, with
/// every selector value of the charts that have one. The current day holds its values up to
/// `input.now`.
pub fn compute_rollup_days(input: &ChartInput, from: i64, to: i64) -> BTreeMap<i64, RollupDay> {
    let prepared = Prepared::new(input.clone());
    compute_rollup_days_with(input, from, to, &prepared)
}

pub fn compute_rollup_days_with(
    input: &ChartInput,
    from: i64,
    to: i64,
    prepared: &Prepared,
) -> BTreeMap<i64, RollupDay> {
    let mut out: BTreeMap<i64, RollupDay> = BTreeMap::new();
    if to <= from {
        return out;
    }
    let mut d = from;
    while d < to {
        out.insert(d, RollupDay::new());
        d += DAY;
    }
    for (day, n) in new_customer_days(prepared, from, to) {
        if let Some(entry) = out.get_mut(&day) {
            entry.insert("customers_new".to_owned(), vec![Some(n as f64)]);
        }
    }
    for v in out.values_mut() {
        v.entry("customers_new".to_owned())
            .or_insert_with(|| vec![Some(0.0)]);
    }
    // Every other chart from the first day with purchases, lifecycle or SDK events: before it they
    // are all zero.
    let first = from.max(first_days(input).0.unwrap_or(to));
    if first >= to {
        return out;
    }
    let req = ChartRequest {
        resolution: crate::time::Resolution::Day,
        range_start: first,
        range_end: to,
        expand: false,
        selectors: std::collections::HashMap::new(),
        week_start: None,
    };
    let frame = Frame::with_max(
        req,
        input.now,
        (((to - first) as f64 / DAY as f64).ceil() as usize) + 1,
    );
    for c in rollup_charts() {
        if c.name == "customers_new" {
            continue;
        }
        let Some(def) = chart_def(c.name) else {
            continue;
        };
        let values: Vec<Option<String>> = match c.selector {
            Some(selector) => def
                .selectors
                .iter()
                .find(|s| s.id == selector)
                .map(|s| s.options.iter().map(|o| Some(o.id.clone())).collect())
                .unwrap_or_else(|| vec![None]),
            None => vec![None],
        };
        for v in values {
            let mut sel = defaults(def);
            if let (Some(selector), Some(v)) = (c.selector, &v) {
                sel.insert(selector.to_owned(), v.clone());
            }
            let o = compute_chart(def, prepared, &frame, &sel);
            let ChartOutput::Series(series) = o else {
                continue;
            };
            for p in &series.points {
                if let Some(day) = out.get_mut(&p.start) {
                    day.insert(key_of(c, &sel), p.values.clone());
                }
            }
        }
    }
    out
}

/// The stored keys a chart reads for these selectors (ARPDAU reads Ad Revenue and Ad Monetized
/// Customers).
pub fn rollup_keys(
    def: &ChartDef,
    selectors: &std::collections::HashMap<String, String>,
) -> Vec<String> {
    let Some(c) = by_name(&def.name) else {
        return Vec::new();
    };
    let mut sel = defaults(def);
    for (k, v) in selectors {
        sel.insert(k.clone(), v.clone());
    }
    if def.name == "ad_arpdau" {
        vec!["ad_revenue".to_owned(), "ad_monetized_customers".to_owned()]
    } else {
        vec![key_of(c, &sel)]
    }
}

/// An empty input: the measures a chart reports for its selectors, without rows.
fn empty(now: i64) -> ChartInput {
    ChartInput::empty(now)
}

/// A chart's output from stored days, or `None` when the rollups cannot answer it (not a rollup
/// chart). `days` must hold every day the request's periods touch that has data; a missing day
/// counts as a day without data.
pub fn chart_from_rollup(
    def: &ChartDef,
    req: &ChartRequest,
    now: i64,
    days: &BTreeMap<i64, RollupDay>,
) -> Option<ChartOutput> {
    let c = by_name(&def.name)?;
    let sel = def.merged_selectors(&req.selectors);
    let frame = Frame::new(req.clone(), now);
    // Periods that start after now have no days yet (Churn reads the actives at a future start):
    // computed live.
    if frame.buckets.iter().any(|b| b.start > now) {
        return None;
    }
    // The measures (and names) exactly as the live computation reports them for these selectors.
    let shape_req = ChartRequest {
        resolution: req.resolution,
        range_start: req.range_start,
        range_end: req.range_start + DAY,
        expand: req.expand,
        selectors: req.selectors.clone(),
        week_start: req.week_start,
    };
    let shape = compute_chart(
        def,
        &Prepared::new(empty(now)),
        &Frame::new(shape_req, now),
        &sel,
    );
    let measures: Vec<MeasureDef> = match shape {
        ChartOutput::Series(s) => s.measures,
        ChartOutput::Cohort(_) => return None,
    };
    let zero = |n: usize| vec![Some(0.0); n];
    let get = |chart: &str, r: &Row| -> Vec<Option<f64>> {
        let cc = by_name(chart).expect("a rollup chart");
        match r.data.get(&key_of(cc, &sel)) {
            Some(v) => v.clone(),
            None => zero(if chart == def.name { measures.len() } else { 3 }),
        }
    };
    let days_in = |(a, b): (i64, i64)| -> Vec<Row> {
        let mut rows = Vec::new();
        let mut d = day_start(a);
        while d < b {
            rows.push(Row {
                day: d,
                data: days.get(&d).cloned().unwrap_or_default(),
            });
            d += DAY;
        }
        rows
    };
    let points: Vec<SeriesPoint> = frame
        .buckets
        .iter()
        .map(|b| match &c.agg {
            Agg::Stock => {
                let day = day_start(frame.snapshot(*b));
                let values = get(
                    &def.name,
                    &Row {
                        day,
                        data: days.get(&day).cloned().unwrap_or_default(),
                    },
                );
                SeriesPoint {
                    start: b.start,
                    values,
                    incomplete: frame.stock_incomplete(*b),
                }
            }
            Agg::Sum => {
                let w = frame.window(*b);
                let rows = if w.1 > w.0 { days_in(w) } else { Vec::new() };
                let values = measures
                    .iter()
                    .enumerate()
                    .map(|(i, _)| {
                        rows.iter()
                            .map(|r| get(&def.name, r).get(i).copied().flatten().unwrap_or(0.0))
                            .sum()
                    })
                    .map(Some)
                    .collect();
                SeriesPoint {
                    start: b.start,
                    values,
                    incomplete: frame.clipped(*b),
                }
            }
            Agg::Custom(combine) => {
                let w = frame.window(*b);
                let rows = if w.1 > w.0 { days_in(w) } else { Vec::new() };
                SeriesPoint {
                    start: b.start,
                    values: combine(&rows, w, &get),
                    incomplete: frame.clipped(*b),
                }
            }
        })
        .collect();
    Some(ChartOutput::Series(crate::compute::SeriesOutput {
        measures,
        points,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_public_list_matches_the_chart_table() {
        let names: Vec<&str> = rollup_charts().iter().map(|c| c.name).collect();
        assert_eq!(names, rollup_charts_list());
    }
}
