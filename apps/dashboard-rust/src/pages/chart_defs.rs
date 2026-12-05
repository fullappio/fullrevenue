//! The chart catalog, generated from `packages/core/src/charts/catalog.ts` (name, display name, group,
//! whether it is listed in the rail, display type, shape, segmentable, description).

pub struct ChartDef {
    pub name: &'static str,
    pub display_name: &'static str,
    pub group: &'static str,
    pub in_rail: bool,
    pub display_type: &'static str,
    pub shape: &'static str,
    pub segmentable: bool,
    pub description: &'static str,
}

pub const GROUPS: &[(&str, &str)] = &[
    ("revenue", "Revenue"),
    ("subscriptions", "Subscriptions"),
    ("ads", "Ads"),
    ("ltv", "LTV"),
    ("customers", "Customers"),
    ("conversion", "Conversion"),
    ("paywalls", "Paywalls"),
    ("trials", "Trials"),
    ("churn", "Churn and refunds"),
    ("retention", "Retention"),
];

pub const CHARTS: &[ChartDef] = &[
    ChartDef { name: "revenue", display_name: "Revenue", group: "revenue", in_rail: true, display_type: "bar", shape: "flow", segmentable: true, description: "Money received in each period from subscriptions, one-time purchases and ads, minus refunds recorded in the period." },
    ChartDef { name: "arr", display_name: "ARR", group: "revenue", in_rail: true, display_type: "line", shape: "stock", segmentable: true, description: "Annual recurring revenue: MRR at the end of each period times 12." },
    ChartDef { name: "mrr", display_name: "MRR", group: "revenue", in_rail: true, display_type: "line", shape: "stock", segmentable: true, description: "Monthly recurring revenue: every active paid subscription's price normalised to one month, at the end of each period." },
    ChartDef { name: "mrr_movement", display_name: "MRR Movement", group: "revenue", in_rail: true, display_type: "stacked_bar", shape: "flow", segmentable: true, description: "How MRR changed in each period: new, resubscribed and expanded MRR added; churned and contracted MRR lost." },
    ChartDef { name: "non-subscription_purchases", display_name: "Non-subscription Purchases", group: "revenue", in_rail: true, display_type: "bar", shape: "flow", segmentable: true, description: "One-time purchases (consumables, non-consumables and lifetime unlocks) made in each period." },
    ChartDef { name: "ad_revenue", display_name: "Ad Revenue", group: "revenue", in_rail: true, display_type: "bar", shape: "flow", segmentable: true, description: "Ad revenue the SDK reported in each period, converted at the date of each ad." },
    ChartDef { name: "actives", display_name: "Active Subscriptions", group: "subscriptions", in_rail: true, display_type: "line", shape: "stock", segmentable: true, description: "Paid subscriptions with access at the end of each period, including cancelled ones that have not expired and ones in a grace period." },
    ChartDef { name: "actives_movement", display_name: "Active Subscriptions Movement", group: "subscriptions", in_rail: true, display_type: "stacked_bar", shape: "flow", segmentable: true, description: "How the number of active subscriptions changed in each period." },
    ChartDef { name: "actives_new", display_name: "Paid Subscriptions", group: "subscriptions", in_rail: true, display_type: "stacked_bar", shape: "flow", segmentable: true, description: "Subscriptions whose first paid period started in each period, by how they started." },
    ChartDef { name: "subscription_retention", display_name: "Subscription Retention", group: "subscriptions", in_rail: true, display_type: "cohort", shape: "cohort_table", segmentable: false, description: "Paid subscriptions cohorted by their first paid date, and how many reached each later paid period." },
    ChartDef { name: "subscription_status", display_name: "Subscription Status", group: "subscriptions", in_rail: true, display_type: "stacked_bar", shape: "stock", segmentable: true, description: "Active subscriptions, trials, MRR or ARR at the end of each period, split by each subscription's current renewal state." },
    ChartDef { name: "ad_rpm", display_name: "eCPM", group: "ads", in_rail: true, display_type: "line", shape: "flow", segmentable: true, description: "Ad revenue per thousand ad impressions." },
    ChartDef { name: "ad_impressions", display_name: "Impressions", group: "ads", in_rail: true, display_type: "bar", shape: "flow", segmentable: true, description: "Ads displayed in each period." },
    ChartDef { name: "ad_fill_rate", display_name: "Fill Rate", group: "ads", in_rail: true, display_type: "line", shape: "flow", segmentable: true, description: "Share of ad requests that were filled with an ad." },
    ChartDef { name: "ad_monetized_customers", display_name: "Ad Monetized Customers", group: "ads", in_rail: true, display_type: "line", shape: "flow", segmentable: true, description: "Customers who saw at least one monetized ad per day, averaged over the days of each period." },
    ChartDef { name: "ad_clicks", display_name: "Clicks", group: "ads", in_rail: true, display_type: "bar", shape: "flow", segmentable: true, description: "Ads opened in each period." },
    ChartDef { name: "ad_ctr", display_name: "CTR", group: "ads", in_rail: true, display_type: "line", shape: "flow", segmentable: true, description: "Ad click-through rate: clicks over impressions." },
    ChartDef { name: "ad_arpdau", display_name: "ARPDAU (Ad Users)", group: "ads", in_rail: true, display_type: "line", shape: "flow", segmentable: true, description: "Average ad revenue per daily ad-monetized customer." },
    ChartDef { name: "cohort_explorer", display_name: "Cohort Explorer", group: "ltv", in_rail: true, display_type: "cohort", shape: "cohort_table", segmentable: false, description: "Customer cohorts measured month by month of each customer's own age: revenue, realized LTV, retained subscriptions." },
    ChartDef { name: "ltv_per_customer", display_name: "Realized LTV per Customer", group: "ltv", in_rail: true, display_type: "line", shape: "cohort_series", segmentable: true, description: "Revenue of each period's new customers within their lifetime window, minus refunds inside it, per new customer." },
    ChartDef { name: "ltv_per_paying_customer", display_name: "Realized LTV per Paying Customer", group: "ltv", in_rail: true, display_type: "line", shape: "cohort_series", segmentable: true, description: "Revenue of each period's new customers within their lifetime window, per customer who paid in the window." },
    ChartDef { name: "prediction_explorer", display_name: "Prediction Explorer", group: "ltv", in_rail: true, display_type: "cohort", shape: "cohort_table", segmentable: false, description: "Realized LTV per customer by cohort, with the months ahead predicted from how older cohorts grew at the same age." },
    ChartDef { name: "customers_new", display_name: "New Customers", group: "customers", in_rail: true, display_type: "bar", shape: "flow", segmentable: true, description: "Customers first seen (or first purchasing) in each period. Aliases of one customer count once." },
    ChartDef { name: "customers_active", display_name: "Active Customers", group: "customers", in_rail: true, display_type: "bar", shape: "flow", segmentable: true, description: "Customers whose app called FullRevenue on at least one day of each period, counted once per period." },
    ChartDef { name: "initial_conversion", display_name: "Initial Conversion", group: "conversion", in_rail: true, display_type: "line", shape: "cohort_series", segmentable: true, description: "Share of each period's new customers who started a trial or bought anything within the conversion timeframe." },
    ChartDef { name: "trial_conversion", display_name: "Trial Conversion Funnel", group: "conversion", in_rail: true, display_type: "stacked_bar", shape: "cohort_series", segmentable: true, description: "Each period's new customers, the trials they started and where each trial ended up." },
    ChartDef { name: "trial_conversion_rate", display_name: "Trial Conversion Rate", group: "conversion", in_rail: true, display_type: "line", shape: "cohort_series", segmentable: true, description: "Customers who started a trial in each period and the share whose trial converted to paid." },
    ChartDef { name: "conversion_to_paying", display_name: "Conversion to Paying", group: "conversion", in_rail: true, display_type: "line", shape: "cohort_series", segmentable: true, description: "Share of each period's new customers who paid within the conversion timeframe and were not refunded in it." },
    ChartDef { name: "paywall_encounter", display_name: "Paywall Encounter", group: "paywalls", in_rail: true, display_type: "line", shape: "cohort_series", segmentable: true, description: "Share of each period's new customers who saw a paywall on their first day, and by day 1, 3, 7 and 14." },
    ChartDef { name: "paywall_conversion", display_name: "Paywall Conversion", group: "paywalls", in_rail: true, display_type: "line", shape: "cohort_series", segmentable: true, description: "Customer–paywall pairs by first impression, and the share that converted on calendar days 0 to 3." },
    ChartDef { name: "paywall_ltv", display_name: "Paywall LTV", group: "paywalls", in_rail: true, display_type: "line", shape: "cohort_series", segmentable: true, description: "Revenue within the lifetime window from customers who converted after seeing a paywall, per paywall viewer." },
    ChartDef { name: "paywall_abandonment", display_name: "Paywall Abandonment", group: "paywalls", in_rail: true, display_type: "line", shape: "cohort_series", segmentable: true, description: "Share of customer–paywall pairs with no initial conversion on calendar days 0 to 3, split into bounces and purchase cancellations." },
    ChartDef { name: "trials", display_name: "Active Trials", group: "trials", in_rail: true, display_type: "line", shape: "stock", segmentable: true, description: "Free trials with access at the end of each period, whatever their auto-renew state." },
    ChartDef { name: "trials_movement", display_name: "Active Trials Movement", group: "trials", in_rail: true, display_type: "stacked_bar", shape: "flow", segmentable: true, description: "How the number of active trials changed in each period." },
    ChartDef { name: "trials_new", display_name: "New Trials", group: "trials", in_rail: true, display_type: "bar", shape: "flow", segmentable: true, description: "Free trials started in each period." },
    ChartDef { name: "trial_cancellation", display_name: "Trial Cancellation Rate", group: "trials", in_rail: true, display_type: "line", shape: "cohort_series", segmentable: true, description: "Customers who started a trial in each period, and the share whose trial ended without converting after they turned auto-renew off." },
    ChartDef { name: "churn", display_name: "Churn", group: "churn", in_rail: true, display_type: "line", shape: "flow", segmentable: true, description: "Paid subscriptions that ended in each period as a share of those active when it started." },
    ChartDef { name: "refund_rate", display_name: "Refund Rate", group: "churn", in_rail: true, display_type: "line", shape: "cohort_series", segmentable: true, description: "Paid transactions of each period and the share that has been refunded since." },
    ChartDef { name: "refunds", display_name: "Refunds", group: "churn", in_rail: true, display_type: "bar", shape: "flow", segmentable: true, description: "Money refunded and refunded transactions, by refund date, net of reversed refunds." },
    ChartDef { name: "refund_request", display_name: "Refund Request Outcomes", group: "churn", in_rail: true, display_type: "stacked_bar", shape: "flow", segmentable: true, description: "App Store refund requests received in each period, by outcome." },
    ChartDef { name: "play_store_cancel_reasons", display_name: "Play Store Cancel Reasons", group: "churn", in_rail: true, display_type: "stacked_bar", shape: "flow", segmentable: true, description: "Google Play subscriptions cancelled in each period, by the answer the customer gave to Google's cancel survey." },
    ChartDef { name: "customer_center_survey_responses", display_name: "Customer Center Survey Responses", group: "churn", in_rail: true, display_type: "stacked_bar", shape: "flow", segmentable: true, description: "Answers to the Customer Center's surveys in each period, per option." },
    ChartDef { name: "app_store_save_outcomes", display_name: "App Store Save Outcomes", group: "retention", in_rail: false, display_type: "stacked_bar", shape: "flow", segmentable: true, description: "Saves after Apple retention messages, by outcome. FullRevenue does not use Apple's Retention Messaging API yet, so every value is zero." },
];

pub fn chart_def(name: &str) -> Option<&'static ChartDef> {
    CHARTS.iter().find(|chart| chart.name == name)
}

/// The chart types the type menu offers (`CHART_TYPES` in `core/src/charts/view.ts`).
pub const CHART_TYPES: &[(&str, &str)] = &[
    ("line", "Line"),
    ("stacked_area", "Stacked area"),
    ("column", "Column"),
    ("stacked_column", "Stacked column"),
    ("percent_column", "100% stacked column"),
];

pub fn chart_type_label(kind: &str) -> &'static str {
    CHART_TYPES
        .iter()
        .find(|(value, _)| *value == kind)
        .map(|(_, label)| *label)
        .unwrap_or("Line")
}

pub fn is_stacked_type(kind: &str) -> bool {
    matches!(kind, "stacked_area" | "stacked_column" | "percent_column")
}

/// The type a chart opens with: line charts as lines; bar charts as columns, stacked when segmented.
pub fn default_chart_type(display_type: &str, segmented: bool) -> &'static str {
    if display_type == "line" {
        return "line";
    }
    if display_type == "stacked_bar" || segmented {
        "stacked_column"
    } else {
        "column"
    }
}

/// The type to draw: the requested one when it can be drawn, else its unstacked twin.
pub fn chart_type_for(
    display_type: &str,
    requested: Option<&str>,
    series_count: usize,
    segmented: bool,
) -> &'static str {
    let want: &'static str = match requested.and_then(|requested| {
        CHART_TYPES
            .iter()
            .find(|(value, _)| *value == requested)
            .map(|(value, _)| *value)
    }) {
        Some(requested) => requested,
        None => default_chart_type(display_type, segmented),
    };
    if series_count > 1 || !is_stacked_type(want) {
        return want;
    }
    if want == "stacked_area" {
        "line"
    } else {
        "column"
    }
}

/// "P1M" style ISO periods as the chart's date range: the ISO day of `ms`.
pub fn iso_day(ms: f64) -> String {
    let text: String = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms))
        .to_iso_string()
        .into();
    text.chars().take(10).collect()
}

/// Midnight UTC of a "YYYY-MM-DD" day, in milliseconds.
pub fn parse_day(day: &str) -> f64 {
    js_sys::Date::new(&wasm_bindgen::JsValue::from_str(&format!(
        "{day}T00:00:00Z"
    )))
    .get_time()
}

/// Today's UTC midnight, as the page's default range end.
pub fn today_utc() -> f64 {
    const DAY: f64 = 86_400_000.0;
    (js_sys::Date::now() / DAY).floor() * DAY
}

/// `periodLabels`: the x-axis label and the long tooltip label of a period.
pub fn period_labels(start_ms: f64, resolution: &str) -> (String, String) {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    const LONG_MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(start_ms));
    let month = MONTHS
        .get(date.get_utc_month() as usize)
        .copied()
        .unwrap_or("");
    let long_month = LONG_MONTHS
        .get(date.get_utc_month() as usize)
        .copied()
        .unwrap_or("");
    let day = date.get_utc_date();
    let year = date.get_utc_full_year();
    let short_year = format!("{:02}", year % 100);
    match resolution {
        "day" => (format!("{month} {day}"), format!("{month} {day}, {year}")),
        "week" => (
            format!("{month} {day}"),
            format!("Week of {month} {day}, {year}"),
        ),
        "month" => (
            format!("{month} '{short_year}"),
            format!("{long_month} {year}"),
        ),
        "quarter" => {
            let quarter = date.get_utc_month() / 3 + 1;
            (
                format!("Q{quarter} '{short_year}"),
                format!("Q{quarter} {year}"),
            )
        }
        _ => (year.to_string(), year.to_string()),
    }
}

/// `niceTicks`: round axis ticks (1, 2, 2.5, 5, 10 times a power of ten), whole numbers for counts.
pub fn nice_ticks(min: f64, max: f64, count: usize, integer: bool) -> Vec<f64> {
    let (mut min, mut max) = (min, max);
    if min == max {
        max = if min == 0.0 {
            1.0
        } else if min > 0.0 {
            min * 1.2
        } else {
            0.0
        };
        if min > 0.0 {
            min = 0.0;
        }
    }
    let span = max - min;
    let raw = span / count as f64;
    let magnitude = 10_f64.powf(raw.log10().floor());
    let mut step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .iter()
        .map(|multiplier| multiplier * magnitude)
        .find(|candidate| *candidate >= raw)
        .unwrap_or(raw);
    if integer {
        step = step.max(1.0).ceil();
    }
    let lo = (min / step).floor() * step;
    let hi = (max / step).ceil() * step;
    let mut ticks = Vec::new();
    let mut value = lo;
    while value <= hi + step / 2.0 {
        ticks.push((value / step).round() * step);
        value += step;
    }
    ticks
}
