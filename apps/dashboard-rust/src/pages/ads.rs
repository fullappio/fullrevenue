//! Ads Overview, ported from `apps/dashboard/src/pages/ads/AdsOverview.tsx`: the KPI cards, the daily
//! chart, the breakdown tables, the period/app/sandbox controls and the first-run onboarding.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;
use crate::components::ui::{Panel, Tag};
use crate::fmt;
use crate::pages::ads_lib::{AdsOverview, Breakdown};
use crate::pages::chart_plot::{Legend, Period, Plot, Series};
use crate::pages::lifecycle_ui::{Segmented, Tabs};
use crate::pages::settings_ui::Switch;
use crate::pages::setup_lib;
use crate::pages::shell::Shell;

const GUIDE: &str =
    "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/ads.md";
const PERIODS: &[(&str, &str, &str)] = &[
    ("7d", "7D", "7 days"),
    ("28d", "28D", "28 days"),
    ("90d", "90D", "90 days"),
    ("12m", "12M", "12 months"),
];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn usd(value: Option<f64>) -> String {
    value.map(fmt::usd).unwrap_or_else(|| "—".to_string())
}

fn pct(value: Option<f64>) -> String {
    value
        .map(|value| format!("{:.1}%", value * 100.0))
        .unwrap_or_else(|| "—".to_string())
}

#[component]
pub fn AdsOverviewPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <AdsOverviewPageInner project_id=id /> }
        }}
    }
}

#[component]
fn AdsOverviewPageInner(project_id: String) -> impl IntoView {
    let period = RwSignal::new("28d".to_string());
    let sandbox = RwSignal::new(false);
    let app_id = RwSignal::new(String::new());
    let data = RwSignal::new(None::<AdsOverview>);
    let apps = RwSignal::new(Vec::<setup_lib::App>::new());
    let error = RwSignal::new(None::<String>);
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(items) = setup_lib::apps(&project).await {
                apps.set(items);
            }
        });
    });
    let project_for_data = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_data.clone();
        let range = period.get();
        let env = if sandbox.get() {
            "sandbox"
        } else {
            "production"
        };
        let app = app_id.get();
        data.set(None);
        error.set(None);
        spawn_local(async move {
            let path = format!(
                "/v2/projects/{project}/ads/overview?range={range}&environment={env}{}",
                if app.is_empty() {
                    String::new()
                } else {
                    format!("&app_id={}", crate::fmt::encode_uri_component(&app))
                }
            );
            match crate::api::get::<AdsOverview>(&path).await {
                Ok(answer) => data.set(Some(answer)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let project_for_shell = project_id.clone();
    let project_for_actions = project_id.clone();
    let project_for_page = project_id.clone();
    let project_for_breakdown = project_id.clone();
    let words = move || {
        PERIODS
            .iter()
            .find(|(value, _, _)| *value == period.get())
            .map(|(_, _, words)| *words)
            .unwrap_or("28 days")
    };
    view! {
        <Shell title="Ads" project_id=project_for_shell crumbs=view! {
            <>
                <b>"Ads"</b>" "<span>"/"</span>" "<b>"Overview"</b>
            </>
        }.into_any()>
            <div class="page">
                {move || data.get().map(|overview| {
                    let onboarding = !overview.has_ad_events;
                    let subtitle = if onboarding {
                        "Revenue from the ads in your app across every ad network, in US dollars next to subscription revenue.".to_string()
                    } else {
                        format!("{} · USD · last {} compared with the {} before", if app_id.get().is_empty() { "All apps".to_string() } else { apps.get().into_iter().find(|app| app.id == app_id.get()).map(|app| app.name).unwrap_or_else(|| "One app".to_string()) }, words(), words())
                    };
                    view! {
                        <div class="head">
                            <div><h1>"Ads "<Tag tone="info">"Beta"</Tag></h1><p>{subtitle}</p></div>
                            <div class="actions">
                                {(!onboarding).then(|| view! {
                                    <Segmented label="Period".to_string() value=Signal::derive(move || period.get()) options=PERIODS.iter().map(|(value, label, _)| (value.to_string(), label.to_string())).collect() on_change=Callback::new(move |value| period.set(value)) />
                                })}
                                {(!onboarding && apps.get().len() > 1).then(|| view! {
                                    <select class="select" aria-label="App" style="width: 180px" prop:value=move || app_id.get() on:change=move |event| app_id.set(event_target_value(&event))>
                                        <option value="">"All apps"</option>
                                        {apps.get().into_iter().map(|app| view! { <option value=app.id.clone()>{app.name.clone()}</option> }).collect_view()}
                                    </select>
                                })}
                                <Switch checked=Signal::derive(move || sandbox.get()) label="Sandbox data".to_string() on_click=Callback::new(move |value| sandbox.set(value)) />
                            </div>
                        </div>
                        {if onboarding {
                            view! { <Onboarding project_id=project_for_actions.clone() /> }.into_any()
                        } else {
                            let overview_for_view = overview.clone();
                            view! {
                                {(!overview.unconverted.is_empty()).then(|| view! {
                                    <div class="banner" role="status">"Revenue in "{overview.unconverted.iter().map(|item| format!("{} ({:.2})", item.currency, item.amount)).collect::<Vec<_>>().join(", ")}" could not be converted to US dollars and is not counted."</div>
                                })}
                                <Cards overview=overview_for_view.clone() words=words().to_string() project_id=project_for_page.clone() />
                                <Trend overview=overview_for_view.clone() />
                                <Breakdowns overview=overview_for_view project_id=project_for_breakdown.clone() />
                                <p class="fn">"Ad revenue comes from the SDK's ad revenue events, converted to US dollars at each day's rate. Impressions are displayed ads. "<a class="link-u" href=format!("/projects/{project_id}/ads/rewards")>"Rewarded ads"</a>" · "<a class="link-u" href=GUIDE target="_blank" rel="noreferrer">"How ad revenue is measured"</a></p>
                            }.into_any()
                        }}
                    }
                })}
                {move || error.get().map(|message| view! {
                    <div class="banner err" role="alert" style="align-items: center"><span style="flex: 1">"The ad numbers could not be loaded: "{message}</span></div>
                })}
                {move || data.get().is_none().then(|| view! { <div class="panel pb" aria-busy="true"><span class="sk line"></span></div> })}
            </div>
        </Shell>
    }
}

#[component]
fn Onboarding(project_id: String) -> impl IntoView {
    view! {
        <section class="setup" aria-label="Start tracking ad revenue">
            <div class="setup-h">
                <div><h2>"Start tracking in-app ad revenue"</h2><p>"Measure revenue from the ads in your app across every ad network, and see which formats and placements earn the most."</p></div>
            </div>
            <ol style="list-style: none; margin: 0; padding: 0">
                <li class="step next"><span class="n" aria-hidden="true">"1"</span><div style="min-width: 0"><h3>"Add the SDK ad adapter"</h3><p>"Track revenue from the ads you show in your iOS or Android app with the RevenueCat SDK's ad tracking: AdMob, AppLovin MAX, ironSource and other mediation platforms. Your app keeps its SDK; ad events reach FullRevenue through the same proxy URL."</p></div><div class="go"><a class="btn btn-line" href=format!("{GUIDE}#track-ad-events") target="_blank" rel="noreferrer">"Learn more"</a></div></li>
                <li class="step"><span class="n" aria-hidden="true">"2"</span><div style="min-width: 0"><h3>"Explore your ad analytics"</h3><p>"When events arrive, this page shows ad revenue, impressions and eCPM by network, format and placement, next to your subscription revenue. The Charts page has eCPM, fill rate, clicks and ad-monetized customers over time."</p></div><div class="go"><a class="btn btn-line" href=format!("/projects/{project_id}/charts/ad_revenue")>"Open ad charts"</a></div></li>
                <li class="step"><span class="n" aria-hidden="true">"3"</span><div style="min-width: 0"><h3>"AdMob users: connect your account"</h3><p>"Optional. Connect AdMob to load your ad unit names and formats, and verify rewarded ads on the server so rewards cannot be faked."</p></div><div class="go"><a class="btn btn-dark" href=format!("/projects/{project_id}/integrations/admob")>"Connect AdMob"</a></div></li>
            </ol>
        </section>
    }
}

#[component]
fn Sparkline(values: Vec<f64>) -> impl IntoView {
    if values.len() < 2 {
        return view! { <svg class="sp" viewBox="0 0 300 44" aria-hidden="true"></svg> }.into_any();
    }
    let min = values.iter().copied().fold(f64::INFINITY, f64::min);
    let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let points = values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let x = index as f64 * 300.0 / (values.len() - 1) as f64;
            let span = max - min;
            let denominator = if span == 0.0 { 1.0 } else { span };
            let y = 44.0 - 3.0 - ((value - min) / denominator) * (44.0 - 8.0);
            (x, y)
        })
        .collect::<Vec<_>>();
    let line = points
        .iter()
        .enumerate()
        .map(|(index, (x, y))| format!("{}{:.1} {:.1}", if index == 0 { "M" } else { "L" }, x, y))
        .collect::<Vec<_>>()
        .join(" ");
    let area = format!("{line} L300 44 L0 44 Z");
    let (ex, ey) = points.last().copied().unwrap_or((0.0, 0.0));
    view! {
        <svg class="sp" viewBox="0 0 300 44" preserveAspectRatio="none" aria-hidden="true">
            <path d=area fill="var(--spark-fill)"></path>
            <path d=line fill="none" stroke="var(--spark)" stroke-width="1.25" vector-effect="non-scaling-stroke"></path>
            <rect x=format!("{:.1}", ex - 6.0) y=format!("{:.1}", ey - 3.0) width="6" height="6" fill="var(--accent)"></rect>
        </svg>
    }.into_any()
}

fn delta(now: Option<f64>, before: Option<f64>, words: &str, money: bool) -> Option<AnyView> {
    let now = now?;
    let before = before?;
    if before == 0.0 {
        return None;
    }
    let change = (now - before) / before.abs() * 100.0;
    let sign = if change > 0.0 {
        "+"
    } else if change < 0.0 {
        "−"
    } else {
        ""
    };
    let class = if change > 0.0 {
        "d up"
    } else if change < 0.0 {
        "d down"
    } else {
        "d"
    };
    let title = format!(
        "{} in the {words} before",
        if money {
            usd(Some(before))
        } else {
            fmt::int(before)
        }
    );
    Some(
        view! { <span class=class title=title>{format!("{sign}{:.1}%", change.abs())}</span> }
            .into_any(),
    )
}

#[component]
fn Cards(overview: AdsOverview, words: String, project_id: String) -> impl IntoView {
    let totals = overview.totals.clone();
    let previous = overview.previous.clone();
    let series = overview.series.clone();
    let ad_share_values = series
        .iter()
        .map(|point| {
            if point.ad_revenue + point.subscription_revenue > 0.0 {
                point.ad_revenue / (point.ad_revenue + point.subscription_revenue)
            } else {
                0.0
            }
        })
        .collect::<Vec<_>>();
    let cards = vec![
        (
            "ad_revenue",
            "Ad revenue",
            "dollar",
            usd(Some(totals.ad_revenue)),
            delta(
                Some(totals.ad_revenue),
                Some(previous.ad_revenue),
                &words,
                true,
            ),
            format!("last {words}"),
            series
                .iter()
                .map(|point| point.ad_revenue)
                .collect::<Vec<_>>(),
            Some("ad_revenue".to_string()),
        ),
        (
            "impressions",
            "Impressions",
            "eye",
            fmt::int(totals.impressions),
            delta(
                Some(totals.impressions),
                Some(previous.impressions),
                &words,
                false,
            ),
            format!("last {words}"),
            series.iter().map(|point| point.impressions).collect(),
            Some("ad_impressions".to_string()),
        ),
        (
            "ecpm",
            "eCPM",
            "ads",
            usd(totals.ecpm),
            delta(totals.ecpm, previous.ecpm, &words, true),
            "revenue per 1,000 impressions".to_string(),
            series
                .iter()
                .map(|point| point.ecpm.unwrap_or(0.0))
                .collect(),
            Some("ad_rpm".to_string()),
        ),
        (
            "clicks",
            "Clicks",
            "arrow",
            fmt::int(totals.clicks),
            delta(Some(totals.clicks), Some(previous.clicks), &words, false),
            format!("CTR {}", pct(totals.ctr)),
            series.iter().map(|point| point.clicks).collect(),
            Some("ad_clicks".to_string()),
        ),
        (
            "share",
            "Ad share of revenue",
            "analytics",
            pct(totals.ad_share),
            None,
            format!("of {} total", usd(Some(totals.total_revenue))),
            ad_share_values,
            None,
        ),
        (
            "subscription_revenue",
            "Subscription revenue",
            "overview",
            usd(Some(totals.subscription_revenue)),
            delta(
                Some(totals.subscription_revenue),
                Some(previous.subscription_revenue),
                &words,
                true,
            ),
            format!("last {words}"),
            series
                .iter()
                .map(|point| point.subscription_revenue)
                .collect(),
            Some("revenue".to_string()),
        ),
    ];
    view! {
        <section class="grid" aria-label="Ad metrics">
            {cards.into_iter().map(|(id, label, icon, value, delta_view, meta, spark, chart)| view! {
                <article class="m" data-metric=id>
                    <div class="lab">
                        {if let Some(chart) = chart {
                            view! { <a class="ul" title=format!("Open the {label} chart") href=format!("/projects/{project_id}/charts/{chart}")>{label}</a> }.into_any()
                        } else { view! { <span>{label}</span> }.into_any() }}
                        <Icon name=icon />
                    </div>
                    <div class="v">{value}</div>
                    <div class="meta">{delta_view}<span>{meta}</span></div>
                    <Sparkline values=spark />
                </article>
            }).collect_view()}
        </section>
    }
}

fn date_parts(date: &str) -> (f64, String, String) {
    let parsed = js_sys::Date::new(&format!("{date}T00:00:00Z").into());
    let month = MONTHS
        .get(parsed.get_utc_month() as usize)
        .copied()
        .unwrap_or("");
    let day = parsed.get_utc_date();
    (
        parsed.get_time(),
        format!("{month} {day}"),
        format!("{month} {day}, {}", parsed.get_utc_full_year()),
    )
}

#[component]
fn Trend(overview: AdsOverview) -> impl IntoView {
    let measure = RwSignal::new("ad_revenue".to_string());
    let overview = overview.clone();
    let link = view! {
        <Segmented
            label="Measure".to_string()
            value=Signal::derive(move || measure.get())
            options=vec![("ad_revenue".to_string(),"Ad revenue".to_string()),("impressions".to_string(),"Impressions".to_string()),("ecpm".to_string(),"eCPM".to_string()),("both".to_string(),"With subscriptions".to_string())]
            on_change=Callback::new(move |value| measure.set(value))
        />
    }.into_any();
    view! {
        <Panel title="Daily" link=link>
            {move || {
                let current = measure.get();
                let last = overview.series.len().saturating_sub(1);
                let periods = overview.series.iter().enumerate().map(|(index, point)| { let (start, label, long) = date_parts(&point.date); Period { start, label, long, incomplete: index == last } }).collect::<Vec<_>>();
                let series = match current.as_str() {
                    "impressions" => vec![Series { label: "Impressions".to_string(), values: overview.series.iter().map(|point| Some(point.impressions)).collect(), other: false }],
                    "ecpm" => vec![Series { label: "eCPM".to_string(), values: overview.series.iter().map(|point| point.ecpm).collect(), other: false }],
                    "both" => vec![
                        Series { label: "Ad revenue".to_string(), values: overview.series.iter().map(|point| Some(point.ad_revenue)).collect(), other: false },
                        Series { label: "Subscription revenue".to_string(), values: overview.series.iter().map(|point| Some(point.subscription_revenue)).collect(), other: false },
                    ],
                    _ => vec![Series { label: "Ad revenue".to_string(), values: overview.series.iter().map(|point| Some(point.ad_revenue)).collect(), other: false }],
                };
                let money = current != "impressions";
                let kind = if current == "both" || current == "ecpm" { "line" } else { "column" };
                let integer = current == "impressions";
                view! {
                    <>
                        <Legend series=series.clone() />
                        <Plot
                            periods=periods
                            series=series
                            kind=kind.to_string()
                            integer=integer
                            format=Callback::new(move |value: Option<f64>| value.map(|value| if money { fmt::usd(value) } else { fmt::int(value) }).unwrap_or_else(|| "—".to_string()))
                            format_tick=Callback::new(move |value: f64| {
                                let text = if value.abs() >= 1_000_000.0 {
                                    format!("{:.1}M", value / 1_000_000.0).trim_end_matches(".0").to_string()
                                } else if value.abs() >= 1_000.0 {
                                    format!("{:.1}K", value / 1_000.0).trim_end_matches(".0").to_string()
                                } else {
                                    let fixed = format!("{value:.2}");
                                    fixed.trim_end_matches('0').trim_end_matches('.').to_string()
                                };
                                if money { format!("${text}") } else { text }
                            })
                            aria_label="Ad revenue by day. The values are in the tables below.".to_string()
                            compare=None
                        />
                    </>
                }
            }}
        </Panel>
    }
}

const DIMS: &[(&str, &str)] = &[
    ("network", "Network"),
    ("format", "Format"),
    ("placement", "Placement"),
    ("ad_unit", "Ad unit"),
    ("mediator", "Mediator"),
];

#[component]
fn Breakdowns(overview: AdsOverview, project_id: String) -> impl IntoView {
    let dim = RwSignal::new("network".to_string());
    let tabs = view! {
        <Tabs
            label="Breakdown".to_string()
            id_base="ads-dim".to_string()
            value=Signal::derive(move || dim.get())
            tabs=DIMS.iter().map(|(value, label)| (value.to_string(), label.to_string())).collect()
            on_change=Callback::new(move |value| dim.set(value))
        />
    }
    .into_any();
    view! {
        <section class="panel">
            <div class="ph wrap"><b>"Breakdown"</b>{move || (dim.get() == "ad_unit" && overview.ad_units_loaded == 0.0).then(|| view! { <a class="link" href=format!("/projects/{project_id}/integrations/admob")>"Connect AdMob for ad unit names →"</a> })}</div>
            <div style="padding: 0 16px">{tabs}</div>
            <div role="tabpanel" id=move || format!("ads-dim-{}-panel", dim.get()) aria-labelledby=move || format!("ads-dim-{}", dim.get())>
                {move || {
                    let rows = match dim.get().as_str() {
                        "format" => overview.by_format.clone(),
                        "placement" => overview.by_placement.clone(),
                        "ad_unit" => overview.by_ad_unit.clone(),
                        "mediator" => overview.by_mediator.clone(),
                        _ => overview.by_network.clone(),
                    };
                    let key_label = DIMS.iter().find(|(value, _)| *value == dim.get()).map(|(_, label)| *label).unwrap_or("Network");
                    if rows.is_empty() {
                        return view! { <div class="pb section-sub">"No ad events in this period."</div> }.into_any();
                    }
                    view! {
                        <div class="tbl"><table>
                            <thead><tr><th>{key_label}</th><th class="amt">"Ad revenue"</th><th class="amt">"Share"</th><th class="amt">"Impressions"</th><th class="amt">"eCPM"</th><th class="amt">"Clicks"</th></tr></thead>
                            <tbody>{rows.into_iter().map(|row| {
                                let label = breakdown_label(&dim.get(), &row);
                                view! {
                                    <tr>
                                        <td>{label}</td>
                                        <td class="amt num">{usd(Some(row.ad_revenue))}</td>
                                        <td class="amt num">{pct(Some(row.share))}</td>
                                        <td class="amt num">{fmt::int(row.impressions)}</td>
                                        <td class="amt num">{usd(row.ecpm)}</td>
                                        <td class="amt num">{fmt::int(row.clicks)}</td>
                                    </tr>
                                }
                            }).collect_view()}</tbody>
                        </table></div>
                    }.into_any()
                }}
            </div>
        </section>
    }
}

fn breakdown_label(dim: &str, row: &Breakdown) -> AnyView {
    if row.key.is_empty() {
        return view! { <span class="subtle">{if dim == "placement" { "No placement" } else { "Unknown" }}</span> }.into_any();
    }
    if dim == "format" {
        return view! { {crate::pages::ads_lib::format_label(&row.key)} }.into_any();
    }
    if dim == "ad_unit" {
        if let Some(name) = row.name.clone() {
            return view! { <>{name}<span class="cellsub mono">{row.key.clone()}</span></> }
                .into_any();
        }
        return view! { <span class="mono">{row.key.clone()}</span> }.into_any();
    }
    view! { {row.key.clone()} }.into_any()
}
