//! Revenue by campaign (/projects/:id/attribution), ported from
//! `apps/dashboard/src/pages/analytics/Attribution.tsx`: the group-by table, date ranges, media
//! source filter, local spend/ROAS, CSV download and the chart/Customers links.

use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_params_map, use_query_map};
use leptos_router::NavigateOptions;
use std::collections::HashMap;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::Tag;
use crate::fmt;
use crate::pages::chart_defs::{iso_day, parse_day, today_utc};
use crate::pages::lifecycle_ui::Segmented;
use crate::pages::shell::Shell;

const DAY: f64 = 86_400_000.0;
const NONE: &str = "No attribution";
const DOCS: &str = "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/attribution.md";

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Row {
    #[serde(default)]
    key: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    customers: f64,
    #[serde(default)]
    trial_starts: f64,
    #[serde(default)]
    paying_customers: f64,
    #[serde(default)]
    conversion_to_paying: Option<f64>,
    #[serde(default)]
    revenue_day_0: f64,
    #[serde(default)]
    revenue_day_7: f64,
    #[serde(default)]
    revenue_day_30: f64,
    #[serde(default)]
    revenue_to_date: f64,
    #[serde(default)]
    revenue_per_customer: Option<f64>,
    #[serde(default)]
    day_7_incomplete: bool,
    #[serde(default)]
    day_30_incomplete: bool,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Report {
    #[serde(default)]
    media_sources: Vec<String>,
    #[serde(default)]
    rows: Vec<Row>,
    #[serde(default)]
    total: Row,
}

const GROUPS: [(&str, &str, &str, &str); 4] = [
    (
        "media_source",
        "Media source",
        "media_source",
        "mediaSource",
    ),
    ("campaign", "Campaign", "campaign", "campaign"),
    ("ad_group", "Ad group", "ad_group", "adGroup"),
    ("keyword", "Keyword", "keyword", "keyword"),
];

const RANGES: [(&str, &str, f64); 4] = [
    ("30d", "30D", 30.0),
    ("90d", "90D", 90.0),
    ("12m", "12M", 365.0),
    ("custom", "Custom", 0.0),
];

fn utc_day(day: &str) -> String {
    fmt::date(parse_day(day))
}

fn usd(value: Option<f64>) -> String {
    value.map(fmt::usd).unwrap_or_else(|| "—".to_string())
}

fn roas(revenue: f64, spend: Option<f64>) -> String {
    match spend {
        Some(spend) if spend > 0.0 => format!("{:.0}%", revenue / spend * 100.0),
        _ => "—".to_string(),
    }
}

fn valid_day(day: &str) -> Option<String> {
    if day.len() != 10
        || !day.bytes().enumerate().all(|(index, byte)| {
            if index == 4 || index == 7 {
                byte == b'-'
            } else {
                byte.is_ascii_digit()
            }
        })
    {
        return None;
    }
    let ms = parse_day(day);
    if ms.is_nan() || iso_day(ms) != day {
        return None;
    }
    Some(day.to_string())
}

#[component]
pub fn AttributionPage() -> impl IntoView {
    let params = use_params_map();
    let project = move || params.read().get("id").unwrap_or_default();
    view! { <Attribution project_id=Signal::derive(project) /> }
}

#[component]
fn Attribution(project_id: Signal<String>) -> impl IntoView {
    let query = use_query_map();
    let navigate = use_navigate();
    let group_by = Signal::derive(move || {
        query
            .with(|query| query.get("group_by"))
            .filter(|group| GROUPS.iter().any(|(value, _, _, _)| value == group))
            .unwrap_or_else(|| "campaign".to_string())
    });
    let range = Signal::derive(move || {
        query
            .with(|query| query.get("range"))
            .filter(|range| RANGES.iter().any(|(value, _, _)| value == range))
            .unwrap_or_else(|| {
                if query.with(|query| query.get("start")).is_some() {
                    "custom".to_string()
                } else {
                    "30d".to_string()
                }
            })
    });
    let today = today_utc();
    let bad_range = move || {
        range.get() == "custom"
            && (query
                .with(|query| query.get("end"))
                .map(|day| valid_day(&day).is_none())
                .unwrap_or(false)
                || query
                    .with(|query| query.get("start"))
                    .map(|day| valid_day(&day).is_none())
                    .unwrap_or(false))
    };
    let end = Signal::derive(move || {
        if range.get() == "custom" {
            query
                .with(|query| query.get("end"))
                .and_then(|day| valid_day(&day))
                .unwrap_or_else(|| iso_day(today))
        } else {
            iso_day(today)
        }
    });
    let start = Signal::derive(move || {
        if range.get() == "custom" {
            query
                .with(|query| query.get("start"))
                .and_then(|day| valid_day(&day))
                .unwrap_or_else(|| iso_day(today - 29.0 * DAY))
        } else {
            let days = RANGES
                .iter()
                .find(|(value, _, _)| *value == range.get())
                .map(|(_, _, days)| *days)
                .unwrap_or(30.0);
            iso_day(today - (days - 1.0) * DAY)
        }
    });
    let media = Signal::derive(move || query.with(|query| query.get("media_source")));
    let group = move || {
        GROUPS
            .iter()
            .find(|(value, _, _, _)| *value == group_by.get())
            .copied()
            .unwrap_or(GROUPS[1])
    };
    let set = Callback::new({
        let navigate = navigate.clone();
        move |patch: Vec<(&'static str, Option<String>)>| {
            let mut values = [
                ("group_by", query.with(|query| query.get("group_by"))),
                ("range", query.with(|query| query.get("range"))),
                ("start", query.with(|query| query.get("start"))),
                ("end", query.with(|query| query.get("end"))),
                (
                    "media_source",
                    query.with(|query| query.get("media_source")),
                ),
            ];
            for (key, value) in patch {
                if let Some(entry) = values.iter_mut().find(|(name, _)| *name == key) {
                    entry.1 = value;
                }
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
    let report = RwSignal::new(None::<Report>);
    let loading = RwSignal::new(true);
    let error = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        let project = project_id.get();
        if project.is_empty() {
            return;
        }
        let group = group_by.get();
        let start = start.get();
        let end = end.get();
        let media = media.get();
        loading.set(true);
        spawn_local(async move {
            let mut path = format!(
                "/v2/projects/{project}/attribution/report?group_by={group}&start_date={start}&end_date={end}"
            );
            if let Some(media) = media {
                path.push_str(&format!(
                    "&media_source={}",
                    fmt::encode_uri_component(&media)
                ));
            }
            match api::get::<Report>(&path).await {
                Ok(answer) => {
                    error.set(None);
                    report.set(Some(answer));
                }
                Err(failure) => error.set(Some(failure.message)),
            }
            loading.set(false);
        });
    });

    let spend_key = Signal::derive(move || {
        format!(
            "fr-attr-spend:{}:{}:{}:{}:{}",
            project_id.get(),
            group_by.get(),
            media.get().unwrap_or_default(),
            start.get(),
            end.get()
        )
    });
    let spend = RwSignal::new(HashMap::<String, f64>::new());
    Effect::new(move |_| {
        let key = spend_key.get();
        let stored = web_sys::window()
            .and_then(|window| window.local_storage().ok().flatten())
            .and_then(|storage| storage.get_item(&key).ok().flatten())
            .and_then(|text| serde_json::from_str::<HashMap<String, f64>>(&text).ok())
            .unwrap_or_default();
        spend.set(stored);
    });
    let drafts = RwSignal::new(HashMap::<String, String>::new());
    let set_spend = Callback::new({
        move |(row, value): (String, Option<f64>)| {
            spend.update(|spend| match value {
                Some(value) if value.is_finite() && value > 0.0 => {
                    spend.insert(row.clone(), value);
                }
                _ => {
                    spend.remove(&row);
                }
            });
            let key = format!(
                "fr-attr-spend:{}:{}:{}:{}:{}",
                project_id.get_untracked(),
                group_by.get_untracked(),
                media.get_untracked().unwrap_or_default(),
                start.get_untracked(),
                end.get_untracked()
            );
            if let Some(storage) =
                web_sys::window().and_then(|window| window.local_storage().ok().flatten())
            {
                let text = serde_json::to_string(&spend.get_untracked())
                    .unwrap_or_else(|_| "{}".to_string());
                let _ = storage.set_item(&key, &text);
            }
        }
    });

    let paid = move || {
        let rows = report.get().map(|report| report.rows).unwrap_or_default();
        let spend_now = spend.get();
        let chosen = rows
            .iter()
            .filter(|row| spend_now.get(&row.key).copied().unwrap_or(0.0) > 0.0)
            .collect::<Vec<_>>();
        let total_spend = chosen
            .iter()
            .map(|row| spend_now.get(&row.key).copied().unwrap_or(0.0))
            .sum::<f64>();
        let to_date = chosen.iter().map(|row| row.revenue_to_date).sum::<f64>();
        let day7 = chosen.iter().map(|row| row.revenue_day_7).sum::<f64>();
        let day30 = chosen.iter().map(|row| row.revenue_day_30).sum::<f64>();
        (total_spend, to_date, day7, day30)
    };

    let project_for_shell = project_id.get_untracked();
    let crumb_view = view! {
        <>
            <b>"Analytics"</b>
            <span class="crumb-sep">"/"</span>
            <b>"Attribution"</b>
        </>
    }
    .into_any();
    let project_for_links = project_for_shell.clone();
    let project_for_download = project_for_shell.clone();
    let title_day_start = move || utc_day(&start.get());
    let title_day_end = move || utc_day(&end.get());
    let download = {
        let project = project_for_download;
        move |_| {
            let Some(report_now) = report.get_untracked() else {
                return;
            };
            let rows = report_now.rows.clone();
            let total = report_now.total.clone();
            let spend_now = spend.get_untracked();
            let group = group_by.get_untracked();
            let text = csv(&rows, &total, &group, &spend_now);
            if let Some(window) = web_sys::window() {
                let bytes = js_sys::Uint8Array::from(text.as_bytes());
                let parts = js_sys::Array::of1(&bytes);
                if let Ok(blob) = web_sys::Blob::new_with_u8_array_sequence(&parts) {
                    if let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) {
                        if let Some(document) = window.document() {
                            if let Ok(anchor) = document.create_element("a") {
                                if let Ok(anchor) = anchor.dyn_into::<web_sys::HtmlAnchorElement>()
                                {
                                    anchor.set_href(&url);
                                    anchor.set_download(&format!(
                                        "revenue-by-{group}-{}-{}.csv",
                                        start.get_untracked(),
                                        end.get_untracked()
                                    ));
                                    anchor.click();
                                }
                            }
                        }
                        let _ = project;
                    }
                }
            }
        }
    };
    view! {
        <Shell title="Attribution" project_id=project_for_shell crumbs=crumb_view>
            <div class="page attr">
                <div class="head">
                    <div>
                        <h1>"Revenue by campaign"</h1>
                        <p>"New customers from "{title_day_start}" to "{title_day_end}" (UTC) by where they came from, and what they paid since. Production, USD."</p>
                    </div>
                    <div class="actions">
                        <button type="button" class="btn btn-line" disabled=move || report.get().map(|report| report.rows.is_empty()).unwrap_or(true) on:click=download><Icon name="docs" />"CSV"</button>
                    </div>
                </div>
                <div class="ctools" role="group" aria-label="Report controls">
                    <Segmented label="Date range".to_string() value=Signal::derive(move || range.get()) options=RANGES.iter().map(|(value, label, _)| (value.to_string(), label.to_string())).collect() on_change={
                                                let start = start;
                        let end = end;
                        Callback::new(move |value: String| {
                            set.run(vec![
                                ("range", (value != "30d").then(|| value.clone())),
                                ("start", (value == "custom").then(|| start.get_untracked())),
                                ("end", (value == "custom").then(|| end.get_untracked())),
                            ]);
                        })
                    } />
                    {move || (range.get() == "custom").then(|| {
                                                                        let start_value = start.get();
                        let end_value = end.get();
                        view! {
                            <>
                                <input class="input dt" type="date" aria-label="Start date" value=start_value max=end_value.clone() on:change=move |event| {
                                    set.run(vec![
                                        ("range", Some("custom".to_string())),
                                        ("start", Some(event_target_value(&event))),
                                    ]);
                                } />
                                <span class="subtle">"to"</span>
                                <input class="input dt" type="date" aria-label="End date" value=end_value min=start.get() on:change=move |event| {
                                    set.run(vec![
                                        ("range", Some("custom".to_string())),
                                        ("end", Some(event_target_value(&event))),
                                    ]);
                                } />
                            </>
                        }
                    })}
                    <select class="select sm" aria-label="Group by" prop:value=move || group_by.get() on:change={
                                                move |event| {
                            let value = event_target_value(&event);
                            set.run(vec![("group_by", (value != "campaign").then_some(value))]);
                        }
                    }>
                        {GROUPS.iter().map(|(value, label, _, _)| view! {
                            <option value=*value>{format!("By {}", label.to_lowercase())}</option>
                        }).collect_view()}
                    </select>
                    {move || (group_by.get() != "media_source").then(|| {
                                                view! {
                            <select class="select sm" aria-label="Media source" prop:value=move || media.get().unwrap_or_default() on:change=move |event| {
                                let value = event_target_value(&event);
                                set.run(vec![("media_source", (!value.is_empty()).then_some(value))]);
                            }>
                                <option value="">"All media sources"</option>
                                {(report.get().map(|report| report.media_sources).unwrap_or_default()).into_iter().map(|source| view! {
                                    <option value=source.clone()>{source.clone()}</option>
                                }).collect_view()}
                                <option value=NONE>{NONE}</option>
                            </select>
                        }
                    })}
                </div>
                {move || bad_range().then(|| view! {
                    <div class="banner warn" role="status">"That date in the link is not a real day, so the range starts from the default."</div>
                })}
                {move || error.get().map(|message| view! {
                    <div class="banner err" role="alert" style="align-items: center">
                        <span style="flex: 1">"The report could not be loaded: "{message}</span>
                        <button type="button" class="btn btn-line" on:click=move |_| {
                            let project = project_id.get_untracked();
                            let group = group_by.get_untracked();
                            let start = start.get_untracked();
                            let end = end.get_untracked();
                            let media = media.get_untracked();
                            spawn_local(async move {
                                let mut path = format!("/v2/projects/{project}/attribution/report?group_by={group}&start_date={start}&end_date={end}");
                                if let Some(media) = media { path.push_str(&format!("&media_source={}", fmt::encode_uri_component(&media))); }
                                match api::get::<Report>(&path).await {
                                    Ok(answer) => { error.set(None); report.set(Some(answer)); }
                                    Err(failure) => error.set(Some(failure.message)),
                                }
                            });
                        }>"Retry"</button>
                    </div>
                })}
                {move || (loading.get() && report.get().is_none()).then(|| view! {
                    <div class="panel pb" aria-busy="true"><span class="sk line"></span></div>
                })}
                {move || report.get().filter(|report| report.media_sources.is_empty()).map(|_| view! {
                    <div class="banner" role="status">
                        <span style="flex: 1">"No customer has attribution yet. It arrives from the SDK's attribution attributes ("<span class="mono">"$mediaSource"</span>", "<span class="mono">"$campaign"</span>" …), from Apple Search Ads through the AdServices token, and from AppsFlyer, Adjust or Branch through the SDK."</span>
                        <a class="btn btn-line" href=DOCS target="_blank" rel="noreferrer">"How to send it"</a>
                    </div>
                })}
                {move || report.get().map(|report| {
                    let (total_spend, paid_to_date, paid_day7, paid_day30) = paid();
                    let spend_now = spend.get();
                    let project = project_for_links.clone();
                    let group_now = group();
                    let start_now = start.get();
                    let end_now = end.get();
                    let media_now = media.get();
                    let rows = report.rows.clone();
                    let total = report.total.clone();
                    let incomplete7 = rows.iter().any(|row| row.day_7_incomplete);
                    let incomplete30 = rows.iter().any(|row| row.day_30_incomplete);
                    let total_spend_opt = (total_spend > 0.0).then_some(total_spend);
                    let cards = view! {
                        <section class="grid attr-cards" aria-label="Totals">
                            <article class="m"><div class="lab">"New customers"</div><div class="v">{fmt::int(total.customers)}</div><div class="meta"><span>{fmt::int(total.paying_customers)}" paying · "{total.conversion_to_paying.map(|value| format!("{value}%")).unwrap_or_else(|| "—".to_string())}</span></div></article>
                            <article class="m"><div class="lab">"Revenue to date"</div><div class="v">{usd(Some(total.revenue_to_date))}</div><div class="meta"><span>{usd(total.revenue_per_customer)}" per customer"</span></div></article>
                            <article class="m"><div class="lab">"ROAS to date"</div><div class="v">{roas(paid_to_date, total_spend_opt)}</div><div class="meta"><span>{if total_spend_opt.is_some() { format!("{} from {} spend", usd(Some(paid_to_date)), usd(total_spend_opt)) } else { "Type spend in the table".to_string() }}</span></div></article>
                        </section>
                    };
                    let table = (!rows.is_empty()).then(|| {
                        let rows_for_body = rows.clone();
                        let spend_for_body = spend_now.clone();
                                                view! {
                            <div class="panel tbl attr-tbl">
                                <table>
                                    <thead><tr>
                                        <th>{group_now.1}</th><th class="amt">"New customers"</th><th class="amt">"Trials"</th><th class="amt">"Paying"</th><th class="amt">"Conv."</th>
                                        <th class="amt">"Day 0"</th><th class="amt">"Day 7"</th><th class="amt">"Day 30"</th><th class="amt">"To date"</th><th class="amt">"Per customer"</th>
                                        <th class="amt">"Spend"</th><th class="amt">"ROAS"</th><th class="amt">"Day 7 ROAS"</th><th class="amt">"Day 30 ROAS"</th><th aria-label="Open"></th>
                                    </tr></thead>
                                    <tbody>{rows_for_body.into_iter().map(|row| {
                                        let spend_value = spend_for_body.get(&row.key).copied();
                                        let key = row.key.clone();
                                                                                let label = row.label.clone();
                                        let month = range.get() == "custom" || days_between(&start_now, &end_now) > 120.0;
                                        let chart = chart_href(&project, &group_now, &row, &start_now, &end_now, media_now.as_deref(), month);
                                        let customers = customers_href(&project, &group_now, &row, &start_now, &end_now, media_now.as_deref());
                                        let key_for_input = key.clone();
                                        let key_for_value = key.clone();
                                        view! {
                                            <tr data-row=label.clone()>
                                                <td class="lbl">{if row.key.is_empty() { view! { <span class="subtle">{NONE}</span> }.into_any() } else { row.label.clone().into_any() }}</td>
                                                <td class="amt num">{fmt::int(row.customers)}</td>
                                                <td class="amt num">{fmt::int(row.trial_starts)}</td>
                                                <td class="amt num">{fmt::int(row.paying_customers)}</td>
                                                <td class="amt num">{row.conversion_to_paying.map(|value| format!("{value}%")).unwrap_or_else(|| "—".to_string())}</td>
                                                <td class="amt num">{usd(Some(row.revenue_day_0))}</td>
                                                <td class="amt num">{usd(Some(row.revenue_day_7))}{row.day_7_incomplete.then(|| view! { <sup title="Some customers' first 7 days have not ended">"*"</sup> })}</td>
                                                <td class="amt num">{usd(Some(row.revenue_day_30))}{row.day_30_incomplete.then(|| view! { <sup title="Some customers' first 30 days have not ended">"*"</sup> })}</td>
                                                <td class="amt num"><b>{usd(Some(row.revenue_to_date))}</b></td>
                                                <td class="amt num">{usd(row.revenue_per_customer)}</td>
                                                <td class="amt">
                                                    <input class="input spend" inputmode="decimal" aria-label=format!("Spend for {label}") placeholder="$0" prop:value=move || drafts.get().get(&key_for_value).cloned().unwrap_or_else(|| spend.get().get(&key_for_value).map(|value| format!("{value}")).unwrap_or_default()) on:input=move |event| {
                                                        let value = event_target_value(&event).chars().filter(|character| character.is_ascii_digit() || *character == '.').collect::<String>();
                                                        drafts.update(|drafts| { drafts.insert(key_for_input.clone(), value); });
                                                    } on:blur={
                                                        let key = key.clone();
                                                                                                                move |_| {
                                                            let value = drafts.get_untracked().get(&key).cloned().unwrap_or_default();
                                                            let parsed = if value.trim().is_empty() { None } else { value.trim().parse::<f64>().ok() };
                                                            set_spend.run((key.clone(), parsed));
                                                            drafts.update(|drafts| {
                                                                match parsed {
                                                                    Some(parsed) if parsed > 0.0 => { drafts.insert(key.clone(), format!("{parsed}")); },
                                                                    _ => { drafts.insert(key.clone(), String::new()); },
                                                                }
                                                            });
                                                        }
                                                    } on:keydown=move |event: web_sys::KeyboardEvent| {
                                                        if event.key() == "Enter" {
                                                            if let Some(target) = event.target().and_then(|target| target.dyn_into::<web_sys::HtmlInputElement>().ok()) {
                                                                let _ = target.blur();
                                                            }
                                                        }
                                                    } />
                                                </td>
                                                <td class="amt num">{roas(row.revenue_to_date, spend_value)}</td>
                                                <td class="amt num">{roas(row.revenue_day_7, spend_value)}</td>
                                                <td class="amt num">{roas(row.revenue_day_30, spend_value)}</td>
                                                <td class="amt go">
                                                    <a href=chart class="ib" aria-label=format!("Revenue chart for {label}") title="Revenue chart"><Icon name="analytics" /></a>
                                                    <a href=customers class="ib" aria-label=format!("Customers from {label}") title="Customers"><Icon name="customers" /></a>
                                                </td>
                                            </tr>
                                        }
                                    }).collect_view()}</tbody>
                                    <tfoot><tr>
                                        <td class="lbl"><b>"Total"</b></td>
                                        <td class="amt num">{fmt::int(total.customers)}</td>
                                        <td class="amt num">{fmt::int(total.trial_starts)}</td>
                                        <td class="amt num">{fmt::int(total.paying_customers)}</td>
                                        <td class="amt num">{total.conversion_to_paying.map(|value| format!("{value}%")).unwrap_or_else(|| "—".to_string())}</td>
                                        <td class="amt num">{usd(Some(total.revenue_day_0))}</td>
                                        <td class="amt num">{usd(Some(total.revenue_day_7))}</td>
                                        <td class="amt num">{usd(Some(total.revenue_day_30))}</td>
                                        <td class="amt num"><b>{usd(Some(total.revenue_to_date))}</b></td>
                                        <td class="amt num">{usd(total.revenue_per_customer)}</td>
                                        <td class="amt num">{total_spend_opt.map(fmt::usd).unwrap_or_else(|| "—".to_string())}</td>
                                        <td class="amt num">{roas(paid_to_date, total_spend_opt)}</td>
                                        <td class="amt num">{roas(paid_day7, total_spend_opt)}</td>
                                        <td class="amt num">{roas(paid_day30, total_spend_opt)}</td>
                                        <td></td>
                                    </tr></tfoot>
                                </table>
                            </div>
                        }
                    });
                    view! {
                        <>
                            {cards}
                            {if rows.is_empty() {
                                view! {
                                    <div class="empty">
                                        <h3>"No new customers in this range"</h3>
                                        <p>"Pick a longer range, or check that the app's SDK points at FullRevenue."</p>
                                    </div>
                                }.into_any()
                            } else {
                                table.into_any()
                            }}
                            <p class="fn">
                                {(incomplete7 || incomplete30).then(|| view! {
                                    <>{"* Still growing: some customers' first "}{if incomplete7 { "7" } else { "30" }}{" days have not ended. "}</>
                                })}
                                "Revenue is purchases and renewals minus refunds, in US dollars at the purchase date, ads excluded. Spend stays in this browser. "<Tag>"Beta"</Tag>" "
                                <a class="link-u" href=DOCS target="_blank" rel="noreferrer">"How attribution works"</a>
                            </p>
                        </>
                    }.into_any()
                })}
            </div>
        </Shell>
    }
}

fn chart_href(
    project: &str,
    group: &(&'static str, &'static str, &'static str, &'static str),
    row: &Row,
    start: &str,
    end: &str,
    media: Option<&str>,
    month: bool,
) -> String {
    let mut filters = Vec::<serde_json::Value>::new();
    if let Some(media) = media.filter(|_| group.0 != "media_source") {
        filters.push(serde_json::json!({ "name": "media_source", "values": [if media == NONE { "" } else { media }] }));
    }
    filters.push(serde_json::json!({ "name": group.2, "values": [row.key] }));
    let range = if month { "month" } else { "day" };
    format!(
        "/projects/{project}/charts/revenue?range=custom&start={start}&end={end}&res={range}&filters={}",
        fmt::encode_uri_component(&serde_json::to_string(&filters).unwrap_or_default())
    )
}

fn customers_href(
    project: &str,
    group: &(&'static str, &'static str, &'static str, &'static str),
    row: &Row,
    start: &str,
    end: &str,
    media: Option<&str>,
) -> String {
    let condition = if row.key.is_empty() {
        serde_json::json!({ "field": group.3, "operator": "isEmpty" })
    } else {
        serde_json::json!({ "field": group.3, "operator": "is", "value": row.key.clone() })
    };
    let mut conditions = Vec::new();
    if let Some(media) = media.filter(|_| group.0 != "media_source") {
        conditions.push(if media == NONE {
            serde_json::json!({ "field": "mediaSource", "operator": "isEmpty" })
        } else {
            serde_json::json!({ "field": "mediaSource", "operator": "is", "value": media })
        });
    }
    conditions.push(condition);
    conditions.push(serde_json::json!({ "field": "firstSeenAt", "operator": "between", "value": format!("{start},{end}T23:59:59Z") }));
    let filter = serde_json::json!({ "groups": [{ "conditions": conditions }] });
    format!(
        "/projects/{project}/customers?filter={}",
        fmt::encode_uri_component(&serde_json::to_string(&filter).unwrap_or_default())
    )
}

fn days_between(start: &str, end: &str) -> f64 {
    ((parse_day(end) - parse_day(start)) / DAY).round()
}

fn csv_cell(value: &str) -> String {
    if value.starts_with(['=', '+', '-', '@']) {
        return format!("'{value}");
    }
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        return format!("\"{}\"", value.replace('"', "\"\""));
    }
    value.to_string()
}

fn number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

fn csv(rows: &[Row], total: &Row, group: &str, spend: &HashMap<String, f64>) -> String {
    let header = [
        group,
        "new_customers",
        "trial_starts",
        "paying_customers",
        "conversion_to_paying_pct",
        "revenue_day_0",
        "revenue_day_7",
        "revenue_day_30",
        "revenue_to_date",
        "revenue_per_customer",
        "spend",
        "roas_to_date_pct",
        "roas_day_7_pct",
        "roas_day_30_pct",
    ];
    let paid = rows
        .iter()
        .filter(|row| spend.get(&row.key).copied().unwrap_or(0.0) > 0.0)
        .collect::<Vec<_>>();
    let total_spend = paid
        .iter()
        .map(|row| spend.get(&row.key).copied().unwrap_or(0.0))
        .sum::<f64>();
    let paid_revenue = |key: fn(&Row) -> f64| paid.iter().map(|row| key(row)).sum::<f64>();
    let line = |row: &Row, spent: Option<f64>| {
        let roas = |revenue: f64| {
            spent
                .filter(|spent| *spent > 0.0)
                .map(|spent| format!("{:.1}", revenue / spent * 100.0))
                .unwrap_or_default()
        };
        [
            row.label.clone(),
            number(row.customers),
            number(row.trial_starts),
            number(row.paying_customers),
            row.conversion_to_paying.map(number).unwrap_or_default(),
            number(row.revenue_day_0),
            number(row.revenue_day_7),
            number(row.revenue_day_30),
            number(row.revenue_to_date),
            row.revenue_per_customer.map(number).unwrap_or_default(),
            spent.map(number).unwrap_or_default(),
            roas(row.revenue_to_date),
            roas(row.revenue_day_7),
            roas(row.revenue_day_30),
        ]
        .into_iter()
        .map(|value| csv_cell(&value))
        .collect::<Vec<_>>()
        .join(",")
    };
    let mut out = vec![header.join(",")];
    for row in rows {
        out.push(line(row, spend.get(&row.key).copied()));
    }
    let mut total_line = line(total, (total_spend > 0.0).then_some(total_spend))
        .split(',')
        .map(str::to_string)
        .collect::<Vec<_>>();
    if total_spend > 0.0 {
        for (index, revenue) in [
            (11, paid_revenue(|row| row.revenue_to_date)),
            (12, paid_revenue(|row| row.revenue_day_7)),
            (13, paid_revenue(|row| row.revenue_day_30)),
        ] {
            if let Some(cell) = total_line.get_mut(index) {
                *cell = format!("{:.1}", revenue / total_spend * 100.0);
            }
        }
    }
    out.push(total_line.join(","));
    out.join("\r\n") + "\r\n"
}
