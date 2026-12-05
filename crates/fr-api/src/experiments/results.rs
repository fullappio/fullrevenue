//! Experiment results computed from the ledger, ported from
//! `packages/core/src/experiments/results.ts` and `csv.ts`.
//!
//! Pure: the server loads the enrolled customers' rows of one environment
//! (`fr_db::experiments::results_data`), this computes every metric per variant now (with intervals
//! and the chance to beat the control) and as of the end of each day (the series). The engine lives
//! in `fr-api` rather than `fr-core` because it builds on `fr-charts`' `buildSubscriptions`, which
//! depends on `fr-core` and not the other way round.
//!
//! What counts: purchases made after the customer joined and what follows from them. Subscriptions
//! are built with the charts' rules; one counts when it started at or after the enrollment (a minute
//! of grace for store clocks). Renewals and refunds count through the store transactions of those
//! subscriptions. Money is USD.

use std::collections::{HashMap, HashSet};

use fr_charts::model::{
    ChartInput, ChartLifecycle, ChartProduct, ChartSubState, ChartTx, Origin, Sub, TxKind,
    build_subscriptions, paid_at, refund_times,
};
use fr_charts::time::{DAY, day_start};
use fr_core::js::js_round;
use serde_json::{Map, Value, json};

use super::catalog::{Better, EXPERIMENT_METRICS, MetricDef, MetricKind, metric_def};
use super::stats::{
    Summary, chance_mean_beats, chance_rate_beats, lift_interval, mean_interval, rate_lift,
    sample_size_mean, sample_size_rate, summarize, wilson,
};

/// The most days the series walks (`maxDays`).
const MAX_DAYS: i64 = 400;
/// A minute of grace for store clocks.
pub const GRACE: i64 = 60_000;
/// `MIN_CUSTOMERS`.
pub const MIN_CUSTOMERS: i64 = 100;
/// `MIN_EVENTS`.
pub const MIN_EVENTS: i64 = 10;

/// One arm of the experiment, as `computeExperimentResults` receives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultsVariant {
    pub id: String,
    pub name: String,
    pub offering_id: Option<String>,
}

/// One enrollment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enrollment {
    pub customer_id: String,
    pub variant: String,
    pub enrolled_at: i64,
}

/// One paywall impression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaywallView {
    pub customer_id: String,
    pub at: i64,
}

/// `paywall`'s filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaywallFilter {
    All,
    Viewed,
    NotViewed,
}

/// `ResultsInput`.
#[derive(Debug, Clone)]
pub struct ResultsInput {
    pub now: i64,
    pub variants: Vec<ResultsVariant>,
    pub control_id: String,
    pub primary_metric: String,
    pub enrollments: Vec<Enrollment>,
    /// The enrolled customers' ledger rows (one environment).
    pub txs: Vec<ChartTx>,
    pub products: Vec<ChartProduct>,
    pub sub_states: Vec<ChartSubState>,
    pub lifecycle: Vec<ChartLifecycle>,
    pub paywall_views: Vec<PaywallView>,
    pub paywall: PaywallFilter,
    /// The series runs from this day (default: the first enrollment) to `series_to` (default: now),
    /// at most `max_days` days.
    pub series_from: Option<i64>,
    pub series_to: Option<i64>,
    pub max_days: Option<i64>,
}

/// `ExperimentMetricValue`; absent members are not written to JSON (`undefined` there).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MetricValue {
    pub value: Option<f64>,
    pub numerator: Option<i64>,
    pub denominator: Option<i64>,
    pub lower: Option<f64>,
    pub upper: Option<f64>,
    /// Relative to the control: 0.12 = 12% better (or worse where lower wins).
    pub lift: Option<f64>,
    pub lift_lower: Option<f64>,
    pub lift_upper: Option<f64>,
    /// Probability this variant beats the control (direction from the metric's `better`).
    pub chance_to_beat_control: Option<f64>,
    /// `lower` and `upper` are members even when the interval does not exist (null), for rates and
    /// means (`r(ci?.lower)` answers null, not `undefined`).
    pub range_fields: bool,
    /// A treatment's lift members are present (null when undefined) once a control exists.
    pub lift_fields: bool,
}

impl MetricValue {
    /// The JSON object the results document embeds, `undefined` members left out.
    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("value".to_owned(), number_or_null(self.value));
        if let Some(numerator) = self.numerator {
            out.insert("numerator".to_owned(), json!(numerator));
        }
        if let Some(denominator) = self.denominator {
            out.insert("denominator".to_owned(), json!(denominator));
        }
        if self.range_fields {
            out.insert("lower".to_owned(), number_or_null(self.lower));
            out.insert("upper".to_owned(), number_or_null(self.upper));
        }
        if self.lift_fields {
            out.insert("lift".to_owned(), number_or_null(self.lift));
            out.insert("lift_lower".to_owned(), number_or_null(self.lift_lower));
            out.insert("lift_upper".to_owned(), number_or_null(self.lift_upper));
            out.insert(
                "chance_to_beat_control".to_owned(),
                number_or_null(self.chance_to_beat_control),
            );
        }
        Value::Object(out)
    }
}

/// `VariantResult`.
#[derive(Debug, Clone, PartialEq)]
pub struct VariantResult {
    pub id: String,
    pub name: String,
    pub offering_id: Option<String>,
    pub customers: i64,
    pub paywall_viewers: i64,
    /// Every metric, in [`EXPERIMENT_METRICS`] order.
    pub metrics: Vec<(&'static str, MetricValue)>,
}

impl VariantResult {
    pub fn metric(&self, id: &str) -> Option<&MetricValue> {
        self.metrics
            .iter()
            .find(|(metric_id, _)| *metric_id == id)
            .map(|(_, value)| value)
    }
}

/// `Guidance`.
#[derive(Debug, Clone, PartialEq)]
pub struct Guidance {
    pub enough_data: bool,
    pub min_customers: i64,
    pub min_events: i64,
    pub customers_needed_per_variant: Option<i64>,
    pub leader: Option<Leader>,
    pub message: String,
}

/// `Guidance["leader"]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Leader {
    pub variant_id: String,
    pub chance_to_beat_control: f64,
}

/// One variant's values per day.
pub type VariantSeries = Vec<(String, Vec<Option<f64>>)>;

/// One metric's values, per variant.
pub type MetricSeries = Vec<(&'static str, VariantSeries)>;

/// The daily series: `days` and, per metric and variant, one value per day.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub days: Vec<i64>,
    pub values: MetricSeries,
}

/// `ExperimentResults`.
#[derive(Debug, Clone, PartialEq)]
pub struct ExperimentResults {
    pub variants: Vec<VariantResult>,
    pub guidance: Guidance,
    pub series: Series,
}

// ---- Facts ---------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct Trial {
    start: i64,
    complete_at: i64,
    converted_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
struct Facts {
    id: String,
    variant: String,
    enrolled_at: i64,
    /// `Infinity` as `i64::MAX`.
    conv_at: i64,
    trials: Vec<Trial>,
    first_paid_at: i64,
    first_refund_at: i64,
    money: Vec<(i64, f64)>,
    /// Indices into the subscriptions the facts were built from.
    subs: Vec<usize>,
    first_paid_sub_at: i64,
}

const NEVER: i64 = i64::MAX;

fn tx_key(store: &str, id: &str) -> String {
    format!("{store}|{id}")
}

/// When a subscription's chain ends now by the store's current state.
fn state_end(sub: &Sub, sub_states: &[ChartSubState]) -> f64 {
    match sub.state {
        None => f64::INFINITY,
        Some(index) => match sub_states.get(index) {
            None => f64::INFINITY,
            Some(state) => match state.expires_at {
                None => f64::INFINITY,
                Some(expires_at) => (expires_at as f64).max(state.grace_until.unwrap_or(0) as f64),
            },
        },
    }
}

fn successor_map(subs: &[Sub]) -> Vec<Vec<usize>> {
    let mut successors: Vec<Vec<usize>> = vec![Vec::new(); subs.len()];
    for (index, sub) in subs.iter().enumerate() {
        if let Some(predecessor) = sub.predecessor
            && let Some(list) = successors.get_mut(predecessor)
        {
            list.push(index);
        }
    }
    successors
}

fn conversion_at(subs: &[Sub], successors: &[Vec<usize>], index: usize) -> Option<i64> {
    if let Some(paid_start) = subs[index].paid_start {
        return Some(paid_start);
    }
    successors[index]
        .iter()
        .filter_map(|next| subs[*next].paid_start)
        .min()
}

fn continues_trial(subs: &[Sub], index: usize) -> bool {
    let sub = &subs[index];
    sub.origin == Origin::ProductChange
        && sub.trial_start.is_some()
        && sub
            .predecessor
            .and_then(|predecessor| subs.get(predecessor))
            .is_some_and(|predecessor| {
                predecessor.trial_start.is_some() && predecessor.paid_start.is_none()
            })
}

/// The last product change that continues this trial.
fn last_trial_link(subs: &[Sub], successors: &[Vec<usize>], start: usize) -> usize {
    let mut current = start;
    // A hand-written cycle would loop forever; a chain is never longer than the subscriptions.
    for _ in 0..subs.len() {
        match successors[current]
            .iter()
            .find(|next| continues_trial(subs, **next))
        {
            Some(next) => current = *next,
            None => break,
        }
    }
    current
}

fn root_start(subs: &[Sub], index: usize) -> i64 {
    let mut current = index;
    for _ in 0..subs.len() {
        match subs[current].predecessor {
            Some(predecessor) => current = predecessor,
            None => break,
        }
    }
    subs[current].start
}

/// `factsOf`'s result: the subscriptions it built, the subscription states they index, and one
/// [`Facts`] per included enrollment in the enrollments' order.
struct Ledger {
    facts: Vec<Facts>,
    subs: Vec<Sub>,
    sub_states: Vec<ChartSubState>,
}

/// `factsOf`.
fn facts_of(
    input: &ResultsInput,
    included: &HashSet<String>,
    start_at: &HashMap<String, i64>,
) -> Ledger {
    let enrollments: Vec<(&Enrollment, i64)> = input
        .enrollments
        .iter()
        .filter(|enrollment| included.contains(&enrollment.customer_id))
        .map(|enrollment| {
            (
                enrollment,
                start_at
                    .get(&enrollment.customer_id)
                    .copied()
                    .unwrap_or(enrollment.enrolled_at),
            )
        })
        .collect();
    let customer_ids: HashSet<&str> = enrollments
        .iter()
        .map(|(enrollment, _)| enrollment.customer_id.as_str())
        .collect();
    let txs: Vec<ChartTx> = input
        .txs
        .iter()
        .filter(|tx| customer_ids.contains(tx.customer_id.as_str()))
        .cloned()
        .collect();
    let sub_states: Vec<ChartSubState> = input
        .sub_states
        .iter()
        .filter(|state| customer_ids.contains(state.customer_id.as_str()))
        .cloned()
        .collect();
    let lifecycle: Vec<ChartLifecycle> = input
        .lifecycle
        .iter()
        .filter(|event| customer_ids.contains(event.customer_id.as_str()))
        .cloned()
        .collect();
    let mut chart = ChartInput::empty(input.now);
    chart.products = input.products.clone();
    chart.sub_states = sub_states.clone();
    chart.lifecycle = lifecycle;
    let subs = build_subscriptions(&ChartInput {
        txs: txs.clone(),
        ..chart
    });
    let successors = successor_map(&subs);
    let mut facts_list: Vec<Facts> = enrollments
        .iter()
        .map(|(enrollment, enrolled_at)| Facts {
            id: enrollment.customer_id.clone(),
            variant: enrollment.variant.clone(),
            enrolled_at: *enrolled_at,
            conv_at: NEVER,
            trials: Vec::new(),
            first_paid_at: NEVER,
            first_refund_at: NEVER,
            money: Vec::new(),
            subs: Vec::new(),
            first_paid_sub_at: NEVER,
        })
        .collect();
    let by_customer: HashMap<String, usize> = facts_list
        .iter()
        .enumerate()
        .map(|(index, facts)| (facts.id.clone(), index))
        .collect();

    let mut keys: HashSet<String> = HashSet::new();
    for (index, sub) in subs.iter().enumerate() {
        let Some(position) = by_customer.get(sub.customer_id.as_str()).copied() else {
            continue;
        };
        let facts = &mut facts_list[position];
        if root_start(&subs, index) < facts.enrolled_at - GRACE {
            continue;
        }
        facts.subs.push(index);
        facts.conv_at = facts.conv_at.min(sub.start);
        if let Some(paid_start) = sub.paid_start {
            facts.first_paid_sub_at = facts.first_paid_sub_at.min(paid_start);
        }
        if let Some(trial_start) = sub.trial_start
            && !continues_trial(&subs, index)
        {
            let last = last_trial_link(&subs, &successors, index);
            let conversion = conversion_at(&subs, &successors, last);
            facts.trials.push(Trial {
                start: trial_start,
                complete_at: subs[last]
                    .trial_end
                    .unwrap_or(NEVER)
                    .min(conversion.unwrap_or(NEVER)),
                converted_at: conversion,
            });
        }
        for period in &sub.periods {
            keys.insert(tx_key(&sub.store, &period.store_transaction_id));
        }
    }
    for tx in &txs {
        if tx.kind != TxKind::OneTime {
            continue;
        }
        let Some(position) = by_customer.get(tx.customer_id.as_str()).copied() else {
            continue;
        };
        if tx.at >= facts_list[position].enrolled_at - GRACE {
            keys.insert(tx_key(&tx.store, &tx.store_transaction_id));
            facts_list[position].conv_at = facts_list[position].conv_at.min(tx.at);
        }
    }
    // Refunds net of reversals: a reversed refund is not a refunded customer.
    let refunded = refund_times(&txs);
    for tx in &txs {
        let Some(position) = by_customer.get(tx.customer_id.as_str()).copied() else {
            continue;
        };
        let key = tx_key(&tx.store, &tx.store_transaction_id);
        if !keys.contains(&key) {
            continue;
        }
        let facts = &mut facts_list[position];
        facts.money.push((tx.at, tx.usd));
        if matches!(
            tx.kind,
            TxKind::Purchase | TxKind::Renewal | TxKind::OneTime
        ) && tx.usd > 0.0
        {
            facts.first_paid_at = facts.first_paid_at.min(tx.at);
        }
        if tx.kind == TxKind::Refund
            && let Some(at) = refunded.get(&key)
        {
            facts.first_refund_at = facts.first_refund_at.min(*at);
        }
    }
    for facts in &mut facts_list {
        facts.money.sort_by_key(|(at, _)| *at);
    }
    Ledger {
        facts: facts_list,
        subs,
        sub_states,
    }
}

// ---- Measuring -----------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
struct Measured {
    customers: i64,
    initial_conversions: i64,
    trials_started: i64,
    trials_completed: i64,
    trials_converted: i64,
    paid_customers: i64,
    active_subscribers: i64,
    churned_subscribers: i64,
    refunded_customers: i64,
    /// Revenue and MRR of the customers with any purchase; `idle` more have none (0 each).
    revenue: Vec<f64>,
    revenue_paying: Vec<f64>,
    mrr: Vec<f64>,
    mrr_paying: Vec<f64>,
    idle: i64,
}

/// One variant's customers: those with a purchase or trial after joining, and when each of the
/// others joined (sorted).
#[derive(Debug, Clone, Default)]
struct Group {
    active: Vec<Facts>,
    idle_joined: Vec<i64>,
}

fn is_idle(facts: &Facts) -> bool {
    facts.subs.is_empty()
        && facts.money.is_empty()
        && facts.trials.is_empty()
        && facts.conv_at == NEVER
        && facts.first_paid_at == NEVER
        && facts.first_refund_at == NEVER
}

fn group_of(list: Vec<Facts>) -> Group {
    let mut active = Vec::new();
    let mut idle_joined = Vec::new();
    for facts in list {
        if is_idle(&facts) {
            idle_joined.push(facts.enrolled_at);
        } else {
            active.push(facts);
        }
    }
    idle_joined.sort_unstable();
    Group {
        active,
        idle_joined,
    }
}

/// How many of the sorted values are at most `t`.
fn count_at_most(sorted: &[i64], t: i64) -> i64 {
    let mut low = 0;
    let mut high = sorted.len();
    while low < high {
        let middle = (low + high) >> 1;
        if sorted[middle] <= t {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    low as i64
}

/// Every metric's raw ingredients for one variant as of `t`.
fn measure(group: &Group, t: i64, subs: &[Sub], sub_states: &[ChartSubState]) -> Measured {
    let mut out = Measured {
        idle: count_at_most(&group.idle_joined, t),
        ..Measured::default()
    };
    out.customers = out.idle;
    for facts in &group.active {
        if facts.enrolled_at > t {
            continue;
        }
        out.customers += 1;
        if facts.conv_at <= t {
            out.initial_conversions += 1;
        }
        for trial in &facts.trials {
            if trial.start <= t {
                out.trials_started += 1;
            }
            if trial.complete_at <= t {
                out.trials_completed += 1;
            }
            if trial.converted_at.is_some_and(|converted| converted <= t) {
                out.trials_converted += 1;
            }
        }
        let paid = facts.first_paid_at <= t;
        if paid {
            out.paid_customers += 1;
        }
        let mut monthly = 0.0;
        let mut active = false;
        for sub_index in &facts.subs {
            let Some(sub) = subs.get(*sub_index) else {
                continue;
            };
            if (t as f64) < state_end(sub, sub_states)
                && let Some(period) = paid_at(sub, t)
            {
                active = true;
                monthly += period.monthly;
            }
        }
        if active {
            out.active_subscribers += 1;
        }
        // Churned: paid for a subscription (a $0 period is not paying) and has none active now.
        if paid && facts.first_paid_sub_at <= t && !active {
            out.churned_subscribers += 1;
        }
        if facts.first_refund_at <= t {
            out.refunded_customers += 1;
        }
        let mut revenue = 0.0;
        for (at, usd) in &facts.money {
            if *at > t {
                break;
            }
            revenue += usd;
        }
        out.revenue.push(revenue);
        out.mrr.push(monthly);
        if paid {
            out.revenue_paying.push(revenue);
            out.mrr_paying.push(monthly);
        }
    }
    out
}

// ---- Metric values -------------------------------------------------------------------------

const RATES: [(&str, &str, &str); 4] = [
    (
        "initial_conversion_rate",
        "initial_conversions",
        "customers",
    ),
    (
        "trial_conversion_rate",
        "trials_converted",
        "trials_completed",
    ),
    ("conversion_to_paying", "paid_customers", "customers"),
    ("refund_rate", "refunded_customers", "paid_customers"),
];

const MEANS: [(&str, &str); 4] = [
    ("realized_ltv_per_customer", "revenue"),
    ("realized_ltv_per_paying_customer", "revenue_paying"),
    ("mrr_per_customer", "mrr"),
    ("mrr_per_paying_customer", "mrr_paying"),
];

fn rate_counts(id: &str) -> Option<(&'static str, &'static str)> {
    RATES
        .iter()
        .find(|(metric, _, _)| *metric == id)
        .map(|(_, numerator, denominator)| (*numerator, *denominator))
}

fn mean_key(id: &str) -> Option<&'static str> {
    MEANS
        .iter()
        .find(|(metric, _)| *metric == id)
        .map(|(_, key)| *key)
}

fn count(measured: &Measured, id: &str) -> i64 {
    match id {
        "customers" => measured.customers,
        "initial_conversions" => measured.initial_conversions,
        "trials_started" => measured.trials_started,
        "trials_completed" => measured.trials_completed,
        "trials_converted" => measured.trials_converted,
        "paid_customers" => measured.paid_customers,
        "active_subscribers" => measured.active_subscribers,
        "churned_subscribers" => measured.churned_subscribers,
        "refunded_customers" => measured.refunded_customers,
        _ => 0,
    }
}

fn numbers<'a>(measured: &'a Measured, key: &str) -> &'a [f64] {
    match key {
        "revenue" => &measured.revenue,
        "revenue_paying" => &measured.revenue_paying,
        "mrr" => &measured.mrr,
        "mrr_paying" => &measured.mrr_paying,
        _ => &[],
    }
}

/// A per-customer mean's values: per customer, idle customers (0) included; per paying customer,
/// payers only.
fn mean_of(measured: &Measured, id: &str) -> Summary {
    let key = mean_key(id).unwrap_or("revenue");
    let zeros = if key == "revenue" || key == "mrr" {
        measured.idle
    } else {
        0
    };
    summarize(numbers(measured, key), zeros)
}

fn sum(values: &[f64]) -> f64 {
    values.iter().fold(0.0, |total, value| total + value)
}

/// A metric's value from what was measured (no intervals): the series uses this.
fn plain_value(id: &str, measured: &Measured) -> Option<f64> {
    if let Some((numerator, denominator)) = rate_counts(id) {
        let n = count(measured, denominator);
        return (n > 0).then(|| count(measured, numerator) as f64 / n as f64);
    }
    if let Some(key) = mean_key(id) {
        let values = numbers(measured, key);
        let n = values.len() as i64
            + if key == "revenue" || key == "mrr" {
                measured.idle
            } else {
                0
            };
        return (n > 0).then(|| sum(values) / n as f64);
    }
    match id {
        "realized_ltv" => Some(sum(&measured.revenue)),
        "mrr" => Some(sum(&measured.mrr)),
        other => {
            if matches!(
                other,
                "customers"
                    | "initial_conversions"
                    | "trials_started"
                    | "trials_completed"
                    | "trials_converted"
                    | "paid_customers"
                    | "active_subscribers"
                    | "churned_subscribers"
                    | "refunded_customers"
            ) {
                Some(count(measured, other) as f64)
            } else {
                None
            }
        }
    }
}

/// `round(x, d)`.
fn round(value: f64, digits: i32) -> f64 {
    let factor = 10f64.powi(digits);
    let rounded = js_round(value * factor) / factor;
    if rounded == 0.0 { 0.0 } else { rounded }
}

/// `r(x, d)`: null for a missing or non-finite value.
fn finite_round(value: Option<f64>, digits: i32) -> Option<f64> {
    value
        .filter(|value| value.is_finite())
        .map(|value| round(value, digits))
}

fn with_stats(def: &MetricDef, measured: &Measured, control: Option<&Measured>) -> MetricValue {
    match def.kind {
        MetricKind::Rate => {
            let (numerator, denominator) = rate_counts(def.id).expect("every rate has counts");
            let k = count(measured, numerator);
            let n = count(measured, denominator);
            let interval = wilson(k, n, super::stats::Z95);
            let mut out = MetricValue {
                value: (n > 0).then(|| round(k as f64 / n as f64, 6)),
                numerator: Some(k),
                denominator: Some(n),
                lower: finite_round(interval.map(|interval| interval.lower), 6),
                upper: finite_round(interval.map(|interval| interval.upper), 6),
                range_fields: true,
                lift_fields: false,
                ..MetricValue::default()
            };
            if let Some(control) = control {
                let control_k = count(control, numerator);
                let control_n = count(control, denominator);
                let lift = rate_lift(k, n, control_k, control_n, super::stats::Z95);
                let chance = (n > 0 && control_n > 0).then(|| {
                    if def.better == Better::Higher {
                        chance_rate_beats(k, n, control_k, control_n)
                    } else {
                        chance_rate_beats(control_k, control_n, k, n)
                    }
                });
                out.lift = finite_round(lift.map(|lift| lift.lift), 6);
                out.lift_lower = finite_round(lift.map(|lift| lift.lower), 6);
                out.lift_upper = finite_round(lift.map(|lift| lift.upper), 6);
                out.chance_to_beat_control = finite_round(chance, 4);
                out.lift_fields = true;
            }
            out
        }
        MetricKind::Mean => {
            let summary = mean_of(measured, def.id);
            let interval = mean_interval(summary, super::stats::Z95, true);
            let mut out = MetricValue {
                value: (summary.n > 0).then(|| round(summary.mean, 4)),
                denominator: Some(summary.n),
                lower: finite_round(interval.map(|interval| interval.lower), 4),
                upper: finite_round(interval.map(|interval| interval.upper), 4),
                range_fields: true,
                lift_fields: false,
                ..MetricValue::default()
            };
            if let Some(control) = control {
                let control_summary = mean_of(control, def.id);
                // The lift needs a positive control mean; its interval also needs two customers on
                // each side, otherwise only the lift is reported.
                let (lift, lift_lower, lift_upper) =
                    if summary.n > 0 && control_summary.n > 0 && control_summary.mean > 0.0 {
                        match if summary.n >= 2 && control_summary.n >= 2 {
                            lift_interval(
                                (summary.mean, summary.se),
                                (control_summary.mean, control_summary.se),
                                super::stats::Z95,
                            )
                        } else {
                            None
                        } {
                            Some(interval) => (
                                Some(interval.lift),
                                Some(interval.lower),
                                Some(interval.upper),
                            ),
                            None => (Some(summary.mean / control_summary.mean - 1.0), None, None),
                        }
                    } else {
                        (None, None, None)
                    };
                out.lift = finite_round(lift, 6);
                out.lift_lower = finite_round(lift_lower, 6);
                out.lift_upper = finite_round(lift_upper, 6);
                out.chance_to_beat_control =
                    finite_round(chance_mean_beats(summary, control_summary), 4);
                out.lift_fields = true;
            }
            out
        }
        MetricKind::Count | MetricKind::Total => {
            let value = plain_value(def.id, measured);
            MetricValue {
                value: value.map(|value| {
                    if def.unit == "$" {
                        round(value, 2)
                    } else {
                        value
                    }
                }),
                ..MetricValue::default()
            }
        }
    }
}

// ---- Guidance ------------------------------------------------------------------------------

/// `toLocaleString("en-US")` for an integer.
pub fn grouped(n: i64) -> String {
    let negative = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    if negative {
        out.push('-');
    }
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn pct(value: f64) -> String {
    format!("{}%", js_round(value * 100.0) as i64)
}

fn guidance_of(
    input: &ResultsInput,
    variants: &[VariantResult],
    measured: &HashMap<String, Measured>,
) -> Guidance {
    let def = metric_def(&input.primary_metric)
        .or_else(|| metric_def("initial_conversion_rate"))
        .expect("initial_conversion_rate exists");
    let control = measured.get(&input.control_id);
    // Events: a rate of customers needs its conversions; a rate of a sub-population needs that
    // population.
    let events = |measured: &Measured| -> i64 {
        if def.kind != MetricKind::Rate {
            return measured.paid_customers;
        }
        let (numerator, denominator) = rate_counts(def.id).expect("rate");
        if denominator == "customers" {
            count(measured, numerator)
        } else {
            count(measured, denominator)
        }
    };
    let enough = variants.len() > 1
        && variants.iter().all(|variant| {
            variant.customers >= MIN_CUSTOMERS
                && measured
                    .get(&variant.id)
                    .is_some_and(|measured| events(measured) >= MIN_EVENTS)
        });
    let mut needed: Option<i64> = None;
    if let Some(control) = control {
        if def.kind == MetricKind::Rate {
            let (numerator, denominator) = rate_counts(def.id).expect("rate");
            let n = count(control, denominator);
            needed = (n > 0)
                .then(|| sample_size_rate(count(control, numerator) as f64 / n as f64, 0.2))
                .flatten();
        } else {
            let summary = mean_of(control, def.id);
            needed = (summary.n > 1)
                .then(|| sample_size_mean(summary.mean, summary.sd, 0.2))
                .flatten();
        }
        // A metric measured on a sub-population needs that many of them, not customers: scale back up.
        let population = if def.kind == MetricKind::Rate {
            rate_counts(def.id).expect("rate").1
        } else if matches!(
            mean_key(def.id),
            Some("revenue_paying") | Some("mrr_paying")
        ) {
            "paid_customers"
        } else {
            "customers"
        };
        if let Some(count_needed) = needed
            && population != "customers"
            && count(control, population) > 0
            && control.customers > 0
        {
            needed = Some(js_ceil(
                count_needed as f64
                    * (control.customers as f64 / count(control, population) as f64),
            ));
        }
    }
    let treatments: Vec<&VariantResult> = variants
        .iter()
        .filter(|variant| variant.id != input.control_id)
        .collect();
    let mut leader: Option<Leader> = None;
    for variant in &treatments {
        let chance = variant
            .metric(def.id)
            .and_then(|value| value.chance_to_beat_control);
        if let Some(chance) = chance
            && leader
                .as_ref()
                .is_none_or(|leader| chance > leader.chance_to_beat_control)
        {
            leader = Some(Leader {
                variant_id: variant.id.clone(),
                chance_to_beat_control: chance,
            });
        }
    }
    let total: i64 = variants.iter().map(|variant| variant.customers).sum();
    let fewest = variants
        .iter()
        .map(|variant| variant.customers)
        .min()
        .unwrap_or(0);
    let name = |id: &str| {
        variants
            .iter()
            .find(|variant| variant.id == id)
            .map(|variant| variant.name.clone())
            .unwrap_or_else(|| id.to_owned())
    };
    let message = if total == 0 {
        "Nobody is enrolled yet. Customers join when your app asks for offerings while the experiment runs.".to_owned()
    } else if !enough {
        let what = if def.kind != MetricKind::Rate {
            "paying customers"
        } else {
            match rate_counts(def.id).expect("rate").1 {
                "customers" => "conversions",
                "trials_completed" => "completed trials",
                _ => "paying customers",
            }
        };
        let mut message = format!(
            "Too early to call: each variant needs at least {MIN_CUSTOMERS} customers and {MIN_EVENTS} {what} for {}.",
            def.name
        );
        if let Some(needed) = needed {
            message.push_str(&format!(
                " To detect a 20% lift, plan for about {} customers per variant (the smallest has {}).",
                grouped(needed),
                grouped(fewest)
            ));
        }
        message
    } else if let Some(leader) = &leader
        && leader.chance_to_beat_control >= 0.95
    {
        format!(
            "{} leads: {} chance to beat the control on {}.",
            name(&leader.variant_id),
            pct(leader.chance_to_beat_control),
            def.name
        )
    } else if !treatments.is_empty()
        && treatments.iter().all(|variant| {
            variant
                .metric(def.id)
                .and_then(|value| value.chance_to_beat_control)
                .unwrap_or(1.0)
                <= 0.05
        })
    {
        format!(
            "The control leads: every treatment has at most a 5% chance to beat it on {}.",
            def.name
        )
    } else {
        let mut message = format!("No clear winner yet on {}", def.name);
        if let Some(leader) = &leader {
            message.push_str(&format!(
                ": the best treatment, {}, has a {} chance to beat the control",
                name(&leader.variant_id),
                pct(leader.chance_to_beat_control)
            ));
        }
        message.push_str(". Many teams wait for 95%.");
        if let Some(needed) = needed {
            message.push_str(&format!(
                " About {} customers per variant would show a 20% lift.",
                grouped(needed)
            ));
        }
        message
    };
    Guidance {
        enough_data: enough,
        min_customers: MIN_CUSTOMERS,
        min_events: MIN_EVENTS,
        customers_needed_per_variant: needed,
        leader,
        message,
    }
}

/// `Math.ceil` as an integer.
fn js_ceil(value: f64) -> i64 {
    value.ceil() as i64
}

// ---- The computation -----------------------------------------------------------------------

/// `computeExperimentResults`.
pub fn compute_experiment_results(input: &ResultsInput) -> ExperimentResults {
    let enrolled_at: HashMap<String, i64> = input
        .enrollments
        .iter()
        .map(|enrollment| (enrollment.customer_id.clone(), enrollment.enrolled_at))
        .collect();
    // First paywall view after joining, per customer.
    let mut viewed: HashMap<String, i64> = HashMap::new();
    for view in &input.paywall_views {
        let Some(at) = enrolled_at.get(&view.customer_id) else {
            continue;
        };
        if view.at >= at - GRACE {
            let entry = viewed.entry(view.customer_id.clone()).or_insert(i64::MAX);
            *entry = (*entry).min(view.at.max(*at));
        }
    }
    let mut included: HashSet<String> = HashSet::new();
    for enrollment in &input.enrollments {
        let keep = match input.paywall {
            PaywallFilter::All => true,
            PaywallFilter::Viewed => viewed.contains_key(&enrollment.customer_id),
            PaywallFilter::NotViewed => !viewed.contains_key(&enrollment.customer_id),
        };
        if keep {
            included.insert(enrollment.customer_id.clone());
        }
    }
    // Viewers only: each customer counts from their first paywall view.
    let start_at: HashMap<String, i64> = if input.paywall == PaywallFilter::Viewed {
        viewed.clone()
    } else {
        HashMap::new()
    };
    let ledger = facts_of(input, &included, &start_at);
    let variant_positions: HashMap<&str, usize> = input
        .variants
        .iter()
        .enumerate()
        .map(|(index, variant)| (variant.id.as_str(), index))
        .collect();
    let mut by_variant: Vec<Vec<Facts>> = input.variants.iter().map(|_| Vec::new()).collect();
    for facts in ledger.facts {
        if let Some(position) = variant_positions.get(facts.variant.as_str()) {
            by_variant[*position].push(facts);
        }
    }
    let viewers: Vec<i64> = by_variant
        .iter()
        .map(|list| {
            list.iter()
                .filter(|facts| viewed.contains_key(&facts.id))
                .count() as i64
        })
        .collect();
    let groups: Vec<Group> = by_variant.into_iter().map(group_of).collect();

    let measured_now = input.now + GRACE;
    let measured: Vec<Measured> = groups
        .iter()
        .map(|group| measure(group, measured_now, &ledger.subs, &ledger.sub_states))
        .collect();
    let measured_by_id: HashMap<String, Measured> = input
        .variants
        .iter()
        .zip(measured.iter())
        .map(|(variant, measured)| (variant.id.clone(), measured.clone()))
        .collect();
    let control = measured_by_id.get(&input.control_id);
    let variants: Vec<VariantResult> = input
        .variants
        .iter()
        .zip(measured.iter())
        .zip(viewers.iter())
        .map(|((variant, measured), viewers)| {
            let is_control = variant.id == input.control_id;
            VariantResult {
                id: variant.id.clone(),
                name: variant.name.clone(),
                offering_id: variant.offering_id.clone(),
                customers: measured.customers,
                paywall_viewers: *viewers,
                metrics: EXPERIMENT_METRICS
                    .iter()
                    .map(|def| {
                        (
                            def.id,
                            with_stats(def, measured, if is_control { None } else { control }),
                        )
                    })
                    .collect(),
            }
        })
        .collect();

    // Series: each metric as of the end of each day.
    let mut first_enroll: Option<i64> = None;
    for enrollment in &input.enrollments {
        if first_enroll.is_none_or(|first| enrollment.enrolled_at < first) {
            first_enroll = Some(enrollment.enrolled_at);
        }
    }
    let from_raw = input.series_from.or(first_enroll);
    let to = (input.series_to.unwrap_or(input.now)).min(input.now);
    let mut days = Vec::new();
    if let Some(from) = from_raw
        && from <= to
    {
        let max_days = input.max_days.unwrap_or(MAX_DAYS);
        let mut day = day_start(from).max(day_start(to) - (max_days - 1) * DAY);
        while day <= to {
            days.push(day);
            day += DAY;
        }
    }
    let mut values: MetricSeries = EXPERIMENT_METRICS
        .iter()
        .map(|def| {
            (
                def.id,
                input
                    .variants
                    .iter()
                    .map(|variant| (variant.id.clone(), Vec::new()))
                    .collect(),
            )
        })
        .collect();
    for day in &days {
        let t = (*day + DAY - 1).min(input.now + GRACE);
        for (index, group) in groups.iter().enumerate() {
            let measured = measure(group, t, &ledger.subs, &ledger.sub_states);
            for (metric_index, def) in EXPERIMENT_METRICS.iter().enumerate() {
                let value = plain_value(def.id, &measured).map(|value| {
                    round(
                        value,
                        if def.unit == "%" {
                            6
                        } else if def.unit == "$" {
                            4
                        } else {
                            0
                        },
                    )
                });
                values[metric_index].1[index].1.push(value);
            }
        }
    }

    let guidance = guidance_of(input, &variants, &measured_by_id);
    ExperimentResults {
        variants,
        guidance,
        series: Series { days, values },
    }
}

// ---- JSON ------------------------------------------------------------------------------------

/// `JSON.stringify`'s number: an integral value has no fractional part.
pub fn number_or_null(value: Option<f64>) -> Value {
    match value {
        None => Value::Null,
        Some(value) if !value.is_finite() => Value::Null,
        Some(value) if value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0 => {
            json!(value as i64)
        }
        Some(value) => json!(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variant(id: &str, offering: &str) -> ResultsVariant {
        ResultsVariant {
            id: id.to_owned(),
            name: id.to_uppercase(),
            offering_id: Some(offering.to_owned()),
        }
    }

    fn enrollment(customer: &str, variant: &str, at: i64) -> Enrollment {
        Enrollment {
            customer_id: customer.to_owned(),
            variant: variant.to_owned(),
            enrolled_at: at,
        }
    }

    fn tx(customer: &str, id: &str, kind: TxKindAlias, at: i64, usd: f64) -> ChartTx {
        ChartTx {
            store: "app_store".to_owned(),
            store_transaction_id: id.to_owned(),
            kind: match kind {
                TxKindAlias::Purchase => fr_charts::model::TxKind::Purchase,
                TxKindAlias::Renewal => fr_charts::model::TxKind::Renewal,
                TxKindAlias::Refund => fr_charts::model::TxKind::Refund,
                TxKindAlias::OneTime => fr_charts::model::TxKind::OneTime,
            },
            at,
            usd,
            ..ChartTx::new(
                id,
                customer,
                "prod",
                fr_charts::model::TxKind::Purchase,
                at,
                usd,
            )
        }
    }

    #[allow(dead_code)]
    enum TxKindAlias {
        Purchase,
        Renewal,
        Refund,
        OneTime,
    }

    #[test]
    fn empty_experiment_has_no_days_and_the_first_message() {
        let input = ResultsInput {
            now: 1_000_000,
            variants: vec![variant("a", "ofr_a"), variant("b", "ofr_b")],
            control_id: "a".to_owned(),
            primary_metric: "initial_conversion_rate".to_owned(),
            enrollments: Vec::new(),
            txs: Vec::new(),
            products: Vec::new(),
            sub_states: Vec::new(),
            lifecycle: Vec::new(),
            paywall_views: Vec::new(),
            paywall: PaywallFilter::All,
            series_from: None,
            series_to: None,
            max_days: None,
        };
        let results = compute_experiment_results(&input);
        assert_eq!(results.variants.len(), 2);
        assert_eq!(results.variants[0].customers, 0);
        assert!(results.series.days.is_empty());
        assert_eq!(results.guidance.min_customers, 100);
        assert_eq!(
            results.guidance.message,
            "Nobody is enrolled yet. Customers join when your app asks for offerings while the experiment runs."
        );
    }

    #[test]
    fn buyers_count_from_their_enrollment() {
        let day = 86_400_000i64;
        let start = 1_767_225_600_000i64;
        let input = ResultsInput {
            now: start + 4 * day,
            variants: vec![variant("a", "ofr_a"), variant("b", "ofr_b")],
            control_id: "a".to_owned(),
            primary_metric: "initial_conversion_rate".to_owned(),
            enrollments: vec![
                enrollment("c1", "a", start),
                enrollment("c2", "a", start),
                enrollment("c3", "b", start),
                enrollment("c4", "b", start),
            ],
            // c2 bought before joining: it does not count; c3 bought after; c4 never did.
            txs: vec![
                tx(
                    "c2",
                    "t-early",
                    TxKindAlias::Purchase,
                    start - 10 * day,
                    9.99,
                ),
                tx("c3", "t-buy", TxKindAlias::Purchase, start + day, 4.99),
            ],
            products: vec![ChartProduct {
                app_id: Some("app".to_owned()),
                store_identifier: "prod".to_owned(),
                kind: "subscription".to_owned(),
                duration: Some("P1M".to_owned()),
            }],
            sub_states: Vec::new(),
            lifecycle: Vec::new(),
            paywall_views: Vec::new(),
            paywall: PaywallFilter::All,
            series_from: None,
            series_to: None,
            max_days: None,
        };
        let results = compute_experiment_results(&input);
        assert_eq!(results.variants[0].customers, 2);
        assert_eq!(results.variants[1].customers, 2);
        assert_eq!(
            results.variants[1]
                .metric("initial_conversions")
                .expect("metric")
                .value,
            Some(1.0)
        );
        assert_eq!(
            results.variants[1]
                .metric("initial_conversion_rate")
                .expect("metric")
                .value,
            Some(0.5)
        );
        assert_eq!(results.series.days.len(), 5);
        assert_eq!(
            results.guidance.message,
            "Too early to call: each variant needs at least 100 customers and 10 conversions for Initial conversion rate."
        );
    }

    #[test]
    fn grouped_numbers_and_percentages_match_to_locale_string() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_000), "1,000");
        assert_eq!(grouped(1_680), "1,680");
        assert_eq!(grouped(25_000), "25,000");
        assert_eq!(grouped(-1_234_567), "-1,234,567");
        assert_eq!(pct(0.994), "99%");
        assert_eq!(pct(0.996), "100%");
        assert_eq!(pct(0.5), "50%");
    }
}
