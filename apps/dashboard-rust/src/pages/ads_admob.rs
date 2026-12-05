//! Google AdMob and the Apple Search Ads report panel, ported from
//! `apps/dashboard/src/pages/ads/AdMobPage.tsx` and `AppleAdsPanel.tsx`. OAuth connect/finish,
//! refresh and disconnect are not ported; the connection state, own-client form and callback URL
//! render with their real values.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::components::ui::{PageHead, Panel};
use crate::fmt;
use crate::pages::ads_lib::{AdMobConnection, AppleReport, FORMAT_LABEL};
use crate::pages::lifecycle_ui::Segmented;
use crate::pages::settings_bits::{CopyField, StatusLine};
use crate::pages::setup_ui::{Disclosure, KeyValue};
use crate::pages::shell::Shell;

const GUIDE: &str = "https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs/guides/ads.md#admob";

#[component]
pub fn AdMobPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <AdMob project_id=id /> }
        }}
    }
}

#[component]
fn AdMob(project_id: String) -> impl IntoView {
    let connection = RwSignal::new(None::<AdMobConnection>);
    let error = RwSignal::new(None::<String>);
    let client_id = RwSignal::new(String::new());
    let client_secret = RwSignal::new(String::new());
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        spawn_local(async move {
            match crate::api::get::<AdMobConnection>(&format!("/v2/projects/{project}/ads/admob"))
                .await
            {
                Ok(answer) => {
                    client_id.set(answer.client_id.clone().unwrap_or_default());
                    connection.set(Some(answer));
                }
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let project_for_shell = project_id.clone();
    let project_for_crumbs = project_id.clone();
    let project_for_rewards = project_id.clone();
    view! {
        <Shell title="Google AdMob" project_id=project_for_shell crumbs=view! {
            <>
                <a href=format!("/projects/{project_for_crumbs}/integrations")>"Integrations"</a>
                <span>"/"</span>
                <b>"Google AdMob"</b>
            </>
        }.into_any()>
            <div class="page narrow">
                <PageHead title="Google AdMob" sub="Load your AdMob ad units so the Ads Overview shows their names and formats, and verify rewarded ads on the server." />
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">{message}</div> })}
                {move || connection.get().map(|a| {
                    let connected = a.connected;
                    let oauth_client = a.oauth_client.clone();
                    let client = if oauth_client.as_deref() == Some("server") { "FullRevenue's".to_string() } else if oauth_client.as_deref() == Some("project") { a.client_id.clone().unwrap_or_default() } else { "None yet".to_string() };
                    let ad_units_len = a.ad_units.len() as f64;
                    let status = if connected {
                        if let Some(error) = a.last_sync_error.clone() {
                            view! { <StatusLine tone="bad">"Connected · last load failed: "{error}</StatusLine> }.into_any()
                        } else {
                            view! { <StatusLine tone="ok">"Connected · "{fmt::int(ad_units_len)}" ad unit"{if ad_units_len == 1.0 { "" } else { "s" }}</StatusLine> }.into_any()
                        }
                    } else {
                        view! { <StatusLine tone="idle">"Not connected"</StatusLine> }.into_any()
                    };
                    let mut rows = vec![("Status".to_string(), status), ("OAuth client".to_string(), view! { <span>{client}</span> }.into_any())];
                    if connected {
                        let account_ids = if a.accounts.is_empty() { "—".to_string() } else { a.accounts.iter().map(|account| account.id.clone()).collect::<Vec<_>>().join(", ") };
                        rows.push(("AdMob account".to_string(), view! { <span class="mono">{account_ids}</span> }.into_any()));
                        rows.push(("Last loaded".to_string(), view! { <span>{a.last_sync_at.map(|at| format!("{} · refreshed daily", fmt::ago(at, js_sys::Date::now()))).unwrap_or_else(|| "—".to_string())}</span> }.into_any()));
                    }
                    view! {
                        <>
                            <KeyValue rows=rows />
                            {(!connected).then(|| view! {
                                <section class="panel">
                                    <div class="ph"><b>"Connect your AdMob account"</b><span class="link"><a class="link" href=GUIDE target="_blank" rel="noreferrer">"Setup guide →"</a></span></div>
                                    <div class="pb"><div class="stack">
                                        <p class="section-sub">"You sign in with Google and allow read-only access to AdMob. FullRevenue stores the refresh token encrypted and only lists your apps and ad units."</p>
                                        {if a.oauth_client.is_none() {
                                            view! { <div class="banner" role="status">"This server has no Google OAuth client. Add your own below, or set FULLREVENUE_GOOGLE_OAUTH_CLIENT_ID and FULLREVENUE_GOOGLE_OAUTH_CLIENT_SECRET on the server."</div> }.into_any()
                                        } else {
                                            view! { <div class="hrow"><button type="button" class="btn btn-dark">"Connect with Google"</button></div> }.into_any()
                                        }}
                                    </div></div>
                                </section>
                            })}
                            <Disclosure title="Use your own Google OAuth client".to_string() sub="Optional on FullRevenue Cloud; needed on a self-hosted server without one.".to_string() default_open=oauth_client.is_none()>
                                <div class="stack">
                                    <p class="section-sub">"In Google Cloud, create an OAuth client of type Web application, enable the AdMob API, and add this redirect URI."</p>
                                    <CopyField value=a.redirect_uri.clone() label="redirect URI".to_string() />
                                    <div class="field"><label for="g-id">"Client ID"</label><input id="g-id" class="input mono" placeholder="1234-abc.apps.googleusercontent.com" prop:value=move || client_id.get() on:input=move |event| client_id.set(event_target_value(&event)) /></div>
                                    <div class="field"><label for="g-secret">"Client secret"</label><input id="g-secret" class="input mono" type="password" autocomplete="off" placeholder=if a.client_secret.configured { "Unchanged".to_string() } else { "GOCSPX-…".to_string() } prop:value=move || client_secret.get() on:input=move |event| client_secret.set(event_target_value(&event)) />{a.client_secret.configured.then(|| view! { <span class="hint">"Saved: "<span class="mono">{a.client_secret.hint.clone().unwrap_or_default()}</span>". Leave empty to keep it."</span> })}</div>
                                    <div class="hrow"><button type="button" class="btn btn-dark" disabled=move || client_id.get().trim().is_empty()>"Save and connect with Google"</button></div>
                                </div>
                            </Disclosure>
                            {connected.then(|| view! {
                                <section class="panel">
                                    <div class="ph"><b>"Ad units"</b></div>
                                    <div class="tbl"><table><thead><tr><th>"Name"</th><th>"Ad unit ID"</th><th>"Format"</th><th>"AdMob app"</th></tr></thead><tbody>
                                        {a.ad_units.iter().map(|unit| view! { <tr><td>{unit.name.clone()}</td><td><span class="mono">{unit.ad_unit_id.clone()}</span></td><td>{unit.format.as_deref().map(|format| FORMAT_LABEL.iter().find(|(id, _)| *id == format).map(|(_, label)| (*label).to_string()).unwrap_or_else(|| format.to_string())).unwrap_or_else(|| "—".to_string())}</td><td><span class="mono subtle">{unit.app_id.clone().unwrap_or_else(|| "—".to_string())}</span></td></tr> }).collect_view()}
                                    </tbody></table></div>
                                </section>
                            })}
                            <section class="panel">
                                <div class="ph"><b>"Rewarded ads"</b></div>
                                <div class="pb"><div class="stack">
                                    <p class="section-sub">"Paste this callback URL into each rewarded ad unit's server-side verification settings in AdMob. Reward rules decide what each verified reward grants."</p>
                                    <CopyField value=a.ssv_callback_url.clone() label="AdMob callback URL".to_string() />
                                    <div class="hrow"><a class="btn btn-line" href=format!("/projects/{project_for_rewards}/ads/rewards")>"Set up rewards"</a></div>
                                </div></div>
                            </section>
                        </>
                    }
                })}
            </div>
        </Shell>
    }
}

#[component]
pub fn AppleAdsPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <AppleAds project_id=id /> }
        }}
    }
}

#[component]
fn AppleAds(project_id: String) -> impl IntoView {
    let project_for_shell = project_id.clone();
    view! {
        <Shell title="Apple Search Ads" project_id=project_for_shell>
            <div class="page narrow">
                <PageHead title="Apple Search Ads" sub="Match purchases to Apple Search Ads campaigns: attribution from the AdServices token, campaign names and revenue by campaign." />
                <AppleAdsPanel project_id=project_id.clone() />
            </div>
        </Shell>
    }
}

#[component]
fn AppleAdsPanel(project_id: String) -> impl IntoView {
    let range = RwSignal::new("90d".to_string());
    let report = RwSignal::new(None::<AppleReport>);
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        let current = range.get();
        report.set(None);
        spawn_local(async move {
            if let Ok(answer) = crate::api::get::<AppleReport>(&format!(
                "/v2/projects/{project}/ads/apple_search_ads/report?range={current}"
            ))
            .await
            {
                report.set(Some(answer));
            }
        });
    });
    let link = view! {
        <span class="hrow">
            <Segmented label="Period".to_string() value=Signal::derive(move || range.get()) options=vec![("28d".to_string(),"28D".to_string()),("90d".to_string(),"90D".to_string()),("12m".to_string(),"12M".to_string())] on_change=Callback::new(move |value| range.set(value)) />
        </span>
    }.into_any();
    view! {
        <Panel title="Revenue by campaign" link=link flush=true>
            <div class="pb section-sub" style="padding-bottom: 0">"Customers first seen in the period whose install Apple attributed to a campaign (AdServices), with their production revenue to date."{move || report.get().map(|report| if let Some(error) = report.last_sync_error.clone() { format!(" Last name load failed: {error}") } else if let Some(at) = report.last_sync_at { format!(" Names loaded {}.", fmt::ago(at, js_sys::Date::now())) } else { String::new() })}</div>
            {move || report.get().map(|report| {
                if report.campaigns.is_empty() {
                    return view! { <div class="pb section-sub">"No customers from Apple Search Ads in this period. Turn on AdServices attribution in the SDK (enableAdServicesAttributionTokenCollection) to collect it."</div> }.into_any();
                }
                view! {
                    <div class="tbl"><table><thead><tr><th>"Campaign"</th><th class="amt">"Customers"</th><th class="amt">"Paying"</th><th class="amt">"Revenue"</th><th class="amt">"Per customer"</th></tr></thead><tbody>
                        {report.campaigns.into_iter().map(|campaign| view! {
                            <tr>
                                <td>{campaign.name.clone().map(|name| view! { <>{name}<span class="cellsub mono">{campaign.campaign_id.clone()}</span></> }.into_any()).unwrap_or_else(|| view! { <span class="mono">{campaign.campaign_id.clone()}</span> }.into_any())}</td>
                                <td class="amt num">{fmt::int(campaign.customers)}</td>
                                <td class="amt num">{fmt::int(campaign.paying_customers)}</td>
                                <td class="amt num">{fmt::usd(campaign.revenue)}</td>
                                <td class="amt num">{fmt::usd(campaign.revenue_per_customer)}</td>
                            </tr>
                        }).collect_view()}
                    </tbody></table></div>
                }.into_any()
            })}
        </Panel>
    }
}
