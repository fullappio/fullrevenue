//! The customers behind a chart (the Customers tab under every chart), ported from
//! `packages/core/src/charts/contributors.ts`.
//!
//! Each chart lists the customers its numbers come from, read from the same prepared rows and
//! helpers as the chart (`compute.rs`), with each customer's share of one of the chart's measures.
//! Those values add up to the chart: over the range for flows and cohorts (`sum: "total"`), at the
//! last period for snapshots (`sum: "last"`).

use std::collections::{HashMap, HashSet};

use crate::catalog::{ChartDef, MeasureDef, Unit};
use crate::compute::{
    Category, ChartRequest, Frame, Move, Pair, Prepared, Trial, cohort_members, conversion_days,
    is_conversion_kind, is_paid_kind, last_opt_out, lifetime_days, once_per_customer,
    paid_in_window, pairs, revenue_in, revenue_type_factor, selector_days, trial_starters,
    window_end, within,
};
use crate::model::{ChartInput, ChartTx, LifecycleType, MoveType, Period, RefundEventKind, TxKind};
use crate::run::{ChartFilter, RunOptions, restrict, run_chart};
use crate::time::{DAY, day_start};

/// One customer's part of a chart.
#[derive(Debug, Clone, PartialEq)]
pub struct Contributor {
    pub customer_id: String,
    /// The customer's latest contribution in the range (ms): a purchase, a paid start, the cohort
    /// date …
    pub at: i64,
    /// Their part of `measure` (see [`Sum`]). 0 for customers who contributed to an earlier
    /// snapshot only.
    pub value: f64,
    pub store: Option<String>,
    pub product_id: Option<String>,
    /// The segment's value when the chart is segmented ("Other" rows have `segment_other`).
    pub segment: Option<String>,
    pub segment_other: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sum {
    Total,
    Last,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContributorsResult {
    pub measure: Option<MeasureDef>,
    pub sum: Sum,
    /// What `at` is, in the chart's words: "Purchased", "First seen", "Trial started" …
    pub date_label: String,
    pub rows: Vec<Contributor>,
    /// The part of the chart that belongs to no customer: ad events from app user ids the server
    /// never saw (`sum: "total"`).
    pub unattributed: f64,
}

#[derive(Default)]
struct Acc {
    rows: Vec<Contributor>,
    index: HashMap<String, usize>,
    unattributed: f64,
}

impl Acc {
    fn add(
        &mut self,
        customer_id: Option<&str>,
        at: i64,
        value: f64,
        store: Option<&str>,
        product_id: Option<&str>,
    ) {
        let Some(customer_id) = customer_id else {
            self.unattributed += value;
            return;
        };
        let names =
            store.is_some_and(|s| !s.is_empty()) || product_id.is_some_and(|p| !p.is_empty());
        match self.index.get(customer_id).copied() {
            None => {
                self.index.insert(customer_id.to_owned(), self.rows.len());
                self.rows.push(Contributor {
                    customer_id: customer_id.to_owned(),
                    at,
                    value,
                    store: store.map(str::to_owned),
                    product_id: product_id.map(str::to_owned),
                    segment: None,
                    segment_other: false,
                });
            }
            Some(i) => {
                let c = &mut self.rows[i];
                c.value += value;
                // The latest contribution names the store and product; rows without one (ad
                // events, cohorts) keep the earlier one.
                if at >= c.at {
                    c.at = at;
                    if names {
                        c.store = store.map(str::to_owned);
                        c.product_id = product_id.map(str::to_owned);
                    }
                } else if c.store.is_none() && c.product_id.is_none() {
                    c.store = store.map(str::to_owned);
                    c.product_id = product_id.map(str::to_owned);
                }
            }
        }
    }
}

fn synthetic(id: &str, display_name: &str, unit: Unit, description: &str) -> MeasureDef {
    MeasureDef {
        id: id.to_owned(),
        display_name: display_name.to_owned(),
        description: description.to_owned(),
        unit,
        decimal_precision: if unit == Unit::Dollar { 2 } else { 0 },
        chartable: false,
        tabulable: true,
        flow: true,
    }
}

fn by_id(def: &ChartDef, id: &str) -> Option<MeasureDef> {
    def.measures.iter().find(|m| m.id == id).cloned()
}

fn ad_measure(name: &str) -> Option<MeasureDef> {
    let def = crate::catalog::chart_def(name)?;
    match name {
        "ad_revenue" | "ad_rpm" => by_id(def, "ad_revenue"),
        "ad_arpdau" => Some(synthetic(
            "ad_revenue",
            "Ad Revenue",
            Unit::Dollar,
            "Ad revenue the SDK reported for the customer.",
        )),
        "ad_impressions" => by_id(def, "impressions"),
        "ad_clicks" | "ad_ctr" => by_id(def, "clicks"),
        "ad_fill_rate" => by_id(def, "requests"),
        "ad_monetized_customers" => Some(synthetic(
            "monetized_days",
            "Monetized Days",
            Unit::Count,
            "Days with at least one ad revenue event. The chart's value for a period is the sum of these over its days, divided by the number of days.",
        )),
        _ => None,
    }
}

/// The measure a chart's Customers tab shows, and what its values add up to.
pub fn contributors_measure(
    def: &ChartDef,
    selectors: &HashMap<String, String>,
) -> (Option<MeasureDef>, Sum, String) {
    let sel = def.merged_selectors(selectors);
    let total = Sum::Total;
    let last = Sum::Last;
    match def.name.as_str() {
        "revenue" => {
            let mut m = def.measures.first().cloned();
            if let Some(t) = sel.get("revenue_type").map(String::as_str)
                && t != "revenue"
                && let Some(first) = m.as_mut()
            {
                first.display_name = if t == "proceeds" {
                    "Proceeds".to_owned()
                } else {
                    "Revenue (net of taxes)".to_owned()
                };
            }
            (m, total, "Latest purchase".to_owned())
        }
        "mrr" => (by_id(def, "mrr"), last, "Paid start".to_owned()),
        "arr" => (by_id(def, "arr"), last, "Paid start".to_owned()),
        "actives" => (by_id(def, "actives"), last, "Paid start".to_owned()),
        "trials" => (by_id(def, "trials"), last, "Trial started".to_owned()),
        "subscription_status" => {
            let what = sel
                .get("status_measure")
                .map(String::as_str)
                .unwrap_or("actives");
            let measure = match what {
                "mrr" => synthetic(
                    "mrr",
                    "MRR",
                    Unit::Dollar,
                    "Monthly value at the end of the last period.",
                ),
                "arr" => synthetic(
                    "arr",
                    "ARR",
                    Unit::Dollar,
                    "MRR × 12 at the end of the last period.",
                ),
                "trials" => synthetic(
                    "trials",
                    "Active Trials",
                    Unit::Count,
                    "Trials at the end of the last period.",
                ),
                _ => synthetic(
                    "actives",
                    "Active Subscriptions",
                    Unit::Count,
                    "Paid subscriptions at the end of the last period.",
                ),
            };
            (
                Some(measure),
                last,
                if what == "trials" {
                    "Trial started".to_owned()
                } else {
                    "Paid start".to_owned()
                },
            )
        }
        "mrr_movement" | "actives_movement" | "trials_movement" => {
            (by_id(def, "movement"), total, "Latest change".to_owned())
        }
        "actives_new" => (by_id(def, "new_paid"), total, "Paid start".to_owned()),
        "churn" => (by_id(def, "churned_actives"), total, "Ended".to_owned()),
        "non-subscription_purchases" => (by_id(def, "purchases"), total, "Purchased".to_owned()),
        "refund_rate" => (by_id(def, "transactions"), total, "Purchased".to_owned()),
        "refunds" => (by_id(def, "refunded_revenue"), total, "Refunded".to_owned()),
        "refund_request" => (by_id(def, "requests"), total, "Requested".to_owned()),
        "play_store_cancel_reasons" => (
            Some(synthetic(
                "cancellations",
                "Cancellations",
                Unit::Count,
                "Google Play subscriptions whose auto-renew was turned off in the period.",
            )),
            total,
            "Cancelled".to_owned(),
        ),
        "customer_center_survey_responses" => (
            Some(synthetic(
                "responses",
                "Responses",
                Unit::Count,
                "Survey answers in the period.",
            )),
            total,
            "Answered".to_owned(),
        ),
        "app_store_save_outcomes" => (None, total, "Saved".to_owned()),
        "trials_new" => (by_id(def, "new_trials"), total, "Trial started".to_owned()),
        "customers_new" => (by_id(def, "new_customers"), total, "First seen".to_owned()),
        "customers_active" => (
            by_id(def, "active_customers"),
            total,
            "Last active".to_owned(),
        ),
        "initial_conversion" => (
            by_id(def, "initial_conversions"),
            total,
            "First seen".to_owned(),
        ),
        "conversion_to_paying" => (
            by_id(def, "paying_customers"),
            total,
            "First seen".to_owned(),
        ),
        "trial_conversion" => (by_id(def, "trials_started"), total, "First seen".to_owned()),
        "ltv_per_customer" | "ltv_per_paying_customer" => {
            (by_id(def, "revenue"), total, "First seen".to_owned())
        }
        "paywall_encounter" => (by_id(def, "customers"), total, "First seen".to_owned()),
        "trial_conversion_rate" => (by_id(def, "conversions"), total, "Trial started".to_owned()),
        "trial_cancellation" => (
            by_id(def, "cancellations"),
            total,
            "Trial started".to_owned(),
        ),
        "paywall_conversion" => (
            by_id(def, "initial_conversions"),
            total,
            "First paywall view".to_owned(),
        ),
        "paywall_ltv" => (
            by_id(def, "revenue"),
            total,
            "First paywall view".to_owned(),
        ),
        "paywall_abandonment" => (
            by_id(def, "viewers"),
            total,
            "First paywall view".to_owned(),
        ),
        "subscription_retention" => (
            Some(synthetic(
                "subscriptions",
                "Subscriptions",
                Unit::Count,
                "New paid subscriptions in the cohort.",
            )),
            total,
            "Paid start".to_owned(),
        ),
        "cohort_explorer" | "prediction_explorer" => {
            let how = sel
                .get("cohorting_date")
                .map(String::as_str)
                .unwrap_or("new_customers");
            let (label, date_label) = match how {
                "initial_conversions" => ("Initial Conversions", "Initial conversion"),
                "new_paying_customers" => ("New Paying Customers", "First payment"),
                _ => ("New Customers", "First seen"),
            };
            (
                Some(synthetic(
                    "customers",
                    label,
                    Unit::Count,
                    "Customers in the cohort.",
                )),
                total,
                date_label.to_owned(),
            )
        }
        name if AD_TYPES.iter().any(|(c, _)| *c == name) => {
            (ad_measure(name), total, "Latest ad event".to_owned())
        }
        _ => (None, total, String::new()),
    }
}

const AD_TYPES: [(&str, &[&str]); 8] = [
    ("ad_revenue", &["rc_ads_ad_revenue"]),
    ("ad_monetized_customers", &["rc_ads_ad_revenue"]),
    ("ad_arpdau", &["rc_ads_ad_revenue"]),
    ("ad_rpm", &["rc_ads_ad_revenue", "rc_ads_ad_displayed"]),
    ("ad_impressions", &["rc_ads_ad_displayed"]),
    ("ad_clicks", &["rc_ads_ad_opened"]),
    ("ad_ctr", &["rc_ads_ad_displayed", "rc_ads_ad_opened"]),
    (
        "ad_fill_rate",
        &["rc_ads_ad_loaded", "rc_ads_ad_failed_to_load"],
    ),
];

fn ad_value(chart: &str, kind: &str, revenue: f64) -> f64 {
    match chart {
        "ad_impressions" => 1.0,
        "ad_clicks" | "ad_ctr" => f64::from(kind == "rc_ads_ad_opened"),
        "ad_fill_rate" => 1.0,
        _ => {
            if kind == "rc_ads_ad_revenue" {
                revenue
            } else {
                0.0
            }
        }
    }
}

type RunFn = Box<dyn Fn(&Prepared, &Frame, &HashMap<String, String>, &mut Acc) + Send + Sync>;

/// Whether a chart lists its customers (every chart in the catalog does; App Store Save Outcomes
/// lists none).
pub fn has_contributors(name: &str) -> bool {
    crate::catalog::chart_def(name).is_some() && (spec_for(name).is_some())
}

fn windows(f: &Frame) -> Vec<(i64, i64)> {
    f.buckets.iter().map(|b| f.window(*b)).collect()
}

/// Stock charts: every subscription that gives access (paid, or a trial) at the end of a period;
/// values at the last one.
fn snapshot(d: &Prepared, f: &Frame, a: &mut Acc, trial: bool, value: &dyn Fn(&Period) -> f64) {
    let ats: Vec<i64> = f.buckets.iter().map(|b| f.snapshot(*b)).collect();
    let last = ats.len().saturating_sub(1);
    for (si, s) in d.subs().iter().enumerate() {
        let mut v = 0.0;
        let mut hit = false;
        for (i, &at) in ats.iter().enumerate() {
            let p = if trial {
                d.trial_at(si, at)
            } else {
                d.paid_at(si, at)
            };
            if let Some(p) = p {
                hit = true;
                if i == last {
                    v += value(p);
                }
            }
        }
        if hit {
            let at = if trial { s.trial_start } else { s.paid_start }.unwrap_or(s.start);
            a.add(
                Some(&s.customer_id),
                at,
                v,
                Some(&s.store),
                Some(&s.product_id),
            );
        }
    }
}

/// New customers by cohort date, each once per period their cohort date falls in.
fn cohort_customers(d: &Prepared, f: &Frame, each: &mut dyn FnMut(&str, i64)) {
    let mut sorted: Vec<(String, i64)> = d.cohort_date().to_vec();
    sorted.sort_by_key(|x| x.1);
    for w in windows(f) {
        for (id, at) in within(&sorted, |x| x.1, w.0, w.1) {
            each(id, *at);
        }
    }
}

fn cohort<F>(value: F) -> RunFn
where
    F: Fn(&Prepared, &str, i64, &HashMap<String, String>) -> f64 + Send + Sync + 'static,
{
    Box::new(move |d, f, sel, a| {
        cohort_customers(d, f, &mut |id, at| {
            a.add(Some(id), at, value(d, id, at, sel), None, None);
        });
    })
}

/// Customers by their first trial start in each period (Trial Conversion Rate, Trial Cancellation
/// Rate).
fn trial_cohort(d: &Prepared, f: &Frame, each: &mut dyn FnMut(usize, &[usize])) {
    let mut all = trial_starters(d);
    all.sort_by_key(|x| x.at);
    for w in windows(f) {
        let subs: Vec<usize> = within(&all, |m| m.at, w.0, w.1)
            .iter()
            .map(|m| m.item)
            .collect();
        let mut by_customer: HashMap<&str, Vec<usize>> = HashMap::new();
        for &si in &subs {
            by_customer
                .entry(d.sub(si).customer_id.as_str())
                .or_default()
                .push(si);
        }
        for si in once_per_customer(d, &subs) {
            let mine = by_customer
                .get(d.sub(si).customer_id.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            each(si, mine);
        }
    }
}

/// Customer–paywall pairs by first impression (the paywall charts).
fn paywall_pairs(d: &Prepared, f: &Frame, each: &mut dyn FnMut(&Pair)) {
    let mut all = pairs(d);
    all.sort_by_key(|p| p.first);
    for w in windows(f) {
        for p in within(&all, |p| p.first, w.0, w.1) {
            each(p);
        }
    }
}

fn spec_for(name: &str) -> Option<RunFn> {
    let spec: RunFn = match name {
        "revenue" => Box::new(
            |d: &Prepared, f: &Frame, sel: &HashMap<String, String>, a: &mut Acc| {
                for w in windows(f) {
                    for t in within(d.txs_by_time(), |t| t.at, w.0, w.1) {
                        if t.kind != TxKind::Trial {
                            let factor =
                                revenue_type_factor(t, sel.get("revenue_type").map(String::as_str));
                            a.add(
                                Some(&t.customer_id),
                                t.at,
                                d.money(t) * factor,
                                Some(&t.store),
                                Some(&t.product_id),
                            );
                        }
                    }
                    if d.ad_revenue_ok() {
                        for e in within(d.sdk_by_time(), |e| e.at, w.0, w.1) {
                            if e.kind == "rc_ads_ad_revenue" {
                                a.add(
                                    e.customer_id.as_deref(),
                                    e.at,
                                    e.revenue_usd.unwrap_or(0.0) * (d.input.fx)(e.at),
                                    None,
                                    None,
                                );
                            }
                        }
                    }
                }
            },
        ),
        "mrr" => snapshot_spec(false, |p| p.monthly),
        "arr" => snapshot_spec(false, |p| p.monthly * 12.0),
        "actives" => snapshot_spec(false, |_| 1.0),
        "trials" => snapshot_spec(true, |_| 1.0),
        "subscription_status" => Box::new(
            |d: &Prepared, f: &Frame, sel: &HashMap<String, String>, a: &mut Acc| {
                let what = sel
                    .get("status_measure")
                    .map(String::as_str)
                    .unwrap_or("actives");
                let value: Box<dyn Fn(&Period) -> f64> = match what {
                    "mrr" => Box::new(|p| p.monthly),
                    "arr" => Box::new(|p| p.monthly * 12.0),
                    _ => Box::new(|_| 1.0),
                };
                snapshot(d, f, a, what == "trials", &*value);
            },
        ),
        "mrr_movement" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                for x in within(d.moves_by_time(), |m| m.at, w.0, w.1) {
                    if x.category != Category::PairedOut {
                        add_move(d, a, x, x.mrr);
                    }
                }
            }
        }),
        "actives_movement" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                for x in within(d.moves_by_time(), |m| m.at, w.0, w.1) {
                    let v = match x.category {
                        Category::New | Category::Resubscription => Some(1.0),
                        Category::Churn | Category::Recovery => Some(x.actives as f64),
                        _ => None,
                    };
                    if let Some(v) = v {
                        add_move(d, a, x, v);
                    }
                }
            }
        }),
        "actives_new" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                for x in within(d.moves_by_time(), |m| m.at, w.0, w.1) {
                    if matches!(
                        x.kind,
                        MoveType::TrialConversion
                            | MoveType::New
                            | MoveType::ProductChange
                            | MoveType::Resubscription
                    ) {
                        add_move(d, a, x, 1.0);
                    }
                }
            }
        }),
        "churn" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                for x in within(d.moves_by_time(), |m| m.at, w.0, w.1) {
                    if matches!(
                        x.category,
                        Category::Churn | Category::PairedOut | Category::Recovery
                    ) {
                        add_move(d, a, x, -(x.actives as f64));
                    }
                }
            }
        }),
        "non-subscription_purchases" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                for t in within(d.txs_by_time(), |t| t.at, w.0, w.1) {
                    if t.kind == TxKind::OneTime {
                        add_tx(a, t, 1.0);
                    }
                }
            }
        }),
        "refund_rate" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                for t in within(d.txs_by_time(), |t| t.at, w.0, w.1) {
                    if is_paid_kind(t.kind) {
                        add_tx(a, t, 1.0);
                    }
                }
            }
        }),
        "refunds" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                for t in within(d.txs_by_time(), |t| t.at, w.0, w.1) {
                    if t.kind == TxKind::Refund || t.kind == TxKind::RefundReversal {
                        add_tx(a, t, -d.money(t));
                    }
                }
            }
        }),
        "refund_request" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                for r in &d.input.refund_events {
                    if r.kind == RefundEventKind::Request && r.at >= w.0 && r.at < w.1 {
                        a.add(r.customer_id.as_deref(), r.at, 1.0, Some(&r.store), None);
                    }
                }
            }
        }),
        "play_store_cancel_reasons" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                for e in &d.input.lifecycle {
                    if e.kind == LifecycleType::Cancellation
                        && e.store == "play_store"
                        && e.at >= w.0
                        && e.at < w.1
                    {
                        a.add(
                            Some(&e.customer_id),
                            e.at,
                            1.0,
                            Some(&e.store),
                            Some(&e.product_id),
                        );
                    }
                }
            }
        }),
        "customer_center_survey_responses" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                for e in within(d.sdk_by_time(), |e| e.at, w.0, w.1) {
                    if e.kind == "customer_center_survey_option_chosen" {
                        a.add(e.customer_id.as_deref(), e.at, 1.0, None, None);
                    }
                }
            }
        }),
        "app_store_save_outcomes" => Box::new(|_d, _f, _sel, _a| {}),
        "trials_new" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                for &ti in within(d.trials_by_start(), |&i| d.trials()[i].start, w.0, w.1) {
                    add_trial(d, a, &d.trials()[ti], 1.0);
                }
            }
        }),
        "trials_movement" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                for &ti in within(d.trials_by_start(), |&i| d.trials()[i].start, w.0, w.1) {
                    add_trial(d, a, &d.trials()[ti], 1.0);
                }
                for &ti in within(d.trials_by_end(), |&i| d.trials()[i].end as i64, w.0, w.1) {
                    let t = &d.trials()[ti];
                    if t.end <= d.now() as f64 {
                        add_trial(d, a, t, -1.0);
                    }
                }
            }
        }),
        "customers_new" => cohort(|_d, _id, _at, _sel| 1.0),
        "customers_active" => Box::new(|d, f, _sel, a| {
            for w in windows(f) {
                let mut last: HashMap<&str, i64> = HashMap::new();
                for x in within(d.activity_by_time(), |a| a.day, w.0 - DAY + 1, w.1) {
                    let e = last.entry(x.customer_id.as_str()).or_insert(0);
                    *e = (*e).max(x.day);
                }
                for (id, day) in last {
                    a.add(Some(id), day, 1.0, None, None);
                }
            }
        }),
        "initial_conversion" => cohort(|d, id, at, sel| {
            let end = window_end(at, conversion_days(sel));
            f64::from(
                d.txs_of(id)
                    .iter()
                    .any(|t| is_conversion_kind(t.kind) && (t.at as f64) < end),
            )
        }),
        "conversion_to_paying" => cohort(|d, id, at, sel| {
            f64::from(paid_in_window(d, id, window_end(at, conversion_days(sel))))
        }),
        "trial_conversion" => cohort(|d, id, _at, _sel| {
            f64::from(
                d.subs_of(id)
                    .iter()
                    .any(|&si| d.sub(si).trial_start.is_some()),
            )
        }),
        "ltv_per_customer" | "ltv_per_paying_customer" => cohort(|d, id, at, sel| {
            revenue_in(
                d,
                id,
                day_start(at) as f64,
                window_end(at, lifetime_days(sel)),
                None,
            )
        }),
        "paywall_encounter" => cohort(|_d, _id, _at, _sel| 1.0),
        "trial_conversion_rate" => Box::new(|d, f, _sel, a| {
            trial_cohort(d, f, &mut |si, mine| {
                let s = d.sub(si);
                let converted = mine.iter().any(|&x| {
                    let sx = d.sub(x);
                    sx.paid_start.is_some()
                        && sx
                            .trial_end
                            .is_some_and(|e| sx.paid_start.expect("checked") >= e - 1)
                });
                a.add(
                    Some(&s.customer_id),
                    s.trial_start.expect("trial"),
                    f64::from(converted),
                    Some(&s.store),
                    Some(&s.product_id),
                );
            });
        }),
        "trial_cancellation" => Box::new(|d, f, sel, a| {
            let limit = selector_days(
                sel.get("cancellation_timeframe")
                    .map(String::as_str)
                    .unwrap_or("7_days"),
            ) * DAY as f64;
            trial_cohort(d, f, &mut |si, _mine| {
                let s = d.sub(si);
                let mut v = 0.0;
                if s.paid_start.is_none()
                    && (s.trial_end.map(|e| e as f64).unwrap_or(f64::INFINITY)) <= d.now() as f64
                {
                    let opt = last_opt_out(d, si);
                    if let Some(opt) = opt
                        && (opt as f64) - (s.trial_start.expect("trial") as f64) <= limit
                    {
                        v = 1.0;
                    }
                }
                a.add(
                    Some(&s.customer_id),
                    s.trial_start.expect("trial"),
                    v,
                    Some(&s.store),
                    Some(&s.product_id),
                );
            });
        }),
        "paywall_conversion" => Box::new(|d, f, _sel, a| {
            paywall_pairs(d, f, &mut |p| {
                a.add(
                    Some(&p.customer_id),
                    p.first,
                    f64::from(p.conversion.is_some()),
                    None,
                    None,
                );
            });
        }),
        "paywall_ltv" => Box::new(|d, f, sel, a| {
            paywall_pairs(d, f, &mut |p| {
                let v = if p.conversion.is_some() {
                    revenue_in(
                        d,
                        &p.customer_id,
                        day_start(p.first) as f64,
                        window_end(p.first, lifetime_days(sel)),
                        None,
                    )
                } else {
                    0.0
                };
                a.add(Some(&p.customer_id), p.first, v, None, None);
            });
        }),
        "paywall_abandonment" => Box::new(|d, f, _sel, a| {
            paywall_pairs(d, f, &mut |p| {
                a.add(Some(&p.customer_id), p.first, 1.0, None, None);
            });
        }),
        "subscription_retention" => Box::new(|d, f, _sel, a| {
            let mut subs: Vec<usize> = (0..d.subs().len())
                .filter(|&i| d.sub(i).paid_start.is_some())
                .collect();
            subs.sort_by_key(|&i| d.sub(i).paid_start.unwrap_or(i64::MAX));
            for w in windows(f) {
                for &si in within(
                    &subs,
                    |&i| d.sub(i).paid_start.unwrap_or(i64::MAX),
                    w.0,
                    w.1,
                ) {
                    let s = d.sub(si);
                    a.add(
                        Some(&s.customer_id),
                        s.paid_start.unwrap_or(s.start),
                        1.0,
                        Some(&s.store),
                        Some(&s.product_id),
                    );
                }
            }
        }),
        "cohort_explorer" | "prediction_explorer" => Box::new(|d, f, sel, a| {
            let how = sel
                .get("cohorting_date")
                .map(String::as_str)
                .unwrap_or("new_customers");
            let mut members = cohort_members(d, how);
            members.sort_by_key(|m| m.1);
            for w in windows(f) {
                for (id, at) in within(&members, |m| m.1, w.0, w.1) {
                    a.add(Some(id), *at, 1.0, None, None);
                }
            }
        }),
        name if AD_TYPES.iter().any(|(c, _)| *c == name) => {
            let chart = name.to_owned();
            let types: HashSet<&'static str> = AD_TYPES
                .iter()
                .find(|(c, _)| *c == name)
                .map(|(_, ts)| ts.iter().copied().collect())
                .unwrap_or_default();
            Box::new(move |d, f, _sel, a| {
                for w in windows(f) {
                    let mut days: HashSet<String> = HashSet::new();
                    for e in within(d.sdk_by_time(), |e| e.at, w.0, w.1) {
                        if !types.contains(e.kind.as_str()) {
                            continue;
                        }
                        if chart == "ad_monetized_customers" {
                            let Some(c) = &e.customer_id else {
                                continue;
                            };
                            let k = format!("{c}|{}", day_start(e.at));
                            a.add(Some(c), e.at, f64::from(!days.contains(&k)), None, None);
                            days.insert(k);
                        } else {
                            a.add(
                                e.customer_id.as_deref(),
                                e.at,
                                ad_value(
                                    &chart,
                                    &e.kind,
                                    e.revenue_usd.unwrap_or(0.0) * (d.input.fx)(e.at),
                                ),
                                None,
                                None,
                            );
                        }
                    }
                }
            })
        }
        _ => return None,
    };
    Some(spec)
}

fn snapshot_spec<F>(trial: bool, value: F) -> RunFn
where
    F: Fn(&Period) -> f64 + Send + Sync + 'static,
{
    Box::new(move |d, f, _sel, a| {
        snapshot(d, f, a, trial, &value);
    })
}

fn add_tx(a: &mut Acc, t: &ChartTx, value: f64) {
    a.add(
        Some(&t.customer_id),
        t.at,
        value,
        Some(&t.store),
        Some(&t.product_id),
    );
}

fn add_move(d: &Prepared, a: &mut Acc, x: &Move, value: f64) {
    let s = d.sub(x.sub);
    a.add(
        Some(&s.customer_id),
        x.at,
        value,
        Some(&s.store),
        Some(&s.product_id),
    );
}

fn add_trial(d: &Prepared, a: &mut Acc, t: &Trial, value: f64) {
    let s = d.sub(t.sub);
    a.add(
        Some(&s.customer_id),
        t.start,
        value,
        Some(&s.store),
        Some(&s.product_id),
    );
}

/// The customers who contribute to a chart for one request: the chart's filters, then (when
/// segmented) the same segments as `runChart`, top `limit` by the chart's first measure and the
/// rest as "Other", each customer once per segment. Rows come most recent contribution first.
pub fn chart_contributors(
    def: &ChartDef,
    input: ChartInput,
    req: &ChartRequest,
    opts: &RunOptions,
) -> ContributorsResult {
    let (measure, sum, date_label) = contributors_measure(def, &req.selectors);
    let sel = def.merged_selectors(&req.selectors);
    let frame = Frame::new(req.clone(), input.now);
    let run = spec_for(&def.name);
    let compute = |inp: ChartInput| {
        let mut a = Acc::default();
        if let Some(run) = &run {
            run(&Prepared::new(inp), &frame, &sel, &mut a);
        }
        (a.rows, a.unattributed)
    };
    let original = input.clone();
    let filtered = restrict(input, &opts.filters);
    let (mut rows, unattributed) = match &opts.segment {
        None => compute(filtered),
        Some(dim) => {
            let segs = run_chart(def, original, req, opts)
                .segments
                .unwrap_or_default();
            let top: Vec<String> = segs
                .iter()
                .filter(|s| !s.is_other)
                .map(|s| s.id.clone())
                .collect();
            let mut rows = Vec::new();
            for s in &segs {
                let filter = if s.is_other {
                    ChartFilter::exclude(dim.clone(), top.clone())
                } else {
                    ChartFilter::include(dim.clone(), vec![s.id.clone()])
                };
                let (mine, _) = compute(restrict(filtered.clone(), &[filter]));
                rows.extend(mine.into_iter().map(|mut r| {
                    r.segment = Some(s.id.clone());
                    r.segment_other = s.is_other;
                    r
                }));
            }
            // What belongs to no customer in the chart's Total (ad revenue from app users who never
            // became customers).
            let (_, unattributed) = compute(filtered);
            (rows, unattributed)
        }
    };
    rows.sort_by(|a, b| {
        b.at.cmp(&a.at)
            .then_with(|| a.customer_id.cmp(&b.customer_id))
    });
    ContributorsResult {
        measure,
        sum,
        date_label,
        rows,
        unattributed,
    }
}
