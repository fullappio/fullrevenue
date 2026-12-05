//! Charts, ported from `apps/dashboard/src/pages/charts/`: the chart rail (groups, search, saved
//! charts), the page head and controls, the measure picker, the summary cards, the plot, the
//! Summary/Customers/Annotations tabs and the data table. Data: GET …/charts/{chart} and
//! …/charts/{chart}/options, plus …/chart_annotations and …/saved_charts for the rail.

use std::collections::HashMap;

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map, use_query_map};
use leptos_router::NavigateOptions;
use serde::Deserialize;
use wasm_bindgen_futures::spawn_local;

use crate::api::{self, ApiError};
use crate::components::icons::Icon;
use crate::components::ui::{Menu, MenuItem, Tag};
use crate::fmt::{self, encode_uri_component};
use crate::pages::chart_defs::{
    chart_def, chart_type_for, chart_type_label, default_chart_type, is_stacked_type, iso_day,
    parse_day, period_labels, today_utc, ChartDef, CHARTS, CHART_TYPES, GROUPS,
};
use crate::pages::chart_plot::{series_color, Legend, Period, Plot, Series};
use crate::pages::shell::Shell;

const DAY: f64 = 86_400_000.0;

#[derive(Clone, Debug, Deserialize)]
struct Measure {
    #[serde(default)]
    id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    unit: String,
    #[serde(default = "two")]
    decimal_precision: f64,
    #[serde(default)]
    chartable: bool,
    #[serde(default)]
    tabulable: bool,
}

fn two() -> f64 {
    2.0
}

#[derive(Clone, Debug, Deserialize)]
struct ChartValue {
    #[serde(default)]
    cohort: f64,
    #[serde(default)]
    measure: Option<i64>,
    #[serde(default)]
    segment: Option<i64>,
    #[serde(default)]
    period: Option<i64>,
    #[serde(default)]
    value: Option<f64>,
    #[serde(default)]
    incomplete: Option<bool>,
    #[serde(default)]
    predicted: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct SeriesMeta {
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    is_total: Option<bool>,
    #[serde(default)]
    is_other: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct PeriodMeta {
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    decimal_precision: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Summary {
    #[serde(default)]
    total: HashMap<String, Option<f64>>,
    #[serde(default)]
    average: HashMap<String, Option<f64>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct ChartData {
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    display_type: String,
    #[serde(default)]
    resolution: String,
    #[serde(default)]
    yaxis_currency: String,
    #[serde(default)]
    measures: Vec<Measure>,
    #[serde(default)]
    values: Vec<ChartValue>,
    #[serde(default)]
    segments: Option<Vec<SeriesMeta>>,
    #[serde(default)]
    periods: Option<Vec<PeriodMeta>>,
    #[serde(default)]
    summary: Summary,
    #[serde(default)]
    last_computed_at: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Options {
    #[serde(default)]
    filters: Vec<FilterOption>,
    #[serde(default)]
    segments: Vec<SegmentOption>,
    #[serde(default)]
    user_selectors: Option<HashMap<String, Selector>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct SegmentOption {
    #[serde(default)]
    id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    group_display_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct FilterOption {
    #[serde(default)]
    id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    options: Vec<FilterValue>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct FilterValue {
    #[serde(default)]
    id: String,
    #[serde(default)]
    display_name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Selector {
    #[serde(default)]
    default: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    options: Vec<FilterValue>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct Annotation {
    #[serde(default)]
    title: String,
    #[serde(default)]
    start_date: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct AnnotationList {
    #[serde(default)]
    items: Vec<Annotation>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct SavedChart {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct SavedList {
    #[serde(default)]
    items: Vec<SavedChart>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct ChartCustomer {
    #[serde(default)]
    customer_id: String,
    #[serde(default)]
    app_user_id: Option<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    store: Option<String>,
    #[serde(default)]
    product_id: Option<String>,
    #[serde(default)]
    contributed_at: f64,
    #[serde(default)]
    value: f64,
    #[serde(default)]
    segment: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct ChartCustomers {
    #[serde(default)]
    total_count: i64,
    #[serde(default)]
    value: Option<CustomerValue>,
    #[serde(default)]
    sum: String,
    #[serde(default)]
    unattributed_value: f64,
    #[serde(default)]
    date_label: String,
    #[serde(default)]
    segment: Option<String>,
    #[serde(default)]
    items: Vec<ChartCustomer>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct CustomerValue {
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    unit: String,
}

const RANGES: &[(&str, &str, i64)] = &[
    ("7d", "7D", 7),
    ("30d", "30D", 30),
    ("90d", "90D", 90),
    ("12m", "12M", 365),
    ("custom", "Custom", 0),
];
const RESOLUTIONS: &[(&str, &str)] = &[
    ("day", "Daily"),
    ("week", "Weekly"),
    ("month", "Monthly"),
    ("quarter", "Quarterly"),
    ("year", "Yearly"),
];

fn grouping(value: f64, digits: usize) -> String {
    let factor = 10_f64.powi(digits as i32);
    let scaled = (value * factor).round() as i64;
    let whole = scaled / factor as i64;
    let fraction = scaled.abs() % factor as i64;
    let digits_text = whole.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (index, ch) in digits_text.chars().enumerate() {
        if index > 0 && (digits_text.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let sign = if whole < 0 { "-" } else { "" };
    if digits == 0 {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}.{fraction:0width$}", width = digits)
    }
}

/// Value formatting by unit: money in the chart's currency, percentages with one decimal, counts with separators.
fn formatter(unit: &str, currency: &str, precision: f64) -> impl Fn(Option<f64>) -> String + Clone {
    let unit = unit.to_string();
    let currency = currency.to_string();
    move |value: Option<f64>| {
        let Some(value) = value else {
            return "—".to_string();
        };
        if unit == "$" {
            let native = if matches!(
                currency.as_str(),
                "JPY" | "KRW" | "VND" | "CLP" | "ISK" | "HUF"
            ) {
                0
            } else {
                2
            };
            let minimum = (precision as usize).min(native);
            let maximum = if native == 0 {
                0
            } else {
                native.max(precision as usize)
            };
            let shown = if maximum <= minimum {
                minimum
            } else {
                native.min(maximum).max(minimum)
            };
            return match currency.as_str() {
                "USD" => format!("${}", grouping(value, shown)),
                "EUR" => format!("€{}", grouping(value, shown)),
                "GBP" => format!("£{}", grouping(value, shown)),
                other => format!("{other} {}", grouping(value, shown)),
            };
        }
        if unit == "%" {
            return format!("{}%", grouping(value, 1));
        }
        if value.fract().abs() < f64::EPSILON {
            grouping(value, 0)
        } else {
            grouping(value, 2)
        }
    }
}

fn tick_formatter(unit: &str, currency: &str) -> impl Fn(f64) -> String + Clone {
    let unit = unit.to_string();
    let symbol = match currency {
        "USD" => "$",
        "EUR" => "€",
        "GBP" => "£",
        _ => "",
    }
    .to_string();
    move |value: f64| {
        let compact = if value.abs() >= 1e6 {
            format!("{}M", trim_number(value / 1e6, 1))
        } else if value.abs() >= 1e3 {
            format!("{}K", trim_number(value / 1e3, 1))
        } else {
            trim_number(value, 2)
        };
        if unit == "$" {
            format!("{symbol}{compact}")
        } else if unit == "%" {
            format!("{compact}%")
        } else {
            compact
        }
    }
}

fn trim_number(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

fn measure_groups(measures: &[Measure], segmented: bool) -> Vec<Vec<usize>> {
    let chartable = measures
        .iter()
        .enumerate()
        .filter(|(_, measure)| measure.chartable)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    if segmented {
        return chartable.iter().map(|index| vec![*index]).collect();
    }
    let mut units: Vec<&str> = Vec::new();
    for index in &chartable {
        let unit = measures[*index].unit.as_str();
        if !units.contains(&unit) {
            units.push(unit);
        }
    }
    units
        .iter()
        .map(|unit| {
            chartable
                .iter()
                .copied()
                .filter(|index| measures[*index].unit == *unit)
                .collect()
        })
        .collect()
}

fn group_label(measures: &[Measure], group: &[usize]) -> String {
    if group.len() == 1 {
        return measures[group[0]].display_name.clone();
    }
    match measures[group[0]].unit.as_str() {
        "%" => "Rates".to_string(),
        "$" => "Amounts".to_string(),
        _ => "Counts".to_string(),
    }
}

type ValueKey = (i64, Option<i64>, Option<i64>, Option<i64>);
type ValueMap = HashMap<ValueKey, Option<f64>>;

fn value_key(
    cohort: i64,
    segment: Option<i64>,
    measure: Option<i64>,
    period: Option<i64>,
) -> (i64, Option<i64>, Option<i64>, Option<i64>) {
    (cohort, segment, measure, period)
}

/// `/projects/:id/charts` and `/projects/:id/charts/:chart`.
#[component]
pub fn ChartsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let read = params.read();
            let project = read.get("id").unwrap_or_default();
            let chart = read.get("chart").unwrap_or_default();
            drop(read);
            view! { <ChartsRoute project_id=project chart_name=chart /> }
        }}
    }
}

#[component]
fn ChartsRoute(project_id: String, chart_name: String) -> impl IntoView {
    let navigate = use_navigate();
    let search = leptos_router::hooks::use_location().search.get_untracked();
    if chart_name.is_empty() || chart_def(&chart_name).is_none() {
        let target = format!(
            "/projects/{project_id}/charts/revenue{}",
            if search.is_empty() {
                String::new()
            } else {
                format!("?{search}")
            }
        );
        Effect::new(move |_| {
            navigate(
                &target,
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            )
        });
        return ().into_any();
    }
    view! {
        {move || {
            let name = chart_name.clone();
            view! { <ChartView project_id=project_id.clone() chart_name=name /> }
        }}
    }
    .into_any()
}

#[component]
fn ChartView(project_id: String, chart_name: String) -> impl IntoView {
    let Some(def): Option<&'static ChartDef> = chart_def(&chart_name) else {
        return ().into_any();
    };
    let cohort_table = def.shape == "cohort_table";
    let query = use_query_map();
    let navigate = use_navigate();
    let goto = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        if let Some(path) = goto.get() {
            navigate(
                &path,
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });

    let project_for_shell = project_id.clone();
    let project_for_rail = project_id.clone();
    let project_for_controls = project_id.clone();
    let project_for_chart = project_id.clone();
    let project = Signal::derive(move || project_id.clone());
    let today = today_utc();
    let range = Signal::derive(move || {
        query.with(|q| q.get("range")).unwrap_or_else(|| {
            if cohort_table {
                "12m".to_string()
            } else {
                "30d".to_string()
            }
        })
    });
    let days = move || {
        RANGES
            .iter()
            .find(|(value, _, _)| *value == range.get())
            .map(|(_, _, days)| *days)
            .unwrap_or(30)
    };
    let resolution = Signal::derive(move || {
        query.with(|q| q.get("res")).unwrap_or_else(|| {
            if cohort_table || days() > 120 {
                "month".to_string()
            } else {
                "day".to_string()
            }
        })
    });
    let start = Signal::derive(move || {
        query.with(|q| q.get("start")).unwrap_or_else(|| {
            if range.get() == "custom" {
                iso_day(today - 29.0 * DAY)
            } else {
                iso_day(today - (days() as f64 - 1.0) * DAY)
            }
        })
    });
    let end = Signal::derive(move || {
        query
            .with(|q| q.get("end"))
            .unwrap_or_else(|| iso_day(today))
    });
    let env = Signal::derive(move || {
        query.with(|q| {
            if q.get("env").as_deref() == Some("sandbox")
                || q.get("environment").as_deref() == Some("sandbox")
            {
                "sandbox".to_string()
            } else {
                "production".to_string()
            }
        })
    });
    let compare = Signal::derive(move || {
        !cohort_table && query.with(|q| q.get("cmp").as_deref() == Some("1"))
    });
    let segment = Signal::derive(move || query.with(|q| q.get("segment")).unwrap_or_default());
    let filters = Signal::derive(move || {
        query
            .with(|q| q.get("filters"))
            .unwrap_or_else(|| "[]".to_string())
    });
    let selectors = Signal::derive(move || {
        query
            .with(|q| q.get("sel"))
            .unwrap_or_else(|| "{}".to_string())
    });
    let tab = Signal::derive(move || {
        let allowed: &[&str] = if cohort_table {
            &["customers", "annotations"]
        } else {
            &["summary", "customers", "annotations"]
        };
        query
            .with(|q| q.get("tab"))
            .filter(|value| allowed.contains(&value.as_str()))
            .unwrap_or_else(|| allowed[0].to_string())
    });
    let measure_index = Signal::derive(move || {
        query
            .with(|q| q.get("m"))
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0)
    });
    let requested_type = Signal::derive(move || query.with(|q| q.get("type")));
    let saved_id = Signal::derive(move || query.with(|q| q.get("saved")));

    let set = Callback::new(move |patch: Vec<(&'static str, Option<String>)>| {
        let mut pairs: Vec<(String, String)> = Vec::new();
        query.with_untracked(|q| {
            for key in [
                "range",
                "start",
                "end",
                "res",
                "segment",
                "filters",
                "sel",
                "env",
                "cmp",
                "type",
                "m",
                "tab",
                "saved",
                "environment",
            ] {
                if let Some(value) = q.get(key) {
                    pairs.push((key.to_string(), value));
                }
            }
        });
        for (key, value) in patch {
            pairs.retain(|(existing, _)| existing.as_str() != key);
            if let Some(value) = value {
                if !value.is_empty() {
                    pairs.push((key.to_string(), value));
                }
            }
        }
        let mut url = format!("/projects/{}/charts/{}", project.get_untracked(), def.name);
        if !pairs.is_empty() {
            url.push('?');
            url.push_str(
                &pairs
                    .iter()
                    .map(|(key, value)| format!("{key}={}", encode_uri_component(value)))
                    .collect::<Vec<_>>()
                    .join("&"),
            );
        }
        goto.set(Some(url));
    });

    let chart_query = Signal::derive(move || {
        let mut params: Vec<(String, String)> = vec![
            ("resolution".into(), resolution.get()),
            ("start_date".into(), start.get()),
            ("end_date".into(), end.get()),
            ("environment".into(), env.get()),
        ];
        let segment = segment.get();
        if !segment.is_empty() {
            params.push(("segment".into(), segment));
            params.push(("limit_num_segments".into(), "5".into()));
        }
        let filters = filters.get();
        if filters != "[]" {
            params.push(("filters".into(), filters));
        }
        let selectors = selectors.get();
        if selectors != "{}" {
            params.push(("selectors".into(), selectors));
        }
        params
            .iter()
            .map(|(key, value)| format!("{key}={}", encode_uri_component(value)))
            .collect::<Vec<_>>()
            .join("&")
    });

    let reload = RwSignal::new(0_u32);
    let data = RwSignal::new(None::<ChartData>);
    let error = RwSignal::new(None::<ApiError>);
    let previous = RwSignal::new(None::<ChartData>);
    let options = RwSignal::new(None::<Options>);
    let annotations = RwSignal::new(Vec::<Annotation>::new());
    let saved = RwSignal::new(Vec::<SavedChart>::new());
    let rail_search = RwSignal::new(String::new());
    let saved_name = RwSignal::new(None::<String>);

    Effect::new(move |_| {
        let _ = reload.get();
        let environment = env.get();
        let path = format!(
            "/v2/projects/{}/charts/{}/options",
            project.get_untracked(),
            def.name
        );
        spawn_local(async move {
            if let Ok(answer) =
                api::get_query::<Options>(&path, &[("environment", environment.as_str())]).await
            {
                options.set(Some(answer));
            }
        });
    });

    Effect::new(move |_| {
        let _ = reload.get();
        let environment = env.get();
        let resolution = resolution.get();
        let start = start.get();
        let end = end.get();
        let segment = segment.get();
        let filters = filters.get();
        let selectors = selectors.get();
        let path = format!(
            "/v2/projects/{}/charts/{}",
            project.get_untracked(),
            def.name
        );
        data.set(None);
        error.set(None);
        let mut params: Vec<(String, String)> = vec![
            ("resolution".into(), resolution),
            ("start_date".into(), start),
            ("end_date".into(), end),
            ("environment".into(), environment),
        ];
        if !segment.is_empty() {
            params.push(("segment".into(), segment));
            params.push(("limit_num_segments".into(), "5".into()));
        }
        if filters != "[]" {
            params.push(("filters".into(), filters));
        }
        if selectors != "{}" {
            params.push(("selectors".into(), selectors));
        }
        params.push(("realtime".into(), "false".into()));
        spawn_local(async move {
            let pairs: Vec<(&str, &str)> = params
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .collect();
            match api::get_query::<ChartData>(&path, &pairs).await {
                Ok(answer) => data.set(Some(answer)),
                Err(failure) => error.set(Some(failure)),
            }
        });
    });

    Effect::new(move |_| {
        let _ = reload.get();
        if !compare.get() {
            previous.set(None);
            return;
        }
        let environment = env.get();
        let resolution = resolution.get();
        let start_text = start.get();
        let end_text = end.get();
        let segment = segment.get();
        let filters = filters.get();
        let selectors = selectors.get();
        let start_ms = parse_day(&start_text);
        let end_ms = parse_day(&end_text);
        let span = end_ms - start_ms;
        if span < 0.0 {
            return;
        }
        let path = format!(
            "/v2/projects/{}/charts/{}",
            project.get_untracked(),
            def.name
        );
        let mut params: Vec<(String, String)> = vec![
            ("resolution".into(), resolution),
            ("start_date".into(), iso_day(start_ms - DAY - span)),
            ("end_date".into(), iso_day(start_ms - DAY)),
            ("environment".into(), environment),
        ];
        if !segment.is_empty() {
            params.push(("segment".into(), segment));
            params.push(("limit_num_segments".into(), "5".into()));
        }
        if filters != "[]" {
            params.push(("filters".into(), filters));
        }
        if selectors != "{}" {
            params.push(("selectors".into(), selectors));
        }
        params.push(("realtime".into(), "false".into()));
        spawn_local(async move {
            let pairs: Vec<(&str, &str)> = params
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .collect();
            if let Ok(answer) = api::get_query::<ChartData>(&path, &pairs).await {
                previous.set(Some(answer));
            }
        });
    });

    Effect::new(move |_| {
        let _ = reload.get();
        let start = start.get();
        let end = end.get();
        let path = format!("/v2/projects/{}/chart_annotations", project.get_untracked());
        spawn_local(async move {
            if let Ok(answer) = api::get_query::<AnnotationList>(
                &path,
                &[("start_date", start.as_str()), ("end_date", end.as_str())],
            )
            .await
            {
                annotations.set(answer.items);
            }
        });
    });

    Effect::new(move |_| {
        let path = format!(
            "/v2/projects/{}/saved_charts?limit=200",
            project.get_untracked()
        );
        spawn_local(async move {
            if let Ok(answer) = api::get::<SavedList>(&path).await {
                saved.set(answer.items);
            }
        });
    });

    Effect::new(move |_| {
        let Some(id) = saved_id.get() else {
            saved_name.set(None);
            return;
        };
        let found = saved
            .get()
            .into_iter()
            .find(|chart| chart.id == id)
            .map(|chart| chart.name);
        saved_name.set(found);
    });

    let display_name = def.display_name;
    let description = def.description;
    let crumbs = view! {
        <>
            <a href=format!("/projects/{project_for_shell}/charts")>"Charts"</a>
            <span class="crumb-sep">"/"</span>
            <b>{display_name}</b>
        </>
    }
    .into_any();

    view! {
        <Shell title=format!("{display_name} · Charts") project_id=project_for_shell crumbs=crumbs>
            <div class="charts">
                <aside class="crail" aria-label="Charts">
                    <div class="crail-s">
                        <Icon name="search" />
                        <input aria-label="Search charts" placeholder="Search charts" prop:value=move || rail_search.get() on:input=move |event| rail_search.set(event_target_value(&event)) />
                    </div>
                    <nav data-scroll="x">
                        {move || {
                            let needle = rail_search.get().trim().to_lowercase();
                            let active = chart_name.clone();
                            let project = project_for_rail.clone();
                            let saved_items = saved.get().into_iter().filter(|chart| needle.is_empty() || chart.name.to_lowercase().contains(&needle)).collect::<Vec<_>>();
                            let saved_group = (!saved_items.is_empty()).then(|| view! {
                                <div class="crail-g" aria-label="Saved charts">
                                    <div class="label">"Saved"</div>
                                    {saved_items.into_iter().map(|chart| {
                                        let on = saved_id.get().as_deref() == Some(chart.id.as_str());
                                        view! {
                                            <span class=if on { "crail-i crail-sv on" } else { "crail-i crail-sv" }>
                                                <a href=format!("/projects/{project}/charts/{active}?saved={}", chart.id) aria-current=on.then_some("page")>{chart.name.clone()}</a>
                                                <button type="button" class="ib" aria-label=format!("Remove saved chart {}", chart.name)><Icon name="close" /></button>
                                            </span>
                                        }
                                    }).collect_view()}
                                </div>
                            });
                            let groups = GROUPS.iter().map(|(group_id, group_name)| {
                                let list = CHARTS.iter().filter(|chart| chart.group == *group_id && chart.in_rail && (needle.is_empty() || chart.display_name.to_lowercase().contains(&needle))).collect::<Vec<_>>();
                                (!list.is_empty()).then(|| {
                                    let project = project_for_rail.clone();
                                    let active = chart_name.clone();
                                    view! {
                                        <div class="crail-g">
                                            <div class="label">{*group_name}</div>
                                            {list.iter().map(|chart| {
                                                let on = chart.name == active;
                                                view! {
                                                    <a
                                                        href=format!("/projects/{project}/charts/{}", chart.name)
                                                        class=if on { "crail-i on" } else { "crail-i" }
                                                        aria-current=on.then_some("page")
                                                    >{chart.display_name}</a>
                                                }
                                            }).collect_view()}
                                        </div>
                                    }
                                })
                            }).collect_view();
                            view! { <>{saved_group}{groups}</> }
                        }}
                    </nav>
                </aside>
                <div class="page cpage">
                    <div class="head">
                        <div>
                            <h1>{move || saved_name.get().unwrap_or_else(|| display_name.to_string())}</h1>
                            <p>
                                {move || saved_name.get().map(|_| view! { <><span class="tag muted">"Saved"</span> " " {display_name} ". "</> })}
                                {description}
                            </p>
                        </div>
                        <div class="actions">
                            {(!cohort_table).then(|| view! {
                                <button type="button" role="switch" aria-checked=move || compare.get().to_string() class="sw" on:click=move |_| set.run(vec![("cmp", (!compare.get_untracked()).then(|| "1".to_string()))])>
                                    <i></i>"Compare to previous period"
                                </button>
                            })}
                            <button type="button" role="switch" aria-checked=move || (env.get() == "sandbox").to_string() class="sw" on:click=move |_| {
                                let sandbox = env.get_untracked() == "sandbox";
                                set.run(vec![("env", (!sandbox).then(|| "sandbox".to_string())), ("environment", None)]);
                            }>
                                <i></i>"Sandbox data"
                            </button>
                            <button type="button" class="btn btn-line" on:click=move |_| reload.update(|n| *n += 1)>
                                <Icon name="refresh" />
                                "Refresh"
                            </button>
                            <button type="button" class="btn btn-line" on:click=move |_| {}><Icon name="plus" />"Save"</button>
                            <button type="button" class="btn btn-line" on:click=move |_| goto.set(Some(format!("/projects/{project_for_controls}/ai")))>
                                <Icon name="spark" class="i gold" />
                                "Ask AI"
                            </button>
                            <Menu label="More chart actions".to_string() items=vec![
                                MenuItem { disabled: true, hint: Some("Export opens in a later block"), ..MenuItem::action("Export CSV", "download", Callback::new(|_| ())) },
                                MenuItem::action("Share preview", "link", Callback::new(|_| ())),
                            ] />
                        </div>
                    </div>
                    <div class="ctools" role="group" aria-label="Chart controls">
                        <div class="seg" role="group" aria-label="Date range">
                            {RANGES.iter().map(|(value, label, _)| {
                                let value = *value;
                                view! {
                                    <button
                                        type="button"
                                        aria-pressed=move || (range.get() == value).to_string()
                                        on:click=move |_| {
                                            let default = if cohort_table { "12m" } else { "30d" };
                                            let custom = value == "custom";
                                            set.run(vec![
                                                ("range", (value != default).then(|| value.to_string())),
                                                ("start", custom.then(|| start.get_untracked())),
                                                ("end", custom.then(|| end.get_untracked())),
                                                ("res", None),
                                            ]);
                                        }
                                    >{*label}</button>
                                }
                            }).collect_view()}
                        </div>
                        <select class="select sm" aria-label="Resolution" prop:value=move || resolution.get() on:change=move |event| set.run(vec![("res", Some(event_target_value(&event)))])>
                            {RESOLUTIONS.iter().map(|(value, label)| view! { <option value=*value>{*label}</option> }).collect_view()}
                        </select>
                        {move || {
                            if cohort_table {
                                return ().into_any();
                            }
                            let body = data.get();
                            let segmented = body.as_ref().map(|body| body.segments.is_some()).unwrap_or(false);
                            let series_count = body
                                .as_ref()
                                .map(|body| {
                                    if let Some(segments) = &body.segments {
                                        segments.iter().filter(|segment| !segment.is_total.unwrap_or(false)).count()
                                    } else {
                                        let groups = measure_groups(&body.measures, false);
                                        groups.get(measure_index.get()).map(|group| group.len()).unwrap_or(1)
                                    }
                                })
                                .unwrap_or(1);
                            let kind = chart_type_for(def.display_type, requested_type.get().as_deref(), series_count, segmented);
                            let default_kind = default_chart_type(def.display_type, segmented);
                            view! {
                                <select
                                    class="select sm ctype"
                                    aria-label="Chart type"
                                    prop:value=kind.to_string()
                                    title=(series_count < 2).then_some("Segment the chart to stack it")
                                    on:change=move |event| {
                                        let chosen = event_target_value(&event);
                                        set.run(vec![("type", (chosen != default_kind).then_some(chosen))]);
                                    }
                                >
                                    {CHART_TYPES.iter().map(|(value, label)| {
                                        let disabled = is_stacked_type(value) && series_count < 2;
                                        view! { <option value=*value disabled=disabled>{*label}</option> }
                                    }).collect_view()}
                                </select>
                            }.into_any()
                        }}
                        <FilterMenu options=options value=filters set=set />
                        {move || {
                            if !def.segmentable {
                                return ().into_any();
                            }
                            let segments = options.get().map(|options| options.segments).unwrap_or_default();
                            if segments.is_empty() {
                                return ().into_any();
                            }
                            let mut groups: Vec<String> = Vec::new();
                            for segment in &segments {
                                let group = segment.group_display_name.clone().unwrap_or_default();
                                if !groups.contains(&group) {
                                    groups.push(group);
                                }
                            }
                            view! {
                                <select class="select sm" aria-label="Segment" prop:value=move || segment.get() on:change=move |event| {
                                    let chosen = event_target_value(&event);
                                    set.run(vec![("segment", (!chosen.is_empty()).then_some(chosen))]);
                                }>
                                    <option value="">"No segment"</option>
                                    {groups.into_iter().map(|group| {
                                        let label = if group.is_empty() { "Segments".to_string() } else { group.clone() };
                                        view! {
                                            <optgroup label=label>
                                                {segments.iter().filter(|segment| segment.group_display_name.clone().unwrap_or_default() == group).map(|segment| view! {
                                                    <option value=segment.id.clone()>{format!("By {}", segment.display_name.to_lowercase())}</option>
                                                }).collect_view()}
                                            </optgroup>
                                        }
                                    }).collect_view()}
                                </select>
                            }.into_any()
                        }}
                        {move || {
                            let values = options.get().and_then(|options| options.user_selectors).unwrap_or_default();
                            let mut entries = values.into_iter().collect::<Vec<_>>();
                            entries.sort_by(|a, b| a.0.cmp(&b.0));
                            entries.into_iter().map(|(id, selector)| {
                                let current = selectors_value(&selectors.get(), &id).unwrap_or_else(|| selector.default.clone());
                                view! {
                                    <select class="select sm" aria-label=selector.display_name.clone() prop:value=current.clone() on:change=move |event| {
                                        let chosen = event_target_value(&event);
                                        let mut map: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&selectors.get_untracked()).unwrap_or_default();
                                        map.insert(id.clone(), serde_json::Value::String(chosen));
                                        set.run(vec![("sel", Some(serde_json::Value::Object(map).to_string()))]);
                                    }>
                                        {selector.options.iter().map(|option| view! {
                                            <option value=option.id.clone()>{format!("{}: {}", selector.display_name, option.display_name)}</option>
                                        }).collect_view()}
                                    </select>
                                }
                            }).collect_view()
                        }}
                    </div>
                    {move || {
                        let list = parse_filters(&filters.get());
                        if list.is_empty() {
                            return ().into_any();
                        }
                        let dimensions = options.get().map(|options| options.filters).unwrap_or_default();
                        view! {
                            <div class="chips" aria-label="Active filters">
                                {list.into_iter().map(|(name, values)| {
                                    let dimension = dimensions.iter().find(|dimension| dimension.id == name);
                                    let label = dimension.map(|dimension| dimension.display_name.clone()).unwrap_or_else(|| name.clone());
                                    let names = values.iter().map(|value| {
                                        dimension
                                            .and_then(|dimension| dimension.options.iter().find(|option| option.id == *value))
                                            .map(|option| option.display_name.clone())
                                            .unwrap_or_else(|| if value.is_empty() { "Unknown".to_string() } else { value.clone() })
                                    }).collect::<Vec<_>>().join(", ");
                                    let rest = parse_filters(&filters.get_untracked())
                                        .into_iter()
                                        .filter(|(candidate, _)| *candidate != name)
                                        .map(|(candidate, values)| serde_json::json!({ "name": candidate, "values": values }))
                                        .collect::<Vec<_>>();
                                    let next = if rest.is_empty() {
                                        None
                                    } else {
                                        Some(serde_json::to_string(&rest).unwrap_or_else(|_| "[]".into()))
                                    };
                                    let aria = format!("Remove {label} filter");
                                    view! {
                                        <span class="chip">
                                            {format!("{label}: {names}")}
                                            <button type="button" aria-label=aria on:click=move |_| {
                                                let next = next.clone();
                                                set.run(vec![("filters", next)]);
                                            }>
                                                <Icon name="close" />
                                            </button>
                                        </span>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_any()
                    }}
                    {move || (env.get() == "sandbox").then(|| view! {
                        <div class="banner">
                            <Tag tone="info">"Sandbox"</Tag>
                            <span>"Showing sandbox and Test Store purchases only. Customer counts include every customer."</span>
                        </div>
                    })}
                    {move || {
                        if let Some(failure) = error.get() {
                            return view! {
                                <div class="banner err" role="alert">
                                    <span style="flex:1">"Could not load the chart: " {failure.message} "."</span>
                                    <button type="button" class="btn btn-line" on:click=move |_| reload.update(|n| *n += 1)>"Retry"</button>
                                </div>
                            }.into_any();
                        }
                        let Some(body) = data.get() else {
                            return view! {
                                <section class="panel cpanel" aria-busy="true"><div class="sk" style="height:300px;margin:16px"></div></section>
                            }.into_any();
                        };
                        if body.periods.is_some() {
                            return cohort_view(&body, def.name, tab, set, &project_for_chart, &chart_query.get(), &annotations.get());
                        }
                        let previous_body = previous.get();
                        let compare_values = compare.get().then_some(previous_body.as_ref()).flatten().map(|prev| compare_at(prev, &body, measure_index.get()));
                        series_view(
                            def,
                            &body,
                            previous_body.as_ref(),
                            compare_values,
                            measure_index.get(),
                            requested_type.get(),
                            tab,
                            &annotations.get(),
                            set,
                            &project_for_chart,
                            cohort_table,
                            &chart_query.get(),
                        )
                    }}
                    {(def.name == "app_store_save_outcomes").then(|| view! {
                        <p class="fn">"FullRevenue does not use Apple's Retention Messaging API yet, so this chart stays at zero."</p>
                    })}
                    {move || data.get().map(|body| view! {
                        <p class="fn">
                            {"Computed "}{format_time(body.last_computed_at)}{" · "}
                            <a class="ul" href=format!("https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/charts.md#{}", def.name) target="_blank" rel="noreferrer">{"How "}{def.display_name}{" is calculated →"}</a>
                        </p>
                    })}
                </div>
            </div>
        </Shell>
    }
    .into_any()
}

fn selectors_value(json: &str, id: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()?
        .get(id)?
        .as_str()
        .map(str::to_string)
}

#[allow(clippy::too_many_arguments)]
fn series_view(
    def: &'static ChartDef,
    body: &ChartData,
    previous: Option<&ChartData>,
    compare_values: Option<Vec<Option<f64>>>,
    measure_index: usize,
    requested: Option<String>,
    tab: Signal<String>,
    annotations: &[Annotation],
    set: Callback<Vec<(&'static str, Option<String>)>>,
    project_id: &str,
    _cohort_table: bool,
    query: &str,
) -> AnyView {
    let segmented = body.segments.is_some();
    let groups = measure_groups(&body.measures, segmented);
    let gi = if measure_index < groups.len() {
        measure_index
    } else {
        0
    };
    let group = groups.get(gi).cloned().unwrap_or_default();
    let selected_measure = group.first().copied().unwrap_or(0);
    let currency = if body.yaxis_currency.is_empty() {
        "USD".to_string()
    } else {
        body.yaxis_currency.clone()
    };
    let unit = body
        .measures
        .get(selected_measure)
        .map(|measure| measure.unit.clone())
        .unwrap_or_else(|| "#".to_string());
    let precision = body
        .measures
        .get(selected_measure)
        .map(|measure| measure.decimal_precision)
        .unwrap_or(2.0);
    let plot_format = formatter(&unit, &currency, precision);
    let tick_format = tick_formatter(&unit, &currency);

    let mut starts = body
        .values
        .iter()
        .map(|value| value.cohort as i64)
        .collect::<Vec<_>>();
    starts.sort_unstable();
    starts.dedup();
    let lookup: ValueMap = body
        .values
        .iter()
        .map(|value| {
            (
                value_key(
                    value.cohort as i64,
                    value.segment,
                    value.measure,
                    value.period,
                ),
                value.value,
            )
        })
        .collect();
    let incomplete: HashMap<i64, bool> = body
        .values
        .iter()
        .filter(|value| value.incomplete.unwrap_or(false))
        .map(|value| (value.cohort as i64, true))
        .collect();
    let at = |segment: Option<i64>, measure: usize| -> Vec<Option<f64>> {
        starts
            .iter()
            .map(|cohort| {
                lookup
                    .get(&value_key(*cohort, segment, Some(measure as i64), None))
                    .copied()
                    .flatten()
            })
            .collect()
    };

    let periods: Vec<Period> = starts
        .iter()
        .map(|cohort| {
            let (label, long) = period_labels(*cohort as f64 * 1000.0, &body.resolution);
            Period {
                start: *cohort as f64 * 1000.0,
                label,
                long,
                incomplete: incomplete.contains_key(cohort),
            }
        })
        .collect();
    let series: Vec<Series> = if segmented {
        body.segments
            .as_ref()
            .map(|segments| {
                segments
                    .iter()
                    .enumerate()
                    .filter(|(_, segment)| !segment.is_total.unwrap_or(false))
                    .map(|(index, segment)| Series {
                        label: segment.display_name.clone(),
                        values: at(Some(index as i64), selected_measure),
                        other: segment.is_other.unwrap_or(false),
                    })
                    .collect()
            })
            .unwrap_or_default()
    } else {
        group
            .iter()
            .map(|index| Series {
                label: body.measures[*index].display_name.clone(),
                values: at(None, *index),
                other: false,
            })
            .collect()
    };
    let kind = chart_type_for(
        &body.display_type,
        requested.as_deref(),
        series.len(),
        segmented,
    );
    let one_at_a_time = groups.len() > 1;
    let integer = unit == "#"
        && series.iter().all(|line| {
            line.values
                .iter()
                .all(|value| value.map(|value| value.fract() == 0.0).unwrap_or(true))
        });
    let total = &body.summary.total;
    let average = &body.summary.average;

    let measure_picker = one_at_a_time.then(|| {
        view! {
            <div class="cmeasure">
                <div class="seg" role="group" aria-label="Measure">
                    {groups.iter().enumerate().map(|(index, group)| {
                        view! {
                            <button type="button" aria-pressed=(index == gi).to_string() on:click=move |_| {
                                set.run(vec![("m", (index > 0).then(|| index.to_string()))]);
                            }>{group_label(&body.measures, group)}</button>
                        }
                    }).collect_view()}
                </div>
            </div>
        }
    });

    let total_seg = if segmented {
        body.segments
            .as_ref()
            .and_then(|segments| {
                segments
                    .iter()
                    .position(|segment| segment.is_total.unwrap_or(false))
            })
            .map(|index| index as i64)
    } else {
        None
    };

    let cards = body
        .measures
        .iter()
        .filter(|measure| measure.tabulable)
        .take(4)
        .map(|measure| {
            let index = body
                .measures
                .iter()
                .position(|candidate| candidate.id == measure.id)
                .unwrap_or(0);
            let kind = if def.shape == "stock" {
                "latest"
            } else if total.contains_key(&measure.display_name) && measure.unit != "%" {
                "total"
            } else {
                "average"
            };
            let value = if kind == "latest" {
                at(total_seg, index).into_iter().rev().flatten().next()
            } else if kind == "total" {
                total.get(&measure.display_name).copied().flatten()
            } else {
                average.get(&measure.display_name).copied().flatten()
            };
            let format = formatter(&measure.unit, &currency, measure.decimal_precision);
            let previous_stat = previous.map(|prev| {
                let position = prev
                    .measures
                    .iter()
                    .position(|candidate| candidate.id == measure.id)?;
                if kind == "latest" {
                    compare_at(prev, body, position)
                        .into_iter()
                        .rev()
                        .flatten()
                        .next()
                } else if kind == "total" {
                    prev.summary
                        .total
                        .get(&measure.display_name)
                        .copied()
                        .flatten()
                } else {
                    prev.summary
                        .average
                        .get(&measure.display_name)
                        .copied()
                        .flatten()
                }
            });
            let delta = previous_stat.flatten().and_then(|previous_value| {
                value.and_then(|value| {
                    (previous_value != 0.0)
                        .then(|| (value - previous_value) / previous_value.abs() * 100.0)
                })
            });
            let delta_text = delta
                .map(|delta| format!("{}{:.1}%", if delta >= 0.0 { "+" } else { "" }, delta))
                .unwrap_or_else(|| "—".to_string());
            let delta_class = delta
                .map(|delta| if delta >= 0.0 { "up" } else { "down" })
                .unwrap_or("subtle");
            view! {
                <div>
                    <span class="label">{format!("{} · {kind}", measure.display_name)}</span>
                    <b>{format(value)}</b>
                    {previous.map(|_| view! {
                        <span class="cdelta" data-testid="compare-delta">
                            <span class=delta_class>{delta_text}</span>
                            " vs " {format(previous_stat.flatten())}
                        </span>
                    })}
                </div>
            }
        })
        .collect_view();

    let rows = if segmented {
        body.segments
            .as_ref()
            .map(|segments| {
                segments
                    .iter()
                    .enumerate()
                    .map(|(index, segment)| {
                        let values = at(Some(index as i64), selected_measure);
                        let color = (!segment.is_total.unwrap_or(false))
                            .then(|| series_color(index, segment.is_other.unwrap_or(false)));
                        let format = plot_format.clone();
                        let values = values
                            .iter()
                            .enumerate()
                            .map(|(position, value)| {
                                let class = if periods
                                    .get(position)
                                    .map(|period| period.incomplete)
                                    .unwrap_or(false)
                                {
                                    "amt inc"
                                } else {
                                    "amt"
                                };
                                view! { <td class=class>{format(*value)}</td> }
                            })
                            .collect_view();
                        view! {
                            <tr>
                                <th scope="row">
                                    {color.map(|color| view! { <i class="key" style=format!("background:{color}")></i> })}
                                    {segment.display_name.clone()}
                                </th>
                                {values}
                            </tr>
                        }
                        .into_any()
                    })
                    .collect_view()
            })
            .unwrap_or_default()
    } else {
        body.measures
            .iter()
            .enumerate()
            .map(|(index, measure)| {
                let values = at(None, index);
                let format = formatter(&measure.unit, &currency, measure.decimal_precision);
                let color = (series.len() > 1)
                    .then(|| {
                        group
                            .iter()
                            .position(|group_index| *group_index == index)
                    })
                    .flatten()
                    .map(|position| series_color(position, series[position].other));
                let cells = values
                    .iter()
                    .enumerate()
                    .map(|(position, value)| {
                        let class = if periods
                            .get(position)
                            .map(|period| period.incomplete)
                            .unwrap_or(false)
                        {
                            "amt inc"
                        } else {
                            "amt"
                        };
                        view! { <td class=class>{format(*value)}</td> }
                    })
                    .collect_view();
                view! {
                    <tr>
                        <th scope="row">
                            {color.map(|color| view! { <i class="key" style=format!("background:{color}")></i> })}
                            {measure.display_name.clone()}
                        </th>
                        {cells}
                    </tr>
                }
                .into_any()
            })
            .collect_view()
    };

    let period_headers = periods
        .iter()
        .map(|period| view! { <th scope="col" class="amt" title=period.long.clone()>{period.label.clone()}{period.incomplete.then_some("*")}</th> })
        .collect_view();
    let compare_row = compare_values.as_ref().map(|values| {
        view! {
            <tr class="cprev">
                <th scope="row">"Previous period"</th>
                {values.iter().map(|value| view! { <td class="amt subtle">{plot_format(*value)}</td> }).collect_view()}
            </tr>
        }
    });
    let any_incomplete = periods.iter().any(|period| period.incomplete);
    let compare_legend = (compare_values.is_some() && kind != "percent_column").then(|| {
        view! {
            <ul class="legend" aria-label="Comparison">
                <li>
                    <i style="background:transparent;border:1px dashed var(--fg-3)"></i>
                    "Previous period · " {body.measures.get(selected_measure).map(|measure| measure.display_name.clone()).unwrap_or_default()}
                </li>
            </ul>
        }
    });
    let tabs = tabs_bar(tab, annotations.len(), set, false);
    let tab_value = tab.get();
    let body_view = if tab_value == "customers" {
        customers_tab(project_id, def.name, body, query)
    } else if tab_value == "annotations" {
        annotations_tab(annotations)
    } else {
        view! {
            <>
                <div class="tbl ctable" data-scroll="x">
                    <table class="compact">
                        <thead>
                            <tr>
                                <th scope="col">{if segmented { body.measures.get(selected_measure).map(|measure| measure.display_name.clone()).unwrap_or_default() } else { "Measure".to_string() }}</th>
                                {period_headers}
                            </tr>
                        </thead>
                        <tbody>{rows}{compare_row}</tbody>
                    </table>
                </div>
                {any_incomplete.then(|| view! {
                    <div class="pfoot"><span>"* Incomplete period: the data can still change."</span></div>
                })}
            </>
        }
        .into_any()
    };

    let display = def.display_name;
    let series_labels = series
        .iter()
        .map(|line| line.label.clone())
        .collect::<Vec<_>>()
        .join(", ");
    view! {
        <section class="panel cpanel" aria-label=format!("{display} chart")>
            {measure_picker}
            <div class="cstats">{cards}</div>
            <Legend series=series.clone() />
            {compare_legend}
            <Plot
                periods=periods
                series=series
                kind=kind.to_string()
                integer=integer
                format=Callback::new(move |value: Option<f64>| plot_format(value))
                format_tick=Callback::new(move |value: f64| tick_format(value))
                aria_label=format!("{display}: {series_labels} by {}, drawn as {}. Values are in the table below.", body.resolution, chart_type_label(kind).to_lowercase())
                compare=compare_values
                can_select=true
            />
            {tabs}
            {body_view}
        </section>
    }
    .into_any()
}

fn compare_at(previous: &ChartData, body: &ChartData, measure: usize) -> Vec<Option<f64>> {
    let mut starts = body
        .values
        .iter()
        .map(|value| value.cohort as i64)
        .collect::<Vec<_>>();
    starts.sort_unstable();
    starts.dedup();
    let mut prev_starts = previous
        .values
        .iter()
        .map(|value| value.cohort as i64)
        .collect::<Vec<_>>();
    prev_starts.sort_unstable();
    prev_starts.dedup();
    let lookup: ValueMap = previous
        .values
        .iter()
        .map(|value| {
            (
                value_key(
                    value.cohort as i64,
                    value.segment,
                    value.measure,
                    value.period,
                ),
                value.value,
            )
        })
        .collect();
    starts
        .iter()
        .enumerate()
        .map(|(index, _)| {
            let cohort = prev_starts.get(index)?;
            if let Some(segments) = &previous.segments {
                if let Some(total) = segments
                    .iter()
                    .position(|segment| segment.is_total.unwrap_or(false))
                {
                    return lookup
                        .get(&value_key(
                            *cohort,
                            Some(total as i64),
                            Some(measure as i64),
                            None,
                        ))
                        .copied()
                        .flatten();
                }
                let values = (0..segments.len())
                    .filter_map(|segment| {
                        lookup
                            .get(&value_key(
                                *cohort,
                                Some(segment as i64),
                                Some(measure as i64),
                                None,
                            ))
                            .copied()
                            .flatten()
                    })
                    .collect::<Vec<_>>();
                return (!values.is_empty()).then(|| values.iter().sum());
            }
            lookup
                .get(&value_key(*cohort, None, Some(measure as i64), None))
                .copied()
                .flatten()
        })
        .collect()
}

fn format_time(ms: f64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    let hours = date.get_hours();
    let hour = if hours.is_multiple_of(12) {
        12
    } else {
        hours % 12
    };
    let suffix = if hours < 12 { "AM" } else { "PM" };
    format!("{hour:02}:{:02} {suffix}", date.get_minutes())
}

fn tabs_bar(
    tab: Signal<String>,
    annotation_count: usize,
    set: Callback<Vec<(&'static str, Option<String>)>>,
    cohort_table: bool,
) -> AnyView {
    let mut entries: Vec<(&'static str, String)> = Vec::new();
    if !cohort_table {
        entries.push(("summary", "Summary".to_string()));
    }
    entries.push(("customers", "Customers".to_string()));
    entries.push((
        "annotations",
        format!(
            "Annotations{}",
            if annotation_count > 0 {
                format!(" ({annotation_count})")
            } else {
                String::new()
            }
        ),
    ));
    let first = if cohort_table { "customers" } else { "summary" };
    view! {
        <div class="tabs">
            <div role="tablist" aria-label="Chart details">
                {entries.into_iter().map(|(value, label)| {
                    let active = move || tab.get() == value;
                    view! {
                        <button
                            type="button"
                            role="tab"
                            id=format!("ctab-{value}")
                            aria-selected=move || active().to_string()
                            aria-controls=format!("ctab-{value}-panel")
                            tabindex=move || if active() { "0" } else { "-1" }
                            on:click=move |_| set.run(vec![("tab", (value == first).then(|| value.to_string()))])
                        >{label}</button>
                    }
                }).collect_view()}
            </div>
        </div>
    }
    .into_any()
}

#[component]
fn CustomersTab(
    project_id: String,
    chart: String,
    query: String,
    currency: String,
) -> impl IntoView {
    let data = RwSignal::new(None::<ChartCustomers>);
    let error = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0_u32);
    let project_for_load = project_id.clone();
    let chart_for_load = chart.clone();
    let query_for_load = query.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let path = format!("/v2/projects/{project_for_load}/charts/{chart_for_load}/customers?{query_for_load}&limit=100");
        spawn_local(async move {
            match api::get::<ChartCustomers>(&path).await {
                Ok(answer) => data.set(Some(answer)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let format_currency = currency.clone();
    let busy = RwSignal::new(false);
    let export_error = RwSignal::new(None::<String>);
    let project_for_export = project_id.clone();
    let chart_for_export = chart.clone();
    let query_for_export = query.clone();
    let export = move |_| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        export_error.set(None);
        let path = format!("/v2/projects/{project_for_export}/charts/{chart_for_export}/customers?{query_for_export}&format=csv");
        spawn_local(async move {
            if let Err(message) = crate::pages::customers::download_export(&path).await {
                export_error.set(Some(message));
            }
            busy.set(false);
        });
    };
    view! {
        <div class="ctab" aria-busy="false">
            <div class="ctab-h">
                <p class="subtle">
                    "This is a sample of customers contributing to this chart"
                    {move || match data.get() {
                        Some(answer) => {
                            let value = answer.value.as_ref().map(|value| {
                                let display = value.display_name.clone();
                                let over = if answer.sum == "last" { "at the end of the last period" } else { "over the range" };
                                view! { " " {display} " " {over} "." }
                            });
                            let unattributed = answer.value.as_ref().and_then(|value| {
                                if answer.unattributed_value.abs() < 0.005 {
                                    return None;
                                }
                                let format = formatter(&value.unit, &currency, 2.0);
                                let amount = format(Some(answer.unattributed_value));
                                let verb = if value.unit == "$" { "is ad revenue" } else { "comes" };
                                Some(view! {
                                    " " {amount} " of it " {verb} " from app users with no customer record, so no one is listed for it."
                                })
                            });
                            view! {
                                ": "
                                <b class="mono">{fmt::int(answer.items.len() as f64)}</b>
                                " of "
                                <b class="mono">{fmt::int(answer.total_count as f64)}</b>
                                ", most recent first."
                                {value}
                                {unattributed}
                            }
                            .into_any()
                        }
                        None => view! { "." }.into_any(),
                    }}
                </p>
                <button
                    type="button"
                    class="btn btn-line"
                    disabled=move || busy.get() || data.get().map(|answer| answer.total_count == 0).unwrap_or(true)
                    on:click=export
                >
                    <Icon name="download" />
                    {move || if busy.get() { "Exporting…" } else { "Export all" }}
                </button>
            </div>
            {move || error.get().map(|message| view! {
                <div class="banner err" role="alert">
                    <span style="flex:1">"Could not load the customers: "{message}"."</span>
                    <button type="button" class="btn btn-line" on:click=move |_| reload.update(|n| *n += 1)>"Retry"</button>
                </div>
            })}
            {move || export_error.get().map(|message| view! {
                <div class="banner err" role="alert">{message}</div>
            })}
            {move || match data.get() {
                None => view! { <div class="sk" style="height:160px;margin:16px"></div> }.into_any(),
                Some(answer) if answer.items.is_empty() => view! {
                    <p class="ctab-empty">"No customers contribute to this chart in this range."</p>
                }.into_any(),
                Some(answer) => {
                    let value = answer.value.as_ref().map(|value| value.display_name.clone());
                    let format = answer.value.as_ref().map(|value| formatter(&value.unit, &format_currency, 2.0));
                    let segment = answer.segment.is_some();
                    let date_label = answer.date_label.clone();
                    let rows = answer.items.iter().map(|customer| {
                        let (label, tone) = customer_status(&customer.status);
                        view! {
                            <tr>
                                <td class="mono">
                                    {match &customer.app_user_id {
                                        Some(id) => view! {
                                            <a class="ul" href=format!("/projects/{project_id}/customers/{}", encode_uri_component(id))>{id.clone()}</a>
                                        }.into_any(),
                                        None => customer.customer_id.clone().into_any(),
                                    }}
                                </td>
                                <td><span class=format!("tag {tone}")>{label}</span></td>
                                <td>{customer.store.as_ref().map(|store| fmt::store_label(store)).unwrap_or_else(|| "—".to_string())}</td>
                                <td class="mono">{customer.product_id.clone().unwrap_or_else(|| "—".to_string())}</td>
                                <td title=iso_at(customer.contributed_at)>{fmt::date(customer.contributed_at)}</td>
                                {format.as_ref().map(|format| view! { <td class="amt">{format(Some(customer.value))}</td> })}
                                {segment.then(|| view! { <td>{customer.segment.clone().unwrap_or_default()}</td> })}
                            </tr>
                        }
                    }).collect_view();
                    view! {
                        <div class="tbl">
                            <table class="compact" aria-label="Customers contributing to this chart">
                                <thead>
                                    <tr>
                                        <th scope="col">"App User ID"</th>
                                        <th scope="col">"Status"</th>
                                        <th scope="col">"Store"</th>
                                        <th scope="col">"Product"</th>
                                        <th scope="col">{date_label}</th>
                                        {value.map(|value| view! { <th scope="col" class="amt">{value}</th> })}
                                        {segment.then(|| view! { <th scope="col">"Segment"</th> })}
                                    </tr>
                                </thead>
                                <tbody>{rows}</tbody>
                            </table>
                        </div>
                    }.into_any()
                }
            }}
        </div>
    }
}

fn customer_status(status: &str) -> (&'static str, &'static str) {
    match status {
        "active" => ("Active", "up"),
        "trialing" => ("Trial", "info"),
        "grace_period" => ("Grace period", "down"),
        "billing_issue" => ("Billing issue", "down"),
        "expired" => ("Expired", "muted"),
        _ => ("No subscription", "muted"),
    }
}

fn iso_at(ms: f64) -> String {
    js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms))
        .to_iso_string()
        .into()
}

fn customers_tab(project_id: &str, chart: &str, body: &ChartData, query: &str) -> AnyView {
    let currency = if body.yaxis_currency.is_empty() {
        "USD".to_string()
    } else {
        body.yaxis_currency.clone()
    };
    view! {
        <CustomersTab project_id=project_id.to_string() chart=chart.to_string() query=query.to_string() currency=currency />
    }
    .into_any()
    .into_any()
    .into_any()
}

fn annotations_tab(annotations: &[Annotation]) -> AnyView {
    if annotations.is_empty() {
        return view! {
            <div class="ctab">
                <div class="ctab-h">
                    <p class="subtle">"Annotations mark events and milestones on every chart of this project."</p>
                </div>
                <p class="ctab-empty">"No annotations in this range yet."</p>
            </div>
        }
        .into_any();
    }
    view! {
        <div class="ctab">
            <ul class="alist" aria-label="Annotations">
                {annotations.iter().map(|annotation| view! {
                    <li>
                        <i class="amark" aria-hidden="true"></i>
                        <div class="atext"><b>{annotation.title.clone()}</b><span class="subtle mono">{annotation.start_date.clone()}</span></div>
                    </li>
                }).collect_view()}
            </ul>
        </div>
    }
    .into_any()
}

fn cohort_view(
    body: &ChartData,
    chart: &str,
    tab: Signal<String>,
    set: Callback<Vec<(&'static str, Option<String>)>>,
    project_id: &str,
    query: &str,
    annotations: &[Annotation],
) -> AnyView {
    let periods = body.periods.clone().unwrap_or_default();
    let mut cohorts = body
        .values
        .iter()
        .map(|value| value.cohort as i64)
        .collect::<Vec<_>>();
    cohorts.sort_unstable();
    cohorts.dedup();
    let mut lookup: HashMap<(i64, i64), &ChartValue> = HashMap::new();
    for value in &body.values {
        if let Some(period) = value.period {
            lookup.insert((value.cohort as i64, period), value);
        }
    }
    let max = body
        .values
        .iter()
        .filter(|value| value.period.unwrap_or(0) > 0)
        .filter_map(|value| value.value)
        .fold(0.0_f64, |max, value| max.max(value));
    let predicted = body
        .values
        .iter()
        .any(|value| value.predicted.unwrap_or(false));
    let currency = if body.yaxis_currency.is_empty() {
        "USD".to_string()
    } else {
        body.yaxis_currency.clone()
    };
    let rows = cohorts
        .iter()
        .map(|cohort| {
            let (_, long) = period_labels(*cohort as f64 * 1000.0, &body.resolution);
            view! {
                <tr>
                    <th scope="row">{long}</th>
                    {periods.iter().enumerate().map(|(index, period)| {
                        let cell = lookup.get(&(*cohort, index as i64)).copied();
                        let format = formatter(period.unit.as_deref().unwrap_or("#"), &currency, period.decimal_precision.unwrap_or(2.0));
                        let value = cell.and_then(|cell| cell.value);
                        let shade = if index > 0 && value.is_some() && max > 0.0 {
                            let shade = 0.04 + 0.32 * (value.unwrap_or(0.0) / max);
                            Some(format!("background:color-mix(in srgb, var(--fg) {:.0}%, var(--panel))", shade * 100.0))
                        } else {
                            None
                        };
                        let incomplete = cell.and_then(|cell| cell.incomplete).unwrap_or(false);
                        let predicted = cell.and_then(|cell| cell.predicted).unwrap_or(false);
                        let class = format!("amt{}{}", if incomplete { " inc" } else { "" }, if predicted { " pred" } else { "" });
                        let title = if predicted {
                            Some("Predicted".to_string())
                        } else if incomplete {
                            Some("Incomplete: the cohort has not finished this period".to_string())
                        } else {
                            None
                        };
                        let text = if value.is_some() { format(value) } else { String::new() };
                        view! {
                            <td class=class style=shade title=title>
                                {text}
                            </td>
                        }
                    }).collect_view()}
                </tr>
            }
        })
        .collect_view();
    let headers = periods
        .iter()
        .map(|period| view! { <th scope="col" class="amt">{period.display_name.clone()}</th> })
        .collect_view();
    let tabs = tabs_bar(tab, annotations.len(), set, true);
    let tab_value = tab.get();
    let body_view = if tab_value == "annotations" {
        annotations_tab(annotations)
    } else {
        customers_tab(project_id, chart, body, query)
    };
    view! {
        <section class="panel cpanel" aria-label=format!("{} table", body.display_name)>
            <div class="tbl cohort">
                <table class="compact">
                    <thead><tr><th scope="col">"Cohort"</th>{headers}</tr></thead>
                    <tbody>{rows}</tbody>
                </table>
            </div>
            <div class="pfoot"><span>
                {predicted.then_some("Italic values are predicted. ")}
                "Underlined values are incomplete: the cohort has not finished that period."
            </span></div>
        </section>
        <section class="panel ctabs" aria-label=format!("{} details", body.display_name)>{tabs}{body_view}</section>
    }
    .into_any()
}

fn parse_filters(json: &str) -> Vec<(String, Vec<String>)> {
    serde_json::from_str::<Vec<serde_json::Value>>(json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| {
            let name = entry.get("name")?.as_str()?.to_string();
            let values = entry
                .get("values")?
                .as_array()?
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect::<Vec<_>>();
            Some((name, values))
        })
        .collect()
}

/// A dropdown of filter values for one dimension (multi-select), as a hairline popover.
#[component]
fn FilterMenu(
    options: RwSignal<Option<Options>>,
    value: Signal<String>,
    set: Callback<Vec<(&'static str, Option<String>)>>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let picked = RwSignal::new(String::new());
    let filters = move || parse_filters(&value.get());
    let dimensions = move || {
        options
            .get()
            .map(|options| options.filters)
            .unwrap_or_default()
    };
    let dim = move || {
        let chosen = picked.get();
        let dims = dimensions();
        if dims.iter().any(|option| option.id == chosen) {
            chosen
        } else {
            dims.first()
                .map(|option| option.id.clone())
                .unwrap_or_default()
        }
    };
    let current = move || {
        dimensions()
            .into_iter()
            .find(|option| option.id == dim())
            .unwrap_or_default()
    };
    let selected = move || {
        filters()
            .into_iter()
            .find(|(name, _)| *name == dim())
            .map(|(_, values)| values)
            .unwrap_or_default()
    };
    let toggle = move |id: String| {
        let dimension = dim();
        let mut next = selected();
        if next.contains(&id) {
            next.retain(|value| *value != id);
        } else {
            next.push(id);
        }
        let mut all = filters();
        all.retain(|(name, _)| *name != dimension);
        if !next.is_empty() {
            all.push((dimension, next));
        }
        let json = serde_json::to_string(
            &all.into_iter()
                .map(|(name, values)| serde_json::json!({ "name": name, "values": values }))
                .collect::<Vec<_>>(),
        )
        .unwrap_or_else(|_| "[]".into());
        set.run(vec![("filters", (json != "[]").then_some(json))]);
    };
    let count = move || filters().len();
    view! {
        <div class="fmenu">
            <button type="button" class="btn btn-line" aria-expanded=move || open.get().to_string() aria-haspopup="dialog" on:click=move |_| open.update(|open| *open = !*open)>
                <Icon name="funnels" />
                "Filter"
                {(count() > 0).then(|| format!(" ({})", count()))}
            </button>
            {move || open.get().then(|| {
                let dims = dimensions();
                if dims.is_empty() {
                    return ().into_any();
                }
                let tabs = dims.iter().map(|option| {
                    let id = option.id.clone();
                    let active = id == dim();
                    let marked = filters().iter().any(|(name, _)| *name == id);
                    view! {
                        <button type="button" role="tab" aria-selected=active.to_string() on:click=move |_| picked.set(id.clone())>
                            {option.display_name.clone()}
                            {marked.then(|| view! { <i class="fdot"></i> })}
                        </button>
                    }
                }).collect_view();
                let values = current().options.iter().map(|option| {
                    let id = option.id.clone();
                    let checked = selected().contains(&id);
                    let display = option.display_name.clone();
                    view! {
                        <label class="fval">
                            <input type="checkbox" checked=checked on:change=move |_| toggle(id.clone()) />
                            <span>{display}</span>
                        </label>
                    }
                }).collect_view();
                view! {
                    <div class="fpop" role="dialog" aria-label="Filters" on:keydown=move |event: web_sys::KeyboardEvent| {
                        if event.key() == "Escape" { open.set(false); }
                    }>
                        <div class="fdims" role="tablist" aria-label="Filter by">{tabs}</div>
                        <div class="fvals">{values}</div>
                        <div class="ffoot">
                            <button type="button" class="linkbtn" on:click=move |_| set.run(vec![("filters", None)])>"Clear all"</button>
                            <button type="button" class="btn btn-dark" on:click=move |_| open.set(false)>"Done"</button>
                        </div>
                    </div>
                }.into_any()
            })}
        </div>
    }
}
