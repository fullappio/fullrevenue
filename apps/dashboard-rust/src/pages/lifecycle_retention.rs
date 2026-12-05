//! Lifecycle / Retention, ported from `apps/dashboard/src/pages/lifecycle/Retention.tsx`: the Apple
//! Retention Messaging settings for an App Store app and the Customer Center's retention offers.
//! The message dialog and test sends are later blocks.

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use wasm_bindgen_futures::spawn_local;

use crate::components::icons::Icon;
use crate::components::ui::{PageHead, Tag};
use crate::fmt;
use crate::pages::lifecycle_lib::{Messaging, RetentionOffer};
use crate::pages::lifecycle_ui::Tabs;
use crate::pages::settings_bits::{CopyField, StatusLine};
use crate::pages::settings_ui::Switch;
use crate::pages::setup_lib::{self, App};
use crate::pages::shell::Shell;

#[component]
pub fn RetentionPage() -> impl IntoView {
    let params = use_params_map();
    view! {
        {move || {
            let id = params.read().get("id").unwrap_or_default();
            view! { <Retention project_id=id /> }
        }}
    }
}

#[component]
fn Retention(project_id: String) -> impl IntoView {
    let tab = RwSignal::new("apple".to_string());
    let sandbox = RwSignal::new(false);
    let project_for_shell = project_id.clone();
    let project_for_apple = project_id.clone();
    let project_for_offers = project_id.clone();
    view! {
        <Shell title="Retention" project_id=project_for_shell>
            <div class="page">
                <PageHead title="Retention Offers" sub="Decide what customers see at the moments they are about to leave, such as cancelling or asking for a refund, to keep more of them." />
                <Tabs
                    label="Retention".to_string()
                    id_base="retention".to_string()
                    value=Signal::derive(move || tab.get())
                    tabs=vec![("apple".to_string(),"Apple Retention Messaging API".to_string()),("customer_center".to_string(),"Customer Center".to_string())]
                    on_change=Callback::new(move |value| tab.set(value))
                    right=view! { <Switch checked=Signal::derive(move || sandbox.get()) label="Sandbox data".to_string() on_click=Callback::new(move |value| sandbox.set(value)) /> }.into_any()
                />
                <div role="tabpanel" id=move || format!("retention-{}-panel", tab.get()) aria-labelledby=move || format!("retention-{}", tab.get()) class="stack">
                    {move || if tab.get() == "apple" {
                        view! { <AppleTab project_id=project_for_apple.clone() env=if sandbox.get() { "sandbox".to_string() } else { "production".to_string() } /> }.into_any()
                    } else {
                        view! { <OffersTab project_id=project_for_offers.clone() /> }.into_any()
                    }}
                </div>
            </div>
        </Shell>
    }
}

#[component]
fn AppleTab(project_id: String, env: String) -> impl IntoView {
    let apps = RwSignal::new(Vec::<App>::new());
    let loaded = RwSignal::new(false);
    let app_id = RwSignal::new(String::new());
    let project_for_apps = project_id.clone();
    Effect::new(move |_| {
        let project = project_for_apps.clone();
        spawn_local(async move {
            if let Ok(items) = setup_lib::apps(&project).await {
                if let Some(first) = items
                    .iter()
                    .find(|app| app.kind == "app_store" || app.kind == "mac_app_store")
                {
                    app_id.set(first.id.clone());
                }
                apps.set(items);
                loaded.set(true);
            }
        });
    });
    let intro = view! { <p class="section-sub">"Show a message or an offer natively on iOS when a customer is about to cancel in their App Store subscription settings. Apple asks FullRevenue which message to show, and falls back to the default message."</p> };
    view! {
        {intro}
        {move || (!loaded.get()).then(|| view! { <div class="panel pb" aria-busy="true"><span class="sk line"></span></div> })}
        {move || {
            if !loaded.get() {
                return ().into_any();
            }
            let project_id = project_id.clone();
            let env = env.clone();
            let project_for_empty = project_id.clone();
            let apple_apps = apps.get().into_iter().filter(|app| app.kind == "app_store" || app.kind == "mac_app_store").collect::<Vec<_>>();
            if apple_apps.is_empty() {
                return view! {
                    <div class="empty">
                        <h3>"No App Store app yet"</h3>
                        <p>"Apple's Retention Messaging API works per App Store app. Add your App Store app with its In-App Purchase key first."</p>
                        <a class="btn btn-dark" href=format!("/projects/{project_for_empty}/apps")>"Open Apps"</a>
                    </div>
                }.into_any();
            }
            view! {
                <>
                    <div class="banner" role="note">
                        <Icon name="apple" />
                        <span>"Apple must approve your developer account for the Retention Messaging API before it accepts these calls. Until then, syncing fails with an Apple error. "<a class="link-u" href="https://developer.apple.com/contact/request/retention-messaging-api/" target="_blank" rel="noreferrer">"Request access from Apple"</a>"."</span>
                    </div>
                    {(apple_apps.len() > 1).then(|| view! {
                        <div class="field">
                            <label for="rm-app">"App Store app"</label>
                            <select id="rm-app" class="select" style="max-width: 360px" prop:value=move || app_id.get() on:change=move |event| app_id.set(event_target_value(&event))>
                                {apple_apps.iter().map(|app| view! { <option value=app.id.clone()>{app.name.clone()}</option> }).collect_view()}
                            </select>
                        </div>
                    })}
                    {move || {
                        let app = apple_apps.iter().find(|app| app.id == app_id.get()).cloned();
                        app.map(|app| view! { <AppMessaging project_id=project_id.clone() app=app env=env.clone() /> })
                    }}
                </>
            }.into_any()
        }}
    }
}

#[component]
fn AppMessaging(project_id: String, app: App, env: String) -> impl IntoView {
    let messaging = RwSignal::new(None::<Messaging>);
    let error = RwSignal::new(None::<String>);
    let apple_id = RwSignal::new(String::new());
    let project_for_load = project_id.clone();
    let app_for_load = app.id.clone();
    Effect::new(move |_| {
        let project = project_for_load.clone();
        let app_id = app_for_load.clone();
        spawn_local(async move {
            match crate::api::get::<Messaging>(&format!(
                "/v2/projects/{project}/apps/{app_id}/retention_messaging"
            ))
            .await
            {
                Ok(answer) => messaging.set(Some(answer)),
                Err(failure) => error.set(Some(failure.message)),
            }
        });
    });
    let project_for_toggle = project_id.clone();
    let app_for_toggle = app.id.clone();
    let project_for_apple_id = project_id.clone();
    let app_for_apple_id = app.id.clone();
    let kind_for_apple_id = app.kind.clone();
    let env_for_label = env.clone();
    view! {
        {move || error.get().map(|message| view! { <div class="banner err" role="alert" style="align-items: center"><span style="flex: 1">{message}</span></div> })}
        {move || {
          let app = app.clone();
          let project_id = project_id.clone();
          let env_for_label = env_for_label.clone();
          let project_for_toggle = project_for_toggle.clone();
          let app_for_toggle = app_for_toggle.clone();
          let project_for_apple_id = project_for_apple_id.clone();
          let app_for_apple_id = app_for_apple_id.clone();
          let kind_for_apple_id = kind_for_apple_id.clone();
          messaging.get().map(|m| {
            let msg_name = {
                let messages = m.messages.clone();
                move |id: &str| messages.iter().find(|message| message.id == id).map(|message| message.header.clone()).unwrap_or_else(|| id.to_string())
            };
            let text_messages = m.messages.iter().filter(|message| message.kind == "text").cloned().collect::<Vec<_>>();
            let env_label = if env_for_label == "sandbox" { "sandbox" } else { "production" };
            let registered = m.realtime_url_configured.get(env_label).copied();
            let requests_tone = if m.stats.requests > 0.0 { "live" } else { "idle" };
            let last_request = m.stats.last_request_at.map(|at| view! {
                <span class="subtle">" · last "{fmt::ago(at, js_sys::Date::now())}" ("{m.stats.last_environment.clone().unwrap_or_else(|| "unknown".to_string()).to_lowercase()}")"</span>
            }.into_any()).unwrap_or_else(|| view! {
                <span class="subtle">" · none yet in either environment"</span>
            }.into_any());
            view! {
                <>
                    <section class="panel">
                        <div class="ph"><b>{app.name.clone()}</b><span class="link"><Switch checked=Signal::derive(move || m.enabled) label="Answer Apple's real-time requests".to_string() on_click=Callback::new(move |value| {
                            let project = project_for_toggle.clone();
                            let app_id = app_for_toggle.clone();
                            spawn_local(async move {
                                let _ = crate::api::post::<Messaging, _>(&format!("/v2/projects/{project}/apps/{app_id}/retention_messaging"), &serde_json::json!({ "enabled": value })).await;
                            });
                        }) /></span></div>
                        <div class="pb"><div class="stack tight">
                            {if m.has_in_app_purchase_key {
                                view! { <StatusLine tone="ok">"The In-App Purchase key is set; FullRevenue can upload messages and sign promotional offers."</StatusLine> }.into_any()
                            } else {
                                view! { <StatusLine tone="bad">"No In-App Purchase key yet: syncing to Apple and signing promotional offers need it. "<a class="link-u" href=format!("/projects/{project_id}/apps/{}", app.id)>"Add it in the app's settings"</a></StatusLine> }.into_any()
                            }}
                            {if let Some(apple_id) = m.app_apple_id.clone() {
                                view! { <StatusLine tone="ok">"Apple ID of the app: "<span class="mono">{apple_id}</span>". FullRevenue only answers Apple's requests for this app."</StatusLine> }.into_any()
                            } else {
                                view! {
                                    <>
                                        <StatusLine tone="bad">"Add the app's Apple ID: Apple sends it with each request, and FullRevenue answers only when it matches."</StatusLine>
                                        <form class="stack tight" on:submit=move |event| {
                                            event.prevent_default();
                                            let value = apple_id.get_untracked();
                                            if value.len() < 6 { return; }
                                            let project = project_for_apple_id.clone();
                                            let app_id = app_for_apple_id.clone();
                                            let kind = if kind_for_apple_id == "mac_app_store" { "mac_app_store" } else { "app_store" };
                                            spawn_local(async move {
                                                let _ = crate::api::post::<serde_json::Value, _>(&format!("/v2/projects/{project}/apps/{app_id}"), &serde_json::json!({ kind: { "app_apple_id": value } })).await;
                                            });
                                        } novalidate=true>
                                            <div class="inline-row">
                                                <div class="field">
                                                    <label for="rm-apple-id">"Apple ID of the app"</label>
                                                    <input id="rm-apple-id" class="input mono" inputmode="numeric" style="max-width: 240px" placeholder="1234567890" prop:value=move || apple_id.get() on:input=move |event| apple_id.set(event_target_value(&event).chars().filter(|ch| ch.is_ascii_digit()).collect()) />
                                                    <span class="hint">"App Store Connect > your app > App Information > Apple ID."</span>
                                                </div>
                                                <button type="submit" class="btn btn-line">"Save Apple ID"</button>
                                            </div>
                                        </form>
                                    </>
                                }.into_any()
                            }}
                            <StatusLine tone=requests_tone>
                                <span data-testid="rm-requests">{fmt::int(m.stats.requests)}" request"{if m.stats.requests == 1.0 { "" } else { "s" }}" from Apple, "{fmt::int(m.stats.answered)}" answered with a message"</span>
                                {last_request}
                            </StatusLine>
                        </div></div>
                    </section>
                    <section class="panel">
                        <div class="ph"><b>"Messages"</b><span class="link"><button type="button" class="btn btn-line"><Icon name="plus" />"New message"</button></span></div>
                        <div class="tbl">
                            {if m.messages.is_empty() {
                                view! { <div class="pnote">"No messages yet. A message has a header of up to 66 characters and a body of up to 144."</div> }.into_any()
                            } else {
                                view! {
                                    <table>
                                        <thead><tr><th>"Message"</th><th>"Kind"</th><th>{format!("Apple ({env_label})")}</th><th></th></tr></thead>
                                        <tbody>{m.messages.iter().map(|message| view! {
                                            <tr><td class="wrap"><span><b style="font-weight: 600">{message.header.clone()}</b><span class="cellsub">{message.body.clone()}</span></span></td><td>{message_kind_label(&message.kind)}</td><td>{if message.error.is_some() { view! { <Tag tone="down">"Failed"</Tag> }.into_any() } else if message.uploaded.iter().any(|value| value == env_label) { view! { <Tag tone="up">"Uploaded"</Tag> }.into_any() } else { view! { <Tag tone="muted">"Not uploaded"</Tag> }.into_any() }}</td><td class="amt"><button type="button" class="ib" aria-label=format!("Actions for {}", message.header)><Icon name="more" /></button></td></tr>
                                        }).collect_view()}</tbody>
                                    </table>
                                }.into_any()
                            }}
                        </div>
                    </section>
                    <div class="cols">
                        <section class="panel">
                            <div class="ph"><b>"Default messages"</b></div>
                            <div class="pb"><div class="stack tight">
                                <p class="section-sub">"Apple shows the default when the real-time answer is late or empty. One per product and locale; text messages only."</p>
                                {(!m.defaults.is_empty()).then(|| view! {
                                    <div class="tbl"><table class="compact"><thead><tr><th>"Product"</th><th>"Locale"</th><th>"Message"</th><th></th></tr></thead><tbody>
                                        {m.defaults.iter().map(|row| view! { <tr><td class="mono" style="font-size: 12px">{row.product_id.clone()}</td><td class="mono" style="font-size: 12px">{row.locale.clone()}</td><td>{msg_name(&row.message_id)}</td><td class="amt"><button type="button" class="ib" aria-label=format!("Remove default for {} {}", row.product_id, row.locale)><Icon name="trash" /></button></td></tr> }).collect_view()}
                                    </tbody></table></div>
                                })}
                                <form class="inline-row" on:submit=move |event| event.prevent_default()>
                                    <div class="field"><label for="rm-def-p">"Product"</label><select id="rm-def-p" class="select"><option value="">"Choose…"</option></select></div>
                                    <div class="field"><label for="rm-def-l">"Locale"</label><input id="rm-def-l" class="input mono" value="en-US" /></div>
                                    <div class="field"><label for="rm-def-m">"Text message"</label><select id="rm-def-m" class="select"><option value="">"Choose…"</option>{text_messages.iter().map(|message| view! { <option value=message.id.clone()>{message.header.clone()}</option> }).collect_view()}</select></div>
                                    <button type="submit" class="btn btn-line">"Add default"</button>
                                </form>
                            </div></div>
                        </section>
                        <section class="panel">
                            <div class="ph"><b>"Real-time rules"</b></div>
                            <div class="pb"><div class="stack tight">
                                <p class="section-sub">"When Apple asks, the first rule whose product matches picks the message. A rule for \"Any product\" catches the rest."</p>
                                {(!m.rules.is_empty()).then(|| view! {
                                    <div class="tbl"><table class="compact"><thead><tr><th>"#"</th><th>"Product"</th><th>"Message"</th><th></th></tr></thead><tbody>
                                        {m.rules.iter().enumerate().map(|(index, rule)| view! { <tr><td class="mono" style="font-size: 12px">{index + 1}</td><td class="mono" style="font-size: 12px">{rule.product_id.clone().unwrap_or_else(|| "Any product".to_string())}</td><td>{msg_name(&rule.message_id)}</td><td class="amt"><button type="button" class="ib" aria-label=format!("Remove rule {}", index + 1)><Icon name="trash" /></button></td></tr> }).collect_view()}
                                    </tbody></table></div>
                                })}
                                <form class="inline-row" on:submit=move |event| event.prevent_default()>
                                    <div class="field"><label for="rm-rule-p">"When the product is"</label><select id="rm-rule-p" class="select"><option value="">"Any product"</option></select></div>
                                    <div class="field"><label for="rm-rule-m">"Show"</label><select id="rm-rule-m" class="select"><option value="">"Choose a message…"</option>{m.messages.iter().map(|message| view! { <option value=message.id.clone()>{message.header.clone()}</option> }).collect_view()}</select></div>
                                    <button type="submit" class="btn btn-line">"Add rule"</button>
                                </form>
                            </div></div>
                        </section>
                    </div>
                    <section class="panel">
                        <div class="ph"><b>"Real-time URL and sync"</b></div>
                        <div class="pb"><div class="stack">
                            <div class="field"><span style="font: 600 12px/16px var(--font); color: var(--fg-2)">"Real-time URL"</span><CopyField value=m.realtime_url.clone() label="real-time URL".to_string() /><span class="hint">"Apple calls this URL when a customer opens the cancel screen. Syncing registers it with Apple."</span></div>
                            <StatusLine tone=if registered.is_some() { "ok" } else { "idle" }>{registered.map(|at| format!("Registered with Apple ({env_label}) on {}.", fmt::date_time(at))).unwrap_or_else(|| format!("Not registered with Apple ({env_label}) yet."))}</StatusLine>
                            <div class="hrow"><button type="button" class="btn btn-dark">"Sync to Apple (sandbox)"</button><button type="button" class="btn btn-line">"Sync to Apple (production)"</button></div>
                            <p class="subtle" style="margin: 0; font-size: 12px">"A sync uploads new messages, sets the default messages and registers the real-time URL. Each step reports its own result. Apple asks you to pass its performance test in sandbox before production."</p>
                        </div></div>
                    </section>
                </>
            }
        }) }}
    }
}

fn message_kind_label(kind: &str) -> &'static str {
    match kind {
        "switch_plan" => "Switch plan",
        "promotional_offer" => "Promotional offer",
        _ => "Message",
    }
}

#[component]
fn OffersTab(project_id: String) -> impl IntoView {
    let offers = RwSignal::new(Vec::<RetentionOffer>::new());
    let reload = RwSignal::new(0_u32);
    let project_for_load = project_id.clone();
    Effect::new(move |_| {
        let _ = reload.get();
        let project = project_for_load.clone();
        spawn_local(async move {
            if let Ok(page) = crate::api::get::<crate::pages::catalog::Page<RetentionOffer>>(
                &format!("/v2/projects/{project}/retention_offers"),
            )
            .await
            {
                offers.set(page.items);
            }
        });
    });
    view! {
        <p class="section-sub">"The Customer Center in your app shows these offers before a customer cancels or asks for a refund. The SDK presents the store's promotional offer for the product the customer owns."</p>
        {["cancel", "refund"].iter().map(|trigger| {
            let trigger = *trigger;
            let label = if trigger == "cancel" { "Cancellation Retention Discount" } else { "Refunds Retention Discount" };
            let description = if trigger == "cancel" { "Offered when a customer taps Cancel in the Customer Center." } else { "Offered when a customer asks for a refund in the Customer Center." };
            view! {
                <section class="panel">
                    <div class="ph"><b>{label}</b><span class="link"><button type="button" class="btn btn-line" aria-label=format!("New offer: {label}")><Icon name="plus" />"New offer"</button></span></div>
                    {move || {
                        let rows = offers.get().into_iter().filter(|offer| offer.trigger == trigger).collect::<Vec<_>>();
                        if rows.is_empty() {
                            return view! { <div class="pnote">{description}" No offer yet."</div> }.into_any();
                        }
                        view! {
                            <div class="tbl"><table><thead><tr><th>"Offer"</th><th>"Store"</th><th>"Products → offer IDs"</th><th>"Active"</th><th></th></tr></thead><tbody>
                                {rows.into_iter().map(|offer| view! {
                                    <tr>
                                        <td class="wrap"><span><b style="font-weight: 600">{offer.name.clone()}</b><span class="cellsub">{offer.title.clone()}{if offer.subtitle.is_empty() { String::new() } else { format!(" · {}", offer.subtitle) }}</span></span></td>
                                        <td>{if offer.store == "app_store" { "App Store" } else { "Google Play" }}</td>
                                        <td class="wrap"><span class="stack tight" style="gap: 2px">{offer.product_mapping.iter().map(|(product, id)| view! { <span class="mono" style="font-size: 12px">{product.clone()}" "<span class="subtle">"→"</span>" "{id.clone()}</span> }).collect_view()}</span></td>
                                        <td><Switch checked=Signal::derive(move || offer.active) label=if offer.active { "On" } else { "Off" }.to_string() on_click=Callback::new(move |_| reload.update(|value| *value += 1)) /></td>
                                        <td class="amt"><button type="button" class="ib" aria-label=format!("Actions for {}", offer.name)><Icon name="more" /></button></td>
                                    </tr>
                                }).collect_view()}
                            </tbody></table></div>
                        }.into_any()
                    }}
                </section>
            }
        }).collect_view()}
        {let _ = project_id; ""}
    }
}
