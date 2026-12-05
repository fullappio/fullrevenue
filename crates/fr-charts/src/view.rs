//! A chart view as the Charts page keeps it in its URL, ported from
//! `packages/core/src/charts/view.ts`: range, dates, resolution, segment, filters, selectors,
//! environment, compare, chart type and the measure group.

use crate::catalog::{ChartDef, MeasureDef, Shape};
use crate::time::{DAY, day_start, iso_day};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Environment {
    #[default]
    Production,
    Sandbox,
}

impl Environment {
    pub const fn as_str(self) -> &'static str {
        match self {
            Environment::Production => "production",
            Environment::Sandbox => "sandbox",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChartView {
    pub range: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub res: Option<String>,
    pub segment: Option<String>,
    pub filters: Option<String>,
    pub sel: Option<String>,
    pub env: Option<Environment>,
    pub compare: Option<bool>,
    pub type_: Option<String>,
    pub m: Option<String>,
}

pub const CHART_TYPES: [&str; 5] = [
    "line",
    "stacked_area",
    "column",
    "stacked_column",
    "percent_column",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartType {
    Line,
    StackedArea,
    Column,
    StackedColumn,
    PercentColumn,
}

impl ChartType {
    pub const fn as_str(self) -> &'static str {
        match self {
            ChartType::Line => "line",
            ChartType::StackedArea => "stacked_area",
            ChartType::Column => "column",
            ChartType::StackedColumn => "stacked_column",
            ChartType::PercentColumn => "percent_column",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "line" => Some(ChartType::Line),
            "stacked_area" => Some(ChartType::StackedArea),
            "column" => Some(ChartType::Column),
            "stacked_column" => Some(ChartType::StackedColumn),
            "percent_column" => Some(ChartType::PercentColumn),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            ChartType::Line => "Line",
            ChartType::StackedArea => "Stacked area",
            ChartType::Column => "Column",
            ChartType::StackedColumn => "Stacked column",
            ChartType::PercentColumn => "100% stacked column",
        }
    }
}

pub fn is_stacked_type(t: ChartType) -> bool {
    matches!(
        t,
        ChartType::StackedArea | ChartType::StackedColumn | ChartType::PercentColumn
    )
}

/// The type a chart opens with: line charts as lines; bar charts as columns, stacked when segmented
/// or stacked by design.
pub fn default_chart_type(def: &ChartDef, segmented: bool) -> ChartType {
    match def.display_type {
        crate::catalog::DisplayType::Line => ChartType::Line,
        crate::catalog::DisplayType::StackedBar => ChartType::StackedColumn,
        _ => {
            if segmented {
                ChartType::StackedColumn
            } else {
                ChartType::Column
            }
        }
    }
}

/// The type to draw: the requested one when it can be drawn, else its unstacked twin (stacking
/// needs two series).
pub fn chart_type_for(
    def: &ChartDef,
    requested: Option<&str>,
    series_count: usize,
    segmented: bool,
) -> ChartType {
    let want = requested
        .and_then(ChartType::parse)
        .unwrap_or_else(|| default_chart_type(def, segmented));
    if series_count > 1 || !is_stacked_type(want) {
        want
    } else if want == ChartType::StackedArea {
        ChartType::Line
    } else {
        ChartType::Column
    }
}

/// `RANGE_DAYS`.
pub fn range_days(range: &str) -> Option<i64> {
    match range {
        "7d" => Some(7),
        "30d" => Some(30),
        "90d" => Some(90),
        "12m" => Some(365),
        _ => None,
    }
}

/// The API query of a view on a given day: presets end today (UTC) and start N−1 days before;
/// "custom" uses its dates. Cohort tables default to 12 months, other charts to 30 days; long
/// ranges default to months. Returns the query parameters in insertion order.
pub fn view_query(def: &ChartDef, v: &ChartView, now: i64) -> Vec<(String, String)> {
    let cohort_table = def.shape == Shape::CohortTable;
    // Own keys only: `"constructor" in RANGE_DAYS` is true in JavaScript, and its "days" (a
    // function) made every date NaN.
    let range = match &v.range {
        Some(r) if r == "custom" || range_days(r).is_some() => r.clone(),
        _ => {
            if cohort_table {
                "12m".to_owned()
            } else {
                "30d".to_owned()
            }
        }
    };
    let today = day_start(now);
    let days = range_days(&range).unwrap_or(30);
    let end = if range == "custom" {
        v.end.clone().unwrap_or_else(|| iso_day(today))
    } else {
        iso_day(today)
    };
    let start = if range == "custom" {
        v.start.clone().unwrap_or_else(|| iso_day(today - 29 * DAY))
    } else {
        iso_day(today - (days - 1) * DAY)
    };
    let resolution = v.res.clone().unwrap_or_else(|| {
        if cohort_table || days > 120 {
            "month".to_owned()
        } else {
            "day".to_owned()
        }
    });
    let mut q = vec![
        ("resolution".to_owned(), resolution),
        ("start_date".to_owned(), start),
        ("end_date".to_owned(), end),
        (
            "environment".to_owned(),
            match v.env.unwrap_or_default() {
                Environment::Sandbox => "sandbox",
                Environment::Production => "production",
            }
            .to_owned(),
        ),
    ];
    if let Some(segment) = &v.segment {
        q.push(("segment".to_owned(), segment.clone()));
        q.push(("limit_num_segments".to_owned(), "5".to_owned()));
    }
    if let Some(filters) = &v.filters
        && filters != "[]"
    {
        q.push(("filters".to_owned(), filters.clone()));
    }
    if let Some(sel) = &v.sel
        && sel != "{}"
    {
        q.push(("selectors".to_owned(), sel.clone()));
    }
    q
}

/// Which measures are plotted together. Never two y axes: chartable measures are grouped by unit
/// and one group is shown at a time; a segmented chart plots one measure, split by segment. Returns
/// measure indexes per group.
pub fn measure_groups(measures: &[MeasureDef], segmented: bool) -> Vec<Vec<usize>> {
    let chartable: Vec<usize> = measures
        .iter()
        .enumerate()
        .filter(|(_, m)| m.chartable)
        .map(|(i, _)| i)
        .collect();
    if segmented {
        return chartable.into_iter().map(|i| vec![i]).collect();
    }
    let mut units: Vec<crate::catalog::Unit> = Vec::new();
    for &i in &chartable {
        if !units.contains(&measures[i].unit) {
            units.push(measures[i].unit);
        }
    }
    units
        .into_iter()
        .map(|u| {
            chartable
                .iter()
                .copied()
                .filter(|&i| measures[i].unit == u)
                .collect()
        })
        .collect()
}

pub fn group_label(measures: &[MeasureDef], g: &[usize]) -> String {
    if g.len() == 1 {
        return measures[g[0]].display_name.clone();
    }
    match measures[g[0]].unit {
        crate::catalog::Unit::Percent => "Rates",
        crate::catalog::Unit::Dollar => "Amounts",
        crate::catalog::Unit::Count => "Counts",
    }
    .to_owned()
}

/// Stacks one period's values for a stacked type: positives up from zero, negatives down. For the
/// 100% column each value becomes its share of the period's total of absolute values. Returns
/// `[from, to]` per series, in plotted units.
pub fn stack_period(values: &[Option<f64>], percent: bool) -> Vec<Option<(f64, f64)>> {
    let abs: f64 = values.iter().map(|v| v.unwrap_or(0.0).abs()).sum();
    let mut pos = 0.0;
    let mut neg = 0.0;
    values
        .iter()
        .map(|raw| {
            let raw = (*raw)?;
            let v = if percent {
                if abs > 0.0 { (raw / abs) * 100.0 } else { 0.0 }
            } else {
                raw
            };
            let from = if v >= 0.0 { pos } else { neg };
            let to = from + v;
            if v >= 0.0 {
                pos = to;
            } else {
                neg = to;
            }
            Some((from, to))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(id: &str, unit: crate::catalog::Unit, chartable: bool) -> MeasureDef {
        MeasureDef {
            id: id.to_owned(),
            display_name: id.to_owned(),
            description: String::new(),
            unit,
            decimal_precision: 2,
            chartable,
            tabulable: true,
            flow: false,
        }
    }

    #[test]
    fn stacks_positives_up_and_negatives_down() {
        let out = stack_period(&[Some(1.0), Some(-2.0), Some(3.0)], false);
        assert_eq!(out, [Some((0.0, 1.0)), Some((0.0, -2.0)), Some((1.0, 4.0))]);
        let pct = stack_period(&[Some(1.0), Some(3.0)], true);
        assert_eq!(pct, [Some((0.0, 25.0)), Some((25.0, 100.0))]);
        assert_eq!(stack_period(&[None], false), [None]);
    }

    #[test]
    fn groups_measures_by_unit_and_segments_plot_one() {
        let measures = vec![
            measure("a", crate::catalog::Unit::Dollar, true),
            measure("b", crate::catalog::Unit::Count, true),
            measure("c", crate::catalog::Unit::Dollar, true),
            measure("d", crate::catalog::Unit::Count, false),
        ];
        assert_eq!(measure_groups(&measures, false), [vec![0, 2], vec![1]]);
        assert_eq!(measure_groups(&measures, true), [vec![0], vec![1], vec![2]]);
    }

    #[test]
    fn presets_end_today_and_start_n_minus_one_days_before() {
        let def = crate::catalog::chart_def("revenue").unwrap();
        let q = view_query(
            def,
            &ChartView {
                range: Some("7d".into()),
                ..ChartView::default()
            },
            crate::time::day_start(
                fr_core::dates::parse_iso("2026-07-01T15:00:00Z")
                    .unwrap()
                    .timestamp_millis(),
            ),
        );
        let map: std::collections::HashMap<_, _> = q.into_iter().collect();
        assert_eq!(map["start_date"], "2026-06-25");
        assert_eq!(map["end_date"], "2026-07-01");
        assert_eq!(map["resolution"], "day");
        assert_eq!(map["environment"], "production");
        let cohort = crate::catalog::chart_def("cohort_explorer").unwrap();
        let q = view_query(cohort, &ChartView::default(), 0);
        let map: std::collections::HashMap<_, _> = q.into_iter().collect();
        assert_eq!(map["resolution"], "month");
    }

    #[test]
    fn chart_types_fall_back_to_their_unstacked_twin() {
        let def = crate::catalog::chart_def("actives").unwrap();
        assert_eq!(default_chart_type(def, false), ChartType::Line);
        assert_eq!(
            chart_type_for(def, Some("stacked_column"), 1, false),
            ChartType::Column
        );
        assert_eq!(
            chart_type_for(def, Some("stacked_area"), 1, false),
            ChartType::Line
        );
        assert_eq!(
            chart_type_for(def, Some("percent_column"), 2, false),
            ChartType::PercentColumn
        );
        let bar = crate::catalog::chart_def("revenue").unwrap();
        assert_eq!(default_chart_type(bar, true), ChartType::StackedColumn);
    }
}
