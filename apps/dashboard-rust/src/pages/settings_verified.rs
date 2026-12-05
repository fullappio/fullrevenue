//! Verified Metrics tab, ported from `apps/dashboard/src/pages/settings/VerifiedMetrics.tsx`:
//! `GET …/verified_metrics`, the production overview and 28-day histories behind the preview, the
//! metric order and visibility, project details, custom domain and Publish/Save draft.

use std::collections::HashMap;

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::icons::Icon;
use crate::components::ui::Field;
use crate::fmt;
use crate::pages::overview::sparkline;
use crate::pages::settings_bits::{CopyButton, StatusLine};
use crate::pages::settings_lib::base;
use crate::pages::settings_ui::Switch;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Metric {
    #[serde(default)]
    id: String,
    #[serde(default)]
    visible: bool,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct DnsRecord {
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    value: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Certificate {
    #[serde(default)]
    managed: String,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct CustomDomain {
    #[serde(default)]
    domain: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    verified_at: Option<f64>,
    #[serde(default)]
    checked_at: Option<f64>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    dns: Vec<DnsRecord>,
    #[serde(default)]
    certificate: Certificate,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Settings {
    #[serde(default)]
    status: String,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    chart_type: String,
    #[serde(default)]
    custom_domain: Option<CustomDomain>,
    #[serde(default)]
    metrics: Vec<Metric>,
    #[serde(default)]
    show_icon: bool,
    #[serde(default)]
    icon_asset_id: Option<String>,
    #[serde(default)]
    show_store_links: bool,
    #[serde(default)]
    app_store_url: Option<String>,
    #[serde(default)]
    play_store_url: Option<String>,
    #[serde(default)]
    url: String,
    #[serde(default)]
    published_at: Option<f64>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Overview {
    #[serde(default)]
    metrics: Vec<OverviewMetric>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct OverviewMetric {
    #[serde(default)]
    id: String,
    #[serde(default)]
    value: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct History {
    #[serde(default)]
    values: Option<Vec<HistoryPoint>>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct HistoryPoint {
    #[serde(default)]
    value: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct Media {
    #[serde(default)]
    id: String,
    #[serde(default)]
    object_name: String,
    #[serde(default)]
    original_name: String,
    #[serde(default)]
    asset_base_url: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
struct MediaPage {
    #[serde(default)]
    items: Vec<Media>,
}

fn label(id: &str) -> (&'static str, &'static str) {
    match id {
        "mrr" => ("MRR", "$"),
        "revenue" => ("Revenue", "$"),
        "active_subscriptions" => ("Active subscriptions", "#"),
        "active_trials" => ("Active trials", "#"),
        "new_customers" => ("New customers", "#"),
        "active_users" => ("Active customers", "#"),
        _ => ("Metric", "#"),
    }
}

fn status_label(status: &str) -> &'static str {
    match status {
        "published" => "Published",
        "inactive" => "Inactive",
        _ => "Never published",
    }
}

fn host_of(url: &str) -> String {
    match url.find("/verified/") {
        Some(index) => format!("{}/verified/", &url[..index]),
        None => url.to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn draft_json(
    slug: &str,
    display_name: &str,
    chart_type: &str,
    metrics: &[Metric],
    show_icon: bool,
    icon_asset_id: &Option<String>,
    show_store_links: bool,
    app_store_url: &Option<String>,
    play_store_url: &Option<String>,
) -> serde_json::Value {
    serde_json::json!({
        "slug": slug,
        "display_name": display_name,
        "chart_type": chart_type,
        "metrics": metrics,
        "show_icon": show_icon,
        "icon_asset_id": icon_asset_id,
        "show_store_links": show_store_links,
        "app_store_url": app_store_url.clone().filter(|url| !url.is_empty()),
        "play_store_url": play_store_url.clone().filter(|url| !url.is_empty()),
    })
}

#[allow(clippy::too_many_arguments)]
fn apply(
    s: Settings,
    settings: RwSignal<Option<Settings>>,
    slug: RwSignal<String>,
    display_name: RwSignal<String>,
    chart_type: RwSignal<String>,
    metrics: RwSignal<Vec<Metric>>,
    show_icon: RwSignal<bool>,
    icon_asset_id: RwSignal<Option<String>>,
    show_store_links: RwSignal<bool>,
    app_store_url: RwSignal<Option<String>>,
    play_store_url: RwSignal<Option<String>>,
) {
    slug.set(s.slug.clone());
    display_name.set(s.display_name.clone());
    chart_type.set(s.chart_type.clone());
    metrics.set(s.metrics.clone());
    show_icon.set(s.show_icon);
    icon_asset_id.set(s.icon_asset_id.clone());
    show_store_links.set(s.show_store_links);
    app_store_url.set(s.app_store_url.clone());
    play_store_url.set(s.play_store_url.clone());
    settings.set(Some(s));
}

#[component]
pub fn VerifiedMetricsTab(project_id: String) -> impl IntoView {
    let settings = RwSignal::new(None::<Settings>);
    let load_error = RwSignal::new(None::<String>);
    let slug = RwSignal::new(String::new());
    let display_name = RwSignal::new(String::new());
    let chart_type = RwSignal::new("number_sparkline".to_string());
    let metrics = RwSignal::new(Vec::<Metric>::new());
    let show_icon = RwSignal::new(false);
    let icon_asset_id = RwSignal::new(None::<String>);
    let show_store_links = RwSignal::new(false);
    let app_store_url = RwSignal::new(None::<String>);
    let play_store_url = RwSignal::new(None::<String>);
    let media = RwSignal::new(Vec::<Media>::new());
    let overview = RwSignal::new(HashMap::<String, f64>::new());
    let histories = RwSignal::new(HashMap::<String, Vec<f64>>::new());
    let busy = RwSignal::new(None::<String>);
    let action_error = RwSignal::new(None::<String>);
    let unpublishing = RwSignal::new(false);
    let domain_value = RwSignal::new(String::new());
    let domain_busy = RwSignal::new(false);
    let domain_error = RwSignal::new(None::<String>);

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_load.clone();
        spawn_local(async move {
            match api::get::<Settings>(&format!("{}/verified_metrics", base(&path))).await {
                Ok(answer) => {
                    domain_value.set(
                        answer
                            .custom_domain
                            .as_ref()
                            .map(|domain| domain.domain.clone())
                            .unwrap_or_default(),
                    );
                    apply(
                        answer,
                        settings,
                        slug,
                        display_name,
                        chart_type,
                        metrics,
                        show_icon,
                        icon_asset_id,
                        show_store_links,
                        app_store_url,
                        play_store_url,
                    );
                }
                Err(failure) => load_error.set(Some(failure.message)),
            }
        });
    });
    let project_for_overview = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_overview.clone();
        spawn_local(async move {
            if let Ok(answer) = api::get::<Overview>(&format!(
                "/v2/projects/{path}/metrics/overview?environment=production"
            ))
            .await
            {
                overview.set(
                    answer
                        .metrics
                        .into_iter()
                        .map(|metric| (metric.id, metric.value))
                        .collect(),
                );
            }
        });
    });
    let project_for_history = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_history.clone();
        spawn_local(async move {
            let mut out = HashMap::new();
            for id in [
                "mrr",
                "revenue",
                "active_subscriptions",
                "active_trials",
                "new_customers",
                "active_users",
            ] {
                if let Ok(answer) = api::get::<History>(&format!("/v2/projects/{path}/metrics/history?metric={id}&days=28&environment=production")).await {
                    out.insert(id.to_string(), answer.values.unwrap_or_default().into_iter().map(|point| point.value).collect::<Vec<_>>());
                }
            }
            histories.set(out);
        });
    });
    let project_for_media = project_id.clone();
    Effect::new(move |_| {
        let path = project_for_media.clone();
        spawn_local(async move {
            if let Ok(page) = api::get::<MediaPage>(&format!("{}/media_assets", base(&path))).await
            {
                media.set(page.items);
            }
        });
    });

    let dirty = move || {
        let Some(s) = settings.get() else {
            return false;
        };
        slug.get() != s.slug
            || display_name.get() != s.display_name
            || chart_type.get() != s.chart_type
            || metrics.get() != s.metrics
            || show_icon.get() != s.show_icon
            || icon_asset_id.get() != s.icon_asset_id
            || show_store_links.get() != s.show_store_links
            || app_store_url.get() != s.app_store_url
            || play_store_url.get() != s.play_store_url
    };
    let project_for_save = project_id.clone();
    let send = Callback::new(move |kind: &'static str| {
        if busy.get_untracked().is_some() {
            return;
        }
        busy.set(Some(kind.to_string()));
        action_error.set(None);
        let path = project_for_save.clone();
        let body = draft_json(
            &slug.get_untracked(),
            &display_name.get_untracked(),
            &chart_type.get_untracked(),
            &metrics.get_untracked(),
            show_icon.get_untracked(),
            &icon_asset_id.get_untracked(),
            show_store_links.get_untracked(),
            &app_store_url.get_untracked(),
            &play_store_url.get_untracked(),
        );
        let suffix = if kind == "publish" {
            "/actions/publish"
        } else {
            ""
        };
        spawn_local(async move {
            match api::post::<Settings, _>(
                &format!("{}/verified_metrics{suffix}", base(&path)),
                &body,
            )
            .await
            {
                Ok(answer) => {
                    domain_value.set(
                        answer
                            .custom_domain
                            .as_ref()
                            .map(|domain| domain.domain.clone())
                            .unwrap_or_default(),
                    );
                    apply(
                        answer,
                        settings,
                        slug,
                        display_name,
                        chart_type,
                        metrics,
                        show_icon,
                        icon_asset_id,
                        show_store_links,
                        app_store_url,
                        play_store_url,
                    );
                }
                Err(failure) => action_error.set(Some(failure.message)),
            }
            busy.set(None);
        });
    });

    let project_for_domain_save = project_id.clone();
    let save_domain = Callback::new(move |()| {
        let value = domain_value.get_untracked().trim().to_lowercase();
        let Some(s) = settings.get_untracked() else {
            return;
        };
        if value.is_empty()
            || Some(value.clone()) == s.custom_domain.as_ref().map(|domain| domain.domain.clone())
        {
            return;
        }
        domain_busy.set(true);
        domain_error.set(None);
        let path = project_for_domain_save.clone();
        spawn_local(async move {
            match api::put::<Settings, _>(
                &format!("{}/verified_metrics/domain", base(&path)),
                &serde_json::json!({ "custom_domain": value }),
            )
            .await
            {
                Ok(answer) => {
                    if let Some(domain) = &answer.custom_domain {
                        domain_value.set(domain.domain.clone());
                    }
                    if let Some(mut current) = settings.get_untracked() {
                        current.custom_domain = answer.custom_domain;
                        settings.set(Some(current));
                    }
                }
                Err(failure) => domain_error.set(Some(failure.message)),
            }
            domain_busy.set(false);
        });
    });
    let project_for_domain_remove = project_id.clone();
    let remove_domain = Callback::new(move |()| {
        domain_busy.set(true);
        let path = project_for_domain_remove.clone();
        spawn_local(async move {
            if let Ok(answer) = api::put::<Settings, _>(
                &format!("{}/verified_metrics/domain", base(&path)),
                &serde_json::json!({ "custom_domain": null }),
            )
            .await
            {
                domain_value.set(String::new());
                if let Some(mut current) = settings.get_untracked() {
                    current.custom_domain = answer.custom_domain;
                    settings.set(Some(current));
                }
            }
            domain_busy.set(false);
        });
    });
    let project_for_domain_verify = project_id.clone();
    let verify_domain = Callback::new(move |()| {
        domain_busy.set(true);
        let path = project_for_domain_verify.clone();
        spawn_local(async move {
            if let Ok(answer) = api::post_empty::<Settings>(&format!(
                "{}/verified_metrics/domain/actions/verify",
                base(&path)
            ))
            .await
            {
                if let Some(mut current) = settings.get_untracked() {
                    current.custom_domain = answer.custom_domain;
                    settings.set(Some(current));
                }
            }
            domain_busy.set(false);
        });
    });
    let project_for_unpublish = project_id.clone();
    let unpublish = Callback::new(move |()| {
        let path = project_for_unpublish.clone();
        spawn_local(async move {
            if let Ok(answer) = api::post_empty::<Settings>(&format!(
                "{}/verified_metrics/actions/unpublish",
                base(&path)
            ))
            .await
            {
                apply(
                    answer,
                    settings,
                    slug,
                    display_name,
                    chart_type,
                    metrics,
                    show_icon,
                    icon_asset_id,
                    show_store_links,
                    app_store_url,
                    play_store_url,
                );
            }
            unpublishing.set(false);
        });
    });
    let project_for_discard = project_id.clone();
    let _ = project_for_discard;

    let move_metric = move |index: usize, by: i64| {
        metrics.update(|list| {
            if list.is_empty() {
                return;
            }
            let target = (index as i64 + by).clamp(0, list.len() as i64 - 1) as usize;
            if index != target {
                let item = list.remove(index);
                list.insert(target, item);
            }
        });
    };
    let toggle_metric = move |index: usize, visible: bool| {
        metrics.update(|list| {
            if let Some(metric) = list.get_mut(index) {
                metric.visible = visible;
            }
        });
    };

    view! {
        {move || load_error.get().map(|message| view! {
            <div class="banner err" role="alert">"Verified Metrics could not be loaded: "{message}</div>
        })}
        {move || (settings.get().is_none() && load_error.get().is_none()).then(|| view! {
            <div class="panel pb subtle">"Loading…"</div>
        })}
        {move || settings.get().map(|s| {
            let live = s.status == "published";
            let host = host_of(&s.url);
            let status_class = if live { "vm-status live" } else { "vm-status" };
            let chart_hint = match chart_type.get().as_str() {
                "numbers_only" => "The numbers alone.",
                "line" => "A larger chart of the last 12 months, one point per month. Active customers has no monthly history.",
                _ => "Each number with its last 28 days.",
            };
            let domain = s.custom_domain.clone();
            let domain_saved = domain.as_ref().map(|domain| domain.domain.clone());
            let has_domain = domain.is_some();
            view! {
                <div class="vm-layout">
                    <div class="stack">
                        <section class="panel">
                            <div class="ph"><b>"Verified Metrics"</b><span class=status_class><i></i>{status_label(&s.status)}</span></div>
                            <div class="pb stack">
                                <p class="section-sub">"A public page with your production numbers, computed by FullRevenue from store receipts and notifications. It shows totals only: no customers and no sandbox purchases."</p>
                                {live.then(|| view! {
                                    <div class="hrow">
                                        <a class="btn btn-line" href=s.url.clone() target="_blank" rel="noreferrer"><Icon name="link" />"Open page"</a>
                                        <CopyButton value=s.url.clone() label="page URL".to_string() />
                                    </div>
                                })}
                                <div class="field">
                                    <label for="vm-slug">"Share URL"</label>
                                    <div class="vm-url">
                                        <span>{host.clone()}</span>
                                        <input id="vm-slug" maxlength="40" spellcheck="false" prop:value=move || slug.get() on:input=move |event| slug.set(event_target_value(&event).to_lowercase().replace(' ', "-")) />
                                    </div>
                                    <span class="hint">"3 to 40 characters: a-z, 0-9 and dashes."</span>
                                </div>
                                <Field label="Display name" html_for="vm-name">
                                    <input id="vm-name" class="input" maxlength="60" prop:value=move || display_name.get() on:input=move |event| display_name.set(event_target_value(&event)) />
                                </Field>
                                <div class="field">
                                    <label for="vm-chart">"Chart type"</label>
                                    <select id="vm-chart" class="select" prop:value=move || chart_type.get() on:change=move |event| chart_type.set(event_target_value(&event))>
                                        <option value="number_sparkline">"Number & sparklines"</option>
                                        <option value="numbers_only">"Only numbers"</option>
                                        <option value="line">"Line charts"</option>
                                    </select>
                                    <span class="hint">{chart_hint}</span>
                                </div>
                            </div>
                        </section>
                        <section class="panel">
                            <div class="ph"><b>"Metrics"</b><span class="subtle">{move || format!("{} of 6 shown", metrics.get().iter().filter(|metric| metric.visible).count())}</span></div>
                            <div class="pb">
                                <ol class="vm-metrics" aria-label="Metric order and visibility">
                                    {move || metrics.get().into_iter().enumerate().map(|(index, metric)| {
                                        let (name, _) = label(&metric.id);
                                        let last = metrics.get().len().saturating_sub(1);
                                        view! {
                                            <li class=if metric.visible { "" } else { "off" }>
                                                <b>{name}</b>
                                                <button type="button" class="ib" aria-label=format!("Move {name} up") disabled=index == 0 on:click=move |_| move_metric(index, -1)><Icon name="up" /></button>
                                                <button type="button" class="ib" aria-label=format!("Move {name} down") disabled=index == last on:click=move |_| move_metric(index, 1)><Icon name="down" /></button>
                                                <Switch checked=Signal::derive(move || metric.visible) label=if metric.visible { "Shown".to_string() } else { "Hidden".to_string() } on_click=Callback::new(move |visible| toggle_metric(index, visible)) />
                                            </li>
                                        }
                                    }).collect_view()}
                                </ol>
                            </div>
                        </section>
                        <section class="panel">
                            <div class="ph"><b>"Project details"</b></div>
                            <div class="pb stack">
                                <Switch checked=Signal::derive(move || show_icon.get()) label="Show project icon".to_string() on_click=Callback::new(move |visible| show_icon.set(visible)) />
                                {move || show_icon.get().then(|| {
                                    let images = media.get();
                                    let current = icon_asset_id.get();
                                    let icon = images.iter().find(|image| Some(&image.id) == current.as_ref());
                                    view! {
                                        <div class="hrow">
                                            {icon.map(|icon| view! { <img src=format!("{}/{}", icon.asset_base_url, icon.object_name) alt="" width="40" height="40" style="border: 1px solid var(--border); object-fit: cover;" /> })}
                                            <select class="select" aria-label="Project icon" style="max-width: 260px;" prop:value=move || icon_asset_id.get().unwrap_or_default() on:change=move |event| icon_asset_id.set((!event_target_value(&event).is_empty()).then(|| event_target_value(&event)))>
                                                <option value="">"Choose an uploaded image…"</option>
                                                {images.into_iter().map(|image| view! { <option value=image.id.clone()>{image.original_name}</option> }).collect_view()}
                                            </select>
                                            <button type="button" class="btn btn-line">"Upload"</button>
                                        </div>
                                    }
                                })}
                                <Switch checked=Signal::derive(move || show_store_links.get()) label="Show store links".to_string() on_click=Callback::new(move |visible| show_store_links.set(visible)) />
                                {move || show_store_links.get().then(|| view! {
                                    <>
                                        <Field label="App Store URL" html_for="vm-ios">
                                            <input id="vm-ios" class="input mono" placeholder="https://apps.apple.com/app/id…" prop:value=move || app_store_url.get().unwrap_or_default() on:input=move |event| app_store_url.set(Some(event_target_value(&event))) />
                                        </Field>
                                        <Field label="Google Play URL" html_for="vm-play">
                                            <input id="vm-play" class="input mono" placeholder="https://play.google.com/store/apps/details?id=…" prop:value=move || play_store_url.get().unwrap_or_default() on:input=move |event| play_store_url.set(Some(event_target_value(&event))) />
                                        </Field>
                                    </>
                                })}
                            </div>
                        </section>
                        <section class="panel" aria-labelledby="vm-domain-h">
                            <div class="ph">
                                <b id="vm-domain-h">"Custom domain"</b>
                                {domain.as_ref().map(|domain| {
                                    let text = if domain.status == "verified" { "Verified" } else if domain.status == "failed" { "Not verified" } else { "Pending" };
                                    view! { <span class="subtle">{text}</span> }
                                })}
                            </div>
                            <div class="pb stack">
                                <form class="stack" on:submit=move |event| { event.prevent_default(); save_domain.run(()); }>
                                    <div class="field">
                                        <label for="vm-domain">"Domain"</label>
                                        <div class="hrow">
                                            <input id="vm-domain" class="input mono" spellcheck="false" autocapitalize="off" placeholder="metrics.yourapp.com" prop:value=move || domain_value.get() on:input=move |event| domain_value.set(event_target_value(&event)) />
                                            <button type="submit" class="btn btn-dark" disabled=move || domain_busy.get() || domain_value.get().trim().is_empty() || domain_saved.clone() == Some(domain_value.get().trim().to_lowercase())>
                                                {if domain_busy.get() { "Saving…" } else { "Save domain" }}
                                            </button>
                                            {has_domain.then(|| view! { <button type="button" class="btn btn-line" disabled=move || domain_busy.get() on:click=move |_| remove_domain.run(())>"Remove"</button> })}
                                        </div>
                                        <span class="hint">"A subdomain you own, such as metrics.yourapp.com. Your page then also answers at its root."</span>
                                        {move || domain_error.get().map(|message| view! { <span class="err" role="alert">{message}</span> })}
                                    </div>
                                </form>
                                {domain.clone().map(|domain| {
                                    let status = domain.status.clone();
                                    let verified = status == "verified";
                                    let failed = status == "failed";
                                    let tone = if verified { "ok" } else if failed { "bad" } else { "idle" };
                                    let domain_name = domain.domain.clone();
                                    let verified_at = domain.verified_at;
                                    let checked_at = domain.checked_at;
                                    let domain_error_text = domain.error.clone();
                                    let cert_managed = domain.certificate.managed.clone();
                                    let cert_status = domain.certificate.status.clone();
                                    let status_text = if verified {
                                        format!("Verified {}. The page answers on {}.", verified_at.map(|at| fmt::ago(at, js_sys::Date::now())).unwrap_or_default(), domain_name)
                                    } else if failed {
                                        format!("Not verified{}: {}", checked_at.map(|at| format!(" (checked {})", fmt::ago(at, js_sys::Date::now()))).unwrap_or_default(), domain_error_text.clone().unwrap_or_else(|| "the records were not found.".to_string()))
                                    } else {
                                        "Pending: add the records, then verify.".to_string()
                                    };
                                    let verify_label = if verified { "Check again" } else { "Verify" };
                                    let cert_tone = if cert_status.as_deref() == Some("active") { "ok" } else { "idle" };
                                    let cert_text = if cert_status.as_deref() == Some("active") { "TLS certificate active.".to_string() } else { format!("TLS certificate {}. It is issued a few minutes after the CNAME resolves; press Check again to refresh.", cert_status.clone().unwrap_or_else(|| "pending".to_string())) };
                                    view! {
                                        <>
                                            <p class="section-sub">"Add these two records at your DNS provider, then press Verify. DNS changes can take a few minutes to show."</p>
                                            <div class="tbl">
                                                <table class="vm-dns" aria-label="DNS records">
                                                    <thead><tr><th>"Type"</th><th>"Name"</th><th>"Value"</th></tr></thead>
                                                    <tbody>{domain.dns.iter().map(|record| {
                                                        let kind = record.kind.clone();
                                                        view! {
                                                            <tr>
                                                                <td class="mono">{record.kind.clone()}</td>
                                                                <td class="id"><span class="hrow"><span class="vm-dns-v">{record.name.clone()}</span><CopyButton value=record.name.clone() label=format!("Copy {kind} name") /></span></td>
                                                                <td class="id"><span class="hrow"><span class="vm-dns-v" title=record.value.clone()>{record.value.clone()}</span><CopyButton value=record.value.clone() label=format!("Copy {kind} value") /></span></td>
                                                            </tr>
                                                        }
                                                    }).collect_view()}</tbody>
                                                </table>
                                            </div>
                                            <div class="hrow between">
                                                <StatusLine tone=tone>
                                                    {status_text}
                                                </StatusLine>
                                                <button type="button" class="btn btn-line" disabled=move || domain_busy.get() on:click=move |_| verify_domain.run(())>{if domain_busy.get() { "Checking…" } else { verify_label }}</button>
                                            </div>
                                            {(verified && cert_managed == "automatic").then(|| view! {
                                                <StatusLine tone=cert_tone>{cert_text}</StatusLine>
                                            })}
                                        </>
                                    }
                                })}
                            </div>
                        </section>
                        {move || action_error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                        <div class="hrow">
                            <button type="button" class="btn btn-dark" disabled=move || busy.get().is_some() || (!dirty() && live) on:click=move |_| send.run("publish")>
                                {if busy.get().as_deref() == Some("publish") { "Publishing…" } else if live { "Publish changes" } else { "Publish" }}
                            </button>
                            {(!live).then(|| view! {
                                <button type="button" class="btn btn-line" disabled=move || busy.get().is_some() || !dirty() on:click=move |_| send.run("save")>{if busy.get().as_deref() == Some("save") { "Saving…" } else { "Save draft" }}</button>
                            })}
                            {live.then(|| view! {
                                <button type="button" class="btn btn-line" disabled=move || busy.get().is_some() on:click=move |_| unpublishing.set(true)>"Unpublish"</button>
                            })}
                            {move || dirty().then(|| view! {
                                <button type="button" class="btn btn-ghost" disabled=move || busy.get().is_some() on:click=move |_| {
                                    if let Some(s) = settings.get_untracked() {
                                        apply(s, settings, slug, display_name, chart_type, metrics, show_icon, icon_asset_id, show_store_links, app_store_url, play_store_url);
                                        action_error.set(None);
                                    }
                                }>"Discard"</button>
                            })}
                            {s.published_at.map(|at| view! { <span class="subtle">{format!("Last published {}", fmt::date_time(at))}</span> })}
                        </div>
                    </div>
                    <aside class="vm-preview" aria-label="Preview">
                        <div class="vm-ph"><Icon name="globe" />{host.clone()}{slug.get()}</div>
                        <div class="vm-pb">
                            <span class="vm-status live"><i></i>"Verified by FullRevenue"</span>
                            <h3>{if display_name.get().is_empty() { "Your app".to_string() } else { display_name.get() }}</h3>
                            {move || {
                                let shown = metrics.get().into_iter().filter(|metric| metric.visible).collect::<Vec<_>>();
                                if shown.is_empty() {
                                    return view! { <p class="subtle">"Turn on at least one metric."</p> }.into_any();
                                }
                                let values = overview.get();
                                let sparklines = histories.get();
                                let cells = shown.iter().map(|metric| {
                                    let (name, unit) = label(&metric.id);
                                    let value = values.get(&metric.id).copied().unwrap_or(0.0);
                                    let shown_value = if unit == "$" { fmt::usd_locale(value, false) } else { fmt::int(value) };
                                    let spark = if chart_type.get() == "number_sparkline" {
                                        sparklines.get(&metric.id).map(|values| sparkline(values)).unwrap_or_else(|| sparkline(&[]))
                                    } else {
                                        ().into_any()
                                    };
                                    view! {
                                        <div>
                                            <div class="l">{name}</div>
                                            <div class="v">{shown_value}</div>
                                            {spark}
                                        </div>
                                    }
                                }).collect_view();
                                view! { <div class="vm-cells">{cells}</div> }.into_any()
                            }}
                            {move || (show_store_links.get() && (app_store_url.get().is_some() || play_store_url.get().is_some())).then(|| view! {
                                <div class="hrow" style="margin-top: 12px;">
                                    {app_store_url.get().filter(|url| !url.is_empty()).map(|_| view! { <span class="btn btn-line">"App Store"</span> })}
                                    {play_store_url.get().filter(|url| !url.is_empty()).map(|_| view! { <span class="btn btn-line">"Google Play"</span> })}
                                </div>
                            })}
                            <p class="subtle" style="margin-top: 12px; font-size: 12px;">"Production numbers right now. The public page refreshes every 15 minutes."</p>
                        </div>
                    </aside>
                </div>
                {move || unpublishing.get().then(|| view! {
                    <UnpublishDialog on_confirm=unpublish on_close=Callback::new(move |_| unpublishing.set(false)) url=s.url.clone() />
                })}
            }
        })}
    }
}

#[component]
fn UnpublishDialog(url: String, on_confirm: Callback<()>, on_close: Callback<()>) -> impl IntoView {
    let footer = view! {
        <button type="button" class="btn btn-line" on:click=move |_| on_close.run(())>"Cancel"</button>
        <button type="button" class="btn btn-dark" on:click=move |_| on_confirm.run(())>"Unpublish"</button>
    }.into_any();
    view! {
        <crate::components::ui::Dialog title="Unpublish your page?" footer=footer on_close=on_close>
            <div class="confirm">{format!("{url} stops answering at once. Links shared before show a \"not found\" page. You can publish again later with the same URL.")}</div>
        </crate::components::ui::Dialog>
    }
}
