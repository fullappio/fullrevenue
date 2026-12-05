//! Chart filters, dimension values and segments, ported from `packages/core/src/charts/run.ts`.

use std::collections::{HashMap, HashSet};

use crate::catalog::{ChartDef, custom_attribute_key, is_custom_attribute_dim};
use crate::compute::{ChartOutput, ChartRequest, Frame, Prepared, compute_chart};
use crate::model::{
    ChartCustomer, ChartInput, ChartRefundEvent, ChartSdkEvent, ChartSubState, ChartTx,
    ProductIndex, TxKind,
};
use crate::periods::{ad_revenue_tag, is_period_dim, tag_value, tx_tag};

/// One filter: values are OR-ed; `exclude` keeps everything except them (the "Other" segment).
#[derive(Debug, Clone, PartialEq)]
pub struct ChartFilter {
    pub name: String,
    pub values: Vec<String>,
    pub exclude: bool,
}

impl ChartFilter {
    pub fn include(name: impl Into<String>, values: Vec<String>) -> Self {
        Self {
            name: name.into(),
            values,
            exclude: false,
        }
    }

    pub fn exclude(name: impl Into<String>, values: Vec<String>) -> Self {
        Self {
            name: name.into(),
            values,
            exclude: true,
        }
    }
}

/// Ad revenue has no store, product or offering. Under those dimensions it takes this value, so a
/// segmented money chart shows it as its own "Ad revenue" segment (instead of in every segment) and
/// a filter on a product leaves it out.
pub const AD_REVENUE_VALUE: &str = "$ad_revenue";

const ATTRIBUTION_DIMS: [&str; 6] = [
    "media_source",
    "campaign",
    "ad_group",
    "keyword",
    "ad",
    "creative",
];
const PURCHASE_DIMS: [&str; 4] = ["store", "product", "product_duration", "offering"];

fn is_attribution(d: &str) -> bool {
    ATTRIBUTION_DIMS.contains(&d)
}

/// The value of a dimension for an SDK event; undefined when the dimension does not apply.
fn sdk_value(e: &ChartSdkEvent, d: &str) -> DimValue {
    match d {
        "app" => DimValue::Value(e.app_id.clone()),
        "paywall" => DimValue::Value(e.paywall_id.clone()),
        "survey_option" => DimValue::Value(e.survey_option_id.clone()),
        _ if e.kind == "rc_ads_ad_revenue" && PURCHASE_DIMS.contains(&d) => {
            DimValue::Value(Some(AD_REVENUE_VALUE.to_owned()))
        }
        _ => DimValue::Undefined,
    }
}

/// Dimensions of the customer (they filter customers and everything they did); custom attributes
/// are customer dimensions.
fn is_customer_dim(d: &str) -> bool {
    matches!(d, "country" | "platform" | "app_version")
        || is_attribution(d)
        || is_custom_attribute_dim(d)
}

/// A dimension value: `Undefined` does not apply to the row (it passes every filter), `Value(None)`
/// is `null` (it matches as `""`).
#[derive(Debug, Clone, PartialEq)]
enum DimValue {
    Undefined,
    Value(Option<String>),
}

impl DimValue {
    fn matches(&self, f: &ChartFilter) -> bool {
        match self {
            DimValue::Undefined => true,
            DimValue::Value(v) => {
                let hit = f.values.iter().any(|x| x == v.as_deref().unwrap_or(""));
                if f.exclude { !hit } else { hit }
            }
        }
    }
}

struct PurchaseRow<'a> {
    customer_id: &'a str,
    app_id: Option<&'a str>,
    store: &'a str,
    product_id: &'a str,
    country: Option<&'a str>,
    offering: Option<&'a str>,
}

struct Getters {
    customers: HashMap<String, ChartCustomer>,
    product: ProductIndex,
}

impl Getters {
    fn new(input: &ChartInput) -> Self {
        Self {
            customers: input
                .customers
                .iter()
                .map(|c| (c.id.clone(), c.clone()))
                .collect(),
            product: ProductIndex::new(&input.products),
        }
    }

    fn customer_dim(&self, id: Option<&str>, dim: &str) -> DimValue {
        let c = id.and_then(|id| self.customers.get(id));
        if is_attribution(dim) {
            return DimValue::Value(
                c.and_then(|c| c.attribution.as_ref())
                    .and_then(|a| a.get(dim).cloned().flatten()),
            );
        }
        if is_custom_attribute_dim(dim) {
            return DimValue::Value(
                c.and_then(|c| c.attributes.as_ref())
                    .and_then(|a| a.get(custom_attribute_key(dim)).cloned().flatten()),
            );
        }
        match dim {
            "country" => DimValue::Value(c.and_then(|c| c.country.clone())),
            "platform" => DimValue::Value(c.and_then(|c| c.platform.clone())),
            "app_version" => DimValue::Value(c.and_then(|c| c.app_version.clone())),
            _ => DimValue::Undefined,
        }
    }

    fn purchase(&self, x: &PurchaseRow, dim: &str) -> DimValue {
        match dim {
            "app" => DimValue::Value(x.app_id.map(str::to_owned)),
            "store" => DimValue::Value(Some(x.store.to_owned())),
            "product" => DimValue::Value(Some(x.product_id.to_owned())),
            "product_duration" => DimValue::Value(
                self.product
                    .get(x.app_id, x.product_id)
                    .and_then(|p| p.duration.clone()),
            ),
            "offering" => DimValue::Value(x.offering.map(str::to_owned)),
            "country" => DimValue::Value(x.country.map(str::to_owned).or_else(|| {
                match self.customer_dim(Some(x.customer_id), "country") {
                    DimValue::Value(v) => v,
                    DimValue::Undefined => None,
                }
            })),
            _ => self.customer_dim(Some(x.customer_id), dim),
        }
    }
}

fn purchase_of_tx(t: &ChartTx) -> PurchaseRow<'_> {
    PurchaseRow {
        customer_id: &t.customer_id,
        app_id: t.app_id.as_deref(),
        store: &t.store,
        product_id: &t.product_id,
        country: t.country.as_deref(),
        offering: t.offering.as_deref(),
    }
}

fn purchase_of_state(s: &ChartSubState) -> PurchaseRow<'_> {
    PurchaseRow {
        customer_id: &s.customer_id,
        app_id: s.app_id.as_deref(),
        store: &s.store,
        product_id: &s.product_id,
        country: None,
        offering: s.offering.as_deref(),
    }
}

fn refund_value(e: &ChartRefundEvent, dim: &str) -> DimValue {
    match dim {
        "app" => DimValue::Value(e.app_id.clone()),
        "store" => DimValue::Value(Some(e.store.clone())),
        _ => DimValue::Undefined,
    }
}

/// Applies filters to every kind of row the dimension describes. Customer dimensions filter
/// customers and everything they did; purchase dimensions filter purchases but leave customers
/// alone, so the new-customer denominators of conversion charts do not change.
pub fn restrict(mut input: ChartInput, all: &[ChartFilter]) -> ChartInput {
    if all.is_empty() {
        return input;
    }
    let period: Vec<&ChartFilter> = all
        .iter()
        .filter(|f| is_period_dim(&f.name).is_some())
        .collect();
    let filters: Vec<&ChartFilter> = all
        .iter()
        .filter(|f| is_period_dim(&f.name).is_none())
        .collect();
    for f in period {
        input.period_filters.push(crate::periods::PeriodFilter {
            name: is_period_dim(&f.name).expect("filter is a period dimension"),
            values: f.values.clone(),
            exclude: f.exclude,
        });
    }
    if filters.is_empty() {
        return input;
    }
    let g = Getters::new(&input);
    let keep = |get: &dyn Fn(&str) -> DimValue| filters.iter().all(|f| get(&f.name).matches(f));
    let customer_ok: HashSet<String> = input
        .customers
        .iter()
        .filter(|c| keep(&|d| g.customer_dim(Some(&c.id), d)))
        .map(|c| c.id.clone())
        .collect();
    let customer_filtered = filters.iter().any(|f| is_customer_dim(&f.name));
    let by_customer =
        |id: Option<&str>| !customer_filtered || id.is_some_and(|id| customer_ok.contains(id));
    input.customers.retain(|c| customer_ok.contains(&c.id));
    input.txs.retain(|t| {
        let row = purchase_of_tx(t);
        keep(&|d| g.purchase(&row, d))
    });
    input.sub_states.retain(|s| {
        let row = purchase_of_state(s);
        keep(&|d| g.purchase(&row, d))
    });
    input.lifecycle.retain(|e| {
        let row = PurchaseRow {
            customer_id: &e.customer_id,
            app_id: None,
            store: &e.store,
            product_id: &e.product_id,
            country: None,
            offering: None,
        };
        keep(&|d| {
            if d == "app" || d == "offering" {
                DimValue::Undefined
            } else {
                g.purchase(&row, d)
            }
        })
    });
    input
        .sdk_events
        .retain(|e| by_customer(e.customer_id.as_deref()) && keep(&|d| sdk_value(e, d)));
    input
        .refund_events
        .retain(|e| by_customer(e.customer_id.as_deref()) && keep(&|d| refund_value(e, d)));
    input.activity.retain(|a| by_customer(Some(&a.customer_id)));
    input
}

/// Every value a dimension takes in the rows (null as ""), most frequent first.
pub fn dim_values(input: &ChartInput, dim: &str) -> Vec<String> {
    let mut counts: HashMap<String, i64> = HashMap::new();
    let mut add = |v: DimValue| {
        if let DimValue::Value(value) = v {
            *counts.entry(value.unwrap_or_default()).or_default() += 1;
        }
    };
    let sorted = |counts: HashMap<String, i64>| {
        let mut entries: Vec<(String, i64)> = counts.into_iter().collect();
        entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        entries.into_iter().map(|(v, _)| v).collect::<Vec<_>>()
    };
    if let Some(period_dim) = is_period_dim(dim) {
        // Each ledger row's period: trials, paid periods by cycle, one-time purchases ("") and
        // their offer types.
        let d = Prepared::new(input.clone());
        let tags = d.period_tags();
        for t in &d.base_txs {
            if t.kind != TxKind::Refund && t.kind != TxKind::RefundReversal {
                add(DimValue::Value(Some(
                    tag_value(&tx_tag(tags, t), period_dim).to_owned(),
                )));
            }
        }
        // Ad revenue (Revenue chart) belongs to no period: its value gets a segment too, so
        // segments add up to the total.
        for e in &input.sdk_events {
            if e.kind == "rc_ads_ad_revenue" {
                add(DimValue::Value(Some(
                    tag_value(&ad_revenue_tag(), period_dim).to_owned(),
                )));
            }
        }
        return sorted(counts);
    }
    let g = Getters::new(input);
    if is_customer_dim(dim) {
        for c in &input.customers {
            add(g.customer_dim(Some(&c.id), dim));
        }
    }
    if !is_customer_dim(dim) || dim == "country" {
        for t in &input.txs {
            if t.store != "promotional" {
                add(g.purchase(&purchase_of_tx(t), dim));
            }
        }
    }
    for e in &input.sdk_events {
        add(sdk_value(e, dim));
    }
    sorted(counts)
}

#[derive(Debug, Clone, PartialEq)]
pub struct SegmentResult {
    pub id: String,
    pub is_other: bool,
    pub output: ChartOutput,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunResult {
    pub output: ChartOutput,
    pub segments: Option<Vec<SegmentResult>>,
}

/// Size of a series for ranking segments: the first measure summed over periods (its last value for
/// snapshots).
fn weight(def: &ChartDef, o: &ChartOutput) -> f64 {
    match o {
        ChartOutput::Cohort(c) => c
            .rows
            .iter()
            .map(|r| r.cells.first().and_then(|c| c.value).unwrap_or(0.0))
            .sum(),
        ChartOutput::Series(s) => {
            let vals: Vec<f64> = s
                .points
                .iter()
                .map(|p| p.values.first().copied().flatten().unwrap_or(0.0))
                .collect();
            if def.shape == crate::catalog::Shape::Stock {
                vals.last().copied().unwrap_or(0.0).abs()
            } else {
                vals.iter().map(|v| v.abs()).sum()
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    pub filters: Vec<ChartFilter>,
    pub segment: Option<String>,
    pub limit: Option<usize>,
}

/// Computes a chart: filters, then either one result or one per segment value (plus "Other" past
/// `limit`). At most 50 segment values are computed one by one; the rest always go to "Other".
pub fn run_chart(
    def: &ChartDef,
    input: ChartInput,
    req: &ChartRequest,
    opts: &RunOptions,
) -> RunResult {
    let now = input.now;
    let filtered = restrict(input, &opts.filters);
    let frame = Frame::new(req.clone(), now);
    let run = |inp: ChartInput| compute_chart(def, &Prepared::new(inp), &frame, &req.selectors);
    let output = run(filtered.clone());
    let Some(dim) = &opts.segment else {
        return RunResult {
            output,
            segments: None,
        };
    };
    let values = dim_values(&filtered, dim);
    let head: Vec<String> = values.iter().take(50).cloned().collect();
    let mut segs: Vec<SegmentResult> = head
        .iter()
        .map(|v| SegmentResult {
            id: v.clone(),
            is_other: false,
            output: run(restrict(
                filtered.clone(),
                &[ChartFilter::include(dim.clone(), vec![v.clone()])],
            )),
        })
        .collect();
    segs.sort_by(|a, b| weight(def, &b.output).total_cmp(&weight(def, &a.output)));
    if let Some(limit) = opts.limit {
        segs.truncate(limit);
    }
    let top: Vec<String> = segs.iter().map(|s| s.id.clone()).collect();
    let rest: Vec<String> = values
        .iter()
        .filter(|v| !top.contains(*v))
        .cloned()
        .collect();
    if !rest.is_empty() {
        segs.push(SegmentResult {
            id: "Other".to_owned(),
            is_other: true,
            output: run(restrict(
                filtered,
                &[ChartFilter::exclude(dim.clone(), top)],
            )),
        });
    }
    RunResult {
        output,
        segments: Some(segs),
    }
}
