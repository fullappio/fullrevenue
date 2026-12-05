//! Deep Links & First-Party Attribution dashboard page (Grovs.io-style).
//! Manage Universal Links / App Links configuration, create campaign/referral short links,
//! preview AASA/assetlinks, and inspect revenue-connected link analytics.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use serde::Deserialize;
use serde_json::{json, Value};
use wasm_bindgen_futures::spawn_local;

use crate::api;
use crate::components::ui::{PageHead, Panel, Tag};
use crate::pages::shell::Shell;

#[derive(Clone, Debug, Default, Deserialize)]
struct DeepLinkConfig {
    #[serde(default)]
    domain: Option<String>,
    #[serde(default)]
    apple_team_id: Option<String>,
    #[serde(default)]
    android_sha256_fingerprints: Vec<String>,
    #[serde(default)]
    default_scheme: Option<String>,
    #[serde(default)]
    fallback_url: Option<String>,
    #[serde(default)]
    probabilistic_matching: bool,
    #[serde(default)]
    attribution_window_minutes: i32,
    #[serde(default)]
    aasa_preview: Value,
    #[serde(default)]
    assetlinks_preview: Value,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct LinkStats {
    #[serde(default)]
    clicks: i64,
    #[serde(default)]
    installs: i64,
    #[serde(default)]
    revenue_usd_cents: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct LinkUtm {
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    campaign: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct DeepLinkItem {
    #[serde(default)]
    id: String,
    #[serde(default)]
    short_url: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    route_path: String,
    #[serde(default)]
    utm: LinkUtm,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    stats: Option<LinkStats>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct LinksListResponse {
    #[serde(default)]
    items: Vec<DeepLinkItem>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct OverviewStats {
    #[serde(default)]
    links_count: usize,
    #[serde(default)]
    total_clicks: i64,
    #[serde(default)]
    total_installs: i64,
    #[serde(default)]
    total_attributions: i64,
    #[serde(default)]
    total_revenue_usd_cents: i64,
}

#[component]
pub fn DeepLinksPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let project = params.read().get("id").unwrap_or_default();
            view! { <DeepLinksRoute project_id=project /> }
        }}
    }
}

#[component]
fn DeepLinksRoute(project_id: String) -> impl IntoView {
    let config = RwSignal::new(None::<DeepLinkConfig>);
    let links = RwSignal::new(Vec::<DeepLinkItem>::new());
    let overview = RwSignal::new(OverviewStats::default());
    let notice = RwSignal::new(None::<String>);
    let reload = RwSignal::new(0u32);
    let busy = RwSignal::new(false);

    // Config form signals.
    let domain = RwSignal::new(String::new());
    let apple_team_id = RwSignal::new(String::new());
    let android_fps = RwSignal::new(String::new());
    let default_scheme = RwSignal::new(String::new());
    let fallback_url = RwSignal::new(String::new());
    let probabilistic = RwSignal::new(true);
    let window_mins = RwSignal::new("30".to_string());

    // Create link form signals.
    let creating = RwSignal::new(false);
    let new_slug = RwSignal::new(String::new());
    let new_name = RwSignal::new(String::new());
    let new_route = RwSignal::new("/".to_string());
    let new_utm_source = RwSignal::new(String::new());
    let new_utm_campaign = RwSignal::new(String::new());
    let new_og_title = RwSignal::new(String::new());
    let new_ios_url = RwSignal::new(String::new());
    let new_android_url = RwSignal::new(String::new());

    let pid_load = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let pid = pid_load.clone();
        spawn_local(async move {
            if let Ok(cfg) =
                api::get::<DeepLinkConfig>(&format!("/v2/projects/{pid}/deep_links/config")).await
            {
                domain.set(cfg.domain.clone().unwrap_or_default());
                apple_team_id.set(cfg.apple_team_id.clone().unwrap_or_default());
                android_fps.set(cfg.android_sha256_fingerprints.join("\n"));
                default_scheme.set(cfg.default_scheme.clone().unwrap_or_default());
                fallback_url.set(cfg.fallback_url.clone().unwrap_or_default());
                probabilistic.set(cfg.probabilistic_matching);
                window_mins.set(cfg.attribution_window_minutes.to_string());
                config.set(Some(cfg));
            }
            if let Ok(list) =
                api::get::<LinksListResponse>(&format!("/v2/projects/{pid}/deep_links")).await
            {
                links.set(list.items);
            }
            if let Ok(ov) = api::get::<OverviewStats>(&format!(
                "/v2/projects/{pid}/deep_links/analytics/overview"
            ))
            .await
            {
                overview.set(ov);
            }
        });
    });

    let pid_cfg = project_id.clone();
    let on_save_config = move |_| {
        let pid = pid_cfg.clone();
        let fps: Vec<String> = android_fps
            .get()
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let win = window_mins.get().trim().parse::<i32>().unwrap_or(30);
        let body = json!({
            "domain": empty_to_null(&domain.get()),
            "apple_team_id": empty_to_null(&apple_team_id.get()),
            "android_sha256_fingerprints": fps,
            "default_scheme": empty_to_null(&default_scheme.get()),
            "fallback_url": empty_to_null(&fallback_url.get()),
            "probabilistic_matching": probabilistic.get(),
            "attribution_window_minutes": win,
        });
        busy.set(true);
        notice.set(None);
        spawn_local(async move {
            match api::put::<DeepLinkConfig, _>(
                &format!("/v2/projects/{pid}/deep_links/config"),
                &body,
            )
            .await
            {
                Ok(saved) => {
                    config.set(Some(saved));
                    notice.set(Some("Deep link configuration saved.".to_string()));
                }
                Err(err) => notice.set(Some(err.message)),
            }
            busy.set(false);
        });
    };

    let pid_create = project_id.clone();
    let on_create_link = move |_| {
        let pid = pid_create.clone();
        let body = json!({
            "slug": empty_to_null(&new_slug.get()),
            "name": empty_to_null(&new_name.get()),
            "route_path": new_route.get(),
            "utm_source": empty_to_null(&new_utm_source.get()),
            "utm_campaign": empty_to_null(&new_utm_campaign.get()),
            "og_title": empty_to_null(&new_og_title.get()),
            "ios_fallback_url": empty_to_null(&new_ios_url.get()),
            "android_fallback_url": empty_to_null(&new_android_url.get()),
        });
        busy.set(true);
        notice.set(None);
        spawn_local(async move {
            match api::post::<DeepLinkItem, _>(&format!("/v2/projects/{pid}/deep_links"), &body)
                .await
            {
                Ok(_) => {
                    creating.set(false);
                    new_slug.set(String::new());
                    new_name.set(String::new());
                    reload.update(|n| *n += 1);
                    notice.set(Some("Deep link created.".to_string()));
                }
                Err(err) => notice.set(Some(err.message)),
            }
            busy.set(false);
        });
    };

    let pid_shell = project_id.clone();
    let pid_del = project_id.clone();
    view! {
        <Shell title="Deep Links" project_id=pid_shell>
            <div class="page">
                <PageHead
                    title="Deep Links & Attribution"
                    sub="First-party Universal Links, Android App Links, deferred deep linking (Play Install Referrer + GDPR-safe matching) and verified revenue attribution."
                    actions=view! {
                        <button type="button" class="btn btn-gold" on:click=move |_| creating.set(!creating.get())>
                            "+ New deep link"
                        </button>
                    }.into_any()
                />

                {move || notice.get().map(|m| view! { <div class="alert" style="margin-bottom:14px">{m}</div> })}

                <div style="display:grid;grid-template-columns:repeat(5,1fr);gap:12px;margin-bottom:16px">
                    <div class="card" style="padding:14px"><div class="muted" style="font-size:12px">"Active Links"</div><div style="font-size:22px;font-weight:700">{move || overview.get().links_count}</div></div>
                    <div class="card" style="padding:14px"><div class="muted" style="font-size:12px">"Clicks"</div><div style="font-size:22px;font-weight:700">{move || overview.get().total_clicks}</div></div>
                    <div class="card" style="padding:14px"><div class="muted" style="font-size:12px">"Installs"</div><div style="font-size:22px;font-weight:700">{move || overview.get().total_installs}</div></div>
                    <div class="card" style="padding:14px"><div class="muted" style="font-size:12px">"Attributions"</div><div style="font-size:22px;font-weight:700">{move || overview.get().total_attributions}</div></div>
                    <div class="card" style="padding:14px"><div class="muted" style="font-size:12px">"Attributed Revenue"</div><div style="font-size:22px;font-weight:700">{move || format!("${:.2}", overview.get().total_revenue_usd_cents as f64 / 100.0)}</div></div>
                </div>

                {move || {
                    let on_create = on_create_link.clone();
                    creating.get().then(move || view! {
                    <Panel title="Create short deep link">
                        <div style="display:grid;grid-template-columns:repeat(3,1fr);gap:12px;margin-bottom:12px">
                            <label style="display:flex;flex-direction:column;gap:4px">
                                <span>"Name"</span>
                                <input class="in" placeholder="Summer Promo" prop:value=move || new_name.get() on:input=move |ev| new_name.set(event_target_value(&ev)) />
                            </label>
                            <label style="display:flex;flex-direction:column;gap:4px">
                                <span>"Slug (optional)"</span>
                                <input class="in" placeholder="summer-2026" prop:value=move || new_slug.get() on:input=move |ev| new_slug.set(event_target_value(&ev)) />
                            </label>
                            <label style="display:flex;flex-direction:column;gap:4px">
                                <span>"In-app route"</span>
                                <input class="in" placeholder="/offers/summer" prop:value=move || new_route.get() on:input=move |ev| new_route.set(event_target_value(&ev)) />
                            </label>
                            <label style="display:flex;flex-direction:column;gap:4px">
                                <span>"UTM Source"</span>
                                <input class="in" placeholder="instagram" prop:value=move || new_utm_source.get() on:input=move |ev| new_utm_source.set(event_target_value(&ev)) />
                            </label>
                            <label style="display:flex;flex-direction:column;gap:4px">
                                <span>"UTM Campaign"</span>
                                <input class="in" placeholder="launch_q4" prop:value=move || new_utm_campaign.get() on:input=move |ev| new_utm_campaign.set(event_target_value(&ev)) />
                            </label>
                            <label style="display:flex;flex-direction:column;gap:4px">
                                <span>"OpenGraph Title"</span>
                                <input class="in" placeholder="Try Pro free" prop:value=move || new_og_title.get() on:input=move |ev| new_og_title.set(event_target_value(&ev)) />
                            </label>
                            <label style="display:flex;flex-direction:column;gap:4px">
                                <span>"iOS App Store URL"</span>
                                <input class="in" placeholder="https://apps.apple.com/app/id..." prop:value=move || new_ios_url.get() on:input=move |ev| new_ios_url.set(event_target_value(&ev)) />
                            </label>
                            <label style="display:flex;flex-direction:column;gap:4px">
                                <span>"Google Play URL"</span>
                                <input class="in" placeholder="https://play.google.com/store/apps/details?id=..." prop:value=move || new_android_url.get() on:input=move |ev| new_android_url.set(event_target_value(&ev)) />
                            </label>
                        </div>
                        <div style="display:flex;gap:8px">
                            <button type="button" class="btn btn-gold" disabled=move || busy.get() on:click=on_create>"Create link"</button>
                            <button type="button" class="btn btn-line" on:click=move |_| creating.set(false)>"Cancel"</button>
                        </div>
                    </Panel>
                })
                }}

                <Panel title="Short Links" flush=true>
                    {move || {
                        let rows = links.get();
                        if rows.is_empty() {
                            return view! { <div class="pb"><p class="muted">"No deep links created yet."</p></div> }.into_any();
                        }
                        let pid = pid_del.clone();
                        view! {
                            <table class="tbl">
                                <thead>
                                    <tr>
                                        <th>"Name"</th>
                                        <th>"Short URL"</th>
                                        <th>"Route"</th>
                                        <th>"Campaign"</th>
                                        <th>"Clicks"</th>
                                        <th>"Installs"</th>
                                        <th>"Revenue"</th>
                                        <th></th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {rows.into_iter().map(|lnk| {
                                        let st = lnk.stats.unwrap_or_default();
                                        let p = pid.clone();
                                        let id = lnk.id.clone();
                                        let camp = lnk.utm.campaign.or(lnk.utm.source).unwrap_or_else(|| "—".to_string());
                                        view! {
                                            <tr>
                                                <td>
                                                    <b>{lnk.name}</b>
                                                    {lnk.disabled.then(|| view! { <Tag tone="muted">"Disabled"</Tag> })}
                                                </td>
                                                <td><code>{lnk.short_url}</code></td>
                                                <td><code>{lnk.route_path}</code></td>
                                                <td>{camp}</td>
                                                <td>{st.clicks}</td>
                                                <td>{st.installs}</td>
                                                <td>{format!("${:.2}", st.revenue_usd_cents as f64 / 100.0)}</td>
                                                <td style="text-align:right">
                                                    <button
                                                        type="button"
                                                        class="btn btn-line"
                                                        on:click=move |_| {
                                                            let p2 = p.clone();
                                                            let id2 = id.clone();
                                                            spawn_local(async move {
                                                                let _ = api::delete::<Value>(&format!("/v2/projects/{p2}/deep_links/{id2}")).await;
                                                                reload.update(|n| *n += 1);
                                                            });
                                                        }
                                                    >
                                                        "Delete"
                                                    </button>
                                                </td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        }.into_any()
                    }}
                </Panel>

                <div style="height:16px"></div>

                <Panel title="Domain, Universal Links (iOS) & App Links (Android)">
                    <div style="display:grid;grid-template-columns:1fr 1fr;gap:12px;margin-bottom:12px">
                        <label style="display:flex;flex-direction:column;gap:4px">
                            <span>"Custom Link Domain"</span>
                            <input class="in" placeholder="go.yourapp.com" prop:value=move || domain.get() on:input=move |ev| domain.set(event_target_value(&ev)) />
                        </label>
                        <label style="display:flex;flex-direction:column;gap:4px">
                            <span>"Apple Team ID (10 chars)"</span>
                            <input class="in" placeholder="TEAM123456" prop:value=move || apple_team_id.get() on:input=move |ev| apple_team_id.set(event_target_value(&ev)) />
                        </label>
                        <label style="display:flex;flex-direction:column;gap:4px">
                            <span>"Custom URI Scheme"</span>
                            <input class="in" placeholder="myapp" prop:value=move || default_scheme.get() on:input=move |ev| default_scheme.set(event_target_value(&ev)) />
                        </label>
                        <label style="display:flex;flex-direction:column;gap:4px">
                            <span>"Default Web Fallback URL"</span>
                            <input class="in" placeholder="https://yourapp.com" prop:value=move || fallback_url.get() on:input=move |ev| fallback_url.set(event_target_value(&ev)) />
                        </label>
                        <label style="display:flex;flex-direction:column;gap:4px">
                            <span>"Android SHA-256 Fingerprints (one per line)"</span>
                            <textarea class="in" style="min-height:70px;font-family:monospace;font-size:12px" prop:value=move || android_fps.get() on:input=move |ev| android_fps.set(event_target_value(&ev)) />
                        </label>
                        <div style="display:flex;flex-direction:column;gap:10px">
                            <label style="display:flex;align-items:center;gap:8px">
                                <input type="checkbox" prop:checked=move || probabilistic.get() on:change=move |ev| probabilistic.set(event_target_checked(&ev)) />
                                <span>"Enable GDPR-consented probabilistic deferred matching (iOS fallback)"</span>
                            </label>
                            <label style="display:flex;flex-direction:column;gap:4px">
                                <span>"Attribution window (minutes, 5–1440)"</span>
                                <input class="in" type="number" prop:value=move || window_mins.get() on:input=move |ev| window_mins.set(event_target_value(&ev)) />
                            </label>
                        </div>
                    </div>
                    <button type="button" class="btn btn-gold" disabled=move || busy.get() on:click=on_save_config>
                        "Save configuration"
                    </button>

                    {move || config.get().map(|cfg| view! {
                        <div style="display:grid;grid-template-columns:1fr 1fr;gap:12px;margin-top:16px">
                            <div>
                                <div class="muted" style="font-size:12px;margin-bottom:4px">"/.well-known/apple-app-site-association"</div>
                                <pre class="card" style="padding:10px;font-size:11px;overflow:auto;max-height:180px">{serde_json::to_string_pretty(&cfg.aasa_preview).unwrap_or_default()}</pre>
                            </div>
                            <div>
                                <div class="muted" style="font-size:12px;margin-bottom:4px">"/.well-known/assetlinks.json"</div>
                                <pre class="card" style="padding:10px;font-size:11px;overflow:auto;max-height:180px">{serde_json::to_string_pretty(&cfg.assetlinks_preview).unwrap_or_default()}</pre>
                            </div>
                        </div>
                    })}
                </Panel>
            </div>
        </Shell>
    }
}

fn empty_to_null(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        Value::Null
    } else {
        json!(trimmed)
    }
}
