//! The chart share snapshot and its renderers, ported from
//! `apps/server/src/services/charts/share.ts`: the snapshot a share link holds (built from the chart
//! and options answers), the SVG plot and cohort table, the 1200x630 card, the public HTML page and
//! the page for a revoked link.
//!
//! Rendering is string building only; the PNG link preview lives in `fr-api` (it needs a raster and
//! deflate). Every number is formatted the way the TypeScript formats it with `Intl.NumberFormat`
//! en-US, and every label comes from the snapshot, so a link never changes after it is made.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use chrono::Datelike;

use crate::catalog::{ChartDef, MeasureDef, Shape, Unit};
use crate::view::{ChartType, ChartView, chart_type_for, measure_groups, stack_period};

/// `ChartSnapshot`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartSnapshot {
    pub v: u8,
    pub chart: String,
    pub title: String,
    pub description: String,
    pub project: String,
    #[serde(rename = "type")]
    pub type_: SnapshotType,
    pub resolution: String,
    pub start_date: String,
    pub end_date: String,
    pub currency: String,
    pub environment: String,
    pub computed_at: i64,
    pub context: Vec<String>,
    pub measure: MeasureSnap,
    pub periods: Vec<PeriodSnap>,
    pub series: Vec<SeriesSnap>,
    pub stats: Vec<StatSnap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cohort: Option<CohortSnap>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotType {
    Line,
    StackedArea,
    Column,
    StackedColumn,
    PercentColumn,
    Cohort,
}

impl SnapshotType {
    pub const fn as_str(self) -> &'static str {
        match self {
            SnapshotType::Line => "line",
            SnapshotType::StackedArea => "stacked_area",
            SnapshotType::Column => "column",
            SnapshotType::StackedColumn => "stacked_column",
            SnapshotType::PercentColumn => "percent_column",
            SnapshotType::Cohort => "cohort",
        }
    }

    fn of(chart_type: ChartType) -> Self {
        match chart_type {
            ChartType::Line => SnapshotType::Line,
            ChartType::StackedArea => SnapshotType::StackedArea,
            ChartType::Column => SnapshotType::Column,
            ChartType::StackedColumn => SnapshotType::StackedColumn,
            ChartType::PercentColumn => SnapshotType::PercentColumn,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeasureSnap {
    pub name: String,
    pub unit: Unit,
    pub precision: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeriodSnap {
    /// Start in milliseconds (the API answers seconds).
    pub start: i64,
    pub label: String,
    pub long: String,
    pub incomplete: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesSnap {
    pub label: String,
    pub values: Vec<Option<f64>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub other: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatSnap {
    pub label: String,
    pub kind: String,
    pub value: Option<f64>,
    pub unit: Unit,
    pub precision: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CohortColumn {
    pub name: String,
    pub unit: Unit,
    pub precision: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CohortRow {
    pub label: String,
    pub cells: Vec<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CohortSnap {
    pub columns: Vec<CohortColumn>,
    pub rows: Vec<CohortRow>,
}

// ---- The chart API's answers, as far as a snapshot reads them --------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct BodyMeasure {
    display_name: String,
    unit: Unit,
    decimal_precision: i32,
    #[serde(default)]
    chartable: bool,
    #[serde(default)]
    tabulable: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BodyValue {
    cohort: i64,
    #[serde(default)]
    measure: Option<usize>,
    #[serde(default)]
    segment: Option<usize>,
    #[serde(default)]
    period: Option<usize>,
    #[serde(default)]
    value: Option<f64>,
    #[serde(default)]
    incomplete: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SeriesMeta {
    pub display_name: String,
    #[serde(default)]
    pub unit: Option<Unit>,
    #[serde(default)]
    pub decimal_precision: Option<i32>,
    #[serde(default)]
    pub is_total: bool,
    #[serde(default)]
    pub is_other: bool,
}

/// The chart API's answer (RevenueCat's ChartData), as far as a snapshot reads it.
#[derive(Debug, Clone, Deserialize)]
pub struct ChartBody {
    pub display_name: String,
    pub resolution: String,
    pub yaxis_currency: String,
    pub start_date: i64,
    pub end_date: i64,
    pub measures: Vec<BodyMeasure>,
    pub values: Vec<BodyValue>,
    #[serde(default)]
    pub segments: Option<Vec<SeriesMeta>>,
    #[serde(default)]
    pub periods: Option<Vec<SeriesMeta>>,
    #[serde(default)]
    pub summary: Value,
    #[serde(default)]
    pub user_selectors: Option<serde_json::Map<String, Value>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OptionItem {
    id: String,
    display_name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FilterOption {
    id: String,
    display_name: String,
    options: Vec<OptionItem>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SelectorGroup {
    display_name: String,
    options: Vec<OptionItem>,
}

/// The options answer (`GET …/charts/{chart}/options`).
#[derive(Debug, Clone, Deserialize)]
pub struct ChartOptionsBody {
    #[serde(default)]
    pub segments: Vec<OptionItem>,
    #[serde(default)]
    pub filters: Vec<FilterOption>,
    #[serde(default)]
    pub user_selectors: Option<serde_json::Map<String, Value>>,
}

fn iso(ms: i64) -> String {
    crate::time::iso_day(ms)
}

/// `periodLabel`: the axis label and the long label of a period start.
pub fn period_label(start_ms: i64, resolution: &str) -> (String, String) {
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
    let date = chrono::DateTime::from_timestamp_millis(start_ms)
        .unwrap_or_default()
        .naive_utc()
        .date();
    let month = date.month0() as usize;
    let m = MONTHS[month];
    let day = date.day();
    let year = date.year();
    let short_year = format!("{:02}", year % 100);
    let long_day = format!("{m} {day}, {year}");
    match resolution {
        "day" => (format!("{m} {day}"), long_day),
        "week" => (format!("{m} {day}"), format!("Week of {long_day}")),
        "month" => (
            format!("{m} '{short_year}"),
            format!("{} {year}", LONG_MONTHS[month]),
        ),
        "quarter" => {
            let quarter = month / 3 + 1;
            (
                format!("Q{quarter} '{short_year}"),
                format!("Q{quarter} {year}"),
            )
        }
        _ => (year.to_string(), year.to_string()),
    }
}

/// `buildSnapshot`: the picture a link holds, from the chart and options answers and the view.
pub fn build_snapshot(
    def: &ChartDef,
    body: &ChartBody,
    options: &ChartOptionsBody,
    view: &ChartView,
    project: &str,
    now: i64,
) -> ChartSnapshot {
    let mut context: Vec<String> = Vec::new();
    let mut filters: Vec<(String, Vec<String>)> = Vec::new();
    if let Some(raw) = &view.filters
        && let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw)
    {
        for item in items {
            let Some(name) = item.get("name").and_then(Value::as_str) else {
                continue;
            };
            let values = item
                .get("values")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .map(|value| match value {
                            Value::String(text) => text.clone(),
                            other => other.to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            filters.push((name.to_owned(), values));
        }
    }
    for (name, values) in &filters {
        let option = options.filters.iter().find(|filter| &filter.id == name);
        let shown = values
            .iter()
            .map(|value| {
                option
                    .and_then(|option| option.options.iter().find(|item| &item.id == value))
                    .map(|item| item.display_name.clone())
                    .unwrap_or_else(|| {
                        if value.is_empty() {
                            "Unknown".to_owned()
                        } else {
                            value.clone()
                        }
                    })
            })
            .collect::<Vec<_>>()
            .join(", ");
        context.push(format!(
            "{}: {shown}",
            option
                .map(|option| option.display_name.as_str())
                .unwrap_or(name)
        ));
    }
    if let Some(segment) = &view.segment {
        let name = options
            .segments
            .iter()
            .find(|item| &item.id == segment)
            .map(|item| item.display_name.as_str())
            .unwrap_or(segment);
        context.push(format!("By {}", name.to_lowercase()));
    }
    if let Some(selectors) = &body.user_selectors {
        for (key, raw) in selectors {
            let Some(value) = raw.as_str() else {
                continue;
            };
            let Some(selector) = def.selectors.iter().find(|selector| &selector.id == key) else {
                continue;
            };
            if value == selector.default {
                continue;
            }
            let group = options
                .user_selectors
                .as_ref()
                .and_then(|groups| groups.get(key))
                .and_then(|value| serde_json::from_value::<SelectorGroup>(value.clone()).ok());
            if let Some(group) = group {
                let display = group
                    .options
                    .iter()
                    .find(|item| item.id == value)
                    .map(|item| item.display_name.clone())
                    .unwrap_or_else(|| value.to_owned());
                context.push(format!("{}: {display}", group.display_name));
            }
        }
    }

    let mut lookup: std::collections::HashMap<String, Option<f64>> =
        std::collections::HashMap::new();
    for value in &body.values {
        lookup.insert(
            format!(
                "{}|{}|{}|{}",
                value.cohort,
                value.segment.map(|s| s.to_string()).unwrap_or_default(),
                value.measure.map(|m| m.to_string()).unwrap_or_default(),
                value.period.map(|p| p.to_string()).unwrap_or_default()
            ),
            value.value,
        );
    }
    let at =
        |cohort: i64, segment: Option<usize>, measure: Option<usize>, period: Option<usize>| {
            lookup
                .get(&format!(
                    "{}|{}|{}|{}",
                    cohort,
                    segment.map(|s| s.to_string()).unwrap_or_default(),
                    measure.map(|m| m.to_string()).unwrap_or_default(),
                    period.map(|p| p.to_string()).unwrap_or_default()
                ))
                .copied()
                .flatten()
        };

    let base = (
        def.name.clone(),
        body.display_name.clone(),
        def.description.clone(),
        project.to_owned(),
        body.resolution.clone(),
        iso(body.start_date),
        iso(body.end_date),
        body.yaxis_currency.clone(),
        match view.env.unwrap_or_default() {
            crate::view::Environment::Sandbox => "sandbox".to_owned(),
            crate::view::Environment::Production => "production".to_owned(),
        },
        now,
        context,
    );

    if let Some(periods) = &body.periods {
        let mut cohorts: Vec<i64> = body.values.iter().map(|value| value.cohort).collect();
        cohorts.sort_unstable();
        cohorts.dedup();
        let columns: Vec<CohortColumn> = periods
            .iter()
            .map(|period| CohortColumn {
                name: period.display_name.clone(),
                unit: period.unit.unwrap_or(Unit::Count),
                precision: period.decimal_precision.unwrap_or(0),
            })
            .collect();
        let rows: Vec<CohortRow> = cohorts
            .iter()
            .map(|cohort| CohortRow {
                label: period_label(cohort * 1000, &body.resolution).1,
                cells: (0..periods.len())
                    .map(|index| at(*cohort, None, None, Some(index)))
                    .collect(),
            })
            .collect();
        let measure = body.measures.first();
        return ChartSnapshot {
            v: 1,
            chart: base.0,
            title: base.1,
            description: base.2,
            project: base.3,
            type_: SnapshotType::Cohort,
            resolution: base.4,
            start_date: base.5,
            end_date: base.6,
            currency: base.7,
            environment: base.8,
            computed_at: base.9,
            context: base.10,
            measure: MeasureSnap {
                name: measure
                    .map(|measure| measure.display_name.clone())
                    .unwrap_or_else(|| body.display_name.clone()),
                unit: measure.map(|measure| measure.unit).unwrap_or(Unit::Count),
                precision: measure
                    .map(|measure| measure.decimal_precision)
                    .unwrap_or(0),
            },
            periods: Vec::new(),
            series: Vec::new(),
            stats: Vec::new(),
            cohort: Some(CohortSnap { columns, rows }),
        };
    }

    let mut starts: Vec<i64> = body.values.iter().map(|value| value.cohort).collect();
    starts.sort_unstable();
    starts.dedup();
    let incomplete: std::collections::HashSet<i64> = body
        .values
        .iter()
        .filter(|value| value.incomplete)
        .map(|value| value.cohort)
        .collect();
    let periods: Vec<PeriodSnap> = starts
        .iter()
        .map(|start| {
            let (label, long) = period_label(start * 1000, &body.resolution);
            PeriodSnap {
                start: start * 1000,
                label,
                long,
                incomplete: incomplete.contains(start),
            }
        })
        .collect();
    let segmented = body.segments.is_some();
    let measure_defs: Vec<MeasureDef> = body
        .measures
        .iter()
        .map(|measure| MeasureDef {
            id: measure.display_name.clone(),
            display_name: measure.display_name.clone(),
            description: String::new(),
            unit: measure.unit,
            decimal_precision: measure.decimal_precision,
            chartable: measure.chartable,
            tabulable: measure.tabulable,
            flow: false,
        })
        .collect();
    let groups = measure_groups(&measure_defs, segmented);
    let group_index = view
        .m
        .as_deref()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|index| *index < groups.len())
        .unwrap_or(0);
    let empty = Vec::new();
    let group = groups.get(group_index).unwrap_or(&empty);
    let selected = group.first().copied().unwrap_or(0);
    let values = |segment: Option<usize>, measure: usize| -> Vec<Option<f64>> {
        starts
            .iter()
            .map(|start| at(*start, segment, Some(measure), None))
            .collect()
    };
    let series: Vec<SeriesSnap> = if let Some(segments) = &body.segments {
        segments
            .iter()
            .enumerate()
            .filter(|(_, segment)| !segment.is_total)
            .map(|(index, segment)| SeriesSnap {
                label: segment.display_name.clone(),
                values: values(Some(index), selected),
                other: segment.is_other,
            })
            .collect()
    } else {
        group
            .iter()
            .map(|index| SeriesSnap {
                label: body.measures[*index].display_name.clone(),
                values: values(None, *index),
                other: false,
            })
            .collect()
    };
    let selected_measure = body.measures.get(selected);
    let latest_segment = if segmented {
        body.segments
            .as_ref()
            .and_then(|segments| segments.iter().position(|segment| segment.is_total))
    } else {
        None
    };
    let summary_total = body.summary.get("total");
    let summary_average = body.summary.get("average");
    let stats: Vec<StatSnap> = body
        .measures
        .iter()
        .enumerate()
        .filter(|(_, measure)| measure.tabulable)
        .take(4)
        .map(|(index, measure)| {
            let kind = if def.shape == Shape::Stock {
                "latest"
            } else if summary_total
                .and_then(|total| total.get(&measure.display_name))
                .is_some()
                && measure.unit != Unit::Percent
            {
                "total"
            } else {
                "average"
            };
            let value = if kind == "latest" {
                values(latest_segment, index)
                    .into_iter()
                    .rev()
                    .flatten()
                    .next()
            } else {
                let summary = if kind == "total" {
                    summary_total
                } else {
                    summary_average
                };
                summary
                    .and_then(|summary| summary.get(&measure.display_name))
                    .and_then(Value::as_f64)
            };
            StatSnap {
                label: measure.display_name.clone(),
                kind: kind.to_owned(),
                value,
                unit: measure.unit,
                precision: measure.decimal_precision,
            }
        })
        .collect();
    let type_ = SnapshotType::of(chart_type_for(
        def,
        view.type_.as_deref(),
        series.len(),
        segmented,
    ));
    ChartSnapshot {
        v: 1,
        chart: base.0,
        title: base.1,
        description: base.2,
        project: base.3,
        type_,
        resolution: base.4,
        start_date: base.5,
        end_date: base.6,
        currency: base.7,
        environment: base.8,
        computed_at: base.9,
        context: base.10,
        measure: MeasureSnap {
            name: selected_measure
                .map(|measure| measure.display_name.clone())
                .unwrap_or_else(|| body.display_name.clone()),
            unit: selected_measure
                .map(|measure| measure.unit)
                .unwrap_or(Unit::Count),
            precision: selected_measure
                .map(|measure| measure.decimal_precision)
                .unwrap_or(0),
        },
        periods,
        series,
        stats,
        cohort: None,
    }
}

// ---- Formatting ------------------------------------------------------------------------------

fn currency_symbol(currency: &str) -> String {
    match currency {
        "USD" => "$".to_owned(),
        "EUR" => "€".to_owned(),
        "GBP" => "£".to_owned(),
        "AUD" => "A$".to_owned(),
        "CAD" => "CA$".to_owned(),
        "JPY" => "¥".to_owned(),
        "BRL" => "R$".to_owned(),
        "KRW" => "₩".to_owned(),
        "CNY" => "CN¥".to_owned(),
        "MXN" => "MX$".to_owned(),
        "NZD" => "NZ$".to_owned(),
        "SEK" | "PLN" | "CHF" => format!("{currency} "),
        other => format!("{other} "),
    }
}

/// Grouped, fixed-decimal number: `1,234.50`. Rounds like `Intl.NumberFormat` (half away from zero).
fn group_number(value: f64, min_digits: usize, max_digits: usize) -> String {
    if !value.is_finite() {
        return "—".to_owned();
    }
    let factor = 10_f64.powi(max_digits as i32);
    let rounded = (value * factor).round() / factor;
    let negative = rounded < 0.0;
    let abs = rounded.abs();
    let text = if max_digits == 0 {
        format!("{abs:.0}")
    } else {
        format!("{abs:.max_digits$}")
    };
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole.to_owned(), Some(fraction.to_owned())),
        None => (text, None),
    };
    let mut grouped = String::new();
    for (index, ch) in whole.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let mut out = grouped.chars().rev().collect::<String>();
    if let Some(mut fraction) = fraction {
        while fraction.len() > min_digits.min(max_digits) && fraction.ends_with('0') {
            fraction.pop();
        }
        out.push('.');
        out.push_str(&fraction);
    }
    if negative {
        out.insert(0, '-');
    }
    out
}

/// `formatValue`: dollars with their currency, percentages with one decimal, counts as integers.
pub fn format_value(value: Option<f64>, unit: Unit, currency: &str, precision: i32) -> String {
    let Some(value) = value else {
        return "—".to_owned();
    };
    if !value.is_finite() {
        return "—".to_owned();
    }
    match unit {
        Unit::Dollar => {
            let min = precision.clamp(0, 2) as usize;
            let max = precision.max(2) as usize;
            format!(
                "{}{}",
                currency_symbol(currency),
                group_number(value, min, max)
            )
        }
        Unit::Percent => format!("{}%", group_number(value, 1, 1)),
        Unit::Count => {
            if value.fract() == 0.0 {
                group_number(value, 0, 0)
            } else {
                group_number(value, 0, 2)
            }
        }
    }
}

/// `Number(+v.toFixed(d))` rendered the way JavaScript renders it.
fn js_fixed(value: f64, digits: i32) -> String {
    let rounded = (value * 10_f64.powi(digits)).round() / 10_f64.powi(digits);
    if !rounded.is_finite() {
        return "NaN".to_owned();
    }
    let digits = digits.max(0) as usize;
    let text = format!("{rounded:.digits$}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

/// `formatTick`: `1.2M`, `12.3K`, `4.2`.
pub fn format_tick(value: f64, unit: Unit, currency: &str) -> String {
    let short = if value.abs() >= 1e6 {
        format!("{}M", js_fixed(value / 1e6, 1))
    } else if value.abs() >= 1e3 {
        format!("{}K", js_fixed(value / 1e3, 1))
    } else {
        js_fixed(value, 2)
    };
    match unit {
        Unit::Dollar => {
            if currency == "USD" {
                format!("${short}")
            } else {
                format!("{currency} {short}")
            }
        }
        Unit::Percent => format!("{short}%"),
        Unit::Count => short,
    }
}

fn nice_ticks(min: f64, max: f64, count: usize, integer: bool) -> Vec<f64> {
    let mut min = min;
    let mut max = max;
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
    let raw = (max - min) / count as f64;
    let magnitude = 10_f64.powf(raw.log10().floor());
    let mut step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .iter()
        .map(|x| x * magnitude)
        .find(|step| *step >= raw)
        .unwrap_or(raw);
    if integer {
        step = step.ceil().max(1.0);
    }
    let lo = (min / step).floor() * step;
    let hi = (max / step).ceil() * step;
    let mut out = Vec::new();
    let mut value = lo;
    while value <= hi + step / 2.0 {
        out.push((value / step).round() * step);
        value += step;
    }
    out
}

// ---- Layout ----------------------------------------------------------------------------------

pub struct Box4 {
    pub l: f64,
    pub t: f64,
    pub w: f64,
    pub h: f64,
}

impl Box4 {
    pub fn new(l: f64, t: f64, w: f64, h: f64) -> Self {
        Self { l, t, w, h }
    }
}

/// Where every mark goes, shared by the SVG and PNG renderers.
/// `[from, to]` per series, per period.
pub type Stacks = Vec<Vec<Option<(f64, f64)>>>;

pub struct Layout {
    left: f64,
    band: f64,
    top: f64,
    height: f64,
    low: f64,
    high: f64,
    pub ticks: Vec<f64>,
    pub zero: f64,
    /// `[from, to]` per series per period for stacked types; `None` otherwise.
    pub stacks: Option<Stacks>,
    pub unit: Unit,
}

impl Layout {
    pub fn x(&self, index: usize) -> f64 {
        self.left + self.band * index as f64 + self.band / 2.0
    }

    pub fn band(&self) -> f64 {
        self.band
    }

    pub fn y(&self, value: f64) -> f64 {
        self.top + self.height
            - ((value - self.low)
                / if (self.high - self.low) == 0.0 {
                    1.0
                } else {
                    self.high - self.low
                })
                * self.height
    }
}

/// `layout(s, box)`.
pub fn layout(snapshot: &ChartSnapshot, area: &Box4) -> Layout {
    let count = snapshot.periods.len();
    let stacked = matches!(
        snapshot.type_,
        SnapshotType::StackedArea | SnapshotType::StackedColumn | SnapshotType::PercentColumn
    );
    let percent = snapshot.type_ == SnapshotType::PercentColumn;
    let stacks: Option<Stacks> = if stacked {
        Some(
            (0..count)
                .map(|index| {
                    stack_period(
                        &snapshot
                            .series
                            .iter()
                            .map(|series| series.values[index])
                            .collect::<Vec<_>>(),
                        percent,
                    )
                })
                .collect(),
        )
    } else {
        None
    };
    let mut low = 0.0_f64;
    let mut high = 0.0_f64;
    for index in 0..count {
        if let Some(stacks) = &stacks {
            for (from, to) in stacks[index].iter().flatten() {
                low = low.min(*from).min(*to);
                high = high.max(*from).max(*to);
            }
        } else {
            for series in &snapshot.series {
                if let Some(value) = series.values[index] {
                    low = low.min(value);
                    high = high.max(value);
                }
            }
        }
    }
    let unit = if percent {
        Unit::Percent
    } else {
        snapshot.measure.unit
    };
    let integer = unit == Unit::Count
        && snapshot.series.iter().all(|series| {
            series
                .values
                .iter()
                .all(|value| value.is_none_or(|value| value.fract() == 0.0))
        });
    let ticks = nice_ticks(low, high, 4, integer);
    let a = ticks.first().copied().unwrap_or(0.0);
    let b = ticks.last().copied().unwrap_or(0.0);
    let band = area.w / (count.max(1) as f64);
    let top = area.t;
    let height = area.h;
    let low = a;
    let high = b;
    let zero = top + height - ((0.0 - a) / if (b - a) == 0.0 { 1.0 } else { b - a }) * height;
    Layout {
        left: area.l,
        band,
        top,
        height,
        low,
        high,
        ticks,
        zero,
        stacks,
        unit,
    }
}

// ---- SVG -------------------------------------------------------------------------------------

fn esc(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&#38;"),
            '<' => out.push_str("&#60;"),
            '>' => out.push_str("&#62;"),
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

struct Palette {
    fg: &'static str,
    fg3: &'static str,
    border: &'static str,
    border2: &'static str,
    panel: &'static str,
    fg2: &'static str,
    accent: &'static str,
    series: [&'static str; 5],
    css: bool,
}

const LIGHT: Palette = Palette {
    fg: "#0A0A0A",
    fg3: "#737373",
    border: "#E5E5E5",
    border2: "#F0F0F0",
    panel: "#FFFFFF",
    fg2: "#525252",
    accent: "#F7B500",
    series: ["#2A78D6", "#EB6834", "#1BAF7A", "#4A3AA7", "#E87BA4"],
    css: false,
};

const CSS: Palette = Palette {
    fg: "var(--fg)",
    fg3: "var(--fg-3)",
    border: "var(--border)",
    border2: "var(--border-2)",
    panel: "var(--panel)",
    fg2: "var(--fg-2)",
    accent: "var(--accent)",
    series: ["", "", "", "", ""],
    css: true,
};

impl Palette {
    fn series(&self, index: usize, other: bool) -> String {
        if other {
            return self.fg3.to_owned();
        }
        if self.css {
            format!("var(--series-{})", (index % 5) + 1)
        } else {
            self.series[index % 5].to_owned()
        }
    }
}

/// The plot as SVG markup: grid, mono axis labels, then lines, areas or columns.
pub fn plot_svg(snapshot: &ChartSnapshot, w: f64, h: f64, css: bool) -> String {
    let p = if css { &CSS } else { &LIGHT };
    let (l, r, t, b) = (72.0, 16.0, 14.0, 30.0);
    let area = Box4::new(l, t, w - l - r, h - t - b);
    let g = layout(snapshot, &area);
    let n = snapshot.periods.len();
    let single = snapshot.series.len() == 1;
    let color = |index: usize| -> String {
        if single {
            p.fg.to_owned()
        } else {
            p.series(index, snapshot.series[index].other)
        }
    };
    let mut out = String::new();
    let mono = format!(
        "font-family=\"Geist Mono, ui-monospace, SFMono-Regular, Menlo, monospace\" font-size=\"11\" fill=\"{}\"",
        p.fg3
    );
    for tick in &g.ticks {
        let y = g.y(*tick);
        out.push_str(&format!(
            "<line x1=\"{l}\" x2=\"{}\" y1=\"{y:.1}\" y2=\"{y:.1}\" stroke=\"{}\" stroke-width=\"1\"/><text x=\"{}\" y=\"{y:.1}\" dy=\"0.32em\" text-anchor=\"end\" {mono}>{}</text>",
            w - r,
            if *tick == 0.0 { p.border } else { p.border2 },
            l - 10.0,
            esc(&format_tick(*tick, g.unit, &snapshot.currency))
        ));
    }
    let every = (n as f64 / (area.w / 92.0).floor().max(2.0))
        .ceil()
        .max(1.0) as usize;
    for (index, period) in snapshot.periods.iter().enumerate() {
        if index == n - 1 || (index % every == 0 && (n - 1 - index) as f64 >= every as f64 / 2.0) {
            out.push_str(&format!(
                "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" {mono}>{}</text>",
                g.x(index),
                h - 10.0,
                esc(&period.label)
            ));
        }
    }
    match snapshot.type_ {
        SnapshotType::Line => {
            for (si, series) in snapshot.series.iter().enumerate() {
                let mut solid = String::new();
                let mut dashed = String::new();
                let mut previous: Option<(f64, f64)> = None;
                for (index, value) in series.values.iter().enumerate() {
                    let Some(value) = value else {
                        previous = None;
                        continue;
                    };
                    let point = (g.x(index), g.y(*value));
                    if let Some(previous) = previous {
                        let segment = format!(
                            "M{:.1} {:.1}L{:.1} {:.1}",
                            previous.0, previous.1, point.0, point.1
                        );
                        if snapshot.periods[index].incomplete {
                            dashed.push_str(&segment);
                        } else {
                            solid.push_str(&segment);
                        }
                    }
                    previous = Some(point);
                }
                if !solid.is_empty() {
                    out.push_str(&format!(
                        "<path d=\"{solid}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" stroke-linejoin=\"round\" stroke-linecap=\"round\"/>",
                        color(si)
                    ));
                }
                if !dashed.is_empty() {
                    out.push_str(&format!(
                        "<path d=\"{dashed}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" stroke-dasharray=\"4 4\"/>",
                        &if single { p.accent.to_owned() } else { color(si) }
                    ));
                }
                let last = series.values.last().copied().flatten();
                if single && let Some(value) = last {
                    out.push_str(&format!(
                        "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"8\" height=\"8\" fill=\"{}\"/>",
                        g.x(series.values.len() - 1) - 4.0,
                        g.y(value) - 4.0,
                        p.accent
                    ));
                }
                if n == 1
                    && let Some(value) = last
                    && !single
                {
                    out.push_str(&format!(
                        "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"8\" height=\"8\" fill=\"{}\"/>",
                        g.x(0) - 4.0,
                        g.y(value) - 4.0,
                        color(si)
                    ));
                }
            }
        }
        SnapshotType::StackedArea => {
            if let Some(stacks) = &g.stacks {
                for (si, _) in snapshot.series.iter().enumerate() {
                    let mut top: Vec<String> = Vec::new();
                    let mut bottom: Vec<String> = Vec::new();
                    for (index, stack) in stacks.iter().enumerate() {
                        let fallback = || -> f64 {
                            stack
                                .iter()
                                .take(si)
                                .rev()
                                .find_map(|range| range.map(|range| range.1))
                                .unwrap_or(0.0)
                        };
                        let range = stack
                            .get(si)
                            .copied()
                            .flatten()
                            .unwrap_or((fallback(), fallback()));
                        top.push(format!("{:.1} {:.1}", g.x(index), g.y(range.1)));
                        bottom.insert(0, format!("{:.1} {:.1}", g.x(index), g.y(range.0)));
                    }
                    if !top.is_empty() {
                        out.push_str(&format!(
                            "<path d=\"M{}L{}Z\" fill=\"{}\" fill-opacity=\"0.85\" stroke=\"{}\" stroke-width=\"1\"/>",
                            top.join("L"),
                            bottom.join("L"),
                            color(si),
                            p.panel
                        ));
                    }
                }
            }
        }
        _ => {
            let bar_width = 2.0_f64.max(24.0_f64.min(
                (g.band() * 0.62)
                    / if snapshot.type_ == SnapshotType::Column && !single {
                        snapshot.series.len() as f64
                    } else {
                        1.0
                    },
            ));
            for (index, period) in snapshot.periods.iter().enumerate() {
                let faded = if period.incomplete {
                    " opacity=\"0.55\""
                } else {
                    ""
                };
                match &g.stacks {
                    Some(stacks) => {
                        for (si, range) in stacks[index].iter().enumerate() {
                            let Some((from, to)) = range else {
                                continue;
                            };
                            if from == to {
                                continue;
                            }
                            let top = g.y(*from).min(g.y(*to));
                            let height = (g.y(*from) - g.y(*to)).abs();
                            let gap = if snapshot.series.len() > 1 && height > 3.0 {
                                1.0
                            } else {
                                0.0
                            };
                            out.push_str(&format!(
                                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{bar_width:.1}\" height=\"{:.1}\" fill=\"{}\"{faded}/>",
                                g.x(index) - bar_width / 2.0,
                                top + gap,
                                (height - 2.0 * gap).max(0.0),
                                color(si)
                            ));
                        }
                    }
                    None => {
                        for (si, series) in snapshot.series.iter().enumerate() {
                            let Some(value) = series.values[index] else {
                                continue;
                            };
                            let current = single && period.incomplete && index == n - 1;
                            let bx = if single {
                                g.x(index) - bar_width / 2.0
                            } else {
                                g.x(index)
                                    - (bar_width * snapshot.series.len() as f64
                                        + 2.0 * (snapshot.series.len() as f64 - 1.0))
                                        / 2.0
                                    + si as f64 * (bar_width + 2.0)
                            };
                            out.push_str(&format!(
                                "<rect x=\"{bx:.1}\" y=\"{:.1}\" width=\"{bar_width:.1}\" height=\"{:.1}\" fill=\"{}\"{} />",
                                g.zero.min(g.y(value)),
                                (g.zero - g.y(value)).abs(),
                                if current { p.accent.to_owned() } else { color(si) },
                                if current { "" } else { faded }
                            ));
                        }
                    }
                }
            }
        }
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w} {h}\" width=\"{w}\" height=\"{h}\" role=\"img\" aria-label=\"{}\">{out}</svg>",
        esc(&format!(
            "{}: {}",
            snapshot.title,
            snapshot
                .series
                .iter()
                .map(|series| series.label.clone())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    )
}

/// A cohort table as an SVG heat table.
fn cohort_svg(snapshot: &ChartSnapshot, w: f64, h: f64, css: bool) -> String {
    let p = if css { &CSS } else { &LIGHT };
    let Some(cohort) = &snapshot.cohort else {
        return String::new();
    };
    let cols = cohort.columns.len().min(9);
    let rows = cohort.rows.len().min(12);
    let label_width = 170.0;
    let cw = (w - label_width) / cols.max(1) as f64;
    let rh = 34.0_f64.min((h - 30.0) / (rows + 1).max(1) as f64);
    let max = cohort
        .rows
        .iter()
        .flat_map(|row| row.cells.iter().skip(1).take(cols.saturating_sub(1)))
        .filter_map(|value| *value)
        .fold(0.0_f64, f64::max);
    let mut out = String::new();
    let text = |x: f64, y: f64, t: &str, anchor: &str, fill: &str| -> String {
        format!(
            "<text x=\"{x:.1}\" y=\"{y:.1}\" text-anchor=\"{anchor}\" dy=\"0.32em\" font-family=\"Geist Mono, ui-monospace, monospace\" font-size=\"12\" fill=\"{fill}\">{}</text>",
            esc(t)
        )
    };
    for (k, column) in cohort.columns.iter().take(cols).enumerate() {
        out.push_str(&text(
            label_width + cw * (k + 1) as f64 - 8.0,
            rh / 2.0,
            &column.name,
            "end",
            p.fg3,
        ));
    }
    for (i, row) in cohort
        .rows
        .iter()
        .skip(cohort.rows.len().saturating_sub(rows))
        .enumerate()
    {
        let y = rh * (i + 1) as f64;
        out.push_str(&format!(
            "<line x1=\"0\" x2=\"{w}\" y1=\"{y:.1}\" y2=\"{y:.1}\" stroke=\"{}\"/>",
            p.border2
        ));
        out.push_str(&text(0.0, y + rh / 2.0, &row.label, "start", p.fg));
        for (k, value) in row.cells.iter().take(cols).enumerate() {
            if k > 0
                && let Some(value) = value
                && *value > 0.0
                && max > 0.0
            {
                out.push_str(&format!(
                    "<rect x=\"{:.1}\" y=\"{y:.1}\" width=\"{cw:.1}\" height=\"{rh:.1}\" fill=\"{}\" fill-opacity=\"{:.3}\"/>",
                    label_width + cw * k as f64,
                    p.fg,
                    0.04 + 0.32 * (value / max)
                ));
            }
            out.push_str(&text(
                label_width + cw * (k + 1) as f64 - 8.0,
                y + rh / 2.0,
                &match value {
                    Some(value) => format_value(
                        Some(*value),
                        cohort.columns[k].unit,
                        &snapshot.currency,
                        cohort.columns[k].precision,
                    ),
                    None => String::new(),
                },
                "end",
                p.fg,
            ));
        }
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w} {h}\" width=\"{w}\" height=\"{h}\" role=\"img\" aria-label=\"{}\">{out}</svg>",
        esc(&snapshot.title)
    )
}

fn headline(snapshot: &ChartSnapshot) -> Option<&StatSnap> {
    snapshot.stats.first()
}

fn range_text(snapshot: &ChartSnapshot) -> String {
    let format = |day: &str| -> String {
        chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
            .map(|date| {
                format!(
                    "{} {}, {}",
                    [
                        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct",
                        "Nov", "Dec"
                    ][date.month0() as usize],
                    date.day(),
                    date.year()
                )
            })
            .unwrap_or_else(|_| day.to_owned())
    };
    format!(
        "{} – {}",
        format(&snapshot.start_date),
        format(&snapshot.end_date)
    )
}

fn resolution_word(resolution: &str) -> String {
    match resolution {
        "day" => "Daily".to_owned(),
        "week" => "Weekly".to_owned(),
        "month" => "Monthly".to_owned(),
        "quarter" => "Quarterly".to_owned(),
        "year" => "Yearly".to_owned(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}ly", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        }
    }
}

fn context_line(snapshot: &ChartSnapshot) -> String {
    let mut parts = vec![
        snapshot.project.clone(),
        range_text(snapshot),
        resolution_word(&snapshot.resolution),
    ];
    parts.extend(snapshot.context.iter().cloned());
    if snapshot.environment == "sandbox" {
        parts.push("Sandbox data".to_owned());
    }
    parts.join(" · ")
}

/// The 1200x630 card as SVG with real fonts (`…/chart.svg`).
pub fn card_svg(snapshot: &ChartSnapshot) -> String {
    let stat = headline(snapshot);
    let plot = if snapshot.type_ == SnapshotType::Cohort {
        cohort_svg(snapshot, 1072.0, 360.0, false)
    } else {
        plot_svg(snapshot, 1072.0, 360.0, false)
    };
    let legend = if snapshot.series.len() > 1 {
        snapshot
            .series
            .iter()
            .take(6)
            .enumerate()
            .map(|(index, series)| {
                let fill = if series.other {
                    LIGHT.fg3.to_owned()
                } else {
                    LIGHT.series[index % 5].to_owned()
                };
                let label = if series.label.chars().count() > 18 {
                    format!("{}…", series.label.chars().take(17).collect::<String>())
                } else {
                    series.label.clone()
                };
                format!(
                    "<rect x=\"{}\" y=\"575\" width=\"10\" height=\"10\" fill=\"{fill}\"/><text x=\"{}\" y=\"584\" font-size=\"15\" fill=\"{}\">{}</text>",
                    64 + index * 176,
                    80 + index * 176,
                    LIGHT.fg2,
                    esc(&label)
                )
            })
            .collect::<String>()
    } else {
        String::new()
    };
    let inner_plot = plot
        .split_once('>')
        .map(|(_, rest)| rest.trim_end_matches("</svg>"))
        .unwrap_or("");
    let header = match stat {
        Some(stat) => format!(
            "<text x=\"1136\" y=\"96\" text-anchor=\"end\" font-size=\"15\" font-weight=\"600\" letter-spacing=\"1.2\" fill=\"{}\">{}</text><text x=\"1136\" y=\"146\" text-anchor=\"end\" font-size=\"44\" font-weight=\"600\" letter-spacing=\"-1.5\" fill=\"{}\">{}</text>",
            LIGHT.fg3,
            esc(&format!("{} · {}", stat.label, stat.kind).to_uppercase()),
            LIGHT.fg,
            esc(&format_value(
                stat.value,
                stat.unit,
                &snapshot.currency,
                stat.precision
            ))
        ),
        None => String::new(),
    };
    let project = snapshot.project.to_uppercase();
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1200\" height=\"630\" viewBox=\"0 0 1200 630\">
<rect width=\"1200\" height=\"630\" fill=\"#FFFFFF\"/>
<g font-family=\"Manrope, ui-sans-serif, system-ui, -apple-system, Segoe UI, Helvetica, Arial, sans-serif\">
<rect x=\"64\" y=\"52\" width=\"12\" height=\"12\" fill=\"{accent}\"/>
<text x=\"88\" y=\"63\" font-size=\"15\" font-weight=\"600\" letter-spacing=\"1.6\" fill=\"{fg3}\">{project}</text>
<text x=\"64\" y=\"118\" font-size=\"44\" font-weight=\"600\" letter-spacing=\"-1.5\" fill=\"{fg}\">{title}</text>
<text x=\"64\" y=\"150\" font-size=\"17\" fill=\"{fg3}\">{context}</text>
{header}
<g transform=\"translate(64 190)\">{inner_plot}</g>
{legend}
<text x=\"1136\" y=\"590\" text-anchor=\"end\" font-size=\"18\" font-weight=\"600\" letter-spacing=\"-0.5\" fill=\"{fg}\">FullRevenue</text>
</g>
</svg>",
        accent = LIGHT.accent,
        fg3 = LIGHT.fg3,
        fg = LIGHT.fg,
        project = esc(&project),
        title = esc(&snapshot.title),
        context = {
            let line = context_line(snapshot);
            let prefix = format!("{} · ", snapshot.project);
            esc(line.strip_prefix(&prefix).unwrap_or(&line))
        },
        inner_plot = inner_plot,
    )
}

// ---- The public page -------------------------------------------------------------------------

/// The public page: the chart, its summary values and the values table; Open Graph tags; no scripts.
pub fn share_html(snapshot: &ChartSnapshot, url: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let title = format!("{} · {}", snapshot.title, snapshot.project);
    let stat = headline(snapshot);
    let desc = format!(
        "{}{}.",
        stat.map(|stat| {
            format!(
                "{}: {}. ",
                stat.label,
                format_value(stat.value, stat.unit, &snapshot.currency, stat.precision)
            )
        })
        .unwrap_or_default(),
        context_line(snapshot)
    );
    let stats = snapshot
        .stats
        .iter()
        .map(|stat| {
            format!(
                "<div class=\"stat\"><span class=\"label\">{} · {}</span><b>{}</b></div>",
                esc(&stat.label),
                esc(&stat.kind),
                esc(&format_value(
                    stat.value,
                    stat.unit,
                    &snapshot.currency,
                    stat.precision
                ))
            )
        })
        .collect::<String>();
    let legend = if snapshot.series.len() > 1 {
        format!(
            "<ul class=\"legend\">{}</ul>",
            snapshot
                .series
                .iter()
                .enumerate()
                .map(|(index, series)| {
                    let color = if series.other {
                        "var(--fg-3)".to_owned()
                    } else {
                        format!("var(--series-{})", index % 5 + 1)
                    };
                    format!(
                        "<li><i style=\"background:{color}\"></i>{}</li>",
                        esc(&series.label)
                    )
                })
                .collect::<String>()
        )
    } else {
        String::new()
    };
    let plot = if let Some(cohort) = &snapshot.cohort {
        let height = (34.0 * (cohort.rows.len().min(12) + 1) as f64 + 4.0).min(460.0);
        cohort_svg(snapshot, 1040.0, height, true)
    } else {
        format!(
            "<div class=\"wide\">{}</div><div class=\"narrow\">{}</div>",
            plot_svg(snapshot, 1040.0, 320.0, true),
            plot_svg(snapshot, 400.0, 280.0, true)
        )
    };
    let table = if let Some(cohort) = &snapshot.cohort {
        format!(
            "<table><thead><tr><th>Cohort</th>{}</tr></thead><tbody>{}</tbody></table>",
            cohort
                .columns
                .iter()
                .map(|column| format!("<th class=\"n\">{}</th>", esc(&column.name)))
                .collect::<String>(),
            cohort
                .rows
                .iter()
                .map(|row| {
                    format!(
                        "<tr><th>{}</th>{}</tr>",
                        esc(&row.label),
                        row.cells
                            .iter()
                            .enumerate()
                            .map(|(index, value)| {
                                let column = &cohort.columns[index];
                                format!(
                                    "<td class=\"n\">{}</td>",
                                    match value {
                                        Some(value) => esc(&format_value(
                                            Some(*value),
                                            column.unit,
                                            &snapshot.currency,
                                            column.precision
                                        )),
                                        None => String::new(),
                                    }
                                )
                            })
                            .collect::<String>()
                    )
                })
                .collect::<String>()
        )
    } else {
        format!(
            "<table><thead><tr><th>{}</th>{}</tr></thead><tbody>{}</tbody></table>",
            esc(if snapshot.series.len() > 1 {
                snapshot.measure.name.as_str()
            } else {
                "Period"
            }),
            snapshot
                .periods
                .iter()
                .map(|period| format!(
                    "<th class=\"n\" title=\"{}\">{}${}</th>",
                    esc(&period.long),
                    esc(&period.label),
                    if period.incomplete { "*" } else { "" }
                ))
                .collect::<String>(),
            snapshot
                .series
                .iter()
                .map(|series| format!(
                    "<tr><th>{}</th>{}</tr>",
                    esc(&series.label),
                    series
                        .values
                        .iter()
                        .map(|value| format!(
                            "<td class=\"n\">{}</td>",
                            esc(&format_value(
                                *value,
                                snapshot.measure.unit,
                                &snapshot.currency,
                                snapshot.measure.precision
                            ))
                        ))
                        .collect::<String>()
                ))
                .collect::<String>()
        )
    };
    let computed = chrono::DateTime::from_timestamp_millis(snapshot.computed_at)
        .unwrap_or_default()
        .format("%Y-%m-%d %H:%M")
        .to_string();
    let incomplete = if snapshot.periods.iter().any(|period| period.incomplete) {
        " · * the period was not over yet"
    } else {
        ""
    };
    let _ = MONTHS;
    let mut out = String::new();
    out.push_str("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n");
    out.push_str(&format!("<title>{}</title><meta name=\"description\" content=\"{}\"><meta name=\"robots\" content=\"noindex\">\n", esc(&title), esc(&desc)));
    out.push_str(&format!("<meta property=\"og:type\" content=\"website\"><meta property=\"og:title\" content=\"{}\"><meta property=\"og:description\" content=\"{}\"><meta property=\"og:url\" content=\"{}\">\n", esc(&title), esc(&desc), esc(url)));
    out.push_str(&format!("<meta property=\"og:image\" content=\"{}/og.png\"><meta property=\"og:image:width\" content=\"1200\"><meta property=\"og:image:height\" content=\"630\">\n", esc(url)));
    out.push_str(&format!("<meta name=\"twitter:card\" content=\"summary_large_image\"><meta name=\"twitter:title\" content=\"{}\"><meta name=\"twitter:description\" content=\"{}\"><meta name=\"twitter:image\" content=\"{}/og.png\">\n", esc(&title), esc(&desc), esc(url)));
    out.push_str("<link rel=\"preconnect\" href=\"https://fonts.googleapis.com\"><link href=\"https://fonts.googleapis.com/css2?family=Manrope:wght@500;600&family=Geist+Mono:wght@400;500&display=swap\" rel=\"stylesheet\">\n");
    out.push_str(SHARE_CSS);
    out.push_str("<body><main>\n");
    out.push_str("<div class=\"badge\"><span class=\"dot\"></span>Shared from FullRevenue</div>\n");
    out.push_str(&format!(
        "<h1>{}</h1><p class=\"ctx\">{}</p>\n",
        esc(&snapshot.title),
        esc(&context_line(snapshot))
    ));
    out.push_str(&format!(
        "<section class=\"panel\" aria-label=\"{} chart\">{}{}<div class=\"plot\">{}</div><div class=\"tbl\">{}</div></section>\n",
        esc(&snapshot.title),
        if stats.is_empty() {
            String::new()
        } else {
            format!("<div class=\"stats\">{stats}</div>")
        },
        legend,
        plot,
        table
    ));
    out.push_str(&format!(
        "<footer><span>Computed {} UTC{}</span><a href=\"https://github.com/fullappio/fullrevenue\">FullRevenue</a></footer>\n</main></body></html>",
        esc(&computed),
        incomplete
    ));
    out
}

const SHARE_CSS: &str = r#"<style>
:root{--bg:#fff;--panel:#fff;--fg:#0A0A0A;--fg-2:#525252;--fg-3:#737373;--border:#E5E5E5;--border-2:#F0F0F0;--accent:#F7B500;--series-1:#2A78D6;--series-2:#EB6834;--series-3:#1BAF7A;--series-4:#4A3AA7;--series-5:#E87BA4;color-scheme:light dark}
@media (prefers-color-scheme:dark){:root{--bg:#0A0A0A;--panel:#111111;--fg:#FAFAFA;--fg-2:#A3A3A3;--fg-3:#8A8A8A;--border:#262626;--border-2:#1C1C1C;--series-1:#3987E5;--series-2:#D95926;--series-3:#199E70;--series-4:#9085E9;--series-5:#D55181}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:500 14px/20px Manrope,-apple-system,system-ui,sans-serif;letter-spacing:-.005em}
main{max-width:1100px;margin:0 auto;padding:48px 16px}
.badge{display:inline-flex;align-items:center;gap:8px;font:600 11px/16px Manrope,system-ui,sans-serif;text-transform:uppercase;letter-spacing:.06em;color:var(--fg-3)}.dot{width:8px;height:8px;background:var(--accent)}
h1{margin:8px 0 4px;font-size:28px;line-height:34px;font-weight:600;letter-spacing:-.035em}.ctx{color:var(--fg-2);margin:0 0 24px}
.panel{position:relative;border:1px solid var(--border);background:var(--panel)}
.panel:before,.panel:after{content:"";position:absolute;width:9px;height:9px;border:0 solid var(--fg)}.panel:before{top:-5px;left:-5px;border-top-width:1px;border-left-width:1px}.panel:after{bottom:-5px;right:-5px;border-bottom-width:1px;border-right-width:1px}
.stats{display:flex;flex-wrap:wrap;border-bottom:1px solid var(--border)}.stat{padding:14px 16px;border-right:1px solid var(--border);display:flex;flex-direction:column;gap:2px;min-width:180px}.stat:last-child{border-right:0}
.label{font:600 11px/16px Manrope,system-ui,sans-serif;text-transform:uppercase;letter-spacing:.06em;color:var(--fg-3)}.stat b{font:600 22px/30px Manrope,system-ui,sans-serif;letter-spacing:-.03em;font-variant-numeric:tabular-nums}
.legend{display:flex;flex-wrap:wrap;gap:14px;list-style:none;margin:0;padding:12px 16px 0;font-size:12px;color:var(--fg-2)}.legend li{display:inline-flex;align-items:center;gap:6px}.legend i{width:10px;height:10px;display:inline-block}
.plot{overflow-x:auto;padding:8px 0}.plot svg{display:block;width:100%;height:auto}.plot>svg{min-width:600px}.narrow{display:none}
.tbl{overflow-x:auto;border-top:1px solid var(--border)}table{border-collapse:collapse;width:100%;font-size:12px}th,td{padding:8px 12px;border-bottom:1px solid var(--border-2);text-align:left;white-space:nowrap}
thead th{font:600 11px/16px Manrope,system-ui,sans-serif;text-transform:uppercase;letter-spacing:.05em;color:var(--fg-3)}td.n,th.n{text-align:right;font-family:"Geist Mono",ui-monospace,monospace}tbody th{font-weight:500}
footer{margin-top:20px;color:var(--fg-3);font:400 12px/18px "Geist Mono",ui-monospace,monospace;display:flex;justify-content:space-between;gap:16px;flex-wrap:wrap}footer a{color:var(--fg-2)}
@media (max-width:640px){.stat{min-width:50%;border-right:0;border-bottom:1px solid var(--border-2)}h1{font-size:24px;line-height:30px}.wide{display:none}.narrow{display:block}}
</style></head>"#;

/// A small page for a link that was revoked or never existed.
pub fn gone_html(revoked: bool) -> String {
    let (heading, line) = if revoked {
        (
            "This link was revoked.",
            "The person who shared this chart turned the link off.",
        )
    } else {
        (
            "This link does not exist.",
            "Check the address, or ask for a new link.",
        )
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><meta name=\"robots\" content=\"noindex\"><title>{} · FullRevenue</title>
<style>:root{{color-scheme:light dark}}body{{margin:0;min-height:100vh;display:grid;place-items:center;background:#fff;color:#0a0a0a;font:500 15px/1.5 Manrope,ui-sans-serif,system-ui,sans-serif}}@media (prefers-color-scheme:dark){{body{{background:#0a0a0a;color:#fafafa}}}}main{{padding:16px;max-width:520px}}h1{{font-size:22px;margin:0 0 8px}}p{{color:#737373;margin:0}}</style>
</head><body><main><h1>{heading}</h1><p>{line}</p></main></body></html>",
        if revoked { "Link revoked" } else { "Not found" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn period_labels_match_the_typescript() {
        let day = crate::time::day_start(
            fr_core::dates::parse_iso("2026-03-05T12:00:00Z")
                .unwrap()
                .timestamp_millis(),
        );
        assert_eq!(
            period_label(day, "day"),
            ("Mar 5".to_owned(), "Mar 5, 2026".to_owned())
        );
        assert_eq!(period_label(day, "week").1, "Week of Mar 5, 2026");
        assert_eq!(
            period_label(day, "month"),
            ("Mar '26".to_owned(), "March 2026".to_owned())
        );
        assert_eq!(
            period_label(day, "quarter"),
            ("Q1 '26".to_owned(), "Q1 2026".to_owned())
        );
        assert_eq!(
            period_label(day, "year"),
            ("2026".to_owned(), "2026".to_owned())
        );
    }

    #[test]
    fn values_format_like_intl_en_us() {
        assert_eq!(
            format_value(Some(1234.5), Unit::Dollar, "USD", 2),
            "$1,234.50"
        );
        assert_eq!(
            format_value(Some(1234.5), Unit::Dollar, "EUR", 2),
            "€1,234.50"
        );
        assert_eq!(format_value(None, Unit::Count, "USD", 0), "—");
        assert_eq!(format_value(Some(42.0), Unit::Count, "USD", 0), "42");
        assert_eq!(format_value(Some(42.25), Unit::Count, "USD", 0), "42.25");
        assert_eq!(format_value(Some(12.345), Unit::Percent, "USD", 1), "12.3%");
    }

    #[test]
    fn ticks_shorten_like_the_typescript() {
        assert_eq!(format_tick(1_500_000.0, Unit::Dollar, "USD"), "$1.5M");
        assert_eq!(format_tick(12_345.0, Unit::Count, "USD"), "12.3K");
        assert_eq!(format_tick(4.239, Unit::Percent, "USD"), "4.24%");
        assert_eq!(format_tick(1000.0, Unit::Dollar, "EUR"), "EUR 1K");
    }

    #[test]
    fn escaping_uses_numeric_entities() {
        assert_eq!(esc("a<b&\"c'"), "a&#60;b&#38;&#34;c&#39;");
    }

    fn snapshot() -> ChartSnapshot {
        ChartSnapshot {
            v: 1,
            chart: "revenue".into(),
            title: "Revenue".into(),
            description: String::new(),
            project: "Demo".into(),
            type_: SnapshotType::Line,
            resolution: "day".into(),
            start_date: "2026-08-01".into(),
            end_date: "2026-08-02".into(),
            currency: "USD".into(),
            environment: "production".into(),
            computed_at: 0,
            context: Vec::new(),
            measure: MeasureSnap {
                name: "Revenue".into(),
                unit: Unit::Dollar,
                precision: 2,
            },
            periods: vec![
                PeriodSnap {
                    start: 0,
                    label: "Aug 1".into(),
                    long: "Aug 1, 2026".into(),
                    incomplete: false,
                },
                PeriodSnap {
                    start: 86_400_000,
                    label: "Aug 2".into(),
                    long: "Aug 2, 2026".into(),
                    incomplete: true,
                },
            ],
            series: vec![SeriesSnap {
                label: "Revenue".into(),
                values: vec![Some(10.0), Some(20.0)],
                other: false,
            }],
            stats: vec![StatSnap {
                label: "Revenue".into(),
                kind: "total".into(),
                value: Some(30.0),
                unit: Unit::Dollar,
                precision: 2,
            }],
            cohort: None,
        }
    }

    #[test]
    fn the_svg_and_page_carry_the_numbers() {
        let s = snapshot();
        let svg = plot_svg(&s, 400.0, 280.0, false);
        assert!(svg.starts_with("<svg xmlns="));
        assert!(svg.contains("Aug 1"));
        assert!(svg.contains("stroke-dasharray=\"4 4\""));
        let card = card_svg(&s);
        assert!(card.contains("FullRevenue"));
        let page = share_html(&s, "https://api.example/share/charts/t");
        assert!(page.contains("<title>Revenue · Demo</title>"));
        assert!(page.contains("$10.00"));
        assert!(page.contains("og:image"));
        assert!(gone_html(true).contains("This link was revoked."));
    }

    #[test]
    fn snapshot_reads_segments_and_summary() {
        let def = crate::catalog::chart_def("revenue").unwrap();
        let body: ChartBody = serde_json::from_value(serde_json::json!({
            "display_name": "Revenue",
            "resolution": "day",
            "yaxis_currency": "USD",
            "start_date": 1785542400000_i64,
            "end_date": 1785715200000_i64,
            "measures": [{"display_name": "Revenue", "unit": "$", "decimal_precision": 2, "chartable": true, "tabulable": true}],
            "values": [
                {"cohort": 1785542400, "measure": 0, "value": 10.0},
                {"cohort": 1785628800, "measure": 0, "value": 20.0, "incomplete": true}
            ],
            "segments": null,
            "summary": {"average": {"Revenue": 15.0}, "total": {"Revenue": 30.0}},
            "user_selectors": {"revenue_type": "proceeds"}
        }))
        .unwrap();
        let options = ChartOptionsBody {
            segments: Vec::new(),
            filters: Vec::new(),
            user_selectors: Some(
                serde_json::from_value(serde_json::json!({
                    "revenue_type": {"display_name": "Revenue type", "options": [{"id": "proceeds", "display_name": "Proceeds"}]}
                }))
                .unwrap(),
            ),
        };
        let view = ChartView::default();
        let s = build_snapshot(def, &body, &options, &view, "Demo", 5);
        assert_eq!(s.type_, SnapshotType::Column);
        assert_eq!(s.periods.len(), 2);
        assert!(s.periods[1].incomplete);
        assert_eq!(s.context, ["Revenue type: Proceeds"]);
        assert_eq!(s.stats.len(), 1);
        assert_eq!(s.stats[0].kind, "total");
    }
}
