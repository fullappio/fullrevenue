//! Benchmarks, ported from `packages/core/src/benchmarks.ts`.
//!
//! Three pure pieces:
//! - [`project_benchmark_slices`] computes one project's own values for the whole project and per
//!   platform and country slice, with the chart definitions (trailing 12 complete months, production,
//!   USD);
//! - [`aggregate_benchmarks`] builds peer percentiles with k-anonymity: a group is published only when
//!   at least [`K_ANONYMITY`] projects of as many owners contributed a value, and the 10th and 90th
//!   percentiles need [`K_DECILES`];
//! - [`compare_to_peers`] says where a project stands and what its biggest opportunity is.
//!
//! Percentiles are the "type 7" linear interpolation the TypeScript uses, `Math.round` goes through
//! [`fr_core::js::js_round`], and values are compared in the same order. No I/O, no clock.

use std::collections::{BTreeMap, HashMap, HashSet};

use fr_core::js::js_round;

use crate::catalog::{ChartDef, chart_def};
use crate::compute::{ChartOutput, ChartRequest, compute_chart};
use crate::model::{ChartInput, ProductIndex, is_excluded_store};
use crate::run::{ChartFilter, dim_values, restrict};
use crate::time::{DAY, Resolution, add_months, floor_to};

pub const K_ANONYMITY: i64 = 10;
pub const K_DECILES: i64 = 20;
pub const ALL: &str = "all";

/// Which direction is good; prices are neutral.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Better {
    Higher,
    Lower,
    Neutral,
}

impl Better {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Higher => "higher",
            Self::Lower => "lower",
            Self::Neutral => "neutral",
        }
    }
}

/// The chart with the same definition, and the selectors that make it match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BenchmarkChart {
    pub name: &'static str,
    pub selectors: &'static [(&'static str, &'static str)],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BenchmarkMetricDef {
    pub id: &'static str,
    pub display_name: &'static str,
    pub description: &'static str,
    /// `%` or `$`.
    pub unit: &'static str,
    pub better: Better,
    /// A project counts for this metric only with at least this much of its own data.
    pub min_sample: i64,
    pub sample_label: &'static str,
    pub chart: Option<BenchmarkChart>,
}

pub const BENCHMARK_METRICS: &[BenchmarkMetricDef] = &[
    BenchmarkMetricDef {
        id: "initial_conversion",
        display_name: "Initial conversion (7 days)",
        description: "New customers who started a trial or bought anything within 7 days of first being seen.",
        unit: "%",
        better: Better::Higher,
        min_sample: 100,
        sample_label: "new customers",
        chart: Some(BenchmarkChart {
            name: "initial_conversion",
            selectors: &[("conversion_timeframe", "7_days")],
        }),
    },
    BenchmarkMetricDef {
        id: "trial_conversion",
        display_name: "Trial conversion",
        description: "Finished free trials that converted to a paid subscription.",
        unit: "%",
        better: Better::Higher,
        min_sample: 20,
        sample_label: "finished trials",
        chart: Some(BenchmarkChart {
            name: "trial_conversion_rate",
            selectors: &[],
        }),
    },
    BenchmarkMetricDef {
        id: "conversion_to_paying",
        display_name: "Conversion to paying (7 days)",
        description: "New customers who paid within 7 days of first being seen and were not refunded in that time.",
        unit: "%",
        better: Better::Higher,
        min_sample: 100,
        sample_label: "new customers",
        chart: Some(BenchmarkChart {
            name: "conversion_to_paying",
            selectors: &[("conversion_timeframe", "7_days")],
        }),
    },
    BenchmarkMetricDef {
        id: "churn",
        display_name: "Monthly churn",
        description: "Paid subscriptions that ended in a month, as a share of those active when it started.",
        unit: "%",
        better: Better::Lower,
        min_sample: 50,
        sample_label: "active subscription-months",
        chart: Some(BenchmarkChart {
            name: "churn",
            selectors: &[],
        }),
    },
    BenchmarkMetricDef {
        id: "refund_rate",
        display_name: "Refund rate",
        description: "Paid transactions that were refunded.",
        unit: "%",
        better: Better::Lower,
        min_sample: 50,
        sample_label: "transactions",
        chart: Some(BenchmarkChart {
            name: "refund_rate",
            selectors: &[],
        }),
    },
    BenchmarkMetricDef {
        id: "ltv_per_customer",
        display_name: "Realized LTV per customer (30 days)",
        description: "Revenue of new customers in their first 30 days, per new customer.",
        unit: "$",
        better: Better::Higher,
        min_sample: 100,
        sample_label: "new customers",
        chart: Some(BenchmarkChart {
            name: "ltv_per_customer",
            selectors: &[("customer_lifetime", "30_days")],
        }),
    },
    BenchmarkMetricDef {
        id: "ltv_per_paying_customer",
        display_name: "Realized LTV per paying customer (30 days)",
        description: "Revenue of new customers in their first 30 days, per customer who paid in that time.",
        unit: "$",
        better: Better::Higher,
        min_sample: 20,
        sample_label: "paying customers",
        chart: Some(BenchmarkChart {
            name: "ltv_per_paying_customer",
            selectors: &[("customer_lifetime", "30_days")],
        }),
    },
    BenchmarkMetricDef {
        id: "arpu",
        display_name: "ARPU (monthly)",
        description: "Revenue per active customer per month.",
        unit: "$",
        better: Better::Higher,
        min_sample: 100,
        sample_label: "active customer-months",
        chart: Some(BenchmarkChart {
            name: "revenue",
            selectors: &[],
        }),
    },
    BenchmarkMetricDef {
        id: "price_monthly",
        display_name: "Monthly price",
        description: "Median price customers paid for 1-month subscriptions, in USD.",
        unit: "$",
        better: Better::Neutral,
        min_sample: 20,
        sample_label: "monthly transactions",
        chart: None,
    },
    BenchmarkMetricDef {
        id: "price_annual",
        display_name: "Annual price",
        description: "Median price customers paid for 1-year subscriptions, in USD.",
        unit: "$",
        better: Better::Neutral,
        min_sample: 20,
        sample_label: "annual transactions",
        chart: None,
    },
];

pub fn benchmark_metric(id: &str) -> Option<&'static BenchmarkMetricDef> {
    BENCHMARK_METRICS.iter().find(|metric| metric.id == id)
}

/// RevenueCat's 11 benchmark categories, plus Other.
pub const BENCHMARK_CATEGORIES: &[(&str, &str)] = &[
    ("business", "Business"),
    ("education", "Education"),
    ("gaming", "Gaming"),
    ("health_fitness", "Health & Fitness"),
    ("media_entertainment", "Media & Entertainment"),
    ("photo_video", "Photo & Video"),
    ("productivity", "Productivity"),
    ("shopping", "Shopping"),
    ("social_lifestyle", "Social & Lifestyle"),
    ("travel", "Travel"),
    ("utilities", "Utilities"),
    ("other", "Other"),
];

pub fn is_category(category: Option<&str>) -> bool {
    category.is_some_and(|category| BENCHMARK_CATEGORIES.iter().any(|(id, _)| *id == category))
}

/// iOS, iPadOS, macOS, tvOS, watchOS and visionOS count as iOS (the App Store); Android as Android;
/// others only in "all".
pub fn benchmark_platform(raw: Option<&str>) -> Option<&'static str> {
    let platform: String = raw
        .unwrap_or_default()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    for prefix in [
        "ios", "ipados", "macos", "tvos", "watchos", "visionos", "mac",
    ] {
        if platform.starts_with(prefix) {
            return Some("ios");
        }
    }
    platform.starts_with("android").then_some("android")
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MetricValue {
    pub value: Option<f64>,
    pub sample: i64,
}

pub type MetricValues = BTreeMap<String, MetricValue>;

#[derive(Debug, Clone, PartialEq)]
pub struct BenchmarkSlice {
    pub platform: String,
    pub country: String,
    pub metrics: MetricValues,
}

/// Countries a project gets its own slice in (by new customers in the window), at most.
pub const MAX_COUNTRY_SLICES: usize = 10;

/// The knobs `deps.benchmarkOptions` gives tests and the e2e server: a lower k and smaller minimum
/// samples. Never set on Cloud.
#[derive(Debug, Clone, Default)]
pub struct BenchmarkOptions {
    /// k-anonymity threshold (default [`K_ANONYMITY`]; tests may not go lower than 2).
    pub k: Option<i64>,
    pub k_deciles: Option<i64>,
    pub min_sample: HashMap<String, i64>,
}

/// The trailing 12 complete months before `now`: [first day of the month a year ago, first day of
/// this month).
pub fn benchmark_window(now: i64) -> (i64, i64) {
    let to = floor_to(now, Resolution::Month, 0);
    (add_months(to, -12), to)
}

fn sums(output: &ChartOutput, complete_only: bool) -> Vec<f64> {
    let ChartOutput::Series(series) = output else {
        return Vec::new();
    };
    let mut out = vec![0.0; series.measures.len()];
    for point in &series.points {
        if complete_only && point.incomplete {
            continue;
        }
        for (index, value) in point.values.iter().enumerate() {
            if let Some(slot) = out.get_mut(index) {
                *slot += value.unwrap_or(0.0);
            }
        }
    }
    out
}

fn pct(a: f64, b: f64) -> Option<f64> {
    (b > 0.0).then(|| (a / b) * 100.0)
}

fn ratio(a: f64, b: f64) -> Option<f64> {
    (b > 0.0).then(|| a / b)
}

fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let middle = sorted.len() >> 1;
    Some(if sorted.len() % 2 == 1 {
        sorted[middle]
    } else {
        (sorted[middle - 1] + sorted[middle]) / 2.0
    })
}

/// One slice's values. `min_sample` overrides the per-metric minimums (tests).
pub fn benchmark_values(
    input: &ChartInput,
    filters: &[ChartFilter],
    min_sample: &HashMap<String, i64>,
) -> MetricValues {
    let (from, to) = benchmark_window(input.now);
    let request = |selectors: Vec<(&str, &str)>| ChartRequest {
        resolution: Resolution::Month,
        range_start: from,
        range_end: to,
        expand: true,
        selectors: selectors
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect(),
        week_start: None,
    };
    let base = if filters.is_empty() {
        input.clone()
    } else {
        restrict(input.clone(), filters)
    };
    let run = |name: &str, selectors: Vec<(&str, &str)>| -> ChartOutput {
        let def: &ChartDef = chart_def(name).unwrap_or_else(|| panic!("no chart {name}"));
        let req = request(selectors);
        let data = crate::compute::Prepared::new(base.clone());
        compute_chart(
            def,
            &data,
            &crate::compute::Frame::new(req.clone(), base.now),
            &req.selectors,
        )
    };
    let minimum = |id: &str| -> i64 {
        min_sample
            .get(id)
            .copied()
            .or_else(|| benchmark_metric(id).map(|metric| metric.min_sample))
            .unwrap_or(0)
    };
    let mut out = MetricValues::new();
    let mut put = |id: &str, value: Option<f64>, sample: i64| {
        let value = if sample >= minimum(id) && value.is_some_and(|value| value.is_finite()) {
            value
        } else {
            None
        };
        out.insert(id.to_owned(), MetricValue { value, sample });
    };

    let ic = sums(
        &run(
            "initial_conversion",
            vec![("conversion_timeframe", "7_days")],
        ),
        true,
    );
    put(
        "initial_conversion",
        pct(
            ic.get(1).copied().unwrap_or(0.0),
            ic.get(2).copied().unwrap_or(0.0),
        ),
        ic.get(2).copied().unwrap_or(0.0) as i64,
    );
    let tc = sums(&run("trial_conversion_rate", Vec::new()), false); // [rate, trials, conversions, pending]
    let finished = tc.get(1).copied().unwrap_or(0.0) - tc.get(3).copied().unwrap_or(0.0);
    put(
        "trial_conversion",
        pct(tc.get(2).copied().unwrap_or(0.0), finished),
        finished as i64,
    );
    let cp = sums(
        &run(
            "conversion_to_paying",
            vec![("conversion_timeframe", "7_days")],
        ),
        true,
    );
    put(
        "conversion_to_paying",
        pct(
            cp.get(1).copied().unwrap_or(0.0),
            cp.get(2).copied().unwrap_or(0.0),
        ),
        cp.get(2).copied().unwrap_or(0.0) as i64,
    );
    let ch = sums(&run("churn", Vec::new()), true); // [rate, actives, churned]
    put(
        "churn",
        pct(
            ch.get(2).copied().unwrap_or(0.0),
            ch.get(1).copied().unwrap_or(0.0),
        ),
        ch.get(1).copied().unwrap_or(0.0) as i64,
    );
    let rr = sums(&run("refund_rate", Vec::new()), false); // [rate, transactions, refunded]
    put(
        "refund_rate",
        pct(
            rr.get(2).copied().unwrap_or(0.0),
            rr.get(1).copied().unwrap_or(0.0),
        ),
        rr.get(1).copied().unwrap_or(0.0) as i64,
    );
    let lc = sums(
        &run("ltv_per_customer", vec![("customer_lifetime", "30_days")]),
        true,
    ); // [ltv, revenue, customers]
    put(
        "ltv_per_customer",
        ratio(
            lc.get(1).copied().unwrap_or(0.0),
            lc.get(2).copied().unwrap_or(0.0),
        ),
        lc.get(2).copied().unwrap_or(0.0) as i64,
    );
    let lp = sums(
        &run(
            "ltv_per_paying_customer",
            vec![("customer_lifetime", "30_days")],
        ),
        true,
    ); // [ltv, revenue, paying]
    put(
        "ltv_per_paying_customer",
        ratio(
            lp.get(1).copied().unwrap_or(0.0),
            lp.get(2).copied().unwrap_or(0.0),
        ),
        lp.get(2).copied().unwrap_or(0.0) as i64,
    );
    let revenue = sums(&run("revenue", Vec::new()), true)
        .first()
        .copied()
        .unwrap_or(0.0);
    let active = sums(&run("customers_active", Vec::new()), true)
        .first()
        .copied()
        .unwrap_or(0.0);
    put("arpu", ratio(revenue, active), active as i64);

    // Prices: what customers paid (USD at the purchase date) for 1-month and 1-year subscriptions in
    // the window.
    let product = ProductIndex::new(&input.products);
    let mut monthly = Vec::new();
    let mut annual = Vec::new();
    for tx in &base.txs {
        if (tx.kind != crate::model::TxKind::Purchase && tx.kind != crate::model::TxKind::Renewal)
            || is_excluded_store(&tx.store)
            || tx.usd <= 0.0
            || tx.at < from
            || tx.at >= to
        {
            continue;
        }
        match product
            .get(tx.app_id.as_deref(), &tx.product_id)
            .and_then(|product| product.duration.as_deref())
        {
            Some("P1M") => monthly.push(tx.usd),
            Some("P1Y") => annual.push(tx.usd),
            _ => {}
        }
    }
    put("price_monthly", median(&monthly), monthly.len() as i64);
    put("price_annual", median(&annual), annual.len() as i64);
    out
}

/// Every slice of one project: the whole project, iOS and Android when it has customers there, and
/// up to [`MAX_COUNTRY_SLICES`] countries by number of customers. A slice whose metrics are all
/// under their minimum is left out.
pub fn project_benchmark_slices(
    input: &ChartInput,
    min_sample: &HashMap<String, i64>,
) -> Vec<BenchmarkSlice> {
    let mut out = vec![BenchmarkSlice {
        platform: ALL.to_owned(),
        country: ALL.to_owned(),
        metrics: benchmark_values(input, &[], min_sample),
    }];
    let mut by_platform: Vec<(&'static str, Vec<String>)> = Vec::new();
    for value in dim_values(input, "platform") {
        let Some(platform) = benchmark_platform(Some(&value)) else {
            continue;
        };
        match by_platform.iter_mut().find(|(key, _)| *key == platform) {
            Some((_, values)) => values.push(value),
            None => by_platform.push((platform, vec![value])),
        }
    }
    for (platform, values) in by_platform {
        out.push(BenchmarkSlice {
            platform: platform.to_owned(),
            country: ALL.to_owned(),
            metrics: benchmark_values(
                input,
                &[ChartFilter::include("platform", values)],
                min_sample,
            ),
        });
    }
    let countries: Vec<String> = dim_values(input, "country")
        .into_iter()
        .filter(|country| country.len() == 2 && country.chars().all(|c| c.is_ascii_uppercase()))
        .take(MAX_COUNTRY_SLICES)
        .collect();
    for country in countries {
        out.push(BenchmarkSlice {
            platform: ALL.to_owned(),
            country: country.clone(),
            metrics: benchmark_values(
                input,
                &[ChartFilter::include("country", vec![country])],
                min_sample,
            ),
        });
    }
    out.into_iter()
        .enumerate()
        .filter(|(index, slice)| {
            *index == 0 || slice.metrics.values().any(|metric| metric.value.is_some())
        })
        .map(|(_, slice)| slice)
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct BenchmarkContribution {
    pub project_id: String,
    /// The account that owns the project (default: the project itself). k counts owners too.
    pub owner: Option<String>,
    pub category: String,
    pub platform: String,
    pub country: String,
    pub metrics: MetricValues,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BenchmarkAggregate {
    pub category: String,
    pub platform: String,
    pub country: String,
    pub metric: String,
    /// Contributing projects, rounded down to a multiple of 5.
    pub projects: i64,
    pub p10: Option<f64>,
    pub p25: f64,
    pub p50: f64,
    pub p75: f64,
    pub p90: Option<f64>,
}

/// Linear interpolation between closest ranks (the usual "type 7" percentile).
pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let h = (sorted.len() - 1) as f64 * p;
    let lo = h.floor() as usize;
    let hi = h.ceil() as usize;
    sorted[lo] + (sorted[hi] - sorted[lo]) * (h - lo as f64)
}

pub fn rounded_count(n: i64) -> i64 {
    (n / 5) * 5
}

/// Peer percentiles for every group with at least `k` projects from at least `k` owners. Each
/// project counts once per group and metric, in its own category and in "all" categories. Values
/// under a project's minimum sample (null) do not count.
pub fn aggregate_benchmarks(
    rows: &[BenchmarkContribution],
    k: Option<i64>,
    k_deciles: Option<i64>,
) -> Vec<BenchmarkAggregate> {
    let k = k.unwrap_or(K_ANONYMITY).max(2);
    let kd = k_deciles.unwrap_or(K_DECILES).max(k);
    struct Group {
        values: Vec<(String, f64)>,
        owners: HashSet<String>,
    }
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for row in rows {
        let categories: Vec<&str> = if row.category == ALL {
            vec![ALL]
        } else {
            vec![row.category.as_str(), ALL]
        };
        for category in categories {
            for (metric, value) in &row.metrics {
                let Some(value) = value.value else { continue };
                if !value.is_finite() || benchmark_metric(metric).is_none() {
                    continue;
                }
                let key = format!(
                    "{category}\u{0}{}\u{0}{}\u{0}{metric}",
                    row.platform, row.country
                );
                let group = groups.entry(key).or_insert_with(|| Group {
                    values: Vec::new(),
                    owners: HashSet::new(),
                });
                match group
                    .values
                    .iter_mut()
                    .find(|(project, _)| *project == row.project_id)
                {
                    Some((_, existing)) => *existing = value,
                    None => group.values.push((row.project_id.clone(), value)),
                }
                group.owners.insert(
                    row.owner
                        .clone()
                        .unwrap_or_else(|| format!("project:{}", row.project_id)),
                );
            }
        }
    }
    let mut out = Vec::new();
    for (key, group) in groups {
        if (group.values.len() as i64) < k || (group.owners.len() as i64) < k {
            continue;
        }
        let parts: Vec<&str> = key.split('\u{0}').collect();
        let (category, platform, country, metric) = (parts[0], parts[1], parts[2], parts[3]);
        let mut sorted: Vec<f64> = group.values.iter().map(|(_, value)| *value).collect();
        sorted.sort_by(f64::total_cmp);
        let deciles = sorted.len() as i64 >= kd && group.owners.len() as i64 >= kd;
        out.push(BenchmarkAggregate {
            category: category.to_owned(),
            platform: platform.to_owned(),
            country: country.to_owned(),
            metric: metric.to_owned(),
            projects: rounded_count(sorted.len() as i64),
            p10: deciles.then(|| percentile(&sorted, 0.1)),
            p25: percentile(&sorted, 0.25),
            p50: percentile(&sorted, 0.5),
            p75: percentile(&sorted, 0.75),
            p90: deciles.then(|| percentile(&sorted, 0.9)),
        });
    }
    out.sort_by(|a, b| {
        a.category
            .cmp(&b.category)
            .then_with(|| a.platform.cmp(&b.platform))
            .then_with(|| a.country.cmp(&b.country))
            .then_with(|| a.metric.cmp(&b.metric))
    });
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    TopQuarter,
    AboveMedian,
    BelowMedian,
    BottomQuarter,
}

impl Standing {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TopQuarter => "top_quarter",
            Self::AboveMedian => "above_median",
            Self::BelowMedian => "below_median",
            Self::BottomQuarter => "bottom_quarter",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PeerPercentiles {
    pub projects: i64,
    pub p10: Option<f64>,
    pub p25: f64,
    pub p50: f64,
    pub p75: f64,
    pub p90: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PeerComparison {
    pub metric: String,
    pub value: Option<f64>,
    pub sample: i64,
    pub peers: Option<PeerPercentiles>,
    /// Estimated percentile of the value among peers (1–99), from the published percentiles.
    pub percentile: Option<i64>,
    /// Where the value stands in the "better" direction; for neutral metrics, in the direction of
    /// higher values.
    pub standing: Option<Standing>,
}

impl PeerComparison {
    pub fn definition(&self) -> &'static BenchmarkMetricDef {
        benchmark_metric(&self.metric).expect("comparisons only name benchmark metrics")
    }
}

/// An estimate of where `v` sits among peers, read off the published percentiles (1 to 99).
pub fn estimate_percentile(v: f64, a: &PeerPercentiles) -> f64 {
    let mut pts: Vec<(f64, f64)> = Vec::new();
    if let Some(p10) = a.p10 {
        pts.push((p10, 10.0));
    }
    pts.push((a.p25, 25.0));
    pts.push((a.p50, 50.0));
    pts.push((a.p75, 75.0));
    if let Some(p90) = a.p90 {
        pts.push((p90, 90.0));
    }
    let first = pts[0];
    if v <= first.0 {
        return if v == first.0 {
            first.1
        } else {
            (first.1 / 2.0).max(1.0)
        };
    }
    let last = pts[pts.len() - 1];
    if v >= last.0 {
        return if v == last.0 {
            last.1
        } else {
            ((100.0 + last.1) / 2.0).min(99.0)
        };
    }
    for pair in pts.windows(2) {
        let (x0, p0) = pair[0];
        let (x1, p1) = pair[1];
        if v <= x1 {
            return if x1 == x0 {
                p1
            } else {
                p0 + ((v - x0) / (x1 - x0)) * (p1 - p0)
            };
        }
    }
    50.0
}

pub fn compare_to_peers(
    own: Option<&MetricValues>,
    groups: &HashMap<String, BenchmarkAggregate>,
    k: Option<i64>,
) -> (Vec<PeerComparison>, Option<String>) {
    let k = k.unwrap_or(K_ANONYMITY);
    let mut rows = Vec::with_capacity(BENCHMARK_METRICS.len());
    for def in BENCHMARK_METRICS {
        let group = groups.get(def.id);
        // Checked again on read: a group under k is never shown, whatever is stored.
        let peers = group
            .filter(|group| group.projects >= k)
            .map(|group| PeerPercentiles {
                projects: group.projects,
                p10: group.p10,
                p25: group.p25,
                p50: group.p50,
                p75: group.p75,
                p90: group.p90,
            });
        let mine = own.and_then(|own| own.get(def.id));
        let value = mine.and_then(|mine| mine.value);
        let mut percentile = None;
        let mut standing = None;
        if let (Some(peers), Some(value)) = (&peers, value) {
            let estimate = js_round(estimate_percentile(value, peers)) as i64;
            percentile = Some(estimate);
            let good = if def.better == Better::Lower {
                100 - estimate
            } else {
                estimate
            };
            standing = Some(if good >= 75 {
                Standing::TopQuarter
            } else if good >= 50 {
                Standing::AboveMedian
            } else if good > 25 {
                Standing::BelowMedian
            } else {
                Standing::BottomQuarter
            });
        }
        rows.push(PeerComparison {
            metric: def.id.to_owned(),
            value,
            sample: mine.map(|mine| mine.sample).unwrap_or(0),
            peers,
            percentile,
            standing,
        });
    }
    // The biggest opportunity: the judged metric where the project stands lowest, below the median.
    let mut opportunity = None;
    let mut worst = 50;
    for row in &rows {
        let def = benchmark_metric(&row.metric).expect("benchmark metric");
        if def.better == Better::Neutral {
            continue;
        }
        let Some(percentile) = row.percentile else {
            continue;
        };
        let good = if def.better == Better::Lower {
            100 - percentile
        } else {
            percentile
        };
        if good < worst {
            worst = good;
            opportunity = Some(row.metric.clone());
        }
    }
    (rows, opportunity)
}

/// The UTC days of the window, for a caller building activity sources.
pub fn window_days(now: i64) -> (String, String) {
    let (from, to) = benchmark_window(now);
    let iso = |at: i64| {
        let date = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at)
            .unwrap_or_else(|| chrono::DateTime::<chrono::Utc>::from_timestamp_millis(0).unwrap())
            .date_naive();
        date.format("%Y-%m-%d").to_string()
    };
    (iso(from), iso(to))
}

/// The number of days in the window (for tests).
pub fn window_len(now: i64) -> i64 {
    let (from, to) = benchmark_window(now);
    (to - from) / DAY
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_names_follow_the_typescript_prefixes() {
        assert_eq!(benchmark_platform(Some("iOS")), Some("ios"));
        assert_eq!(benchmark_platform(Some("iPadOS 18")), Some("ios"));
        assert_eq!(benchmark_platform(Some("macOS")), Some("ios"));
        assert_eq!(benchmark_platform(Some("Android")), Some("android"));
        assert_eq!(benchmark_platform(Some("android 34")), Some("android"));
        assert_eq!(benchmark_platform(Some("web")), None);
        assert_eq!(benchmark_platform(None), None);
        assert_eq!(benchmark_platform(Some("Macintosh")), Some("ios"));
    }

    #[test]
    fn percentiles_interpolate_between_closest_ranks() {
        let values = [1.0, 2.0, 3.0, 4.0];
        assert_eq!(percentile(&values, 0.5), 2.5);
        assert_eq!(percentile(&values, 0.25), 1.75);
        assert_eq!(rounded_count(14), 10);
        assert_eq!(rounded_count(9), 5);
        assert_eq!(rounded_count(4), 0);
    }

    #[test]
    fn aggregates_need_k_projects_from_k_owners() {
        let metric = |value: f64| {
            let mut metrics = MetricValues::new();
            metrics.insert(
                "churn".to_owned(),
                MetricValue {
                    value: Some(value),
                    sample: 100,
                },
            );
            metrics
        };
        let row = |project: &str, owner: &str, value: f64| BenchmarkContribution {
            project_id: project.to_owned(),
            owner: Some(owner.to_owned()),
            category: "gaming".to_owned(),
            platform: ALL.to_owned(),
            country: ALL.to_owned(),
            metrics: metric(value),
        };
        // Ten projects but one owner: nothing is published at k = 10.
        let same_owner: Vec<_> = (0..10)
            .map(|i| row(&format!("p{i}"), "user:one", i as f64))
            .collect();
        assert!(aggregate_benchmarks(&same_owner, None, None).is_empty());
        // Ten projects of ten owners: churn appears in gaming and all, with no deciles under 20.
        let owners: Vec<_> = (0..10)
            .map(|i| row(&format!("p{i}"), &format!("user:{i}"), i as f64))
            .collect();
        let groups = aggregate_benchmarks(&owners, None, None);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].category, ALL);
        assert_eq!(groups[0].projects, 10);
        assert_eq!(groups[0].p50, 4.5);
        assert_eq!(groups[0].p10, None);
        assert_eq!(groups[1].category, "gaming");
    }

    #[test]
    fn one_project_values_map_the_chart_measures() {
        use crate::model::{ChartCustomer, ChartInput, ChartProduct, ChartTx, TxKind};
        let at = |value: &str| {
            chrono::DateTime::parse_from_rfc3339(value)
                .unwrap()
                .timestamp_millis()
        };
        let customer = |id: &str, first: &str| ChartCustomer {
            id: id.to_owned(),
            first_seen: at(first),
            country: None,
            platform: None,
            app_version: None,
            attribution: None,
            attributes: None,
        };
        let mut input = ChartInput::empty(at("2026-09-01T12:00:00Z"));
        input.customers = vec![
            customer("c1", "2026-01-01T00:00:00Z"),
            customer("c2", "2026-01-05T00:00:00Z"),
        ];
        input.products = vec![ChartProduct {
            app_id: None,
            store_identifier: "pro".to_owned(),
            kind: "subscription".to_owned(),
            duration: Some("P1M".to_owned()),
        }];
        input.txs = vec![
            ChartTx::new(
                "t1",
                "c1",
                "pro",
                TxKind::Purchase,
                at("2026-01-02T00:00:00Z"),
                10.0,
            ),
            ChartTx::new(
                "t2",
                "c2",
                "pro",
                TxKind::Purchase,
                at("2026-08-01T00:00:00Z"),
                10.0,
            ),
        ];
        let mut minimum = HashMap::new();
        for id in [
            "initial_conversion",
            "trial_conversion",
            "conversion_to_paying",
            "churn",
            "refund_rate",
            "ltv_per_customer",
            "ltv_per_paying_customer",
            "arpu",
            "price_monthly",
            "price_annual",
        ] {
            minimum.insert(id.to_owned(), 0);
        }
        let values = benchmark_values(&input, &[], &minimum);
        assert_eq!(values["initial_conversion"].value, Some(50.0));
        assert_eq!(values["initial_conversion"].sample, 2);
        assert_eq!(values["conversion_to_paying"].value, Some(50.0));
        assert_eq!(values["ltv_per_customer"].value, Some(5.0));
        assert_eq!(values["ltv_per_paying_customer"].value, Some(10.0));
        assert_eq!(values["price_monthly"].value, Some(10.0));
        assert_eq!(values["price_monthly"].sample, 2);
        assert_eq!(values["price_annual"].value, None);
        assert_eq!(values["trial_conversion"].value, None);
        // The whole-project slice keeps the values; a country slice with no data is dropped.
        let slices = project_benchmark_slices(&input, &minimum);
        assert_eq!(slices.len(), 1);
        assert_eq!(slices[0].platform, ALL);
        assert_eq!(slices[0].metrics["initial_conversion"].value, Some(50.0));
    }

    #[test]
    fn comparisons_report_standing_and_the_biggest_opportunity() {
        let peers = PeerPercentiles {
            projects: 10,
            p10: Some(10.0),
            p25: 20.0,
            p50: 30.0,
            p75: 40.0,
            p90: Some(50.0),
        };
        let mut groups = HashMap::new();
        groups.insert(
            "churn".to_owned(),
            BenchmarkAggregate {
                category: ALL.to_owned(),
                platform: ALL.to_owned(),
                country: ALL.to_owned(),
                metric: "churn".to_owned(),
                projects: 10,
                p10: peers.p10,
                p25: peers.p25,
                p50: peers.p50,
                p75: peers.p75,
                p90: peers.p90,
            },
        );
        let mut own = MetricValues::new();
        own.insert(
            "churn".to_owned(),
            MetricValue {
                value: Some(15.0),
                sample: 100,
            },
        );
        let (rows, opportunity) = compare_to_peers(Some(&own), &groups, None);
        let churn = rows.iter().find(|row| row.metric == "churn").unwrap();
        assert_eq!(churn.percentile, Some(18));
        // Lower is better for churn: 15 is a top quarter.
        assert_eq!(churn.standing, Some(Standing::TopQuarter));
        assert_eq!(opportunity, None);
        assert_eq!(estimate_percentile(5.0, &peers), 5.0);
        assert_eq!(estimate_percentile(60.0, &peers), 95.0);
    }
}
