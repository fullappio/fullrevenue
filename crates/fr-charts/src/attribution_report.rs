//! Revenue by campaign, ported from `packages/core/src/charts/attribution-report.ts`.
//!
//! Customers whose cohort date (the earlier of first seen and first transaction, as in the charts)
//! falls in `[from, to)`, grouped by one attribution dimension, with what they did since: trial
//! starts, paying customers, and revenue on day 0, by day 7, by day 30 and to date. Revenue is
//! purchases and renewals minus refunds recorded in the window, in the input's currency (USD), ads
//! excluded. A day-N window is "day 0 through day N" from the calendar day of the cohort date, like
//! the LTV charts.

use std::collections::HashMap;

use fr_core::js::js_round;

use crate::compute::{Prepared, is_paid_kind};
use crate::model::{ChartInput, ChartTx, TxKind};
use crate::time::{DAY, day_start};

#[derive(Debug, Clone, PartialEq)]
pub struct AttributionReportRow {
    /// The dimension's value; "" is customers without one.
    pub key: String,
    pub customers: i64,
    pub trial_starts: i64,
    pub paying_customers: i64,
    /// Paying customers ÷ customers, in %.
    pub conversion_to_paying: Option<f64>,
    pub revenue_day_0: f64,
    pub revenue_day_7: f64,
    pub revenue_day_30: f64,
    pub revenue_to_date: f64,
    pub revenue_per_customer: Option<f64>,
    pub revenue_per_paying_customer: Option<f64>,
    /// Some customers' day-7 (day-30) window has not closed yet, so the figure can still grow.
    pub day_7_incomplete: bool,
    pub day_30_incomplete: bool,
}

impl AttributionReportRow {
    fn blank(key: &str) -> Self {
        Self {
            key: key.to_owned(),
            customers: 0,
            trial_starts: 0,
            paying_customers: 0,
            conversion_to_paying: None,
            revenue_day_0: 0.0,
            revenue_day_7: 0.0,
            revenue_day_30: 0.0,
            revenue_to_date: 0.0,
            revenue_per_customer: None,
            revenue_per_paying_customer: None,
            day_7_incomplete: false,
            day_30_incomplete: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AttributionReportOptions {
    pub from: i64,
    pub to: i64,
    /// `media_source | campaign | ad_group | keyword | ad | creative`.
    pub group_by: String,
    /// Only customers with this media source (`Some("")` = without one).
    pub media_source: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AttributionReport {
    pub rows: Vec<AttributionReportRow>,
    pub total: AttributionReportRow,
}

fn window_end(t: i64, days: i64) -> i64 {
    day_start(t) + (days + 1) * DAY
}

/// `Math.round(n * 100) / 100`.
fn r2(n: f64) -> f64 {
    js_round(n * 100.0) / 100.0
}

pub fn attribution_report(input: &ChartInput, o: &AttributionReportOptions) -> AttributionReport {
    let d = Prepared::new(input.clone());
    let now = input.now;
    let by_id: HashMap<&str, &crate::model::ChartCustomer> =
        input.customers.iter().map(|c| (c.id.as_str(), c)).collect();
    let revenue = |txs: &[ChartTx], from: i64, to: i64| -> f64 {
        txs.iter()
            .filter(|t| t.at >= from && t.at < to && t.at <= now && t.kind != TxKind::Trial)
            .map(|t| d.money(t))
            .sum()
    };

    let mut groups: Vec<AttributionReportRow> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut total = AttributionReportRow::blank("");
    for (id, at) in d.cohort_date() {
        if *at < o.from || *at >= o.to {
            continue;
        }
        let attribution = by_id.get(id.as_str()).and_then(|c| c.attribution.as_ref());
        let media_source = attribution
            .and_then(|a| a.get("media_source").cloned().flatten())
            .unwrap_or_default();
        if let Some(want) = &o.media_source
            && &media_source != want
        {
            continue;
        }
        let key = attribution
            .and_then(|a| a.get(&o.group_by).cloned().flatten())
            .unwrap_or_default();
        let gi = match index.get(&key) {
            Some(&i) => i,
            None => {
                index.insert(key.clone(), groups.len());
                groups.push(AttributionReportRow::blank(&key));
                groups.len() - 1
            }
        };
        let txs = d.txs_of(id);
        let start = day_start(*at);
        let first = txs.iter().find(|t| is_paid_kind(t.kind));
        let refunded = first.and_then(|f| d.refunded_at(f));
        let paying = first.is_some_and(|f| f.at <= now) && refunded.is_none_or(|r| r > now);
        for row in [&mut groups[gi], &mut total] {
            row.customers += 1;
            if txs.iter().any(|t| t.kind == TxKind::Trial) {
                row.trial_starts += 1;
            }
            if paying {
                row.paying_customers += 1;
            }
            row.revenue_day_0 += revenue(txs, start, window_end(*at, 0));
            row.revenue_day_7 += revenue(txs, start, window_end(*at, 7));
            row.revenue_day_30 += revenue(txs, start, window_end(*at, 30));
            row.revenue_to_date += revenue(txs, start, i64::MAX);
            if window_end(*at, 7) > now {
                row.day_7_incomplete = true;
            }
            if window_end(*at, 30) > now {
                row.day_30_incomplete = true;
            }
        }
    }
    let finish = |r: AttributionReportRow| -> AttributionReportRow {
        let customers = r.customers;
        let paying = r.paying_customers;
        AttributionReportRow {
            revenue_day_0: r2(r.revenue_day_0),
            revenue_day_7: r2(r.revenue_day_7),
            revenue_day_30: r2(r.revenue_day_30),
            revenue_to_date: r2(r.revenue_to_date),
            conversion_to_paying: if customers > 0 {
                Some(js_round((paying as f64 / customers as f64) * 1000.0) / 10.0)
            } else {
                None
            },
            revenue_per_customer: if customers > 0 {
                Some(r2(r.revenue_to_date / customers as f64))
            } else {
                None
            },
            revenue_per_paying_customer: if paying > 0 {
                Some(r2(r.revenue_to_date / paying as f64))
            } else {
                None
            },
            ..r
        }
    };
    let mut rows: Vec<AttributionReportRow> = groups.into_iter().map(finish).collect();
    rows.sort_by(|a, b| {
        b.revenue_to_date
            .partial_cmp(&a.revenue_to_date)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.customers.cmp(&a.customers))
            .then_with(|| match (a.key.is_empty(), b.key.is_empty()) {
                (true, true) => std::cmp::Ordering::Equal,
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                (false, false) => a.key.cmp(&b.key),
            })
    });
    AttributionReport {
        rows,
        total: finish(total),
    }
}
