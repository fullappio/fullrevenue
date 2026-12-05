//! Benchmarks (/projects/:id/benchmarks), ported from
//! `apps/dashboard/src/pages/analytics/Benchmarks.tsx`: the anonymized-sharing panel and, once
//! sharing is on, the project's own metrics against the peer deciles.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map, use_query_map};
use leptos_router::NavigateOptions;
use std::collections::HashMap;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::Tag;
use crate::fmt;
use crate::pages::ai::start_conversation;
use crate::pages::shell::Shell;
use crate::session::Session;

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct BenchmarkSettings {
    #[serde(default)]
    available: bool,
    #[serde(default)]
    share: bool,
    #[serde(default)]
    category: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Benchmarks {
    #[serde(default)]
    available: bool,
    #[serde(default)]
    settings: Option<BenchmarkSettings>,
    #[serde(default)]
    last_computed_at: Option<f64>,
    #[serde(default)]
    next_run_at: Option<f64>,
    #[serde(default)]
    k_anonymity: Option<f64>,
    #[serde(default)]
    window: Option<Window>,
    #[serde(default)]
    categories: Option<Vec<Category>>,
    #[serde(default)]
    peer_group: Option<PeerGroup>,
    #[serde(default)]
    own_computed_at: Option<f64>,
    #[serde(default)]
    metrics: Option<Vec<MetricRow>>,
    #[serde(default)]
    opportunity: Option<String>,
    #[serde(default)]
    options: Option<BenchmarkOptions>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Window {
    #[serde(default)]
    start_date: String,
    #[serde(default)]
    end_date: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Category {
    #[serde(default)]
    id: String,
    #[serde(default)]
    display_name: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct PeerGroup {
    #[serde(default)]
    category: String,
    #[serde(default)]
    platform: String,
    #[serde(default)]
    country: String,
    #[serde(default)]
    projects: Option<f64>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct BenchmarkOptions {
    #[serde(default)]
    countries: Vec<String>,
    #[serde(default)]
    platforms: Vec<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Peers {
    #[serde(default)]
    p10: Option<f64>,
    #[serde(default)]
    p25: f64,
    #[serde(default)]
    p50: f64,
    #[serde(default)]
    p75: f64,
    #[serde(default)]
    p90: Option<f64>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct MetricRow {
    #[serde(default)]
    metric: String,
    #[serde(default)]
    value: Option<f64>,
    #[serde(default)]
    sample: f64,
    #[serde(default)]
    peers: Option<Peers>,
    #[serde(default)]
    percentile: Option<f64>,
    #[serde(default)]
    standing: Option<String>,
    #[serde(default)]
    definition: MetricDef,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct MetricDef {
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    better: String,
    #[serde(default)]
    min_sample: f64,
    #[serde(default)]
    sample_label: String,
    #[serde(default)]
    chart: Option<MetricChart>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct MetricChart {
    #[serde(default)]
    name: String,
    #[serde(default)]
    selectors: Option<HashMap<String, String>>,
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn platform_label(platform: &str) -> &'static str {
    match platform {
        "ios" => "iOS",
        "android" => "Android",
        _ => "All platforms",
    }
}

fn country_name(code: &str) -> String {
    match code {
        "US" => "United States".to_string(),
        "ES" => "Spain".to_string(),
        "MX" => "Mexico".to_string(),
        "GB" => "United Kingdom".to_string(),
        "CA" => "Canada".to_string(),
        "FR" => "France".to_string(),
        "DE" => "Germany".to_string(),
        "IT" => "Italy".to_string(),
        "BR" => "Brazil".to_string(),
        "JP" => "Japan".to_string(),
        "AU" => "Australia".to_string(),
        other => other.to_string(),
    }
}

fn utc_day(day: &str) -> String {
    let ms = crate::pages::chart_defs::parse_day(day);
    if ms.is_nan() {
        return day.to_string();
    }
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    format!(
        "{} {}, {}",
        MONTHS
            .get(date.get_utc_month() as usize)
            .copied()
            .unwrap_or(""),
        date.get_utc_date(),
        date.get_utc_full_year()
    )
}

fn utc_time(ms: f64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms));
    format!(
        "{} {}, {:02}:{:02} UTC",
        MONTHS
            .get(date.get_utc_month() as usize)
            .copied()
            .unwrap_or(""),
        date.get_utc_date(),
        date.get_utc_hours(),
        date.get_utc_minutes()
    )
}

fn fmt_value(value: Option<f64>, unit: &str) -> String {
    match value {
        None => "—".to_string(),
        Some(value) if unit == "$" => fmt::usd(value),
        Some(value) => format!("{value:.1}%"),
    }
}

fn ordinal(n: f64) -> String {
    let rounded = n.round() as i64;
    let suffix = if (11..=13).contains(&(rounded % 100)) {
        "th"
    } else {
        match rounded % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    };
    format!("{rounded}{suffix}")
}

fn chart_href(project: &str, definition: &MetricDef, window: Option<&Window>) -> Option<String> {
    let chart = definition.chart.as_ref()?;
    let mut query = format!(
        "range=custom&start={}&end={}&res=month",
        window
            .map(|window| window.start_date.clone())
            .unwrap_or_default(),
        window
            .map(|window| window.end_date.clone())
            .unwrap_or_default()
    );
    if let Some(selectors) = chart.selectors.as_ref() {
        query.push_str(&format!(
            "&sel={}",
            fmt::encode_uri_component(&serde_json::to_string(selectors).unwrap_or_default())
        ));
    }
    Some(format!("/projects/{project}/charts/{}?{query}", chart.name))
}

#[component]
pub fn BenchmarksPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    view! { <BenchmarksView project_id=Signal::derive(project) /> }
}

#[component]
fn BenchmarksView(project_id: Signal<String>) -> impl IntoView {
    let query = use_query_map();
    let navigate = use_navigate();
    let category = Signal::derive(move || query.with(|query| query.get("category")));
    let platform = Signal::derive(move || query.with(|query| query.get("platform")));
    let country = Signal::derive(move || query.with(|query| query.get("country")));
    let set = Callback::new({
        let navigate = navigate.clone();
        move |(key, value): (&'static str, Option<String>)| {
            let mut values = [
                ("category", query.with(|query| query.get("category"))),
                ("platform", query.with(|query| query.get("platform"))),
                ("country", query.with(|query| query.get("country"))),
            ];
            if let Some(entry) = values.iter_mut().find(|(name, _)| *name == key) {
                entry.1 = value;
            }
            let search = values
                .into_iter()
                .filter_map(|(key, value)| {
                    value
                        .filter(|value| !value.is_empty())
                        .map(|value| format!("{key}={}", fmt::encode_uri_component(&value)))
                })
                .collect::<Vec<_>>()
                .join("&");
            navigate(
                &format!("?{search}"),
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });
    let data = RwSignal::new(None::<Benchmarks>);
    let error = RwSignal::new(None::<String>);
    let loading = RwSignal::new(true);
    let reload = RwSignal::new(0_u32);
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_id.get();
        if project.is_empty() {
            return;
        }
        let mut params = Vec::new();
        if let Some(category) = category.get() {
            params.push(format!("category={}", fmt::encode_uri_component(&category)));
        }
        if let Some(platform) = platform.get() {
            params.push(format!("platform={}", fmt::encode_uri_component(&platform)));
        }
        if let Some(country) = country.get() {
            params.push(format!("country={}", fmt::encode_uri_component(&country)));
        }
        let suffix = if params.is_empty() {
            String::new()
        } else {
            format!("?{}", params.join("&"))
        };
        loading.set(true);
        spawn_local(async move {
            match api::get::<Benchmarks>(&format!("/v2/projects/{project}/benchmarks{suffix}"))
                .await
            {
                Ok(answer) => {
                    error.set(None);
                    data.set(Some(answer));
                }
                Err(failure) => error.set(Some(failure.message)),
            }
            loading.set(false);
        });
    });
    let ai = RwSignal::new(false);
    let project_for_ai = project_id;
    Effect::new(move |_| {
        let project = project_for_ai.get();
        if project.is_empty() {
            return;
        }
        spawn_local(async move {
            if let Ok(status) =
                api::get::<serde_json::Value>(&format!("/v2/projects/{project}/ai")).await
            {
                ai.set(
                    status
                        .get("available")
                        .and_then(|value| value.as_bool())
                        .unwrap_or(false),
                );
            }
        });
    });
    let project_for_shell = project_id.get_untracked();
    let crumb_view = view! {
        <>
            <b>"Analytics"</b>
            <span class="crumb-sep">"/"</span>
            <b>"Benchmarks"</b>
        </>
    }
    .into_any();
    let project_for_actions = project_for_shell.clone();
    let project_for_panel = project_for_shell.clone();
    let project_for_charts = project_for_shell.clone();
    view! {
        <Shell title="Benchmarks" project_id=project_for_shell crumbs=crumb_view>
            <div class="page">
                {move || {
                    let b = data.get();
                    let share = b.as_ref().map(|b| b.settings.as_ref().map(|settings| settings.share).unwrap_or(false)).unwrap_or(false);
                    let group = b.as_ref().and_then(|b| b.peer_group.clone());
                    let categories = b.as_ref().and_then(|b| b.categories.clone()).unwrap_or_default();
                    let platforms = b.as_ref().and_then(|b| b.options.as_ref()).map(|options| options.platforms.clone()).unwrap_or_else(|| vec!["all".to_string(), "ios".to_string(), "android".to_string()]);
                    let countries = b.as_ref().and_then(|b| b.options.as_ref()).map(|options| options.countries.clone()).unwrap_or_default();
                    let project = project_for_actions.clone();
                    let group_category = group.clone();
                    let group_platform = group.clone();
                    let group_country = group.clone();
                                                                                let panel_project = project_for_panel.clone();
                    view! {
                        <div class="head">
                            <div>
                                <h1>"Benchmarks "<Tag tone="info">"Beta"</Tag></h1>
                                <p>{if share {
                                    b.as_ref().and_then(|b| b.window.as_ref()).map(|window| format!("Your last 12 months ({} to {}) against apps that share anonymized data. Production, USD.", utc_day(&window.start_date), utc_day(&window.end_date))).unwrap_or_else(|| "See how your subscription metrics compare with similar apps.".to_string())
                                } else {
                                    "See how your subscription metrics compare with similar apps.".to_string()
                                }}</p>
                            </div>
                            {share.then(|| view! {
                                <div class="actions">
                                    <select class="select sm" aria-label="Category" prop:value=move || group_category.as_ref().map(|group| group.category.clone()).unwrap_or_default() on:change=move |event| set.run(("category", Some(event_target_value(&event))))>
                                        <option value="all">"All categories"</option>
                                        {categories.iter().map(|category| view! {
                                            <option value=category.id.clone()>{category.display_name.clone()}</option>
                                        }).collect_view()}
                                    </select>
                                    <select class="select sm" aria-label="Platform" prop:value=move || group_platform.as_ref().map(|group| group.platform.clone()).unwrap_or_else(|| "all".to_string()) on:change=move |event| {
                                        let value = event_target_value(&event);
                                        set.run(("platform", (value != "all").then_some(value)));
                                    }>
                                        {platforms.iter().map(|platform| view! {
                                            <option value=platform.clone()>{platform_label(platform)}</option>
                                        }).collect_view()}
                                    </select>
                                    <select class="select sm" aria-label="Country" prop:value=move || group_country.as_ref().map(|group| group.country.clone()).unwrap_or_else(|| "all".to_string()) on:change=move |event| {
                                        let value = event_target_value(&event);
                                        set.run(("country", (value != "all").then_some(value)));
                                    }>
                                        <option value="all">"All countries"</option>
                                        {countries.iter().map(|country| view! {
                                            <option value=country.clone()>{country_name(country)}</option>
                                        }).collect_view()}
                                    </select>
                                </div>
                            })}
                        </div>
                        {move || error.get().map(|message| view! {
                            <div class="banner err" role="alert" style="align-items: center">
                                <span style="flex: 1">"Benchmarks could not be loaded: "{message}</span>
                                <button type="button" class="btn btn-line" on:click=move |_| reload.update(|value| *value += 1)>"Retry"</button>
                            </div>
                        })}
                        {move || (loading.get() && data.get().is_none()).then(|| view! {
                            <div class="panel pb" aria-busy="true"><span class="sk line"></span></div>
                        })}
                        {move || data.get().filter(|b| !b.available).map(|_| view! {
                            <div class="empty">
                                <h3>"Benchmarks are a FullRevenue Cloud feature"</h3>
                                <p>"A self-hosted server computes nothing and shares nothing. Your charts have every metric for your own app."</p>
                                <a class="btn btn-line" href=format!("/projects/{project}/charts")>"Open charts"</a>
                            </div>
                        })}
                        {move || data.get().filter(|b| b.available && !b.settings.as_ref().map(|settings| settings.share).unwrap_or(false)).map(|_| view! {
                            <BenchmarkSharing project_id=panel_project.clone() on_changed=Callback::new(move |_| reload.update(|value| *value += 1)) />
                        })}
                    }.into_any()
                }}
                {move || data.get().filter(|b| b.available && b.settings.as_ref().map(|settings| settings.share).unwrap_or(false)).map(|b| {
                    shared_view(b, project_for_charts.clone(), ai, set)
                })}
            </div>
        </Shell>
    }
}

fn shared_view(
    b: Benchmarks,
    project: String,
    ai_available: RwSignal<bool>,
    set_benchmark: Callback<(&'static str, Option<String>)>,
) -> AnyView {
    let group = b.peer_group.clone().unwrap_or_default();
    let categories = b.categories.clone().unwrap_or_default();
    let own = b.own_computed_at;
    let metrics = b.metrics.clone().unwrap_or_default();
    let with_peers = metrics
        .iter()
        .filter(|metric| metric.peers.is_some())
        .count();
    let opportunity = b
        .opportunity
        .as_ref()
        .and_then(|id| metrics.iter().find(|metric| &metric.metric == id).cloned())
        .filter(|metric| metric.peers.is_some());
    let category_label = if group.category == "all" {
        "All categories".to_string()
    } else {
        categories
            .iter()
            .find(|category| category.id == group.category)
            .map(|category| category.display_name.clone())
            .unwrap_or_else(|| group.category.clone())
    };
    let platform_label = platform_label(&group.platform);
    let country_label = if group.country == "all" {
        "All countries".to_string()
    } else {
        country_name(&group.country)
    };
    let window = b.window.clone();
    let next_run = b.next_run_at.unwrap_or(0.0);
    let last_computed = b.last_computed_at;
    let k = b.k_anonymity.unwrap_or(10.0);
    let project_for_ask = project.clone();
    let ask_text = opportunity.as_ref().map(|metric| {
        format!(
            "My {} is {} while the median of similar apps is {}. Use get-benchmarks and my charts to suggest how to improve it.",
            metric.definition.display_name.to_lowercase(),
            fmt_value(metric.value, &metric.definition.unit),
            fmt_value(metric.peers.as_ref().map(|peers| peers.p50), &metric.definition.unit)
        )
    });
    let navigate = use_navigate();
    let ask = Callback::new(move |()| {
        let Some(text) = ask_text.clone() else {
            return;
        };
        let project = project_for_ask.clone();
        let navigate = navigate.clone();
        spawn_local(async move {
            if let Ok(id) = start_conversation(&project, &text).await {
                navigate(
                    &format!("/projects/{project}/ai/{id}"),
                    NavigateOptions::default(),
                );
            }
        });
    });
    let project = project.clone();
    view! {
        <>
            {own.is_none().then(|| view! {
                <div class="banner" role="status" aria-busy="true">"Computing your numbers for the last 12 months. This takes a moment."</div>
            })}
            {(own.is_some() && with_peers == 0).then(|| view! {
                <div class="banner warn" role="status" style="align-items: center">
                    <span style="flex: 1">
                        {if last_computed.is_none() {
                            format!("Peer numbers arrive after the next nightly run ({}).", utc_time(next_run))
                        } else {
                            format!("Fewer than {k} apps share data in {category_label} · {platform_label} · {country_label}, so no peer numbers are shown for this group.")
                        }}
                    </span>
                    {(last_computed.is_some() && (group.category != "all" || group.platform != "all" || group.country != "all")).then(|| view! {
                        <button type="button" class="btn btn-line" on:click=move |_| set_benchmark.run(("category", Some("all".to_string())))>"Compare with all apps"</button>
                    })}
                </div>
            })}
            {opportunity.clone().map(|metric| {
                let definition = metric.definition.clone();
                let peers = metric.peers.clone().unwrap_or_default();
                let value = fmt_value(metric.value, &definition.unit);
                let median = fmt_value(Some(peers.p50), &definition.unit);
                let detail = if definition.better == "lower" {
                    format!("(higher than about {}% of apps; lower is better)", metric.percentile.unwrap_or(50.0))
                } else {
                    format!("(about the {} percentile)", ordinal(metric.percentile.unwrap_or(50.0)))
                };
                let chart = chart_href(&project, &definition, window.as_ref());
                view! {
                    <div class="bm-opp" data-testid="opportunity">
                        <span class="dot" aria-hidden="true"></span>
                        <span class="t"><b>"Your biggest opportunity: "{definition.display_name.to_lowercase()}"."</b>" You are at "{value}"; the median app is at "{median}" "{detail}"."</span>
                        {chart.map(|chart| view! { <a class="btn btn-line" href=chart>"Open the chart"</a> })}
                        {ai_available.get().then(|| view! {
                            <button type="button" class="btn btn-dark" on:click=move |_| ask.run(())><Icon name="spark" />"Ask FullRevenue AI"</button>
                        })}
                    </div>
                }
            })}
            <section class="panel" aria-label="Metrics against peers">
                <div class="ph wrap">
                    <b>{category_label.clone()}" · "{platform_label}" · "{country_label.clone()}</b>
                    <span class="subtle" style="font-size: 12px">{group.projects.map(|projects| format!("{projects}+ apps")).unwrap_or_else(|| "No peer group".to_string())}{last_computed.map(|at| format!(" · updated {}", utc_time(at))).unwrap_or_default()}</span>
                </div>
                <div class="bm-rows">
                    {metrics.into_iter().map(|metric| {
                        let definition = metric.definition.clone();
                        let href = chart_href(&project, &definition, window.as_ref());
                        let standing = metric.standing.as_ref().and_then(|standing| match standing.as_str() {
                            "top_quarter" => Some(("Top quarter", "up")),
                            "above_median" => Some(("Above median", "muted")),
                            "below_median" => Some(("Below median", "muted")),
                            "bottom_quarter" => Some(("Bottom quarter", "down")),
                            _ => None,
                        });
                        let sample = if metric.value.is_none() {
                            format!("needs {} {}", fmt::int(definition.min_sample), definition.sample_label)
                        } else {
                            format!("{} {}", fmt::int(metric.sample), definition.sample_label)
                        };
                        view! {
                            <div class="bm-row" data-metric=metric.metric.clone()>
                                <div>
                                    <h3>{match href {
                                        Some(href) => view! { <a href=href>{definition.display_name.clone()}</a> }.into_any(),
                                        None => definition.display_name.clone().into_any(),
                                    }}</h3>
                                    <p>{definition.description.clone()}</p>
                                </div>
                                <div class="bm-you">{fmt_value(metric.value, &definition.unit)}<small>{sample}</small></div>
                                <div class="bm-track-cell">
                                    {match metric.peers.clone() {
                                        Some(peers) => view! {
                                            <>
                                                <Track peers=peers.clone() value=metric.value unit=definition.unit.clone() />
                                                <div class="bm-pct">
                                                    {peers.p10.map(|p10| view! { <span>"P10 "{fmt_value(Some(p10), &definition.unit)}</span> })}
                                                    <span>"P25 "{fmt_value(Some(peers.p25), &definition.unit)}</span>
                                                    <span>"Median "{fmt_value(Some(peers.p50), &definition.unit)}</span>
                                                    <span>"P75 "{fmt_value(Some(peers.p75), &definition.unit)}</span>
                                                    {peers.p90.map(|p90| view! { <span>"P90 "{fmt_value(Some(p90), &definition.unit)}</span> })}
                                                </div>
                                            </>
                                        }.into_any(),
                                        None => view! { <span class="bm-none">"No peer group with 10 or more apps for this metric yet."</span> }.into_any(),
                                    }}
                                </div>
                                <div class="bm-stand">
                                    {standing.filter(|_| definition.better != "neutral").map(|(label, tone)| view! { <Tag tone=tone>{label}</Tag> })}
                                    {metric.percentile.map(|percentile| view! {
                                        <div>{if definition.better == "neutral" {
                                            format!("{} {}% of apps", if percentile >= 50.0 { "Higher than" } else { "Lower than" }, if percentile >= 50.0 { percentile } else { 100.0 - percentile })
                                        } else {
                                            format!("{} percentile{}", ordinal(percentile), if definition.better == "lower" { " (lower is better)" } else { "" })
                                        }}</div>
                                    })}
                                </div>
                            </div>
                        }
                    }).collect_view()}
                </div>
                <div class="bm-key" aria-hidden="true">
                    <span><i class="band"></i>"Middle half of apps (25th to 75th percentile)"</span>
                    <span><i class="med"></i>"Median"</span>
                    <span><i class="you"></i>"You"</span>
                </div>
            </section>
            <p class="fn">"Benchmarks use the same definitions as Charts, over the last 12 complete months, with sandbox purchases excluded. Groups need at least "{fmt::int(k)}" apps from as many different accounts; app counts are rounded down to a multiple of 5. "<a class="link-u" href=format!("/projects/{project}/settings/benchmarks")>"Sharing settings"</a></p>
        </>
    }.into_any()
}

#[component]
fn Track(peers: Peers, value: Option<f64>, unit: String) -> impl IntoView {
    let iqr = (peers.p75 - peers.p25).max(peers.p50.abs() * 0.1).max(0.01);
    let mut lo = (peers.p10.unwrap_or(peers.p25 - iqr * 0.75)).min(value.unwrap_or(f64::INFINITY));
    let mut hi =
        (peers.p90.unwrap_or(peers.p75 + iqr * 0.75)).max(value.unwrap_or(f64::NEG_INFINITY));
    let pad = (hi - lo) * 0.06;
    lo -= pad;
    hi += pad;
    lo = lo.max(0.0);
    if unit == "%" {
        hi = hi.min(100.0);
    }
    let x = |value: f64| -> String {
        format!(
            "{:.4}%",
            ((value - lo) / if hi - lo == 0.0 { 1.0 } else { hi - lo } * 100.0).clamp(0.0, 100.0)
        )
    };
    let label = format!(
        "Peers: 25th percentile {}, median {}, 75th {}{}",
        fmt_value(Some(peers.p25), &unit),
        fmt_value(Some(peers.p50), &unit),
        fmt_value(Some(peers.p75), &unit),
        value
            .map(|value| format!("; you {}", fmt_value(Some(value), &unit)))
            .unwrap_or_default()
    );
    let p10 = peers.p10;
    let p90 = peers.p90;
    view! {
        <div>
            <div class="bm-track" role="img" aria-label=label>
                <span class="rail"></span>
                {p10.zip(p90).map(|(p10, p90)| view! {
                    <span class="dec" style=format!("left: {}; width: calc({} - {})", x(p10), x(p90), x(p10))></span>
                })}
                <span class="band" style=format!("left: {}; width: calc({} - {})", x(peers.p25), x(peers.p75), x(peers.p25))></span>
                <span class="med" style=format!("left: {}", x(peers.p50))></span>
                {value.map(|value| view! { <span class="you" style=format!("left: {}", x(value))></span> })}
            </div>
            <div class="bm-scale"><span>{fmt_value(Some(lo), &unit)}</span><span>{fmt_value(Some(hi), &unit)}</span></div>
        </div>
    }
}

#[component]
fn BenchmarkSharing(project_id: String, on_changed: Callback<()>) -> impl IntoView {
    let session = expect_context::<Session>();
    let settings = RwSignal::new(None::<BenchmarkSettings>);
    let categories = RwSignal::new(Vec::<Category>::new());
    let category = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let load = RwSignal::new(0_u32);
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let _ = load.get();
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(answer) = api::get::<BenchmarkSettings>(&format!(
                "/v2/projects/{project}/benchmarks/settings"
            ))
            .await
            {
                if let Some(current) = answer.category.clone() {
                    category.set(current);
                }
                settings.set(Some(answer));
            }
        });
        let project_for_categories = project_for_load.clone();
        spawn_local(async move {
            if let Ok(answer) =
                api::get::<Benchmarks>(&format!("/v2/projects/{project_for_categories}/benchmarks"))
                    .await
            {
                categories.set(answer.categories.unwrap_or_default());
            }
        });
    });
    let project_for_admin = project_id.clone();
    let is_admin = move || {
        session
            .me
            .get()
            .and_then(|me| {
                me.projects
                    .into_iter()
                    .find(|project| project.id == project_for_admin)
                    .map(|project| project.role == "admin")
            })
            .unwrap_or(false)
    };
    let project_for_save = project_id.clone();
    let save = Callback::new(move |share: bool| {
        if busy.get_untracked() {
            return;
        }
        let category_value = category.get_untracked();
        if share && category_value.is_empty() {
            return;
        }
        busy.set(true);
        let project = project_for_save.clone();
        spawn_local(async move {
            let body = serde_json::json!({
                "share": share,
                "category": if category_value.is_empty() { serde_json::Value::Null } else { serde_json::json!(category_value) },
            });
            let _ = api::post::<serde_json::Value, _>(
                &format!("/v2/projects/{project}/benchmarks/settings"),
                &body,
            )
            .await;
            busy.set(false);
            load.update(|value| *value += 1);
            on_changed.run(());
        });
    });
    view! {
        {move || match settings.get() {
            None => view! {
                <div class="panel pb" aria-busy="true"><span class="sk line"></span></div>
            }.into_any(),
            Some(settings) if !settings.available => view! {
                <div class="banner" role="status">"Benchmarks are a FullRevenue Cloud feature. A self-hosted server shares nothing."</div>
            }.into_any(),
            Some(settings) => {
                let share = settings.share;
                let saved_category = settings.category.clone().unwrap_or_default();
                view! {
                <section class="panel" aria-label="Benchmark sharing">
                    <div class="ph"><b>"Share anonymized benchmarks"</b>{if settings.share { view! { <Tag tone="up">"On"</Tag> }.into_any() } else { view! { <Tag>"Off"</Tag> }.into_any() }}</div>
                    <div class="pb" style="display: flex; flex-direction: column; gap: 14px">
                        <p style="margin: 0; font-size: 13px; color: var(--fg-2)">"Compare trial conversion, churn, refunds, LTV, ARPU and prices with apps like yours. Only projects that share see peer numbers."</p>
                        <ul style="margin: 0; padding-left: 18px; font-size: 13px; line-height: 22px; color: var(--fg-2)">
                            <li>"Off by default. Nothing about this project is shared until an admin turns this on."</li>
                            <li>"FullRevenue shares only percentiles of groups with at least 10 apps from 10 different accounts. No app, customer or exact count is ever shown to anyone."</li>
                            <li>"Turning it off removes this project's values from every group at once."</li>
                            <li>"Only FullRevenue Cloud computes benchmarks; self-hosted servers never share."</li>
                        </ul>
                        <div class="bm-share">
                            <label style="display: flex; flex-direction: column; gap: 6px">
                                <span class="label">"App category"</span>
                                <select class="select" aria-label="App category" disabled=!is_admin() || busy.get() prop:value=move || category.get() on:change=move |event| category.set(event_target_value(&event))>
                                    <option value="">"Pick a category…"</option>
                                    {move || categories.get().into_iter().map(|category| view! {
                                        <option value=category.id.clone()>{category.display_name.clone()}</option>
                                    }).collect_view()}
                                </select>
                            </label>
                            {if is_admin() {
                                view! {
                                    <div style="display: flex; gap: 8px; justify-content: flex-end; flex-wrap: wrap">
                                        {share.then(|| view! {
                                            <button type="button" class="btn btn-line" disabled=move || busy.get() on:click=move |_| save.run(false)>"Stop sharing"</button>
                                        })}
                                        <button type="button" class="btn btn-dark" disabled=move || busy.get() || (share && category.get() == saved_category.clone()) on:click=move |_| save.run(true)>{if share { "Save category" } else { "Share and compare" }}</button>
                                    </div>
                                }.into_any()
                            } else {
                                view! { <p class="subtle" style="margin: 0; font-size: 12px">"Only a project admin can change this."</p> }.into_any()
                            }}
                        </div>
                    </div>
                </section>
            }.into_any()
            },
        }}
    }
}
