//! Shapes and catalogue for experiments, ported from
//! `apps/dashboard/src/pages/experiments/lib.ts` and `packages/core/src/experiments/catalog.ts`.

use std::collections::HashMap;

use crate::pages::customers::Rules;

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Variant {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub offering_id: String,
    #[serde(default)]
    pub placements: HashMap<String, Option<String>>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Experiment {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub primary_metric: String,
    #[serde(default)]
    pub secondary_metrics: Vec<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub enrollment: String,
    #[serde(default)]
    pub track_paywall_views: bool,
    #[serde(default)]
    pub audience_id: Option<String>,
    #[serde(default)]
    pub audience_rules: Option<Rules>,
    #[serde(default)]
    pub enrollment_percent: f64,
    #[serde(default)]
    pub priority: f64,
    #[serde(default)]
    pub variants: Vec<Variant>,
    #[serde(default)]
    pub started_at: Option<f64>,
    #[serde(default)]
    pub paused_at: Option<f64>,
    #[serde(default)]
    pub stopped_at: Option<f64>,
    #[serde(default)]
    pub created_at: f64,
    #[serde(default)]
    pub enrolled_customers: Option<f64>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Audience {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub rules: Rules,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct TargetingRule {
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Copy)]
pub struct ExperimentType {
    pub id: &'static str,
    pub name: &'static str,
    pub hint: &'static str,
}

pub const EXPERIMENT_TYPES: &[ExperimentType] = &[
    ExperimentType { id: "introductory_offer", name: "Introductory offer", hint: "Test an introductory price, such as the first month for $1.99, against the price you charge today." },
    ExperimentType { id: "free_trial_offer", name: "Free trial offer", hint: "Test a longer or shorter free trial, or a trial against none." },
    ExperimentType { id: "paywall_design", name: "Paywall design", hint: "Keep the products and change the paywall: layout, copy, images or the plan selected first." },
    ExperimentType { id: "price_point", name: "Price point", hint: "Test a higher or lower price for the same plan." },
    ExperimentType { id: "subscription_duration", name: "Subscription duration", hint: "Test plan lengths against each other, such as annual against monthly or weekly." },
    ExperimentType { id: "subscription_ordering", name: "Subscription ordering", hint: "Show the same plans in another order, or with another plan first." },
    ExperimentType { id: "other", name: "Other", hint: "Any other change of offerings or placements." },
];

#[derive(Clone, Copy)]
pub struct MetricDef {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: &'static str,
    pub unit: &'static str,
    pub better: &'static str,
    pub description: &'static str,
}

pub const EXPERIMENT_METRICS: &[MetricDef] = &[
    MetricDef { id: "initial_conversion_rate", name: "Initial conversion rate", kind: "rate", unit: "%", better: "higher", description: "Customers who started a trial, a subscription or bought anything, divided by customers." },
    MetricDef { id: "initial_conversions", name: "Initial conversions", kind: "count", unit: "#", better: "higher", description: "Customers who started a trial, a subscription or bought anything after joining." },
    MetricDef { id: "trials_started", name: "Trials started", kind: "count", unit: "#", better: "higher", description: "Free trials started after joining." },
    MetricDef { id: "trials_completed", name: "Trials completed", kind: "count", unit: "#", better: "higher", description: "Trials that ended or turned into a paid subscription." },
    MetricDef { id: "trials_converted", name: "Trials converted", kind: "count", unit: "#", better: "higher", description: "Trials followed by a paid period, also through a product change." },
    MetricDef { id: "trial_conversion_rate", name: "Trial conversion rate", kind: "rate", unit: "%", better: "higher", description: "Trials converted divided by trials completed." },
    MetricDef { id: "paid_customers", name: "Paid customers", kind: "count", unit: "#", better: "higher", description: "Customers who paid at least once (trials excluded)." },
    MetricDef { id: "conversion_to_paying", name: "Conversion to paying", kind: "rate", unit: "%", better: "higher", description: "Paid customers divided by customers." },
    MetricDef { id: "active_subscribers", name: "Active subscribers", kind: "count", unit: "#", better: "higher", description: "Customers with a paid subscription active now." },
    MetricDef { id: "churned_subscribers", name: "Churned subscribers", kind: "count", unit: "#", better: "lower", description: "Customers who had a paid subscription and have none active now." },
    MetricDef { id: "refunded_customers", name: "Refunded customers", kind: "count", unit: "#", better: "lower", description: "Customers with at least one refund." },
    MetricDef { id: "refund_rate", name: "Refund rate", kind: "rate", unit: "%", better: "lower", description: "Refunded customers divided by paid customers." },
    MetricDef { id: "realized_ltv", name: "Realized LTV", kind: "total", unit: "$", better: "higher", description: "Revenue so far, net of refunds, in USD." },
    MetricDef { id: "realized_ltv_per_customer", name: "Realized LTV per customer", kind: "mean", unit: "$", better: "higher", description: "Revenue so far divided by customers." },
    MetricDef { id: "realized_ltv_per_paying_customer", name: "Realized LTV per paying customer", kind: "mean", unit: "$", better: "higher", description: "Revenue so far divided by paid customers." },
    MetricDef { id: "mrr", name: "MRR", kind: "total", unit: "$", better: "higher", description: "Monthly value of the paid subscriptions active now." },
    MetricDef { id: "mrr_per_customer", name: "MRR per customer", kind: "mean", unit: "$", better: "higher", description: "MRR divided by customers." },
    MetricDef { id: "mrr_per_paying_customer", name: "MRR per paying customer", kind: "mean", unit: "$", better: "higher", description: "MRR divided by paid customers." },
];

pub fn metric(id: &str) -> MetricDef {
    EXPERIMENT_METRICS
        .iter()
        .copied()
        .find(|metric| metric.id == id)
        .unwrap_or(MetricDef {
            id: "",
            name: "",
            kind: "count",
            unit: "#",
            better: "higher",
            description: "",
        })
}

pub fn format_metric(id: &str, value: Option<f64>) -> String {
    let Some(value) = value else {
        return "—".to_string();
    };
    let metric = metric(id);
    match metric.unit {
        "%" => {
            let percent = value * 100.0;
            if percent < 10.0 {
                format!("{percent:.1}%").replace(".0%", "%")
            } else {
                format!("{percent:.0}%")
            }
        }
        "$" => crate::fmt::usd(value),
        _ => crate::fmt::int(value),
    }
}

pub fn signed_pct(value: Option<f64>) -> String {
    match value {
        Some(value) => format!(
            "{}{:.1}%",
            if value > 0.0 { "+" } else { "" },
            value * 100.0
        ),
        None => "—".to_string(),
    }
}

pub fn pct0(value: Option<f64>) -> String {
    match value {
        Some(value) if value > 0.99 => ">99%".to_string(),
        Some(value) if value < 0.01 => "<1%".to_string(),
        Some(value) => format!("{:.0}%", value * 100.0),
        None => "—".to_string(),
    }
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct MetricValue {
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub numerator: Option<f64>,
    #[serde(default)]
    pub denominator: Option<f64>,
    #[serde(default)]
    pub lower: Option<f64>,
    #[serde(default)]
    pub upper: Option<f64>,
    #[serde(default)]
    pub lift: Option<f64>,
    #[serde(default)]
    pub lift_lower: Option<f64>,
    #[serde(default)]
    pub lift_upper: Option<f64>,
    #[serde(default)]
    pub chance_to_beat_control: Option<f64>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct VariantResult {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub offering_id: Option<String>,
    #[serde(default)]
    pub customers: f64,
    #[serde(default)]
    pub paywall_viewers: f64,
    #[serde(default)]
    pub metrics: HashMap<String, MetricValue>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct ResultVariants {
    #[serde(default)]
    pub items: Vec<VariantResult>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct GuidanceLeader {
    #[serde(default)]
    pub chance_to_beat_control: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Guidance {
    #[serde(default)]
    pub enough_data: bool,
    #[serde(default)]
    pub leader: Option<GuidanceLeader>,
    #[serde(default)]
    pub message: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Results {
    #[serde(default)]
    pub primary_metric: String,
    #[serde(default)]
    pub secondary_metrics: Vec<String>,
    #[serde(default)]
    pub control_variant_id: String,
    #[serde(default)]
    pub variants: ResultVariants,
    #[serde(default)]
    pub guidance: Guidance,
}

pub fn is_primary_metric(id: &str) -> bool {
    matches!(metric(id).kind, "rate" | "mean")
}

pub fn type_name(id: &str) -> String {
    EXPERIMENT_TYPES
        .iter()
        .find(|kind| kind.id == id)
        .map(|kind| kind.name.to_string())
        .unwrap_or_else(|| "Other".to_string())
}

pub fn status_tone(status: &str) -> &'static str {
    match status {
        "running" => "up",
        "paused" => "gold",
        "stopped" => "info",
        _ => "muted",
    }
}

pub fn status_label(status: &str) -> String {
    let mut chars = status.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

pub fn variant_default_name(id: &str) -> String {
    if id == "a" {
        "Control".to_string()
    } else {
        format!("Treatment {}", id.to_uppercase())
    }
}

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
        "paywall_design" => (
            "initial_conversion_rate",
            &["conversion_to_paying", "realized_ltv_per_customer"],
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
        "subscription_ordering" => (
            "initial_conversion_rate",
            &["conversion_to_paying", "realized_ltv_per_customer"],
        ),
        _ => (
            "initial_conversion_rate",
            &["conversion_to_paying", "realized_ltv_per_customer"],
        ),
    }
}

pub const VARIANT_IDS: [&str; 4] = ["a", "b", "c", "d"];
pub const MAX_VARIANTS: usize = 4;

pub const TREATMENT_HELP: &[(&str, &str)] = &[
    ("introductory_offer", "Swap each package's product for one with an introductory price, set up in the store."),
    ("free_trial_offer", "Swap each package's product for one with a longer, shorter or no free trial."),
    ("paywall_design", "Keep the packages; a copy of the control's paywall is made for you to change."),
    ("price_point", "Swap each package's product for one with another price."),
    ("subscription_duration", "Swap a package's product for one with another period, such as annual for monthly."),
    ("subscription_ordering", "Drag the packages into another order. The first package is the one the paywall selects by default."),
    ("other", "Change any package's product or the order."),
];

pub fn treatment_help(kind: &str) -> &'static str {
    TREATMENT_HELP
        .iter()
        .find(|(id, _)| *id == kind)
        .map(|(_, help)| *help)
        .unwrap_or("Change any package's product or the order.")
}
