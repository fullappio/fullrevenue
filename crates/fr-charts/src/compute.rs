//! Chart computation, ported from `packages/core/src/charts/compute.ts`.
//!
//! Every chart reads one [`Prepared`] ledger: subscriptions built from every row, transactions,
//! SDK events and lifecycle rows indexed once, then one value per measure and period.

use std::collections::{HashMap, HashSet};

use fr_core::commission::{CommissionContext, CommissionSettings, commission_rate};
use fr_core::tax::revenue_factor;

use crate::catalog::{CANCEL_REASONS, ChartDef, MeasureDef, Unit};
use crate::model::{
    ActivityDay, ChartInput, ChartLifecycle, ChartSdkEvent, ChartTx, LifecycleType, MoveType,
    Period, ProductIndex, RefundEventKind, Sub, SubMove, TxKind, build_subscriptions_for, money_of,
    purchase_times, refund_times, sub_moves,
};
use crate::periods::{PeriodTag, PeriodTags, ad_revenue_tag, period_tags, tag_value, tx_tag};
use crate::time::{Bucket, DAY, DEFAULT_WEEK_START, Resolution, add_months, buckets, day_start};

/// Inclusive start and exclusive end of the requested range (ms).
#[derive(Debug, Clone, PartialEq)]
pub struct ChartRequest {
    pub resolution: Resolution,
    pub range_start: i64,
    pub range_end: i64,
    /// Count the whole first period of flow charts (RevenueCat's `expand_periods`).
    pub expand: bool,
    pub selectors: HashMap<String, String>,
    /// First day of weekly buckets, 0 = Sunday … 6 = Saturday (default Monday).
    pub week_start: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeriesPoint {
    pub start: i64,
    pub values: Vec<Option<f64>>,
    pub incomplete: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SeriesOutput {
    pub measures: Vec<MeasureDef>,
    pub points: Vec<SeriesPoint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    Absolute,
    Relative,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CohortPeriod {
    pub display_name: String,
    pub description: String,
    pub unit: Unit,
    pub decimal_precision: i32,
    pub scale: Scale,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CohortCell {
    pub value: Option<f64>,
    pub incomplete: bool,
    pub predicted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CohortRow {
    pub start: i64,
    pub cells: Vec<CohortCell>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CohortOutput {
    pub periods: Vec<CohortPeriod>,
    pub measure: MeasureDef,
    pub rows: Vec<CohortRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChartOutput {
    Series(SeriesOutput),
    Cohort(CohortOutput),
}

impl ChartOutput {
    pub fn is_series(&self) -> bool {
        matches!(self, ChartOutput::Series(_))
    }

    pub fn series(&self) -> Option<&SeriesOutput> {
        match self {
            ChartOutput::Series(s) => Some(s),
            ChartOutput::Cohort(_) => None,
        }
    }

    pub fn cohort(&self) -> Option<&CohortOutput> {
        match self {
            ChartOutput::Cohort(c) => Some(c),
            ChartOutput::Series(_) => None,
        }
    }
}

const PAID_KINDS: [TxKind; 3] = [TxKind::Purchase, TxKind::Renewal, TxKind::OneTime];
const CONVERSION_KINDS: [TxKind; 3] = [TxKind::Trial, TxKind::Purchase, TxKind::OneTime];

pub(crate) fn is_paid_kind(kind: TxKind) -> bool {
    PAID_KINDS.contains(&kind)
}

pub(crate) fn is_conversion_kind(kind: TxKind) -> bool {
    CONVERSION_KINDS.contains(&kind)
}

fn rate(a: f64, b: f64) -> Option<f64> {
    if b > 0.0 { Some((a / b) * 100.0) } else { None }
}

fn div(a: f64, b: f64) -> Option<f64> {
    if b > 0.0 { Some(a / b) } else { None }
}

/// The store's commission rate without transaction context (`commission.ts` `commission`).
fn default_commission(store: &str) -> f64 {
    commission_rate(
        &CommissionContext {
            store,
            app_id: None,
            at: 0,
            kind: "purchase",
            country: None,
            first_seen: None,
        },
        &CommissionSettings::default(),
        0.0,
    )
}

/// The share of a row's gross revenue a revenue type counts: all of it, net of taxes, or proceeds.
pub(crate) fn revenue_type_factor(t: &ChartTx, revenue_type: Option<&str>) -> f64 {
    revenue_factor(
        revenue_type,
        t.tax.unwrap_or(0.0),
        t.commission.unwrap_or_else(|| default_commission(&t.store)),
    )
}

/// Parses `"7_days"` / `"unbounded"` selector values into days (`Infinity` for unbounded).
pub fn selector_days(v: &str) -> f64 {
    if v == "unbounded" {
        f64::INFINITY
    } else {
        v.split('_')
            .next()
            .and_then(|x| x.parse::<f64>().ok())
            .unwrap_or(f64::NAN)
    }
}

/// End of a "day 0 through day N" window that starts on the calendar day of `t`.
pub(crate) fn window_end(t: i64, days: f64) -> f64 {
    if days.is_infinite() {
        f64::INFINITY
    } else {
        (day_start(t) as f64) + (days + 1.0) * DAY as f64
    }
}

pub(crate) fn tx_at(x: &ChartTx) -> i64 {
    x.at
}

fn lower_bound<T>(rows: &[T], at: impl Fn(&T) -> i64, t: i64) -> usize {
    let mut lo = 0;
    let mut hi = rows.len();
    while lo < hi {
        let mid = (lo + hi) >> 1;
        if at(&rows[mid]) < t {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// The rows of a time-sorted slice in `[from, to)`.
pub(crate) fn within<T>(rows: &[T], at: impl Fn(&T) -> i64, from: i64, to: i64) -> &[T] {
    if to > from {
        &rows[lower_bound(rows, &at, from)..lower_bound(rows, &at, to)]
    } else {
        &[]
    }
}

/// A move annotated for the movement charts: paid-to-paid product changes become one expansion or
/// contraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    New,
    Resubscription,
    Change,
    PairedOut,
    Churn,
    Recovery,
    Reprice,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub at: i64,
    pub sub: usize,
    pub kind: MoveType,
    pub mrr: f64,
    pub actives: i64,
    pub paid_to_paid: bool,
    pub period: usize,
    pub category: Category,
}

fn pair_moves(moves: &[SubMove], subs: &[Sub]) -> Vec<Move> {
    let changes: Vec<usize> = moves
        .iter()
        .enumerate()
        .filter(|(_, x)| x.kind == MoveType::ProductChange && x.paid_to_paid)
        .map(|(i, _)| i)
        .collect();
    let mut replaced: HashMap<usize, usize> = HashMap::new();
    for (i, x) in moves.iter().enumerate() {
        if x.kind == MoveType::Replaced {
            replaced.insert(x.sub, i);
        }
    }
    let mut paired: HashSet<usize> = HashSet::new();
    let mut out: Vec<Move> = Vec::new();
    for &ci in &changes {
        let c = &moves[ci];
        let r = subs[c.sub]
            .predecessor
            .and_then(|p| replaced.get(&p).copied());
        if let Some(ri) = r {
            paired.insert(ri);
        }
        out.push(Move {
            at: c.at,
            sub: c.sub,
            kind: c.kind,
            mrr: c.mrr + r.map(|ri| moves[ri].mrr).unwrap_or(0.0),
            actives: c.actives,
            paid_to_paid: c.paid_to_paid,
            period: c.period,
            category: Category::Change,
        });
    }
    for (i, x) in moves.iter().enumerate() {
        if x.kind == MoveType::ProductChange && x.paid_to_paid {
            continue;
        }
        let category = if paired.contains(&i) {
            Category::PairedOut
        } else {
            match x.kind {
                MoveType::New | MoveType::TrialConversion | MoveType::ProductChange => {
                    Category::New
                }
                MoveType::Resubscription => Category::Resubscription,
                MoveType::Recovery => Category::Recovery,
                MoveType::Reprice => Category::Reprice,
                _ => Category::Churn,
            }
        };
        out.push(Move {
            at: x.at,
            sub: x.sub,
            kind: x.kind,
            mrr: x.mrr,
            actives: x.actives,
            paid_to_paid: x.paid_to_paid,
            period: x.period,
            category,
        });
    }
    out
}

pub(crate) struct Trial {
    pub sub: usize,
    pub start: i64,
    pub end: f64,
    pub converted: bool,
}

/// Rows prepared once per (filtered) input and shared by every chart computation.
pub struct Prepared {
    pub input: ChartInput,
    /// Ledger rows the subscriptions are built from: every row but granted access and Family
    /// Sharing.
    pub base_txs: Vec<ChartTx>,
    pub purchases: HashMap<String, i64>,
    pub refunds: HashMap<String, i64>,
    pub product: ProductIndex,
    period_filters: Vec<crate::periods::PeriodFilter>,
    subs: Vec<Sub>,
    moves: Vec<Move>,
    tags: PeriodTags,
    txs: Vec<ChartTx>,
    txs_by_time: Vec<ChartTx>,
    sdk_by_time: Vec<ChartSdkEvent>,
    moves_by_time: Vec<Move>,
    activity_by_time: Vec<ActivityDay>,
    trials: Vec<Trial>,
    trials_by_start: Vec<usize>,
    trials_by_end: Vec<usize>,
    cohort: Vec<(String, i64)>,
    cohort_times: Vec<i64>,
    cohort_index: HashMap<String, usize>,
    by_customer: HashMap<String, Vec<ChartTx>>,
    subs_by_customer: HashMap<String, Vec<usize>>,
    lifecycle: HashMap<String, Vec<ChartLifecycle>>,
    first_impression: HashMap<String, i64>,
}

impl Prepared {
    pub fn new(input: ChartInput) -> Self {
        let family: HashSet<String> = input
            .sub_states
            .iter()
            .filter(|s| s.family_shared)
            .map(crate::model::chain_key)
            .collect();
        let base_txs: Vec<ChartTx> = input
            .txs
            .iter()
            .filter(|t| {
                !crate::model::is_excluded_store(&t.store)
                    && !family.contains(&crate::model::chain_key(*t))
            })
            .cloned()
            .collect();
        let purchases = purchase_times(&base_txs);
        let refunds = refund_times(&base_txs);
        let product = ProductIndex::new(&input.products);
        let period_filters = input.period_filters.clone();
        let subs = build_subscriptions_for(&base_txs, &input);
        let tags = period_tags(&subs);
        let raw_moves = sub_moves(&subs, input.now);
        let moves = pair_moves(&raw_moves, &subs);
        let txs: Vec<ChartTx> = if period_filters.is_empty() {
            base_txs.clone()
        } else {
            base_txs
                .iter()
                .filter(|t| tag_ok(&period_filters, &tx_tag(&tags, t)))
                .cloned()
                .collect()
        };
        let mut txs_by_time = txs.clone();
        txs_by_time.sort_by_key(|t| t.at);
        let mut sdk_by_time = input.sdk_events.clone();
        sdk_by_time.sort_by_key(|e| e.at);
        let mut moves_by_time: Vec<Move> = if period_filters.is_empty() {
            moves.clone()
        } else {
            moves
                .iter()
                .filter(|m| period_ok(&period_filters, &tags, m.sub, m.period))
                .cloned()
                .collect()
        };
        moves_by_time.sort_by_key(|m| m.at);
        let mut activity_by_time = input.activity.clone();
        activity_by_time.sort_by_key(|a| a.day);

        let mut trials: Vec<Trial> = Vec::new();
        for (si, s) in subs.iter().enumerate() {
            for (pi, p) in s.periods.iter().enumerate() {
                if !p.trial || !period_ok(&period_filters, &tags, si, pi) {
                    continue;
                }
                let next = s.periods.get(pi + 1);
                let converted =
                    next.is_some_and(|next| !next.trial && next.end > next.start as f64);
                trials.push(Trial {
                    sub: si,
                    start: p.start,
                    end: p.end,
                    converted,
                });
            }
        }
        let mut trials_by_start: Vec<usize> = (0..trials.len()).collect();
        trials_by_start.sort_by_key(|&i| trials[i].start);
        let mut trials_by_end: Vec<usize> = (0..trials.len()).collect();
        trials_by_end.sort_by(|&a, &b| trials[a].end.total_cmp(&trials[b].end));

        let mut cohort: Vec<(String, i64)> = Vec::new();
        let mut cohort_index: HashMap<String, usize> = HashMap::new();
        for c in &input.customers {
            if let Some(&i) = cohort_index.get(&c.id) {
                cohort[i].1 = c.first_seen;
            } else {
                cohort_index.insert(c.id.clone(), cohort.len());
                cohort.push((c.id.clone(), c.first_seen));
            }
        }
        for t in &txs {
            if let Some(&i) = cohort_index.get(&t.customer_id)
                && t.at < cohort[i].1
            {
                cohort[i].1 = t.at;
            }
        }

        let mut cohort_times: Vec<i64> = cohort.iter().map(|c| c.1).collect();
        cohort_times.sort_unstable();

        let mut by_customer: HashMap<String, Vec<ChartTx>> = HashMap::new();
        for t in &txs_by_time {
            by_customer
                .entry(t.customer_id.clone())
                .or_default()
                .push(t.clone());
        }
        let mut subs_by_customer: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, s) in subs.iter().enumerate() {
            subs_by_customer
                .entry(s.customer_id.clone())
                .or_default()
                .push(i);
        }
        let mut lifecycle_map: HashMap<String, Vec<ChartLifecycle>> = HashMap::new();
        let mut lifecycle_sorted = input.lifecycle.clone();
        lifecycle_sorted.sort_by_key(|e| e.at);
        for e in lifecycle_sorted {
            lifecycle_map
                .entry(format!("{}|{}|{}", e.customer_id, e.store, e.product_id))
                .or_default()
                .push(e);
        }
        let mut first_impression: HashMap<String, i64> = HashMap::new();
        for e in &input.sdk_events {
            if e.kind == "paywall_impression"
                && let Some(c) = &e.customer_id
            {
                let cur = first_impression.get(c).copied().unwrap_or(i64::MAX);
                if cur > e.at {
                    first_impression.insert(c.clone(), e.at);
                }
            }
        }

        Self {
            input,
            base_txs,
            purchases,
            refunds,
            product,
            period_filters,
            subs,
            moves,
            tags,
            txs,
            txs_by_time,
            sdk_by_time,
            moves_by_time,
            activity_by_time,
            trials,
            trials_by_start,
            trials_by_end,
            cohort,
            cohort_times,
            cohort_index,
            by_customer,
            subs_by_customer,
            lifecycle: lifecycle_map,
            first_impression,
        }
    }

    fn tag_ok(&self, tag: &PeriodTag) -> bool {
        tag_ok(&self.period_filters, tag)
    }

    /// Whether the renewal cycle and offer type filters keep a period tag (always, without such
    /// filters).
    pub fn period_ok(&self, sub: usize, period: usize) -> bool {
        period_ok(&self.period_filters, &self.tags, sub, period)
    }

    /// The paid period giving access at `t` that the period filters keep.
    pub fn paid_at(&self, sub: usize, t: i64) -> Option<&Period> {
        let s = &self.subs[sub];
        if t < s.start || t as f64 >= s.end {
            return None;
        }
        let idx = s
            .periods
            .iter()
            .position(|p| !p.trial && p.start <= t && (t as f64) < p.end)?;
        self.period_ok(sub, idx).then(|| &s.periods[idx])
    }

    /// The trial giving access at `t` that the period filters keep.
    pub fn trial_at(&self, sub: usize, t: i64) -> Option<&Period> {
        let s = &self.subs[sub];
        if t < s.start || t as f64 >= s.end {
            return None;
        }
        let idx = s
            .periods
            .iter()
            .position(|p| p.trial && p.start <= t && (t as f64) < p.end)?;
        self.period_ok(sub, idx).then(|| &s.periods[idx])
    }

    /// Ledger rows the charts count (by renewal cycle and offer type).
    pub fn txs(&self) -> &[ChartTx] {
        &self.txs
    }

    pub fn period_tags(&self) -> &PeriodTags {
        &self.tags
    }

    /// Ad revenue belongs to no period: kept unless a renewal cycle or offer type filter excludes
    /// "no period".
    pub fn ad_revenue_ok(&self) -> bool {
        self.tag_ok(&ad_revenue_tag())
    }

    pub fn now(&self) -> i64 {
        self.input.now
    }

    pub fn subs(&self) -> &[Sub] {
        &self.subs
    }

    pub fn sub(&self, i: usize) -> &Sub {
        &self.subs[i]
    }

    pub fn moves(&self) -> &[Move] {
        &self.moves
    }

    pub fn txs_by_time(&self) -> &[ChartTx] {
        &self.txs_by_time
    }

    pub fn sdk_by_time(&self) -> &[ChartSdkEvent] {
        &self.sdk_by_time
    }

    pub fn moves_by_time(&self) -> &[Move] {
        &self.moves_by_time
    }

    pub fn activity_by_time(&self) -> &[ActivityDay] {
        &self.activity_by_time
    }

    pub fn money(&self, t: &ChartTx) -> f64 {
        money_of(t, &self.input, &self.purchases)
    }

    /// Each customer's cohort date: the earlier of first seen and first transaction.
    pub fn cohort_date(&self) -> &[(String, i64)] {
        &self.cohort
    }

    pub(crate) fn cohort_times(&self) -> &[i64] {
        &self.cohort_times
    }

    pub fn cohort_at(&self, id: &str) -> Option<i64> {
        self.cohort_index.get(id).map(|&i| self.cohort[i].1)
    }

    /// The customer's ledger rows in time order.
    pub fn txs_of(&self, customer_id: &str) -> &[ChartTx] {
        self.by_customer
            .get(customer_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// The customer's subscriptions.
    pub fn subs_of(&self, customer_id: &str) -> &[usize] {
        self.subs_by_customer
            .get(customer_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Lifecycle events of one subscription chain (customer, store, product) in time order.
    pub fn lifecycle_of(
        &self,
        customer_id: &str,
        store: &str,
        product_id: &str,
    ) -> &[ChartLifecycle] {
        self.lifecycle
            .get(&format!("{customer_id}|{store}|{product_id}"))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Each customer's first paywall impression.
    pub fn first_impression(&self) -> &HashMap<String, i64> {
        &self.first_impression
    }

    pub fn refunded_at(&self, t: &ChartTx) -> Option<i64> {
        self.refunds
            .get(&format!("{}|{}", t.store, t.store_transaction_id))
            .copied()
    }

    pub(crate) fn trials(&self) -> &[Trial] {
        &self.trials
    }

    pub(crate) fn trials_by_start(&self) -> &[usize] {
        &self.trials_by_start
    }

    pub(crate) fn trials_by_end(&self) -> &[usize] {
        &self.trials_by_end
    }

    /// A subscription's renewal state as known now, applied to a moment in its past.
    pub(crate) fn status_at(&self, sub: usize, at: i64) -> Status {
        let s = &self.subs[sub];
        let i = s
            .periods
            .iter()
            .position(|p| p.start <= at && (at as f64) < p.end);
        let later = i.is_some_and(|i| s.periods[i + 1..].iter().any(|p| !p.trial));
        if later || (s.replaced_at.is_some() && s.replaced_at.map(|r| r as f64) == Some(s.end)) {
            return Status::SetToRenew;
        }
        if s.end > self.input.now as f64
            && let Some(state) = s.state
        {
            let st = &self.input.sub_states[state];
            return if st.billing_issue {
                Status::BillingIssue
            } else if st.auto_renew {
                Status::SetToRenew
            } else {
                Status::SetToCancel
            };
        }
        if let Some(i) = i
            && s.periods[i].trial
            && s.paid_start.is_some()
        {
            return Status::SetToRenew;
        }
        if s.state
            .is_some_and(|st| self.input.sub_states[st].billing_issue)
        {
            Status::BillingIssue
        } else {
            Status::SetToCancel
        }
    }
}

fn tag_ok(filters: &[crate::periods::PeriodFilter], tag: &PeriodTag) -> bool {
    filters.iter().all(|f| {
        let hit = f.values.iter().any(|v| v == tag_value(tag, f.name));
        if f.exclude { !hit } else { hit }
    })
}

fn period_ok(
    filters: &[crate::periods::PeriodFilter],
    tags: &PeriodTags,
    sub: usize,
    period: usize,
) -> bool {
    if filters.is_empty() {
        return true;
    }
    tags.by_period
        .get(sub)
        .and_then(|p| p.get(period))
        .is_some_and(|tag| tag_ok(filters, tag))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    SetToRenew,
    SetToCancel,
    BillingIssue,
}

/// The request's periods and the windows each chart shape reads.
pub struct Frame {
    pub req: ChartRequest,
    pub now: i64,
    pub buckets: Vec<Bucket>,
}

impl Frame {
    pub fn new(req: ChartRequest, now: i64) -> Self {
        Self::with_max(req, now, 1000)
    }

    pub fn with_max(req: ChartRequest, now: i64, max: usize) -> Self {
        let buckets = buckets(
            req.range_start,
            req.range_end,
            req.resolution,
            max,
            req.week_start.unwrap_or(DEFAULT_WEEK_START),
        );
        Self { req, now, buckets }
    }

    fn stop(&self) -> i64 {
        self.req.range_end.min(self.now + 1)
    }

    /// `[from, to)` of a flow or cohort period: clipped to the range and to now.
    pub fn window(&self, b: Bucket) -> (i64, i64) {
        (
            if self.req.expand {
                b.start
            } else {
                b.start.max(self.req.range_start)
            },
            b.end.min(self.stop()),
        )
    }

    /// The instant a stock period is measured at: its end, the range end or now, whichever is first.
    pub fn snapshot(&self, b: Bucket) -> i64 {
        b.end.min(self.stop()) - 1
    }

    pub fn clipped(&self, b: Bucket) -> bool {
        b.end > self.stop() || (!self.req.expand && b.start < self.req.range_start)
    }

    pub fn stock_incomplete(&self, b: Bucket) -> bool {
        b.end > self.stop()
    }
}

/// A flow chart: one value per measure from the things that happened in each period.
fn flow<F>(frame: &Frame, mut f: F) -> Vec<SeriesPoint>
where
    F: FnMut((i64, i64)) -> Vec<Option<f64>>,
{
    frame
        .buckets
        .iter()
        .map(|b| SeriesPoint {
            start: b.start,
            values: f(frame.window(*b)),
            incomplete: frame.clipped(*b),
        })
        .collect()
}

/// A stock chart: one snapshot per period.
fn stock<F>(frame: &Frame, mut f: F) -> Vec<SeriesPoint>
where
    F: FnMut(i64) -> Vec<Option<f64>>,
{
    frame
        .buckets
        .iter()
        .map(|b| SeriesPoint {
            start: b.start,
            values: f(frame.snapshot(*b)),
            incomplete: frame.stock_incomplete(*b),
        })
        .collect()
}

pub(crate) struct Member<T> {
    pub at: i64,
    pub item: T,
    pub window_end: f64,
}

/// A cohort shown as a series: members whose cohort time is in the period; each is measured over
/// its own window. The period is incomplete while any member's window is still open.
fn cohort_series<T, M>(
    d: &Prepared,
    frame: &Frame,
    members: Vec<Member<T>>,
    measure: M,
) -> Vec<SeriesPoint>
where
    T: Clone,
    M: Fn(&[T]) -> Vec<Option<f64>>,
{
    let mut all = members;
    all.sort_by_key(|m| m.at);
    frame
        .buckets
        .iter()
        .map(|b| {
            let (from, to) = frame.window(*b);
            let mine = within(&all, |m: &Member<T>| m.at, from, to);
            let items: Vec<T> = mine.iter().map(|m| m.item.clone()).collect();
            let incomplete =
                frame.clipped(*b) || mine.iter().any(|m| m.window_end > d.now() as f64 + 1.0);
            SeriesPoint {
                start: b.start,
                values: measure(&items),
                incomplete,
            }
        })
        .collect()
}

// ── Revenue ─────────────────────────────────────────────────────────────────────────────────────

fn revenue_points(d: &Prepared, f: &Frame, sel: &HashMap<String, String>) -> Vec<SeriesPoint> {
    flow(f, |w| {
        let mut money = 0.0;
        let mut count = 0_i64;
        for t in within(d.txs_by_time(), tx_at, w.0, w.1) {
            if t.kind == TxKind::Trial {
                continue;
            }
            money +=
                d.money(t) * revenue_type_factor(t, sel.get("revenue_type").map(String::as_str));
            if is_paid_kind(t.kind) {
                count += 1;
            }
        }
        if d.ad_revenue_ok() {
            for e in within(d.sdk_by_time(), |e| e.at, w.0, w.1) {
                if e.kind == "rc_ads_ad_revenue" {
                    money += e.revenue_usd.unwrap_or(0.0) * (d.input.fx)(e.at);
                }
            }
        }
        vec![Some(money), Some(count as f64)]
    })
}

fn mrr_at(d: &Prepared, at: i64) -> f64 {
    (0..d.subs().len())
        .filter_map(|i| d.paid_at(i, at))
        .map(|p| p.monthly)
        .sum()
}

fn movement_points(d: &Prepared, f: &Frame) -> Vec<SeriesPoint> {
    flow(f, |w| {
        let mut nw = 0.0;
        let mut resub = 0.0;
        let mut exp = 0.0;
        let mut churn = 0.0;
        let mut contr = 0.0;
        for x in within(d.moves_by_time(), |m| m.at, w.0, w.1) {
            match x.category {
                Category::New => nw += x.mrr,
                Category::Resubscription => resub += x.mrr,
                Category::Change | Category::Reprice => {
                    if x.mrr > 0.0 {
                        exp += x.mrr;
                    } else {
                        contr += x.mrr;
                    }
                }
                Category::Churn | Category::Recovery => churn += x.mrr,
                Category::PairedOut => {}
            }
        }
        vec![
            Some(nw),
            Some(resub),
            Some(exp),
            Some(churn),
            Some(contr),
            Some(nw + resub + exp + churn + contr),
        ]
    })
}

// ── Ads ─────────────────────────────────────────────────────────────────────────────────────────

struct AdTotals {
    revenue: f64,
    impressions: f64,
    clicks: f64,
    loaded: f64,
    failed: f64,
    dau: f64,
    day_count: f64,
}

fn ad_totals(d: &Prepared, w: (i64, i64)) -> AdTotals {
    let mut revenue = 0.0;
    let mut impressions = 0.0;
    let mut clicks = 0.0;
    let mut loaded = 0.0;
    let mut failed = 0.0;
    let mut daily: HashMap<i64, HashSet<String>> = HashMap::new();
    for e in within(d.sdk_by_time(), |e| e.at, w.0, w.1) {
        match e.kind.as_str() {
            "rc_ads_ad_revenue" => {
                revenue += e.revenue_usd.unwrap_or(0.0) * (d.input.fx)(e.at);
                if let Some(c) = &e.customer_id {
                    daily.entry(day_start(e.at)).or_default().insert(c.clone());
                }
            }
            "rc_ads_ad_displayed" => impressions += 1.0,
            "rc_ads_ad_opened" => clicks += 1.0,
            "rc_ads_ad_loaded" => loaded += 1.0,
            "rc_ads_ad_failed_to_load" => failed += 1.0,
            _ => {}
        }
    }
    let day_count = (1.0_f64).max(((w.1 - w.0) as f64 / DAY as f64).ceil());
    let dau: f64 = daily.values().map(|s| s.len() as f64).sum();
    AdTotals {
        revenue,
        impressions,
        clicks,
        loaded,
        failed,
        dau,
        day_count,
    }
}

// ── Subscriptions ──────────────────────────────────────────────────────────────────────────────

fn subscription_status_measures(what: &str) -> Vec<MeasureDef> {
    let unit = if what == "mrr" || what == "arr" {
        Unit::Dollar
    } else {
        Unit::Count
    };
    let measured_by = if what == "actives" { "count" } else { what };
    [
        ("set_to_renew", "Set to renew"),
        ("set_to_cancel", "Set to cancel"),
        ("billing_issue", "Billing issue"),
    ]
    .into_iter()
    .map(|(id, name)| MeasureDef {
        id: id.to_owned(),
        display_name: name.to_owned(),
        description: format!("{name}: subscriptions in this state, measured by {measured_by}."),
        unit,
        decimal_precision: if unit == Unit::Dollar { 2 } else { 0 },
        chartable: true,
        tabulable: true,
        flow: false,
    })
    .collect()
}

fn subscription_status_points(
    d: &Prepared,
    f: &Frame,
    sel: &HashMap<String, String>,
) -> Vec<SeriesPoint> {
    let what = sel
        .get("status_measure")
        .map(String::as_str)
        .unwrap_or("actives");
    stock(f, |at| {
        let mut renew = 0.0;
        let mut cancel = 0.0;
        let mut issue = 0.0;
        for (si, s) in d.subs().iter().enumerate() {
            let p = if what == "trials" {
                d.trial_at(si, at)
            } else {
                d.paid_at(si, at)
            };
            let Some(p) = p else { continue };
            let value = match what {
                "mrr" => p.monthly,
                "arr" => p.monthly * 12.0,
                _ => 1.0,
            };
            let _ = s;
            match d.status_at(si, at) {
                Status::SetToRenew => renew += value,
                Status::SetToCancel => cancel += value,
                Status::BillingIssue => issue += value,
            }
        }
        vec![Some(renew), Some(cancel), Some(issue)]
    })
}

// ── Trials ─────────────────────────────────────────────────────────────────────────────────────

pub(crate) fn trial_starters(d: &Prepared) -> Vec<Member<usize>> {
    (0..d.subs().len())
        .filter_map(|i| {
            let s = &d.subs()[i];
            s.trial_start.map(|at| Member {
                at,
                item: i,
                window_end: s.trial_end.map(|e| e as f64).unwrap_or(f64::INFINITY),
            })
        })
        .collect()
}

pub(crate) fn once_per_customer(d: &Prepared, subs: &[usize]) -> Vec<usize> {
    let mut sorted: Vec<usize> = subs.to_vec();
    sorted.sort_by_key(|&i| d.subs()[i].trial_start.unwrap_or(i64::MAX));
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for i in sorted {
        let c = &d.subs()[i].customer_id;
        if seen.insert(c.clone()) {
            out.push(i);
        }
    }
    out
}

pub(crate) fn last_opt_out(d: &Prepared, sub: usize) -> Option<i64> {
    let s = &d.subs()[sub];
    let start = s.trial_start?;
    let end = s.trial_end.map(|e| e as f64).unwrap_or(f64::INFINITY);
    let mut out: Option<i64> = None;
    for e in d.lifecycle_of(&s.customer_id, &s.store, &s.product_id) {
        if (e.at as f64) < start as f64 || e.at as f64 >= end {
            continue;
        }
        match e.kind {
            LifecycleType::Cancellation => out = Some(e.at),
            LifecycleType::Uncancellation => out = None,
            LifecycleType::BillingIssue => {}
        }
    }
    out
}

pub(crate) fn billing_issue_in_trial(d: &Prepared, sub: usize) -> bool {
    let s = &d.subs()[sub];
    let Some(start) = s.trial_start else {
        return false;
    };
    let end = s.trial_end.map(|e| e as f64).unwrap_or(f64::INFINITY) + DAY as f64;
    d.lifecycle_of(&s.customer_id, &s.store, &s.product_id)
        .iter()
        .any(|e| {
            e.kind == LifecycleType::BillingIssue
                && e.at as f64 >= start as f64
                && (e.at as f64) <= end
        })
}

// ── Customers and conversion ───────────────────────────────────────────────────────────────────

pub(crate) fn conversion_days(sel: &HashMap<String, String>) -> f64 {
    selector_days(
        sel.get("conversion_timeframe")
            .map(String::as_str)
            .unwrap_or("7_days"),
    )
}

pub(crate) fn lifetime_days(sel: &HashMap<String, String>) -> f64 {
    selector_days(
        sel.get("customer_lifetime")
            .map(String::as_str)
            .unwrap_or("30_days"),
    )
}

pub(crate) fn new_customers(d: &Prepared, days: f64) -> Vec<Member<String>> {
    d.cohort_date()
        .iter()
        .map(|(id, at)| Member {
            at: *at,
            item: id.clone(),
            window_end: window_end(*at, days),
        })
        .collect()
}

pub(crate) fn first_payment<'a>(d: &'a Prepared, id: &str) -> Option<&'a ChartTx> {
    d.txs_of(id).iter().find(|t| is_paid_kind(t.kind))
}

pub(crate) fn paid_in_window(d: &Prepared, id: &str, end: f64) -> bool {
    let Some(p) = first_payment(d, id) else {
        return false;
    };
    if p.at as f64 >= end {
        return false;
    }
    match d.refunded_at(p) {
        Some(r) => r as f64 >= end,
        None => true,
    }
}

/// Revenue of a customer in `[from, to)`, as gross, net of taxes or proceeds.
pub(crate) fn revenue_in(
    d: &Prepared,
    id: &str,
    from: f64,
    to: f64,
    revenue_type: Option<&str>,
) -> f64 {
    d.txs_of(id)
        .iter()
        .filter(|t| {
            t.at as f64 >= from && (t.at as f64) < to && t.at <= d.now() && t.kind != TxKind::Trial
        })
        .map(|t| d.money(t) * revenue_type_factor(t, revenue_type))
        .sum()
}

// ── Paywalls ───────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub(crate) struct Pair {
    pub customer_id: String,
    pub paywall: String,
    pub first: i64,
    pub conversion: Option<ChartTx>,
    pub initiated: bool,
}

/// Customer–paywall pairs by first impression, with their first conversion on calendar days 0–3.
pub(crate) fn pairs(d: &Prepared) -> Vec<Pair> {
    let mut map: Vec<Pair> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for e in d.sdk_by_time() {
        if e.kind != "paywall_impression" {
            continue;
        }
        let Some(customer) = &e.customer_id else {
            continue;
        };
        let k = format!("{}|{}", customer, e.paywall_id.as_deref().unwrap_or(""));
        if let std::collections::hash_map::Entry::Vacant(slot) = index.entry(k) {
            slot.insert(map.len());
            map.push(Pair {
                customer_id: customer.clone(),
                paywall: e.paywall_id.clone().unwrap_or_default(),
                first: e.at,
                conversion: None,
                initiated: false,
            });
        }
    }
    let mut initiated: HashMap<String, Vec<i64>> = HashMap::new();
    for e in d.sdk_by_time() {
        if e.kind == "paywall_purchase_initiated"
            && let Some(c) = &e.customer_id
        {
            initiated
                .entry(format!("{}|{}", c, e.paywall_id.as_deref().unwrap_or("")))
                .or_default()
                .push(e.at);
        }
    }
    let mut out = Vec::with_capacity(map.len());
    for mut p in map {
        let end = window_end(p.first, 3.0);
        let start = day_start(p.first) as f64;
        p.conversion = d
            .txs_of(&p.customer_id)
            .iter()
            .find(|t| is_conversion_kind(t.kind) && t.at as f64 >= start && (t.at as f64) < end)
            .cloned();
        let k = format!("{}|{}", p.customer_id, p.paywall);
        p.initiated = initiated
            .get(&k)
            .is_some_and(|ats| ats.iter().any(|&at| at >= p.first && (at as f64) < end));
        out.push(p);
    }
    out
}

fn trial_of<'a>(d: &'a Prepared, t: &ChartTx) -> Option<&'a Sub> {
    d.subs_of(&t.customer_id)
        .iter()
        .map(|&i| d.sub(i))
        .find(|s| s.store == t.store && s.product_id == t.product_id && s.trial_start == Some(t.at))
}

// ── Cohort tables ──────────────────────────────────────────────────────────────────────────────

const MAX_AGE: usize = 24;

pub(crate) fn cohort_members(d: &Prepared, how: &str) -> Vec<(String, i64)> {
    if how == "new_customers" {
        return d.cohort_date().to_vec();
    }
    let mut out = Vec::new();
    for c in &d.input.customers {
        let t = d.txs_of(&c.id).iter().find(|x| {
            if how == "initial_conversions" {
                is_conversion_kind(x.kind)
            } else {
                is_paid_kind(x.kind)
            }
        });
        if let Some(t) = t {
            out.push((c.id.clone(), t.at));
        }
    }
    out
}

/// Items grouped by the period whose window holds their time (windows are ordered and do not
/// overlap).
fn by_bucket<T: Clone>(f: &Frame, items: &[T], at: impl Fn(&T) -> i64) -> Vec<(Bucket, Vec<T>)> {
    let mut sorted: Vec<T> = items.to_vec();
    sorted.sort_by_key(|x| at(x));
    f.buckets
        .iter()
        .map(|b| {
            let w = f.window(*b);
            (b.to_owned(), within(&sorted, |x| at(x), w.0, w.1).to_vec())
        })
        .collect()
}

fn explorer_output(
    rows: Vec<CohortRow>,
    how: &str,
    measure_name: &str,
    unit: Unit,
    predicted: bool,
) -> CohortOutput {
    let size = match how {
        "new_customers" => "New Customers",
        "initial_conversions" => "Initial Conversions",
        "new_paying_customers" => "New Paying Customers",
        _ => "Customers",
    };
    let cols = rows
        .iter()
        .map(|r| r.cells.len().saturating_sub(1))
        .max()
        .unwrap_or(0);
    let mut periods = vec![CohortPeriod {
        display_name: size.to_owned(),
        description: "Customers in the cohort.".to_owned(),
        unit: Unit::Count,
        decimal_precision: 0,
        scale: Scale::Absolute,
    }];
    for i in 0..cols {
        periods.push(CohortPeriod {
            display_name: format!("Month {i}"),
            description: format!(
                "{measure_name}{} through month {i} of each customer's age.",
                if predicted {
                    " (realized, then predicted)"
                } else {
                    ""
                }
            ),
            unit,
            decimal_precision: if unit == Unit::Count { 0 } else { 2 },
            scale: Scale::Absolute,
        });
    }
    CohortOutput {
        periods,
        measure: MeasureDef {
            id: "value".to_owned(),
            display_name: measure_name.to_owned(),
            description: format!("{measure_name} by month of customer age."),
            unit,
            decimal_precision: if unit == Unit::Count { 0 } else { 2 },
            chartable: true,
            tabulable: true,
            flow: false,
        },
        rows,
    }
}

fn cohort_explorer(d: &Prepared, f: &Frame, sel: &HashMap<String, String>) -> CohortOutput {
    let how = sel
        .get("cohorting_date")
        .map(String::as_str)
        .unwrap_or("new_customers");
    let what = sel
        .get("cohort_measure")
        .map(String::as_str)
        .unwrap_or("realized_ltv_per_customer");
    let money = !["retained_subscriptions", "subscriptions_set_to_renew"].contains(&what);
    let cumulative = what == "realized_ltv" || what == "realized_ltv_per_customer";
    let members = cohort_members(d, how);
    let map: HashMap<String, i64> = members.iter().cloned().collect();
    let buckets = by_bucket(f, &members, |m| m.1);
    let oldest = f.buckets.first().map(|b| b.start).unwrap_or(d.now());
    let mut ages = 0_usize;
    while ages < MAX_AGE && add_months(oldest, ages as i64 + 1) <= d.now() {
        ages += 1;
    }
    let mut rows = Vec::with_capacity(buckets.len());
    for (b, list) in buckets {
        let ids: Vec<&(String, i64)> = list.iter().collect();
        let mut cells = vec![CohortCell {
            value: Some(ids.len() as f64),
            incomplete: f.clipped(b),
            predicted: false,
        }];
        for n in 0..=ages {
            if add_months(b.start, n as i64) > d.now() || ids.is_empty() {
                cells.push(CohortCell {
                    value: None,
                    incomplete: true,
                    predicted: false,
                });
                continue;
            }
            let mut v = 0.0;
            for (id, _) in &ids {
                let c = map[id];
                let from = if cumulative {
                    c as f64
                } else {
                    add_months(c, n as i64) as f64
                };
                let to = add_months(c, n as i64 + 1) as f64;
                if money {
                    let kind = if what == "proceeds" || what == "revenue_net_of_taxes" {
                        Some(what)
                    } else {
                        Some("revenue")
                    };
                    v += revenue_in(d, id, from, to, kind);
                    continue;
                }
                let at = (to as i64).min(d.now() + 1) - 1;
                for &si in d.subs_of(id) {
                    if d.paid_at(si, at).is_some()
                        && (what == "retained_subscriptions"
                            || d.status_at(si, at) == Status::SetToRenew)
                    {
                        v += 1.0;
                    }
                }
            }
            let value = if what == "realized_ltv_per_customer" {
                v / ids.len() as f64
            } else {
                v
            };
            let incomplete =
                f.clipped(b) || add_months(b.end.min(f.req.range_end), n as i64 + 1) > d.now() + 1;
            cells.push(CohortCell {
                value: Some(value),
                incomplete,
                predicted: false,
            });
        }
        rows.push(CohortRow {
            start: b.start,
            cells,
        });
    }
    let measure_name = match what {
        "revenue" => "Revenue",
        "revenue_net_of_taxes" => "Revenue (net of taxes)",
        "proceeds" => "Proceeds",
        "realized_ltv" => "Realized LTV",
        "realized_ltv_per_customer" => "Realized LTV / Customer",
        "retained_subscriptions" => "Retained Subscriptions",
        "subscriptions_set_to_renew" => "Subscriptions Set to Renew",
        other => other,
    };
    let unit = if money { Unit::Dollar } else { Unit::Count };
    explorer_output(rows, how, measure_name, unit, false)
}

fn prediction_explorer(d: &Prepared, f: &Frame, sel: &HashMap<String, String>) -> CohortOutput {
    let how = sel
        .get("cohorting_date")
        .map(String::as_str)
        .unwrap_or("new_customers");
    let members = cohort_members(d, how);
    let map: HashMap<String, i64> = members.iter().cloned().collect();
    let buckets = by_bucket(f, &members, |m| m.1);
    let mut realized: Vec<Vec<Option<(f64, bool)>>> = Vec::new();
    for (b, list) in &buckets {
        let mut row: Vec<Option<(f64, bool)>> = Vec::with_capacity(MAX_AGE + 1);
        for n in 0..=MAX_AGE {
            if list.is_empty() || add_months(b.start, n as i64) > d.now() {
                row.push(None);
                continue;
            }
            let mut v = 0.0;
            for (id, _) in list {
                let c = map[id];
                v += revenue_in(d, id, c as f64, add_months(c, n as i64 + 1) as f64, None);
            }
            let complete = !f.clipped(*b) && add_months(b.end, n as i64 + 1) <= d.now() + 1;
            row.push(Some((v / list.len() as f64, complete)));
        }
        realized.push(row);
    }
    let mut growth = [1.0_f64; MAX_AGE + 1];
    for n in 1..=MAX_AGE {
        let mut num = 0.0;
        let mut den = 0.0;
        for row in &realized {
            let a = row[n - 1];
            let c = row[n];
            if let (Some((av, true)), Some((cv, true))) = (a, c)
                && av > 0.0
            {
                num += cv;
                den += av;
            }
        }
        growth[n] = if den > 0.0 { num / den } else { 1.0 };
    }
    let mut rows = Vec::with_capacity(buckets.len());
    for (i, (b, list)) in buckets.iter().enumerate() {
        let r = &realized[i];
        let mut cells = vec![CohortCell {
            value: Some(list.len() as f64),
            incomplete: f.clipped(*b),
            predicted: false,
        }];
        let mut last: Option<f64> = None;
        for n in 0..=MAX_AGE {
            if let Some((value, complete)) = r[n] {
                last = Some(value);
                cells.push(CohortCell {
                    value: Some(value),
                    incomplete: !complete,
                    predicted: false,
                });
                continue;
            }
            if last.is_none() || list.is_empty() {
                cells.push(CohortCell {
                    value: None,
                    incomplete: true,
                    predicted: false,
                });
                continue;
            }
            last = Some(last.expect("checked") * growth[n]);
            cells.push(CohortCell {
                value: last,
                incomplete: true,
                predicted: true,
            });
        }
        rows.push(CohortRow {
            start: b.start,
            cells,
        });
    }
    explorer_output(rows, how, "LTV / Customer", Unit::Dollar, true)
}

/// When paid period `k` (0-based) would start, from the product duration or the first paid
/// period's length.
fn retention_len(d: &Prepared, sub: usize, k: i64) -> i64 {
    let s = d.sub(sub);
    let Some(paid_start) = s.paid_start else {
        return i64::MAX;
    };
    let first = s
        .periods
        .iter()
        .find(|p| !p.trial)
        .expect("a subscription with a paid start has a paid period");
    if let Some(duration) = &s.duration
        && let Some([y, mo, w, da]) = crate::time::iso_duration_parts(duration)
    {
        let months = (y * 12.0 + mo) as i64;
        let days_n = ((w * 7.0 + da) as i64) * DAY;
        return add_months(paid_start, months * k) + days_n * k;
    }
    paid_start + k * DAY.max((first.end - first.start as f64) as i64)
}

fn subscription_retention(d: &Prepared, f: &Frame, sel: &HashMap<String, String>) -> CohortOutput {
    let relative = sel
        .get("retention_scale")
        .map(String::as_str)
        .unwrap_or("relative")
        == "relative";
    let subs: Vec<usize> = (0..d.subs().len())
        .filter(|&i| d.sub(i).paid_start.is_some())
        .collect();
    let rows_by_bucket = by_bucket(f, &subs, |&i| d.sub(i).paid_start.unwrap_or(i64::MAX));
    let mut cols = 0_usize;
    for (_, list) in &rows_by_bucket {
        for &si in list {
            let mut k = 1_i64;
            while k < MAX_AGE as i64 && retention_len(d, si, k) <= d.now() {
                k += 1;
            }
            cols = cols.max(k as usize);
        }
    }
    let mut periods = vec![CohortPeriod {
        display_name: "Subscriptions".to_owned(),
        description: "New paid subscriptions in the cohort.".to_owned(),
        unit: Unit::Count,
        decimal_precision: 0,
        scale: Scale::Absolute,
    }];
    for k in 0..cols {
        periods.push(CohortPeriod {
            display_name: format!("Period {k}"),
            description: if k == 0 {
                "The first paid period.".to_owned()
            } else {
                format!(
                    "Paid period {k} after {k} renewal{}.",
                    if k > 1 { "s" } else { "" }
                )
            },
            unit: if relative { Unit::Percent } else { Unit::Count },
            decimal_precision: if relative { 1 } else { 0 },
            scale: if relative {
                Scale::Relative
            } else {
                Scale::Absolute
            },
        });
    }
    let mut rows = Vec::with_capacity(rows_by_bucket.len());
    for (b, list) in rows_by_bucket {
        let mut cells = vec![CohortCell {
            value: Some(list.len() as f64),
            incomplete: f.clipped(b),
            predicted: false,
        }];
        for k in 0..cols {
            let chance: Vec<usize> = list
                .iter()
                .copied()
                .filter(|&si| retention_len(d, si, k as i64) <= d.now())
                .collect();
            let reached = |si: usize| {
                d.sub(si)
                    .periods
                    .iter()
                    .filter(|p| !p.trial && p.end > p.start as f64)
                    .count()
            };
            let got = chance.iter().filter(|&&si| reached(si) > k).count();
            let value = if chance.is_empty() {
                None
            } else if relative {
                Some((got as f64 / chance.len() as f64) * 100.0)
            } else {
                Some(got as f64)
            };
            cells.push(CohortCell {
                value,
                incomplete: chance.is_empty() || chance.len() < list.len(),
                predicted: false,
            });
        }
        rows.push(CohortRow {
            start: b.start,
            cells,
        });
    }
    CohortOutput {
        periods,
        measure: MeasureDef {
            id: "retention".to_owned(),
            display_name: "Retention".to_owned(),
            description: "Subscriptions that reached each paid period.".to_owned(),
            unit: if relative { Unit::Percent } else { Unit::Count },
            decimal_precision: if relative { 1 } else { 0 },
            chartable: true,
            tabulable: true,
            flow: false,
        },
        rows,
    }
}

// ── Dispatch ───────────────────────────────────────────────────────────────────────────────────

type SeriesResult = (Option<Vec<MeasureDef>>, Vec<SeriesPoint>);

/// Computes one chart for already filtered rows.
pub fn compute_chart(
    def: &ChartDef,
    data: &Prepared,
    frame: &Frame,
    selectors: &HashMap<String, String>,
) -> ChartOutput {
    let sel = def.merged_selectors(selectors);
    match def.name.as_str() {
        "cohort_explorer" => return ChartOutput::Cohort(cohort_explorer(data, frame, &sel)),
        "prediction_explorer" => {
            return ChartOutput::Cohort(prediction_explorer(data, frame, &sel));
        }
        "subscription_retention" => {
            return ChartOutput::Cohort(subscription_retention(data, frame, &sel));
        }
        _ => {}
    }
    let Some((measures, points)) = series_chart(&def.name, data, frame, &sel) else {
        panic!("No computation for chart {}", def.name);
    };
    let mut measures = measures.unwrap_or_else(|| def.measures.clone());
    if def.name == "revenue"
        && let Some(t) = sel.get("revenue_type")
        && t != "revenue"
    {
        let name = if t == "proceeds" {
            "Proceeds"
        } else {
            "Revenue (net of taxes)"
        };
        if let Some(first) = measures.first_mut() {
            first.display_name = name.to_owned();
        }
    }
    ChartOutput::Series(SeriesOutput { measures, points })
}

fn series_chart(
    name: &str,
    d: &Prepared,
    f: &Frame,
    sel: &HashMap<String, String>,
) -> Option<SeriesResult> {
    let revenue = || (None, revenue_points(d, f, sel));
    let out = match name {
        "revenue" => revenue(),
        "arr" => (None, stock(f, |at| vec![Some(mrr_at(d, at) * 12.0)])),
        "mrr" => (None, stock(f, |at| vec![Some(mrr_at(d, at))])),
        "mrr_movement" => (None, movement_points(d, f)),
        "non-subscription_purchases" => (
            None,
            flow(f, |w| {
                vec![Some(
                    within(d.txs_by_time(), tx_at, w.0, w.1)
                        .iter()
                        .filter(|t| t.kind == TxKind::OneTime)
                        .count() as f64,
                )]
            }),
        ),
        "ad_revenue" => (None, flow(f, |w| vec![Some(ad_totals(d, w).revenue)])),
        "actives" => (
            None,
            stock(f, |at| {
                vec![Some(
                    (0..d.subs().len())
                        .filter(|&i| d.paid_at(i, at).is_some())
                        .count() as f64,
                )]
            }),
        ),
        "actives_movement" => (
            None,
            flow(f, |w| {
                let mut nw = 0.0;
                let mut resub = 0.0;
                let mut churned = 0.0;
                for x in within(d.moves_by_time(), |m| m.at, w.0, w.1) {
                    match x.category {
                        Category::New => nw += 1.0,
                        Category::Resubscription => resub += 1.0,
                        Category::Churn | Category::Recovery => churned += x.actives as f64,
                        _ => {}
                    }
                }
                vec![
                    Some(nw),
                    Some(resub),
                    Some(churned),
                    Some(nw + resub + churned),
                ]
            }),
        ),
        "actives_new" => (
            None,
            flow(f, |w| {
                let mut trial_conversion = 0.0;
                let mut new = 0.0;
                let mut product_change = 0.0;
                let mut resubscription = 0.0;
                for x in within(d.moves_by_time(), |m| m.at, w.0, w.1) {
                    match x.kind {
                        MoveType::TrialConversion => trial_conversion += 1.0,
                        MoveType::New => new += 1.0,
                        MoveType::ProductChange => product_change += 1.0,
                        MoveType::Resubscription => resubscription += 1.0,
                        _ => {}
                    }
                }
                vec![
                    Some(trial_conversion + new + product_change + resubscription),
                    Some(trial_conversion),
                    Some(new),
                    Some(product_change),
                    Some(resubscription),
                ]
            }),
        ),
        "subscription_status" => {
            let what = sel
                .get("status_measure")
                .map(String::as_str)
                .unwrap_or("actives");
            (
                Some(subscription_status_measures(what)),
                subscription_status_points(d, f, sel),
            )
        }
        "ad_rpm" => (
            None,
            flow(f, |w| {
                let a = ad_totals(d, w);
                vec![
                    if a.impressions > 0.0 {
                        Some(a.revenue / a.impressions * 1000.0)
                    } else {
                        None
                    },
                    Some(a.revenue),
                    Some(a.impressions),
                ]
            }),
        ),
        "ad_impressions" => (None, flow(f, |w| vec![Some(ad_totals(d, w).impressions)])),
        "ad_clicks" => (None, flow(f, |w| vec![Some(ad_totals(d, w).clicks)])),
        "ad_fill_rate" => (
            None,
            flow(f, |w| {
                let a = ad_totals(d, w);
                vec![
                    rate(a.loaded, a.loaded + a.failed),
                    Some(a.loaded + a.failed),
                    Some(a.loaded),
                ]
            }),
        ),
        "ad_ctr" => (
            None,
            flow(f, |w| {
                let a = ad_totals(d, w);
                vec![
                    rate(a.clicks, a.impressions),
                    Some(a.clicks),
                    Some(a.impressions),
                ]
            }),
        ),
        "ad_monetized_customers" => (
            None,
            flow(f, |w| {
                let a = ad_totals(d, w);
                if w.1 > w.0 {
                    vec![Some(a.dau / a.day_count)]
                } else {
                    vec![None]
                }
            }),
        ),
        "ad_arpdau" => (
            None,
            flow(f, |w| {
                let a = ad_totals(d, w);
                vec![div(a.revenue, a.dau)]
            }),
        ),
        "ltv_per_customer" => (
            None,
            cohort_series(d, f, new_customers(d, lifetime_days(sel)), |ids| {
                let days = lifetime_days(sel);
                let mut rev = 0.0;
                for id in ids {
                    let c = d.cohort_at(id).expect("member is a known customer");
                    rev += revenue_in(d, id, day_start(c) as f64, window_end(c, days), None);
                }
                vec![
                    div(rev, ids.len() as f64),
                    Some(rev),
                    Some(ids.len() as f64),
                ]
            }),
        ),
        "ltv_per_paying_customer" => (
            None,
            cohort_series(d, f, new_customers(d, lifetime_days(sel)), |ids| {
                let days = lifetime_days(sel);
                let mut rev = 0.0;
                let mut paying = 0.0;
                for id in ids {
                    let c = d.cohort_at(id).expect("member is a known customer");
                    let end = window_end(c, days);
                    rev += revenue_in(d, id, day_start(c) as f64, end, None);
                    if paid_in_window(d, id, end) {
                        paying += 1.0;
                    }
                }
                vec![div(rev, paying), Some(rev), Some(paying)]
            }),
        ),
        "customers_new" => (
            None,
            flow(f, |w| {
                vec![Some(within(d.cohort_times(), |t| *t, w.0, w.1).len() as f64)]
            }),
        ),
        "customers_active" => (
            None,
            flow(f, |w| {
                let mut ids: HashSet<&str> = HashSet::new();
                for a in within(d.activity_by_time(), |a| a.day, w.0 - DAY + 1, w.1) {
                    ids.insert(&a.customer_id);
                }
                vec![Some(ids.len() as f64)]
            }),
        ),
        "initial_conversion" => (
            None,
            cohort_series(d, f, new_customers(d, conversion_days(sel)), |ids| {
                let days = conversion_days(sel);
                let mut n = 0.0;
                for id in ids {
                    let end = window_end(d.cohort_at(id).expect("known"), days);
                    if d.txs_of(id)
                        .iter()
                        .any(|t| is_conversion_kind(t.kind) && (t.at as f64) < end)
                    {
                        n += 1.0;
                    }
                }
                vec![rate(n, ids.len() as f64), Some(n), Some(ids.len() as f64)]
            }),
        ),
        "conversion_to_paying" => (
            None,
            cohort_series(d, f, new_customers(d, conversion_days(sel)), |ids| {
                let days = conversion_days(sel);
                let n = ids
                    .iter()
                    .filter(|id| {
                        paid_in_window(d, id, window_end(d.cohort_at(id).expect("known"), days))
                    })
                    .count() as f64;
                vec![rate(n, ids.len() as f64), Some(n), Some(ids.len() as f64)]
            }),
        ),
        "trial_conversion" => (
            None,
            cohort_series(
                d,
                f,
                d.cohort_date()
                    .iter()
                    .map(|(id, at)| {
                        let running = d.subs_of(id).iter().any(|&i| {
                            let s = d.sub(i);
                            s.trial_start.is_some()
                                && s.trial_end.map(|e| e as f64).unwrap_or(f64::INFINITY)
                                    > d.now() as f64
                                && s.paid_start.is_none()
                        });
                        Member {
                            at: *at,
                            item: id.clone(),
                            window_end: if running { f64::INFINITY } else { *at as f64 },
                        }
                    })
                    .collect(),
                |ids| {
                    let mut converted = 0.0;
                    let mut set_to_convert = 0.0;
                    let mut set_to_cancel = 0.0;
                    let mut billing_issue = 0.0;
                    let mut abandoned = 0.0;
                    let mut started = 0.0;
                    for id in ids {
                        let mine: Vec<usize> = d
                            .subs_of(id)
                            .iter()
                            .copied()
                            .filter(|&i| d.sub(i).trial_start.is_some())
                            .collect();
                        if mine.is_empty() {
                            continue;
                        }
                        started += 1.0;
                        let mut statuses = Vec::new();
                        for si in mine {
                            let s = d.sub(si);
                            if s.paid_start.is_some() {
                                statuses.push(StatusRank::Converted);
                            } else if s.trial_end.map(|e| e as f64).unwrap_or(f64::INFINITY)
                                > d.now() as f64
                            {
                                let st = s.state.map(|i| &d.input.sub_states[i]);
                                statuses.push(if st.is_some_and(|st| st.billing_issue) {
                                    StatusRank::BillingIssue
                                } else if st.is_some_and(|st| !st.auto_renew) {
                                    StatusRank::SetToCancel
                                } else {
                                    StatusRank::SetToConvert
                                });
                            } else {
                                statuses.push(if billing_issue_in_trial(d, si) {
                                    StatusRank::BillingIssue
                                } else {
                                    StatusRank::Abandoned
                                });
                            }
                        }
                        let first = [
                            StatusRank::Converted,
                            StatusRank::SetToConvert,
                            StatusRank::SetToCancel,
                            StatusRank::BillingIssue,
                            StatusRank::Abandoned,
                        ]
                        .into_iter()
                        .find(|r| statuses.contains(r))
                        .expect("statuses is not empty");
                        match first {
                            StatusRank::Converted => converted += 1.0,
                            StatusRank::SetToConvert => set_to_convert += 1.0,
                            StatusRank::SetToCancel => set_to_cancel += 1.0,
                            StatusRank::BillingIssue => billing_issue += 1.0,
                            StatusRank::Abandoned => abandoned += 1.0,
                        }
                    }
                    vec![
                        Some(ids.len() as f64),
                        Some(started),
                        Some(converted),
                        Some(set_to_convert),
                        Some(set_to_cancel),
                        Some(billing_issue),
                        Some(abandoned),
                        rate(started, ids.len() as f64),
                        rate(converted, started),
                    ]
                },
            ),
        ),
        "trial_conversion_rate" => (
            None,
            cohort_series(d, f, trial_starters(d), |subs| {
                let firsts = once_per_customer(d, subs);
                let mut by_customer: HashMap<&str, Vec<usize>> = HashMap::new();
                for &si in subs {
                    by_customer
                        .entry(d.sub(si).customer_id.as_str())
                        .or_default()
                        .push(si);
                }
                let mut conv = 0.0;
                let mut pending = 0.0;
                for &si in &firsts {
                    let s = d.sub(si);
                    let mine = by_customer
                        .get(s.customer_id.as_str())
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    if mine.iter().any(|&x| {
                        let s = d.sub(x);
                        s.paid_start.is_some()
                            && s.trial_end
                                .is_some_and(|t| s.paid_start.expect("checked") >= t - 1)
                    }) {
                        conv += 1.0;
                    } else if mine.iter().any(|&x| {
                        d.sub(x).trial_end.map(|e| e as f64).unwrap_or(0.0) > d.now() as f64
                    }) {
                        pending += 1.0;
                    }
                }
                vec![
                    rate(conv, firsts.len() as f64),
                    Some(firsts.len() as f64),
                    Some(conv),
                    Some(pending),
                ]
            }),
        ),
        "trial_cancellation" => (
            None,
            cohort_series(d, f, trial_starters(d), |subs| {
                let limit = selector_days(
                    sel.get("cancellation_timeframe")
                        .map(String::as_str)
                        .unwrap_or("7_days"),
                ) * DAY as f64;
                let firsts = once_per_customer(d, subs);
                let mut cancels = 0.0;
                let mut billing = 0.0;
                let mut elapsed = 0.0;
                for &si in &firsts {
                    let s = d.sub(si);
                    if s.paid_start.is_some()
                        || (s.trial_end.map(|e| e as f64).unwrap_or(f64::INFINITY)) > d.now() as f64
                    {
                        continue;
                    }
                    let opt = last_opt_out(d, si);
                    if let Some(opt) = opt
                        && (opt as f64) - (s.trial_start.expect("trial") as f64) <= limit
                    {
                        cancels += 1.0;
                        continue;
                    }
                    if billing_issue_in_trial(d, si) {
                        billing += 1.0;
                    } else {
                        elapsed += 1.0;
                    }
                }
                vec![
                    rate(cancels, firsts.len() as f64),
                    Some(firsts.len() as f64),
                    Some(cancels),
                    Some(billing),
                    Some(elapsed),
                ]
            }),
        ),
        "paywall_encounter" => (
            None,
            cohort_series(d, f, new_customers(d, 14.0), |ids| {
                let first = d.first_impression();
                let share = |k: f64| {
                    let n = ids
                        .iter()
                        .filter(|id| {
                            let Some(&t) = first.get(*id) else {
                                return false;
                            };
                            (t as f64) < window_end(d.cohort_at(id).expect("known"), k)
                        })
                        .count() as f64;
                    rate(n, ids.len() as f64)
                };
                vec![
                    share(0.0),
                    share(1.0),
                    share(3.0),
                    share(7.0),
                    share(14.0),
                    Some(ids.len() as f64),
                ]
            }),
        ),
        "paywall_conversion" => (
            None,
            cohort_series(
                d,
                f,
                pairs(d)
                    .into_iter()
                    .map(|p| {
                        let first = p.first;
                        Member {
                            at: first,
                            item: p,
                            window_end: window_end(first, 3.0).max(window_end(first, 3.0)),
                        }
                    })
                    .collect(),
                |ps| {
                    let mut init = 0.0;
                    let mut paid = 0.0;
                    let mut trial_starts = 0.0;
                    let mut trial_conv = 0.0;
                    for p in ps {
                        let Some(conversion) = &p.conversion else {
                            continue;
                        };
                        init += 1.0;
                        if conversion.kind == TxKind::Trial {
                            trial_starts += 1.0;
                            if trial_of(d, conversion).is_some_and(|s| s.paid_start.is_some()) {
                                trial_conv += 1.0;
                                paid += 1.0;
                            }
                        } else {
                            paid += 1.0;
                        }
                    }
                    let n = ps.len() as f64;
                    vec![
                        rate(init, n),
                        rate(paid, n),
                        rate(trial_starts, n),
                        rate(trial_conv, n),
                        Some(n),
                        Some(init),
                        Some(paid),
                        Some(trial_starts),
                        Some(trial_conv),
                    ]
                },
            ),
        ),
        "paywall_ltv" => (
            None,
            cohort_series(
                d,
                f,
                pairs(d)
                    .into_iter()
                    .map(|p| {
                        let first = p.first;
                        Member {
                            at: first,
                            item: p,
                            window_end: window_end(first, 3.0)
                                .max(window_end(first, lifetime_days(sel))),
                        }
                    })
                    .collect(),
                |ps| {
                    let days = lifetime_days(sel);
                    let mut rev = 0.0;
                    let mut conv = 0.0;
                    for p in ps {
                        if p.conversion.is_none() {
                            continue;
                        }
                        conv += 1.0;
                        rev += revenue_in(
                            d,
                            &p.customer_id,
                            day_start(p.first) as f64,
                            window_end(p.first, days),
                            None,
                        );
                    }
                    vec![
                        div(rev, ps.len() as f64),
                        div(rev, conv),
                        Some(rev),
                        Some(ps.len() as f64),
                    ]
                },
            ),
        ),
        "paywall_abandonment" => (
            None,
            cohort_series(
                d,
                f,
                pairs(d)
                    .into_iter()
                    .map(|p| {
                        let first = p.first;
                        Member {
                            at: first,
                            item: p,
                            window_end: window_end(first, 3.0),
                        }
                    })
                    .collect(),
                |ps| {
                    let mut bounce = 0.0;
                    let mut cancel = 0.0;
                    for p in ps {
                        if p.conversion.is_some() {
                            continue;
                        }
                        if p.initiated {
                            cancel += 1.0;
                        } else {
                            bounce += 1.0;
                        }
                    }
                    let n = ps.len() as f64;
                    vec![
                        rate(bounce + cancel, n),
                        rate(bounce, n),
                        rate(cancel, n),
                        Some(n),
                        Some(bounce),
                        Some(cancel),
                    ]
                },
            ),
        ),
        "trials" => (
            None,
            stock(f, |at| {
                vec![Some(
                    (0..d.subs().len())
                        .filter(|&i| d.trial_at(i, at).is_some())
                        .count() as f64,
                )]
            }),
        ),
        "trials_movement" => (
            None,
            flow(f, |w| {
                let nw =
                    within(d.trials_by_start(), |&i| d.trials()[i].start, w.0, w.1).len() as f64;
                let mut conv = 0.0;
                let mut exp = 0.0;
                for &i in within(d.trials_by_end(), |&i| d.trials()[i].end as i64, w.0, w.1) {
                    let t = &d.trials()[i];
                    if t.end > d.now() as f64 {
                        continue;
                    }
                    if t.converted {
                        conv -= 1.0;
                    } else {
                        exp -= 1.0;
                    }
                }
                vec![Some(nw), Some(conv), Some(exp), Some(nw + conv + exp)]
            }),
        ),
        "trials_new" => (
            None,
            flow(f, |w| {
                vec![Some(
                    within(d.trials_by_start(), |&i| d.trials()[i].start, w.0, w.1).len() as f64,
                )]
            }),
        ),
        "churn" => (
            None,
            f.buckets
                .iter()
                .map(|b| {
                    let w = f.window(*b);
                    let at_start = (0..d.subs().len())
                        .filter(|&i| d.paid_at(i, w.0 - 1).is_some())
                        .count() as f64;
                    let mut churned = 0.0;
                    for x in within(d.moves_by_time(), |m| m.at, w.0, w.1) {
                        if matches!(
                            x.category,
                            Category::Churn | Category::PairedOut | Category::Recovery
                        ) {
                            churned -= x.actives as f64;
                        }
                    }
                    SeriesPoint {
                        start: b.start,
                        values: vec![rate(churned, at_start), Some(at_start), Some(churned)],
                        incomplete: f.clipped(*b),
                    }
                })
                .collect(),
        ),
        "refund_rate" => (
            None,
            flow(f, |w| {
                let paid: Vec<&ChartTx> = within(d.txs_by_time(), tx_at, w.0, w.1)
                    .iter()
                    .filter(|t| is_paid_kind(t.kind))
                    .collect();
                let refunded = paid.iter().filter(|t| d.refunded_at(t).is_some()).count() as f64;
                vec![
                    rate(refunded, paid.len() as f64),
                    Some(paid.len() as f64),
                    Some(refunded),
                ]
            }),
        ),
        "refunds" => (
            None,
            flow(f, |w| {
                let mut money = 0.0;
                let mut n = 0.0;
                for t in within(d.txs_by_time(), tx_at, w.0, w.1) {
                    if t.kind == TxKind::Refund {
                        money -= d.money(t);
                        n += 1.0;
                    }
                    if t.kind == TxKind::RefundReversal {
                        money -= d.money(t);
                        n -= 1.0;
                    }
                }
                vec![Some(money), Some(n)]
            }),
        ),
        "refund_request" => (
            None,
            flow(f, |w| {
                let evs = &d.input.refund_events;
                let mut granted = 0.0;
                let mut declined = 0.0;
                let mut reversed = 0.0;
                let mut no_resolution = 0.0;
                let mut amount = 0.0;
                let mut total = 0.0;
                for r in evs {
                    if r.kind != RefundEventKind::Request || r.at < w.0 || r.at >= w.1 {
                        continue;
                    }
                    total += 1.0;
                    amount += r.usd.unwrap_or(0.0) * (d.input.fx)(r.purchased_at.unwrap_or(r.at));
                    let mut after: Vec<&crate::model::ChartRefundEvent> = evs
                        .iter()
                        .filter(|x| {
                            x.transaction_id == r.transaction_id
                                && x.kind != RefundEventKind::Request
                                && x.at >= r.at
                        })
                        .collect();
                    after.sort_by_key(|x| x.at);
                    let granted_at = after
                        .iter()
                        .find(|x| x.kind == RefundEventKind::Granted)
                        .map(|x| x.at);
                    if let Some(g) = granted_at {
                        if after
                            .iter()
                            .any(|x| x.kind == RefundEventKind::Reversed && x.at >= g)
                        {
                            reversed += 1.0;
                        } else {
                            granted += 1.0;
                        }
                    } else if after.iter().any(|x| x.kind == RefundEventKind::Declined)
                        || d.now() - r.at >= 2 * DAY
                    {
                        declined += 1.0;
                    } else {
                        no_resolution += 1.0;
                    }
                }
                vec![
                    Some(granted),
                    Some(declined),
                    Some(reversed),
                    Some(no_resolution),
                    Some(total),
                    Some(amount),
                ]
            }),
        ),
        "play_store_cancel_reasons" => {
            let mut reason_of: HashMap<String, String> = HashMap::new();
            for s in &d.input.sub_states {
                if s.store == "play_store" {
                    reason_of.insert(
                        format!("{}|{}", s.customer_id, s.product_id),
                        s.cancel_survey_reason
                            .clone()
                            .unwrap_or_else(|| "UNKNOWN".to_owned()),
                    );
                }
            }
            let mut measures: Vec<MeasureDef> = CANCEL_REASONS
                .iter()
                .map(|(id, display_name)| MeasureDef {
                    id: id.to_lowercase(),
                    display_name: (*display_name).to_owned(),
                    description: format!(
                        "Cancellations whose survey answer was \"{display_name}\"."
                    ),
                    unit: Unit::Count,
                    decimal_precision: 0,
                    chartable: true,
                    tabulable: true,
                    flow: true,
                })
                .collect();
            measures.push(MeasureDef {
                id: "cancellations".to_owned(),
                display_name: "Cancellations".to_owned(),
                description:
                    "Google Play subscriptions whose auto-renew was turned off in the period."
                        .to_owned(),
                unit: Unit::Count,
                decimal_precision: 0,
                chartable: false,
                tabulable: true,
                flow: true,
            });
            let points = flow(f, |w| {
                let mut counts: HashMap<&str, f64> = HashMap::new();
                let mut total = 0.0;
                for e in &d.input.lifecycle {
                    if e.kind != LifecycleType::Cancellation
                        || e.store != "play_store"
                        || e.at < w.0
                        || e.at >= w.1
                    {
                        continue;
                    }
                    let reason = reason_of
                        .get(&format!("{}|{}", e.customer_id, e.product_id))
                        .map(String::as_str)
                        .unwrap_or("UNKNOWN");
                    let known = CANCEL_REASONS.iter().find(|(id, _)| *id == reason);
                    let key = if known.is_some() {
                        reason
                    } else {
                        "CANCEL_SURVEY_REASON_OTHERS"
                    };
                    *counts.entry(key).or_default() += 1.0;
                    total += 1.0;
                }
                let mut values: Vec<Option<f64>> = CANCEL_REASONS
                    .iter()
                    .map(|(id, _)| Some(counts.get(*id).copied().unwrap_or(0.0)))
                    .collect();
                values.push(Some(total));
                values
            });
            (Some(measures), points)
        }
        "customer_center_survey_responses" => {
            let evs: Vec<&ChartSdkEvent> = d
                .input
                .sdk_events
                .iter()
                .filter(|e| e.kind == "customer_center_survey_option_chosen")
                .collect();
            let windows: Vec<(i64, i64)> = f.buckets.iter().map(|b| f.window(*b)).collect();
            let from = windows.iter().map(|w| w.0).min().unwrap_or(0);
            let to = windows.iter().map(|w| w.1).max().unwrap_or(0);
            let mut totals: HashMap<String, i64> = HashMap::new();
            for e in &evs {
                if e.at >= from && e.at < to {
                    *totals
                        .entry(e.survey_option_id.clone().unwrap_or_default())
                        .or_default() += 1;
                }
            }
            let mut options: Vec<(String, i64)> = totals.into_iter().collect();
            options.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let options: Vec<String> = options.into_iter().map(|(id, _)| id).collect();
            let mut measures = vec![MeasureDef {
                id: "responses".to_owned(),
                display_name: "Responses".to_owned(),
                description: "Survey answers in the period.".to_owned(),
                unit: Unit::Count,
                decimal_precision: 0,
                chartable: false,
                tabulable: true,
                flow: true,
            }];
            for id in &options {
                measures.push(MeasureDef {
                    id: format!("option:{id}"),
                    display_name: if id.is_empty() {
                        "Unknown option".to_owned()
                    } else {
                        id.clone()
                    },
                    description: format!("Answers that chose the option \"{id}\"."),
                    unit: Unit::Count,
                    decimal_precision: 0,
                    chartable: true,
                    tabulable: true,
                    flow: true,
                });
            }
            let points = flow(f, |w| {
                let mine: Vec<&&ChartSdkEvent> =
                    evs.iter().filter(|e| e.at >= w.0 && e.at < w.1).collect();
                let mut values = vec![Some(mine.len() as f64)];
                for id in &options {
                    values.push(Some(
                        mine.iter()
                            .filter(|e| e.survey_option_id.clone().unwrap_or_default() == *id)
                            .count() as f64,
                    ));
                }
                values
            });
            (Some(measures), points)
        }
        "app_store_save_outcomes" => (None, flow(f, |_| vec![Some(0.0), Some(0.0), Some(0.0)])),
        _ => return None,
    };
    Some(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusRank {
    Converted,
    SetToConvert,
    SetToCancel,
    BillingIssue,
    Abandoned,
}

/// Whether a chart has a computation.
pub fn has_computation(name: &str) -> bool {
    series_chart_names().contains(&name) || cohort_chart_names().contains(&name)
}

fn series_chart_names() -> &'static [&'static str] {
    &[
        "revenue",
        "arr",
        "mrr",
        "mrr_movement",
        "non-subscription_purchases",
        "ad_revenue",
        "actives",
        "actives_movement",
        "actives_new",
        "subscription_status",
        "ad_rpm",
        "ad_impressions",
        "ad_fill_rate",
        "ad_monetized_customers",
        "ad_clicks",
        "ad_ctr",
        "ad_arpdau",
        "ltv_per_customer",
        "ltv_per_paying_customer",
        "customers_new",
        "customers_active",
        "initial_conversion",
        "trial_conversion",
        "trial_conversion_rate",
        "conversion_to_paying",
        "paywall_encounter",
        "paywall_conversion",
        "paywall_ltv",
        "paywall_abandonment",
        "trials",
        "trials_movement",
        "trials_new",
        "trial_cancellation",
        "churn",
        "refund_rate",
        "refunds",
        "refund_request",
        "play_store_cancel_reasons",
        "customer_center_survey_responses",
        "app_store_save_outcomes",
    ]
}

fn cohort_chart_names() -> &'static [&'static str] {
    &[
        "cohort_explorer",
        "prediction_explorer",
        "subscription_retention",
    ]
}
