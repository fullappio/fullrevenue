//! The chart catalog, ported from `packages/core/src/charts/catalog.ts`: every chart RevenueCat's
//! dashboard and API offer, with RevenueCat's API names, grouped the way its chart rail groups
//! them. Definitions are ours; `prd/charts/PRD.md` explains each one.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::time::Resolution;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unit {
    #[serde(rename = "$")]
    Dollar,
    #[serde(rename = "#")]
    Count,
    #[serde(rename = "%")]
    Percent,
}

impl Unit {
    pub const fn as_str(self) -> &'static str {
        match self {
            Unit::Dollar => "$",
            Unit::Count => "#",
            Unit::Percent => "%",
        }
    }

    /// The default decimal precision: none for counts, two otherwise.
    const fn default_precision(self) -> i32 {
        match self {
            Unit::Count => 0,
            _ => 2,
        }
    }
}

impl std::fmt::Display for Unit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeasureDef {
    pub id: String,
    pub display_name: String,
    pub description: String,
    pub unit: Unit,
    pub decimal_precision: i32,
    pub chartable: bool,
    pub tabulable: bool,
    /// A flow (summed over periods) rather than a snapshot or a rate: only flows get a `total` in
    /// the summary.
    pub flow: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectorOption {
    pub id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectorDef {
    pub id: String,
    pub display_name: String,
    pub default: String,
    pub options: Vec<SelectorOption>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GroupId {
    #[serde(rename = "revenue")]
    Revenue,
    #[serde(rename = "subscriptions")]
    Subscriptions,
    #[serde(rename = "ads")]
    Ads,
    #[serde(rename = "ltv")]
    Ltv,
    #[serde(rename = "customers")]
    Customers,
    #[serde(rename = "conversion")]
    Conversion,
    #[serde(rename = "paywalls")]
    Paywalls,
    #[serde(rename = "trials")]
    Trials,
    #[serde(rename = "churn")]
    Churn,
    #[serde(rename = "retention")]
    Retention,
}

impl GroupId {
    pub const fn as_str(self) -> &'static str {
        match self {
            GroupId::Revenue => "revenue",
            GroupId::Subscriptions => "subscriptions",
            GroupId::Ads => "ads",
            GroupId::Ltv => "ltv",
            GroupId::Customers => "customers",
            GroupId::Conversion => "conversion",
            GroupId::Paywalls => "paywalls",
            GroupId::Trials => "trials",
            GroupId::Churn => "churn",
            GroupId::Retention => "retention",
        }
    }
}

/// Dimensions with a fixed id. Custom attributes are `custom_attribute:<key>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dim {
    App,
    Store,
    Product,
    #[serde(rename = "product_duration")]
    ProductDuration,
    Offering,
    Country,
    Platform,
    #[serde(rename = "app_version")]
    AppVersion,
    Paywall,
    #[serde(rename = "survey_option")]
    SurveyOption,
    #[serde(rename = "subscription_renewal_cycle_group")]
    SubscriptionRenewalCycleGroup,
    #[serde(rename = "offer_type")]
    OfferType,
    #[serde(rename = "media_source")]
    MediaSource,
    Campaign,
    #[serde(rename = "ad_group")]
    AdGroup,
    Keyword,
    Ad,
    Creative,
}

impl Dim {
    pub const fn as_str(self) -> &'static str {
        match self {
            Dim::App => "app",
            Dim::Store => "store",
            Dim::Product => "product",
            Dim::ProductDuration => "product_duration",
            Dim::Offering => "offering",
            Dim::Country => "country",
            Dim::Platform => "platform",
            Dim::AppVersion => "app_version",
            Dim::Paywall => "paywall",
            Dim::SurveyOption => "survey_option",
            Dim::SubscriptionRenewalCycleGroup => "subscription_renewal_cycle_group",
            Dim::OfferType => "offer_type",
            Dim::MediaSource => "media_source",
            Dim::Campaign => "campaign",
            Dim::AdGroup => "ad_group",
            Dim::Keyword => "keyword",
            Dim::Ad => "ad",
            Dim::Creative => "creative",
        }
    }
}

impl std::str::FromStr for Dim {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let all = [
            Dim::App,
            Dim::Store,
            Dim::Product,
            Dim::ProductDuration,
            Dim::Offering,
            Dim::Country,
            Dim::Platform,
            Dim::AppVersion,
            Dim::Paywall,
            Dim::SurveyOption,
            Dim::SubscriptionRenewalCycleGroup,
            Dim::OfferType,
            Dim::MediaSource,
            Dim::Campaign,
            Dim::AdGroup,
            Dim::Keyword,
            Dim::Ad,
            Dim::Creative,
        ];
        all.into_iter().find(|d| d.as_str() == s).ok_or(())
    }
}

pub const CUSTOM_ATTRIBUTE_PREFIX: &str = "custom_attribute:";

/// Reserved `$` attributes ($email, $phoneNumber, attribution …) are never dimensions: they would
/// put personal data in charts.
pub fn is_custom_attribute_dim(d: &str) -> bool {
    d.starts_with(CUSTOM_ATTRIBUTE_PREFIX)
        && d.len() > CUSTOM_ATTRIBUTE_PREFIX.len()
        && !d.starts_with(&format!("{CUSTOM_ATTRIBUTE_PREFIX}$"))
}

pub fn custom_attribute_key(d: &str) -> &str {
    &d[CUSTOM_ATTRIBUTE_PREFIX.len()..]
}

pub fn custom_attribute_dim(key: &str) -> String {
    format!("{CUSTOM_ATTRIBUTE_PREFIX}{key}")
}

pub const CUSTOM_ATTRIBUTES_GROUP: &str = "Custom attributes";

/// Display name and menu group of a fixed dimension.
pub fn dim_label(d: Dim) -> (&'static str, &'static str) {
    match d {
        Dim::App => ("App", "Store and product"),
        Dim::Store => ("Store", "Store and product"),
        Dim::Product => ("Product", "Store and product"),
        Dim::ProductDuration => ("Product duration", "Store and product"),
        Dim::Offering => ("Offering", "Store and product"),
        Dim::Country => ("Country", "Customer"),
        Dim::Platform => ("Platform", "Customer"),
        Dim::AppVersion => ("App version", "Customer"),
        Dim::Paywall => ("Paywall", "Paywall"),
        Dim::SurveyOption => ("Survey option", "Customer Center"),
        // Period dimensions: the paid period or trial a measure comes from.
        Dim::SubscriptionRenewalCycleGroup => ("Renewal Cycle", "Subscription"),
        Dim::OfferType => ("Offer type", "Products and offerings"),
        // Attribution: the customer's first-class attribution row.
        Dim::MediaSource => ("Media source", "Attribution"),
        Dim::Campaign => ("Campaign", "Attribution"),
        Dim::AdGroup => ("Ad group", "Attribution"),
        Dim::Keyword => ("Keyword", "Attribution"),
        Dim::Ad => ("Ad", "Attribution"),
        Dim::Creative => ("Creative", "Attribution"),
    }
}

/// Display name and menu group of any dimension: a custom attribute is named by its key.
pub fn dim_label_for(d: &str) -> (String, &'static str) {
    if is_custom_attribute_dim(d) {
        (custom_attribute_key(d).to_owned(), CUSTOM_ATTRIBUTES_GROUP)
    } else {
        match d.parse::<Dim>() {
            Ok(dim) => {
                let (name, group) = dim_label(dim);
                (name.to_owned(), group)
            }
            Err(()) => (d.to_owned(), ""),
        }
    }
}

/// - stock: a snapshot at the end of each period (active subscriptions, MRR).
/// - flow: things that happened during each period.
/// - cohort_series: a time series whose x axis is a cohort date; recent periods stay incomplete.
/// - cohort_table: cohorts × periods of age.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Stock,
    Flow,
    CohortSeries,
    CohortTable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayType {
    Line,
    Bar,
    StackedBar,
    Cohort,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartDef {
    pub name: String,
    pub display_name: String,
    pub group: GroupId,
    pub display_type: DisplayType,
    pub shape: Shape,
    pub description: String,
    pub measures: Vec<MeasureDef>,
    pub selectors: Vec<SelectorDef>,
    pub dims: Vec<Dim>,
    /// Offers the project's custom attributes as customer dimensions.
    pub custom_attributes: bool,
    pub segmentable: bool,
    pub default_resolution: Resolution,
    /// A FullRevenue name for a chart RevenueCat shows only in its dashboard.
    pub extension: bool,
    /// Listed in the dashboard's chart rail.
    pub in_rail: bool,
    /// Measures change with the data (one per survey option or cancel reason).
    pub dynamic_measures: bool,
}

impl ChartDef {
    pub fn selector(&self, id: &str) -> Option<&SelectorDef> {
        self.selectors.iter().find(|s| s.id == id)
    }

    /// The selectors' defaults overridden by `selectors`.
    pub fn merged_selectors(
        &self,
        selectors: &std::collections::HashMap<String, String>,
    ) -> std::collections::HashMap<String, String> {
        let mut sel: std::collections::HashMap<String, String> = self
            .selectors
            .iter()
            .map(|s| (s.id.clone(), s.default.clone()))
            .collect();
        for (k, v) in selectors {
            sel.insert(k.clone(), v.clone());
        }
        sel
    }
}

#[derive(Default)]
struct MeasureOpts {
    flow: bool,
    precision: Option<i32>,
    chartable: Option<bool>,
}

fn measure(
    id: &str,
    display_name: &str,
    unit: Unit,
    description: &str,
    o: MeasureOpts,
) -> MeasureDef {
    MeasureDef {
        id: id.to_owned(),
        display_name: display_name.to_owned(),
        description: description.to_owned(),
        unit,
        decimal_precision: o.precision.unwrap_or_else(|| unit.default_precision()),
        chartable: o.chartable.unwrap_or(true),
        tabulable: true,
        flow: o.flow,
    }
}

fn flow_m(id: &str, name: &str, unit: Unit, description: &str, o: MeasureOpts) -> MeasureDef {
    measure(id, name, unit, description, MeasureOpts { flow: true, ..o })
}

fn pct(id: &str, name: &str, description: &str) -> MeasureDef {
    measure(
        id,
        name,
        Unit::Percent,
        description,
        MeasureOpts {
            precision: Some(1),
            ..MeasureOpts::default()
        },
    )
}

fn days_selectors(ids: &[(&str, &str)], def: &str, id: &str, name: &str) -> SelectorDef {
    SelectorDef {
        id: id.to_owned(),
        display_name: name.to_owned(),
        default: def.to_owned(),
        options: ids
            .iter()
            .map(|(i, n)| SelectorOption {
                id: (*i).to_owned(),
                display_name: (*n).to_owned(),
            })
            .collect(),
    }
}

pub fn conversion_timeframe() -> SelectorDef {
    days_selectors(
        &[
            ("0_days", "Day 0"),
            ("3_days", "3 days"),
            ("7_days", "7 days"),
            ("14_days", "14 days"),
            ("30_days", "30 days"),
            ("unbounded", "Unbounded"),
        ],
        "7_days",
        "conversion_timeframe",
        "Conversion timeframe",
    )
}

pub fn customer_lifetime() -> SelectorDef {
    days_selectors(
        &[
            ("0_days", "Day 0"),
            ("7_days", "7 days"),
            ("14_days", "14 days"),
            ("30_days", "30 days"),
            ("60_days", "60 days"),
            ("90_days", "90 days"),
            ("180_days", "180 days"),
            ("365_days", "1 year"),
            ("unbounded", "Unbounded"),
        ],
        "30_days",
        "customer_lifetime",
        "Customer lifetime",
    )
}

fn revenue_type() -> SelectorDef {
    SelectorDef {
        id: "revenue_type".to_owned(),
        display_name: "Revenue type".to_owned(),
        default: "revenue".to_owned(),
        options: vec![
            SelectorOption {
                id: "revenue".to_owned(),
                display_name: "Revenue".to_owned(),
            },
            SelectorOption {
                id: "revenue_net_of_taxes".to_owned(),
                display_name: "Revenue (net of taxes)".to_owned(),
            },
            SelectorOption {
                id: "proceeds".to_owned(),
                display_name: "Proceeds".to_owned(),
            },
        ],
    }
}

/// Attribution dimensions: customer dimensions, offered wherever the customer's country is.
fn attr() -> Vec<Dim> {
    vec![
        Dim::MediaSource,
        Dim::Campaign,
        Dim::AdGroup,
        Dim::Keyword,
        Dim::Ad,
        Dim::Creative,
    ]
}

fn with_attr(mut base: Vec<Dim>) -> Vec<Dim> {
    base.extend(attr());
    base
}

fn money() -> Vec<Dim> {
    with_attr(vec![
        Dim::App,
        Dim::Store,
        Dim::Product,
        Dim::ProductDuration,
        Dim::Offering,
        Dim::Country,
        Dim::Platform,
        Dim::AppVersion,
    ])
}

fn subs() -> Vec<Dim> {
    money()
}

fn customer() -> Vec<Dim> {
    with_attr(vec![Dim::Country, Dim::Platform, Dim::AppVersion])
}

fn ads() -> Vec<Dim> {
    with_attr(vec![Dim::App, Dim::Country, Dim::Platform, Dim::AppVersion])
}

fn paywall() -> Vec<Dim> {
    with_attr(vec![
        Dim::Paywall,
        Dim::App,
        Dim::Country,
        Dim::Platform,
        Dim::AppVersion,
    ])
}

fn cycle() -> Vec<Dim> {
    vec![Dim::SubscriptionRenewalCycleGroup]
}

fn period() -> Vec<Dim> {
    vec![Dim::SubscriptionRenewalCycleGroup, Dim::OfferType]
}

struct DefInit {
    name: &'static str,
    display_name: &'static str,
    group: GroupId,
    display_type: DisplayType,
    shape: Shape,
    description: &'static str,
    measures: Vec<MeasureDef>,
    dims: Vec<Dim>,
}

/// Fills the defaults `def` fills: no selectors, segmentable, in the rail, a resolution from the
/// shape, custom attributes wherever the rows have a country.
fn def(d: DefInit) -> ChartDef {
    let custom_attributes = d.dims.contains(&Dim::Country);
    ChartDef {
        name: d.name.to_owned(),
        display_name: d.display_name.to_owned(),
        group: d.group,
        display_type: d.display_type,
        shape: d.shape,
        description: d.description.to_owned(),
        measures: d.measures,
        selectors: Vec::new(),
        dims: d.dims,
        custom_attributes,
        segmentable: true,
        default_resolution: if d.shape == Shape::CohortTable {
            Resolution::Month
        } else {
            Resolution::Day
        },
        extension: false,
        in_rail: true,
        dynamic_measures: false,
    }
}

/// Whether a chart takes this dimension as a filter (and, when segmentable, as a segment).
pub fn supports_dim(d: &ChartDef, name: &str) -> bool {
    if let Ok(dim) = name.parse::<Dim>() {
        d.dims.contains(&dim)
    } else {
        d.custom_attributes && is_custom_attribute_dim(name)
    }
}

/// Answers from Google Play's cancel survey (`cancelSurveyResult.reason`), in the order Google lists
/// them.
pub const CANCEL_REASONS: &[(&str, &str)] = &[
    ("CANCEL_SURVEY_REASON_NOT_ENOUGH_USAGE", "Not enough usage"),
    ("CANCEL_SURVEY_REASON_TECHNICAL_ISSUES", "Technical issues"),
    ("CANCEL_SURVEY_REASON_COST_RELATED", "Cost related"),
    (
        "CANCEL_SURVEY_REASON_FOUND_BETTER_APP",
        "Found a better app",
    ),
    ("CANCEL_SURVEY_REASON_OTHERS", "Other"),
    ("UNKNOWN", "No answer"),
];

fn build_charts() -> Vec<ChartDef> {
    use DisplayType::*;
    use GroupId::*;
    use Shape::*;

    vec![
        // Revenue
        ChartDef {
            selectors: vec![revenue_type()],
            ..def(DefInit {
                name: "revenue",
                display_name: "Revenue",
                group: Revenue,
                display_type: Bar,
                shape: Flow,
                dims: money_with_period(),
                description: "Money received in each period from subscriptions, one-time purchases and ads, minus refunds recorded in the period.",
                measures: vec![
                    flow_m(
                        "revenue",
                        "Revenue",
                        Unit::Dollar,
                        "Gross purchases, renewals, one-time purchases and ad revenue, minus refunds recorded in the period.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "transactions",
                        "Transactions",
                        Unit::Count,
                        "Paid purchases and renewals in the period. Refunds do not reduce it; ad revenue is not a transaction.",
                        MeasureOpts::default(),
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "arr",
                display_name: "ARR",
                group: Revenue,
                display_type: Line,
                shape: Stock,
                dims: with_cycle(subs()),
                description: "Annual recurring revenue: MRR at the end of each period times 12.",
                measures: vec![measure(
                    "arr",
                    "ARR",
                    Unit::Dollar,
                    "MRR at the end of the period × 12.",
                    MeasureOpts::default(),
                )],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "mrr",
                display_name: "MRR",
                group: Revenue,
                display_type: Line,
                shape: Stock,
                dims: with_cycle(subs()),
                description: "Monthly recurring revenue: every active paid subscription's price normalised to one month, at the end of each period.",
                measures: vec![measure(
                    "mrr",
                    "MRR",
                    Unit::Dollar,
                    "Sum of the monthly value of each paid subscription with access at the end of the period.",
                    MeasureOpts::default(),
                )],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "mrr_movement",
                display_name: "MRR Movement",
                group: Revenue,
                display_type: StackedBar,
                shape: Flow,
                dims: subs(),
                description: "How MRR changed in each period: new, resubscribed and expanded MRR added; churned and contracted MRR lost.",
                measures: vec![
                    flow_m(
                        "new_mrr",
                        "New MRR",
                        Unit::Dollar,
                        "Monthly value of subscriptions that became paid, other than resubscriptions and product changes.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "resubscription_mrr",
                        "Resubscription MRR",
                        Unit::Dollar,
                        "Monthly value of subscriptions started by customers whose earlier subscription had ended.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "expansion_mrr",
                        "Expansion MRR",
                        Unit::Dollar,
                        "Increase from product changes and renewals at a higher monthly value.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "churned_mrr",
                        "Churned MRR",
                        Unit::Dollar,
                        "Monthly value lost when paid subscriptions ended, net of billing recoveries (negative).",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "contraction_mrr",
                        "Contraction MRR",
                        Unit::Dollar,
                        "Decrease from product changes and renewals at a lower monthly value (negative).",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "movement",
                        "MRR Movement",
                        Unit::Dollar,
                        "The sum of the other measures: MRR at the end of the period minus MRR at its start.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "non-subscription_purchases",
                display_name: "Non-subscription Purchases",
                group: Revenue,
                display_type: Bar,
                shape: Flow,
                dims: money(),
                description: "One-time purchases (consumables, non-consumables and lifetime unlocks) made in each period.",
                measures: vec![flow_m(
                    "purchases",
                    "Non-subscription Purchases",
                    Unit::Count,
                    "One-time purchases in the period.",
                    MeasureOpts::default(),
                )],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "ad_revenue",
                display_name: "Ad Revenue",
                group: Revenue,
                display_type: Bar,
                shape: Flow,
                dims: ads(),
                description: "Ad revenue the SDK reported in each period, converted at the date of each ad.",
                measures: vec![flow_m(
                    "ad_revenue",
                    "Ad Revenue",
                    Unit::Dollar,
                    "Revenue from rc_ads_ad_revenue events.",
                    MeasureOpts::default(),
                )],
            })
        },
        // Subscriptions
        ChartDef {
            ..def(DefInit {
                name: "actives",
                display_name: "Active Subscriptions",
                group: Subscriptions,
                display_type: Line,
                shape: Stock,
                dims: with_period(subs()),
                description: "Paid subscriptions with access at the end of each period, including cancelled ones that have not expired and ones in a grace period.",
                measures: vec![measure(
                    "actives",
                    "Active Subscriptions",
                    Unit::Count,
                    "Paid subscriptions with access at the end of the period. Trials are not counted.",
                    MeasureOpts::default(),
                )],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "actives_movement",
                display_name: "Active Subscriptions Movement",
                group: Subscriptions,
                display_type: StackedBar,
                shape: Flow,
                dims: subs(),
                description: "How the number of active subscriptions changed in each period.",
                measures: vec![
                    flow_m(
                        "new_actives",
                        "New Actives",
                        Unit::Count,
                        "Subscriptions that became paid, other than resubscriptions and paid-to-paid product changes.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "resubscription_actives",
                        "Resubscription Actives",
                        Unit::Count,
                        "Paid subscriptions started by customers whose earlier subscription had ended.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "churned_actives",
                        "Churned Actives",
                        Unit::Count,
                        "Paid subscriptions that lost access, net of billing recoveries (negative).",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "movement",
                        "Active Subscriptions Movement",
                        Unit::Count,
                        "New + resubscription − churned actives.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "actives_new",
                display_name: "Paid Subscriptions",
                group: Subscriptions,
                display_type: StackedBar,
                shape: Flow,
                dims: with_period(subs()),
                description: "Subscriptions whose first paid period started in each period, by how they started.",
                measures: vec![
                    flow_m(
                        "new_paid",
                        "New Paid Subscriptions",
                        Unit::Count,
                        "All subscriptions whose first paid period started in the period.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "trial_conversions",
                        "Trial Conversions",
                        Unit::Count,
                        "Subscriptions that started with a free trial and converted to paid.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "direct",
                        "Direct Purchases",
                        Unit::Count,
                        "Subscriptions bought without a trial (paid introductory offers included).",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "product_changes",
                        "Product Changes",
                        Unit::Count,
                        "Subscriptions started by changing from another product.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "resubscriptions",
                        "Resubscriptions",
                        Unit::Count,
                        "Subscriptions started by customers whose earlier subscription had ended.",
                        MeasureOpts::default(),
                    ),
                ],
            })
        },
        ChartDef {
            segmentable: false,
            selectors: vec![SelectorDef {
                id: "retention_scale".to_owned(),
                display_name: "Show".to_owned(),
                default: "relative".to_owned(),
                options: vec![
                    SelectorOption {
                        id: "relative".to_owned(),
                        display_name: "Relative (%)".to_owned(),
                    },
                    SelectorOption {
                        id: "absolute".to_owned(),
                        display_name: "Absolute (#)".to_owned(),
                    },
                ],
            }],
            ..def(DefInit {
                name: "subscription_retention",
                display_name: "Subscription Retention",
                group: Subscriptions,
                display_type: Cohort,
                shape: CohortTable,
                dims: subs(),
                description: "Paid subscriptions cohorted by their first paid date, and how many reached each later paid period.",
                measures: vec![measure(
                    "retention",
                    "Retention",
                    Unit::Percent,
                    "Subscriptions that reached the paid period, among those that had time to reach it.",
                    MeasureOpts {
                        precision: Some(1),
                        ..MeasureOpts::default()
                    },
                )],
            })
        },
        ChartDef {
            selectors: vec![SelectorDef {
                id: "status_measure".to_owned(),
                display_name: "Measure".to_owned(),
                default: "actives".to_owned(),
                options: vec![
                    SelectorOption {
                        id: "actives".to_owned(),
                        display_name: "Active Subscriptions".to_owned(),
                    },
                    SelectorOption {
                        id: "trials".to_owned(),
                        display_name: "Active Trials".to_owned(),
                    },
                    SelectorOption {
                        id: "mrr".to_owned(),
                        display_name: "MRR".to_owned(),
                    },
                    SelectorOption {
                        id: "arr".to_owned(),
                        display_name: "ARR".to_owned(),
                    },
                ],
            }],
            ..def(DefInit {
                name: "subscription_status",
                display_name: "Subscription Status",
                group: Subscriptions,
                display_type: StackedBar,
                shape: Stock,
                dims: with_period(subs()),
                description: "Active subscriptions, trials, MRR or ARR at the end of each period, split by each subscription's current renewal state.",
                measures: vec![
                    measure(
                        "set_to_renew",
                        "Set to renew",
                        Unit::Count,
                        "Will renew at the end of the current period.",
                        MeasureOpts::default(),
                    ),
                    measure(
                        "set_to_cancel",
                        "Set to cancel",
                        Unit::Count,
                        "Auto-renew is off: access ends at the end of the current period.",
                        MeasureOpts::default(),
                    ),
                    measure(
                        "billing_issue",
                        "Billing issue",
                        Unit::Count,
                        "The renewal failed; the subscription is in a grace period or billing retry.",
                        MeasureOpts::default(),
                    ),
                ],
            })
        },
        // Ads
        ChartDef {
            ..def(DefInit {
                name: "ad_rpm",
                display_name: "eCPM",
                group: Ads,
                display_type: Line,
                shape: Flow,
                dims: ads(),
                description: "Ad revenue per thousand ad impressions.",
                measures: vec![
                    measure(
                        "ecpm",
                        "eCPM",
                        Unit::Dollar,
                        "Ad revenue ÷ impressions × 1,000.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "ad_revenue",
                        "Ad Revenue",
                        Unit::Dollar,
                        "Revenue from rc_ads_ad_revenue events.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "impressions",
                        "Impressions",
                        Unit::Count,
                        "Ads displayed.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "ad_impressions",
                display_name: "Impressions",
                group: Ads,
                display_type: Bar,
                shape: Flow,
                dims: ads(),
                description: "Ads displayed in each period.",
                measures: vec![flow_m(
                    "impressions",
                    "Impressions",
                    Unit::Count,
                    "rc_ads_ad_displayed events.",
                    MeasureOpts::default(),
                )],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "ad_fill_rate",
                display_name: "Fill Rate",
                group: Ads,
                display_type: Line,
                shape: Flow,
                dims: ads(),
                description: "Share of ad requests that were filled with an ad.",
                measures: vec![
                    pct(
                        "fill_rate",
                        "Fill Rate",
                        "Loaded ÷ (loaded + failed to load).",
                    ),
                    flow_m(
                        "requests",
                        "Ad Requests",
                        Unit::Count,
                        "Ads loaded plus ads that failed to load.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "filled",
                        "Filled Requests",
                        Unit::Count,
                        "Ads loaded.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "ad_monetized_customers",
                display_name: "Ad Monetized Customers",
                group: Ads,
                display_type: Line,
                shape: Flow,
                dims: ads(),
                description: "Customers who saw at least one monetized ad per day, averaged over the days of each period.",
                measures: vec![measure(
                    "monetized_customers",
                    "Ad Monetized Customers",
                    Unit::Count,
                    "Average daily customers with at least one ad revenue event.",
                    MeasureOpts {
                        precision: Some(1),
                        ..MeasureOpts::default()
                    },
                )],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "ad_clicks",
                display_name: "Clicks",
                group: Ads,
                display_type: Bar,
                shape: Flow,
                dims: ads(),
                description: "Ads opened in each period.",
                measures: vec![flow_m(
                    "clicks",
                    "Clicks",
                    Unit::Count,
                    "rc_ads_ad_opened events.",
                    MeasureOpts::default(),
                )],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "ad_ctr",
                display_name: "CTR",
                group: Ads,
                display_type: Line,
                shape: Flow,
                dims: ads(),
                description: "Ad click-through rate: clicks over impressions.",
                measures: vec![
                    pct("ctr", "CTR", "Clicks ÷ impressions."),
                    flow_m(
                        "clicks",
                        "Clicks",
                        Unit::Count,
                        "Ads opened.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "impressions",
                        "Impressions",
                        Unit::Count,
                        "Ads displayed.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "ad_arpdau",
                display_name: "ARPDAU (Ad Users)",
                group: Ads,
                display_type: Line,
                shape: Flow,
                dims: ads(),
                description: "Average ad revenue per daily ad-monetized customer.",
                measures: vec![measure(
                    "arpdau",
                    "ARPDAU",
                    Unit::Dollar,
                    "Ad revenue ÷ the sum over the period's days of that day's ad-monetized customers.",
                    MeasureOpts {
                        precision: Some(4),
                        ..MeasureOpts::default()
                    },
                )],
            })
        },
        // LTV
        ChartDef {
            segmentable: false,
            selectors: vec![
                SelectorDef {
                    id: "cohorting_date".to_owned(),
                    display_name: "Cohort".to_owned(),
                    default: "new_customers".to_owned(),
                    options: vec![
                        SelectorOption {
                            id: "new_customers".to_owned(),
                            display_name: "New Customers".to_owned(),
                        },
                        SelectorOption {
                            id: "initial_conversions".to_owned(),
                            display_name: "Initial Conversions".to_owned(),
                        },
                        SelectorOption {
                            id: "new_paying_customers".to_owned(),
                            display_name: "New Paying Customers".to_owned(),
                        },
                    ],
                },
                SelectorDef {
                    id: "cohort_measure".to_owned(),
                    display_name: "Measure".to_owned(),
                    default: "realized_ltv_per_customer".to_owned(),
                    options: vec![
                        SelectorOption {
                            id: "revenue".to_owned(),
                            display_name: "Revenue".to_owned(),
                        },
                        SelectorOption {
                            id: "revenue_net_of_taxes".to_owned(),
                            display_name: "Revenue (net of taxes)".to_owned(),
                        },
                        SelectorOption {
                            id: "proceeds".to_owned(),
                            display_name: "Proceeds".to_owned(),
                        },
                        SelectorOption {
                            id: "realized_ltv".to_owned(),
                            display_name: "Realized LTV".to_owned(),
                        },
                        SelectorOption {
                            id: "realized_ltv_per_customer".to_owned(),
                            display_name: "Realized LTV / Customer".to_owned(),
                        },
                        SelectorOption {
                            id: "retained_subscriptions".to_owned(),
                            display_name: "Retained Subscriptions".to_owned(),
                        },
                        SelectorOption {
                            id: "subscriptions_set_to_renew".to_owned(),
                            display_name: "Subscriptions Set to Renew".to_owned(),
                        },
                    ],
                },
            ],
            ..def(DefInit {
                name: "cohort_explorer",
                display_name: "Cohort Explorer",
                group: Ltv,
                display_type: Cohort,
                shape: CohortTable,
                dims: money(),
                description: "Customer cohorts measured month by month of each customer's own age: revenue, realized LTV, retained subscriptions.",
                measures: vec![measure(
                    "value",
                    "Value",
                    Unit::Dollar,
                    "The selected measure.",
                    MeasureOpts::default(),
                )],
            })
        },
        ChartDef {
            selectors: vec![customer_lifetime()],
            ..def(DefInit {
                name: "ltv_per_customer",
                display_name: "Realized LTV per Customer",
                group: Ltv,
                display_type: Line,
                shape: CohortSeries,
                dims: money(),
                description: "Revenue of each period's new customers within their lifetime window, minus refunds inside it, per new customer.",
                measures: vec![
                    measure(
                        "ltv_per_customer",
                        "Realized LTV per Customer",
                        Unit::Dollar,
                        "Revenue in the lifetime window ÷ new customers.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "revenue",
                        "Revenue",
                        Unit::Dollar,
                        "Revenue of the cohort within the lifetime window, net of refunds in the window.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "customers",
                        "New Customers",
                        Unit::Count,
                        "Customers whose cohort date is in the period.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            selectors: vec![customer_lifetime()],
            ..def(DefInit {
                name: "ltv_per_paying_customer",
                display_name: "Realized LTV per Paying Customer",
                group: Ltv,
                display_type: Line,
                shape: CohortSeries,
                dims: money(),
                description: "Revenue of each period's new customers within their lifetime window, per customer who paid in the window.",
                measures: vec![
                    measure(
                        "ltv_per_paying_customer",
                        "Realized LTV per Paying Customer",
                        Unit::Dollar,
                        "Revenue in the lifetime window ÷ paying customers.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "revenue",
                        "Revenue",
                        Unit::Dollar,
                        "Revenue of the cohort within the lifetime window, net of refunds in the window.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "paying_customers",
                        "Paying Customers",
                        Unit::Count,
                        "New customers whose first payment fell in the window and was not refunded in it.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            segmentable: false,
            selectors: vec![SelectorDef {
                id: "cohorting_date".to_owned(),
                display_name: "Cohort".to_owned(),
                default: "new_customers".to_owned(),
                options: vec![
                    SelectorOption {
                        id: "new_customers".to_owned(),
                        display_name: "New Customers".to_owned(),
                    },
                    SelectorOption {
                        id: "initial_conversions".to_owned(),
                        display_name: "Initial Conversions".to_owned(),
                    },
                    SelectorOption {
                        id: "new_paying_customers".to_owned(),
                        display_name: "New Paying Customers".to_owned(),
                    },
                ],
            }],
            ..def(DefInit {
                name: "prediction_explorer",
                display_name: "Prediction Explorer",
                group: Ltv,
                display_type: Cohort,
                shape: CohortTable,
                dims: money(),
                description: "Realized LTV per customer by cohort, with the months ahead predicted from how older cohorts grew at the same age.",
                measures: vec![measure(
                    "ltv_per_customer",
                    "LTV / Customer",
                    Unit::Dollar,
                    "Realized, then predicted, cumulative revenue per cohort customer.",
                    MeasureOpts::default(),
                )],
            })
        },
        // Customers
        ChartDef {
            ..def(DefInit {
                name: "customers_new",
                display_name: "New Customers",
                group: Customers,
                display_type: Bar,
                shape: Flow,
                dims: customer(),
                description: "Customers first seen (or first purchasing) in each period. Aliases of one customer count once.",
                measures: vec![flow_m(
                    "new_customers",
                    "New Customers",
                    Unit::Count,
                    "Customers whose cohort date is in the period.",
                    MeasureOpts::default(),
                )],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "customers_active",
                display_name: "Active Customers",
                group: Customers,
                display_type: Bar,
                shape: Flow,
                dims: customer(),
                description: "Customers whose app called FullRevenue on at least one day of each period, counted once per period.",
                measures: vec![measure(
                    "active_customers",
                    "Active Customers",
                    Unit::Count,
                    "Customers with SDK activity in the period.",
                    MeasureOpts::default(),
                )],
            })
        },
        // Conversion
        ChartDef {
            selectors: vec![conversion_timeframe()],
            ..def(DefInit {
                name: "initial_conversion",
                display_name: "Initial Conversion",
                group: Conversion,
                display_type: Line,
                shape: CohortSeries,
                dims: money(),
                description: "Share of each period's new customers who started a trial or bought anything within the conversion timeframe.",
                measures: vec![
                    pct(
                        "initial_conversion_rate",
                        "Initial Conversion",
                        "Initial conversions ÷ new customers.",
                    ),
                    flow_m(
                        "initial_conversions",
                        "Initial Conversions",
                        Unit::Count,
                        "New customers with a trial start or purchase in the timeframe.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "customers",
                        "New Customers",
                        Unit::Count,
                        "Customers whose cohort date is in the period.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "trial_conversion",
                display_name: "Trial Conversion Funnel",
                group: Conversion,
                display_type: StackedBar,
                shape: CohortSeries,
                dims: money(),
                description: "Each period's new customers, the trials they started and where each trial ended up.",
                measures: vec![
                    flow_m(
                        "customers",
                        "New Customers",
                        Unit::Count,
                        "Customers whose cohort date is in the period.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "trials_started",
                        "Trials Started",
                        Unit::Count,
                        "New customers who started a free trial.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "converted",
                        "Converted",
                        Unit::Count,
                        "Trials that converted to paid.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "set_to_convert",
                        "Set to Convert",
                        Unit::Count,
                        "Trials running with auto-renew on.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "set_to_cancel",
                        "Set to Cancel",
                        Unit::Count,
                        "Trials running with auto-renew off.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "billing_issue",
                        "Billing Issue",
                        Unit::Count,
                        "Trials that ended in a billing retry or grace period.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "abandoned",
                        "Abandoned",
                        Unit::Count,
                        "Trials that ended without converting.",
                        MeasureOpts::default(),
                    ),
                    pct(
                        "start_rate",
                        "Trial Start Rate",
                        "Trials started ÷ new customers.",
                    ),
                    pct(
                        "conversion_rate",
                        "Trial Conversion Rate",
                        "Converted ÷ trials started.",
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "trial_conversion_rate",
                display_name: "Trial Conversion Rate",
                group: Conversion,
                display_type: Line,
                shape: CohortSeries,
                dims: subs(),
                description: "Customers who started a trial in each period and the share whose trial converted to paid.",
                measures: vec![
                    pct(
                        "conversion_rate",
                        "Trial Conversion Rate",
                        "Conversions ÷ trial starts.",
                    ),
                    flow_m(
                        "trials",
                        "Trial Starts",
                        Unit::Count,
                        "Customers who started a trial in the period, once each.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "conversions",
                        "Conversions",
                        Unit::Count,
                        "Of those, customers whose trial converted to paid.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "pending",
                        "Still in Trial",
                        Unit::Count,
                        "Of those, customers whose trial is still running.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            selectors: vec![conversion_timeframe()],
            ..def(DefInit {
                name: "conversion_to_paying",
                display_name: "Conversion to Paying",
                group: Conversion,
                display_type: Line,
                shape: CohortSeries,
                dims: money(),
                description: "Share of each period's new customers who paid within the conversion timeframe and were not refunded in it.",
                measures: vec![
                    pct(
                        "conversion_rate",
                        "Conversion to Paying",
                        "Paying customers ÷ new customers.",
                    ),
                    flow_m(
                        "paying_customers",
                        "Paying Customers",
                        Unit::Count,
                        "New customers whose first payment fell in the timeframe and was not refunded in it.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "customers",
                        "New Customers",
                        Unit::Count,
                        "Customers whose cohort date is in the period.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        // Paywalls
        ChartDef {
            ..def(DefInit {
                name: "paywall_encounter",
                display_name: "Paywall Encounter",
                group: Paywalls,
                display_type: Line,
                shape: CohortSeries,
                dims: customer(),
                description: "Share of each period's new customers who saw a paywall on their first day, and by day 1, 3, 7 and 14.",
                measures: vec![
                    pct(
                        "day_0",
                        "Day 0",
                        "Saw a paywall on the day they were first seen.",
                    ),
                    pct("day_1", "Day 1", "Saw a paywall by day 1."),
                    pct("day_3", "Day 3", "By day 3."),
                    pct("day_7", "Day 7", "By day 7."),
                    pct("day_14", "Day 14", "By day 14."),
                    flow_m(
                        "customers",
                        "New Customers",
                        Unit::Count,
                        "Customers whose cohort date is in the period.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "paywall_conversion",
                display_name: "Paywall Conversion",
                group: Paywalls,
                display_type: Line,
                shape: CohortSeries,
                dims: paywall(),
                description: "Customer–paywall pairs by first impression, and the share that converted on calendar days 0 to 3.",
                measures: vec![
                    pct(
                        "initial_conversion_rate",
                        "Initial Conversion Rate",
                        "Initial conversions ÷ paywall viewers.",
                    ),
                    pct(
                        "paid_conversion_rate",
                        "Paid Conversion Rate",
                        "Paid conversions ÷ paywall viewers.",
                    ),
                    pct(
                        "trial_start_rate",
                        "Trial Start Rate",
                        "Trial starts ÷ paywall viewers.",
                    ),
                    pct(
                        "trial_conversion_rate",
                        "Trial Conversion Rate",
                        "Trial conversions ÷ paywall viewers.",
                    ),
                    flow_m(
                        "viewers",
                        "Paywall Viewers",
                        Unit::Count,
                        "Customer–paywall pairs first seen in the period.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "initial_conversions",
                        "Initial Conversions",
                        Unit::Count,
                        "Pairs with a trial start or purchase on days 0–3.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "paid_conversions",
                        "Paid Conversions",
                        Unit::Count,
                        "Pairs whose initial conversion was paid or whose trial converted.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "trial_starts",
                        "Trial Starts",
                        Unit::Count,
                        "Pairs whose initial conversion was a trial.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "trial_conversions",
                        "Trial Conversions",
                        Unit::Count,
                        "Pairs whose trial converted to paid.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            selectors: vec![customer_lifetime()],
            ..def(DefInit {
                name: "paywall_ltv",
                display_name: "Paywall LTV",
                group: Paywalls,
                display_type: Line,
                shape: CohortSeries,
                dims: paywall(),
                description: "Revenue within the lifetime window from customers who converted after seeing a paywall, per paywall viewer.",
                measures: vec![
                    measure(
                        "ltv_per_viewer",
                        "LTV per Viewer",
                        Unit::Dollar,
                        "Revenue ÷ paywall viewers.",
                        MeasureOpts::default(),
                    ),
                    measure(
                        "ltv_per_conversion",
                        "LTV per Conversion",
                        Unit::Dollar,
                        "Revenue ÷ initial conversions.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "revenue",
                        "Revenue",
                        Unit::Dollar,
                        "Revenue of converted pairs from the first impression through the lifetime window.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "viewers",
                        "Paywall Viewers",
                        Unit::Count,
                        "Customer–paywall pairs first seen in the period.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "paywall_abandonment",
                display_name: "Paywall Abandonment",
                group: Paywalls,
                display_type: Line,
                shape: CohortSeries,
                dims: paywall(),
                description: "Share of customer–paywall pairs with no initial conversion on calendar days 0 to 3, split into bounces and purchase cancellations.",
                measures: vec![
                    pct(
                        "abandonment_rate",
                        "Abandonment Rate",
                        "Abandoned ÷ paywall viewers.",
                    ),
                    pct("bounce_rate", "Bounce Rate", "Bounces ÷ paywall viewers."),
                    pct(
                        "cancellation_rate",
                        "Purchase Cancellation Rate",
                        "Purchase cancellations ÷ paywall viewers.",
                    ),
                    flow_m(
                        "viewers",
                        "Paywall Viewers",
                        Unit::Count,
                        "Customer–paywall pairs first seen in the period.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "bounces",
                        "Bounced",
                        Unit::Count,
                        "Pairs that neither bought nor started a purchase on days 0–3.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "cancellations",
                        "Purchase Cancellations",
                        Unit::Count,
                        "Pairs that started a purchase and did not complete one on days 0–3.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        // Trials
        ChartDef {
            ..def(DefInit {
                name: "trials",
                display_name: "Active Trials",
                group: Trials,
                display_type: Line,
                shape: Stock,
                dims: with_period(subs()),
                description: "Free trials with access at the end of each period, whatever their auto-renew state.",
                measures: vec![measure(
                    "trials",
                    "Active Trials",
                    Unit::Count,
                    "Free trials with access at the end of the period.",
                    MeasureOpts::default(),
                )],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "trials_movement",
                display_name: "Active Trials Movement",
                group: Trials,
                display_type: StackedBar,
                shape: Flow,
                dims: with_period(subs()),
                description: "How the number of active trials changed in each period.",
                measures: vec![
                    flow_m(
                        "new_trials",
                        "New Trials",
                        Unit::Count,
                        "Trials that started.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "converted_trials",
                        "Converted Trials",
                        Unit::Count,
                        "Trials that converted to paid (negative).",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "expired_trials",
                        "Expired Trials",
                        Unit::Count,
                        "Trials that ended without converting (negative).",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "movement",
                        "Active Trials Movement",
                        Unit::Count,
                        "New − converted − expired trials.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "trials_new",
                display_name: "New Trials",
                group: Trials,
                display_type: Bar,
                shape: Flow,
                dims: with_period(subs()),
                description: "Free trials started in each period.",
                measures: vec![flow_m(
                    "new_trials",
                    "New Trials",
                    Unit::Count,
                    "Trials that started in the period.",
                    MeasureOpts::default(),
                )],
            })
        },
        ChartDef {
            selectors: vec![days_selectors(
                &[
                    ("1_days", "1 day"),
                    ("2_days", "2 days"),
                    ("5_days", "5 days"),
                    ("7_days", "7 days"),
                    ("unbounded", "Unbounded"),
                ],
                "7_days",
                "cancellation_timeframe",
                "Cancellation timeframe",
            )],
            ..def(DefInit {
                name: "trial_cancellation",
                display_name: "Trial Cancellation Rate",
                group: Trials,
                display_type: Line,
                shape: CohortSeries,
                dims: subs(),
                description: "Customers who started a trial in each period, and the share whose trial ended without converting after they turned auto-renew off.",
                measures: vec![
                    pct(
                        "cancellation_rate",
                        "Trial Cancellation Rate",
                        "Trial cancellations ÷ trial starts.",
                    ),
                    flow_m(
                        "trial_starts",
                        "Trial Starts",
                        Unit::Count,
                        "Customers who started a trial in the period, once each.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "cancellations",
                        "Trial Cancellations",
                        Unit::Count,
                        "Trials that ended without converting whose last in-trial opt-out fell in the timeframe.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "billing_failures",
                        "Trial Billing Failures",
                        Unit::Count,
                        "Trials that ended without converting during a billing issue.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "elapsed",
                        "Trial Elapsed",
                        Unit::Count,
                        "Trials that ended without converting and without an opt-out or billing issue.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        // Churn and refunds
        ChartDef {
            ..def(DefInit {
                name: "churn",
                display_name: "Churn",
                group: Churn,
                display_type: Line,
                shape: Flow,
                dims: with_period(subs()),
                description: "Paid subscriptions that ended in each period as a share of those active when it started.",
                measures: vec![
                    pct(
                        "churn_rate",
                        "Churn Rate",
                        "Churned actives ÷ actives at the start of the period.",
                    ),
                    measure(
                        "actives",
                        "Actives",
                        Unit::Count,
                        "Paid subscriptions active at the start of the period.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "churned_actives",
                        "Churned Actives",
                        Unit::Count,
                        "Paid subscriptions that ended (including product-change replacements), net of billing recoveries.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "refund_rate",
                display_name: "Refund Rate",
                group: Churn,
                display_type: Line,
                shape: CohortSeries,
                dims: with_period(money()),
                description: "Paid transactions of each period and the share that has been refunded since.",
                measures: vec![
                    pct(
                        "refund_rate",
                        "Refund Rate",
                        "Refunded transactions ÷ transactions.",
                    ),
                    flow_m(
                        "transactions",
                        "Transactions",
                        Unit::Count,
                        "Paid purchases, renewals and one-time purchases in the period.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "refunded",
                        "Refunded Transactions",
                        Unit::Count,
                        "Of those, transactions refunded since (reversals excluded).",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "refunds",
                display_name: "Refunds",
                group: Churn,
                display_type: Bar,
                shape: Flow,
                dims: with_period(money()),
                description: "Money refunded and refunded transactions, by refund date, net of reversed refunds.",
                measures: vec![
                    flow_m(
                        "refunded_revenue",
                        "Refunded Revenue",
                        Unit::Dollar,
                        "Money refunded in the period, minus refunds reversed in it.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "refunded_transactions",
                        "Refunded Transactions",
                        Unit::Count,
                        "Transactions refunded in the period, minus reversals.",
                        MeasureOpts::default(),
                    ),
                ],
            })
        },
        ChartDef {
            ..def(DefInit {
                name: "refund_request",
                display_name: "Refund Request Outcomes",
                group: Churn,
                display_type: StackedBar,
                shape: Flow,
                dims: with_attr(vec![Dim::App, Dim::Store, Dim::Country]),
                description: "App Store refund requests received in each period, by outcome.",
                measures: vec![
                    flow_m(
                        "granted",
                        "Refund Granted",
                        Unit::Count,
                        "The store refunded the purchase.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "declined",
                        "Refund Declined",
                        Unit::Count,
                        "The store declined, or no grant arrived within 2 days.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "reversed",
                        "Refund Reversed",
                        Unit::Count,
                        "The store reversed a granted refund.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "no_resolution",
                        "No Resolution",
                        Unit::Count,
                        "Received less than 2 days ago, no outcome yet.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "requests",
                        "Total Requests",
                        Unit::Count,
                        "Refund requests received in the period.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                    flow_m(
                        "amount",
                        "Refund Request Amount",
                        Unit::Dollar,
                        "Price of the purchases the requests were about.",
                        MeasureOpts {
                            chartable: Some(false),
                            ..MeasureOpts::default()
                        },
                    ),
                ],
            })
        },
        ChartDef {
            extension: true,
            ..def(DefInit {
                name: "play_store_cancel_reasons",
                display_name: "Play Store Cancel Reasons",
                group: Churn,
                display_type: StackedBar,
                shape: Flow,
                dims: with_attr(vec![
                    Dim::App,
                    Dim::Product,
                    Dim::ProductDuration,
                    Dim::Country,
                    Dim::Platform,
                ]),
                description: "Google Play subscriptions cancelled in each period, by the answer the customer gave to Google's cancel survey.",
                measures: Vec::new(),
            })
        },
        ChartDef {
            extension: true,
            dynamic_measures: true,
            ..def(DefInit {
                name: "customer_center_survey_responses",
                display_name: "Customer Center Survey Responses",
                group: Churn,
                display_type: StackedBar,
                shape: Flow,
                dims: with_attr(vec![Dim::App, Dim::Country, Dim::Platform, Dim::AppVersion]),
                description: "Answers to the Customer Center's surveys in each period, per option.",
                measures: Vec::new(),
            })
        },
        // Retention (API only)
        ChartDef {
            in_rail: false,
            ..def(DefInit {
                name: "app_store_save_outcomes",
                display_name: "App Store Save Outcomes",
                group: Retention,
                display_type: StackedBar,
                shape: Flow,
                dims: vec![Dim::App, Dim::Product],
                description: "Saves after Apple retention messages, by outcome. FullRevenue does not use Apple's Retention Messaging API yet, so every value is zero.",
                measures: vec![
                    flow_m(
                        "promotional_offer",
                        "Redeemed Promotional Offer",
                        Unit::Count,
                        "Accepted a promotional offer within 24 hours of the message.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "alternate_plan",
                        "Redeemed Alternate Plan",
                        Unit::Count,
                        "Switched plans within 24 hours of the message.",
                        MeasureOpts::default(),
                    ),
                    flow_m(
                        "no_purchase",
                        "No Purchase",
                        Unit::Count,
                        "Did not cancel and did not buy.",
                        MeasureOpts::default(),
                    ),
                ],
            })
        },
    ]
}

fn money_with_period() -> Vec<Dim> {
    with_period(money())
}

fn with_period(mut base: Vec<Dim>) -> Vec<Dim> {
    base.extend(period());
    base
}

fn with_cycle(mut base: Vec<Dim>) -> Vec<Dim> {
    base.extend(cycle());
    base
}

/// Every chart, in declaration order.
pub fn charts() -> &'static [ChartDef] {
    static CHARTS: OnceLock<Vec<ChartDef>> = OnceLock::new();
    CHARTS.get_or_init(build_charts)
}

pub fn chart_def(name: &str) -> Option<&'static ChartDef> {
    charts().iter().find(|c| c.name == name)
}

/// The 41 chart names in RevenueCat's API enum (everything but the two extensions).
pub fn api_chart_names() -> Vec<&'static str> {
    charts()
        .iter()
        .filter(|c| !c.extension)
        .map(|c| c.name.as_str())
        .collect()
}
