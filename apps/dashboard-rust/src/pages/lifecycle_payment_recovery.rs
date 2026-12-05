//! Lifecycle / Payment recovery, ported from
//! `apps/dashboard/src/pages/lifecycle/PaymentRecovery.tsx`: the result cards, the case list, the
//! period and sandbox controls and the "How money is counted" panel. The settings dialog is a later
//! block.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;
use crate::components::ui::{EmptyState, PageHead, Tag};
use crate::fmt;
use crate::pages::lifecycle_lib::{
    money, store_label, RecoveryCase, RecoverySettings, RecoveryStats,
};
use crate::pages::lifecycle_ui::Segmented;
use crate::pages::shell::Shell;

#[component]
pub fn PaymentRecoveryPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <PaymentRecovery project_id=id /> }
        }}
    }
}

#[component]
fn PaymentRecovery(project_id: String) -> impl IntoView {
    let period = RwSignal::new("28".to_string());
    let sandbox = RwSignal::new(false);
    let filter = RwSignal::new("open".to_string());
    let settings = RwSignal::new(None::<RecoverySettings>);
    let stats = RwSignal::new(None::<RecoveryStats>);
    let cases = RwSignal::new(None::<Vec<RecoveryCase>>);
    let error = RwSignal::new(None::<String>);

    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        let env = if sandbox.get() {
            "sandbox"
        } else {
            "production"
        };
        let days = period.get();
        settings.set(None);
        stats.set(None);
        cases.set(None);
        error.set(None);
        let project_settings = project.clone();
        spawn_local(async move {
            let path = if sandbox.get_untracked() {
                format!("/v2/projects/{project_settings}/payment_recovery?environment=sandbox")
            } else {
                format!("/v2/projects/{project_settings}/payment_recovery")
            };
            if let Ok(answer) = crate::api::get::<RecoverySettings>(&path).await {
                settings.set(Some(answer));
            }
        });
        let project_stats = project.clone();
        spawn_local(async move {
            let path = format!(
                "/v2/projects/{project_stats}/payment_recovery/stats?days={days}&environment={env}"
            );
            if let Ok(answer) = crate::api::get::<RecoveryStats>(&path).await {
                stats.set(Some(answer));
            }
        });
        let project_cases = project.clone();
        let current_filter = filter.get();
        spawn_local(async move {
            let path = format!(
                "/v2/projects/{project_cases}/payment_recovery/cases?environment={env}&limit=50{}",
                if current_filter == "all" {
                    String::new()
                } else {
                    format!("&status={current_filter}")
                }
            );
            match crate::api::get::<crate::pages::catalog::Page<RecoveryCase>>(&path).await {
                Ok(page) => cases.set(Some(page.items)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });

    let project_for_shell = project_id.clone();
    let actions = view! {
        <Segmented label="Period".to_string() value=Signal::derive(move || period.get()) options=vec![("7".to_string(),"7D".to_string()),("28".to_string(),"28D".to_string()),("90".to_string(),"90D".to_string())] on_change=Callback::new(move |value| period.set(value)) />
        <crate::pages::settings_ui::Switch checked=Signal::derive(move || sandbox.get()) label="Sandbox data".to_string() on_click=Callback::new(move |value| sandbox.set(value)) />
        {move || settings.get().map(|settings| if settings.enabled {
            view! {
                <>
                    <Tag tone="up">"Emails on"</Tag>
                    <button type="button" class="btn btn-line"><Icon name="send" />"Send due emails"</button>
                    <button type="button" class="btn btn-line"><Icon name="settings" />"Settings"</button>
                </>
            }.into_any()
        } else {
            view! { <button type="button" class="btn btn-dark">"Turn on"</button> }.into_any()
        })}
    }.into_any();

    view! {
        <Shell title="Payment recovery" project_id=project_for_shell>
            <div class="page">
                <PageHead title="Payment recovery" sub="Email subscribers whose payment failed a link to fix it, and count the revenue that comes back." actions=actions />
                {move || settings.get().map(|settings| (!settings.enabled).then(|| view! {
                    <div class="banner warn" role="status">
                        <span style="flex: 1">"Recovery emails are off. Billing issues are still tracked below, and renewals count as recovered on their own."</span>
                        <button type="button" class="btn btn-dark">"Turn on"</button>
                    </div>
                }))}
                {move || error.get().map(|message| view! { <div class="banner err" role="alert">"Settings could not be loaded: "{message}</div> })}
                <div class="pr-grid" aria-label="Payment recovery results" aria-busy=move || stats.get().is_none().to_string()>
                    <div><span class="label">"At risk now"</span><span class="num" data-testid="pr-at-risk">{move || stats.get().map(|stats| fmt::int(stats.at_risk.count)).unwrap_or_else(|| "—".to_string())}</span><span class="pr-sub"><b>{move || stats.get().map(|stats| money(Some(stats.at_risk.revenue_in_usd))).unwrap_or_else(|| "—".to_string())}</b>" in failed renewals"</span></div>
                    <div><span class="label">"Emails sent"</span><span class="num" data-testid="pr-sent">{move || stats.get().map(|stats| fmt::int(stats.messages_sent)).unwrap_or_else(|| "—".to_string())}</span><span class="pr-sub"><b>{move || stats.get().map(|stats| fmt::int(stats.clicked)).unwrap_or_else(|| "—".to_string())}</b>" clicked the link"</span></div>
                    <div><span class="label">"Recovered"</span><span class="num" data-testid="pr-recovered">{move || stats.get().map(|stats| fmt::int(stats.recovered.count)).unwrap_or_else(|| "—".to_string())}</span><span class="pr-sub">"Recovery rate "<b>{move || stats.get().and_then(|stats| stats.recovery_rate).map(|rate| format!("{}%", (rate * 100.0).round() as i64)).unwrap_or_else(|| "—".to_string())}</b></span></div>
                    <div><span class="label">"Recovered revenue"</span><span class="num" data-testid="pr-revenue">{move || stats.get().map(|stats| money(Some(stats.recovered.revenue_in_usd))).unwrap_or_else(|| "—".to_string())}</span><span class="pr-sub"><b>{move || stats.get().map(|stats| money(Some(stats.recovered_without_message.revenue_in_usd))).unwrap_or_else(|| "—".to_string())}</b>" came back on its own"</span></div>
                </div>
                <section class="panel">
                    <div class="ph"><b>"Subscribers in billing retry"</b><span class="link"><Segmented label="Show cases".to_string() value=Signal::derive(move || filter.get()) options=vec![("open".to_string(),"At risk".to_string()),("recovered".to_string(),"Recovered".to_string()),("lost".to_string(),"Lost".to_string()),("all".to_string(),"All".to_string())] on_change=Callback::new(move |value| filter.set(value)) /></span></div>
                    <div class="pb">
                        {move || match cases.get() {
                            None => view! { <span class="sk line"></span> }.into_any(),
                            Some(items) if items.is_empty() => view! {
                                <EmptyState
                                    title=if filter.get() == "open" { "No failed payments right now".to_string() } else { "Nothing here yet".to_string() }
                                    text=if filter.get() == "open" {
                                        format!("When a {}renewal fails on any store, the subscriber shows up here with the emails they got.", if sandbox.get() { "sandbox " } else { "" })
                                    } else {
                                        "Cases move here when a subscriber's payment goes through or the recovery window ends.".to_string()
                                    }
                                />
                            }.into_any(),
                            Some(items) => view! {
                                <div class="tbl">
                                    <table>
                                        <thead><tr><th>"Customer"</th><th>"Store"</th><th>"Since"</th><th class="amt">"Emails"</th><th>"Status"</th><th class="amt">"Revenue"</th></tr></thead>
                                        <tbody>{items.into_iter().map(|case| {
                                            let tone = if case.status == "recovered" { "up" } else if case.status == "open" { "down" } else { "muted" };
                                            let label = if case.status == "recovered" { "Recovered" } else if case.status == "lost" { "Lost" } else { "Billing issue" };
                                            view! {
                                                <tr>
                                                    <td><span><a class="mono" style="font-size: 12px" href=format!("/projects/{project_id}/customers/{}", crate::fmt::encode_uri_component(&case.app_user_id))>{case.app_user_id.clone()}</a><span class="cellsub">{case.email.clone().unwrap_or_else(|| "No email yet".to_string())}</span></span></td>
                                                    <td><span><span>{store_label(&case.store)}</span><span class="cellsub mono">{case.product_id.clone()}</span></span></td>
                                                    <td><span title=crate::fmt::date_time(case.detected_at)>{crate::fmt::relative(case.detected_at, js_sys::Date::now())}</span></td>
                                                    <td class="amt"><span class="mono">{case.messages_sent}</span></td>
                                                    <td><Tag tone=tone>{label}</Tag></td>
                                                    <td class="amt"><span class="mono">{if case.status == "recovered" { money(case.recovered_revenue_in_usd) } else if case.status == "open" { format!("{} at risk", money(case.at_risk_in_usd)) } else { "—".to_string() }}</span></td>
                                                </tr>
                                            }
                                        }).collect_view()}</tbody>
                                    </table>
                                </div>
                            }.into_any(),
                        }}
                    </div>
                </section>
                <section class="panel">
                    <div class="ph"><b>"How money is counted"</b></div>
                    <div class="pb">
                        <ul class="pr-how">
                            <li>"A case opens when a renewal fails: App Store billing retry or grace period, Google Play grace period or account hold, Stripe past due, Amazon grace."</li>
                            <li><b>"Recovered"</b>" means the same subscription renewed within "{move || settings.get().map(|settings| format!("{:.0}", settings.window_days)).unwrap_or_else(|| "30".to_string())}" days, after at least one email. That revenue is what FullRevenue recovered."</li>
                            <li><b>"Came back on its own"</b>" means it renewed before any email went out, or with emails off. A case with no renewal in the window is lost."</li>
                            <li>"While a case is open, the app's Customer Center opens the same link from \"Manage subscription\"."</li>
                        </ul>
                    </div>
                </section>
            </div>
        </Shell>
    }
}
