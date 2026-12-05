//! Experiment types, metrics and the defaults each type starts with, ported from
//! `packages/core/src/experiments/catalog.ts`.
//!
//! The server, the dashboard and FullRevenue AI read these lists, so a metric id means the same
//! thing everywhere. The API's results document embeds [`EXPERIMENT_METRICS`] verbatim.

/// `EXPERIMENT_TYPES`' ids, in their published order.
#[allow(dead_code)] // Read by the OpenAPI document and the dashboard's form (later blocks).
pub const EXPERIMENT_TYPE_IDS: [&str; 7] = [
    "introductory_offer",
    "free_trial_offer",
    "paywall_design",
    "price_point",
    "subscription_duration",
    "subscription_ordering",
    "other",
];

/// `MetricKind`: `rate` (numerator ÷ denominator, Wilson interval), `mean` (per-customer average,
/// normal interval), `count` and `total` (no interval).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricKind {
    Rate,
    Mean,
    Count,
    Total,
}

impl MetricKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MetricKind::Rate => "rate",
            MetricKind::Mean => "mean",
            MetricKind::Count => "count",
            MetricKind::Total => "total",
        }
    }
}

/// Which direction wins (refunds and churn are better when lower).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Better {
    Higher,
    Lower,
}

impl Better {
    pub fn as_str(self) -> &'static str {
        match self {
            Better::Higher => "higher",
            Better::Lower => "lower",
        }
    }
}

/// One metric of the results table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MetricDef {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: MetricKind,
    pub unit: &'static str,
    pub better: Better,
    pub description: &'static str,
}

/// `EXPERIMENT_METRICS`, in the published order (the results document's `metrics` and every
/// variant's `metrics` keys).
pub const EXPERIMENT_METRICS: [MetricDef; 18] = [
    MetricDef {
        id: "initial_conversion_rate",
        name: "Initial conversion rate",
        kind: MetricKind::Rate,
        unit: "%",
        better: Better::Higher,
        description: "Customers who started a trial, a subscription or bought anything, divided by customers.",
    },
    MetricDef {
        id: "initial_conversions",
        name: "Initial conversions",
        kind: MetricKind::Count,
        unit: "#",
        better: Better::Higher,
        description: "Customers who started a trial, a subscription or bought anything after joining.",
    },
    MetricDef {
        id: "trials_started",
        name: "Trials started",
        kind: MetricKind::Count,
        unit: "#",
        better: Better::Higher,
        description: "Free trials started after joining.",
    },
    MetricDef {
        id: "trials_completed",
        name: "Trials completed",
        kind: MetricKind::Count,
        unit: "#",
        better: Better::Higher,
        description: "Trials that ended or turned into a paid subscription.",
    },
    MetricDef {
        id: "trials_converted",
        name: "Trials converted",
        kind: MetricKind::Count,
        unit: "#",
        better: Better::Higher,
        description: "Trials followed by a paid period, also through a product change.",
    },
    MetricDef {
        id: "trial_conversion_rate",
        name: "Trial conversion rate",
        kind: MetricKind::Rate,
        unit: "%",
        better: Better::Higher,
        description: "Trials converted divided by trials completed.",
    },
    MetricDef {
        id: "paid_customers",
        name: "Paid customers",
        kind: MetricKind::Count,
        unit: "#",
        better: Better::Higher,
        description: "Customers who paid at least once (trials excluded).",
    },
    MetricDef {
        id: "conversion_to_paying",
        name: "Conversion to paying",
        kind: MetricKind::Rate,
        unit: "%",
        better: Better::Higher,
        description: "Paid customers divided by customers.",
    },
    MetricDef {
        id: "active_subscribers",
        name: "Active subscribers",
        kind: MetricKind::Count,
        unit: "#",
        better: Better::Higher,
        description: "Customers with a paid subscription active now.",
    },
    MetricDef {
        id: "churned_subscribers",
        name: "Churned subscribers",
        kind: MetricKind::Count,
        unit: "#",
        better: Better::Lower,
        description: "Customers who had a paid subscription and have none active now.",
    },
    MetricDef {
        id: "refunded_customers",
        name: "Refunded customers",
        kind: MetricKind::Count,
        unit: "#",
        better: Better::Lower,
        description: "Customers with at least one refund.",
    },
    MetricDef {
        id: "refund_rate",
        name: "Refund rate",
        kind: MetricKind::Rate,
        unit: "%",
        better: Better::Lower,
        description: "Refunded customers divided by paid customers.",
    },
    MetricDef {
        id: "realized_ltv",
        name: "Realized LTV",
        kind: MetricKind::Total,
        unit: "$",
        better: Better::Higher,
        description: "Revenue so far, net of refunds, in USD.",
    },
    MetricDef {
        id: "realized_ltv_per_customer",
        name: "Realized LTV per customer",
        kind: MetricKind::Mean,
        unit: "$",
        better: Better::Higher,
        description: "Revenue so far divided by customers.",
    },
    MetricDef {
        id: "realized_ltv_per_paying_customer",
        name: "Realized LTV per paying customer",
        kind: MetricKind::Mean,
        unit: "$",
        better: Better::Higher,
        description: "Revenue so far divided by paid customers.",
    },
    MetricDef {
        id: "mrr",
        name: "MRR",
        kind: MetricKind::Total,
        unit: "$",
        better: Better::Higher,
        description: "Monthly value of the paid subscriptions active now.",
    },
    MetricDef {
        id: "mrr_per_customer",
        name: "MRR per customer",
        kind: MetricKind::Mean,
        unit: "$",
        better: Better::Higher,
        description: "MRR divided by customers.",
    },
    MetricDef {
        id: "mrr_per_paying_customer",
        name: "MRR per paying customer",
        kind: MetricKind::Mean,
        unit: "$",
        better: Better::Higher,
        description: "MRR divided by paid customers.",
    },
];

/// `METRIC_IDS`.
pub fn metric_def(id: &str) -> Option<&'static MetricDef> {
    EXPERIMENT_METRICS.iter().find(|metric| metric.id == id)
}

/// `PRIMARY_METRIC_IDS`: a primary metric needs an interval, so rates and per-customer means only.
#[allow(dead_code)] // The dashboard's metric picker reads it (later blocks).
pub fn primary_metric_ids() -> Vec<&'static str> {
    EXPERIMENT_METRICS
        .iter()
        .filter(|metric| matches!(metric.kind, MetricKind::Rate | MetricKind::Mean))
        .map(|metric| metric.id)
        .collect()
}

/// `TYPE_DEFAULTS`: the primary and secondary metrics each type starts with.
pub fn type_defaults(kind: &str) -> (&'static str, &'static [&'static str]) {
    match kind {
        "introductory_offer" => (
            "conversion_to_paying",
            &[
                "initial_conversion_rate",
                "realized_ltv_per_customer",
                "churned_subscribers",
            ],
        ),
        "free_trial_offer" => (
            "conversion_to_paying",
            &[
                "initial_conversion_rate",
                "trial_conversion_rate",
                "realized_ltv_per_customer",
            ],
        ),
        "price_point" => (
            "realized_ltv_per_customer",
            &[
                "conversion_to_paying",
                "initial_conversion_rate",
                "refund_rate",
            ],
        ),
        "subscription_duration" => (
            "realized_ltv_per_customer",
            &[
                "conversion_to_paying",
                "mrr_per_customer",
                "churned_subscribers",
            ],
        ),
        _ => (
            "initial_conversion_rate",
            &["conversion_to_paying", "realized_ltv_per_customer"],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_matches_the_typescript_lists() {
        assert_eq!(EXPERIMENT_METRICS.len(), 18);
        assert_eq!(
            primary_metric_ids(),
            vec![
                "initial_conversion_rate",
                "trial_conversion_rate",
                "conversion_to_paying",
                "refund_rate",
                "realized_ltv_per_customer",
                "realized_ltv_per_paying_customer",
                "mrr_per_customer",
                "mrr_per_paying_customer",
            ]
        );
        assert_eq!(type_defaults("price_point").0, "realized_ltv_per_customer");
        assert_eq!(type_defaults("free_trial_offer").0, "conversion_to_paying");
        assert_eq!(
            type_defaults("free_trial_offer").1,
            &[
                "initial_conversion_rate",
                "trial_conversion_rate",
                "realized_ltv_per_customer"
            ]
        );
        assert_eq!(
            type_defaults("other").1,
            &["conversion_to_paying", "realized_ltv_per_customer"]
        );
        assert_eq!(
            metric_def("refund_rate").expect("known").better,
            Better::Lower
        );
        assert_eq!(metric_def("mrr").expect("known").kind, MetricKind::Total);
    }
}
